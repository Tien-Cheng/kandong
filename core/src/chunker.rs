//! Splits text too long for a model into pieces, never mid-sentence unless one sentence is too long.

use std::collections::VecDeque;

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

/// One piece of a longer text, and the text just before it, for context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    pub preceding: Option<String>,
}

/// Groups units into the largest consecutive pieces that `fits` accepts, each measured with the last
/// unit of the piece before it. A unit that doesn't fit by itself is broken into `smaller` ones;
/// `None` means even one character doesn't fit.
pub fn pack<E>(units: Vec<String>, mut fits: impl FnMut(&str, Option<&str>) -> Result<bool, E>) -> Result<Option<Vec<Piece>>, E> {
    let mut remaining = VecDeque::from(units);
    let mut pieces = vec![];
    let mut preceding: Option<String> = None;
    let first = |units: &VecDeque<String>, count: usize| units.iter().take(count).map(String::as_str).collect::<String>();
    while !remaining.is_empty() {
        let mut low = remaining.len();
        if !fits(&first(&remaining, low), preceding.as_deref())? {
            if !fits(&remaining[0], preceding.as_deref())? {
                let parts = smaller(&remaining[0]);
                if parts.len() < 2 {
                    return Ok(None);
                }
                remaining.pop_front();
                parts.into_iter().rev().for_each(|part| remaining.push_front(part));
                continue;
            }
            // The most units that fit: `low` do, `high` don't.
            let mut high = low;
            low = 1;
            while high - low > 1 {
                let middle = (low + high) / 2;
                *(if fits(&first(&remaining, middle), preceding.as_deref())? { &mut low } else { &mut high }) = middle;
            }
        }
        pieces.push(Piece { text: first(&remaining, low), preceding });
        preceding = remaining.drain(..low).next_back();
    }
    Ok(Some(pieces))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(units: &[&str], limit: usize) -> Option<Vec<Piece>> {
        let units = units.iter().map(|u| (*u).to_owned()).collect();
        pack(units, |piece, _| Ok::<_, ()>(piece.chars().count() <= limit)).unwrap()
    }

    #[test]
    fn packs_the_largest_pieces_that_fit() {
        let pieces = packed(&["aaa", "bb", "cccc", "d", "ee"], 6).unwrap();
        assert_eq!(pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), ["aaabb", "ccccd", "ee"]);
        assert_eq!(pieces.iter().map(|p| p.preceding.as_deref()).collect::<Vec<_>>(), [None, Some("bb"), Some("d")]);
        let broken = packed(&["一二三四五六，七八", "九"], 6).unwrap();
        assert_eq!(broken.iter().map(|p| p.text.as_str()).collect::<String>(), "一二三四五六，七八九");
        assert!(broken.iter().all(|p| p.text.chars().count() <= 6));
        // One that can't be cut, as in a URL, never fits however often it is tried.
        assert_eq!(packed(&["https://example.com"], 6), None);
        assert_eq!(packed(&["一二"], 0), None);
    }
}
