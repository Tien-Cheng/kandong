//! Splits text too long for a model into pieces, never mid-sentence unless one sentence is too long.

use crate::text::{graphemes, has_han, is_newline, is_whitespace};

const SENTENCE_ENDS: &str = "。！？；…!?";
const CLAUSE_ENDS: &str = "，、,;：:";
const CLOSERS: &str = "”’」』）)\"'】》";

/// Sentences, each keeping its punctuation and the whitespace after it, so joining them gives back
/// the text.
pub fn sentences(text: &str) -> Vec<String> {
    split(text, |c, next| {
        // ASCII marks end a sentence only before whitespace, so 3.5 and URLs (…/?q=1) stay whole.
        is_newline(c)
            || if c.is_ascii() { (SENTENCE_ENDS.contains(c) || c == ".") && ends_token(next) } else { SENTENCE_ENDS.contains(c) }
    })
}

/// Clauses of one sentence, split after commas and similar marks.
pub fn clauses(sentence: &str) -> Vec<String> {
    split(sentence, |c, next| CLAUSE_ENDS.contains(c) && (!c.is_ascii() || ends_token(next)))
}

/// The text cut in two near the middle, never inside a run of non-Chinese characters (a URL, an
/// @mention or an English word), which the model must keep exactly.
pub fn halves(text: &str) -> Vec<String> {
    let all = graphemes(text);
    let is_word_part = |c: &str| c.is_ascii() && !is_whitespace(c);
    let middle = all.len() / 2;
    (1..all.len())
        .filter(|at| !(is_word_part(all[at - 1]) && is_word_part(all[*at])))
        .min_by_key(|at| at.abs_diff(middle))
        .map_or_else(|| vec![text.to_owned()], |cut| vec![all[..cut].concat(), all[cut..].concat()])
}

/// Smaller pieces of a unit that doesn't fit: its clauses if it has several, else its halves.
pub fn smaller(unit: &str) -> Vec<String> {
    let parts = clauses(unit);
    if parts.len() > 1 { parts } else { halves(unit) }
}

fn ends_token(next: Option<&str>) -> bool {
    next.is_none_or(|c| is_whitespace(c) || has_han(c))
}

fn split(text: &str, is_boundary: impl Fn(&str, Option<&str>) -> bool) -> Vec<String> {
    let all = graphemes(text);
    let mut units = vec![];
    let (mut start, mut at) = (0, 0);
    while at < all.len() {
        at += 1;
        if !is_boundary(all[at - 1], all.get(at).copied()) {
            continue;
        }
        // Closing quotes and the whitespace after stay with the unit just ended.
        while at < all.len() && (CLOSERS.contains(all[at]) || is_whitespace(all[at])) {
            at += 1;
        }
        units.push(all[start..at].concat());
        start = at;
    }
    if start < all.len() {
        units.push(all[start..].concat());
    }
    units
}
