//! The instant, dictionary-only part of a Result. The serialised form is KandongKit's.

use std::collections::HashSet;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::passages::Passage;
use crate::pinyin::{self, Syllable};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Word,
    /// Non-Chinese text (English, @mentions, URLs, punctuation, whitespace) left untouched.
    PassThrough,
}

/// One piece of looked-up text: a Chinese word or a Pass-through token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub id: i64,
    pub kind: Kind,
    /// Simplified form (the same as `original` for Simplified or non-Chinese text).
    pub text: String,
    /// The text exactly as it appeared.
    pub original: String,
    /// One per character when `is_aligned`, otherwise the whole word's reading.
    pub syllables: Vec<Syllable>,
    pub definitions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hsk_level: Option<u8>,
    /// Other dictionary readings for the word, e.g. "liǎo" for 了.
    pub alternative_readings: Vec<String>,
    /// The AI changed the dictionary's reading for this context.
    pub reading_corrected: bool,
    pub add_on_glosses: Vec<AddOnGloss>,
}

/// An Add-on dictionary's meaning for a word.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddOnGloss {
    pub source: String,
    pub text: String,
}

impl Segment {
    pub fn pass_through(id: i64, text: String, original: String) -> Self {
        Self {
            id,
            kind: Kind::PassThrough,
            text,
            original,
            syllables: vec![],
            definitions: vec![],
            hsk_level: None,
            alternative_readings: vec![],
            reading_corrected: false,
            add_on_glosses: vec![],
        }
    }

    pub fn is_word(&self) -> bool {
        self.kind == Kind::Word
    }

    pub fn is_aligned(&self) -> bool {
        self.syllables.len() == self.text.chars().count()
    }

    pub fn is_traditional(&self) -> bool {
        self.original != self.text
    }

    pub fn pinyin(&self) -> String {
        pinyin::display(&self.syllables)
    }

    /// CC-CEDICT's first senses, or an Add-on's when CC-CEDICT doesn't know the word.
    pub fn gloss(&self) -> String {
        if self.definitions.is_empty() {
            self.add_on_glosses.iter().map(|g| g.text.as_str()).collect::<Vec<_>>().join("; ")
        } else {
            self.definitions[..self.definitions.len().min(3)].join("; ")
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfflineAnalysis {
    pub source: String,
    pub segments: Vec<Segment>,
    /// Long text's Passages; empty when the text is shown whole.
    pub passages: Vec<AnalysedPassage>,
}

impl OfflineAnalysis {
    pub fn words(&self) -> impl Iterator<Item = &Segment> {
        self.segments.iter().filter(|s| s.is_word())
    }

    /// Some of the Passages by themselves. The words keep the ids they have in the whole text.
    pub fn part(&self, passages: &[i64]) -> Self {
        let wanted: Vec<_> = self.passages.iter().filter(|p| passages.contains(&p.passage.id)).collect();
        Self {
            source: wanted.iter().map(|p| p.passage.text.as_str()).collect::<Vec<_>>().join("\n"),
            segments: wanted.iter().flat_map(|p| self.segments[p.range()].to_vec()).collect(),
            passages: vec![],
        }
    }

    /// Each word once, in reading order. One read two ways (还 hái, 还 huán) appears once a reading.
    pub fn unique_words(&self) -> Vec<&Segment> {
        let mut seen = HashSet::new();
        self.words().filter(|word| seen.insert((&word.text, word.pinyin().to_lowercase()))).collect()
    }
}

/// A Passage and its part of the analysis.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysedPassage {
    pub passage: Passage,
    /// Its segments, as a start and end in `OfflineAnalysis::segments`.
    pub segments: (usize, usize),
}

impl AnalysedPassage {
    pub fn range(&self) -> Range<usize> {
        self.segments.0..self.segments.1
    }
}
