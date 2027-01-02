//! One running coding agent: JSON-RPC over its stdin and stdout.
//!
//! It runs in an empty folder of its own, is offered no files or terminal, and is refused every tool
//! and permission it asks for. It isn't sandboxed: these only hold for what goes through Kandong.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::ai::Cancel;

/// What to run. An agent is reused only while this stays the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    /// The `PATH` it gets, as a desktop shortcut's is often short.
    pub path: String,
    /// A sign-in to try, which mustn't ask the user anything, if it says it isn't signed in.
    pub sign_in: Option<&'static str>,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// How long an unused agent stays.
    pub idle: Duration,
    /// For everything but the answer itself.
    pub handshake: Duration,
    pub sign_in: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    Cancelled,
    /// The time for the whole request is up.
    Deadline,
    /// It didn't reply to a step that should be quick.
    Silent,
    NotSignedIn(String),
    /// It answered with an error.
    Refused(i64, String),
    Ended(String),
}

/// Why to stop waiting for an agent.
#[derive(Clone, Copy)]
pub struct Patience<'a> {
    pub cancel: &'a Cancel,
    pub until: Option<Instant>,
}

impl Patience<'_> {
    fn check(&self) -> Result<(), Fault> {
        if self.cancel.is_cancelled() {
            Err(Fault::Cancelled)
        } else if self.until.is_some_and(|until| Instant::now() >= until) {
            Err(Fault::Deadline)
        } else {
            Ok(())
        }
    }
}

pub enum Event {
    Text(String),
    Thought,
    Done(Result<Value, Fault>),
}

/// What an agent offers, from its handshake and a session's options.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Offer {
    pub agent: Option<String>,
    pub reads_images: bool,
    closes_sessions: bool,
    /// Ids and names.
    pub models: Vec<(String, String)>,
    pub model: Option<String>,
    model_option: Option<String>,
    pub levels: Vec<String>,
    level_option: Option<String>,
    /// The id of its read-only mode.
    ask: Option<String>,
    ask_option: Option<String>,
    has_tools_off: bool,
}

pub struct Agent {
    launch: Launch,
    limits: Limits,
    folder: PathBuf,
    state: Mutex<State>,
    /// Lines for its stdin. Written by a thread, as an agent that stops reading mustn't block us.
    lines: Sender<String>,
}

struct State {
    next_id: u64,
    waiting: HashMap<u64, Sender<Event>>,
    sessions: HashMap<String, Sender<Event>>,
    uses: usize,
    idle_since: Instant,
    /// From `initialize`.
    hello: Option<Value>,
    offer: Option<Offer>,
    errors: String,
    /// Closing this ends the agent: see `leash`.
    leash: Option<ChildStdin>,
    ended: Option<Fault>,
}

impl State {
    fn end(&mut self, why: Fault) {
        if self.ended.is_some() {
            return;
        }
        self.leash = None;
        self.sessions.clear();
        for (_, waiting) in self.waiting.drain() {
            _ = waiting.send(Event::Done(Err(why.clone())));
        }
        self.ended = Some(why);
    }
}

/// Ends an agent, whatever it started, and its folder, once Kandong closes this program's stdin: on
/// purpose, by quitting or by being killed. The agent leads a process group of its own.
const LEASH: &str = r#"cat >/dev/null
kill -s TERM -- "-$1"; sleep 0.3; kill -s KILL -- "-$1"
rm -rf -- "$2""#;

fn leash(agent: u32, folder: &Path) -> std::io::Result<Child> {
    Command::new("/bin/sh")
        .args(["-c", LEASH, "kandong-acp", &agent.to_string()])
        .arg(folder)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .current_dir("/")
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// An empty folder only this user can look in. Fails rather than use one that is there.
fn private_folder(root: &Path) -> std::io::Result<PathBuf> {
    let folder = root.join(format!("kandong-acp-{}", gtk::glib::uuid_string_random()));
    std::fs::DirBuilder::new().mode(0o700).create(&folder)?;
    Ok(folder)
}

/// A use of an agent, which isn't idle until this is dropped.
pub struct Use(Arc<Agent>);

impl std::ops::Deref for Use {
    type Target = Agent;
    fn deref(&self) -> &Agent {
        &self.0
    }
}

impl Drop for Use {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.uses -= 1;
        state.idle_since = Instant::now();
    }
}

