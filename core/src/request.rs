//! What a Backend is asked.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::text::has_han;

/// Chinese to English, or English to Chinese.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    Learn,
    Reverse,
}

impl Direction {
    /// Text with any Chinese in it is read; anything else is said in Chinese.
    pub fn of(text: &str) -> Self {
        if has_han(text) { Self::Learn } else { Self::Reverse }
    }
}

/// Sets how much a model may think before it answers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Task {
    /// Learn, Reverse and reading text in images: short, structured replies the user is waiting on.
    #[default]
    Translate,
    Explain,
}

/// How a Backend may change the dictionary's readings for the context (多音字).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReadingMode {
    /// The dictionary's readings stand.
    Off,
    /// For each word with more than one reading, the model picks one of the dictionary's.
    Choose,
    /// The model names any reading it thinks is wrong and gives the right one.
    Free,
}

/// One prompt to a Backend.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub system: String,
    pub user: String,
    /// PNG data for image Sources (Backends without vision never receive one).
    pub image: Option<Vec<u8>>,
    /// When set, the reply must be one JSON object matching this schema.
    pub schema: Option<Value>,
    /// Roughly how many characters the reply will be, so Backends with a small context can leave room.
    pub expected_reply_length: usize,
    /// The JSON property worth showing while the reply is still coming in, e.g. "translation".
    pub stream_field: Option<&'static str>,
    pub task: Task,
}

impl Request {
    pub fn new(system: impl Into<String>, user: impl Into<String>) -> Self {
        Self {
            system: system.into(),
            user: user.into(),
            image: None,
            schema: None,
            expected_reply_length: 500,
            stream_field: None,
            task: Task::Translate,
        }
    }
}
