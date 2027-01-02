//! Readings a Backend corrected for the context (ADR 0003).

use std::collections::HashSet;

use unicode_normalization::UnicodeNormalization;

use crate::analysis::{OfflineAnalysis, Segment};
use crate::analyzer::OfflineAnalyzer;
use crate::pinyin::{self, Syllable};
use crate::replies::{ReadingCorrection, ReadingsReply, is_same_reading};

impl OfflineAnalyzer {
    /// Uses the readings chosen for words with more than one (by `ReadingChoice::key`). Only the dictionary's
    /// own are taken, so a Backend that ignores the schema can't make one up.
    pub fn apply_choices(&self, reply: &ReadingsReply, analysis: &mut OfflineAnalysis) {
        for word in analysis.segments.iter_mut().filter(|s| s.is_word()) {
            let Some(reading) = reply.chosen.get(&format!("w{}", word.id)) else { continue };
            if is_same_reading(reading, &word.pinyin()) {
                continue;
            }
            let Some(reading) = word.alternative_readings.iter().find(|r| is_same_reading(r, reading)).cloned() else { continue };
            self.correct(word, self.syllables(&word.text, &reading));
        }
    }

    /// Replaces readings the Backend says are wrong. A correction for one place (还#3) changes only that
    /// one, and wins there over one for the word.
    pub fn apply_corrections(&self, corrections: &[ReadingCorrection], analysis: &mut OfflineAnalysis) {
        let labelled: HashSet<i64> = corrections.iter().filter_map(|c| c.target().1).collect();
        for correction in corrections {
            let (text, id) = correction.target();
            let is_meant = |word: &Segment| {
                word.is_word()
                    && (word.text == text || word.original == text)
                    && id.map_or_else(|| !labelled.contains(&word.id), |id| word.id == id)
            };
            let mut syllables = None;
            for word in analysis.segments.iter_mut().filter(|s| is_meant(s)) {
                let syllables = syllables.get_or_insert_with(|| self.syllables(text, &correction.pinyin));
                self.correct(word, syllables.clone());
            }
        }
    }

    /// Keeps the old reading as an alternative.
    fn correct(&self, word: &mut Segment, syllables: Vec<Syllable>) {
        let (old, new) = (word.pinyin(), pinyin::display(&syllables));
        if syllables.is_empty() || new.to_lowercase() == old.to_lowercase() {
            return;
        }
        word.alternative_readings.retain(|reading| reading.to_lowercase() != new.to_lowercase());
        word.alternative_readings.insert(0, old);
        word.reading_corrected = true;
        // That reading's meaning: 还 hái is "still", not huán's "to pay back".
        let entry = self.dict.best_entry(&word.text, Some(&syllables));
        if let Some(entry) = entry.filter(|e| e.source.is_none() && e.folded == pinyin::folded(&new)) {
            word.definitions = entry.definitions.clone();
        }
        word.add_on_glosses = self.add_on_glosses(&word.text, &new);
        word.syllables = syllables;
    }

    /// Pinyin as written by a Backend, one syllable for each character of `word` if it can be told.
    fn syllables(&self, word: &str, pinyin: &str) -> Vec<Syllable> {
        let spaced: Vec<Syllable> =
            pinyin.split(|c: char| c.is_whitespace() || c == '\'').filter(|s| !s.is_empty()).map(Syllable::marked).collect();
        if spaced.len() == word.chars().count() { spaced } else { self.align(word, pinyin).unwrap_or(spaced) }
    }

