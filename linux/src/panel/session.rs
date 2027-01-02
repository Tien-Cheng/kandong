//! Everything the panel shows for one Lookup, filled in as each step finishes.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use gtk::glib;
use kandong_core::analysis::{OfflineAnalysis, Segment};
use kandong_core::chunker;
use kandong_core::passages::{self, Passage};
use kandong_core::request::Direction;
use kandong_core::text::{has_han, is_newline};
use kandong_core::translated;

use crate::ai;
use crate::engine::is_mixed;
use crate::settings::{BackendConfig, Settings};
use crate::store::{Entry, Source};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    /// Waiting for the dictionary, or for the text itself.
    #[default]
    Reading,
    ReadingPicture,
    Translating,
    Done,
    Failed(String),
    /// The Reading is all there is: there is no Backend to ask.
    NoBackend,
    /// Said instead of a Result, e.g. that nothing is selected.
    Message(String),
}

/// An Explanation of the text or of one Passage.
#[derive(Clone, Debug, Default)]
pub struct Explanation {
    pub text: String,
    pub is_writing: bool,
    pub error: Option<String>,
}

impl Explanation {
    pub fn is_shown(&self) -> bool {
        self.is_writing || !self.text.is_empty() || self.error.is_some()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Progress {
    #[default]
    Waiting,
    Writing,
    Done,
    Missing,
}

/// One Passage of a long text.
#[derive(Clone, Debug)]
pub struct Part {
    pub passage: Passage,
    /// False for a URL, say, which is shown once, as it is.
    pub needs_translation: bool,
    /// Its English; for Reverse, its Chinese.
    pub translation: String,
    pub progress: Progress,
    pub explanation: Explanation,
}

impl Part {
    pub fn new(passage: Passage, reverse: bool) -> Self {
        let direction = if reverse { Direction::Reverse } else { Direction::Learn };
        let needs_translation = translated::needs_translation(&passage.text, direction);
        let progress = if needs_translation { Progress::Waiting } else { Progress::Done };
        Self { passage, needs_translation, translation: String::new(), progress, explanation: Explanation::default() }
    }

    /// The Chinese in it, once there is some.
    pub fn chinese(&self, reverse: bool) -> Option<&str> {
        let text = if reverse && self.needs_translation { &self.translation } else { &self.passage.text };
        (self.progress == Progress::Done && has_han(text)).then_some(text)
    }

    /// The room above it, as the text has it: a new paragraph starts apart; the lines of a chat or a
    /// verse, and a cut inside a paragraph, read on.
    pub fn gap(&self, previous: Option<&Self>, reverse: bool) -> i32 {
        let Some(previous) = previous else { return 0 };
        let breaks = self.passage.leading.chars().filter(|c| is_newline(c.encode_utf8(&mut [0; 4]))).count();
        let is_line = |part: &Self| passages::weight(&part.passage.text) <= 30.0;
        if breaks > 1 {
            24
        } else if !reverse && !self.needs_translation && !previous.needs_translation {
            4
        } else if breaks == 1 && !(is_line(self) && is_line(previous)) {
            24
        } else {
            14
        }
    }
}

/// Something only a Backend can do, which may have to wait until the user says which.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// The whole Lookup again.
    Again,
    Flip,
    Regenerate,
    /// The Passages that are missing.
    Rest,
    Explain {
        /// A Passage's place in `parts`; `None` is the whole text.
        part: Option<usize>,
        regenerate: bool,
    },
}

#[derive(Clone, Default)]
pub struct Session {
    pub source: Source,
    /// Asked with `--local`: only ever a Backend on this computer.
    pub local: bool,
    /// The Backend answering, as it was when the Lookup started.
    pub config: Option<BackendConfig>,
    /// What answered a History entry whose Backend is gone, or is no longer on this computer.
    pub missing: Option<String>,
    /// What the user looked up, and how much was left out of it.
    pub text: String,
    pub is_cut: bool,
    /// The picture, so another Backend can read it again.
    pub picture: Option<glib::Bytes>,
    pub reverse: bool,
    pub status: Status,
    pub is_thinking: bool,
    /// The whole Translation is here, though its readings may still be being corrected.
    pub is_translated: bool,
    /// That was written to History, and has to be put right if the engine turns some of it down.
    pub is_kept_early: bool,
    /// The Chinese being studied: the text, or for Reverse the Backend's.
    pub analysis: OfflineAnalysis,
    /// A long text's Passages; empty when it is shown whole.
    pub parts: Vec<Part>,
    /// An old Reverse entry: its English isn't known by Passage.
    pub hides_source: bool,
    /// For Reverse, the Chinese.
    pub translation: String,
    pub note: String,
    pub explanation: Explanation,
    /// The Backend the user picked to explain instead.
    pub explainer: Option<BackendConfig>,
    /// When a Reused answer was given.
    pub reused: Option<f64>,
    pub entry: Option<i64>,
    pub is_reopened: bool,
    pub question: Option<Ask>,
    pub may_ask_login: bool,
    pub traditional: bool,
    /// The word in the card, as an index into the segments.
    pub selected: Option<usize>,
    /// The grammar pattern that is open, by its name, and its words.
    pub pattern: Option<(String, BTreeSet<usize>)>,
}

impl Session {
    pub fn word(&self) -> Option<&Segment> {
        self.analysis.segments.get(self.selected?)
    }

