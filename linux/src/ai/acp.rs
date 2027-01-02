//! Coding agents spoken to over the Agent Client Protocol (ADR 0010).
//!
//! Each is the user's own program, signed in to by itself: Kandong never sees its sign-in. One stays
//! running between Lookups, as they take seconds to start.

mod client;

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{Value, json};

use super::{Backend, Cancel, Error, Fix, Model, Progress, Reply, Request, Status, limits, visible};
use crate::settings::{AcpPreset, BackendConfig, Kind, ReadingMode, Task, Vision};
use client::{Agent, Event, Fault, Launch, Limits, Offer, Patience, Use};

impl AcpPreset {
    /// Its program's names, the surest first: other programs are called `agent` too.
    fn programs(self) -> &'static [&'static str] {
        match self {
            Self::Antigravity => &["agy"],
            Self::Cursor => &["cursor-agent", "agent"],
            Self::GrokBuild => &["grok"],
            Self::Other => &[],
        }
    }

    fn arguments(self) -> &'static [&'static str] {
        match self {
            // --settings is for all of `agy`, so it comes before `acp`.
            Self::Antigravity => &[
                "--settings",
                r#"{"permissions":{"deny":["read_file(*)","write_file(*)","command(*)","read_url(*)","execute_url(*)","mcp(*)"]}}"#,
                "acp",
                "--include-default-customizations=false",
            ],
            // Cursor won't start a session in a folder it doesn't trust. --trust is for the folder it is
            // started in only, which is our empty one. Never --yolo or -f: they also allow every tool.
            Self::Cursor => &["--trust", "acp"],
            Self::GrokBuild => &["agent", "stdio"],
            Self::Other => &[],
        }
    }

    /// The command that signs in to it.
    fn sign_in_command(self) -> Option<&'static str> {
        match self {
            Self::Antigravity => Some("agy login"),
            Self::Cursor => Some("cursor-agent login"),
            Self::GrokBuild => Some("grok login"),
            Self::Other => None,
        }
    }

    fn install_url(self) -> Option<&'static str> {
        match self {
            Self::Antigravity => Some("https://antigravity.google"),
            Self::Cursor => Some("https://cursor.com/cli"),
            Self::GrokBuild => Some("https://grok.com/product/build"),
            Self::Other => None,
        }
    }
}

// MARK: Finding them

/// The folders to look for programs in: those in `PATH`, and the ones installers use, which a
/// desktop's own `PATH` often lacks.
/// ponytail: a folder only the user's shell adds to `PATH` isn't looked in; they can give the whole path.
fn folders() -> Vec<PathBuf> {
    let home = gtk::glib::home_dir();
    let mut folders: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    let in_home = [
        ".local/bin",
        "bin",
        ".grok/bin",
        ".npm-global/bin",
        ".volta/bin",
        ".bun/bin",
        ".cargo/bin",
        ".local/share/pnpm",
    ];
    folders.extend(in_home.map(|folder| home.join(folder)));
    // Programs from npm need the `node` beside them.
    let mut nodes: Vec<PathBuf> =
        std::fs::read_dir(home.join(".nvm/versions/node")).into_iter().flatten().flatten().map(|e| e.path().join("bin")).collect();
    nodes.sort();
    folders.extend(nodes.into_iter().rev());
    folders.extend(["/home/linuxbrew/.linuxbrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/snap/bin"].map(PathBuf::from));
    let mut seen = std::collections::HashSet::new();
    // A relative one would depend on where Kandong was started.
    folders.retain(|folder| folder.is_absolute() && seen.insert(folder.clone()));
    folders
}

fn is_program(path: &Path) -> bool {
    path.metadata().is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
}

/// The program `command` names, or else the preset's.
fn find(preset: AcpPreset, command: &str, folders: &[PathBuf]) -> Option<PathBuf> {
    let look = |name: &str| folders.iter().map(|folder| folder.join(name)).find(|path| is_program(path));
    let command = command.trim();
    if command.is_empty() {
        return preset.programs().iter().find_map(|name| look(name));
    }
    let path = match command.strip_prefix("~/") {
        Some(rest) => gtk::glib::home_dir().join(rest),
        None => PathBuf::from(command),
    };
    if command.contains('/') { Some(path).filter(|path| path.is_absolute() && is_program(path)) } else { look(command) }
}

