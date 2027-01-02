//! The offline CC-CEDICT dictionary, plus any Add-on dictionaries.

use std::collections::{HashMap, HashSet};

use crate::pinyin::{self, Syllable};

/// One line: `傳統 传统 [chuan2 tong3] /tradition/traditional/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub traditional: String,
    pub simplified: String,
    pub syllables: Vec<Syllable>,
    /// The reading's letters, without tones or spaces.
    pub folded: String,
    pub definitions: Vec<String>,
    /// The Add-on dictionary it comes from; `None` for CC-CEDICT.
    pub source: Option<String>,
}

impl Entry {
    /// Add-on files are written by hand, so a line out of shape is skipped, never trusted.
    pub fn parse(line: &str) -> Option<Self> {
        let (traditional, rest) = line.split_once(' ')?;
        let (simplified, rest) = rest.split_once('[')?;
        let (numbered, rest) = rest.split_once(']')?;
        let simplified = simplified.trim();
        if traditional.is_empty() || traditional.contains('[') || simplified.is_empty() || simplified.contains(' ') {
            return None;
        }
        let definitions = &rest[rest.find('/')?..];
        let syllables = pinyin::syllables(numbered);
        Some(Self {
            traditional: traditional.to_owned(),
            simplified: simplified.to_owned(),
            folded: pinyin::folded(&pinyin::display(&syllables)),
            syllables,
            definitions: definitions.split('/').filter(|d| !d.trim().is_empty()).map(str::to_owned).collect(),
            source: None,
        })
    }

    /// CC-CEDICT capitalises the pinyin of proper nouns.
    pub fn is_proper_noun(&self) -> bool {
        self.syllables.first().and_then(|s| s.text.chars().next()).is_some_and(char::is_uppercase)
    }

    /// Prefers common-word entries over surnames, proper nouns and "variant of" cross-references.
    fn usefulness(&self) -> i32 {
        const CROSS_REFERENCES: [&str; 7] =
            ["variant of", "old variant of", "surname", "see ", "used in", "japanese variant", "archaic variant"];
        let definitions: i32 = self
            .definitions
            .iter()
            .map(|d| d.to_lowercase())
            .map(|d| if CROSS_REFERENCES.iter().any(|prefix| d.starts_with(prefix)) { -1 } else { 3 })
            .sum();
        definitions - if self.is_proper_noun() { 10 } else { 0 }
    }
}

/// An extra word list in CC-CEDICT format.
pub struct AddOn {
    pub name: String,
    pub text: String,
}

/// Indexed by both Simplified and Traditional forms.
pub struct CeDict {
    entries: Vec<Entry>,
    index: HashMap<String, Vec<u32>>,
    simplified: HashSet<String>,
    add_on_words: HashSet<String>,
    /// The longest word to look for, in characters.
    pub max_word_length: usize,
}

impl CeDict {
    pub fn parse(text: &str, add_ons: &[AddOn]) -> Self {
        let mut dict = Self {
            entries: Vec::with_capacity(130_000),
            index: HashMap::with_capacity(260_000),
            simplified: HashSet::with_capacity(130_000),
            add_on_words: HashSet::new(),
            max_word_length: 1,
        };
        let (mut longest, mut longest_add_on) = (1, 1);
        let sources = std::iter::once((None, text)).chain(add_ons.iter().map(|a| (Some(a.name.as_str()), a.text.as_str())));
        for (source, text) in sources {
            for mut entry in text.lines().filter(|line| !line.starts_with('#')).filter_map(Entry::parse) {
                entry.source = source.map(str::to_owned);
                let length = entry.simplified.chars().count();
                if source.is_some() {
                    if dict.entries(&entry.simplified).all(|e| e.source.is_some()) {
                        dict.add_on_words.insert(entry.simplified.clone());
                    }
                    longest_add_on = longest_add_on.max(length);
                } else {
                    longest = longest.max(length);
                }
                let id = dict.entries.len() as u32;
                dict.index.entry(entry.simplified.clone()).or_default().push(id);
                if entry.traditional != entry.simplified {
                    dict.index.entry(entry.traditional.clone()).or_default().push(id);
                }
                dict.simplified.insert(entry.simplified.clone());
                dict.entries.push(entry);
            }
        }
        dict.max_word_length = longest.min(12).max(longest_add_on.min(40));
        dict
    }

