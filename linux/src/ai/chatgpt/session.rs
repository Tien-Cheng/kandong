//! Signing in with ChatGPT, and keeping the sign-ins (ADR 0008).
//!
//! Each sign-in registers Kandong anew and gets a client id of its own, which is the account's id here:
//! two can be of the same person. Tokens are only ever in the keyring, in memory, and in the body or
//! `Authorization` of requests to OpenAI; error messages never repeat what its servers said of them.

use std::collections::HashMap;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::{digest, rand, signature};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ai::loopback::Loopback;
use crate::ai::{Cancel, Error, Model};
use crate::secrets;

const AUTH: &str = "https://auth.openai.com";
const API: &str = "https://api.openai.com";
const RESOURCE: &str = "https://api.openai.com/v1";
/// The client id to register with; never one to keep.
const NEW_CLIENT: &str = "dynamic_agent_client";
const SCOPES: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
/// The permission to use the plan.
const PLAN: &str = "chatgpt.tokens.use.direct";
const CALLBACK: &str = "/auth/callback";
const SIGN_IN_LIMIT: Duration = Duration::from_secs(600);

/// Where the list of accounts, and this computer's id for OpenAI, are in the keyring.
const INDEX: &str = "chatgpt-accounts";
const HOST: &str = "chatgpt-host-id";

/// Why there is no token to use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    SignedOut,
    /// Signed in, but the user didn't let Kandong use the plan.
    NoPlan,
    Other(Error),
}

impl From<Error> for Fault {
    fn from(error: Error) -> Self {
        Self::Other(error)
    }
}

impl From<Fault> for Error {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::SignedOut => failed("Connect your ChatGPT account to continue."),
            Fault::NoPlan => failed("Reconnect ChatGPT and allow Kandong to use your ChatGPT plan."),
            Fault::Other(error) => error,
        }
    }
}

fn failed(message: &str) -> Error {
    Error::Failed(message.into())
}

fn unverified() -> Error {
    failed("ChatGPT returned an account identity that could not be verified. Try again.")
}

/// What the accounts are kept in: the desktop's keyring, or a stand-in.
pub trait Keyring: Send + Sync {
    fn get(&self, account: &str) -> Option<String>;
    fn set(&self, account: &str, label: &str, secret: &str) -> Result<(), String>;
    fn delete(&self, account: &str);
}

struct Desktop;

impl Keyring for Desktop {
    fn get(&self, account: &str) -> Option<String> {
        secrets::get(account)
    }

    fn set(&self, account: &str, label: &str, secret: &str) -> Result<(), String> {
        secrets::set(account, label, secret)
    }

    fn delete(&self, account: &str) {
        secrets::delete(account);
    }
}

/// Who a saved sign-in is. The index has one of these for each.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    pub client_id: String,
    issuer: String,
    subject: String,
    email: Option<String>,
    pub label: String,
    scopes: Vec<String>,
    /// False once OpenAI no longer takes its token: it can be signed in to again.
    is_signed_in: bool,
}

impl Registration {
    pub fn has_plan(&self) -> bool {
        self.scopes.iter().any(|scope| scope == PLAN)
    }

    fn key(&self) -> String {
        format!("chatgpt-account-{}", self.client_id)
    }
}

/// No `Debug`, so that it can't be printed.
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    #[serde(flatten)]
    who: Registration,
    access_token: Option<String>,
    refresh_token: Option<String>,
    /// These are Unix seconds.
    expires_at: Option<f64>,
    earliest_refresh_at: Option<f64>,
    /// Listed, but what it is listed for couldn't be read: the keyring may be locked.
    #[serde(skip)]
    is_missing: bool,
    /// Renewed, but the keyring didn't take it yet.
    #[serde(skip)]
    is_unsaved: bool,
}

impl Record {
    /// `secret-tool` cuts a secret at 8192 bytes without a word. The access token can be had again, so
    /// that is what goes if they don't both fit.
    fn to_secret(&self) -> Result<String, String> {
        let whole = serde_json::to_string(self).map_err(|e| e.to_string())?;
        if whole.len() < 8192 || self.refresh_token.is_none() {
            return Ok(whole);
        }
        serde_json::to_string(&Self { access_token: None, ..self.clone() }).map_err(|e| e.to_string())
    }
}

#[derive(Default)]
struct State {
    /// In the order they were added.
    records: Vec<Record>,
    has_index: bool,
    /// The index as it was last read or written.
    index: String,
    /// For each account, set when its sign-in ends or is replaced, which ends its requests.
    ends: HashMap<String, Cancel>,
    /// Who waits for the one renewal of each account.
    renewals: HashMap<String, Vec<Sender<Result<String, Fault>>>>,
    /// The latest sign-in, which ends the others.
    attempt: u64,
    catalogs: HashMap<String, (Instant, Vec<Model>)>,
    usage_limits: HashMap<String, (Instant, String)>,
}

impl State {
    fn record(&mut self, id: &str) -> Option<&mut Record> {
        self.records.iter_mut().find(|record| record.who.client_id == id)
    }

    /// Ends what was going on for an account.
    fn end(&mut self, id: &str) {
        if let Some(end) = self.ends.remove(id) {
            end.cancel();
        }
        self.renewals.remove(id);
        self.catalogs.remove(id);
        self.usage_limits.remove(id);
    }
}

pub struct Session {
    keyring: Box<dyn Keyring>,
    auth: String,
    pub api: String,
    now: Box<dyn Fn() -> f64 + Send + Sync>,
    state: Mutex<State>,
}

static SHARED: LazyLock<Arc<Session>> = LazyLock::new(|| {
    let now = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64();
    // Tests mustn't reach the real keyring or OpenAI, even by mistake.
    #[cfg(test)]
    return Arc::new(Session::new(
        Box::<super::stand::Memory>::default(),
        "http://127.0.0.1:9",
        "http://127.0.0.1:9",
        Box::new(now),
    ));
    #[cfg(not(test))]
    Arc::new(Session::new(Box::new(Desktop), AUTH, API, Box::new(now)))
});

/// Permission to ask as an account.
pub struct Pass {
    pub account: String,
    pub token: String,
    /// Set when the account is signed out.
    pub ended: Cancel,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: Option<String>,
    refresh_token: Option<String>,
    id_token: Option<String>,
    token_type: Option<String>,
    expires_in: Option<f64>,
    scope: Option<String>,
    earliest_refresh_at: Option<f64>,
}

impl Tokens {
    fn scopes(&self) -> Option<Vec<String>> {
        Some(self.scope.as_ref()?.split_whitespace().map(str::to_owned).collect())
    }
}

enum TokenFault {
    /// The server's short code; what else it says may repeat a token.
    Code(String),
    Other(Error),
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    jwks_uri: String,
    revocation_endpoint: Option<String>,
}

