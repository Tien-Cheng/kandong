//! The instant Reading and Word breakdown for a text, from data on the computer alone.

use std::collections::HashSet;

use unicode_normalization::UnicodeNormalization;

use crate::analysis::{AddOnGloss, AnalysedPassage, Kind, OfflineAnalysis, Segment};
use crate::cedict::CeDict;
use crate::hsk::HskTable;
use crate::passages::Passage;
use crate::pinyin::{self, Syllable};
use crate::script;
use crate::segmenter::{Segmenter, Token};
use crate::text::is_han;

pub struct OfflineAnalyzer {
    dict: CeDict,
    hsk: HskTable,
    segmenter: Box<dyn Segmenter>,
}

/// A word before dictionary lookup, in characters of the text.
struct Piece {
    start: usize,
    length: usize,
    syllables: Option<Vec<Syllable>>,
}

impl OfflineAnalyzer {
    pub fn new(dict: CeDict, hsk: HskTable, segmenter: Box<dyn Segmenter>) -> Self {
        Self { dict, hsk, segmenter }
    }

    pub fn dict(&self) -> &CeDict {
        &self.dict
    }

    pub fn analyze(&self, source: &str) -> OfflineAnalysis {
        OfflineAnalysis { source: source.to_owned(), segments: self.segments(source), passages: vec![] }
    }

    /// Long text, Passage by Passage. A word's id says which Passage it is in, so Passages can be
    /// analysed as they arrive and keep their words' ids.
    pub fn analyze_passages(&self, passages: &[Passage], source: &str) -> OfflineAnalysis {
        let mut analysis = OfflineAnalysis { source: source.to_owned(), ..Default::default() };
        for passage in passages {
            let start = analysis.segments.len();
            analysis.segments.extend(self.segments(&passage.text).into_iter().map(|mut segment| {
                // Words past the ten thousandth are numbered apart, so no two Passages share an id.
                segment.id += if segment.id < 10_000 { passage.id * 10_000 } else { (passage.id + 1) * 1_000_000_000_000 };
                segment
            }));
            analysis.passages.push(AnalysedPassage { passage: passage.clone(), segments: (start, analysis.segments.len()) });
        }
        analysis
    }

    fn segments(&self, source: &str) -> Vec<Segment> {
        let original: Vec<char> = source.chars().collect();
        let simplified = script::simplified(&original, &self.dict);
        let mut segments = vec![];
        let mut at = 0;
        while at < original.len() {
            let han = is_han(original[at]);
            let length = original[at..].iter().take_while(|c| is_han(**c) == han).count();
            if han {
                let mut start = at;
                let tokens = self.segmenter.segment(&simplified[at..at + length], &self.dict, &self.hsk);
                let pieces = tokens.into_iter().map(|Token { length, syllables }| {
                    start += length;
                    Piece { start: start - length, length, syllables }
                });
                for piece in self.merge_add_on_words(pieces.collect(), &simplified) {
                    let range = piece.start..piece.start + piece.length;
                    segments.push(self.word(
                        segments.len() as i64,
                        simplified[range.clone()].iter().collect(),
                        original[range].iter().collect(),
                        piece.syllables.as_deref(),
                    ));
                }
            } else {
                let text: String = original[at..at + length].iter().collect();
                segments.push(Segment::pass_through(segments.len() as i64, text.clone(), text));
            }
            at += length;
        }
        segments
    }

    /// Joins neighbouring words that make a word only an Add-on dictionary has (多 + 摸 → 多摸). The
    /// longest such word wins. Words CC-CEDICT also has are left as they were split.
    fn merge_add_on_words(&self, pieces: Vec<Piece>, text: &[char]) -> Vec<Piece> {
        if !self.dict.has_add_ons() {
            return pieces;
        }
        let mut result: Vec<Piece> = vec![];
        let mut rest = pieces.as_slice();
        while let [first, ..] = rest {
            let mut word = String::new();
            let mut count = 1;
            for (index, piece) in rest.iter().enumerate() {
                word.extend(&text[piece.start..piece.start + piece.length]);
                if word.chars().count() > self.dict.max_word_length {
                    break;
                }
                if index > 0 && self.dict.is_add_on_word(&word) {
                    count = index + 1;
                }
            }
            let (run, after) = rest.split_at(count);
            result.push(Piece {
                start: first.start,
                length: run.iter().map(|p| p.length).sum(),
                syllables: run.iter().map(|p| p.syllables.clone()).collect::<Option<Vec<_>>>().map(|s| s.concat()),
            });
            rest = after;
        }
        result
    }

