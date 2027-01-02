//! Long text in Passages: paragraphs, or parts of long ones.

use serde::{Deserialize, Serialize};

use crate::chunker;
use crate::text::{graphemes, is_newline, is_whitespace, trim_spaces};

/// One block of a long text, short enough to be shown with its Translation beneath it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Passage {
    pub id: i64,
    /// The text without the line breaks a screenshot or PDF wrapped it at.
    pub text: String,
    /// The whitespace between it and the Passage before.
    pub leading: String,
}

/// About how much Chinese a Passage holds: with its Translation it fits the panel without scrolling.
const TARGET: f64 = 120.0;
/// A paragraph a little over the target stays whole.
const LIMIT: f64 = 150.0;

/// Length in Chinese characters; English takes about two and a half letters to say as much.
pub fn weight(text: &str) -> f64 {
    graphemes(text).iter().fold(0.0, |sum, c| {
        sum + if is_whitespace(c) {
            0.0
        } else if c.is_ascii() {
            0.4
        } else {
            1.0
        }
    })
}

/// The text in Passages, or none when it is short enough to show whole.
pub fn split(text: &str) -> Vec<Passage> {
    if weight(text) <= TARGET {
        return vec![];
    }
    let mut passages: Vec<Passage> = vec![];
    for (paragraph, mut leading) in paragraphs(text) {
        for piece in pieces(&paragraph) {
            let body = piece.trim();
            if body.is_empty() {
                continue;
            }
            let leading = std::mem::replace(&mut leading, piece[piece.trim_end().len()..].to_owned());
            passages.push(Passage {
                id: passages.len() as i64,
                text: body.to_owned(),
                leading: if passages.is_empty() { String::new() } else { leading },
            });
        }
    }
    if passages.len() > 1 { passages } else { vec![] }
}

/// Passages put back together, with the text `text` gives for each. A space goes between English ones
/// (`spaced`) of one paragraph; Chinese needs none.
pub fn join<'a>(passages: &'a [Passage], spaced: bool, text: impl Fn(&'a Passage) -> &'a str) -> String {
    let mut result = String::new();
    for passage in passages {
        let body = text(passage);
        if body.is_empty() {
            continue;
        }
        if !result.is_empty() {
            let starts_paragraph = graphemes(&passage.leading).into_iter().any(is_newline);
            result.push_str(if spaced && !starts_paragraph { " " } else { &passage.leading });
        }
        result.push_str(body);
    }
    result
}

/// Lines, with the ones a screenshot or PDF broke mid-sentence put back together, and the gap
/// before each.
fn paragraphs(text: &str) -> Vec<(String, String)> {
    let mut lines = vec![String::new()];
    for c in graphemes(text) {
        if is_newline(c) { lines.push(String::new()) } else { lines.last_mut().unwrap().push_str(c) }
    }
    let mut result = vec![];
    let mut block = vec![];
    let mut gap = String::new();
    for line in &lines {
        // Trailing spaces mean nothing; leading ones (full-width indents) mark a paragraph.
        let trimmed = trim_spaces(line);
        if trimmed.is_empty() {
            flush(&mut block, &mut gap, &mut result);
            if !result.is_empty() {
                gap = "\n\n".into();
            }
        } else {
            block.push(if line.starts_with('\u{3000}') { format!("\u{3000}{trimmed}") } else { trimmed.to_owned() });
        }
    }
    flush(&mut block, &mut gap, &mut result);
    result.into_iter().map(|(text, leading)| (trim_spaces(&text).to_owned(), leading)).collect()
}

fn flush(block: &mut Vec<String>, gap: &mut String, result: &mut Vec<(String, String)>) {
    let widest = block.iter().map(|l| columns(l)).max().unwrap_or(0);
    // Wrapped text fills every line but a paragraph's last, and its sentences end wherever they
    // fall, mid-line too. Otherwise the lines are the author's: a chat, a list, a poem, lyrics.
    let fills = |line: &str| columns(line) * 4 >= widest * 3;
    let is_wrapped = block.len() >= 3
        && widest >= 30
        && block[..block.len() - 1].iter().all(|l| fills(l) || ends_sentence(l))
        && block.iter().any(|l| chunker::sentences(l).len() > 1);
    let mut current = String::new();
    for (index, line) in block.iter().enumerate() {
        if !current.is_empty() {
            current.push_str(separator(&current, line));
        }
        current.push_str(line);
        if let Some(next) = block.get(index + 1)
            && is_wrapped
            && fills(line)
            && !ends_sentence(line)
            && !starts_item(next)
        {
            continue;
        }
        result.push((std::mem::take(&mut current), std::mem::replace(gap, "\n".into())));
    }
    block.clear();
}

fn columns(line: &str) -> usize {
    graphemes(line).iter().map(|c| if c.is_ascii() { 1 } else { 2 }).sum()
}

fn ends_sentence(line: &str) -> bool {
    line.trim_end_matches(|c| "”’」』）)\"'】》".contains(c)).ends_with(|c| "。！？；…!?.:：;".contains(c))
}

/// A list item, a chat line's @name, a heading's # or an indented paragraph; or an English line with
/// a capital, which starts a verse more often than it carries a sentence on with a name.
fn starts_item(line: &str) -> bool {
    let mut chars = line.chars();
    let (first, second) = (chars.next().unwrap_or(' '), chars.next().unwrap_or('\0'));
    if "([\u{3000}-•*·>@#".contains(first)
        || first.is_ascii_uppercase() && (second.is_ascii_lowercase() || "’' ".contains(second))
    {
        return true;
    }
    let numbered = line.strip_prefix('（').unwrap_or(line);
    let after = numbered.trim_start_matches(|c: char| c.is_ascii_digit() || "一二三四五六七八九十".contains(c));
    after.len() < numbered.len() && after.starts_with(|c| ".、)）".contains(c))
}

fn separator(line: &str, next: &str) -> &'static str {
    let latin = |c: Option<char>| c.is_some_and(|c| c.is_ascii() && !c.is_whitespace());
    if latin(line.chars().last()) && latin(next.chars().next()) { " " } else { "" }
}

/// A paragraph cut at sentence ends near the target; sentences that are too long at clauses.
fn pieces(paragraph: &str) -> Vec<String> {
    if weight(paragraph) <= LIMIT {
        return vec![paragraph.to_owned()];
    }
    // Each unit is looked at once; what can't be cut (a long URL) stays whole.
    let mut units = vec![];
    let mut remaining = chunker::sentences(paragraph);
    remaining.reverse();
    while let Some(unit) = remaining.pop() {
        let smaller = if weight(&unit) > LIMIT { chunker::smaller(&unit) } else { vec![] };
        if smaller.len() > 1 { remaining.extend(smaller.into_iter().rev()) } else { units.push(unit) }
    }
    let mut pieces: Vec<String> = vec![];
    for unit in units {
        match pieces.last_mut() {
            Some(last)
                if {
                    let together = weight(last) + weight(&unit);
                    together <= TARGET || weight(&unit) < 12.0 && together <= LIMIT
                } =>
            {
                last.push_str(&unit);
            }
            _ => pieces.push(unit),
        }
    }
    // A short tail reads better with what it ends.
    if let [.., before, tail] = pieces.as_slice()
        && weight(tail) < 30.0
        && weight(before) + weight(tail) <= LIMIT
    {
        let tail = pieces.pop().unwrap();
        pieces.last_mut().unwrap().push_str(&tail);
    }
    pieces
}