/// The presets whose program is installed. Only looks for files: nothing is run.
pub fn installed() -> Vec<AcpPreset> {
    installed_in(&folders())
}

fn installed_in(folders: &[PathBuf]) -> Vec<AcpPreset> {
    AcpPreset::ALL.into_iter().filter(|preset| find(*preset, "", folders).is_some()).collect()
}

// MARK: Keeping them

/// The running agents, by Backend.
struct Pool {
    agents: Mutex<HashMap<String, Arc<Agent>>>,
    limits: Limits,
    /// Where their folders go.
    root: PathBuf,
}

static POOL: LazyLock<Arc<Pool>> = LazyLock::new(|| {
    let limits = Limits {
        idle: Duration::from_secs(300),
        handshake: Duration::from_secs(10),
        sign_in: Duration::from_secs(6),
    };
    // Not /tmp: agents read instructions from the folders above theirs, and anyone can write there.
    Arc::new(Pool { agents: Mutex::default(), limits, root: gtk::glib::user_runtime_dir() })
});

impl Pool {
    /// The Backend's agent, started if it isn't running or should be run another way by now.
    fn agent(&self, backend: &str, launch: &Launch) -> Result<Use, Fault> {
        let mut agents = self.agents.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(agent) = agents.get(backend) {
            match agent.take() {
                Some(running) if agent.runs(launch) => return Ok(running),
                _ => agent.end("The agent was replaced."),
            }
        }
        let agent = Agent::start(launch, self.limits, &self.root)?;
        let taken = agent.take().ok_or_else(|| Fault::Ended("The agent stopped.".into()));
        agents.insert(backend.to_owned(), agent);
        taken
    }

    fn stop_all(&self) {
        for (_, agent) in self.agents.lock().unwrap_or_else(PoisonError::into_inner).drain() {
            agent.end("The agent was stopped.");
        }
    }
}

/// Ends any agent still running, when Kandong quits or a Backend is edited. Doesn't wait for them: a
/// program of its own ends each, even once Kandong is gone.
pub fn stop_all() {
    if let Some(pool) = LazyLock::get(&POOL) {
        pool.stop_all();
    }
}

// MARK: The Backend

pub struct Acp {
    config: BackendConfig,
    preset: AcpPreset,
    command: String,
    arguments: Vec<String>,
    pool: Arc<Pool>,
    /// The agent's own model when `identity` last looked, if none is set.
    found: Mutex<Option<String>>,
    /// For tests.
    limit: Option<Duration>,
}

impl Acp {
    pub fn new(config: &BackendConfig) -> Self {
        Self::with(config, POOL.clone())
    }

    fn with(config: &BackendConfig, pool: Arc<Pool>) -> Self {
        let (preset, command, arguments) = match &config.kind {
            Kind::Acp { preset, command, arguments } => (*preset, command.clone(), arguments.clone()),
            _ => (AcpPreset::Other, String::new(), vec![]),
        };
        let arguments = match preset {
            AcpPreset::Other => arguments,
            _ => preset.arguments().iter().map(|a| (*a).to_owned()).collect(),
        };
        Self { config: config.clone(), preset, command, arguments, pool, found: Mutex::default(), limit: None }
    }

    fn launch(&self) -> Option<Launch> {
        let folders = folders();
        let path = std::env::join_paths(&folders).ok()?.into_string().ok()?;
        let program = find(self.preset, &self.command, &folders)?;
        let sign_in = (self.preset == AcpPreset::Cursor).then_some("cursor_login");
        Some(Launch { program, arguments: self.arguments.clone(), path, sign_in })
    }

    fn is_missing(&self) -> Status {
        let command = self.command.trim();
        let name = self.preset.name();
        if !command.is_empty() {
            return Status::NeedsSetup(format!("Couldn't find the program \"{command}\"."), None);
        }
        let Some(url) = self.preset.install_url() else {
            return Status::NeedsSetup("Enter the command for your ACP agent.".into(), None);
        };
        let fix = Fix::OpenUrl { url: url.into(), label: format!("Install {name}") };
        Status::NeedsSetup(format!("{name}'s command-line program isn't installed."), Some(fix))
    }