#[derive(Debug)]
struct Identity {
    subject: String,
    email: Option<String>,
    name: Option<String>,
}

enum Attempt {
    SignedIn(Registration),
    /// The code couldn't be used. It was for this client id, which can be used again.
    BadCode(String),
}

/// Runs `work` with something to make requests with, which fail as soon as one of `stops` is set.
pub fn with_http<T>(limit: Duration, stops: &[&Cancel], work: impl FnOnce(&ureq::Agent) -> T) -> T {
    let http: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        // Tokens go where they were sent, and nowhere else.
        .max_redirects(0)
        .user_agent(concat!("Kandong/", env!("CARGO_PKG_VERSION"), " (Linux)"))
        .timeout_resolve(Some(Duration::from_secs(10)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(limit))
        .build()
        .into();
    thread::scope(|scope| {
        let (_working, finished) = channel::<()>();
        let watched = http.clone();
        scope.spawn(move || {
            while let Err(RecvTimeoutError::Timeout) = finished.recv_timeout(Duration::from_millis(50)) {
                if stops.iter().any(|stop| stop.is_cancelled()) {
                    return watched.shutdown();
                }
            }
        });
        work(&http)
    })
}

/// `name=value&…`, with everything but letters, digits and `-._~` escaped.
fn form(fields: &[(&str, &str)]) -> String {
    let escape = |text: &str| -> String {
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte);
        text.bytes().map(|byte| if plain(byte) { char::from(byte).to_string() } else { format!("%{byte:02X}") }).collect()
    };
    fields.iter().map(|(name, value)| format!("{}={}", escape(name), escape(value))).collect::<Vec<_>>().join("&")
}

