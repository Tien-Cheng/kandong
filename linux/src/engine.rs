//! The steps of a Lookup that don't involve the interface. Everything blocks but `offline`, which is
//! quick enough to wait for off the main thread.

use std::collections::BTreeMap;
use std::sync::Arc;

use kandong_core::analysis::OfflineAnalysis;
use kandong_core::analyzer::OfflineAnalyzer;
use kandong_core::passages;

use crate::ai::{Backend, Cancel, Error};
use crate::workspace::Workspace;

/// What has arrived of an answer.
#[derive(Clone, Debug)]
pub enum Event {
    /// The model is thinking before it answers.
    Thinking,
    /// A short text's Translation so far; for Reverse, the Chinese so far.
    Translation(String),
    /// A long text's so far, by `Passage::id`, and the one still being written.
    Passages { texts: BTreeMap<i64, String>, writing: Option<i64> },
    /// The same words with readings corrected for the context. For Reverse, the Chinese analysed.
    Analysis(OfflineAnalysis),
}

#[derive(Clone, Debug, Default)]
pub struct Answer {
    /// The whole Translation; for Reverse, the whole Chinese.
    pub translation: String,
    /// A long text's by `Passage::id`; empty for a short one. Some may be missing: see `error`.
    pub passages: BTreeMap<i64, String>,
    /// Reverse: a remark on register or usage, or empty.
    pub note: String,
    /// The Chinese that was read or written, with its readings corrected.
    pub analysis: OfflineAnalysis,
    /// What stopped the rest from being translated, when some of it was.
    pub error: Option<Error>,
}

#[derive(Clone)]
pub struct Engine {
    pub analyzer: Arc<OfflineAnalyzer>,
    pub workspace: Arc<Workspace>,
}

impl Engine {
    /// The dictionary's Reading and Word breakdown, in Passages if the text is long.
    pub fn offline(&self, text: &str) -> OfflineAnalysis {
        let passages = passages::split(text);
        if passages.is_empty() { self.analyzer.analyze(text) } else { self.analyzer.analyze_passages(&passages, text) }
    }

    /// Chinese → English. `analysis` is `offline`'s. `have` is what earlier tries translated, by
    /// `Passage::id`: only the rest is asked for, and the answer has both.
    pub fn learn(
        &self,
        _analysis: &OfflineAnalysis,
        _have: &BTreeMap<i64, String>,
        _backend: &dyn Backend,
        _cancel: &Cancel,
        _on_event: &mut dyn FnMut(Event),
    ) -> Result<Answer, Error> {
        Err(Error::Failed("Not built yet.".into()))
    }

    /// English, or mixed text, → Chinese. Long text goes by the Passages of `text`.
    pub fn reverse(
        &self,
        _text: &str,
        _have: &BTreeMap<i64, String>,
        _backend: &dyn Backend,
        _cancel: &Cancel,
        _on_event: &mut dyn FnMut(Event),
    ) -> Result<Answer, Error> {
        Err(Error::Failed("Not built yet.".into()))
    }

    /// Markdown about `chinese`, giving `on_text` what has arrived so far. Text too long for the
    /// Backend is explained in parts, one after another, with a rule between them.
    pub fn explain(
        &self,
        _chinese: &str,
        _translation: &str,
        _backend: &dyn Backend,
        _cancel: &Cancel,
        _on_text: &mut dyn FnMut(&str),
    ) -> Result<String, Error> {
        Err(Error::Failed("Not built yet.".into()))
    }

    /// The text in a picture, for a Backend that reads images.
    pub fn transcribe(&self, _png: &[u8], _backend: &dyn Backend, _cancel: &Cancel) -> Result<String, Error> {
        Err(Error::Failed("Not built yet.".into()))
    }
}

/// Chinese mixed with English worth translating, which the user may want either way: read as it is,
/// or said all in Chinese. URLs, @mentions and numbers aren't worth translating.
pub fn is_mixed(_text: &str) -> bool {
    false
}
