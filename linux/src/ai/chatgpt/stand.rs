//! Stand-ins for OpenAI, the browser and the keyring, for tests. Nothing leaves this computer.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::{rand, rsa, signature};
use serde_json::{Value, json};

use super::session::{Keyring, Session};

pub const NOW: f64 = 2_000_000_000.0;
pub const ID: &str = "oaiapp_registered";
pub const SCOPES: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";

#[derive(Clone, Default)]
pub struct Memory {
    pub secrets: Arc<Mutex<HashMap<String, String>>>,
    /// Whether it is locked, and the user won't unlock it.
    pub is_locked: Arc<Mutex<bool>>,
}

impl Memory {
    pub fn json(&self, account: &str) -> Value {
        self.secrets.lock().unwrap().get(account).map_or(Value::Null, |secret| serde_json::from_str(secret).unwrap())
    }
}

impl Keyring for Memory {
    fn get(&self, account: &str) -> Option<String> {
        if *self.is_locked.lock().unwrap() { None } else { self.secrets.lock().unwrap().get(account).cloned() }
    }

    fn set(&self, account: &str, _: &str, secret: &str) -> Result<(), String> {
        if *self.is_locked.lock().unwrap() {
            return Err("locked".into());
        }
        // As `secret-tool` does.
        let secret = secret.get(..8192).unwrap_or(secret);
        self.secrets.lock().unwrap().insert(account.into(), secret.into());
        Ok(())
    }

    fn delete(&self, account: &str) {
        if !*self.is_locked.lock().unwrap() {
            self.secrets.lock().unwrap().remove(account);
        }
    }
}

/// Made anew for each run, so there is no private key in the repository.
static KEY: LazyLock<rsa::KeyPair> = LazyLock::new(|| {
    let make = ["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-outform", "DER"];
    let made = Command::new("openssl").args(make).output().expect("these tests need openssl");
    // Which of the two forms it writes depends on its version.
    rsa::KeyPair::from_der(&made.stdout).or_else(|_| rsa::KeyPair::from_pkcs8(&made.stdout)).unwrap()
});

pub fn encode(bytes: impl AsRef<[u8]>) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn sign(header: &Value, claims: &Value) -> String {
    let text = format!("{}.{}", encode(header.to_string()), encode(claims.to_string()));
    let mut signed = vec![0; KEY.public().modulus_len()];
    KEY.sign(&signature::RSA_PKCS1_SHA256, &rand::SystemRandom::new(), text.as_bytes(), &mut signed).unwrap();
    format!("{text}.{}", encode(signed))
}

pub struct Call {
    pub path: String,
    pub authorization: String,
    /// A form, or nothing.
    pub fields: HashMap<String, String>,
    pub json: Value,
}

/// How the server behaves.
pub struct Script {
    pub address: String,
    pub subject: &'static str,
    pub scopes: &'static str,
    /// An error code for every request for tokens.
    pub token_error: Option<&'static str>,
    /// How many sign-in codes to refuse first.
    pub bad_codes: usize,
    /// Signs the user in without any tokens to use.
    pub has_no_tokens: bool,
    pub access_token: String,
    pub delay: Duration,
    pub revoke_status: u16,
    pub issuer: Option<&'static str>,
    pub keys_at: Option<&'static str>,
    /// Changes the ID token's claims.
    pub claims: Value,
    pub reply_status: u16,
    /// The reply to a prompt; `None` never ends.
    pub reply: Option<String>,
    /// What the browser was sent to, and what the server was asked.
    pub visits: Vec<HashMap<String, String>>,
    pub calls: Vec<Call>,
}

#[derive(Clone)]
pub struct Stand {
    pub script: Arc<Mutex<Script>>,
    pub keyring: Memory,
    pub now: Arc<Mutex<f64>>,
}

