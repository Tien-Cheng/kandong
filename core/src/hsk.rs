//! HSK 3.0 word levels (1–6, with 7 for the 7–9 band) and corpus frequency ranks.

use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub level: u8,
    pub frequency_rank: u32,
}

#[derive(Default)]
pub struct HskTable {
    words: HashMap<String, Info>,
}

impl HskTable {
    /// Reads `word<TAB>level<TAB>rank` lines; lines out of shape are skipped.
    pub fn parse(text: &str) -> Self {
        let words = text
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('\t');
                let word = fields.next()?;
                let level = fields.next()?.parse().ok()?;
                let frequency_rank = fields.next()?.parse().ok()?;
                Some((word.to_owned(), Info { level, frequency_rank }))
            })
            .collect();
        Self { words }
    }

    pub fn info(&self, word: &str) -> Option<Info> {
        self.words.get(word).copied()
    }
}