    /// What is wrong, when it isn't the user moving on.
    fn explain(&self, fault: &Fault) -> Status {
        let name = self.preset.name();
        let fix = self.preset.sign_in_command().map(|command| {
            (command, Some(Fix::CopyCommand { command: command.into(), label: "Copy sign-in command".into() }))
        });
        match (fault, fix) {
            (Fault::NotSignedIn(_), Some((command, fix))) => {
                Status::NeedsSetup(format!("Sign in to {name} in a terminal: {command}"), fix)
            }
            (Fault::NotSignedIn(message), None) => Status::NeedsSetup(message.clone(), None),
            (Fault::Silent, Some((command, fix))) => {
                let message = format!("{name} didn't respond. If you haven't signed in yet, run this in a terminal: {command}");
                Status::NeedsSetup(message, fix)
            }
            (Fault::Silent | Fault::Deadline, _) => Status::Unavailable("The agent didn't respond in time.".into()),
            (Fault::Refused(_, message) | Fault::Ended(message), _) => Status::Unavailable(message.clone()),
            (Fault::Cancelled, _) => Status::Unavailable("Cancelled.".into()),
        }
    }

    fn offer(&self, fresh: bool) -> Result<Offer, Status> {
        let launch = self.launch().ok_or_else(|| self.is_missing())?;
        let patience = Patience { cancel: &Cancel::default(), until: None };
        self.with_agent(&launch, |agent| agent.offer(fresh, patience)).map_err(|fault| self.explain(&fault))
    }

    fn with_agent<T>(&self, launch: &Launch, ask: impl FnOnce(&Agent) -> Result<T, Fault>) -> Result<T, Fault> {
        let agent = self.pool.agent(&self.config.id, launch)?;
        let result = ask(&agent);
        if matches!(result, Err(Fault::Silent)) {
            agent.end_if_stuck();
        }
        result
    }
}

/// ACP has no place for a system prompt or a schema, so all of it goes in the message.
fn prompt(request: &Request) -> Value {
    let mut text = format!(
        "Follow the instructions below strictly as a single self-contained response.\n\
         Do not call any tools, read or write files, search the web, or run commands.\n\
         Reply with only the requested output and no extra commentary.\n\n\
         Instructions:\n{}\n\n{}",
        request.system, request.user
    );
    if request.schema.is_some() {
        text += "\n\nRespond with a single valid JSON object only.";
    }
    let mut blocks = vec![json!({"type": "text", "text": text})];
    if let Some(image) = &request.image {
        let data = base64::engine::general_purpose::STANDARD.encode(image);
        blocks.push(json!({"type": "image", "mimeType": "image/png", "data": data}));
    }
    Value::Array(blocks)
}

impl Backend for Acp {
    fn label(&self) -> String {
        let (name, model) = (&self.config.name, &self.config.model);
        if model.is_empty() { name.clone() } else { format!("{name} · {model}") }
    }

    fn reading_mode(&self) -> ReadingMode {
        self.config.reading_mode()
    }

    fn supports_images(&self) -> bool {
        match self.config.vision {
            Vision::Yes => true,
            Vision::No => false,
            Vision::Auto => self.offer(false).is_ok_and(|offer| offer.reads_images),
        }
    }

    fn status(&self) -> Status {
        match self.offer(true) {
            Ok(offer) => {
                let model = Some(self.config.model.clone()).filter(|model| !model.is_empty()).or(offer.model);
                let name = |id: String| offer.models.iter().find(|(model, _)| *model == id).map_or(id.clone(), |(_, name)| name.clone());
                Status::Ready(model.map(name).or(offer.agent).unwrap_or_default())
            }
            Err(status) => status,
        }
    }

    fn models(&self) -> Result<Vec<Model>, Error> {
        let offer = self.offer(true).map_err(|status| Error::Failed(status.message().to_owned()))?;
        let model = |(id, name)| Model {
            id,
            name,
            reads_images: Some(offer.reads_images),
            thinking_levels: offer.levels.clone(),
        };
        Ok(offer.models.into_iter().map(model).collect())
    }