    pub fn has_chinese(&self) -> bool {
        self.analysis.segments.iter().any(Segment::is_word)
    }

    pub fn is_long(&self) -> bool {
        !self.parts.is_empty()
    }

    /// Mixed Chinese and English, which can be read as it is or said all in Chinese.
    pub fn can_flip(&self) -> bool {
        is_mixed(&self.text)
    }

    /// Whether a shortcut pressed again may say it the other way with the Backend that answered. The Local
    /// one may not if that would send the text off this computer.
    pub fn is_for(&self, local: bool) -> bool {
        !local || self.config.as_ref().map_or(self.local, BackendConfig::is_on_device)
    }

    /// A word of each reading, in order: 还 hái and 还 huán are two.
    pub fn unique_words(&self) -> Vec<usize> {
        let mut seen = HashSet::new();
        let segments = self.analysis.segments.iter().enumerate().filter(|(_, s)| s.is_word());
        segments.filter(|(_, s)| seen.insert((&s.text, s.pinyin().to_lowercase()))).map(|(at, _)| at).collect()
    }

    /// The segments of one Passage, by `Passage::id`; of a text shown whole, all.
    pub fn range(&self, part: Option<i64>) -> std::ops::Range<usize> {
        let Some(id) = part else { return 0..self.analysis.segments.len() };
        self.analysis.passages.iter().find(|p| p.passage.id == id).map_or(0..0, |p| p.range())
    }

    /// The Passage a word is in, as an index into `parts`.
    pub fn part_of(&self, word: usize) -> Option<usize> {
        self.parts.iter().position(|part| self.range(Some(part.passage.id)).contains(&word))
    }

    /// The sentence a word is in, to save with it.
    pub fn sentence(&self, word: usize) -> String {
        let range = self.part_of(word).map_or(0..self.analysis.segments.len(), |at| self.range(Some(self.parts[at].passage.id)));
        let text = |segments: &[Segment]| segments.iter().map(|s| s.original.as_str()).collect::<String>();
        let before = text(&self.analysis.segments[range.start..word]).len();
        let mut end = 0;
        let sentence = chunker::sentences(&text(&self.analysis.segments[range])).into_iter().find(|sentence| {
            end += sentence.len();
            before < end
        });
        sentence.unwrap_or_default().trim().to_owned()
    }

    /// Of the text, or of one of `parts`.
    pub fn explanation_mut(&mut self, part: Option<usize>) -> Option<&mut Explanation> {
        match part {
            Some(at) => self.parts.get_mut(at).map(|part| &mut part.explanation),
            None => Some(&mut self.explanation),
        }
    }

    /// The Passages' Translations as one, with what has none as it is.
    pub fn joined(&self) -> String {
        let text = |p: &Part| if p.needs_translation { p.translation.clone() } else { p.passage.text.clone() };
        let texts: Vec<Passage> = self.parts.iter().map(|p| Passage { text: text(p), ..p.passage.clone() }).collect();
        passages::join(&texts, !self.reverse, |passage| &passage.text)
    }

    pub fn untranslated(&self) -> usize {
        self.parts.iter().filter(|part| part.progress != Progress::Done).count()
    }

    /// The Passages already translated, for the engine to leave alone.
    pub fn translated(&self) -> BTreeMap<i64, String> {
        let done = self.parts.iter().filter(|part| part.needs_translation && part.progress == Progress::Done);
        done.map(|part| (part.passage.id, part.translation.clone())).collect()
    }

