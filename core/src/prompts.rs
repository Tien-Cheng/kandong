//! What Backends are asked. The words are KandongKit's (`Prompts.swift`), and a test here compares them.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use crate::analysis::{OfflineAnalysis, Segment};
use crate::passages::Passage;
use crate::text::graphemes;

/// Learn (Chinese → English) or Reverse (English → Chinese).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Learn,
    Reverse,
}

/// How a reply may change the dictionary's readings (ADR 0003).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readings {
    Off,
    /// One of the dictionary's, for each word that has several.
    Choose,
    /// Whatever the model thinks is right.
    Free,
}

/// A fixed English rendering of a Chinese expression.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Term {
    pub chinese: String,
    pub english: String,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Prompt {
    pub system: String,
    pub user: String,
    /// When set, the reply must be one JSON object matching this JSON Schema.
    pub schema: Option<Value>,
    /// Roughly how many characters the reply will be.
    pub expected_length: usize,
}

const LEARN: &str = "You help an English-speaking learner read Chinese text they came across.

translation: natural, idiomatic English as a native speaker would say it. You MUST write it in English. Keep \
every non-Chinese fragment exactly as written (English words, @mentions, hashtags, URLs, numbers). \
Use the user's Terms exactly when their Chinese appears. Match the tone (casual chat stays casual).
";

const REVERSE: &str = "You help an English-speaking learner say things in Chinese. Translate the user's English into \
natural Simplified Chinese as a native speaker would write it, matching the user's tone. \
Keep @mentions, hashtags and URLs unchanged. Use the user's Terms exactly. \
If the text already mixes in some Chinese, keep that Chinese and translate the rest, so the \
whole reply reads as natural Chinese.";

const NOTE: &str = "note: one short sentence in English on how formal or casual it sounds, or a common alternative \
phrasing; \"\" if nothing useful. You MUST write the note in English.";

const CORRECTIONS: &str = "readingCorrections: the user gives dictionary pinyin for each word. List only words whose \
pinyin is WRONG in this context (多音字 such as 了, 行, 得, 长, 重, 还, 着, 地). Give the correct \
pinyin with tone marks, one space between syllables, citation tones (no tone sandhi). \
A word that comes up more than once is listed once for each place, with a number (还#3) and the \
words around it: judge each place by itself, and give the word with its number, exactly as \
listed. Usually this list is empty.";

const CHOICES: &str = "readings: the user lists the words that can be read more than one way (多音字 such as 还, 行, 得, \
了, 着, 长, 觉), each with its id and the readings the dictionary allows, the dictionary's guess \
first. For every id, give the reading the word has in this text, copied exactly from its list. \
Keep the first unless the context calls for another (还没 hái, 还给 huán; 睡着 zháo, 挂着 zhe; \
得走 děi, 得到 dé, 跑得快 de).";

const READINGS: &str = "You help an English-speaking learner read Chinese aloud. The user gives English and the Chinese \
it was translated into, so you know what the Chinese means.
";

const PASSAGES: &str = "The text is one continuous text in numbered passages, each marked with its id ([p01], [p02], …). \
Read all of it, then give each passage under its own id: every id has its own whole passage, \
nothing is moved to another id or left out, and the marks themselves are not repeated.
";

const EXPLAIN: &str = "You are a patient Chinese teacher for an English-speaking adult learner. Explain the Chinese \
text the user gives, in English, using Markdown. Be concise and concrete; skip anything obvious. \
Cover, as relevant:
- **Structure**: how the sentence is built, chunk by chunk.
- **Grammar**: particles and patterns (了/过/着, 把/被, 是…的, complements, measure words) — what they do here.
- **Words**: notable words or idioms, with pinyin, nuance and a short example.
- **Register**: how formal or casual it is, and anything a native would read between the lines.
Write pinyin with tone marks. Keep non-Chinese fragments as they are; don't explain them. \
You MUST respond in English.";

const TRANSCRIBE: &str = "Transcribe all text in the image exactly as written, preserving line breaks and reading order. \
Do not translate, explain or add anything. If there is no text, reply with nothing.";

const ONE_OBJECT: &str = "Reply with one JSON object and nothing else:";

/// A word the dictionary can read more than one way (多音字): the Backend picks one of `options`, so
/// it can't make up pinyin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// "w" and the word's Segment id, so each occurrence gets its own.
    pub key: String,
    pub word: String,
    /// The dictionary's reading first.
    pub options: Vec<String>,
}

