//! Traditional to Simplified Chinese, using CC-CEDICT's own pairs.

use std::collections::HashMap;

use crate::cedict::CeDict;
use crate::text::is_han;

/// `text` in Simplified characters, one for one.
///
/// The longest word wins, so 著 stays in 著名 but becomes 着 in 睡著. Anything that is already
/// Simplified is left alone.
pub fn simplified(text: &[char], dict: &CeDict) -> Vec<char> {
    let mut result = Vec::with_capacity(text.len());
    let mut at = 0;
    'text: while at < text.len() {
        if is_han(text[at]) {
            let run = text[at..].iter().take(dict.max_word_length).take_while(|c| is_han(**c)).count();
            for length in (1..=run).rev() {
                let word: String = text[at..at + length].iter().collect();
                if dict.is_simplified(&word) {
                    result.extend(&text[at..at + length]);
                } else if let Some(simplified) = most_common(&word, length, dict) {
                    result.extend(simplified.chars());
                } else {
                    continue;
                }
                at += length;
                continue 'text;
            }
        }
        result.push(text[at]);
        at += 1;
    }
    result
}

/// The Simplified form most of the word's entries give, the first on a tie.
fn most_common<'a>(word: &str, length: usize, dict: &'a CeDict) -> Option<&'a str> {
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new();
    for (order, entry) in dict.entries(word).filter(|e| e.simplified.chars().count() == length).enumerate() {
        counts.entry(&entry.simplified).or_insert((0, order)).0 += 1;
    }
    counts.into_iter().max_by_key(|(_, (count, order))| (*count, usize::MAX - order)).map(|(simplified, _)| simplified)
}
