//! When to stop waiting for a model, and what to tell the user then.

use std::time::Duration;

use super::{Error, Request};
use crate::settings::Task;

/// How long a request may take in all. Thinking models can reason for minutes and a stuck one never
/// stops, so this is a hard limit, with more time for longer texts.
pub fn deadline(request: &Request) -> Duration {
    let base = if request.task == Task::Explain { 180 } else { 90 };
    Duration::from_secs(base + request.expected_reply_length as u64 / 20)
}

pub fn timed_out(name: &str, limit: Duration) -> Error {
    let seconds = limit.as_secs().max(1);
    Error::Failed(format!(
        "{name} didn't finish within {seconds} seconds. If it thinks before answering, turn thinking down in the AI section, or try a smaller model."
    ))
}

pub fn repeating(name: &str) -> Error {
    Error::GaveUp(format!("{name} got stuck repeating itself. Try again, or pick another model in the AI section."))
}

pub fn refused(name: &str) -> Error {
    Error::GaveUp(format!("{name} declined this text. Try another Backend."))
}

pub fn cut_off(name: &str) -> Error {
    Error::GaveUp(format!(
        "{name} stopped before finishing: the reply ran far longer than expected or filled the model's context. Try again, or try a shorter text."
    ))
}

/// Spots a reply stuck repeating itself: its end is one short stretch of text over and over. Repeats
/// without words (a Markdown table's `| --- |` row) don't count, nor does one already in `source`.
pub fn is_repeating(text: &str, source: &str) -> bool {
    const LONGEST: usize = 120;
    const SPAN: usize = 240;
    let mut tail: Vec<char> = text.chars().rev().take(LONGEST * 3).collect();
    tail.reverse();
    for period in 1..=LONGEST {
        // A stretch must come round at least three times, and fill the span.
        let span = SPAN.max(period * 3);
        let Some(start) = tail.len().checked_sub(span) else { return false };
        if (start + period..tail.len()).all(|i| tail[i] == tail[i - period]) {
            let unit: String = tail[tail.len() - period..].iter().collect();
            return unit.contains(char::is_alphabetic) && !source.contains(&unit.repeat(3));
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spots_repetition() {
        assert!(is_repeating(&"Oops. ".repeat(100), ""));
        assert!(is_repeating(&format!("A start. {}", "好的。".repeat(90)), ""));
        assert!(!is_repeating(&"Oops. ".repeat(100), &"Oops. ".repeat(10)));
        assert!(!is_repeating(&"| --- ".repeat(100), ""));
        assert!(!is_repeating(&"Oops. ".repeat(20), ""));
        let counting: String = (0..200).map(|n| format!("line {n}, ")).collect();
        assert!(!is_repeating(&counting, ""));
    }
}
