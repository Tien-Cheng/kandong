//! How a Backend is set up. Written as the Mac writes it, so settings can move between them.

use reqwest::Url;
use serde::{Deserialize, Serialize};

use super::reasoning::ReasoningSettings;
use crate::request::ReadingMode;

/// A starting point for an OpenAI-compatible Backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Preset {
    LmStudio,
    Ollama,
    #[serde(rename = "openAI")]
    OpenAi,
    #[default]
    Other,
}

impl Preset {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::LmStudio => "LM Studio",
            Self::Ollama => "Ollama",
            Self::OpenAi => "OpenAI",
            Self::Other => "Other OpenAI-compatible server",
        }
    }

    pub fn base_url(self) -> &'static str {
        match self {
            Self::LmStudio => "http://localhost:1234/v1",
            Self::Ollama => "http://localhost:11434/v1",
            Self::OpenAi => "https://api.openai.com/v1",
            Self::Other => "http://localhost:8080/v1",
        }
    }

    /// Hosted services need an API key; local servers don't.
    pub fn needs_key(self) -> bool {
        self == Self::OpenAi
    }

    /// Small local models translate without thinking; hosted ones are left to decide.
    fn default_reasoning(self) -> ReasoningSettings {
        match self {
            Self::LmStudio => ReasoningSettings::new("off", "low"),
            Self::Ollama => ReasoningSettings::new("off", "off"),
            Self::OpenAi | Self::Other => ReasoningSettings::default(),
        }
    }
}

/// Whether an OpenAI-compatible model can read images.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Vision {
    #[default]
    Auto,
    Yes,
    No,
}

/// An OpenAI-compatible Backend: LM Studio, Ollama or a hosted API.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenAiConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub preset: Preset,
    #[serde(rename = "openAI")]
    pub settings: OpenAiSettings,
    /// The user's choice; none follows the default, which may change with the URL or a later release.
    #[serde(rename = "readingModeSetting", default, skip_serializing_if = "Option::is_none")]
    pub reading_mode: Option<ReadingMode>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiSettings {
    /// Includes the `/v1`.
    #[serde(rename = "baseURL")]
    pub base_url: String,
    /// Empty means the first the server offers.
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub vision: Vision,
    /// How much the model thinks per task; none means the preset's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningSettings>,
}

impl OpenAiConfig {
    pub fn new(preset: Preset, id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: preset.display_name().into(),
            preset,
            settings: OpenAiSettings {
                base_url: preset.base_url().into(),
                model: String::new(),
                vision: Vision::Auto,
                reasoning: None,
            },
            reading_mode: None,
        }
    }

    /// Whether text sent to it stays on this computer.
    pub fn is_on_device(&self) -> bool {
        Url::parse(self.settings.base_url.trim()).is_ok_and(|url| super::http::is_this_computer(&url))
    }

    /// Small models on this computer choose among the dictionary's readings; large hosted ones are
    /// better at correcting them freely (measured with the Mac's `KandongEval`).
    pub fn reading_mode(&self) -> ReadingMode {
        self.reading_mode.unwrap_or(if self.is_on_device() { ReadingMode::Choose } else { ReadingMode::Free })
    }

    pub fn reasoning(&self) -> ReasoningSettings {
        self.settings.reasoning.clone().unwrap_or_else(|| self.preset.default_reasoning())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_mac_writes() {
        let config: OpenAiConfig = serde_json::from_str(
            r#"{"id":"lmstudio","name":"LM Studio","type":"openAICompatible","preset":"lmStudio",
                "openAI":{"baseURL":"http://localhost:1234/v1","model":"","vision":"auto"}}"#,
        )
        .unwrap();
        assert_eq!(config, OpenAiConfig::new(Preset::LmStudio, "lmstudio"));
        assert_eq!(config.reasoning(), ReasoningSettings::new("off", "low"));
    }

    #[test]
    fn knows_what_stays_on_this_computer() {
        let at = |url: &str| {
            let mut config = OpenAiConfig::new(Preset::Other, "x");
            config.settings.base_url = url.into();
            config
        };
        for url in ["http://localhost:1234/v1", "http://LOCALHOST/v1", "http://127.0.0.1:1/v1", " http://[::1]:8080/v1"] {
            assert!(at(url).is_on_device(), "{url}");
            assert_eq!(at(url).reading_mode(), ReadingMode::Choose);
        }
        for url in ["http://192.168.1.5:1234/v1", "https://localhost.example.com/v1", "localhost:1234", ""] {
            assert!(!at(url).is_on_device(), "{url}");
            assert_eq!(at(url).reading_mode(), ReadingMode::Free);
        }
    }
}
