//! Swift's idea of text. KandongKit counts `Character`s, which are grapheme clusters, so anything
//! that measures or cuts text does too.

use unicode_segmentation::UnicodeSegmentation;

pub fn graphemes(text: &str) -> Vec<&str> {
    text.graphemes(true).collect()
}

/// CJK unified ideographs (incl. extensions A and B) and compatibility ideographs.
pub fn is_han(c: char) -> bool {
    matches!(u32::from(c), 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2A6DF | 0x3007)
}

pub fn has_han(text: &str) -> bool {
    text.chars().any(is_han)
}

pub fn is_newline(grapheme: &str) -> bool {
    matches!(grapheme, "\n" | "\r" | "\r\n" | "\u{B}" | "\u{C}" | "\u{85}" | "\u{2028}" | "\u{2029}")
}

pub fn is_whitespace(grapheme: &str) -> bool {
    grapheme.chars().next().is_some_and(char::is_whitespace)
}

/// Foundation's `.whitespaces`: spaces and tabs, not line breaks.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() && !matches!(c, '\n' | '\r' | '\u{B}' | '\u{C}' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

pub fn trim_spaces(text: &str) -> &str {
    text.trim_matches(is_space)
}
