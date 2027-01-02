//! The steps of a Lookup that don't involve an interface.

mod passages;
mod readings;
mod whole;

use std::time::{Duration, Instant};

use crate::analysis::OfflineAnalysis;
use crate::analyzer::OfflineAnalyzer;
use crate::backend::{Backend, BackendError, Cancel, Event};
use crate::chunker;
use crate::passages::Passage;
use crate::prompts::{self, Steering};
use crate::request::{Direction, Request};
use crate::text::{graphemes, has_han, is_han, is_newline, is_whitespace};
use crate::workspace::Term;

pub use passages::{PassageProgress, PassageReplies};

pub struct LookupEngine {
    pub analyzer: OfflineAnalyzer,
    /// The user's "About me".
    pub context: String,
    pub terms: Vec<Term>,
}

/// Who is asked, and what stops them.
#[derive(Clone, Copy)]
pub struct Asking<'a> {
    pub backend: &'a dyn Backend,
    pub cancel: &'a Cancel,
}

impl Asking<'_> {
    /// Whether a request fits, as far as the Backend can tell. Once cancelled, nothing more is measured
    /// or sent.
    fn fits(&self, request: &Request) -> Result<Option<bool>, BackendError> {
        self.cancel.check()?;
        let fits = self.backend.fits(request, self.cancel);
        self.cancel.check()?;
        Ok(fits)
    }

    fn complete(&self, request: &Request) -> Result<String, BackendError> {
        self.cancel.check()?;
        self.backend.complete(request, self.cancel)
    }
}

/// How far a text shown whole has got.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    /// The model is thinking before it answers.
    Thinking,
    Translating {
        /// The Translation so far, including the part still coming in.
        text: String,
        completed: usize,
        /// 1 unless the text is sent in parts; none while the Backend is still finding out how small the
        /// parts must be.
        total: Option<usize>,
    },
}

/// Spaces out the reports of a reply coming in: each one reads the whole reply again and redraws the
/// panel, and a fast Backend sends hundreds a second.
#[derive(Default)]
pub(crate) struct Pace(Option<Instant>);

impl Pace {
    pub(crate) const INTERVAL: Duration = Duration::from_millis(80);

    pub(crate) fn is_due(&mut self) -> bool {
        let is_due = self.0.is_none_or(|last| last.elapsed() >= Self::INTERVAL);
        if is_due {
            self.0 = Some(Instant::now());
        }
        is_due
    }
}

/// How much optional material a prompt carries; each later step carries less.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PromptStep {
    asks_for_readings: bool,
    context: String,
}

const SHORT_CONTEXT: usize = 400;

impl LookupEngine {
    /// Instant, dictionary-only Reading and Word breakdown.
    pub fn offline(&self, text: &str) -> OfflineAnalysis {
        let passages = crate::passages::split(text);
        if passages.is_empty() { self.analyzer.analyze(text) } else { self.analyzer.analyze_passages(&passages, text) }
    }

    /// Whole prompt; then without the dictionary readings; then with Context trimmed. Never empty.
    fn steps(&self, asks_for_readings: bool) -> Vec<PromptStep> {
        let step = |asks_for_readings, context: &str| PromptStep { asks_for_readings, context: context.to_owned() };
        let mut steps = vec![step(asks_for_readings, &self.context)];
        if asks_for_readings {
            steps.push(step(false, &self.context));
        }
        if graphemes(&self.context).len() > SHORT_CONTEXT {
            steps.push(step(false, &prompts::trimmed_context(&self.context, SHORT_CONTEXT)));
        }
        steps
    }

    /// The Terms to go with `text`, longest first.
    fn matching_terms(&self, text: &str) -> Vec<Term> {
        let lowered = text.to_lowercase();
        let is_english = !has_han(text);
        let matches = |term: &&Term| {
            text.contains(&term.chinese)
                || is_english && !term.english.is_empty() && lowered.contains(&term.english.to_lowercase())
        };
        let mut terms: Vec<Term> = self.terms.iter().filter(matches).cloned().collect();
        terms.sort_by_key(|term| std::cmp::Reverse(graphemes(&term.chinese).len()));
        terms
    }