    fn ask(&self, request: &Request, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> Result<Reply, Error> {
        cancel.check()?;
        let launch = self.launch().ok_or_else(|| Error::Failed(self.is_missing().message().to_owned()))?;
        let name = self.label();
        let limit = self.limit.unwrap_or_else(|| limits::deadline(request));
        let patience = Patience { cancel, until: Some(Instant::now() + limit) };
        let level = self.config.thinking().of(request.task).to_owned();
        let (mut reply, mut checked, mut has_thought, mut is_repeating) = (String::new(), 0, false, false);
        let result = self.with_agent(&launch, |agent| {
            agent.prompt(&self.config.model, &level, &prompt(request), patience, &mut |event| {
                match event {
                    Event::Thought if !has_thought => {
                        has_thought = true;
                        on_progress(Progress::Thinking);
                    }
                    Event::Text(text) if !text.is_empty() => {
                        reply += &text;
                        if request.image.is_none() && reply.len() - checked >= 64 {
                            checked = reply.len();
                            is_repeating = limits::is_repeating(&visible(&reply), &request.user);
                        }
                        on_progress(Progress::Text(&reply));
                    }
                    _ => {}
                }
                !is_repeating
            })
        });
        let (stop, model) = result.map_err(|fault| match fault {
            _ if is_repeating => limits::repeating(&name),
            Fault::Cancelled => Error::Cancelled,
            Fault::Deadline => limits::timed_out(&name, limit),
            fault => Error::Failed(self.explain(&fault).message().to_owned()),
        })?;
        if stop == "refusal" {
            return Err(limits::refused(&name));
        }
        let text = visible(&reply);
        if stop != "end_turn" && request.schema.is_some() && !(text.contains('{') && text.contains('}')) {
            return Err(limits::cut_off(&name));
        }
        if text.is_empty() {
            return Err(Error::BadReply("the agent finished without an answer.".into()));
        }
        // The agent's own model isn't forced on it, as not every agent takes one by name. So one that
        // changed since `identity` looked answers, but not for reuse.
        let found = self.found.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let is_same = !self.config.model.is_empty() || found.is_none() || found == model;
        Ok(Reply { text: reply, is_complete: stop == "end_turn" && is_same })
    }

    fn identity(&self, task: Task) -> Option<String> {
        let launch = self.launch()?;
        let mut model = self.config.model.clone();
        if model.is_empty() {
            // It may have been changed outside Kandong since the last session.
            model = self.offer(true).ok()?.model.filter(|model| !model.is_empty())?;
            *self.found.lock().unwrap_or_else(PoisonError::into_inner) = Some(model.clone());
        }
        let (program, arguments) = (launch.program.display(), launch.arguments.join(" "));
        Some(format!("acp\u{1F}{program}\u{1F}{arguments}\u{1F}{model}\u{1F}{}", self.config.thinking().of(task)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    /// A stand-in agent in a folder of its own, where it keeps a log.
    struct Stand {
        folder: PathBuf,
        pool: Arc<Pool>,
    }

    impl Drop for Stand {
        fn drop(&mut self) {
            self.pool.stop_all();
            // Agents that are still ending write here.
            let start = Instant::now();
            while std::fs::remove_dir_all(&self.folder).is_err() && start.elapsed() < Duration::from_secs(5) {
                thread::sleep(Duration::from_millis(50));
            }
        }
    }

    const QUICK: Limits =
        Limits { idle: Duration::from_secs(60), handshake: Duration::from_secs(5), sign_in: Duration::from_millis(300) };

    impl Stand {
        fn new(limits: Limits) -> Self {
            let folder = std::env::temp_dir().join(format!("kandong-test-{}", gtk::glib::uuid_string_random()));
            std::fs::create_dir(&folder).unwrap();
            let pool = Arc::new(Pool { agents: Mutex::default(), limits, root: folder.clone() });
            Self { folder, pool }
        }

        /// `first` is shell to run before the stand-in, which is given the preset's arguments.
        fn agent(&self, preset: AcpPreset, mode: &str, first: &str) -> Acp {
            let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../Tests/KandongKitTests/Fixtures/fake_acp.py");
            let program = self.folder.join(format!("agent-{mode}"));
            let log = self.folder.join("log");
            let text = format!("#!/bin/sh\n{first}\nexec python3 '{script}' --mode {mode} --log '{}' \"$@\"\n", log.display());
            // Written by another program: one that this process has open to write can't be run, and a
            // program another test is just starting keeps it open.
            let mut write = std::process::Command::new("/bin/sh");
            write.args(["-c", r#"printf %s "$2" >"$1"; chmod 700 "$1""#, "sh"]).arg(&program).arg(text);
            assert!(write.status().unwrap().success());
            let mut config = BackendConfig::acp(preset);
            config.kind = Kind::Acp { preset, command: program.to_str().unwrap().into(), arguments: vec![] };
            config.name = "Stand-in".into();
            Acp::with(&config, self.pool.clone())
        }

        fn log(&self) -> Vec<Value> {
            let text = std::fs::read_to_string(self.folder.join("log")).unwrap_or_default();
            text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
        }

        /// What was sent with each call of `method`.
        fn calls(&self, method: &str) -> Vec<Value> {
            self.log().iter().filter(|event| event["method"] == method).map(|event| event["params"].clone()).collect()
        }

        fn events(&self, name: &str) -> Vec<Value> {
            self.log().into_iter().filter(|event| event["event"] == name).collect()
        }

        /// The options set, and the prompt, in the session that was asked.
        fn steps(&self) -> Vec<String> {
            let session = &self.calls("session/prompt")[0]["sessionId"];
            let step = |event: &Value| {
                let params = &event["params"];
                let word = |name: &str| params[name].as_str().unwrap_or_default().to_owned();
                match event["method"].as_str().filter(|_| params["sessionId"] == *session)? {
                    "session/set_config_option" => Some(format!("{}={}", word("configId"), word("value"))),
                    "session/set_mode" => Some(format!("set_mode={}", word("modeId"))),
                    "session/set_model" => Some(format!("set_model={}", word("modelId"))),
                    "session/prompt" => Some("prompt".into()),
                    _ => None,
                }
            };
            self.log().iter().filter_map(step).collect()
        }
    }

    fn request() -> Request {
        Request { system: "Translate".into(), user: "你好".into(), ..Request::default() }
    }

    fn ask(agent: &Acp) -> Result<Reply, Error> {
        agent.ask(&request(), &Cancel::default(), &mut |_| {})
    }

    fn until(what: &str, check: impl Fn() -> bool) {
        let start = Instant::now();
        while !check() {
            assert!(start.elapsed() < Duration::from_secs(10), "waited too long for {what}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn is_running(pid: &Value) -> bool {
        let status = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        !status.is_empty() && !status.contains(") Z ")
    }

    #[test]
    fn finds_programs() {
        let stand = Stand::new(QUICK);
        let write = |name: &str, mode: u32| {
            let path = stand.folder.join(name);
            std::fs::write(&path, "").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            path
        };
        let agy = write("agy", 0o755);
        write("agent", 0o755);
        write("grok", 0o644);
        let folders = [PathBuf::from("/nowhere"), stand.folder.clone()];
        assert_eq!(installed_in(&folders), [AcpPreset::Antigravity, AcpPreset::Cursor]);
        let cursor = write("cursor-agent", 0o755);
        assert_eq!(find(AcpPreset::Cursor, "", &folders), Some(cursor.clone()));
        assert_eq!(find(AcpPreset::Cursor, " agy ", &folders), Some(agy.clone()));
        assert_eq!(find(AcpPreset::GrokBuild, agy.to_str().unwrap(), &[]), Some(agy));
        assert_eq!(find(AcpPreset::Antigravity, "missing", &folders), None);
        assert_eq!(find(AcpPreset::Antigravity, "./agy", &folders), None);
        assert!(super::folders().iter().all(|folder| folder.is_absolute()));
    }

    #[test]
    fn denies_antigravity_every_tool() {
        let arguments = AcpPreset::Antigravity.arguments();
        let policy: Value = serde_json::from_str(arguments[1]).unwrap();
        let denied = ["read_file(*)", "write_file(*)", "command(*)", "read_url(*)", "execute_url(*)", "mcp(*)"];
        assert_eq!(policy["permissions"]["deny"], json!(denied));
        assert_eq!((arguments[0], arguments[2]), ("--settings", "acp"));
    }

    #[test]
    fn answers_in_one_agent_with_a_session_each() {
        let stand = Stand::new(QUICK);
        let mut agent = stand.agent(AcpPreset::Other, "normal", "");
        assert_eq!(agent.status(), Status::Ready("Fast Model".into()));
        assert!(agent.supports_images());
        let models = agent.models().unwrap();
        assert_eq!(models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["fast-model", "pro-model"]);
        assert_eq!(models[0].thinking_levels, ["none", "low", "medium", "high"]);

        agent.config.model = "pro-model".into();
        agent.config.thinking = Some(crate::settings::Thinking::new("off", "high"));
        let (mut seen, mut thoughts) = (vec![], 0);
        let mut image = request();
        image.image = Some(vec![1, 2, 3]);
        let reply = agent.ask(&image, &Cancel::default(), &mut |progress| match progress {
            Progress::Thinking => thoughts += 1,
            Progress::Text(text) => seen.push(text.to_owned()),
        });
        let text = "{\"translation\": \"Image text\", \"readingCorrections\": []}";
        assert_eq!(reply, Ok(Reply { text: text.into(), is_complete: true }));
        assert_eq!((thoughts, seen.len(), seen[0].as_str(), seen[2].as_str()), (1, 3, "{\"translation\": ", text));
        assert_eq!(stand.steps(), ["model=pro-model", "thought_level=none", "mode=ask", "tools=none", "prompt"]);
        let prompt = &stand.calls("session/prompt")[0]["prompt"];
        assert!(prompt[0]["text"].as_str().unwrap().contains("Translate\n\n你好"));
        assert_eq!(prompt[1], json!({"type": "image", "mimeType": "image/png", "data": "AQID"}));
        assert!(ask(&agent).unwrap().text.contains("Hello world"));

        // One program, offered no files or terminal, in an empty folder only we can read.
        let started = stand.events("started");
        assert_eq!(started.len(), 1);
        let can = &stand.calls("initialize")[0]["clientCapabilities"];
        assert_eq!(*can, json!({"_meta": {"parameterizedModelPicker": true}}));
        let folder = started[0]["cwd"].as_str().unwrap();
        assert_eq!(std::fs::metadata(folder).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0);
        let sessions = stand.calls("session/new");
        assert!(sessions.iter().all(|session| session["cwd"] == folder && session["mcpServers"] == json!([])));
        until("every session to close", || stand.calls("session/close").len() == sessions.len());
        // Nothing is left of it.
        stand.pool.stop_all();
        until("it to end", || !is_running(&started[0]["pid"]) && !Path::new(folder).exists());
    }

    #[test]
    fn refuses_permissions_and_tools() {
        let stand = Stand::new(QUICK);
        assert!(ask(&stand.agent(AcpPreset::Other, "deny-permission", "")).is_ok());
        let reply = &stand.events("permission_reply")[0]["reply"];
        assert_eq!(reply["result"]["outcome"], json!({"outcome": "selected", "optionId": "deny"}));
        assert!(ask(&stand.agent(AcpPreset::Other, "tool-call", "")).is_ok());
        let reply = &stand.events("tool_reply")[0]["reply"];
        assert_eq!((&reply["error"]["code"], &reply["result"]), (&json!(-32601), &Value::Null));
    }

    #[test]
    fn turns_tools_off_where_it_can() {
        let limits = Limits { handshake: Duration::from_secs(1), ..QUICK };
        for (mode, steps) in [
            ("no-tools-setting", &["thought_level=low", "mode=ask", "prompt"][..]),
            ("reject-ask", &["thought_level=low", "mode=ask", "tools=none", "prompt"]),
            ("tools-after-ask", &["thought_level=low", "mode=ask", "tools=none", "prompt"]),
            ("reject-legacy", &["set_mode=ask", "tools=none", "prompt"]),
        ] {
            let stand = Stand::new(limits);
            let agent = stand.agent(AcpPreset::Other, mode, "");
            assert!(agent.status().is_ready());
            assert!(ask(&agent).unwrap().text.contains("Hello world"), "{mode}");
            assert_eq!(stand.steps(), steps, "{mode}");
        }
    }

    #[test]
    fn says_how_to_sign_in() {
        let stand = Stand::new(QUICK);
        let fix = |command: &str| {
            Some(Fix::CopyCommand { command: command.into(), label: "Copy sign-in command".into() })
        };
        let status = |preset, mode| stand.agent(preset, mode, "").status();
        let Status::NeedsSetup(_, found) = status(AcpPreset::Antigravity, "auth-required") else { panic!() };
        assert_eq!(found, fix("agy login"));
        let Status::NeedsSetup(message, None) = status(AcpPreset::Other, "auth-required") else { panic!() };
        assert!(message.contains("Please run login"));
        assert_eq!(status(AcpPreset::Cursor, "auth-succeed"), Status::Ready("Fast Model".into()));
        let Status::NeedsSetup(_, found) = status(AcpPreset::Cursor, "auth-hang") else { panic!() };
        assert_eq!(found, fix("cursor-agent login"));
        // Cursor's own check of the folder it starts in.
        assert!(status(AcpPreset::Cursor, "cursor-trust").is_ready());
        assert!(status(AcpPreset::Other, "cursor-trust").message().contains("Workspace Trust Required"));

        let mut missing = stand.agent(AcpPreset::GrokBuild, "normal", "");
        missing.command = "/nowhere/grok".into();
        assert_eq!(missing.status(), Status::NeedsSetup("Couldn't find the program \"/nowhere/grok\".".into(), None));
    }

    #[test]
    fn stops_waiting() {
        let stand = Stand::new(QUICK);
        let start = Instant::now();
        let mut slow = stand.agent(AcpPreset::Other, "slow", "");
        assert!(slow.status().is_ready());
        slow.limit = Some(Duration::from_millis(400));
        assert_eq!(ask(&slow), Err(limits::timed_out("Stand-in", Duration::from_secs(1))));
        let mut stalled = stand.agent(AcpPreset::Other, "stall-start", "");
        stalled.limit = Some(Duration::from_millis(400));
        assert_eq!(ask(&stalled), Err(limits::timed_out("Stand-in", Duration::from_secs(1))));
        assert_eq!(ask(&stand.agent(AcpPreset::Other, "repeat", "")), Err(limits::repeating("Stand-in")));
        assert!(start.elapsed() < Duration::from_secs(4), "{:?}", start.elapsed());

        assert_eq!(ask(&stand.agent(AcpPreset::Other, "refusal", "")), Err(limits::refused("Stand-in")));
        let cut = stand.agent(AcpPreset::Other, "max-tokens", "");
        assert!(!ask(&cut).unwrap().is_complete);
        let mut structured = request();
        structured.schema = Some(json!({}));
        assert_eq!(cut.ask(&structured, &Cancel::default(), &mut |_| {}), Err(limits::cut_off("Stand-in")));
    }

    #[test]
    fn cancels_and_goes_on() {
        let stand = Stand::new(QUICK);
        let agent = stand.agent(AcpPreset::Other, "late", "");
        assert!(agent.status().is_ready());
        let cancel = Cancel::default();
        thread::scope(|scope| {
            let asked = scope.spawn(|| agent.ask(&request(), &cancel, &mut |_| {}));
            until("the prompt", || !stand.calls("session/prompt").is_empty());
            cancel.cancel();
            assert_eq!(asked.join().unwrap(), Err(Error::Cancelled));
        });
        // The late reply to the first isn't taken for the second's.
        assert!(ask(&agent).unwrap().text.contains("Hello world"));
        assert_eq!((stand.calls("session/cancel").len(), stand.events("started").len()), (1, 1));
    }

    #[test]
    fn replaces_an_agent_that_dies_or_hangs() {
        let stand = Stand::new(Limits { handshake: Duration::from_millis(700), ..QUICK });
        let flag = stand.folder.join("flag");
        let once = |then: &str| format!("if mkdir '{}' 2>/dev/null; then {then}; fi", flag.display());
        let dying = stand.agent(AcpPreset::Other, "normal", &once("echo 'Out of cheese' >&2; exit 3"));
        assert_eq!(ask(&dying), Err(Error::Failed("The agent stopped: Out of cheese".into())));
        assert!(ask(&dying).is_ok());

        std::fs::remove_dir(&flag).unwrap();
        let hanging = stand.agent(AcpPreset::GrokBuild, "normal", &once("exec sleep 300"));
        let Status::NeedsSetup(message, Some(_)) = hanging.status() else { panic!() };
        assert!(message.contains("didn't respond"));
        assert!(ask(&hanging).is_ok());

        // Killed while it answers.
        let slow = stand.agent(AcpPreset::Other, "slow", "");
        thread::scope(|scope| {
            let asked = scope.spawn(|| ask(&slow));
            until("the prompt", || stand.calls("session/prompt").len() == 3);
            stand.pool.stop_all();
            assert_eq!(asked.join().unwrap(), Err(Error::Failed("The agent was stopped.".into())));
        });
        // Stops reading, so what we write next has nowhere to go.
        assert!(ask(&stand.agent(AcpPreset::Other, "close-stdin", "")).is_err());
    }

    #[test]
    fn ends_when_idle_or_changed() {
        let stand = Stand::new(Limits { idle: Duration::from_millis(250), ..QUICK });
        let mut agent = stand.agent(AcpPreset::Other, "legacy-models", "");
        agent.config.model = "legacy-b".into();
        assert!(ask(&agent).is_ok());
        assert_eq!(stand.steps(), ["set_model=legacy-b", "set_mode=ask", "tools=none", "prompt"]);
        let first = stand.events("started")[0].clone();
        until("it to end", || !is_running(&first["pid"]) && !Path::new(first["cwd"].as_str().unwrap()).exists());
        assert!(ask(&agent).is_ok());

        agent.arguments.push("--changed".into());
        assert!(ask(&agent).is_ok());
        assert_eq!(stand.events("started").len(), 3);
        until("the old one to end", || !is_running(&stand.events("started")[1]["pid"]));
    }

    #[test]
    fn tells_answers_of_another_model_apart() {
        let stand = Stand::new(QUICK);
        let agent = stand.agent(AcpPreset::Other, "normal", "");
        let identity = agent.identity(Task::Translate).unwrap();
        assert!(identity.ends_with("\u{1F}fast-model\u{1F}low"), "{identity}");
        assert!(ask(&agent).unwrap().is_complete);
        *agent.found.lock().unwrap() = Some("another".into());
        assert!(!ask(&agent).unwrap().is_complete);
    }

    /// Kandong is killed, so it can't clean up, with an agent that started another program and ignores
    /// being asked to stop.
    #[test]
    fn leaves_nothing_when_killed() {
        const FOLDER: &str = "TEST_ACP_VICTIM";
        let first = "trap '' TERM; sleep 300 & echo $! > ../child";
        if let Some(folder) = std::env::var_os(FOLDER) {
            let folder = PathBuf::from(folder);
            let pool = Arc::new(Pool { agents: Mutex::default(), limits: QUICK, root: folder.clone() });
            let stand = Stand { folder, pool };
            _ = stand.agent(AcpPreset::Other, "normal", first).status();
            thread::sleep(Duration::from_secs(60));
            return;
        }
        let stand = Stand::new(QUICK);
        let mut victim = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "ai::acp::tests::leaves_nothing_when_killed"])
            .env(FOLDER, &stand.folder)
            .env("KANDONG_API_KEY", "secret")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        until("its agent", || !stand.calls("session/new").is_empty());
        let agent = stand.events("started")[0].clone();
        let child: Value = std::fs::read_to_string(stand.folder.join("child")).unwrap().trim().parse().unwrap();
        assert!(is_running(&agent["pid"]) && is_running(&child));
        let environment = std::fs::read(format!("/proc/{}/environ", agent["pid"])).unwrap();
        assert!(!String::from_utf8_lossy(&environment).contains("KANDONG_API_KEY"));
        victim.kill().unwrap();
        victim.wait().unwrap();
        until("the agent to end", || !is_running(&agent["pid"]) && !is_running(&child));
        until("its folder to go", || !Path::new(agent["cwd"].as_str().unwrap()).exists());
    }
}