impl Agent {
    /// Starts one in a new folder in `root`.
    pub fn start(launch: &Launch, limits: Limits, root: &Path) -> Result<Arc<Self>, Fault> {
        let name = launch.program.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let failed = |e: std::io::Error| Fault::Ended(format!("Couldn't start {name}: {e}"));
        let folder = private_folder(root).map_err(failed)?;
        let ours = std::env::vars_os().filter(|(key, _)| key.to_string_lossy().starts_with("KANDONG_"));
        let mut command = Command::new(&launch.program);
        command.args(&launch.arguments).env("PATH", &launch.path).current_dir(&folder).process_group(0);
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        // Kandong's own variables may hold a key.
        ours.for_each(|(key, _)| _ = command.env_remove(key));
        let mut child = command.spawn().map_err(|e| {
            _ = std::fs::remove_dir(&folder);
            failed(e)
        })?;
        let mut watcher = leash(child.id(), &folder).map_err(|e| {
            _ = child.kill();
            _ = child.wait();
            _ = std::fs::remove_dir(&folder);
            failed(e)
        })?;
        let (lines, to_write) = channel();
        let agent = Arc::new(Self {
            launch: launch.clone(),
            limits,
            folder,
            lines,
            state: Mutex::new(State {
                next_id: 1,
                waiting: HashMap::new(),
                sessions: HashMap::new(),
                uses: 0,
                idle_since: Instant::now(),
                hello: None,
                offer: None,
                errors: String::new(),
                leash: watcher.stdin.take(),
                ended: None,
            }),
        });
        let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let writer = agent.clone();
        thread::spawn(move || stdin.map(|stdin| writer.write(stdin, &to_write)));
        let (errors_over, no_more_errors) = channel();
        let errors = agent.clone();
        thread::spawn(move || {
            if let Some(stderr) = stderr {
                errors.read_errors(stderr);
            }
            _ = errors_over.send(());
        });
        let reader = agent.clone();
        thread::spawn(move || {
            if let Some(stdout) = stdout {
                reader.read(stdout);
            }
            // What it said last tells the user why it ended.
            _ = no_more_errors.recv_timeout(Duration::from_millis(300));
            reader.end(&reader.last_words(child.try_wait().ok().flatten()));
            // In this order, so the agent's id can't become another program's before it is used.
            _ = watcher.wait();
            _ = child.wait();
        });
        let greeter = agent.clone();
        thread::spawn(move || greeter.greet());
        Ok(agent)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes it for a request, unless it has ended.
    pub fn take(self: &Arc<Self>) -> Option<Use> {
        let mut state = self.state();
        if state.ended.is_some() {
            return None;
        }
        state.uses += 1;
        Some(Use(self.clone()))
    }

    pub fn runs(&self, launch: &Launch) -> bool {
        self.launch == *launch
    }

    /// Ends the agent and whatever it started, and everything waiting for it.
    pub fn end(&self, why: &str) {
        self.state().end(Fault::Ended(why.to_owned()));
    }

    fn last_words(&self, status: Option<std::process::ExitStatus>) -> String {
        let state = self.state();
        match (state.errors.lines().rev().map(str::trim).find(|line| !line.is_empty()), status) {
            (Some(line), _) => format!("The agent stopped: {}", line.chars().take(300).collect::<String>()),
            (None, Some(status)) => format!("The agent stopped ({status})."),
            (None, None) => "The agent stopped.".into(),
        }
    }

    // MARK: Its stdin, stdout and stderr, each read or written by a thread

    fn write(&self, mut stdin: ChildStdin, lines: &Receiver<String>) {
        let tick = self.limits.idle.min(Duration::from_secs(5));
        loop {
            match lines.recv_timeout(tick) {
                Ok(line) => {
                    if stdin.write_all(line.as_bytes()).is_err() {
                        // Its stdout usually closes too, and says why. This is for when it doesn't.
                        thread::sleep(Duration::from_millis(500));
                        return self.end("The agent stopped listening.");
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    let mut state = self.state();
                    if state.uses == 0 && state.idle_since.elapsed() >= self.limits.idle {
                        state.end(Fault::Ended("The agent wasn't being used.".into()));
                    }
                    if state.ended.is_some() {
                        return;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn read_errors(&self, stderr: impl Read) {
        let mut stderr = BufReader::new(stderr);
        let mut piece = vec![];
        while (&mut stderr).take(4000).read_until(b'\n', &mut piece).is_ok_and(|length| length > 0) {
            let mut state = self.state();
            state.errors += &String::from_utf8_lossy(&piece);
            let extra = state.errors.len().saturating_sub(4000);
            let extra = state.errors.ceil_char_boundary(extra);
            state.errors.drain(..extra);
            piece.clear();
        }
    }

    fn read(&self, stdout: impl Read) {
        const LONGEST: u64 = 16 << 20;
        let mut stdout = BufReader::new(stdout);
        let mut line = vec![];
        while (&mut stdout).take(LONGEST).read_until(b'\n', &mut line).is_ok_and(|length| length > 0) {
            if line.len() as u64 == LONGEST {
                return self.end("The agent sent a message that is too long.");
            }
            // Some print other things than messages too.
            if let Ok(message @ Value::Object(_)) = serde_json::from_slice(&line) {
                self.hear(&message);
            }
            line.clear();
        }
    }

    fn hear(&self, message: &Value) {
        let (id, method, params) = (&message["id"], message["method"].as_str(), &message["params"]);
        match method {
            Some("session/request_permission") if !id.is_null() => {
                self.send(&json!({"jsonrpc": "2.0", "id": id, "result": refusal(params)}));
            }
            Some(_) if !id.is_null() => {
                let error = json!({"code": -32601, "message": "Tool access is disabled by Kandong."});
                self.send(&json!({"jsonrpc": "2.0", "id": id, "error": error}));
            }
            Some("session/update") => {
                let session = params["sessionId"].as_str().or(params["session_id"].as_str()).unwrap_or_default();
                let update = &params["update"];
                let event = match update["sessionUpdate"].as_str().or(update["type"].as_str()) {
                    Some("agent_message_chunk") => Event::Text(text(&update["content"])),
                    Some("agent_thought_chunk") => Event::Thought,
                    _ => return,
                };
                if let Some(turn) = self.state().sessions.get(session) {
                    _ = turn.send(event);
                }
            }
            Some(_) => {}
            None => {
                let Some(waiting) = id.as_u64().and_then(|id| self.state().waiting.remove(&id)) else { return };
                let error = &message["error"];
                let result = if error.is_null() {
                    Ok(message["result"].clone())
                } else {
                    let says = error["data"]["message"].as_str().or(error["message"].as_str()).unwrap_or("The agent refused.");
                    Err(Fault::Refused(error["code"].as_i64().unwrap_or(-1), says.chars().take(300).collect()))
                };
                _ = waiting.send(Event::Done(result));
            }
        }
    }

    // MARK: Requests

    fn send(&self, message: &Value) {
        _ = self.lines.send(format!("{message}\n"));
    }

    /// Sends a request, whose reply goes to `to`.
    fn post(&self, method: &str, params: &Value, to: Option<&Sender<Event>>) -> Result<u64, Fault> {
        let mut state = self.state();
        if let Some(why) = &state.ended {
            return Err(why.clone());
        }
        let id = state.next_id;
        state.next_id += 1;
        if let Some(to) = to {
            state.waiting.insert(id, to.clone());
        }
        drop(state);
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        Ok(id)
    }

    fn request(&self, method: &str, params: &Value, limit: Duration, patience: Patience) -> Result<Value, Fault> {
        patience.check()?;
        let (to, events) = channel();
        let id = self.post(method, params, Some(&to))?;
        let sent = Instant::now();
        loop {
            match events.recv_timeout(Duration::from_millis(50)) {
                Ok(Event::Done(result)) => return result,
                Ok(_) => {}
                Err(_) => {
                    let silent = if sent.elapsed() >= limit { Err(Fault::Silent) } else { Ok(()) };
                    if let Err(fault) = patience.check().and(silent) {
                        self.state().waiting.remove(&id);
                        return Err(fault);
                    }
                }
            }
        }
    }

    /// What it offers. `fresh` asks again, unless it is busy answering.
    pub fn offer(&self, fresh: bool, patience: Patience) -> Result<Offer, Fault> {
        let known = |state: &State| state.offer.clone().filter(|_| !fresh || state.uses > 1);
        if let Some(offer) = known(&self.state()) {
            return Ok(offer);
        }
        let result = self.new_session(patience).map(|(session, offer)| {
            self.close(&session, &offer);
            offer
        });
        if let Ok(offer) = &result {
            self.state().offer = Some(offer.clone());
        }
        result
    }

    /// Introduces Kandong, once, on a thread of its own: whoever asked first may not wait for it.
    fn greet(&self) {
        // Saying nothing of files and a terminal is how ACP says there are none.
        let params = json!({
            "protocolVersion": 1,
            "clientCapabilities": {"_meta": {"parameterizedModelPicker": true}},
            "clientInfo": {"name": "kandong", "version": env!("CARGO_PKG_VERSION")},
        });
        let patience = Patience { cancel: &Cancel::default(), until: None };
        let hello = self.request("initialize", &params, self.limits.handshake, patience);
        let mut state = self.state();
        match hello {
            Ok(hello) => state.hello = Some(hello),
            Err(fault) => state.end(fault),
        }
    }

    fn hello(&self, patience: Patience) -> Result<Value, Fault> {
        loop {
            let state = self.state();
            if let Some(hello) = &state.hello {
                return Ok(hello.clone());
            }
            if let Some(why) = &state.ended {
                return Err(why.clone());
            }
            drop(state);
            patience.check()?;
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn new_session(&self, patience: Patience) -> Result<(Value, Offer), Fault> {
        let hello = self.hello(patience)?;
        let params = json!({"cwd": self.folder, "mcpServers": []});
        let new = || self.request("session/new", &params, self.limits.handshake, patience);
        let result = match new() {
            Err(Fault::Refused(code, message)) if wants_sign_in(code, &message) => {
                let signed_in = self.launch.sign_in.map(|method| {
                    self.request("authenticate", &json!({"methodId": method}), self.limits.sign_in, patience).and_then(|_| new())
                });
                match signed_in {
                    Some(Ok(session)) => Ok(session),
                    Some(Err(fault @ (Fault::Cancelled | Fault::Deadline))) => Err(fault),
                    _ => Err(Fault::NotSignedIn(message)),
                }
            }
            result => result,
        };
        let session = result?;
        if session["sessionId"].as_str().is_none_or(str::is_empty) {
            return Err(Fault::Refused(-1, "The agent didn't start a session.".into()));
        }
        let offer = Offer::new(&hello, &session, &session["configOptions"]);
        Ok((session, offer))
    }

    fn close(&self, session: &Value, offer: &Offer) {
        if offer.closes_sessions {
            _ = self.post("session/close", &json!({"sessionId": session["sessionId"]}), None);
        }
    }

    /// Asks in a session of its own, so Lookups never see each other. Returns why it stopped and the
    /// model that answered; `on_event` can end it early.
    pub fn prompt(
        &self,
        model: &str,
        level: &str,
        prompt: &Value,
        patience: Patience,
        on_event: &mut dyn FnMut(Event) -> bool,
    ) -> Result<(String, Option<String>), Fault> {
        let (session, mut offer) = self.new_session(patience)?;
        let result = self.turn(&session, &mut offer, (model, level, prompt), patience, on_event);
        self.state().sessions.remove(session["sessionId"].as_str().unwrap_or_default());
        self.close(&session, &offer);
        result.map(|stop| (stop, offer.model))
    }

    fn turn(
        &self,
        session: &Value,
        offer: &mut Offer,
        (model, level, prompt): (&str, &str, &Value),
        patience: Patience,
        on_event: &mut dyn FnMut(Event) -> bool,
    ) -> Result<String, Fault> {
        let id = &session["sessionId"];
        let ask = |method: &str, params: Value| self.request(method, &params, self.limits.handshake, patience);
        // Every change is answered with all the options there are now.
        let set = |offer: &mut Offer, option: &str, value: &str| {
            let now = ask("session/set_config_option", json!({"sessionId": id, "configId": option, "value": value}))?;
            if now["configOptions"].is_array() {
                let hello = self.state().hello.clone().unwrap_or_default();
                *offer = Offer::new(&hello, session, &now["configOptions"]);
            }
            Ok(())
        };
        if !model.is_empty() {
            match offer.model_option.clone() {
                Some(option) => set(offer, &option, model)?,
                None => _ = ask("session/set_model", json!({"sessionId": id, "modelId": model}))?,
            }
        }
        if let Some((option, level)) = offer.level_option.clone().zip(nearest_level(level, &offer.levels)) {
            set(offer, &option, &level)?;
        }
        // Ask mode, then no tools, wherever they are offered. An agent that won't is still asked: most
        // have no such setting, and every tool request is refused anyway.
        let best_effort = |result: Result<(), Fault>| match result {
            Err(fault @ (Fault::Cancelled | Fault::Deadline | Fault::Ended(_))) => Err(fault),
            _ => Ok(()),
        };
        if let Some(mode) = offer.ask.clone() {
            best_effort(match offer.ask_option.clone() {
                Some(option) => set(offer, &option, &mode),
                None => ask("session/set_mode", json!({"sessionId": id, "modeId": mode})).map(|_| ()),
            })?;
        }
        if offer.has_tools_off {
            best_effort(set(offer, "tools", "none"))?;
        }
        self.state().offer = Some(offer.clone());

        patience.check()?;
        let (to, events) = channel();
        self.state().sessions.insert(id.as_str().unwrap_or_default().to_owned(), to.clone());
        let request = self.post("session/prompt", &json!({"sessionId": id, "prompt": prompt}), Some(&to))?;
        loop {
            let over = match events.recv_timeout(Duration::from_millis(50)) {
                Ok(Event::Done(result)) => return Ok(result?["stopReason"].as_str().unwrap_or("end_turn").to_owned()),
                Ok(event) => patience.check().and_then(|()| if on_event(event) { Ok(()) } else { Err(Fault::Cancelled) }),
                Err(_) => patience.check(),
            };
            if let Err(fault) = over {
                self.state().waiting.remove(&request);
                self.send(&json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": id}}));
                return Err(fault);
            }
        }
    }

    /// Ends an agent that has stopped replying, unless another request is still getting an answer.
    pub fn end_if_stuck(&self) {
        if self.state().uses <= 1 {
            self.end("The agent stopped replying.");
        }
    }
}

/// Picks an option that says no, or says the question was dropped.
fn refusal(params: &Value) -> Value {
    let options = params["options"].as_array().map(Vec::as_slice).unwrap_or_default();
    let no = options.iter().find(|option| matches!(option["kind"].as_str(), Some("reject_once" | "reject_always")));
    match no.and_then(|option| option["optionId"].as_str().or(option["id"].as_str())) {
        Some(id) => json!({"outcome": {"outcome": "selected", "optionId": id}}),
        None => json!({"outcome": {"outcome": "cancelled"}}),
    }
}

fn text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(text).collect(),
        _ if content["type"].as_str().is_none_or(|kind| kind == "text") => content["text"].as_str().unwrap_or_default().into(),
        _ => String::new(),
    }
}

fn wants_sign_in(code: i64, message: &str) -> bool {
    const SIGNS: [&str; 9] = [
        "authentication required",
        "not authenticated",
        "not logged in",
        "unauthorized",
        "login required",
        "please run",
        "sign in",
        "credentials",
        "unauthenticated",
    ];
    let message = message.to_lowercase();
    code == -32000 || SIGNS.iter().any(|sign| message.contains(sign))
}

/// The level to use when an agent only offers `offered`: the wanted one, else the most thinking it
/// offers below it, else its least.
fn nearest_level(wanted: &str, offered: &[String]) -> Option<String> {
    if wanted.is_empty() {
        return None;
    }
    if let Some(same) = offered.iter().find(|level| *level == wanted) {
        return Some(same.clone());
    }
    let rank = |level: &str| {
        let level = level.to_lowercase();
        let level = if level == "none" { "off" } else { &level };
        ["off", "minimal", "low", "medium", "high", "xhigh", "max"].iter().position(|name| *name == level)
    };
    // "on" is the agent's own default.
    let wanted = rank(wanted)?;
    let mut ranked: Vec<(usize, &String)> = offered.iter().filter_map(|level| Some((rank(level)?, level))).collect();
    ranked.sort();
    ranked.iter().rfind(|(rank, _)| *rank <= wanted).or(ranked.first()).map(|(_, level)| (*level).clone())
}

impl Offer {
    /// `options` are the session's latest; the older `models` and `modes` are in its first reply.
    fn new(hello: &Value, session: &Value, options: &Value) -> Self {
        let can = &hello["agentCapabilities"];
        let sessions = [&can["sessionCapabilities"], &can["session_capabilities"]];
        let string = |value: &Value| value.as_str().map(str::to_owned);
        let mut offer = Self {
            agent: string(&hello["agentInfo"]["name"]),
            reads_images: can["promptCapabilities"]["image"] == true,
            closes_sessions: sessions.iter().any(|sessions| sessions.get("close").is_some()),
            ..Self::default()
        };
        for option in options.as_array().map(Vec::as_slice).unwrap_or_default() {
            let Some(id) = option["id"].as_str() else { continue };
            let mut choices = vec![];
            collect(&option["options"], &mut choices);
            let (category, name) = (option["category"].as_str().unwrap_or_default().to_lowercase(), id.to_lowercase());
            if id == "tools" {
                offer.has_tools_off = choices.iter().any(|(value, _)| value == "none");
            } else if choices.is_empty() {
            } else if category == "model" || name == "model" {
                (offer.models, offer.model, offer.model_option) = (choices, string(&option["currentValue"]), Some(id.into()));
            } else if category == "thought_level"
                || ["thought_level", "reasoning_effort", "effort", "thinking"].contains(&name.as_str())
            {
                offer.levels = choices.into_iter().map(|(value, _)| value).collect();
                offer.level_option = Some(id.into());
            } else if (category == "mode" || name == "mode")
                && let Some((ask, _)) = choices.into_iter().find(|(value, _)| value.eq_ignore_ascii_case("ask"))
            {
                (offer.ask, offer.ask_option) = (Some(ask), Some(id.into()));
            }
        }
        let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
        if offer.models.is_empty() {
            let named = |model: &Value| {
                let id = string(&model["modelId"]).filter(|id| !id.is_empty())?;
                Some((id.clone(), string(&model["name"]).unwrap_or(id)))
            };
            offer.models = list(&session["models"]["availableModels"]).iter().filter_map(named).collect();
            offer.model = string(&session["models"]["currentModelId"]);
        }
        if offer.ask.is_none() {
            let modes = list(&session["modes"]["availableModes"]);
            offer.ask = modes.iter().filter_map(|mode| string(&mode["id"])).find(|id| id.eq_ignore_ascii_case("ask"));
        }
        offer
    }
}

/// The values and names in a list of options, some of which may be groups.
fn collect(options: &Value, into: &mut Vec<(String, String)>) {
    for option in options.as_array().map(Vec::as_slice).unwrap_or_default() {
        if option["options"].is_array() {
            collect(&option["options"], into);
        } else if let Some(value) = option["value"].as_str().filter(|value| !value.is_empty()) {
            into.push((value.into(), option["name"].as_str().unwrap_or(value).into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_nearest_level() {
        let level = |wanted: &str, offered: &[&str]| {
            nearest_level(wanted, &offered.iter().map(|l| (*l).to_owned()).collect::<Vec<_>>()).unwrap_or_default()
        };
        assert_eq!(level("off", &["none", "low", "high"]), "none");
        assert_eq!(level("off", &["low", "medium", "high"]), "low");
        assert_eq!(level("xhigh", &["low", "high", "medium"]), "high");
        assert_eq!(level("medium", &["low", "medium"]), "medium");
        assert_eq!(level("", &["low"]), "");
        assert_eq!(level("on", &["low"]), "");
    }

    #[test]
    fn says_no() {
        let allow = json!({"optionId": "yes", "kind": "allow_once"});
        let no = refusal(&json!({"options": [allow, {"optionId": "never", "kind": "reject_always"}]}));
        assert_eq!(no["outcome"]["optionId"], "never");
        assert_eq!(refusal(&json!({"options": [allow]}))["outcome"]["outcome"], "cancelled");
        assert_eq!(refusal(&Value::Null)["outcome"]["outcome"], "cancelled");
    }
}
