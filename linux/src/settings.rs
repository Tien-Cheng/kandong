//! The user's preferences, in `~/.config/kandong/settings.json`. Keys are never here: see `secrets`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::secrets;

/// A starting point for an OpenAI-compatible Backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenAiPreset {
    LmStudio,
    Ollama,
    OpenRouter,
    OpenAi,
    Other,
}

impl OpenAiPreset {
    pub const ALL: [Self; 5] = [Self::LmStudio, Self::Ollama, Self::OpenRouter, Self::OpenAi, Self::Other];

    pub fn name(self) -> &'static str {
        match self {
            Self::LmStudio => "LM Studio",
            Self::Ollama => "Ollama",
            Self::OpenRouter => "OpenRouter",
            Self::OpenAi => "OpenAI",
            Self::Other => "Other OpenAI-compatible server",
        }
    }

    pub fn url(self) -> &'static str {
        match self {
            Self::LmStudio => "http://localhost:1234/v1",
            Self::Ollama => "http://localhost:11434/v1",
            Self::OpenRouter => "https://openrouter.ai/api/v1",
            Self::OpenAi => "https://api.openai.com/v1",
            Self::Other => "http://localhost:8080/v1",
        }
    }

    pub fn needs_key(self) -> bool {
        matches!(self, Self::OpenRouter | Self::OpenAi)
    }
}

/// A starting point for an ACP (Agent Client Protocol) Backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AcpPreset {
    Antigravity,
    Cursor,
    GrokBuild,
    Other,
}

impl AcpPreset {
    pub const ALL: [Self; 4] = [Self::Antigravity, Self::Cursor, Self::GrokBuild, Self::Other];

    pub fn name(self) -> &'static str {
        match self {
            Self::Antigravity => "Antigravity",
            Self::Cursor => "Cursor",
            Self::GrokBuild => "Grok Build",
            Self::Other => "Other ACP agent",
        }
    }
}

/// How Kandong talks to a Backend, and where it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Kind {
    /// `account` is the chosen `ChatGptAccount::id`; `None` is the first one.
    ChatGpt { account: Option<String> },
    /// `url` has no `/v1`.
    Anthropic { url: String },
    /// `url` ends in `/v1`.
    OpenAi { preset: OpenAiPreset, url: String },
    /// `command` replaces the preset's program if not empty; `arguments` are for `Other` only.
    Acp { preset: AcpPreset, command: String, arguments: Vec<String> },
    /// Google Translate. It only translates.
    Google { url: String },
    /// Firefox's translation models, on this computer. They only translate.
    Offline,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Vision {
    #[default]
    Auto,
    Yes,
    No,
}

/// How a Backend may change the dictionary's readings (多音字) for the context.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReadingMode {
    Off,
    /// The model picks one of the dictionary's readings for each word that has several.
    Choose,
    /// The model names any reading it thinks is wrong and gives the right one.
    Free,
}

/// What a request is for, so a Backend can think harder for some jobs than others.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Task {
    #[default]
    Translate,
    Explain,
}

/// How much a model thinks, per task: one of off, minimal, low, medium, high, xhigh, max, on, or ""
/// to leave it to the model.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Thinking {
    pub translate: String,
    pub explain: String,
}

impl Thinking {
    pub fn new(translate: &str, explain: &str) -> Self {
        Self { translate: translate.into(), explain: explain.into() }
    }

    pub fn of(&self, task: Task) -> &str {
        match task {
            Task::Translate => &self.translate,
            Task::Explain => &self.explain,
        }
    }
}

/// One AI endpoint the user can choose for Lookups.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendConfig {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// Empty is the first one the Backend offers.
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub vision: Vision,
    /// The user's choice; `None` follows the default, which may change with the URL.
    #[serde(default)]
    pub thinking: Option<Thinking>,
    #[serde(default)]
    pub reading_mode: Option<ReadingMode>,
}

pub const CHATGPT: &str = "chatgpt";
pub const OFFLINE: &str = "offline";

/// Ollama lists models that run on its own servers beside the ones here, as `name:cloud` or `name:120b-cloud`.
pub fn is_cloud_model(model: &str) -> bool {
    model.ends_with(":cloud") || model.ends_with("-cloud")
}

impl BackendConfig {
    fn new(name: &str, kind: Kind) -> Self {
        let id = gtk::glib::uuid_string_random().into();
        Self { id, name: name.into(), kind, model: String::new(), vision: Vision::Auto, thinking: None, reading_mode: None }
    }

    pub fn chatgpt() -> Self {
        Self { id: CHATGPT.into(), ..Self::new("ChatGPT", Kind::ChatGpt { account: None }) }
    }

    pub fn anthropic() -> Self {
        Self::new("Claude", Kind::Anthropic { url: "https://api.anthropic.com".into() })
    }

