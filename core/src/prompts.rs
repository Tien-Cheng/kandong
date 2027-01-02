//! Builds the prompts sent to Backends. `replies.rs` reads what comes back.
//!
//! The wording is KandongKit's, character for character: change it there too, or the golden tests fail.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};
use unicode_normalization::UnicodeNormalization;

use crate::analysis::{OfflineAnalysis, Segment};
use crate::cedict::CeDict;
use crate::passages::Passage;
use crate::request::{Direction, ReadingMode, Request, Task};
use crate::script;
use crate::text::graphemes;
use crate::workspace::Term;

const LEARN: &str = "\
You help an English-speaking learner read Chinese text they came across.

translation: natural, idiomatic English as a native speaker would say it. You MUST write it in English. Keep \
every non-Chinese fragment exactly as written (English words, @mentions, hashtags, URLs, numbers). \
Use the user's Terms exactly when their Chinese appears. Match the tone (casual chat stays casual).
";

const ONE_OBJECT: &str = "Reply with one JSON object and nothing else:";

const CORRECTIONS: &str = "\
readingCorrections: the user gives dictionary pinyin for each word. List only words whose \
pinyin is WRONG in this context (多音字 such as 了, 行, 得, 长, 重, 还, 着, 地). Give the correct \
pinyin with tone marks, one space between syllables, citation tones (no tone sandhi). \
A word that comes up more than once is listed once for each place, with a number (还#3) and the \
words around it: judge each place by itself, and give the word with its number, exactly as \
listed. Usually this list is empty.";

const CHOICES: &str = "\
readings: the user lists the words that can be read more than one way (多音字 such as 还, 行, 得, \
了, 着, 长, 觉), each with its id and the readings the dictionary allows, the dictionary's guess \
first. For every id, give the reading the word has in this text, copied exactly from its list. \
Keep the first unless the context calls for another (还没 hái, 还给 huán; 睡着 zháo, 挂着 zhe; \
得走 děi, 得到 dé, 跑得快 de).";

const READINGS: &str = "\
You help an English-speaking learner read Chinese aloud. The user gives English and the Chinese \
it was translated into, so you know what the Chinese means.
";

const PASSAGES: &str = "\
The text is one continuous text in numbered passages, each marked with its id ([p01], [p02], …). \
Read all of it, then give each passage under its own id: every id has its own whole passage, \
nothing is moved to another id or left out, and the marks themselves are not repeated.
";

const REVERSE: &str = "\
You help an English-speaking learner say things in Chinese. Translate the user's English into \
natural Simplified Chinese as a native speaker would write it, matching the user's tone. \
Keep @mentions, hashtags and URLs unchanged. Use the user's Terms exactly. \
If the text already mixes in some Chinese, keep that Chinese and translate the rest, so the \
whole reply reads as natural Chinese.";

const NOTE: &str = "\
note: one short sentence in English on how formal or casual it sounds, or a common alternative \
phrasing; \"\" if nothing useful. You MUST write the note in English.";

const EXPLAIN: &str = "\
You are a patient Chinese teacher for an English-speaking adult learner. Explain the Chinese \
text the user gives, in English, using Markdown. Be concise and concrete; skip anything obvious. \
Cover, as relevant:
- **Structure**: how the sentence is built, chunk by chunk.
- **Grammar**: particles and patterns (了/过/着, 把/被, 是…的, complements, measure words) — what they do here.
- **Words**: notable words or idioms, with pinyin, nuance and a short example.
- **Register**: how formal or casual it is, and anything a native would read between the lines.
Write pinyin with tone marks. Keep non-Chinese fragments as they are; don't explain them. \
You MUST respond in English.";

const TRANSCRIBE: &str = "\
Transcribe all text in the image exactly as written, preserving line breaks and reading order. \
Do not translate, explain or add anything. If there is no text, reply with nothing.";

