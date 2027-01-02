//! How much a model thinks before it answers, and spotting one that is stuck.

use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use crate::request::Task;

/// Per task, one of `LEVELS`, or "" to leave it to the model.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ReasoningSettings {
    pub translate: String,
    pub explain: String,
}

impl ReasoningSettings {
    pub fn new(translate: &str, explain: &str) -> Self {
        Self { translate: translate.into(), explain: explain.into() }
    }

    pub fn level(&self, task: Task) -> &str {
        match task {
            Task::Translate => &self.translate,
            Task::Explain => &self.explain,
        }
    }
}

/// From least to most thinking, as LM Studio lists them. "on" is a model's own thinking when it can
/// only be switched on or off.
pub const LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "on"];

/// The level to use when a model only offers `allowed`: the wanted one, else the most thinking it
/// offers below it, else its least. "" keeps the model's default.
pub fn resolve<'a>(wanted: &'a str, allowed: &'a [String]) -> &'a str {
    if wanted.is_empty() || allowed.is_empty() || allowed.iter().any(|level| level == wanted) {
        return wanted;
    }
    let rank = |level: &str| LEVELS.iter().position(|known| *known == level).unwrap_or(LEVELS.len());
    let mut offered: Vec<&str> = allowed.iter().map(String::as_str).collect();
    offered.sort_by_key(|level| rank(level));
    offered.iter().rev().find(|level| rank(level) <= rank(wanted)).copied().unwrap_or(offered[0])
}

/// The `reasoning_effort` to send for a level; none to leave it out ("on" is the model's default).
pub fn effort(level: &str) -> Option<&str> {
    match level {
        "" | "on" => None,
        "off" => Some("none"),
        _ => Some(level),
    }
}

/// The longest repeating stretch looked for, in characters.
const LONGEST_PERIOD: usize = 120;
/// How much text must be repetition before it counts.
const MINIMUM_SPAN: usize = 240;

/// Whether `text` ends in a loop: one short stretch over and over. Repeats without words (a Markdown
/// table's `| --- |` row, rules, spaces) don't count, nor does a repeat already in the `source`.
pub fn is_repeating(text: &str, source: &str) -> bool {
    repeating_unit(text).is_some_and(|unit| unit.contains(char::is_alphabetic) && !source.contains(&unit.repeat(3)))
}

fn repeating_unit(text: &str) -> Option<String> {
    // From the end backwards, so that only the end is read.
    let tail: Vec<&str> = text.graphemes(true).rev().take(LONGEST_PERIOD * 3).collect();
    let period = (1..=LONGEST_PERIOD).find(|&period| {
        let span = MINIMUM_SPAN.max(period * 3);
        span <= tail.len() && (period..span).all(|at| tail[at] == tail[at - period])
    })?;
    Some(tail[..period].iter().rev().copied().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_levels_to_what_the_model_offers() {
        let fitted = |wanted: &str, allowed: &[&str]| {
            resolve(wanted, &allowed.iter().map(|level| level.to_string()).collect::<Vec<_>>()).to_owned()
        };
        assert_eq!(fitted("low", &["off", "on"]), "off", "on/off models translate without thinking");
        assert_eq!(fitted("off", &["off", "on"]), "off");
        assert_eq!(fitted("high", &["off", "low", "medium", "xhigh", "on"]), "medium");
        assert_eq!(fitted("low", &["low", "high"]), "low");
        assert_eq!(fitted("off", &["low", "high"]), "low", "a model that always thinks gets its least");
        assert_eq!(fitted("", &["off", "on"]), "", "the model's default stays");
        assert_eq!(fitted("medium", &[]), "medium");
        assert_eq!([effort("off"), effort("low"), effort(""), effort("on")], [Some("none"), Some("low"), None, None]);
    }

    #[test]
    fn spots_repetition() {
        assert!(is_repeating(&"我们一起去吧，".repeat(60), ""));
        assert!(is_repeating(&format!("Sure. {}", "Wait, let me check the reading again. ".repeat(10)), ""));
        assert!(is_repeating(&"哈".repeat(300), ""));
        assert!(!is_repeating(&"哈".repeat(30), ""), "a short burst of laughter is fine");
        let header: Vec<String> = (1..=64).map(|column| format!("Column {column}")).collect();
        let table = format!("| {} |\n|{}", header.join(" | "), " --- |".repeat(64));
        assert!(!is_repeating(&table, ""), "a table's separator row isn't a loop");
        let laughter = "哈".repeat(260);
        assert!(!is_repeating(&laughter, &format!("他笑了：{laughter}")), "copying the source's own repeats isn't a loop");
    }
}