/// The words with more than one reading. The limit only guards against huge schemas: a prompt too
/// long for the Backend drops the readings altogether.
pub fn choices(analysis: &OfflineAnalysis) -> Vec<Choice> {
    let ambiguous = analysis.words().filter(|word| !word.alternative_readings.is_empty());
    let choice = |word: &Segment| Choice {
        key: format!("w{}", word.id),
        word: word.text.clone(),
        options: std::iter::once(word.pinyin()).chain(word.alternative_readings.iter().cloned()).collect(),
    };
    ambiguous.take(200).map(choice).collect()
}

fn listed_choices(choices: &[Choice]) -> String {
    let lines = choices.iter().map(|c| format!("{} {}: {}", c.key, c.word, c.options.join(" | ")));
    format!("Words with more than one reading:\n{}", lines.collect::<Vec<_>>().join("\n"))
}

/// An object with exactly these properties.
fn object(properties: Vec<(&str, Value)>) -> Value {
    let required: Vec<&str> = properties.iter().map(|(key, _)| *key).collect();
    let required = json!(required);
    let properties: serde_json::Map<String, Value> = properties.into_iter().map(|(key, value)| (key.to_owned(), value)).collect();
    json!({ "type": "object", "additionalProperties": false, "required": required, "properties": properties })
}

fn string() -> Value {
    json!({ "type": "string" })
}

fn corrections_schema() -> Value {
    json!({ "type": "array", "items": object(vec![("word", string()), ("pinyin", string())]) })
}

fn choices_schema(choices: &[Choice]) -> Value {
    object(choices.iter().map(|c| (c.key.as_str(), json!({ "type": "string", "enum": c.options }))).collect())
}

/// The words and their dictionary readings, for the model to correct. A word with more than one
/// reading that comes up again is listed at each place, labelled with its Segment id, since each can be
/// read differently (我还没还你). Not with `each_place` false: a part of `analysis` can't be asked about
/// places it doesn't contain.
fn dictionary_readings(analysis: &OfflineAnalysis, each_place: bool) -> String {
    let segments = &analysis.segments;
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for word in analysis.words() {
        *counts.entry(&word.text).or_default() += 1;
    }
    let unique: HashSet<i64> = analysis.unique_words().iter().map(|word| word.id).collect();
    let lines = segments.iter().enumerate().filter(|(_, word)| word.is_word()).filter_map(|(at, word)| {
        if !each_place || counts[word.text.as_str()] < 2 || word.alternative_readings.is_empty() {
            return unique.contains(&word.id).then(|| format!("{} [{}]", word.text, word.pinyin()));
        }
        let around: String =
            segments[at.saturating_sub(1)..(at + 2).min(segments.len())].iter().map(|s| s.text.as_str()).collect();
        let around = around.split_whitespace().collect::<Vec<_>>().join(" ");
        Some(format!("{}#{} [{}] in {around}", word.text, word.id, word.pinyin()))
    });
    format!("Dictionary pinyin:\n{}", lines.collect::<Vec<_>>().join("\n"))
}

/// Context, Terms and what Add-on dictionaries say of the words in `glossary`, or nothing.
fn steering(context: &str, terms: &[Term], glossary: &[&Segment]) -> String {
    let mut parts = vec![];
    if !context.is_empty() {
        parts.push(format!("About me:\n{context}"));
    }
    if !terms.is_empty() {
        let lines = terms.iter().map(|Term { chinese, english, note }| {
            format!("- {chinese} → {english}") + &if note.is_empty() { String::new() } else { format!(" ({note})") }
        });
        parts.push(format!("My Terms (always translate these this way):\n{}", lines.collect::<Vec<_>>().join("\n")));
    }
    // Terms win; they may be written in Traditional characters.
    let is_term = |word: &Segment| terms.iter().any(|t| t.chinese == word.text || t.chinese == word.original);
    let lines = glossary.iter().filter(|word| !word.add_on_glosses.is_empty() && !is_term(word)).take(20).map(|word| {
        let glosses: Vec<&str> = word.add_on_glosses.iter().take(3).map(|g| g.text.as_str()).collect();
        format!("- {} → {}", word.text, glosses.join("; "))
    });
    let lines: Vec<String> = lines.collect();
    if !lines.is_empty() {
        parts.push(format!("Glossary (specialist meanings; use them where they fit):\n{}", lines.join("\n")));
    }
    let mut steering = parts.join("\n\n");
    if !steering.is_empty() {
        steering.push_str("\n\n");
    }
    steering
}