impl Stand {
    pub fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let script = Script {
            address: format!("http://{}", listener.local_addr().unwrap()),
            subject: "verified-user",
            scopes: SCOPES,
            token_error: None,
            bad_codes: 0,
            has_no_tokens: false,
            access_token: "access-secret".into(),
            delay: Duration::ZERO,
            revoke_status: 200,
            issuer: None,
            keys_at: None,
            claims: json!({}),
            reply_status: 200,
            reply: Some(String::new()),
            visits: vec![],
            calls: vec![],
        };
        let stand = Self { script: Arc::new(Mutex::new(script)), keyring: Memory::default(), now: Arc::new(Mutex::new(NOW)) };
        let server = stand.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let server = server.clone();
                thread::spawn(move || server.serve(stream));
            }
        });
        stand
    }

    pub fn session(&self) -> Arc<Session> {
        let now = self.now.clone();
        let address = self.script.lock().unwrap().address.clone();
        Arc::new(Session::new(Box::new(self.keyring.clone()), &address, &address, Box::new(move || *now.lock().unwrap())))
    }

    /// Saves an account as an earlier run would have.
    pub fn save(&self, id: &str, change: Value) {
        let who = json!({
            "client_id": id, "issuer": self.script.lock().unwrap().address, "subject": "verified-user",
            "email": "person@example.com", "label": format!("person@example.com · {id}"),
            "scopes": ["openid", "chatgpt.tokens.use.direct"], "is_signed_in": true,
        });
        let mut record = who.clone();
        for (name, value) in [
            ("access_token", json!("prior-access")),
            ("refresh_token", json!("prior-refresh")),
            ("expires_at", json!(NOW + 3600.0)),
            ("earliest_refresh_at", Value::Null),
        ] {
            record[name] = value;
        }
        for (name, value) in change.as_object().unwrap() {
            record[name] = value.clone();
        }
        let mut index = self.keyring.json("chatgpt-accounts").as_array().cloned().unwrap_or_default();
        index.push(who);
        let mut secrets = self.keyring.secrets.lock().unwrap();
        secrets.insert("chatgpt-accounts".into(), json!(index).to_string());
        secrets.insert(format!("chatgpt-account-{id}"), record.to_string());
    }

    pub fn saved(&self, id: &str) -> Value {
        self.keyring.json(&format!("chatgpt-account-{id}"))
    }

    /// The forms sent to a path that ends like this.
    pub fn forms(&self, path: &str) -> Vec<HashMap<String, String>> {
        let script = self.script.lock().unwrap();
        script.calls.iter().filter(|call| call.path.ends_with(path)).map(|call| call.fields.clone()).collect()
    }

    /// A browser whose user agrees at once.
    pub fn browse(&self, url: &str) {
        self.answer(url, &[("code", "callback-code")]);
    }

    /// Comes back from the browser with these and the state.
    pub fn answer(&self, url: &str, fields: &[(&str, &str)]) {
        let visit = parse(url.split_once('?').unwrap().1);
        let id = if visit["client_id"] == "dynamic_agent_client" { ID } else { &visit["client_id"] };
        let mut back = format!("{}?state={}&client_id={id}", visit["redirect_uri"], visit["state"]);
        fields.iter().for_each(|(name, value)| back += &format!("&{name}={value}"));
        self.script.lock().unwrap().visits.push(visit);
        thread::spawn(move || ureq::get(back).call());
    }

    fn serve(&self, mut stream: TcpStream) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut head = vec![];
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            if line == "\r\n" {
                break;
            }
            head.push(line.trim().to_owned());
        }
        let header = |name: &str| {
            let named = |line: &String| {
                line.split_once(": ").filter(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, v)| v.to_owned())
            };
            head.iter().find_map(named).unwrap_or_default()
        };
        let mut body = vec![0; header("content-length").parse().unwrap_or(0)];
        reader.read_exact(&mut body).unwrap();
        let text = String::from_utf8(body).unwrap();
        let path = head[0].split(' ').nth(1).unwrap().to_owned();
        let call = Call {
            path: path.clone(),
            authorization: header("authorization"),
            json: serde_json::from_str(&text).unwrap_or_default(),
            fields: if text.starts_with('{') { HashMap::new() } else { parse(&text) },
        };
        let (answer, delay) = {
            let mut script = self.script.lock().unwrap();
            let answer = self.reply(&mut script, &path, &call.fields);
            script.calls.push(call);
            (answer, script.delay)
        };
        thread::sleep(delay);
        let Some((status, body)) = answer else {
            _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n: wait\n\n");
            // Until the client hangs up.
            _ = reader.read(&mut [0]);
            return;
        };
        let length = body.len();
        _ = write!(
            stream,
            "HTTP/1.1 {status} X\r\nContent-Length: {length}\r\nx-request-id: request-test\r\nConnection: close\r\n\r\n"
        );
        // In pieces that fall anywhere.
        for piece in body.as_bytes().chunks(7) {
            _ = stream.write_all(piece);
            _ = stream.flush();
        }
    }

    fn reply(&self, script: &mut Script, path: &str, fields: &HashMap<String, String>) -> Option<(u16, String)> {
        let address = script.address.clone();
        let json = |value: Value| Some((200, value.to_string()));
        match path {
            "/.well-known/openid-configuration" => json(json!({
                "issuer": script.issuer.unwrap_or(&address),
                "jwks_uri": script.keys_at.map_or(format!("{address}/keys"), str::to_owned),
                "revocation_endpoint": format!("{address}/revoke"),
            })),
            "/keys" => {
                let public = rsa::PublicKeyComponents::<Vec<u8>>::from(KEY.public());
                let key = json!({"kid": "key", "kty": "RSA", "alg": "RS256", "use": "sig", "n": encode(public.n), "e": encode(public.e)});
                json(json!({"keys": [{"kid": "key", "kty": "EC"}, {"kid": "other", "kty": "RSA"}, key]}))
            }
            "/api/accounts/oauth/token" => {
                let is_code = fields["grant_type"] == "authorization_code";
                let mut error = script.token_error;
                if is_code && script.bad_codes > 0 {
                    script.bad_codes -= 1;
                    error = Some("invalid_grant");
                }
                if let Some(error) = error {
                    return Some((400, json!({"error": error, "error_description": "a-secret-never-shown"}).to_string()));
                }
                let mut tokens = json!({
                    "access_token": script.access_token, "refresh_token": "refresh-secret", "token_type": "Bearer",
                    "expires_in": 3600, "scope": script.scopes,
                });
                if script.has_no_tokens {
                    tokens = json!({"scope": script.scopes});
                }
                if is_code {
                    let mut claims = json!({
                        "iss": address, "sub": script.subject, "aud": fields["client_id"],
                        "nonce": script.visits.last().unwrap()["nonce"], "iat": NOW, "exp": NOW + 3600.0,
                        "email": "person@example.com", "name": "Person",
                    });
                    for (name, value) in script.claims.as_object().unwrap() {
                        claims[name] = value.clone();
                    }
                    tokens["id_token"] = sign(&json!({"alg": "RS256", "kid": "key"}), &claims).into();
                }
                json(tokens)
            }
            "/revoke" => Some((script.revoke_status, String::new())),
            "/v1/models" => json(json!({"models": [
                {"slug": "hidden", "visibility": "hidden"},
                {"slug": "first", "display_name": "First model", "visibility": "list", "supports_images": true},
                {"slug": "second", "visibility": "list"},
            ]})),
            "/v1/responses" => script.reply.clone().map(|reply| (script.reply_status, reply)),
            _ => Some((404, String::new())),
        }
    }
}

fn parse(form: &str) -> HashMap<String, String> {
    let decode = |text: &str| gtk::glib::Uri::unescape_string(text, None).unwrap().to_string();
    form.split('&').filter_map(|pair| pair.split_once('=')).map(|(name, value)| (decode(name), decode(value))).collect()
}