    pub fn openai(preset: OpenAiPreset) -> Self {
        Self::new(preset.name(), Kind::OpenAi { preset, url: preset.url().into() })
    }

    pub fn acp(preset: AcpPreset) -> Self {
        Self::new(preset.name(), Kind::Acp { preset, command: String::new(), arguments: vec![] })
    }

    pub fn google() -> Self {
        Self::new("Google Translate", Kind::Google { url: "https://translation.googleapis.com/language/translate/v2".into() })
    }

    pub fn offline() -> Self {
        Self { id: OFFLINE.into(), ..Self::new("Offline Translate", Kind::Offline) }
    }

    pub fn is_built_in(&self) -> bool {
        self.id == CHATGPT || self.id == OFFLINE
    }

    /// Whether it is an AI that can be asked things, rather than one that only translates.
    pub fn can_explain(&self) -> bool {
        !matches!(self.kind, Kind::Google { .. } | Kind::Offline)
    }

    /// Whether text sent to it stays on this computer.
    pub fn is_on_device(&self) -> bool {
        self.kind == Kind::Offline || self.is_at_localhost() && !is_cloud_model(&self.model)
    }

    /// Whether the server is on this computer, though it may pass text on.
    pub fn is_at_localhost(&self) -> bool {
        let (Kind::Anthropic { url } | Kind::OpenAi { url, .. } | Kind::Google { url }) = &self.kind else { return false };
        let host = gtk::glib::Uri::parse(url, gtk::glib::UriFlags::NONE).ok().and_then(|uri| uri.host());
        host.is_some_and(|host| ["localhost", "127.0.0.1", "::1"].contains(&host.as_str()))
    }

    /// Small models on this computer choose; large hosted ones correct freely (from `KandongEval`).
    pub fn reading_mode(&self) -> ReadingMode {
        self.reading_mode.unwrap_or(if self.is_on_device() { ReadingMode::Choose } else { ReadingMode::Free })
    }

    pub fn thinking(&self) -> Thinking {
        self.thinking.clone().unwrap_or_else(|| match &self.kind {
            Kind::OpenAi { preset: OpenAiPreset::LmStudio, .. } => Thinking::new("off", "low"),
            Kind::OpenAi { preset: OpenAiPreset::Ollama, .. } => Thinking::new("off", "off"),
            Kind::Acp { .. } => Thinking::new("low", ""),
            _ => Thinking::default(),
        })
    }

    /// Where its API key is in the keyring.
    pub fn key_account(&self) -> String {
        format!("api-key-{}", self.id)
    }

    /// Where a key from signing in to OpenRouter is. It is only ever sent to https://openrouter.ai.
    pub fn openrouter_account(&self) -> String {
        format!("openrouter-oauth-key-{}", self.id)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Typeface {
    /// LXGW WenKai, bundled.
    #[default]
    Kai,
    /// The desktop's own Chinese font.
    System,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Every Backend the user can choose, the built-in ones first.
    pub backends: Vec<BackendConfig>,
    /// A `BackendConfig::id`, or empty: there is no Backend until the user picks one (ADR 0013).
    pub default_backend: String,
    /// Used for ⇧ and `--local`; always on this computer, or empty.
    pub local_backend: String,
    /// HSK band at or below which words count as known; 0 is off.
    pub my_level: u8,
    /// Whether the panel's one-time questions have been answered.
    pub has_chosen_level: bool,
    pub has_answered_open_at_login: bool,
    /// Whether the default shortcuts were added, so that ones the user deletes stay deleted.
    pub has_added_shortcuts: bool,
    pub pinyin_for_unknown_only: bool,
    pub typeface: Typeface,
    pub always_explain: bool,
    /// The packs of Grammar patterns that are shown, as in `grammar::PACKS`.
    pub grammar: Vec<String>,
    /// The Workspace's folder; `~` is the home folder.
    pub workspace: String,
    /// 0 keeps History for ever.
    pub history_days: u32,
    pub check_for_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            backends: vec![BackendConfig::chatgpt(), BackendConfig::offline()],
            default_backend: String::new(),
            local_backend: String::new(),
            my_level: 0,
            has_chosen_level: false,
            has_answered_open_at_login: false,
            has_added_shortcuts: false,
            pinyin_for_unknown_only: false,
            typeface: Typeface::Kai,
            always_explain: false,
            grammar: vec![crate::grammar::PACKS[0].0.into()],
            workspace: "~/.config/kandong".into(),
            history_days: 90,
            check_for_updates: true,
        }
    }
}

/// `~/.config/kandong`, which holds the settings wherever the Workspace is.
pub fn folder() -> PathBuf {
    gtk::glib::user_config_dir().join("kandong")
}