fn preceding_note(preceding: Option<&str>) -> String {
    let preceding = preceding.unwrap_or_default().trim();
    if preceding.is_empty() {
        return String::new();
    }
    let all = graphemes(preceding);
    format!("Preceding text (for context only; don't translate it):\n{}\n\n", all[all.len().saturating_sub(200)..].concat())
}

/// Context cut to about `limit` characters at a line break, for prompts that are short of room.
pub fn trimmed(context: &str, limit: usize) -> String {
    let all = graphemes(context);
    if all.len() <= limit {
        return context.to_owned();
    }
    let head = all[..limit].concat();
    format!("{} …", head.rfind('\n').map_or(head.as_str(), |cut| &head[..cut]).trim())
}

/// Room for a reply to `text`: an English translation of Chinese runs about 0.9 tokens a character,
/// plus the JSON.
fn reply_length(text: &str) -> usize {
    graphemes(text).len() * 6 / 5 + 200
}

/// Chinese → English. `text` is the whole of `analysis`, or a part, with what comes before it as
/// `preceding`. The reply is read with `replies::parse`.
pub fn learn(
    text: &str,
    analysis: &OfflineAnalysis,
    context: &str,
    terms: &[Term],
    readings: Readings,
    preceding: Option<&str>,
) -> Prompt {
    let mut glossary = analysis.unique_words();
    glossary.retain(|word| text.contains(&word.original) || text.contains(&word.text));
    let user = format!("{}{}Text:\n{text}", steering(context, terms, &glossary), preceding_note(preceding));
    let expected_length = reply_length(text);
    let is_whole = text == analysis.source;
    if readings == Readings::Free {
        return Prompt {
            system: format!(
                "{LEARN}{ONE_OBJECT}\n{{\"translation\": string, \"readingCorrections\": [{{\"word\": string, \"pinyin\": string}}]}}\n\n{CORRECTIONS}"
            ),
            user: format!("{user}\n\n{}", dictionary_readings(analysis, is_whole)),
            schema: Some(object(vec![("translation", string()), ("readingCorrections", corrections_schema())])),
            expected_length,
        };
    }
    // Choices are asked only with the whole text: the ids are the whole text's words, and a part can't
    // be asked about occurrences it doesn't contain.
    let choices = if readings == Readings::Choose && is_whole { choices(analysis) } else { vec![] };
    if choices.is_empty() {
        return Prompt {
            system: format!("{LEARN}{ONE_OBJECT} {{\"translation\": string}}"),
            user,
            schema: Some(object(vec![("translation", string())])),
            expected_length,
        };
    }
    Prompt {
        system: format!("{LEARN}{ONE_OBJECT}\n{{\"translation\": string, \"readings\": {{\"w1\": string, ...}}}}\n\n{CHOICES}"),
        user: format!("{user}\n\n{}", listed_choices(&choices)),
        schema: Some(object(vec![("translation", string()), ("readings", choices_schema(&choices))])),
        expected_length: expected_length + choices.len() * 12,
    }
}

/// English → Chinese, for the whole text or a part. The reply is read with `replies::parse`.
pub fn reverse(text: &str, context: &str, terms: &[Term], preceding: Option<&str>) -> Prompt {
    Prompt {
        system: format!("{REVERSE} {ONE_OBJECT} {{\"chinese\": string, \"note\": string}}. {NOTE}"),
        user: format!("{}{}English:\n{text}", steering(context, terms, &[]), preceding_note(preceding)),
        schema: Some(object(vec![("chinese", string()), ("note", string())])),
        expected_length: reply_length(text),
    }
}

/// The replies' object of Passages. It sorts before "readingCorrections", as "chinese" does before
/// "note", so a server that writes its reply in the schema's (sorted) order starts with what the user
/// waits for.
pub fn passages_key(direction: Direction) -> &'static str {
    match direction {
        Direction::Learn => "passages",
        Direction::Reverse => "chinese",
    }
}

/// "p01"; padded, so sorting keeps the Passages in order. `count` is how many the text has.
pub fn key(passage: &Passage, count: usize) -> String {
    format!("p{:0width$}", passage.id + 1, width = count.to_string().len().max(2))
}

