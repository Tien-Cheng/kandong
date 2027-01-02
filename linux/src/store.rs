//! History, Encounter counts and the answers that can be reused, in SQLite (ADR 0011).
//! The tables are the Mac's, so its database would open here.

use std::collections::HashMap;
use std::path::Path;

/// Where a Lookup's text came from. Stored by the names KandongKit uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    Selection,
    ScreenCapture,
    Clipboard,
    /// A `kandong://lookup` link or `kandong lookup`.
    OtherApp,
    History,
    Vocabulary,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Self::Selection => "Selection",
            Self::ScreenCapture => "Screen capture",
            Self::Clipboard => "Clipboard",
            Self::OtherApp => "Other app",
            Self::History => "History",
            Self::Vocabulary => "Vocabulary",
        }
    }
}

/// One past Lookup.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub id: i64,
    /// Unix seconds.
    pub date: f64,
    pub source: Source,
    /// English → Chinese.
    pub reverse: bool,
    pub text: String,
    /// The Translation; for Reverse, the Chinese.
    pub translation: String,
    /// A long text's Translation by Passage, in order ("" where there was none); empty otherwise.
    pub passages: Vec<String>,
    /// The Backend's label when it was asked.
    pub backend: String,
    pub backend_id: String,
    /// Whether that Backend kept the text on this computer.
    pub backend_was_local: bool,
}

/// What a Lookup's answer adds to its entry.
#[derive(Clone, Debug, Default)]
pub struct Answered<'a> {
    pub translation: &'a str,
    pub passages: &'a [String],
    pub backend: &'a str,
    pub backend_id: &'a str,
    pub backend_was_local: bool,
}

/// Can be used from any thread.
pub struct Store {}

impl Store {
    pub fn open(_path: &Path) -> Result<Self, String> {
        Ok(Self {})
    }

    /// For tests, and when the file can't be opened.
    pub fn in_memory() -> Self {
        Self {}
    }

    /// The entry's id; `None` if it couldn't be saved.
    pub fn record(&self, _source: Source, _reverse: bool, _text: &str) -> Option<i64> {
        None
    }

    pub fn set_answer(&self, _id: i64, _answer: &Answered) {}

    /// Newest first. `search` is matched in the text and the Translation, and `%` in it is a plain %.
    pub fn recent(&self, _limit: usize, _search: &str) -> Vec<Entry> {
        vec![]
    }

    /// Deletes a Lookup, and every answer about its text.
    pub fn delete(&self, _id: i64) {}

    pub fn clear(&self) {}

    /// Deletes what is older than `days`, now and as time passes; 0 keeps everything.
    pub fn set_retention(&self, _days: u32) {}

    /// Counts a later Lookup whose text has these Vocabulary words, once each.
    pub fn count_encounters(&self, _words: &[String]) {}

    pub fn encounters(&self) -> HashMap<String, u32> {
        HashMap::new()
    }
}