    fn steering<'a>(&'a self, context: &'a str, terms: &'a [Term]) -> Steering<'a> {
        Steering { context, terms, dict: self.analyzer.dict() }
    }

    // MARK: Explanation

    /// Explains Chinese text, passing on the Explanation as it comes in.
    pub fn explain(
        &self,
        text: &str,
        translation: Option<&str>,
        asking: Asking,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<(), BackendError> {
        asking.cancel.check()?;
        asking.backend.respond(&self.explain_request(text, translation), asking.cancel, on_event)?;
        Ok(())
    }

    fn explain_request(&self, text: &str, translation: Option<&str>) -> Request {
        let terms = self.matching_terms(text);
        let words = if self.analyzer.dict().has_add_ons() { self.analyzer.analyze(text) } else { OfflineAnalysis::default() };
        prompts::explain(text, translation, self.steering(&self.context, &terms), words.unique_words())
    }

    /// The parts to explain one at a time: the whole text unless the Backend says it won't fit.
    pub fn explanation_parts(
        &self,
        text: &str,
        translation: Option<&str>,
        asking: Asking,
    ) -> Result<ExplanationParts, BackendError> {
        if asking.fits(&self.explain_request(text, translation))? != Some(false) {
            return Ok(ExplanationParts::new(vec![text.to_owned()]));
        }
        let pieces = chunker::pack(chunker::sentences(text), |part, _| {
            Ok::<_, BackendError>(asking.fits(&self.explain_request(part, None))?.unwrap_or(true))
        })?;
        let parts = pieces.map(|pieces| pieces.into_iter().map(|piece| piece.text).collect());
        Ok(ExplanationParts::new(parts.unwrap_or_else(|| vec![text.to_owned()])))
    }
}

/// A text explained one part at a time: the whole text unless it is too long for the Backend.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExplanationParts {
    parts: Vec<String>,
    /// How many have been explained.
    done: usize,
}

impl ExplanationParts {
    pub fn new(parts: Vec<String>) -> Self {
        Self { parts: parts.into_iter().filter(|part| !part.is_empty()).collect(), done: 0 }
    }

    pub fn count(&self) -> usize {
        self.parts.len()
    }

    pub fn done(&self) -> usize {
        self.done
    }

    pub fn current(&self) -> Option<&str> {
        self.parts.get(self.done).map(String::as_str)
    }

    pub fn finish_current(&mut self) {
        self.done = (self.done + 1).min(self.parts.len());
    }

    /// Replaces the current part with smaller ones after it didn't fit; false if it can't get smaller.
    pub fn split_current(&mut self) -> bool {
        let Some(current) = self.current() else { return false };
        let sentences = chunker::sentences(current);
        let smaller = if sentences.len() > 1 {
            let (first, second) = sentences.split_at(sentences.len() / 2);
            vec![first.concat(), second.concat()]
        } else {
            chunker::smaller(current)
        };
        if smaller.len() < 2 || smaller.iter().any(|part| part.is_empty() || part.len() >= current.len()) {
            return false;
        }
        self.parts.splice(self.done..=self.done, smaller);
        true
    }
}

/// Whether a Passage has anything to translate; the rest (a URL, say) is shown once, as it is.
pub fn needs_translation(passage: &Passage, direction: Direction) -> bool {
    match direction {
        Direction::Learn => has_han(&passage.text),
        Direction::Reverse => english_needs_translation(&passage.text.replace(is_han, " ")),
    }
}

/// Whether English has words to translate, beyond URLs, @mentions, #hashtags and numbers that are kept
/// as they are.
fn english_needs_translation(english: &str) -> bool {
    english.split_whitespace().any(|word| {
        let is_kept = word.starts_with(['@', '#']) || word.contains("://") || word.starts_with("www.");
        !is_kept && word.contains(char::is_alphabetic)
    })
}