/// What the user has told Kandong, which goes before the text in every prompt.
#[derive(Clone, Copy)]
pub struct Steering<'a> {
    /// The user's "About me".
    pub context: &'a str,
    pub terms: &'a [Term],
    /// To match Terms written in Traditional characters.
    pub dict: &'a CeDict,
}

impl Steering<'_> {
    fn text<'s>(&self, glossary: impl IntoIterator<Item = &'s Segment>) -> String {
        let mut parts = vec![];
        if !self.context.is_empty() {
            parts.push(format!("About me:\n{}", self.context));
        }
        if !self.terms.is_empty() {
            let lines = self.terms.iter().map(|term| {
                let note = if term.note.is_empty() { String::new() } else { format!(" ({})", term.note) };
                format!("- {} → {}{note}", term.chinese, term.english)
            });
            parts.push(format!("My Terms (always translate these this way):\n{}", lines.collect::<Vec<_>>().join("\n")));
        }
        // Terms win; they may be written in Traditional characters.
        let simplified = |text: &str| script::simplified(&text.chars().collect::<Vec<_>>(), self.dict).into_iter().collect();
        let known: HashSet<String> = self.terms.iter().flat_map(|t| [t.chinese.clone(), simplified(&t.chinese)]).collect();
        let entries: Vec<String> = glossary
            .into_iter()
            .filter(|word| !word.add_on_glosses.is_empty() && !known.contains(&word.text) && !known.contains(&word.original))
            .take(20)
            .map(|word| {
                let glosses: Vec<&str> = word.add_on_glosses.iter().take(3).map(|gloss| gloss.text.as_str()).collect();
                format!("- {} → {}", word.text, glosses.join("; "))
            })
            .collect();
        if !entries.is_empty() {
            parts.push(format!("Glossary (specialist meanings; use them where they fit):\n{}", entries.join("\n")));
        }
        if parts.is_empty() { String::new() } else { parts.join("\n\n") + "\n\n" }
    }
}

/// A word the dictionary can read more than one way, and the readings it allows: the Backend picks
/// one of these, so it can't make up pinyin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadingChoice {
    /// "w" and the word's Segment id, so each occurrence gets its own choice.
    pub key: String,
    pub word: String,
    /// The dictionary's reading first.
    pub options: Vec<String>,
}

impl ReadingChoice {
    /// The limit only guards against huge schemas; a prompt too long for the Backend drops the
    /// readings altogether.
    const LIMIT: usize = 200;

    pub fn all(analysis: &OfflineAnalysis) -> Vec<Self> {
        let words = analysis.words().filter(|word| !word.alternative_readings.is_empty()).take(Self::LIMIT);
        words
            .map(|word| Self {
                key: format!("w{}", word.id),
                word: word.text.clone(),
                options: std::iter::once(word.pinyin()).chain(word.alternative_readings.iter().cloned()).collect(),
            })
            .collect()
    }

    fn list(choices: &[Self]) -> String {
        choices.iter().map(|c| format!("{} {}: {}", c.key, c.word, c.options.join(" | "))).collect::<Vec<_>>().join("\n")
    }
}

// MARK: Learn and Reverse

