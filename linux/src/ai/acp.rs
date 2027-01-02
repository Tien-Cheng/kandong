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
        let parts = [&launch.program.to_string_lossy(), &*launch.arguments.join(" "), &model, self.config.thinking().of(task)];
        Some(format!("acp\u{1F}{}", parts.join("\u{1F}")))
    }
}