fn random() -> Result<String, Error> {
    let bytes: [u8; 32] =
        rand::generate(&rand::SystemRandom::new()).map_err(|_| failed("Secure sign-in could not be started."))?.expose();
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Session {
    pub fn shared() -> Arc<Self> {
        SHARED.clone()
    }

    /// `auth` and `api` are where OpenAI is, without a slash at the end.
    pub fn new(keyring: Box<dyn Keyring>, auth: &str, api: &str, now: Box<dyn Fn() -> f64 + Send + Sync>) -> Self {
        Self { keyring, auth: auth.into(), api: api.into(), now, state: Mutex::default() }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // MARK: The keyring

    /// Reads what hasn't been read yet. A locked keyring looks the same as an empty one, so whatever
    /// wasn't there is looked for again each time.
    fn load(&self, state: &mut State) -> Result<(), Error> {
        let unreadable = |_| failed("The ChatGPT accounts in your keyring can't be read.");
        if !state.has_index
            && let Some(index) = self.keyring.get(INDEX)
        {
            let listed: Vec<Registration> = serde_json::from_str(&index).map_err(unreadable)?;
            for who in listed {
                if state.record(&who.client_id).is_none() {
                    let is_missing = who.is_signed_in;
                    state.records.push(Record {
                        who,
                        access_token: None,
                        refresh_token: None,
                        expires_at: None,
                        earliest_refresh_at: None,
                        is_missing,
                        is_unsaved: false,
                    });
                }
            }
            (state.index, state.has_index) = (index, true);
        }
        for record in state.records.iter_mut().filter(|record| record.is_missing) {
            if let Some(secret) = self.keyring.get(&record.who.key()) {
                let saved: Record = serde_json::from_str(&secret).map_err(unreadable)?;
                if saved.who.client_id == record.who.client_id {
                    *record = saved;
                }
            }
        }
        Ok(())
    }

    fn write(&self, account: &str, label: &str, secret: &str) -> Result<(), Error> {
        self.keyring.set(account, label, secret).map_err(|e| {
            Error::Failed(format!("Couldn't keep the ChatGPT sign-in in your keyring. Unlock it and try again. ({e})"))
        })
    }

    fn write_index(&self, state: &mut State) -> Result<(), Error> {
        let list: Vec<&Registration> = state.records.iter().map(|record| &record.who).collect();
        let index = serde_json::to_string(&list).map_err(|e| Error::Failed(e.to_string()))?;
        if index != state.index {
            self.write(INDEX, "Kandong: ChatGPT accounts", &index)?;
            state.index = index;
        }
        Ok(())
    }

    /// Saves a sign-in, then uses it: one the keyring doesn't take changes nothing. All of it is one
    /// secret, so it is never half old and half new.
    fn save(&self, state: &mut State, record: Record) -> Result<(), Error> {
        let id = record.who.client_id.clone();
        let key = record.who.key();
        let secret = record.to_secret().map_err(Error::Failed)?;
        self.write(&key, &format!("Kandong: ChatGPT sign-in, {}", record.who.label), &secret)?;
        // That unlocked the keyring, so an index that wasn't found before is there now if there is one,
        // and isn't written over.
        self.load(state)?;
        if let Some(old) = state.record(&id) {
            *old = record;
            // The index is only for listing it, and it is listed: the secret says the rest.
            _ = self.write_index(state);
            return Ok(());
        }
        state.records.push(record);
        self.write_index(state).inspect_err(|_| {
            state.records.pop();
            self.keyring.delete(&key);
        })
    }

    /// Takes an account's tokens out of the keyring. The index must no longer say it is signed in by
    /// then, so that one the keyring kept isn't used after a restart.
    fn delete(&self, state: &mut State, key: &str) -> Result<(), Error> {
        let listed = self.write_index(state);
        self.keyring.delete(key);
        listed?;
        if self.keyring.get(key).is_some() {
            return Err(failed("Couldn't remove the ChatGPT sign-in from your keyring. Unlock it and try again."));
        }
        Ok(())
    }

    /// Tells OpenAI this computer from the user's others.
    fn host(&self) -> Result<String, Error> {
        if let Some(host) = self.keyring.get(HOST) {
            return Ok(host);
        }
        let host = format!("urn:uuid:{}", gtk::glib::uuid_string_random());
        self.write(HOST, "Kandong: this computer's id for ChatGPT", &host)?;
        Ok(host)
    }

    pub fn accounts(&self) -> Result<Vec<Registration>, Error> {
        let mut state = self.state();
        self.load(&mut state)?;
        Ok(state.records.iter().map(|record| record.who.clone()).collect())
    }

    // MARK: What OpenAI last said of an account

    /// Its models, if they were asked for a short while ago.
    pub fn catalog(&self, account: &str) -> Option<Vec<Model>> {
        let state = self.state();
        let (asked, models) = state.catalogs.get(account)?;
        (asked.elapsed() < Duration::from_secs(300)).then(|| models.clone())
    }

    pub fn keep_catalog(&self, pass: &Pass, models: &[Model]) {
        let mut state = self.state();
        if !pass.ended.is_cancelled() {
            state.catalogs.insert(pass.account.clone(), (Instant::now(), models.to_vec()));
        }
    }

    /// Why it can't be used, if its plan ran out in the last minute. Until then it isn't asked again,
    /// or every part of a long text would be.
    pub fn usage_limit(&self, account: &str) -> Option<String> {
        let state = self.state();
        let (hit, message) = state.usage_limits.get(account)?;
        (hit.elapsed() < Duration::from_secs(60)).then(|| message.clone())
    }

    pub fn keep_usage_limit(&self, pass: &Pass, message: &str) {
        self.state().usage_limits.insert(pass.account.clone(), (Instant::now(), message.into()));
    }

    // MARK: Using an account

    /// A token that is good for a while, renewed if need be. `None` is the first account.
    pub fn pass(self: &Arc<Self>, account: Option<&str>, cancel: &Cancel) -> Result<Pass, Fault> {
        let mut state = self.state();
        self.load(&mut state)?;
        let id = account.map(str::to_owned).or(state.records.first().map(|record| record.who.client_id.clone()));
        let account = id.ok_or(Fault::SignedOut)?;
        let record = state.record(&account).ok_or(Fault::SignedOut)?;
        if !record.who.is_signed_in || record.is_missing {
            return Err(Fault::SignedOut);
        }
        if !record.who.has_plan() {
            return Err(Fault::NoPlan);
        }
        let mut record = record.clone();
        if record.is_unsaved {
            record.is_unsaved = false;
            _ = self.save(&mut state, record.clone());
        }
        let ended = state.ends.entry(account.clone()).or_default().clone();
        let now = (self.now)();
        let lasts = |seconds: f64| record.access_token.clone().filter(|_| record.expires_at.is_some_and(|at| at > now + seconds));
        if let Some(token) = lasts(60.0) {
            return Ok(Pass { account, token, ended });
        }
        if record.earliest_refresh_at.is_some_and(|at| at > now) {
            let token = lasts(0.0).ok_or_else(|| failed("ChatGPT can't renew this sign-in yet. Try again shortly."))?;
            return Ok(Pass { account, token, ended });
        }
        let refresh_token = record.refresh_token.clone().filter(|token| !token.is_empty()).ok_or(Fault::SignedOut)?;

        // A refresh token works once, so whoever comes first renews it for all of them. That goes on if
        // they stop waiting: the old token may be used up already, and the reply has the new one.
        let (to, renewed) = channel();
        let waiting = state.renewals.entry(account.clone()).or_default();
        waiting.push(to);
        if waiting.len() == 1 {
            let (session, ended) = (self.clone(), ended.clone());
            thread::spawn(move || session.renew(record, &refresh_token, &ended));
        }
        drop(state);
        loop {
            match renewed.recv_timeout(Duration::from_millis(50)) {
                Ok(token) => return Ok(Pass { account, token: token?, ended }),
                Err(RecvTimeoutError::Timeout) => cancel.check()?,
                // Signed out, or in again.
                Err(RecvTimeoutError::Disconnected) => return Err(Fault::SignedOut),
            }
        }
    }

    fn renew(&self, mut record: Record, refresh_token: &str, ended: &Cancel) {
        let id = record.who.client_id.clone();
        let fields =
            [("grant_type", "refresh_token"), ("client_id", &id), ("refresh_token", refresh_token), ("resource", RESOURCE)];
        let response = self.exchange(&fields, true, &Cancel::default());

        let mut state = self.state();
        if ended.is_cancelled() {
            let is_signed_out = state.record(&id).is_none();
            drop(state);
            // The sign-out didn't know of this token.
            if let (Ok(Tokens { refresh_token: Some(token), .. }), true) = (response, is_signed_out) {
                _ = self.revoke(&id, &token);
            }
            return;
        }
        let result = match response {
            Ok(tokens) if tokens.refresh_token.as_ref().is_none_or(String::is_empty) => {
                Err(failed("ChatGPT did not return renewable credentials. Reconnect it.").into())
            }
            Ok(tokens) => {
                if let Some(scopes) = tokens.scopes() {
                    record.who.scopes = scopes;
                }
                record.expires_at = tokens.expires_in.map(|seconds| (self.now)() + seconds);
                record.earliest_refresh_at = tokens.earliest_refresh_at;
                (record.access_token, record.refresh_token) = (tokens.access_token, tokens.refresh_token);
                let token = record.access_token.clone().unwrap_or_default();
                let has_plan = record.who.has_plan();
                // The old token is used up. If the keyring doesn't take the new one, it is kept here and
                // tried again at the next request.
                if self.save(&mut state, record.clone()).is_err()
                    && let Some(old) = state.record(&id)
                {
                    *old = Record { is_unsaved: true, ..record };
                }
                if has_plan { Ok(token) } else { Err(Fault::NoPlan) }
            }
            Err(TokenFault::Code(code)) if is_used_up(&code) => {
                if let Some(old) = state.record(&id) {
                    old.who.is_signed_in = false;
                    (old.access_token, old.refresh_token) = (None, None);
                    (old.expires_at, old.earliest_refresh_at, old.is_unsaved) = (None, None, false);
                }
                _ = self.delete(&mut state, &record.who.key());
                // Those waiting hear why, as they go.
                let waiting = state.renewals.remove(&id).unwrap_or_default();
                state.end(&id);
                return waiting.iter().for_each(|to| _ = to.send(Err(Fault::SignedOut)));
            }
            Err(TokenFault::Code(_)) => Err(failed("ChatGPT could not renew this sign-in. Try again, or reconnect it.").into()),
            Err(TokenFault::Other(error)) => Err(error.into()),
        };
        for to in state.renewals.remove(&id).unwrap_or_default() {
            _ = to.send(result.clone());
        }
    }

    /// Waits for renewals under way, so quitting doesn't lose a token OpenAI has already replaced.
    pub fn finish() {
        let Some(session) = LazyLock::get(&SHARED) else { return };
        let start = Instant::now();
        while !session.state().renewals.is_empty() && start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(20));
        }
    }

    // MARK: Signing in

    /// Signs in to a new account, or to `account` again. Nothing saved changes unless all of it works.
    pub fn sign_in(&self, account: Option<&str>, cancel: &Cancel, open_browser: &dyn Fn(&str)) -> Result<Registration, Error> {
        let previous = {
            let mut state = self.state();
            self.load(&mut state)?;
            state.attempt += 1;
            account.and_then(|id| state.record(id).map(|record| record.who.clone()))
        };
        let client = previous.as_ref().map(|who| who.client_id.clone());
        match self.attempt(previous.as_ref(), client.as_deref(), cancel, open_browser)? {
            Attempt::SignedIn(who) => Ok(who),
            // A code works once. Asked for again once, with new secrets and the client id it was for.
            Attempt::BadCode(client) => match self.attempt(previous.as_ref(), Some(&client), cancel, open_browser)? {
                Attempt::SignedIn(who) => Ok(who),
                Attempt::BadCode(_) => Err(failed("ChatGPT could not authorize this sign-in. Try again.")),
            },
        }
    }

    fn attempt(
        &self,
        previous: Option<&Registration>,
        client: Option<&str>,
        cancel: &Cancel,
        open_browser: &dyn Fn(&str),
    ) -> Result<Attempt, Error> {
        // Whether this sign-in still counts: not once it is cancelled, another has begun, the account it
        // is for was signed out, or ten minutes went by.
        let (number, ends) = {
            let mut state = self.state();
            if let Some(id) = client {
                state.ends.entry(id.to_owned()).or_default();
            }
            (state.attempt, state.ends.clone())
        };
        let start = (self.now)();
        let check = |state: &State, id: Option<&str>| {
            cancel.check()?;
            let is_ended = id.or(client).and_then(|id| ends.get(id)).is_some_and(Cancel::is_cancelled);
            if state.attempt != number || is_ended {
                return Err(Error::Cancelled);
            }
            if (self.now)() - start >= SIGN_IN_LIMIT.as_secs_f64() {
                return Err(failed("ChatGPT sign-in expired. Try again."));
            }
            Ok(())
        };

        let listener = Loopback::new(0, CALLBACK)?;
        let redirect = format!("http://127.0.0.1:{}{CALLBACK}", listener.port());
        let (verifier, state, nonce) = (random()?, random()?, random()?);
        let challenge = URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, verifier.as_bytes()));
        let host = self.host()?;
        let mut query = vec![
            ("client_id", client.unwrap_or(NEW_CLIENT)),
            ("ext_agent_host_id", &host),
            ("response_type", "code"),
            ("redirect_uri", &redirect),
            ("scope", SCOPES),
            ("resource", RESOURCE),
            ("state", &state),
            ("nonce", &nonce),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ];
        if let Some(previous) = previous {
            // Not `id_token_hint`, which the Mac also sends: here the address ends up in the browser's
            // arguments, where other programs can read it.
            if let Some(email) = &previous.email {
                query.push(("login_hint", email));
            }
            if !previous.has_plan() {
                query.push(("prompt", "consent"));
            }
        } else if client.is_none() {
            query.push(("agent_name_hint", "Kandong"));
        }
        open_browser(&format!("{}/api/accounts/authorize?{}", self.auth, form(&query)));
        check(&self.state(), None)?;

        let callback = listener.wait(SIGN_IN_LIMIT, cancel, |query| query.get("state") == Some(&state))?;
        drop(listener);
        check(&self.state(), None)?;
        let issued = check_callback(&callback, &state, client)?;
        let fields = [
            ("grant_type", "authorization_code"),
            ("client_id", &*issued),
            ("code", &callback["code"]),
            ("code_verifier", &verifier),
            ("redirect_uri", &redirect),
            ("resource", RESOURCE),
        ];
        let tokens = self.exchange(&fields, false, cancel);
        check(&self.state(), Some(&issued))?;
        let tokens = match tokens {
            Ok(tokens) => tokens,
            Err(TokenFault::Code(code)) if code == "invalid_grant" => return Ok(Attempt::BadCode(issued)),
            Err(TokenFault::Code(_)) => return Err(failed("ChatGPT could not authorize this sign-in. Try again.")),
            Err(TokenFault::Other(error)) => return Err(error),
        };
        let identity = self.identity(tokens.id_token.as_deref().ok_or_else(unverified)?, &issued, &nonce, cancel)?;

        let mut state = self.state();
        check(&state, Some(&issued))?;
        // An account is always the same person's, also when it is found by adding one.
        let is_other = |who: &Registration| who.subject != identity.subject || who.issuer != self.auth;
        if previous.is_some_and(is_other) || state.record(&issued).is_some_and(|known| is_other(&known.who)) {
            return Err(unverified());
        }
        // The end of the id tells apart two with the same email.
        let suffix: String = issued.chars().skip(issued.chars().count().saturating_sub(8)).collect();
        let name = identity.email.clone().or(identity.name).unwrap_or_else(|| "ChatGPT account".into());
        let who = Registration {
            client_id: issued.clone(),
            issuer: self.auth.clone(),
            subject: identity.subject,
            email: identity.email,
            label: previous.map_or_else(|| format!("{name} · {suffix}"), |previous| previous.label.clone()),
            scopes: tokens.scopes().unwrap_or_default(),
            is_signed_in: true,
        };
        let record = Record {
            who: who.clone(),
            expires_at: tokens.expires_in.map(|seconds| (self.now)() + seconds),
            earliest_refresh_at: tokens.earliest_refresh_at,
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            is_missing: false,
            is_unsaved: false,
        };
        self.save(&mut state, record)?;
        state.end(&issued);
        Ok(Attempt::SignedIn(who))
    }

    /// Who an ID token is for, once its signature and every claim are checked.
    fn identity(&self, token: &str, client: &str, nonce: &str, cancel: &Cancel) -> Result<Identity, Error> {
        let parts: Vec<&str> = token.split('.').collect();
        let [header, payload, signature] = parts[..] else { return Err(unverified()) };
        let decode = |part: &str| URL_SAFE_NO_PAD.decode(part).map_err(|_| unverified());
        let json = |part: &str| serde_json::from_slice::<Value>(&decode(part)?).map_err(|_| unverified());
        let (header, claims, signature) = (json(header)?, json(payload)?, decode(signature)?);
        let key_id = header["kid"].as_str().filter(|_| header["alg"] == "RS256").ok_or_else(unverified)?;

        let keys = self.get(&self.discovery(cancel)?.jwks_uri, cancel)?;
        let fits = |key: &&Value, name: &str, value: &str| key[name].is_null() || key[name] == value;
        let key = keys["keys"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|key| key["kid"] == key_id && key["kty"] == "RSA" && fits(key, "alg", "RS256") && fits(key, "use", "sig"));
        let number = |name: &str| {
            let bytes = decode(key?[name].as_str()?).ok()?;
            Some(bytes.into_iter().skip_while(|byte| *byte == 0).collect::<Vec<u8>>())
        };
        let (Some(n), Some(e)) = (number("n"), number("e")) else { return Err(unverified()) };
        let signed = &token.as_bytes()[..token.rfind('.').unwrap_or_default()];
        // This also refuses a key of less than 2048 bits.
        signature::RsaPublicKeyComponents { n, e }
            .verify(&signature::RSA_PKCS1_2048_8192_SHA256, signed, &signature)
            .map_err(|_| unverified())?;
        check_claims(&claims, &self.auth, client, nonce, (self.now)())
    }

    // MARK: Signing out

    /// Forgets an account here at once, then tells OpenAI to forget it too.
    pub fn sign_out(&self, account: &str) -> Result<(), Error> {
        let (token, kept) = {
            let mut state = self.state();
            self.load(&mut state)?;
            let Some(at) = state.records.iter().position(|record| record.who.client_id == account) else { return Ok(()) };
            state.end(account);
            let record = state.records.remove(at);
            (record.refresh_token, self.delete(&mut state, &record.who.key()))
        };
        let revoked = token.is_none_or(|token| self.revoke(account, &token));
        match (kept, revoked) {
            (kept, true) => kept,
            (Ok(()), false) => Err(failed(
                "You are signed out on this computer, but ChatGPT didn't confirm it. Disconnect Kandong in ChatGPT Settings if needed.",
            )),
            (Err(_), false) => Err(failed(
                "Kandong has stopped using this account, but couldn't remove it from your keyring, and ChatGPT didn't confirm the sign-out. Disconnect Kandong in ChatGPT Settings.",
            )),
        }
    }

    /// Whether OpenAI said that a refresh token no longer works.
    fn revoke(&self, client: &str, token: &str) -> bool {
        let never = Cancel::default();
        let Ok(Discovery { revocation_endpoint: Some(url), .. }) = self.discovery(&never) else { return false };
        if !self.is_trusted(&url) {
            return false;
        }
        for wait in [250, 500, 0] {
            match self.post(&url, &[("token", token), ("token_type_hint", "refresh_token"), ("client_id", client)], &never) {
                Ok((200, _)) => return true,
                Ok((..500, _)) => return false,
                _ => thread::sleep(Duration::from_millis(wait)),
            }
        }
        false
    }

    // MARK: OpenAI's sign-in server

    /// Whether an address the server gave is on the server itself. The slash ends its name and port.
    fn is_trusted(&self, url: &str) -> bool {
        url.strip_prefix(&self.auth).is_some_and(|path| path.starts_with('/'))
    }

    fn discovery(&self, cancel: &Cancel) -> Result<Discovery, Error> {
        let found = self.get(&format!("{}/.well-known/openid-configuration", self.auth), cancel)?;
        let discovery: Discovery = serde_json::from_value(found).map_err(|_| unverified())?;
        if discovery.issuer == self.auth && self.is_trusted(&discovery.jwks_uri) { Ok(discovery) } else { Err(unverified()) }
    }

    fn get(&self, url: &str, cancel: &Cancel) -> Result<Value, Error> {
        let response = with_http(Duration::from_secs(30), &[cancel], |http| {
            let mut response = http.get(url).call()?;
            Ok::<_, ureq::Error>((response.status().as_u16(), response.body_mut().read_to_vec()?))
        });
        cancel.check()?;
        match response {
            Ok((200, body)) => serde_json::from_slice(&body).map_err(|_| unverified()),
            Ok(_) => Err(unverified()),
            Err(_) => Err(unreachable()),
        }
    }

    fn post(&self, url: &str, fields: &[(&str, &str)], cancel: &Cancel) -> Result<(u16, Vec<u8>), Error> {
        let response = with_http(Duration::from_secs(30), &[cancel], |http| {
            let mut response = http.post(url).header("Content-Type", "application/x-www-form-urlencoded").send(form(fields))?;
            Ok::<_, ureq::Error>((response.status().as_u16(), response.body_mut().read_to_vec()?))
        });
        cancel.check()?;
        response.map_err(|_| unreachable())
    }

    fn exchange(&self, fields: &[(&str, &str)], needs_access: bool, cancel: &Cancel) -> Result<Tokens, TokenFault> {
        let url = format!("{}/api/accounts/oauth/token", self.auth);
        let (status, body) = self.post(&url, fields, cancel).map_err(TokenFault::Other)?;
        if status != 200 {
            let error = serde_json::from_slice::<Value>(&body).map(|body| body["error"].clone()).unwrap_or_default();
            return Err(match error.as_str().or(error["code"].as_str()) {
                Some(code) => TokenFault::Code(code.into()),
                None => {
                    TokenFault::Other(failed("ChatGPT could not renew or authorize this sign-in. Try again, or reconnect it."))
                }
            });
        }
        let incomplete = || TokenFault::Other(failed("ChatGPT returned incomplete credentials. Reconnect it."));
        let tokens: Tokens = serde_json::from_slice(&body).map_err(|_| incomplete())?;
        // A sign-in without the plan has no access token, which is fine until it is to be used.
        if needs_access || tokens.scopes().is_some_and(|scopes| scopes.iter().any(|scope| scope == PLAN)) {
            let is_bearer = tokens.token_type.as_ref().is_some_and(|kind| kind.eq_ignore_ascii_case("Bearer"));
            let lasts = tokens.expires_in.is_some_and(|seconds| seconds.is_finite() && seconds > 0.0);
            if tokens.access_token.as_ref().is_none_or(String::is_empty) || !is_bearer || !lasts {
                return Err(incomplete());
            }
        }
        Ok(tokens)
    }
}