    pub fn has_add_ons(&self) -> bool {
        !self.add_on_words.is_empty()
    }

    /// Whether only an Add-on dictionary has `word`, e.g. a technical term like 多模态.
    pub fn is_add_on_word(&self, word: &str) -> bool {
        self.add_on_words.contains(word)
    }

    pub fn contains(&self, word: &str) -> bool {
        self.index.contains_key(word)
    }

    /// Whether `word` is how something is written in Simplified Chinese.
    pub fn is_simplified(&self, word: &str) -> bool {
        self.simplified.contains(word)
    }

    /// All entries whose Simplified or Traditional form is `word`.
    pub fn entries<'a>(&'a self, word: &str) -> impl Iterator<Item = &'a Entry> + use<'a> {
        self.index.get(word).into_iter().flatten().map(|id| &self.entries[*id as usize])
    }

    /// The entry most likely meant for `word`, among those read as `reading` if any are. CC-CEDICT's
    /// come first; an Add-on's only when CC-CEDICT doesn't have the word.
    pub fn best_entry(&self, word: &str, reading: Option<&[Syllable]>) -> Option<&Entry> {
        let general = self.entries(word).any(|e| e.source.is_none());
        let candidates: Vec<&Entry> = self.entries(word).filter(|e| !general || e.source.is_none()).collect();
        if let Some(reading) = reading.filter(|r| !r.is_empty()) {
            let folded = pinyin::folded(&pinyin::display(reading));
            let agreement = |e: &Entry| e.syllables.iter().zip(reading).filter(|(a, b)| a.tone == b.tone).count();
            let best = first_max(candidates.iter().copied().filter(|e| e.folded == folded), |e| (agreement(e), e.usefulness()));
            if best.is_some() {
                return best;
            }
        }
        first_max(candidates.into_iter(), |e| e.usefulness())
    }
}

/// The first of the largest, as Swift's `max(by:)` gives; `Iterator::max_by_key` gives the last.
fn first_max<'a, K: Ord>(entries: impl Iterator<Item = &'a Entry>, key: impl Fn(&Entry) -> K) -> Option<&'a Entry> {
    entries.fold(None, |best, entry| match best {
        Some(b) if key(b) >= key(entry) => Some(b),
        _ => Some(entry),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_line() {
        let entry = Entry::parse("傳統 传统 [chuan2 tong3] /tradition/traditional/").unwrap();
        assert_eq!((entry.traditional.as_str(), entry.simplified.as_str()), ("傳統", "传统"));
        assert_eq!(entry.definitions, ["tradition", "traditional"]);
        assert_eq!(entry.folded, "chuantong");
    }

    #[test]
    fn skips_lines_out_of_shape() {
        for line in ["", "词", "词 词 cí /x/", "词 词 [ci2]", " 词 [ci2] /x/", "词 词 语 [ci2] /x/"] {
            assert_eq!(Entry::parse(line), None, "{line}");
        }
    }

    #[test]
    fn add_on_words_are_only_those_cedict_lacks() {
        let add_on = AddOn {
            name: "Tech".into(),
            text: "多模態 多模态 [duo1 mo2 tai4] /multimodal/\n才能 才能 [cai2 neng2] /skill/".into(),
        };
        let dict = CeDict::parse("才能 才能 [cai2 neng2] /talent/", &[add_on]);
        assert!(dict.is_add_on_word("多模态") && !dict.is_add_on_word("才能"));
        assert_eq!(dict.best_entry("才能", None).unwrap().definitions, ["talent"]);
    }
}
