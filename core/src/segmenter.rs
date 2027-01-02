//! Where a run of Chinese divides into words, and how each reads there.

use jieba_rs::Jieba;

use crate::cedict::CeDict;
use crate::context::{self, Sentence, Word};
use crate::hsk::HskTable;
use crate::pinyin::Syllable;

/// A word, in characters of the run it was found in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub length: usize,
    /// One syllable per character, when the context says how it reads.
    pub syllables: Option<Vec<Syllable>>,
}

/// The Core's own is `JiebaSegmenter`; the Mac can supply the system's tokenizer instead.
pub trait Segmenter: Send + Sync {
    /// Tokens covering all of `run`, which is Simplified Chinese characters only.
    fn segment(&self, run: &[char], dict: &CeDict, hsk: &HskTable) -> Vec<Token>;
}

/// The likeliest words by jieba's frequencies, kept to words the dictionary has.
pub struct JiebaSegmenter(Jieba);

impl JiebaSegmenter {
    pub fn new() -> Self {
        Self(Jieba::new())
    }
}

impl Default for JiebaSegmenter {
    fn default() -> Self {
        Self::new()
    }
}

impl Segmenter for JiebaSegmenter {
    fn segment(&self, run: &[char], dict: &CeDict, hsk: &HskTable) -> Vec<Token> {
        let text: String = run.iter().collect();
        let mut words = vec![];
        for tag in self.0.tag(&text, false) {
            if tag.word == "一行" && context::is_one_line(&text[tag.byte_end..]) {
                words.extend([Word { text: "一", tag: "m" }, Word { text: "行", tag: "q" }]);
                continue;
            }
            if dict.contains(tag.word) || tag.word.chars().count() == 1 {
                words.push(Word { text: tag.word, tag: tag.tag });
                continue;
            }
            let chars: Vec<char> = tag.word.chars().collect();
            let mut rest = tag.word;
            for length in split_into_words(&chars, dict, hsk) {
                let bytes = rest.chars().take(length).map(char::len_utf8).sum();
                let (word, after) = rest.split_at(bytes);
                words.push(Word { text: word, tag: self.0.tag(word, false).first().map_or("", |t| t.tag) });
                rest = after;
            }
        }
        let readings = Sentence::new(&text, &words).readings();
        words
            .iter()
            .zip(readings)
            .map(|(word, reading)| Token {
                length: word.text.chars().count(),
                syllables: reading.map(|reading| reading.split(' ').map(Syllable::marked).collect()),
            })
            .collect()
    }
}

/// The lengths of the cheapest words that cover `run`; unknown characters stand alone.
pub fn split_into_words(run: &[char], dict: &CeDict, hsk: &HskTable) -> Vec<usize> {
    let mut best = vec![f64::INFINITY; run.len() + 1];
    let mut back = vec![0; run.len() + 1];
    best[0] = 0.0;
    let mut word = String::new();
    for start in 0..run.len() {
        word.clear();
        for (offset, c) in run[start..].iter().take(dict.max_word_length).enumerate() {
            word.push(*c);
            if offset > 0 && !dict.contains(&word) {
                continue;
            }
            let (end, cost) = (start + offset + 1, best[start] + word_cost(&word, dict, hsk));
            if cost < best[end] {
                best[end] = cost;
                back[end] = offset + 1;
            }
        }
    }
    let mut words = vec![];
    let mut end = run.len();
    while end > 0 {
        words.push(back[end]);
        end -= back[end];
    }
    words.reverse();
    words
}

/// Lower is more plausible as a word: common HSK words are cheap, unknown single characters dear.
fn word_cost(word: &str, dict: &CeDict, hsk: &HskTable) -> f64 {
    match hsk.info(word) {
        Some(info) => f64::from(info.frequency_rank.max(2)).ln(),
        None if dict.contains(word) => 11.0,
        None => 14.0,
    }
}
