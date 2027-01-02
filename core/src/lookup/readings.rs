//! How words read in context, as a Backend says.

use std::collections::{HashMap, HashSet};

use super::passages::SMALL_BATCH;
use super::{Asking, LookupEngine};
use crate::analysis::{OfflineAnalysis, Segment};
use crate::backend::BackendError;
use crate::pinyin::{self, Syllable};
use crate::prompts;
use crate::replies::{self, ReadingCorrection, is_same_reading};
use crate::request::ReadingMode;

impl LookupEngine {
    /// Asks the same Backend how the Chinese it wrote for `english` reads in context, and applies the
    /// answer. A second, readings-only request: Choose can only offer the dictionary's readings once the
    /// Chinese exists. Nothing is asked when the mode is Off, no word has more than one reading, or the
    /// request doesn't fit; the dictionary's readings stand.
    pub fn context_readings(
        &self,
        analysis: &OfflineAnalysis,
        english: &str,
        asking: Asking,
    ) -> Result<OfflineAnalysis, BackendError> {
        let mode = asking.backend.reading_mode();
        let Some(request) = prompts::readings(analysis, english, mode) else { return Ok(analysis.clone()) };
        if asking.fits(&request)? == Some(false) {
            return Ok(analysis.clone());
        }
        let reply = match asking.complete(&request) {
            Err(BackendError::ContextTooLong) => return Ok(analysis.clone()),
            reply => replies::readings(&reply?)?,
        };
        // Only the kind of answer the mode asks for, as in `learn`.
        Ok(match mode {
            ReadingMode::Choose => self.apply_readings(&reply.chosen, analysis),
            _ => self.apply_corrections(&reply.corrections, analysis),
        })
    }

    /// Asks a Choose Backend how a long text's words read in context, a few Passages at a time, once they
    /// are translated. `on_read` gets the analysis after each request, and the Passages it has read; a
    /// failure keeps the dictionary's readings for the rest.
    pub fn passage_readings(
        &self,
        analysis: &OfflineAnalysis,
        translations: &HashMap<i64, String>,
        asking: Asking,
        on_read: &mut dyn FnMut(&OfflineAnalysis, &[i64]),
    ) -> Result<(), BackendError> {
        if asking.backend.reading_mode() != ReadingMode::Choose {
            return Ok(());
        }
        let mut result = analysis.clone();
        let passages: Vec<_> = analysis.passages.iter().filter(|part| translations.contains_key(&part.passage.id)).collect();
        for batch in passages.chunks(SMALL_BATCH) {
            let part = OfflineAnalysis {
                source: batch.iter().map(|part| part.passage.text.as_str()).collect::<Vec<_>>().join("\n"),
                segments: batch.iter().flat_map(|part| analysis.segments[part.range()].to_vec()).collect(),
                passages: vec![],
            };
            let ids: Vec<i64> = batch.iter().map(|part| part.passage.id).collect();
            let english: Vec<&str> = ids.iter().map(|id| translations[id].as_str()).collect();
            let Some(request) = prompts::readings(&part, &english.join("\n"), ReadingMode::Choose) else { continue };
            if asking.fits(&request)? == Some(false) {
                continue;
            }
            let reply = replies::readings(&asking.complete(&request)?)?;
            result = self.apply_readings(&reply.chosen, &result);
            on_read(&result, &ids);
        }
        Ok(())
    }

    /// Uses the readings the AI chose for words with more than one (by `ReadingChoice::key`), keeping the
    /// dictionary's as an alternative. Only the dictionary's own readings are taken, so a Backend that
    /// ignores the schema can't make one up.
    pub fn apply_readings(&self, chosen: &HashMap<String, String>, analysis: &OfflineAnalysis) -> OfflineAnalysis {
        let mut result = analysis.clone();
        for word in result.segments.iter_mut().filter(|segment| segment.is_word()) {
            let Some(reading) = chosen.get(&format!("w{}", word.id)) else { continue };
            if is_same_reading(reading, &word.pinyin()) {
                continue;
            }
            let Some(reading) = word.alternative_readings.iter().find(|known| is_same_reading(known, reading)) else { continue };
            let syllables = self.syllables(&word.text, reading);
            if !syllables.is_empty() {
                *word = self.corrected(word, syllables);
            }
        }
        result
    }

    /// Replaces dictionary readings the AI says are wrong in context, keeping the old one as an
    /// alternative. A correction for one place (还#3) changes only that one, and wins there over one for
    /// the word.
    pub fn apply_corrections(&self, corrections: &[ReadingCorrection], analysis: &OfflineAnalysis) -> OfflineAnalysis {
        let mut result = analysis.clone();
        let labelled: HashSet<i64> = corrections.iter().filter_map(|correction| correction.target().1).collect();
        for correction in corrections {
            let (text, id) = correction.target();
            let syllables = self.syllables(text, &correction.pinyin);
            if syllables.is_empty() {
                continue;
            }
            for word in result.segments.iter_mut().filter(|segment| segment.is_word()) {
                let is_meant = id.map_or(!labelled.contains(&word.id), |id| word.id == id);
                let is_same = pinyin::display(&syllables).to_lowercase() == word.pinyin().to_lowercase();
                if (word.text == text || word.original == text) && is_meant && !is_same {
                    *word = self.corrected(word, syllables.clone());
                }
            }
        }
        result
    }

    /// A reading as one syllable per character where it can be.
    fn syllables(&self, word: &str, reading: &str) -> Vec<Syllable> {
        let written = reading.split([' ', '\'']).filter(|syllable| !syllable.is_empty());
        let syllables: Vec<Syllable> = written.map(Syllable::marked).collect();
        if syllables.len() == word.chars().count() {
            return syllables;
        }
        self.analyzer.align(word, reading).unwrap_or(syllables)
    }

    fn corrected(&self, word: &Segment, syllables: Vec<Syllable>) -> Segment {
        let old = word.pinyin();
        let mut result = self.analyzer.reread(word, syllables);
        let new = result.pinyin().to_lowercase();
        result.alternative_readings.retain(|reading| reading.to_lowercase() != new);
        result.alternative_readings.insert(0, old);
        result.reading_corrected = true;
        result
    }
}