    /// What can be explained now: the Chinese, and the English beside it.
    pub fn to_explain(&self, part: Option<usize>) -> Option<(String, String)> {
        if matches!(self.status, Status::Reading | Status::ReadingPicture | Status::Translating) {
            return None;
        }
        let Some(part) = part else {
            let english = if self.reverse { &self.text } else { &self.translation };
            return self.has_chinese().then(|| (self.analysis.source.clone(), english.clone()));
        };
        let part = self.parts.get(part)?;
        let english = if self.reverse { &part.passage.text } else { &part.translation };
        Some((part.chinese(self.reverse)?.to_owned(), english.clone()))
    }
}

/// The Backend that was asked for a History entry, to ask it more. `None` if it is gone, or kept text
/// on this computer then and doesn't now: the user has to say where the text may go. An entry without
/// an id goes by the Backend's label, which doesn't say where it was, so only one on this computer
/// is taken at its word.
pub fn backend_of(settings: &Settings, entry: &Entry) -> Option<BackendConfig> {
    if entry.backend_id.is_empty() {
        let same = |b: &&BackendConfig| b.is_on_device() && !entry.backend.is_empty() && ai::backend(b).label() == entry.backend;
        return settings.backends.iter().find(same).cloned();
    }
    settings.backend(&entry.backend_id).filter(|b| b.is_on_device() || !entry.backend_was_local).cloned()
}

/// The Backend a Lookup used, with its settings as they are now. One that kept the text on this
/// computer and has since been pointed elsewhere is used as it was: sending the text to another
/// machine is for the user to choose.
pub fn latest(settings: &Settings, used: &BackendConfig) -> BackendConfig {
    settings.backend(&used.id).filter(|now| now.is_on_device() || !used.is_on_device()).unwrap_or(used).clone()
}

pub fn asks_about_level(settings: &Settings) -> bool {
    !settings.has_chosen_level && settings.my_level == 0
}

/// Words at or below My level count as known.
pub fn is_known(word: &Segment, my_level: u8) -> bool {
    word.hsk_level.is_some_and(|level| level <= my_level)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Kind, OpenAiPreset};

    #[test]
    fn text_kept_here_stays_here() {
        let mut settings = Settings::default();
        let ollama = BackendConfig::openai(OpenAiPreset::Ollama);
        let router = BackendConfig::openai(OpenAiPreset::OpenRouter);
        settings.backends.extend([ollama.clone(), router.clone()]);
        let entry = |config: &BackendConfig| Entry {
            backend: config.name.clone(),
            backend_id: config.id.clone(),
            backend_was_local: config.is_on_device(),
            ..Entry::default()
        };
        assert_eq!(backend_of(&settings, &entry(&ollama)), Some(ollama.clone()));
        assert_eq!(backend_of(&settings, &entry(&router)), Some(router.clone()));
        assert_eq!(backend_of(&settings, &Entry { backend: "Gone".into(), ..Entry::default() }), None);

        // The Backend on this computer now points at another one.
        settings.backends[2].kind = Kind::OpenAi { preset: OpenAiPreset::Ollama, url: "https://example.com/v1".into() };
        settings.backends[2].model = "new".into();
        assert_eq!(latest(&settings, &ollama), ollama);
        assert_eq!(backend_of(&settings, &entry(&ollama)), None);
        // Other edits are followed.
        settings.backends[3].model = "new".into();
        assert_eq!(latest(&settings, &router).model, "new");
    }

    #[test]
    fn the_local_shortcut_stays_here() {
        let ollama = BackendConfig::openai(OpenAiPreset::Ollama);
        let router = BackendConfig::openai(OpenAiPreset::OpenRouter);
        let session = |local, config: Option<&BackendConfig>| Session { local, config: config.cloned(), ..Session::default() };
        assert!(!session(false, Some(&router)).is_for(true));
        // Asked with the Local shortcut, then again with another Backend the user picked.
        assert!(!session(true, Some(&router)).is_for(true));
        assert!(session(false, Some(&ollama)).is_for(true) && session(true, Some(&ollama)).is_for(true));
        // With no Backend there is nothing to send, but there may be a Local one to ask.
        assert!(session(true, None).is_for(true) && !session(false, None).is_for(true));
        assert!(session(false, Some(&router)).is_for(false) && session(true, Some(&ollama)).is_for(false));
    }

    #[test]
    fn finds_the_sentence_and_the_words() {
        let word = |id, text: &str, pinyin: &str| Segment {
            kind: kandong_core::analysis::Kind::Word,
            syllables: vec![kandong_core::pinyin::Syllable::marked(pinyin)],
            ..Segment::pass_through(id, text.into(), text.into())
        };
        let stop = |id| Segment::pass_through(id, "。".into(), "。".into());
        let segments =
            vec![word(0, "还", "hái"), stop(1), word(2, "还", "huán"), word(3, "你", "nǐ"), stop(4), word(5, "还", "Hái")];
        let session = Session { analysis: OfflineAnalysis { segments, ..OfflineAnalysis::default() }, ..Session::default() };
        assert_eq!(session.sentence(0), "还。");
        assert_eq!(session.sentence(3), "还你。");
        assert_eq!(session.sentence(5), "还");
        assert_eq!(session.unique_words(), [0, 2, 3]);
    }
}