impl Settings {
    /// Settings that can't be read are set aside rather than written over.
    pub fn load(folder: &Path) -> Self {
        let path = folder.join("settings.json");
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Self>(&text) {
                Ok(settings) => settings.normalized(),
                Err(error) => {
                    eprintln!("settings.json can't be read, so it was moved to settings.json.broken: {error}");
                    _ = std::fs::rename(&path, folder.join("settings.json.broken"));
                    Self::default()
                }
            },
            Err(_) => Self::from_first_version(folder).unwrap_or_default(),
        }
    }

    /// The first version had one Backend, in `backend.json`, and its key under `app kandong` alone.
    fn from_first_version(folder: &Path) -> Option<Self> {
        let old: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(folder.join("backend.json")).ok()?).ok()?;
        let url = old["url"].as_str()?.trim_end_matches('/').to_owned();
        let preset = OpenAiPreset::ALL.into_iter().find(|p| p.url() == url).unwrap_or(OpenAiPreset::Other);
        let mut config = BackendConfig::openai(preset);
        config.kind = Kind::OpenAi { preset, url };
        config.model = old["model"].as_str().unwrap_or_default().to_owned();
        if let Some(key) = secrets::first_version_key() {
            _ = secrets::set(&config.key_account(), "Kandong: API key", &key);
        }
        let mut settings = Self { default_backend: config.id.clone(), ..Self::default() };
        settings.backends.push(config);
        let settings = settings.normalized();
        _ = settings.save(folder);
        Some(settings)
    }

    pub fn save(&self, folder: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(folder)?;
        let partial = folder.join("settings.json.partial");
        std::fs::write(&partial, serde_json::to_string_pretty(self)? + "\n")?;
        std::fs::rename(partial, folder.join("settings.json"))
    }

    /// Default and Local point at Backends that exist, and a Local one on this computer, so an edit
    /// can't send text somewhere the user didn't choose.
    pub fn normalized(mut self) -> Self {
        if self.backend(CHATGPT).is_none() {
            self.backends.insert(0, BackendConfig::chatgpt());
        }
        if self.backend(OFFLINE).is_none() {
            self.backends.insert(1, BackendConfig::offline());
        }
        if self.backend(&self.default_backend).is_none() {
            self.default_backend.clear();
        }
        if !self.backend(&self.local_backend).is_some_and(BackendConfig::is_on_device) {
            self.local_backend.clear();
        }
        self
    }

    pub fn backend(&self, id: &str) -> Option<&BackendConfig> {
        self.backends.iter().find(|b| b.id == id)
    }

    /// The Backend for a Lookup. `None` for a Local one never falls back to the Default.
    pub fn backend_for(&self, local: bool) -> Option<&BackendConfig> {
        self.backend(if local { &self.local_backend } else { &self.default_backend }).filter(|b| !local || b.is_on_device())
    }

    /// The Workspace's folder with `~` expanded.
    pub fn workspace_folder(&self) -> PathBuf {
        match self.workspace.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => gtk::glib::home_dir().join(rest.trim_start_matches('/')),
            _ => PathBuf::from(&self.workspace),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_edits() {
        let mut settings = Settings::default();
        let (ollama, router) = (BackendConfig::openai(OpenAiPreset::Ollama), BackendConfig::openai(OpenAiPreset::OpenRouter));
        (settings.default_backend, settings.local_backend) = (router.id.clone(), ollama.id.clone());
        settings.backends.extend([ollama, router]);
        let again: Settings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(again, settings);
        assert!(settings.backend_for(true).unwrap().is_on_device());

        // Pointed at another machine, it is no longer Local, and nothing takes its place.
        settings.backends[2].kind = Kind::OpenAi { preset: OpenAiPreset::Ollama, url: "http://192.168.1.5:11434/v1".into() };
        assert!(settings.backend_for(true).is_none());
        assert_eq!(settings.normalized().local_backend, "");
        // The same server, but a model that Ollama runs elsewhere.
        let mut ollama = BackendConfig::openai(OpenAiPreset::Ollama);
        assert!(ollama.is_on_device());
        for model in ["gpt-oss:120b-cloud", "glm-5:cloud"] {
            ollama.model = model.into();
            let settings = Settings { local_backend: ollama.id.clone(), backends: vec![ollama.clone()], ..Settings::default() };
            assert!(
                !ollama.is_on_device() && settings.backend_for(true).is_none() && settings.normalized().local_backend.is_empty()
            );
        }
        // Google is never Local; the translator on this computer can be.
        let google = BackendConfig::google();
        let settings = Settings { local_backend: google.id.clone(), backends: vec![google], ..Settings::default() }.normalized();
        assert_eq!((settings.local_backend.as_str(), settings.backend(OFFLINE).unwrap().is_on_device()), ("", true));
        // Settings from an older or newer version.
        let partial: Settings = serde_json::from_str("{\"my_level\": 3, \"from_the_future\": 1}").unwrap();
        assert_eq!((partial.my_level, partial.history_days), (3, 90));
    }
}