/// Whether a reply didn't really translate its source:
/// - it copied the Chinese, keeping at least half of the source's Chinese characters and adding little
///   English (a translation that quotes a sign or a name in Chinese adds plenty, so it passes);
/// - or it summarised or dropped part of it: English runs two to four letters per Chinese character, so
///   a reply with fewer than 0.6 can't be the whole text.
fn is_untranslated(reply: &str, source: &str) -> bool {
    let han = |text: &str| text.chars().filter(|c| is_han(*c)).count() as i64;
    let letters = |text: &str| text.chars().filter(|c| c.is_alphabetic() && !is_han(*c)).count() as i64;
    let source_han = han(source);
    if source_han < 4 {
        return false;
    }
    let added_english = letters(reply) - letters(source);
    let is_copied = han(reply) * 2 >= source_han && added_english * 2 < source_han;
    let is_cut_short = source_han >= 20 && added_english * 5 < source_han * 3;
    is_copied || is_cut_short
}

/// Where to split units so both sides hold about half the characters.
fn balanced_middle<T: AsRef<str>>(units: &[T]) -> usize {
    let lengths: Vec<usize> = units.iter().map(|unit| graphemes(unit.as_ref()).len()).collect();
    let total: usize = lengths.iter().sum();
    let mut running = 0;
    let middle = lengths.iter().position(|length| {
        running += length;
        running * 2 >= total
    });
    middle.map_or(units.len() / 2, |index| (index + 1).clamp(1, units.len() - 1))
}

/// Joins the replies for consecutive parts, keeping the source's line breaks between them, then the
/// part still coming in.
fn join<'a>(parts: impl IntoIterator<Item = (&'a str, &'a str)>, separator: &str, current: Option<&str>) -> String {
    let mut result = String::new();
    let mut gap = "";
    for (source, reply) in parts {
        result += gap;
        result += reply.trim();
        let ends_line = graphemes(source).into_iter().rev().take_while(|c| is_whitespace(c)).any(is_newline);
        gap = if ends_line { "\n" } else { separator };
    }
    match current {
        Some(current) => result + gap + current,
        None => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spots_untranslated_replies() {
        let diary = "第80天，我和小王一起去香山爬山。";
        assert!(is_untranslated(diary, diary));
        assert!(is_untranslated("第80天,我和小王一起去香山爬山.", diary));
        assert!(!is_untranslated("Day 80: I went hiking at Xiangshan (香山) with Xiao Wang.", diary));
        // Quoting a sign inside a real translation is fine.
        let sign = "牌子上写着“禁止停车请勿占用消防通道”";
        assert!(!is_untranslated("The sign says “禁止停车请勿占用消防通道” (no parking, keep the fire lane clear).", sign));
        let mixed = "今天的会议改到明天下午了. The agenda stays the same.";
        assert!(is_untranslated(mixed, mixed));
        assert!(!is_untranslated("你好", "你好"));
        let long = "今天下午我们一起去图书馆看书。".repeat(3);
        assert!(is_untranslated("We read books.", &long));
        assert!(!is_untranslated(&"This afternoon we went to the library to read. ".repeat(3), &long));
    }

    #[test]
    fn knows_what_needs_translating() {
        assert!(!english_needs_translation("123 @bob #tag https://example.com www.a.com"));
        assert!(english_needs_translation("See you @bob"));
        let needs =
            |text: &str, direction| needs_translation(&Passage { id: 0, text: text.into(), leading: String::new() }, direction);
        assert!(!needs("https://example.com", Direction::Learn) && needs("这个 feature", Direction::Learn));
        assert!(!needs("你好", Direction::Reverse) && needs("hello 你好", Direction::Reverse));
    }

    #[test]
    fn keeps_line_breaks_between_parts() {
        assert_eq!(join([("一。\n", "One."), ("二。", "Two. ")], " ", None), "One.\nTwo.");
        assert_eq!(join([("一。", "One.")], " ", Some("Tw")), "One. Tw");
        assert_eq!(join([], " ", Some("On")), "On");
    }

    #[test]
    fn explanation_parts_split_until_they_cannot() {
        let mut parts = ExplanationParts::new(vec!["一。二。三。四。".into()]);
        assert!(parts.split_current());
        assert_eq!(parts.parts, ["一。二。", "三。四。"]);
        parts.finish_current();
        assert!(parts.split_current());
        assert_eq!(parts.parts, ["一。二。", "三。", "四。"]);
        while parts.split_current() {}
        assert_eq!(parts.current(), Some("三"));
        for whole in ["一", "https://example.com"] {
            assert!(!ExplanationParts::new(vec![whole.into()]).split_current());
        }
    }
}