fn listed(passages: &[Passage], keys: &[String]) -> String {
    passages.iter().zip(keys).map(|(passage, key)| format!("[{key}] {}", passage.text)).collect::<Vec<_>>().join("\n\n")
}

fn passages_schema(keys: &[String]) -> Value {
    object(keys.iter().map(|key| (key.as_str(), string())).collect())
}

/// Each key and its quotes add a little to the Translation itself.
fn passages_length(passages: &[Passage], separator: &str) -> usize {
    reply_length(&texts(passages).join(separator)) + passages.len() * 10
}

fn texts(passages: &[Passage]) -> Vec<&str> {
    passages.iter().map(|p| p.text.as_str()).collect()
}

/// Learn for some of a long text's `count` Passages. The reply is read with `replies::parse_passages`.
pub fn learn_passages(
    passages: &[Passage],
    count: usize,
    analysis: &OfflineAnalysis,
    context: &str,
    terms: &[Term],
    asks_for_corrections: bool,
    preceding: Option<&str>,
) -> Prompt {
    let part = analysis.part(&passages.iter().map(|p| p.id).collect::<Vec<_>>());
    let keys: Vec<String> = passages.iter().map(|p| key(p, count)).collect();
    let steering = steering(context, terms, &part.unique_words());
    let user = format!("{steering}{}Text:\n{}", preceding_note(preceding), listed(passages, &keys));
    let example = format!("\"passages\": {{\"{}\": string, ...}}", keys[0]);
    let expected_length = passages_length(passages, "\n");
    if !asks_for_corrections {
        return Prompt {
            system: format!("{LEARN}{PASSAGES}{ONE_OBJECT} {{{example}}}"),
            user,
            schema: Some(object(vec![("passages", passages_schema(&keys))])),
            expected_length,
        };
    }
    Prompt {
        system: format!(
            "{LEARN}{PASSAGES}{ONE_OBJECT}\n{{{example}, \"readingCorrections\": [{{\"word\": string, \"pinyin\": string}}]}}\n\n{CORRECTIONS}"
        ),
        user: format!("{user}\n\n{}", dictionary_readings(&part, true)),
        schema: Some(object(vec![("passages", passages_schema(&keys)), ("readingCorrections", corrections_schema())])),
        expected_length,
    }
}

/// Reverse for some of a long text's Passages.
pub fn reverse_passages(passages: &[Passage], count: usize, context: &str, terms: &[Term], preceding: Option<&str>) -> Prompt {
    let keys: Vec<String> = passages.iter().map(|p| key(p, count)).collect();
    Prompt {
        system: format!(
            "{REVERSE} {PASSAGES}{ONE_OBJECT} {{\"chinese\": {{\"{}\": string, ...}}, \"note\": string}}. {NOTE}",
            keys[0]
        ),
        user: format!("{}{}English:\n{}", steering(context, terms, &[]), preceding_note(preceding), listed(passages, &keys)),
        schema: Some(object(vec![("chinese", passages_schema(&keys)), ("note", string())])),
        expected_length: passages_length(passages, ""),
    }
}

/// How Chinese that is already there, written for `english` or translated as it, reads in context.
/// `None` when there is nothing to ask: Off, or no word the dictionary reads more than one way. The
/// reply is read with `replies::parse_readings`.
pub fn readings(analysis: &OfflineAnalysis, english: &str, mode: Readings) -> Option<Prompt> {
    let choices = choices(analysis);
    if mode == Readings::Off || choices.is_empty() {
        return None;
    }
    let user = format!("English:\n{english}\n\nChinese:\n{}\n\n", analysis.source);
    Some(if mode == Readings::Free {
        Prompt {
            system: format!(
                "{READINGS}{ONE_OBJECT}\n{{\"readingCorrections\": [{{\"word\": string, \"pinyin\": string}}]}}\n\n{CORRECTIONS}"
            ),
            user: user + &dictionary_readings(analysis, true),
            schema: Some(object(vec![("readingCorrections", corrections_schema())])),
            expected_length: 500,
        }
    } else {
        Prompt {
            system: format!("{READINGS}{ONE_OBJECT}\n{{\"readings\": {{\"w1\": string, ...}}}}\n\n{CHOICES}"),
            user: user + &listed_choices(&choices),
            schema: Some(object(vec![("readings", choices_schema(&choices))])),
            expected_length: 50 + choices.len() * 12,
        }
    })
}