/// Not with the reason, which could have the address in it.
fn unreachable() -> Error {
    failed("ChatGPT could not be reached. Check your connection and try again.")
}

/// Whether a refused renewal means that the refresh token will never work again.
fn is_used_up(code: &str) -> bool {
    const CODES: [&str; 6] = [
        "invalid_grant",
        "invalid_refresh_token",
        "token_expired",
        "refresh_token_expired",
        "refresh_token_invalidated",
        "refresh_token_reused",
    ];
    CODES.contains(&code)
}

/// The client id that the browser's answer is for. `client` is the one asked for, if it wasn't new.
fn check_callback(callback: &HashMap<String, String>, state: &str, client: Option<&str>) -> Result<String, Error> {
    let invalid = || failed("ChatGPT sign-in could not be verified. Try again.");
    let field = |name: &str| callback.get(name).map(String::as_str).filter(|value| !value.is_empty());
    if field("state") != Some(state) {
        return Err(invalid());
    }
    match field("error") {
        Some("access_denied") => return Err(Fault::NoPlan.into()),
        Some(_) => return Err(failed("ChatGPT sign-in did not complete. Try again.")),
        None => {}
    }
    field("code").ok_or_else(invalid)?;
    match (field("client_id"), client) {
        (None, Some(client)) => Ok(client.into()),
        (Some(issued), Some(client)) if issued == client => Ok(client.into()),
        (Some(issued), None) if issued != NEW_CLIENT => Ok(issued.into()),
        _ => Err(invalid()),
    }
}

