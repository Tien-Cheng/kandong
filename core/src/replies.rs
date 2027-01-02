//! Reads what Backends answer, and judges whether it is any good.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

use crate::prompts::{Direction, passages_key};
use crate::text::{has_han, is_han};

/// A reading the Backend says is wrong, with the right one.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Correction {
    /// As the prompt listed it: "还" for every 还, or "还#3" for the one whose Segment id is 3.
    pub word: String,
    pub pinyin: String,
}

impl Correction {
    /// The word without its label, and the Segment id the label names.
    pub fn target(&self) -> (&str, Option<i64>) {
        let text = self.word.trim();
        let labelled = text.rsplit_once('#').and_then(|(word, id)| Some((word, Some(id.parse().ok()?))));
        labelled.unwrap_or((text, None))
    }
}

/// A reply to one of the `prompts`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    /// The English; for Reverse, the Chinese. Empty if only readings or Passages were asked for.
    pub translation: String,
    /// A long text's, by `prompts::key`.
    pub passages: BTreeMap<String, String>,
    /// Reverse: a remark on register or usage, or empty.
    pub note: String,
    /// The reading chosen for each word, by `Choice::key`.
    pub readings: BTreeMap<String, String>,
    pub corrections: Vec<Correction>,
}

/// A reply to `prompts::learn` or `prompts::reverse`.
pub fn parse(reply: &str, direction: Direction) -> Result<Reply, String> {
    let object = object(reply)?;
    let field = if direction == Direction::Learn { "translation" } else { "chinese" };
    let translation = object[field].as_str().ok_or_else(|| format!("no {field} in reply: {}", start(reply)))?;
    Ok(Reply { translation: translation.to_owned(), ..extras(&object) })
}

/// A reply to `prompts::learn_passages` or `prompts::reverse_passages`.
pub fn parse_passages(reply: &str, direction: Direction) -> Result<Reply, String> {
    let object = object(reply)?;
    let passages =
        object[passages_key(direction)].as_object().ok_or_else(|| format!("no passages in reply: {}", start(reply)))?;
    let passages = passages.iter().filter_map(|(key, text)| Some((key.clone(), text.as_str()?.to_owned()))).collect();
    Ok(Reply { passages, ..extras(&object) })
}

/// A reply to `prompts::readings`.
pub fn parse_readings(reply: &str) -> Result<Reply, String> {
    Ok(extras(&object(reply)?))
}

/// Local models sometimes drop these, or get them wrong: then the dictionary's readings stand.
fn extras(object: &Value) -> Reply {
    fn read<T: DeserializeOwned + Default>(value: &Value) -> T {
        T::deserialize(value).unwrap_or_default()
    }
    Reply {
        note: read(&object["note"]),
        readings: read(&object["readings"]),
        corrections: read(&object["readingCorrections"]),
        ..Default::default()
    }
}

/// The JSON object in a reply, which may have other text around it.
fn object(reply: &str) -> Result<Value, String> {
    let text = visible(reply);
    let json = text.find('{').zip(text.rfind('}')).and_then(|(start, end)| text.get(start..=end));
    let json = json.ok_or_else(|| format!("no JSON object in reply: {}", start(&text)))?;
    serde_json::from_str(json).map_err(|error| format!("{error} — {}", start(&text)))
}

fn start(text: &str) -> String {
    text.chars().take(200).collect()
}

/// The reply without the `<think>…</think>` some local models emit, finished or not.
pub fn visible(reply: &str) -> String {
    let mut text = reply.to_owned();
    while let Some(open) = text.find("<think>") {
        let end = text[open..].find("</think>").map_or(text.len(), |at| open + at + "</think>".len());
        text.replace_range(open..end, "");
    }
    text.trim().to_owned()
}

/// An Explanation without the ```markdown fence models sometimes wrap it in, which would show it as
/// code. Code blocks within it stay. The closing fence may not have arrived yet.
pub fn unfenced(text: &str) -> String {
    let mut lines: Vec<&str> = vec![];
    let mut is_wrapped = false;
    for line in text.split('\n') {
        let fence = line.trim().to_lowercase();
        if !is_wrapped
            && lines.iter().all(|line| line.trim().is_empty())
            && ["```", "```markdown", "```md"].contains(&fence.as_str())
        {
            is_wrapped = true;
        } else if is_wrapped && fence == "```" {
            is_wrapped = false;
        } else {
            lines.push(line);
        }
    }
    lines.join("\n").trim().to_owned()
}