    fn word(&self, id: i64, text: String, original: String, reading: Option<&[Syllable]>) -> Segment {
        let entry = self.dict.best_entry(&text, reading);
        let syllables = match (entry, reading) {
            // The dictionary's citation tones (这个 zhè ge), unless the context reads it another way.
            (Some(entry), Some(reading)) if entry.folded != pinyin::folded(&pinyin::display(reading)) => reading.to_vec(),
            (Some(entry), _) => entry.syllables.clone(),
            (None, Some(reading)) => reading.to_vec(),
            (None, None) => vec![],
        };
        let chosen = pinyin::display(&syllables);
        let mut seen = HashSet::from([chosen.to_lowercase()]);
        let alternative_readings = self
            .dict
            .entries(&text)
            .filter(|e| !e.is_proper_noun())
            .map(|e| pinyin::display(&e.syllables))
            .filter(|reading| seen.insert(reading.clone()))
            .collect();
        Segment {
            id,
            kind: Kind::Word,
            definitions: entry.filter(|e| e.source.is_none()).map(|e| e.definitions.clone()).unwrap_or_default(),
            hsk_level: self.hsk.info(&text).map(|info| info.level),
            alternative_readings,
            reading_corrected: false,
            add_on_glosses: self.add_on_glosses(&text, &chosen),
            syllables,
            text,
            original,
        }
    }

    /// A word read another way, with the meanings it has when read so.
    pub fn reread(&self, word: &Segment, syllables: Vec<Syllable>) -> Segment {
        let reading = pinyin::display(&syllables);
        let entry = self.dict.best_entry(&word.text, Some(&syllables));
        let entry = entry.filter(|entry| entry.source.is_none() && entry.folded == pinyin::folded(&reading));
        Segment {
            definitions: entry.map_or_else(|| word.definitions.clone(), |entry| entry.definitions.clone()),
            add_on_glosses: self.add_on_glosses(&word.text, &reading),
            syllables,
            ..word.clone()
        }
    }

    /// Splits a reading written together ("liǎojiě") into one syllable per character, using each
    /// character's dictionary readings to find the boundaries.
    pub fn align(&self, word: &str, reading: &str) -> Option<Vec<Syllable>> {
        let letters: Vec<char> = reading.nfc().filter(|c| c.is_alphabetic()).collect();
        let plain: Vec<String> = letters.iter().map(|c| pinyin::folded(&c.to_string())).collect();
        if letters.is_empty() || plain.iter().any(|letter| letter.chars().count() != 1) {
            return None;
        }
        let plain = plain.concat();
        let characters: Vec<String> = word.chars().map(String::from).collect();
        let lengths = if characters.len() == 1 {
            vec![letters.len()]
        } else if let Some(entry) =
            self.dict.entries(word).find(|entry| entry.folded == plain).filter(|e| e.syllables.len() == characters.len())
        {
            entry.syllables.iter().map(|syllable| pinyin::folded(&syllable.text).chars().count()).collect()
        } else {
            self.lengths(&characters, &plain)?
        };
        let mut rest = letters.as_slice();
        let cut = lengths.into_iter().map(|length| {
            let (syllable, after) = rest.split_at(length);
            rest = after;
            Syllable::marked(&syllable.iter().collect::<String>())
        });
        Some(cut.collect())
    }

    /// How many of the letters are each character's, by its readings, longest first.
    fn lengths(&self, characters: &[String], letters: &str) -> Option<Vec<usize>> {
        let Some((first, others)) = characters.split_first() else { return letters.is_empty().then(Vec::new) };
        let mut readings: Vec<&str> = self.dict.entries(first).map(|entry| entry.folded.as_str()).collect();
        readings.sort_by_key(|reading| std::cmp::Reverse(reading.len()));
        readings.dedup();
        readings.into_iter().filter(|reading| !reading.is_empty()).find_map(|reading| {
            let mut lengths = self.lengths(others, letters.strip_prefix(reading)?)?;
            lengths.insert(0, reading.chars().count());
            Some(lengths)
        })
    }

    /// Only senses read the way the word is read here: ETO's 重大 chóng dà "Chongqing University"
    /// isn't 重大 zhòng dà "major".
    fn add_on_glosses(&self, word: &str, reading: &str) -> Vec<AddOnGloss> {
        let mut glosses: Vec<AddOnGloss> = vec![];
        for entry in self.dict.entries(word) {
            let Some(source) = &entry.source else { continue };
            if pinyin::display(&entry.syllables).to_lowercase() != reading.to_lowercase() {
                continue;
            }
            for text in &entry.definitions {
                if glosses.iter().all(|g| g.text != *text) {
                    glosses.push(AddOnGloss { source: source.clone(), text: text.clone() });
                }
            }
        }
        glosses
    }
}