/// `readings` sets how the reply may change dictionary readings; with `Off` it has only the
/// Translation. `preceding` is the text just before this part of a longer text, for context only.
pub fn learn(
    text: &str,
    analysis: &OfflineAnalysis,
    steering: Steering,
    readings: ReadingMode,
    preceding: Option<&str>,
) -> Request {
    let words = analysis.unique_words();
    let glossary = words.into_iter().filter(|word| text.contains(&word.original) || text.contains(&word.text));
    let mut user = format!("{}{}Text:\n{text}", steering.text(glossary), preceding_note(preceding));
    // The same text may be written with "é" as one character or as two.
    let is_whole = text.nfc().eq(analysis.source.nfc());
    // Choices are asked only with the whole text: the ids are the whole text's words, and a part can't
    // be asked about occurrences it doesn't contain.
    let choices = if readings == ReadingMode::Choose && is_whole { ReadingChoice::all(analysis) } else { vec![] };
    let mut length = reply_length(text);
    let (system, schema) = if readings == ReadingMode::Free {
        user += &format!("\n\nDictionary pinyin:\n{}", dictionary_readings(analysis, is_whole));
        let reply = r#"{"translation": string, "readingCorrections": [{"word": string, "pinyin": string}]}"#;
        let schema = object([("translation", string()), ("readingCorrections", corrections())]);
        (format!("{LEARN}{ONE_OBJECT}\n{reply}\n\n{CORRECTIONS}"), schema)
    } else if !choices.is_empty() {
        user += &format!("\n\nWords with more than one reading:\n{}", ReadingChoice::list(&choices));
        length += choices.len() * 12;
        let reply = r#"{"translation": string, "readings": {"w1": string, ...}}"#;
        let schema = object([("translation", string()), ("readings", options(&choices))]);
        (format!("{LEARN}{ONE_OBJECT}\n{reply}\n\n{CHOICES}"), schema)
    } else {
        (format!(r#"{LEARN}{ONE_OBJECT} {{"translation": string}}"#), object([("translation", string())]))
    };
    Request {
        schema: Some(schema),
        expected_reply_length: length,
        stream_field: Some("translation"),
        ..Request::new(system, user)
    }
}

pub fn reverse(text: &str, steering: Steering, preceding: Option<&str>) -> Request {
    Request {
        schema: Some(object([("chinese", string()), ("note", string())])),
        expected_reply_length: reply_length(text),
        stream_field: Some("chinese"),
        ..Request::new(
            format!(r#"{REVERSE} {ONE_OBJECT} {{"chinese": string, "note": string}}. {NOTE}"#),
            format!("{}{}English:\n{text}", steering.text([]), preceding_note(preceding)),
        )
    }
}

/// Reverse: how the Chinese written for `english` reads in context, asked once it is written so that
/// Choose can offer the dictionary's readings of its words. None when there is nothing to ask: Off, or
/// no word the dictionary reads more than one way.
pub fn readings(analysis: &OfflineAnalysis, english: &str, mode: ReadingMode) -> Option<Request> {
    let choices = ReadingChoice::all(analysis);
    if choices.is_empty() {
        return None;
    }
    let user = format!("English:\n{english}\n\nChinese:\n{}\n\n", analysis.source);
    match mode {
        ReadingMode::Off => None,
        ReadingMode::Free => {
            let reply = r#"{"readingCorrections": [{"word": string, "pinyin": string}]}"#;
            let system = format!("{READINGS}{ONE_OBJECT}\n{reply}\n\n{CORRECTIONS}");
            let user = format!("{user}Dictionary pinyin:\n{}", dictionary_readings(analysis, true));
            Some(Request { schema: Some(object([("readingCorrections", corrections())])), ..Request::new(system, user) })
        }
        ReadingMode::Choose => {
            let system = format!("{READINGS}{ONE_OBJECT}\n{}\n\n{CHOICES}", r#"{"readings": {"w1": string, ...}}"#);
            let user = format!("{user}Words with more than one reading:\n{}", ReadingChoice::list(&choices));
            Some(Request {
                schema: Some(object([("readings", options(&choices))])),
                expected_reply_length: 50 + choices.len() * 12,
                ..Request::new(system, user)
            })
        }
    }
}

// MARK: Passages

/// The replies' object of Passages. It sorts before "readings", as "chinese" does before "note", so a
/// server that writes its reply in the schema's (sorted) order starts with what the user waits for.
pub fn passages_key(direction: Direction) -> &'static str {
    match direction {
        Direction::Learn => "passages",
        Direction::Reverse => "chinese",
    }
}

/// "p01"; padded, so sorting keeps the Passages in order. `count` is how many the whole text has.
pub fn passage_key(passage: &Passage, count: usize) -> String {
    format!("p{:0width$}", passage.id + 1, width = count.to_string().len().max(2))
}

/// Learn for some of a long text's Passages. `count` is how many it has in all.
pub fn learn_passages(
    passages: &[Passage],
    count: usize,
    analysis: &OfflineAnalysis,
    steering: Steering,
    asks_for_corrections: bool,
    preceding: Option<&str>,
) -> Request {
    let text = passages.iter().map(|passage| passage.text.as_str()).collect::<Vec<_>>().join("\n");
    let ours = analysis.passages.iter().filter(|part| passages.iter().any(|passage| passage.id == part.passage.id));
    let segments = ours.flat_map(|part| analysis.segments.get(part.range()).unwrap_or_default().to_vec()).collect();
    let part = OfflineAnalysis { source: text, segments, passages: vec![] };

    let keys: Vec<String> = passages.iter().map(|passage| passage_key(passage, count)).collect();
    let first = keys.first().map_or("p01", String::as_str);
    let mut user =
        format!("{}{}Text:\n{}", steering.text(part.unique_words()), preceding_note(preceding), listed(passages, &keys));
    let mut system = format!("{LEARN}{PASSAGES}{ONE_OBJECT}");
    let mut properties = vec![("passages", texts(&keys))];
    if asks_for_corrections {
        user += &format!("\n\nDictionary pinyin:\n{}", dictionary_readings(&part, true));
        system += &format!(
            "\n{{\"passages\": {{\"{first}\": string, ...}}, \
             \"readingCorrections\": [{{\"word\": string, \"pinyin\": string}}]}}\n\n{CORRECTIONS}"
        );
        properties.push(("readingCorrections", corrections()));
    } else {
        system += &format!(r#" {{"passages": {{"{first}": string, ...}}}}"#);
    }
    Request {
        schema: Some(object(properties)),
        // Each key and its quotes add a little to the Translation itself.
        expected_reply_length: reply_length(&part.source) + passages.len() * 10,
        ..Request::new(system, user)
    }
}

/// Reverse for some of a long text's Passages.
pub fn reverse_passages(passages: &[Passage], count: usize, steering: Steering, preceding: Option<&str>) -> Request {
    let keys: Vec<String> = passages.iter().map(|passage| passage_key(passage, count)).collect();
    let first = keys.first().map_or("p01", String::as_str);
    let text: String = passages.iter().map(|passage| passage.text.as_str()).collect();
    Request {
        schema: Some(object([("chinese", texts(&keys)), ("note", string())])),
        expected_reply_length: reply_length(&text) + passages.len() * 10,
        ..Request::new(
            format!(r#"{REVERSE} {PASSAGES}{ONE_OBJECT} {{"chinese": {{"{first}": string, ...}}, "note": string}}. {NOTE}"#),
            format!("{}{}English:\n{}", steering.text([]), preceding_note(preceding), listed(passages, &keys)),
        )
    }
}

fn listed(passages: &[Passage], keys: &[String]) -> String {
    passages.iter().zip(keys).map(|(passage, key)| format!("[{key}] {}", passage.text)).collect::<Vec<_>>().join("\n\n")
}

// MARK: Explanation and images

pub fn explain<'a>(
    text: &str,
    translation: Option<&str>,
    steering: Steering,
    glossary: impl IntoIterator<Item = &'a Segment>,
) -> Request {
    let mut user = format!("{}Text:\n{text}", steering.text(glossary));
    if let Some(translation) = translation.filter(|translation| !translation.is_empty()) {
        user += &format!("\n\nTranslation (for reference):\n{translation}");
    }
    // Explanations run several times longer than the text.
    Request { expected_reply_length: 800 + graphemes(text).len() * 4, task: Task::Explain, ..Request::new(EXPLAIN, user) }
}

pub fn transcribe(png: Vec<u8>) -> Request {
    Request { image: Some(png), ..Request::new(TRANSCRIBE, "Transcribe the text in this image.") }
}

// MARK: Parts of prompts

/// The words and their dictionary readings, for the model to correct. A word with more than one reading
/// that comes up again is listed at each place, labelled with its Segment id, since each can be read
/// differently (我还没还你). `each_place` is false for a part of `analysis`, which can't be asked about
/// places it doesn't contain.
fn dictionary_readings(analysis: &OfflineAnalysis, each_place: bool) -> String {
    let segments = &analysis.segments;
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for word in analysis.words() {
        *counts.entry(&word.text).or_default() += 1;
    }
    let unique: HashSet<i64> = analysis.unique_words().iter().map(|word| word.id).collect();
    let lines = segments.iter().enumerate().filter(|(_, segment)| segment.is_word()).filter_map(|(index, word)| {
        if !(each_place && counts[word.text.as_str()] > 1 && !word.alternative_readings.is_empty()) {
            return unique.contains(&word.id).then(|| format!("{} [{}]", word.text, word.pinyin()));
        }
        let around: String =
            segments[index.saturating_sub(1)..(index + 2).min(segments.len())].iter().map(|s| s.text.as_str()).collect();
        let around = around.split_whitespace().collect::<Vec<_>>().join(" ");
        Some(format!("{}#{} [{}] in {around}", word.text, word.id, word.pinyin()))
    });
    lines.collect::<Vec<_>>().join("\n")
}

fn preceding_note(preceding: Option<&str>) -> String {
    let preceding = graphemes(preceding.unwrap_or_default().trim());
    if preceding.is_empty() {
        return String::new();
    }
    let tail = preceding[preceding.len().saturating_sub(200)..].concat();
    format!("Preceding text (for context only; don't translate it):\n{tail}\n\n")
}

/// Context cut to about `limit` characters at a line break, for prompts that are short of room.
pub fn trimmed_context(context: &str, limit: usize) -> String {
    let characters = graphemes(context);
    if characters.len() <= limit {
        return context.to_owned();
    }
    let head = characters[..limit].concat();
    let cut = head.rfind('\n').map_or(head.as_str(), |end| &head[..end]);
    format!("{} …", cut.trim())
}

/// Room for a reply to `text`: an English translation of Chinese runs about 0.9 tokens a character,
/// plus the JSON.
fn reply_length(text: &str) -> usize {
    graphemes(text).len() * 6 / 5 + 200
}

// MARK: Schemas

fn string() -> Value {
    json!({"type": "string"})
}

/// An object with exactly these properties.
fn object<K: Into<String>>(properties: impl IntoIterator<Item = (K, Value)>) -> Value {
    let (mut required, mut all) = (vec![], Map::new());
    for (key, schema) in properties {
        let key = key.into();
        required.push(Value::String(key.clone()));
        all.insert(key, schema);
    }
    json!({"type": "object", "additionalProperties": false, "required": required, "properties": all})
}

fn corrections() -> Value {
    json!({"type": "array", "items": object([("word", string()), ("pinyin", string())])})
}

/// One reading for each choice, from its options only.
fn options(choices: &[ReadingChoice]) -> Value {
    object(choices.iter().map(|choice| (&choice.key, json!({"type": "string", "enum": choice.options}))))
}

fn texts(keys: &[String]) -> Value {
    object(keys.iter().map(|key| (key, string())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::AddOnGloss;

    #[test]
    fn cuts_context_at_a_line() {
        assert_eq!(trimmed_context("short", 10), "short");
        assert_eq!(trimmed_context("first line\nsecond line", 15), "first line …");
    }

    #[test]
    fn terms_win_over_the_glossary_in_either_script() {
        let dict = CeDict::parse("模型 模型 [mo2 xing2] /model/\n問題 问题 [wen4 ti2] /question/\n", &[]);
        let mut word = Segment::pass_through(0, "问题".into(), "问题".into());
        word.add_on_glosses = vec![AddOnGloss { source: "Add-on".into(), text: "issue".into() }];
        let term = |chinese: &str| [Term { chinese: chinese.into(), english: "problem".into(), note: String::new() }];
        let text = |terms: &[Term]| Steering { context: "", terms, dict: &dict }.text([&word]);
        assert!(text(&term("模型")).contains("- 问题 → issue"));
        assert!(!text(&term("問題")).contains("Glossary"));
    }
}