/// Whether a reply has the readings its `schema` asked for, each one of its options. One without them
/// is still used, with the dictionary's, but isn't worth showing again. A Translation that leaves out
/// the list of corrections has none to make.
pub fn answers_readings(reply: &str, schema: Option<&Value>) -> bool {
    let Some(asked) = schema.and_then(|schema| schema["properties"].as_object()) else { return true };
    let given = object(reply).unwrap_or_default();
    if let Some(choices) = asked.get("readings") {
        // Anything in it that isn't text makes `extras` drop all of it.
        let Ok(given) = BTreeMap::<String, String>::deserialize(&given["readings"]) else { return false };
        let keys = choices["required"].as_array().into_iter().flatten().filter_map(Value::as_str);
        return keys.into_iter().all(|key| {
            let options = choices["properties"][key]["enum"].as_array().into_iter().flatten().filter_map(Value::as_str);
            given.get(key).is_some_and(|reading| options.into_iter().any(|option| is_same_reading(option, reading)))
        });
    }
    if !asked.contains_key("readingCorrections") {
        return true;
    }
    if given["readingCorrections"].is_null() {
        return asked.len() > 1;
    }
    Vec::<Correction>::deserialize(&given["readingCorrections"])
        .is_ok_and(|all| all.iter().all(|c| !c.word.trim().is_empty() && !c.pinyin.trim().is_empty()))
}

/// Tone marks matter (dé, děi, de), spacing and case don't.
pub fn is_same_reading(a: &str, b: &str) -> bool {
    let plain = |text: &str| text.nfc().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect::<String>();
    plain(a) == plain(b)
}

fn han(text: &str) -> usize {
    text.chars().filter(|c| is_han(*c)).count()
}

fn latin(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphabetic() && !is_han(*c)).count()
}

/// Whether a reply didn't really translate its source:
/// - it copied the Chinese, keeping at least half of the source's Chinese characters and adding little
///   English (a translation that quotes a sign or a name in Chinese adds plenty, so it passes);
/// - or it summarised or dropped part of it: English runs two to four letters per Chinese character, so
///   a reply with fewer than 0.6 can't be the whole text.
pub fn is_untranslated(english: &str, source: &str) -> bool {
    let chinese = han(source);
    let added = latin(english) as i64 - latin(source) as i64;
    let copied = han(english) * 2 >= chinese && added * 2 < chinese as i64;
    let cut_short = chinese >= 20 && added * 5 < chinese as i64 * 3;
    chinese >= 4 && (copied || cut_short)
}

/// Whether a Translation is worth showing again. Stricter than `is_untranslated`, which lets a few
/// characters copied back be shown: asking again may do better.
pub fn is_keepable(reply: &str, source: &str, direction: Direction) -> bool {
    if reply.trim().is_empty() {
        return false;
    }
    if direction == Direction::Learn {
        // With all the Chinese still there, only English added to it says it was translated.
        return han(source) == 0 || han(reply) < han(source) || latin(reply) > latin(source);
    }
    // Changing only the punctuation isn't translating it.
    let words = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    words(reply) != words(source) || !needs_translation(source, direction)
}