fn check_claims(claims: &Value, issuer: &str, client: &str, nonce: &str, now: f64) -> Result<Identity, Error> {
    let audiences: Vec<&str> = match &claims["aud"] {
        Value::String(one) => vec![one],
        Value::Array(several) => several.iter().map(Value::as_str).collect::<Option<_>>().unwrap_or_default(),
        _ => vec![],
    };
    // Clocks differ a little.
    let soon = now + 30.0;
    let (expires, issued) = (claims["exp"].as_f64(), claims["iat"].as_f64());
    let is_valid = claims["iss"] == issuer
        && audiences.contains(&client)
        && (audiences.len() == 1 || claims["azp"] == client)
        && expires.is_some_and(|expires| expires > now)
        && issued.is_some_and(|issued| issued <= soon && expires.is_some_and(|expires| issued < expires))
        && (claims.get("nbf").is_none() || claims["nbf"].as_f64().is_some_and(|from| from <= soon))
        && claims["nonce"] == nonce;
    let text = |name: &str| claims[name].as_str().filter(|text| !text.is_empty()).map(str::to_owned);
    match text("sub").filter(|_| is_valid) {
        Some(subject) => Ok(Identity { subject, email: text("email"), name: text("name") }),
        None => Err(unverified()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::stand::{ID, NOW, SCOPES, Stand, encode, sign};
    use super::*;
    use serde_json::json;

    fn sign_in(stand: &Stand, account: Option<&str>) -> Result<Registration, Error> {
        stand.session().sign_in(account, &Cancel::default(), &|url| stand.browse(url))
    }

    fn token(session: &Arc<Session>, account: &str) -> Result<String, Fault> {
        session.pass(Some(account), &Cancel::default()).map(|pass| pass.token)
    }

    #[test]
    fn checks_the_callback() {
        let check = |fields: &[(&str, &str)], client| {
            check_callback(&fields.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect(), "state", client)
        };
        let (state, code) = (("state", "state"), ("code", "code"));
        assert_eq!(check(&[state, code, ("client_id", "issued")], None).unwrap(), "issued");
        assert_eq!(check(&[state, code], Some("saved")).unwrap(), "saved");
        assert!(check(&[("state", "wrong"), code, ("client_id", "issued")], None).is_err());
        assert!(check(&[state, ("code", ""), ("client_id", "issued")], None).is_err());
        assert!(check(&[state, code], None).is_err());
        assert!(check(&[state, code, ("client_id", NEW_CLIENT)], None).is_err());
        assert!(check(&[state, code, ("client_id", "other")], Some("saved")).is_err());
        let denied = ("error", "access_denied");
        assert_eq!(check(&[state, denied], None).unwrap_err(), Fault::NoPlan.into());
        assert_ne!(check(&[("state", "wrong"), denied], None).unwrap_err(), Fault::NoPlan.into());
    }

    #[test]
    fn writes_forms() {
        assert_eq!(form(&[("token", "a+b &x=1/中"), ("id", "a-._~")]), "token=a%2Bb%20%26x%3D1%2F%E4%B8%AD&id=a-._~");
    }

    #[test]
    fn registers_and_keeps_a_sign_in() {
        let stand = Stand::new();
        let who = sign_in(&stand, None).unwrap();
        assert_eq!((who.client_id.as_str(), who.label.as_str()), (ID, "person@example.com · gistered"));
        assert!(who.has_plan());
        let visit = stand.script.lock().unwrap().visits[0].clone();
        assert_eq!((visit["client_id"].as_str(), visit["agent_name_hint"].as_str()), (NEW_CLIENT, "Kandong"));
        assert_eq!((visit["scope"].as_str(), visit["resource"].as_str()), (SCOPES, RESOURCE));
        assert_eq!((visit["response_type"].as_str(), visit["code_challenge_method"].as_str()), ("code", "S256"));
        assert!(visit["redirect_uri"].starts_with("http://127.0.0.1:") && visit["redirect_uri"].ends_with(CALLBACK));
        assert_eq!(visit["ext_agent_host_id"], stand.keyring.secrets.lock().unwrap()[HOST]);
        let sent = &stand.forms("/token")[0];
        assert_eq!((sent["client_id"].as_str(), sent["code"].as_str()), (ID, "callback-code"));
        assert_eq!((&sent["redirect_uri"], sent["resource"].as_str()), (&visit["redirect_uri"], RESOURCE));
        assert_eq!(encode(digest::digest(&digest::SHA256, sent["code_verifier"].as_bytes())), visit["code_challenge"]);

        // Kandong is started again.
        let session = stand.session();
        assert_eq!(session.accounts().unwrap(), [who]);
        assert_eq!(token(&session, ID).unwrap(), "access-secret");
        assert_eq!(session.pass(None, &Cancel::default()).unwrap().account, ID);
        assert_eq!(stand.saved(ID)["refresh_token"], "refresh-secret");
        assert_eq!(stand.saved(ID)["expires_at"], NOW + 3600.0);
        // No token is in what lists them.
        assert!(!stand.keyring.json(INDEX).to_string().contains("secret"));
    }

    #[test]
    fn another_person_does_not_replace_an_account() {
        let stand = Stand::new();
        stand.save(ID, json!({}));
        stand.script.lock().unwrap().subject = "another-user";
        assert_eq!(sign_in(&stand, Some(ID)).unwrap_err(), unverified());
        // Not by adding an account with the same id either.
        assert_eq!(sign_in(&stand, None).unwrap_err(), unverified());
        assert_eq!(stand.saved(ID)["access_token"], "prior-access");
        let visit = &stand.script.lock().unwrap().visits[0];
        assert_eq!((visit["client_id"].as_str(), visit["login_hint"].as_str()), (ID, "person@example.com"));
        assert!(!visit.contains_key("agent_name_hint") && !visit.contains_key("prompt"));
    }

    #[test]
    fn a_sign_in_without_the_plan_is_kept_and_asks_for_consent_next() {
        let stand = Stand::new();
        (stand.script.lock().unwrap().scopes, stand.script.lock().unwrap().has_no_tokens) = ("openid email", true);
        assert!(!sign_in(&stand, None).unwrap().has_plan());
        assert_eq!(token(&stand.session(), ID).unwrap_err(), Fault::NoPlan);
        (stand.script.lock().unwrap().scopes, stand.script.lock().unwrap().has_no_tokens) = (SCOPES, false);
        assert!(sign_in(&stand, Some(ID)).unwrap().has_plan());
        assert_eq!(stand.script.lock().unwrap().visits[1]["prompt"], "consent");
        assert_eq!(token(&stand.session(), ID).unwrap(), "access-secret");
    }

    #[test]
    fn a_code_that_is_refused_is_asked_for_once_more() {
        let stand = Stand::new();
        stand.script.lock().unwrap().bad_codes = 1;
        sign_in(&stand, None).unwrap();
        {
            let visits = &stand.script.lock().unwrap().visits;
            assert_eq!((visits.len(), visits[1]["client_id"].as_str()), (2, ID));
            assert!(!visits[1].contains_key("agent_name_hint"));
            assert!(["state", "nonce", "code_challenge"].iter().all(|name| visits[0][*name] != visits[1][*name]));
        }
        stand.script.lock().unwrap().bad_codes = 5;
        assert!(sign_in(&stand, None).is_err());
        assert_eq!(stand.script.lock().unwrap().visits.len(), 4);
    }

    #[test]
    fn checks_every_claim() {
        let stand = Stand::new();
        for (name, value) in [
            ("iss", json!("https://other.example")),
            ("aud", json!("other")),
            ("aud", json!([ID, "second"])),
            ("aud", json!([ID, 1])),
            ("nonce", json!("other")),
            ("exp", json!(NOW - 1.0)),
            ("exp", json!(true)),
            ("iat", json!(true)),
            ("iat", json!(NOW + 300.0)),
            ("iat", Value::Null),
            ("nbf", json!(true)),
            ("nbf", json!(NOW + 300.0)),
            ("sub", json!("")),
        ] {
            stand.script.lock().unwrap().claims = json!({name: value});
            assert_eq!(sign_in(&stand, None).unwrap_err(), unverified(), "{name}: {value}");
        }
        assert!(stand.session().accounts().unwrap().is_empty());
        stand.script.lock().unwrap().claims = json!({"aud": [ID, "second"], "azp": ID, "nbf": NOW});
        sign_in(&stand, None).unwrap();
    }

    #[test]
    fn checks_the_signature_and_where_the_keys_are() {
        let stand = Stand::new();
        let session = stand.session();
        let issuer = stand.script.lock().unwrap().address.clone();
        let claims = json!({"iss": issuer, "aud": "id", "sub": "user", "iat": NOW, "exp": NOW + 300.0, "nonce": "n"});
        let check = |token: &str| session.identity(token, "id", "n", &Cancel::default());
        let good = sign(&json!({"alg": "RS256", "kid": "key"}), &claims);
        assert_eq!(check(&good).unwrap().subject, "user");

        let parts: Vec<&str> = good.split('.').collect();
        let mut other = claims.clone();
        other["sub"] = json!("someone else");
        for bad in [
            format!("{}.{}.{}", parts[0], parts[1], encode([0; 256])),
            format!("{}.{}.{}", parts[0], encode(other.to_string()), parts[2]),
            format!("{}.{}.", parts[0], parts[1]),
            format!("{}.{}", parts[0], parts[1]),
            format!("{good}.x"),
            sign(&json!({"alg": "none", "kid": "key"}), &claims),
            sign(&json!({"alg": "HS256", "kid": "key"}), &claims),
            sign(&json!({"alg": "RS256"}), &claims),
            sign(&json!({"alg": "RS256", "kid": "unknown"}), &claims),
            sign(&json!({"alg": "RS256", "kid": "other"}), &claims),
        ] {
            assert_eq!(check(&bad).unwrap_err(), unverified(), "{bad}");
        }
        stand.script.lock().unwrap().keys_at = Some("https://elsewhere.example/keys");
        assert!(check(&good).is_err());
        stand.script.lock().unwrap().keys_at = None;
        stand.script.lock().unwrap().issuer = Some("https://elsewhere.example");
        assert!(check(&good).is_err());
        let real = Session::new(Box::new(stand.keyring), AUTH, API, Box::new(|| NOW));
        assert!(real.is_trusted("https://auth.openai.com/keys"));
        for bad in
            ["http://auth.openai.com/keys", "https://auth.openai.com.evil.example/", "https://auth.openai.com@evil.example/"]
        {
            assert!(!real.is_trusted(bad), "{bad}");
        }
    }

    #[test]
    fn requests_at_once_share_one_renewal() {
        let stand = Stand::new();
        stand.save(ID, json!({"expires_at": NOW - 10.0}));
        stand.script.lock().unwrap().delay = Duration::from_millis(200);
        let session = stand.session();
        thread::scope(|scope| {
            // One that stops waiting doesn't stop the renewal.
            let cancel = Cancel::default();
            cancel.cancel();
            assert_eq!(session.pass(Some(ID), &cancel).err(), Some(Fault::Other(Error::Cancelled)));
            let asked: Vec<_> = (0..12).map(|_| scope.spawn(|| token(&session, ID))).collect();
            asked.into_iter().for_each(|asked| assert_eq!(asked.join().unwrap().unwrap(), "access-secret"));
        });
        let sent = stand.forms("/token");
        assert_eq!(sent.len(), 1);
        assert_eq!((sent[0]["grant_type"].as_str(), sent[0]["refresh_token"].as_str()), ("refresh_token", "prior-refresh"));
        assert_eq!((sent[0]["client_id"].as_str(), sent[0].get("scope")), (ID, None));
        assert_eq!(stand.saved(ID)["refresh_token"], "refresh-secret");
        assert_eq!(stand.saved(ID)["is_signed_in"], true);
    }

    #[test]
    fn a_renewed_token_outlives_a_locked_keyring() {
        let stand = Stand::new();
        stand.save(ID, json!({"expires_at": NOW - 10.0}));
        let session = stand.session();
        session.accounts().unwrap();
        *stand.keyring.is_locked.lock().unwrap() = true;
        assert_eq!(token(&session, ID).unwrap(), "access-secret");
        assert_eq!(stand.saved(ID)["refresh_token"], "prior-refresh");
        *stand.keyring.is_locked.lock().unwrap() = false;
        assert_eq!(token(&session, ID).unwrap(), "access-secret");
        assert_eq!(stand.saved(ID)["refresh_token"], "refresh-secret");
        assert_eq!(stand.forms("/token").len(), 1);
    }

    #[test]
    fn does_not_renew_too_early() {
        let stand = Stand::new();
        stand.save(ID, json!({"expires_at": NOW + 20.0, "earliest_refresh_at": NOW + 30.0}));
        let session = stand.session();
        assert_eq!(token(&session, ID).unwrap(), "prior-access");
        *stand.now.lock().unwrap() += 25.0;
        assert!(matches!(token(&session, ID), Err(Fault::Other(_))));
        assert!(stand.forms("/token").is_empty());
        *stand.now.lock().unwrap() += 10.0;
        assert_eq!(token(&session, ID).unwrap(), "access-secret");
    }

    #[test]
    fn only_a_used_up_token_ends_a_sign_in() {
        for (code, is_over) in [("temporarily_unavailable", false), ("refresh_token_reused", true)] {
            let stand = Stand::new();
            stand.save(ID, json!({"expires_at": NOW - 10.0}));
            stand.script.lock().unwrap().token_error = Some(code);
            let session = stand.session();
            let error = token(&session, ID).unwrap_err();
            assert_eq!(error == Fault::SignedOut, is_over);
            assert!(!Error::from(error).to_string().contains("secret"));
            assert_eq!(stand.saved(ID).is_null(), is_over);
            // It stays listed, and can be signed in to again with the same id.
            let session = stand.session();
            assert_eq!(session.accounts().unwrap()[0].is_signed_in, !is_over);
            stand.script.lock().unwrap().token_error = None;
            assert_eq!(sign_in(&stand, Some(ID)).unwrap().client_id, ID);
            assert_eq!(stand.script.lock().unwrap().visits[0]["client_id"], ID);
        }
    }

    #[test]
    fn signs_out_here_even_if_openai_does_not_confirm_it() {
        let stand = Stand::new();
        stand.save(ID, json!({}));
        stand.save("oaiapp_other", json!({}));
        stand.script.lock().unwrap().revoke_status = 503;
        let session = stand.session();
        let pass = session.pass(Some(ID), &Cancel::default()).unwrap();
        assert!(session.sign_out(ID).unwrap_err().to_string().contains("ChatGPT Settings"));
        assert!(pass.ended.is_cancelled());
        let sent = stand.forms("/revoke");
        assert_eq!(sent.len(), 3);
        assert_eq!((sent[0]["token"].as_str(), sent[0]["client_id"].as_str()), ("prior-refresh", ID));
        assert_eq!(sent[0]["token_type_hint"], "refresh_token");
        assert!(stand.saved(ID).is_null());
        for session in [session, stand.session()] {
            assert_eq!(session.accounts().unwrap().len(), 1);
            assert_eq!(token(&session, ID).unwrap_err(), Fault::SignedOut);
            assert_eq!(token(&session, "oaiapp_other").unwrap(), "prior-access");
        }
        stand.script.lock().unwrap().revoke_status = 200;
        stand.session().sign_out("oaiapp_other").unwrap();
        // And in again, as someone new.
        assert_eq!(sign_in(&stand, Some(ID)).unwrap().client_id, ID);
        assert_eq!(stand.script.lock().unwrap().visits[0]["client_id"], NEW_CLIENT);
    }

    #[test]
    fn a_sign_out_during_a_renewal_revokes_the_new_token_too() {
        let stand = Stand::new();
        stand.save(ID, json!({"expires_at": NOW - 10.0}));
        stand.script.lock().unwrap().delay = Duration::from_millis(300);
        let session = stand.session();
        thread::scope(|scope| {
            let asked = scope.spawn(|| token(&session, ID));
            while stand.forms("/token").is_empty() {
                thread::sleep(Duration::from_millis(5));
            }
            session.sign_out(ID).unwrap();
            assert_eq!(asked.join().unwrap().unwrap_err(), Fault::SignedOut);
        });
        let start = Instant::now();
        while stand.forms("/revoke").len() < 2 && start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(20));
        }
        let revoked: Vec<String> = stand.forms("/revoke").iter().map(|form| form["token"].clone()).collect();
        assert!(revoked.contains(&"prior-refresh".into()) && revoked.contains(&"refresh-secret".into()), "{revoked:?}");
        assert!(stand.saved(ID).is_null());
    }

    #[test]
    fn a_locked_keyring_changes_nothing() {
        let stand = Stand::new();
        stand.save(ID, json!({}));
        let session = stand.session();
        session.accounts().unwrap();
        *stand.keyring.is_locked.lock().unwrap() = true;
        assert!(session.sign_in(Some(ID), &Cancel::default(), &|url| stand.browse(url)).is_err());
        assert_eq!(token(&session, ID).unwrap(), "prior-access");
        // Signing out still stops it here, and tells OpenAI.
        assert!(session.sign_out(ID).is_err());
        assert_eq!(token(&session, ID).unwrap_err(), Fault::SignedOut);
        assert_eq!(stand.forms("/revoke").len(), 1);

        // Locked when it starts, and unlocked to save the new sign-in: the others are still listed.
        let late = stand.session();
        assert!(late.accounts().unwrap().is_empty());
        *stand.keyring.is_locked.lock().unwrap() = false;
        let who = Registration { client_id: "new".into(), ..sign_in(&Stand::new(), None).unwrap() };
        let mut record: Record = serde_json::from_value(stand.saved(ID)).unwrap();
        record.who = who;
        late.save(&mut late.state(), record).unwrap();
        assert_eq!(stand.keyring.json(INDEX).as_array().unwrap().len(), 2);
    }

    #[test]
    fn a_long_record_keeps_its_refresh_token() {
        let stand = Stand::new();
        stand.script.lock().unwrap().access_token = "x".repeat(8000);
        sign_in(&stand, None).unwrap();
        assert_eq!(
            (&stand.saved(ID)["access_token"], &stand.saved(ID)["refresh_token"]),
            (&Value::Null, &json!("refresh-secret"))
        );
        assert_eq!(token(&stand.session(), ID).unwrap().len(), 8000);
    }

    #[test]
    fn stops_signing_in() {
        let stand = Stand::new();
        stand.save(ID, json!({}));
        let session = stand.session();
        // Cancelled while the browser is open, which closes the port.
        let cancel = Cancel::default();
        let port = Mutex::new(String::new());
        let opened = |url: &str| {
            *port.lock().unwrap() = url.split("127.0.0.1%3A").nth(1).unwrap()[..5].trim_end_matches('%').to_owned();
            cancel.cancel();
        };
        assert_eq!(session.sign_in(None, &cancel, &opened).unwrap_err(), Error::Cancelled);
        assert!(std::net::TcpStream::connect(format!("127.0.0.1:{}", port.lock().unwrap())).is_err());
        // Too late.
        let late = |url: &str| {
            *stand.now.lock().unwrap() += 601.0;
            stand.browse(url);
        };
        assert!(session.sign_in(None, &Cancel::default(), &late).unwrap_err().to_string().contains("expired"));
        // Another one began, or the account was signed out.
        let again = |_: &str| session.state().attempt += 1;
        assert_eq!(session.sign_in(None, &Cancel::default(), &again).unwrap_err(), Error::Cancelled);
        // The user said no.
        let denied = |url: &str| stand.answer(url, &[("error", "access_denied")]);
        assert_eq!(session.sign_in(None, &Cancel::default(), &denied).unwrap_err(), Fault::NoPlan.into());
        assert!(stand.forms("/token").is_empty());
        assert_eq!(stand.saved(ID)["access_token"], "prior-access");
        let out = |_: &str| session.sign_out(ID).unwrap();
        assert_eq!(session.sign_in(Some(ID), &Cancel::default(), &out).unwrap_err(), Error::Cancelled);
    }
}