    /// Splits pinyin written together ("liǎojiě") into one syllable per character, using each
    /// character's dictionary readings to find the boundaries.
    fn align(&self, word: &str, pinyin: &str) -> Option<Vec<Syllable>> {
        let letters: Vec<char> = pinyin.nfc().filter(|c| c.is_alphabetic()).collect();
        let target: String = letters.iter().map(|c| pinyin::folded(&c.to_string())).collect();
        if !target.is_ascii() || target.len() != letters.len() {
            return None;
        }
        // `lengths[at]` is how the characters so far can take up `at` letters.
        let mut lengths: Vec<Option<Vec<usize>>> = vec![None; target.len() + 1];
        lengths[0] = Some(vec![]);
        for c in word.chars() {
            let mut next = vec![None; target.len() + 1];
            for entry in self.dict.entries(&c.to_string()) {
                for (at, before) in lengths.iter().enumerate() {
                    if let Some(before) = before
                        && !entry.folded.is_empty()
                        && target[at..].starts_with(&entry.folded)
                    {
                        next[at + entry.folded.len()].get_or_insert_with(|| [before.as_slice(), &[entry.folded.len()]].concat());
                    }
                }
            }
            lengths = next;
        }
        let mut letters = letters.into_iter();
        let cut = lengths.pop()??;
        Some(cut.into_iter().map(|length| Syllable::marked(&letters.by_ref().take(length).collect::<String>())).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cedict::CeDict;
    use crate::hsk::HskTable;
    use crate::segmenter::JiebaSegmenter;

    fn analyzer() -> OfflineAnalyzer {
        let dict = "還 还 [hai2] /still/\n還 还 [huan2] /to pay back/\n長大 长大 [zhang3 da4] /to grow up/\n長 长 [chang2] /long/\n\
                    長 长 [zhang3] /to grow/\n大 大 [da4] /big/\n西 西 [xi1] /west/\n安 安 [an1] /calm/\n西安 西安 [Xi1 an1] /Xi'an/\n先 先 [xian1] /first/";
        OfflineAnalyzer::new(CeDict::parse(dict, &[]), HskTable::parse(""), Box::new(JiebaSegmenter::new()))
    }

    fn readings(analysis: &OfflineAnalysis, text: &str) -> Vec<String> {
        analysis.words().filter(|w| w.text == text).map(Segment::pinyin).collect()
    }

    #[test]
    fn corrects_each_place_by_itself() {
        let analyzer = analyzer();
        let before = analyzer.analyze("他还没还我钱。");
        let ids: Vec<i64> = before.words().filter(|w| w.text == "还").map(|w| w.id).collect();
        let first = readings(&before, "还")[0].clone();
        let other = if first == "hái" { "huán" } else { "hái" };
        let corrected = |corrections: &[(&str, &str)]| {
            let corrections: Vec<ReadingCorrection> = corrections
                .iter()
                .map(|(word, pinyin)| ReadingCorrection { word: (*word).into(), pinyin: (*pinyin).into() })
                .collect();
            let mut after = before.clone();
            analyzer.apply_corrections(&corrections, &mut after);
            after
        };
        let second = format!("还#{}", ids[1]);
        let both = readings(&before, "还");
        assert_eq!(readings(&corrected(&[(&second, "hài")]), "还"), [both[0].as_str(), "hài"]);
        assert_eq!(readings(&corrected(&[("还", "hài")]), "还"), ["hài", "hài"]);
        // The label wins over the plain word, whichever comes first.
        assert_eq!(readings(&corrected(&[(&second, "huán"), ("還", "hài")]), "还")[1], "huán");
        assert_eq!(corrected(&[("还#999", "hài"), (&format!("没#{}", ids[0]), "mò")]), before);

        let after = corrected(&[("还", other)]);
        let word = after.words().find(|w| w.text == "还").unwrap();
        assert!(word.reading_corrected && word.alternative_readings == [first]);
        assert_eq!(word.definitions, [if other == "hái" { "still" } else { "to pay back" }]);
    }

    #[test]
    fn takes_only_choices_the_dictionary_has() {
        let analyzer = analyzer();
        let before = analyzer.analyze("还");
        let (key, other) = ("w0".to_owned(), before.segments[0].alternative_readings[0].clone());
        let choose = |reading: &str| {
            let mut after = before.clone();
            analyzer.apply_choices(
                &ReadingsReply { chosen: [(key.clone(), reading.to_owned())].into(), ..Default::default() },
                &mut after,
            );
            after
        };
        assert_eq!(readings(&choose(&other), "还"), [other]);
        assert_eq!(choose("hài"), before);
        assert_eq!(choose(&before.segments[0].pinyin()), before);
    }

    #[test]
    fn splits_pinyin_written_together() {
        let analyzer = analyzer();
        let split = |word, pinyin| pinyin::display(&analyzer.syllables(word, pinyin));
        assert_eq!(split("长大", "zhǎngdà"), "zhǎng dà");
        assert_eq!(split("西安", "xīān"), "xī ān");
        assert_eq!(split("西安", "Xī'ān"), "Xī ān");
        assert_eq!(split("先", "xiān"), "xiān");
        // What can't be told apart is kept as it was written.
        assert_eq!(split("长大", "bogus"), "bogus");
    }
}