/// Grammar and usage notes, in Markdown. `translation` may be empty.
pub fn explain(text: &str, translation: &str, context: &str, terms: &[Term], glossary: &[&Segment]) -> Prompt {
    let mut user = format!("{}Text:\n{text}", steering(context, terms, glossary));
    if !translation.is_empty() {
        user += &format!("\n\nTranslation (for reference):\n{translation}");
    }
    // Explanations run several times longer than the text.
    Prompt { system: EXPLAIN.into(), user, schema: None, expected_length: 800 + graphemes(text).len() * 4 }
}

/// Goes with the picture to read.
pub fn transcribe() -> Prompt {
    Prompt { system: TRANSCRIBE.into(), user: "Transcribe the text in this image.".into(), schema: None, expected_length: 500 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{AddOnGloss, Kind};
    use crate::pinyin::Syllable;

    const SWIFT: &str = include_str!("../../Sources/KandongKit/Prompting/Prompts.swift");

    /// The first `"""` text after `let name`, as Swift reads it.
    fn swift(name: &str) -> String {
        let after = SWIFT.split_once(&format!("let {name} ")).unwrap().1;
        let (_, text) = after.split_once("\"\"\"\n").unwrap();
        let (text, _) = text.split_once("\n    \"\"\"").unwrap();
        text.split('\n').map(|line| line.strip_prefix("    ").unwrap_or(line)).collect::<Vec<_>>().join("\n").replace("\\\n", "")
    }

    fn word(id: i64, text: &str, readings: &[&str]) -> Segment {
        let syllables = readings[0].split(' ').map(Syllable::marked).collect();
        let alternative_readings = readings[1..].iter().map(|r| (*r).to_owned()).collect();
        Segment { kind: Kind::Word, syllables, alternative_readings, ..Segment::pass_through(id, text.into(), text.into()) }
    }

    fn analysis(segments: Vec<Segment>) -> OfflineAnalysis {
        OfflineAnalysis { source: segments.iter().map(|s| s.original.as_str()).collect(), segments, passages: vec![] }
    }

    fn repeated() -> OfflineAnalysis {
        let hai = |id| word(id, "还", &["hái", "huán"]);
        let stop = Segment::pass_through(6, "。".into(), "。".into());
        analysis(vec![
            word(0, "我", &["wǒ"]),
            hai(1),
            word(2, "没", &["méi"]),
            hai(3),
            word(4, "我", &["wǒ"]),
            word(5, "钱", &["qián"]),
            stop,
        ])
    }

    #[test]
    fn says_what_the_mac_says() {
        let (learn_system, reverse_system) = (swift("learnInstructions"), swift("reverseInstructions"));
        let (corrections, choices, note) =
            (swift("correctionsInstructions"), swift("choiceInstructions"), swift("noteInstructions"));
        let (readings_system, numbered) = (swift("readingsInstructions"), swift("passagesInstructions"));
        let text = repeated();
        let system = |mode| learn(&text.source, &text, "", &[], mode, None).system;
        assert_eq!(system(Readings::Off), learn_system.clone() + &swift("translateSystem"));
        assert_eq!(system(Readings::Free), format!("{learn_system}{}\n\n{corrections}", swift("learnSystem")));
        assert_eq!(system(Readings::Choose), format!("{learn_system}{}\n\n{choices}", swift("chooseSystem")));
        let system = |mode| readings(&text, "", mode).unwrap().system;
        assert_eq!(system(Readings::Free), format!("{readings_system}{}\n\n{corrections}", swift("readingCorrectionsSystem")));
        assert_eq!(system(Readings::Choose), format!("{readings_system}{}\n\n{choices}", swift("readingChoiceSystem")));
        assert_eq!(explain("", "", "", &[], &[]).system, swift("explainSystem"));
        assert_eq!(transcribe().system, swift("transcribeSystem"));

        let one = "Reply with one JSON object and nothing else:";
        assert_eq!(
            reverse("", "", &[], None).system,
            format!("{reverse_system} {one} {{\"chinese\": string, \"note\": string}}. {note}")
        );
        let passage = [Passage { id: 1, text: "好".into(), leading: String::new() }];
        let system = |corrects| learn_passages(&passage, 2, &text, "", &[], corrects, None).system;
        assert_eq!(system(false), format!("{learn_system}{numbered}{one} {{\"passages\": {{\"p02\": string, ...}}}}"));
        assert_eq!(
            system(true),
            format!(
                "{learn_system}{numbered}{one}\n{{\"passages\": {{\"p02\": string, ...}}, \"readingCorrections\": [{{\"word\": string, \"pinyin\": string}}]}}\n\n{corrections}"
            )
        );
        assert_eq!(
            reverse_passages(&passage, 2, "", &[], None).system,
            format!("{reverse_system} {numbered}{one} {{\"chinese\": {{\"p02\": string, ...}}, \"note\": string}}. {note}")
        );
    }

    #[test]
    fn gives_the_text_with_what_steers_it() {
        let mut text = repeated();
        text.segments[5].add_on_glosses = vec![AddOnGloss { source: "Tech".into(), text: "cash".into() }];
        let term = Term { chinese: "没".into(), english: "not".into(), note: "n".into() };
        let prompt = learn(&text.source, &text, "I am a beginner", &[term], Readings::Free, Some(" 你好。\n"));
        assert_eq!(
            prompt.user,
            "About me:\nI am a beginner\n\nMy Terms (always translate these this way):\n- 没 → not (n)\n\n\
             Glossary (specialist meanings; use them where they fit):\n- 钱 → cash\n\n\
             Preceding text (for context only; don't translate it):\n你好。\n\n\
             Text:\n我还没还我钱。\n\n\
             Dictionary pinyin:\n我 [wǒ]\n还#1 [hái] in 我还没\n没 [méi]\n还#3 [hái] in 没还我\n钱 [qián]"
        );
        assert_eq!(prompt.expected_length, 208);
        // A Term replaces what a dictionary says.
        let money = Term { chinese: "钱".into(), english: "dough".into(), note: String::new() };
        assert!(!learn(&text.source, &text, "", &[money], Readings::Off, None).user.contains("Glossary"));
        // A part isn't asked about words it may not contain.
        assert!(!learn("我还没", &text, "", &[], Readings::Free, None).user.contains('#'));
        let part = learn("我还没", &text, "", &[], Readings::Choose, None);
        assert_eq!(part.schema, Some(object(vec![("translation", string())])));
    }

    #[test]
    fn offers_the_dictionarys_readings_of_each_place() {
        let text = repeated();
        let prompt = learn(&text.source, &text, "", &[], Readings::Choose, None);
        assert!(prompt.user.ends_with("\n\nWords with more than one reading:\nw1 还: hái | huán\nw3 还: hái | huán"));
        let choice = json!({ "type": "string", "enum": ["hái", "huán"] });
        let choices = json!({
            "type": "object", "additionalProperties": false, "required": ["w1", "w3"], "properties": { "w1": choice, "w3": choice }
        });
        assert_eq!(
            prompt.schema.unwrap(),
            json!({
                "type": "object", "additionalProperties": false, "required": ["translation", "readings"],
                "properties": { "translation": { "type": "string" }, "readings": choices }
            })
        );
        let later = readings(&text, "He hasn't paid me.", Readings::Choose).unwrap();
        assert!(later.user.starts_with("English:\nHe hasn't paid me.\n\nChinese:\n我还没还我钱。\n\nWords with"));
        assert_eq!(later.schema.unwrap()["required"], json!(["readings"]));
        assert_eq!(readings(&text, "", Readings::Off), None);
        assert_eq!(readings(&analysis(vec![word(0, "我", &["wǒ"])]), "", Readings::Free), None);
    }

    #[test]
    fn marks_passages_in_order() {
        let passage = |id| Passage { id, text: format!("第{id}"), leading: String::new() };
        let keys: Vec<String> = (0..120).map(|id| key(&passage(id), 120)).collect();
        assert!(keys.is_sorted() && keys[0] == "p001" && keys[119] == "p120");
        assert_eq!(key(&passage(0), 9), "p01");
        let prompt = reverse_passages(&[passage(2), passage(4)], 9, "", &[], Some("before"));
        assert!(prompt.user.ends_with("before\n\nEnglish:\n[p03] 第2\n\n[p05] 第4"));
        assert_eq!(prompt.schema.unwrap()["properties"]["chinese"]["required"], json!(["p03", "p05"]));
    }

    #[test]
    fn trims_context_at_a_line() {
        assert_eq!(trimmed("one\ntwo", 7), "one\ntwo");
        assert_eq!(trimmed("one\ntwo three", 6), "one …");
        assert_eq!(trimmed("一二三四", 2), "一二 …");
    }
}