/// Whether text has anything to translate. For Reverse that is words beyond the URLs, @mentions,
/// #hashtags and numbers that are kept as they are.
pub fn needs_translation(text: &str, direction: Direction) -> bool {
    if direction == Direction::Learn {
        return has_han(text);
    }
    text.replace(is_han, " ").split_whitespace().any(|word| {
        let is_kept = word.starts_with(['@', '#']) || word.contains("://") || word.starts_with("www.");
        !is_kept && word.contains(char::is_alphabetic)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_json_wrapped_in_chatter() {
        let reply = "<think>{hmm}</think>Sure! ```json\n{\"translation\": \"Hi\", \"readingCorrections\": [{\"word\": \" 了#12\", \"pinyin\": \"liǎo\"}]}\n```";
        let reply = parse(reply, Direction::Learn).unwrap();
        assert_eq!(reply.translation, "Hi");
        assert_eq!(reply.corrections[0].target(), ("了", Some(12)));
        for (word, target) in [("还", ("还", None)), ("C#", ("C#", None)), ("还#x", ("还#x", None)), ("a#b#3", ("a#b", Some(3)))]
        {
            assert_eq!(Correction { word: word.into(), pinyin: String::new() }.target(), target);
        }
        for wrong in ["no idea", "{}", "} {", r#"{"translation": 3}"#, r#"{"translation": "cut"#] {
            assert!(parse(wrong, Direction::Learn).is_err(), "{wrong}");
        }
        // Readings that are wrong in form are dropped, not the Translation with them.
        let reply =
            parse(r#"{"translation": "Hi", "readings": {"w1": 2}, "readingCorrections": [{}]}"#, Direction::Learn).unwrap();
        assert!(reply.readings.is_empty() && reply.corrections.is_empty());
        let reply = parse_passages(r#"{"chinese": {"p01": "一", "p02": null}, "note": null}"#, Direction::Reverse).unwrap();
        assert_eq!((reply.passages.len(), reply.note.as_str()), (1, ""));
    }

    #[test]
    fn takes_off_a_fence_around_everything() {
        assert_eq!(unfenced("```markdown\n## A\n```\n"), "## A");
        assert_eq!(unfenced("```md\n## A"), "## A");
        assert_eq!(unfenced("A\n```\ncode\n```"), "A\n```\ncode\n```");
    }

    #[test]
    fn readings_must_be_there() {
        let choose = json!({ "properties": { "readings": {
            "required": ["w1"], "properties": { "w1": { "enum": ["hái", "huán"] } }
        } } });
        let chosen = |reply| answers_readings(reply, Some(&choose));
        assert!(chosen(r#"{"readings": {"w1": "hái"}}"#) && chosen(r#"{"readings": {"w1": "Hái "}}"#));
        let missing =
            ["{}", r#"{"readings": {}}"#, r#"{"readings": {"w1": "bogus"}}"#, r#"{"readings": {"w1": "hái", "w2": 2}}"#];
        assert!(missing.into_iter().all(|reply| !chosen(reply)));
        let free = json!({ "properties": { "readingCorrections": {} } });
        let free = |reply| answers_readings(reply, Some(&free));
        assert!(free(r#"{"readingCorrections": []}"#) && free(r#"{"readingCorrections": [{"word": "还", "pinyin": "hái"}]}"#));
        assert!(!free("{}") && !free(r#"{"readingCorrections": [{}]}"#));
        // Beside a Translation, leaving the list out means there is nothing to correct.
        let learn = json!({ "properties": { "translation": {}, "readingCorrections": {} } });
        assert!(answers_readings(r#"{"translation": "Hi"}"#, Some(&learn)));
        assert!(!answers_readings(r#"{"translation": "Hi", "readingCorrections": [{}]}"#, Some(&learn)));
        assert!(answers_readings("Notes", None));
    }

    #[test]
    fn spots_untranslated_replies() {
        let diary = "第80天，我和小王一起去香山爬山。";
        assert!(is_untranslated(diary, diary) && is_untranslated("第80天,我和小王一起去香山爬山.", diary));
        assert!(!is_untranslated("Day 80: I went hiking at Xiangshan (香山) with Xiao Wang.", diary));
        let sign = "牌子上写着“禁止停车请勿占用消防通道”";
        assert!(!is_untranslated("The sign says “禁止停车请勿占用消防通道” (no parking, keep the fire lane clear).", sign));
        let mixed = "今天的会议改到明天下午了. The agenda stays the same.";
        assert!(is_untranslated(mixed, mixed) && !is_untranslated("你好", "你好"));
        let long = "今天下午我们一起去图书馆看书。".repeat(3);
        assert!(is_untranslated("We read books.", &long));
        assert!(!is_untranslated(&"This afternoon we went to the library to read. ".repeat(3), &long));
    }

    #[test]
    fn copies_and_blanks_are_not_kept() {
        let learn = |reply, source| is_keepable(reply, source, Direction::Learn);
        let reverse = |reply, source| is_keepable(reply, source, Direction::Reverse);
        assert!(!learn("你好", "你好") && !learn(" 你好。", "你好") && !learn(" \n", "你好") && !learn("@amy 你好", "@amy 你好"));
        assert!(learn("Hello", "你好") && learn("10", "十") && learn("The sign says 你好", "你好") && learn("OK.", "OK."));
        assert!(!reverse("你好 friend", "你好 friend") && !reverse("你好 friend。", "你好 friend") && !reverse("", "Hello"));
        assert!(reverse("你好", "Hello") && reverse("123 @bob", "123 @bob"));
    }

    #[test]
    fn knows_what_needs_no_translation() {
        let reverse = |text| needs_translation(text, Direction::Reverse);
        assert!(!reverse("123 @bob #tag https://example.com www.a.com 你好") && reverse("See you @bob") && reverse("hello你好"));
        assert!(
            needs_translation("这个 feature", Direction::Learn) && !needs_translation("https://example.com", Direction::Learn)
        );
    }
}
