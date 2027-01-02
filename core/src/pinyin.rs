//! Pinyin syllables and the forms they are written in.

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

/// One syllable with tone marks (e.g. "hǎo") and its tone (1–4, 5 = neutral).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Syllable {
    pub text: String,
    pub tone: u8,
}

const MARKS: [(char, [char; 4]); 12] = [
    ('a', ['ā', 'á', 'ǎ', 'à']),
    ('e', ['ē', 'é', 'ě', 'è']),
    ('i', ['ī', 'í', 'ǐ', 'ì']),
    ('o', ['ō', 'ó', 'ǒ', 'ò']),
    ('u', ['ū', 'ú', 'ǔ', 'ù']),
    ('ü', ['ǖ', 'ǘ', 'ǚ', 'ǜ']),
    ('A', ['Ā', 'Á', 'Ǎ', 'À']),
    ('E', ['Ē', 'É', 'Ě', 'È']),
    ('I', ['Ī', 'Í', 'Ǐ', 'Ì']),
    ('O', ['Ō', 'Ó', 'Ǒ', 'Ò']),
    ('U', ['Ū', 'Ú', 'Ǔ', 'Ù']),
    ('Ü', ['Ǖ', 'Ǘ', 'Ǚ', 'Ǜ']),
];

impl Syllable {
    /// Parses a tone-marked syllable such as "lǜ" or "de".
    pub fn marked(text: &str) -> Self {
        let tone = text
            .nfc()
            .find_map(|c| MARKS.iter().find_map(|(_, marks)| marks.iter().position(|m| *m == c)))
            .map_or(if text.chars().any(char::is_alphabetic) { 5 } else { 0 }, |tone| tone as u8 + 1);
        Self { text: text.to_owned(), tone }
    }

    /// Converts one numbered syllable ("hao3", "lu:e4") into a tone-marked one.
    pub fn numbered(raw: &str) -> Self {
        let mut body: Vec<char> = raw.replace("u:", "ü").replace("U:", "Ü").replace('v', "ü").chars().collect();
        let mut tone = 5;
        if let Some(digit) = body.last().and_then(|c| c.to_digit(10)) {
            tone = if digit == 0 { 5 } else { digit as u8 };
            body.pop();
        } else if !body.iter().any(|c| c.is_alphabetic()) {
            return Self { text: body.into_iter().collect(), tone: 0 };
        }
        if (1..=4).contains(&tone)
            && let Some(at) = mark_index(&body)
            && let Some((_, marks)) = MARKS.iter().find(|(vowel, _)| *vowel == body[at])
        {
            body[at] = marks[usize::from(tone) - 1];
        }
        Self { text: body.into_iter().collect(), tone }
    }
}

/// Standard placement: a/e take the mark; in "ou" the o does; otherwise the last vowel.
fn mark_index(body: &[char]) -> Option<usize> {
    // One for one, as full lowercasing makes two characters of some: İ.
    let lower: Vec<char> = body.iter().map(|c| if *c == 'Ü' { 'ü' } else { c.to_ascii_lowercase() }).collect();
    lower
        .iter()
        .position(|c| matches!(c, 'a' | 'e'))
        .or_else(|| lower.windows(2).position(|pair| pair == ['o', 'u']))
        .or_else(|| lower.iter().rposition(|c| "aeiouü".contains(*c)))
}

/// Converts CC-CEDICT pinyin ("ni3 hao3") into tone-marked syllables.
pub fn syllables(numbered: &str) -> Vec<Syllable> {
    numbered.split(' ').filter(|s| !s.is_empty()).map(Syllable::numbered).collect()
}

/// Letters only, lowercased, tone marks and ü-dots removed: "Lǜ shī" → "lushi".
pub fn folded(text: &str) -> String {
    text.nfd().filter(|c| c.is_alphabetic()).flat_map(char::to_lowercase).collect()
}

/// Joins syllables for display: "nǐ hǎo".
pub fn display(syllables: &[Syllable]) -> String {
    syllables.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_tones() {
        for (raw, marked) in
            [("ni3", "nǐ"), ("lu:e4", "lüè"), ("gou1", "gōu"), ("liu4", "liù"), ("gui4", "guì"), ("le5", "le"), ("Bei3", "Běi")]
        {
            assert_eq!(Syllable::numbered(raw).text, marked);
        }
        assert_eq!(Syllable::numbered("le5").tone, 5);
        assert_eq!(Syllable::numbered("·").tone, 0);
        assert_eq!(Syllable::numbered("LU:4").text, "LǛ");
        assert_eq!(Syllable::numbered("İa3").text, "İǎ", "a letter that lowercases to two");
    }

    #[test]
    fn reads_tones() {
        for (marked, tone) in [("hǎo", 3), ("lǜ", 4), ("de", 5)] {
            assert_eq!(Syllable::marked(marked).tone, tone);
        }
        assert_eq!(folded("Lǜ shī"), "lushi");
    }
}
