//! Reads what a Backend replied, allowing for what small local models get wrong.

use std::collections::HashMap;
use std::fmt;

use serde::de::{DeserializeOwned, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use unicode_normalization::UnicodeNormalization;

use crate::prompts::passages_key;
use crate::request::{Direction, Request};
use crate::text::{graphemes, trim_spaces};

/// A reply that can't be read, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadReply(pub String);

impl fmt::Display for BadReply {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Couldn't read the AI's answer: {}", self.0)
    }
}

impl std::error::Error for BadReply {}

/// The reply to a Learn Lookup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LearnReply {
    pub translation: String,
    #[serde(flatten)]
    pub readings: ReadingsReply,
}

/// How words read in context. Local models sometimes drop these or get their form wrong, which is taken
/// as "keep the dictionary's".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReadingsReply {
    /// `ReadingMode::Choose`: the reading chosen for each word that has more than one, by
    /// `ReadingChoice::key`.
    #[serde(rename = "readings", deserialize_with = "or_default")]
    pub chosen: HashMap<String, String>,
    /// `ReadingMode::Free`: words whose dictionary reading is wrong here, with the right one.
    #[serde(rename = "readingCorrections", deserialize_with = "corrections")]
    pub corrections: Vec<ReadingCorrection>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadingCorrection {
    /// As the prompt listed it: "还" for every 还, or "还#3" for the one whose Segment id is 3.
    pub word: String,
    pub pinyin: String,
}

impl ReadingCorrection {
    /// The word without its label, and the Segment id the label names.
    pub fn target(&self) -> (&str, Option<i64>) {
        let word = trim_spaces(&self.word);
        match word.rsplit_once('#').map(|(word, id)| (word, id.parse())) {
            Some((word, Ok(id))) => (word, Some(id)),
            _ => (word, None),
        }
    }
}

/// The reply to a Reverse Lookup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReverseReply {
    pub chinese: String,
    /// Register or usage remarks, possibly empty.
    #[serde(default, deserialize_with = "or_default")]
    pub note: String,
}

/// The reply for some of a long text's Passages.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PassagesReply {
    /// By `prompts::passage_key`.
    pub texts: HashMap<String, String>,
    pub corrections: Vec<ReadingCorrection>,
    pub note: String,
}

fn or_default<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(deserializer: D) -> Result<T, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(deserializer)?).unwrap_or_default())
}

/// Each must be an object: serde would also take `["还", "huán"]` for one, which the Mac doesn't.
fn corrections<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<ReadingCorrection>, D::Error> {
    let given = Value::deserialize(deserializer)?;
    let is_list = given.as_array().is_some_and(|given| given.iter().all(Value::is_object));
    Ok(if is_list { serde_json::from_value(given).unwrap_or_default() } else { vec![] })
}

/// JSON in which the first of two properties with one name counts, as in the preview shown while the
/// reply comes in. serde would refuse the reply, or take the last.
struct FirstWins(Value);

impl<'de> Deserialize<'de> for FirstWins {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct AnyValue;
        impl<'de> Visitor<'de> for AnyValue {
            type Value = Value;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("JSON")
            }
            fn visit_unit<E>(self) -> Result<Value, E> {
                Ok(Value::Null)
            }
            fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_str<E>(self, value: &str) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut given: A) -> Result<Value, A::Error> {
                let mut list = vec![];
                while let Some(FirstWins(value)) = given.next_element()? {
                    list.push(value);
                }
                Ok(list.into())
            }
            fn visit_map<A: MapAccess<'de>>(self, mut given: A) -> Result<Value, A::Error> {
                let mut object = Map::new();
                while let Some((key, FirstWins(value))) = given.next_entry::<String, _>()? {
                    object.entry(key).or_insert(value);
                }
                Ok(object.into())
            }
        }
        deserializer.deserialize_any(AnyValue).map(Self)
    }
}

pub fn learn(reply: &str) -> Result<LearnReply, BadReply> {
    decode(reply)
}

pub fn reverse(reply: &str) -> Result<ReverseReply, BadReply> {
    decode(reply)
}

/// The reply to `prompts::readings`.
pub fn readings(reply: &str) -> Result<ReadingsReply, BadReply> {
    decode(reply)
}

pub fn passages(reply: &str, direction: Direction) -> Result<PassagesReply, BadReply> {
    let object: Value = decode(reply)?;
    let Some(passages) = object[passages_key(direction)].as_object() else {
        return Err(BadReply(format!("no passages in reply: {}", start(reply))));
    };
    Ok(PassagesReply {
        texts: passages.iter().filter_map(|(key, text)| Some((key.clone(), text.as_str()?.to_owned()))).collect(),
        corrections: readings(reply).unwrap_or_default().corrections,
        note: object["note"].as_str().unwrap_or_default().to_owned(),
    })
}

/// Whether a reply has the readings `request` asked for, each one of its options. One without them is
/// still used, with the dictionary's, but isn't worth showing again. A Translation that leaves out the
/// list of corrections has none to make.
pub fn answers_readings(reply: &str, request: &Request) -> bool {
    let Some(asked) = request.schema.as_ref().and_then(|schema| schema["properties"].as_object()) else { return true };
    let object: Value = decode(reply).unwrap_or_default();
    if let Some(choices) = asked.get("readings") {
        // Anything in it that isn't text makes `ReadingsReply` drop all of it.
        let Some(given) = object["readings"].as_object().filter(|given| given.values().all(Value::is_string)) else {
            return false;
        };
        return choices["required"].as_array().into_iter().flatten().filter_map(Value::as_str).all(|key| {
            let options = choices["properties"][key]["enum"].as_array();
            let Some((reading, options)) = given.get(key).and_then(Value::as_str).zip(options) else { return false };
            options.iter().filter_map(Value::as_str).any(|option| is_same_reading(option, reading))
        });
    }
    if !asked.contains_key("readingCorrections") {
        return true;
    }
    let is_filled = |value: &Value| value.as_str().is_some_and(|text| !text.trim().is_empty());
    match &object["readingCorrections"] {
        Value::Null => asked.len() > 1,
        Value::Array(given) => given.iter().all(|one| is_filled(&one["word"]) && is_filled(&one["pinyin"])),
        _ => false,
    }
}

/// Tone marks matter (dé, děi, de), spacing and case don't.
pub fn is_same_reading(a: &str, b: &str) -> bool {
    let plain = |text: &str| text.nfc().flat_map(char::to_lowercase).filter(|c| !c.is_whitespace()).collect::<String>();
    plain(a) == plain(b)
}

fn decode<T: DeserializeOwned>(reply: &str) -> Result<T, BadReply> {
    let text = visible_text(reply);
    let object = text.find('{').zip(text.rfind('}')).filter(|(start, end)| start < end);
    let Some((first, last)) = object else {
        return Err(BadReply(format!("no JSON object in reply: {}", start(&text))));
    };
    serde_json::from_str(&text[first..=last])
        .and_then(|FirstWins(object)| serde_json::from_value(object))
        .map_err(|error| BadReply(format!("{error} — {}", start(&text))))
}

fn start(text: &str) -> String {
    graphemes(text).into_iter().take(200).collect()
}

/// Removes the `<think>…</think>` reasoning some local models write, including an unfinished one.
pub fn visible_text(reply: &str) -> String {
    let (mut text, mut rest) = (String::new(), reply);
    while let Some((before, thought)) = rest.split_once("<think>") {
        text += before;
        rest = thought.split_once("</think>").map_or("", |(_, after)| after);
    }
    text += rest;
    text.trim().to_owned()
}

/// An Explanation without the ```markdown fence models sometimes wrap it in, which would show it as
/// code. Only a fence opening the Explanation, or one of its parts, is a wrapper; code blocks within it
/// stay. The closing fence may not have arrived yet while the reply streams in.
pub fn unfenced(text: &str) -> String {
    let mut lines: Vec<&str> = vec![];
    // Whether a part starts after the lines kept so far, leaving out blank ones.
    let (mut is_wrapped, mut opens_part) = (false, true);
    for line in text.split('\n') {
        let fence = line.trim().to_lowercase();
        if !is_wrapped && opens_part && ["```", "```markdown", "```md"].contains(&fence.as_str()) {
            is_wrapped = true;
        } else if is_wrapped && fence == "```" {
            is_wrapped = false;
        } else {
            lines.push(line);
            if !fence.is_empty() {
                opens_part = line.trim() == "---" || line.trim().starts_with("**Part ");
            }
        }
    }
    lines.join("\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn finds_the_place_a_correction_names() {
        let target = |word: &str| {
            let correction = ReadingCorrection { word: word.into(), pinyin: String::new() };
            let (word, id) = correction.target();
            (word.to_owned(), id)
        };
        assert_eq!(target(" 还#3 "), ("还".into(), Some(3)));
        assert_eq!(target("还"), ("还".into(), None));
        assert_eq!(target("C#"), ("C#".into(), None));
    }

    #[test]
    fn knows_whether_the_readings_were_answered() {
        let asking = |properties: Value| Request { schema: Some(json!({ "properties": properties })), ..Request::new("", "") };
        let choose = asking(json!({"translation": {}, "readings": {
            "required": ["w1"], "properties": {"w1": {"enum": ["hái", "huán"]}}
        }}));
        assert!(answers_readings(r#"{"translation": "", "readings": {"w1": "Huán "}}"#, &choose));
        for reply in [r#"{"readings": {"w1": "hai"}}"#, r#"{"readings": {}}"#, r#"{"readings": {"w1": "hái", "w2": 3}}"#, "no"] {
            assert!(!answers_readings(reply, &choose), "{reply}");
        }

        let free = asking(json!({"translation": {}, "readingCorrections": {}}));
        assert!(answers_readings(r#"{"translation": ""}"#, &free));
        assert!(answers_readings(r#"{"readingCorrections": [{"word": "还", "pinyin": "huán"}]}"#, &free));
        assert!(!answers_readings(r#"{"readingCorrections": [{"word": "还", "pinyin": " "}]}"#, &free));
        assert!(!answers_readings(r#"{"readingCorrections": "none"}"#, &free));
        // Asked for nothing but the corrections, a reply without them is no answer.
        assert!(!answers_readings("{}", &asking(json!({"readingCorrections": {}}))));
        assert!(answers_readings("anything", &Request::new("", "")));
    }

    #[test]
    fn the_first_of_two_properties_with_one_name_counts() {
        let reply = r#"{"translation": "OK", "translation": "Not OK", "readings": {"w1": "hái", "w1": "huán"}, "readings": {}}"#;
        let read = learn(reply).unwrap();
        assert_eq!(read.translation, "OK");
        assert_eq!(read.readings.chosen, HashMap::from([("w1".to_owned(), "hái".to_owned())]));
        assert_eq!(crate::partial_json::string_value("translation", reply).unwrap(), "OK", "the preview agrees");
        let twice = r#"{"passages": {"p01": "One.", "p01": "Two."}}"#;
        assert_eq!(passages(twice, Direction::Learn).unwrap().texts["p01"], "One.");
    }

    #[test]
    fn a_correction_out_of_shape_drops_them_all_but_not_the_translation() {
        for list in [r#"[["还", "huán"]]"#, r#"[{"word": "还", "pinyin": "huán"}, ["行", "háng"]]"#, r#"[{"word": "还"}]"#, "3"]
        {
            let read = learn(&format!(r#"{{"translation": "still", "readingCorrections": {list}}}"#)).unwrap();
            assert_eq!((read.translation.as_str(), read.readings.corrections.len()), ("still", 0), "{list}");
        }
    }

    #[test]
    fn removes_reasoning_and_wrappers() {
        assert_eq!(visible_text("<think>a</think> One <think>b</think>two <think>unfinished"), "One two");
        let wrapped = "```markdown\n**Part 1**\n\n```md\ntext\n```\ncode:\n```\nkept\n```";
        assert_eq!(unfenced(wrapped), "**Part 1**\n\n```md\ntext\ncode:\n```\nkept\n```");
    }

    #[test]
    fn reads_passages() {
        let reply = r#"{"passages": {"p01": "One.", "p02": 2}, "readingCorrections": [{"word": "还#3", "pinyin": "huán"}]}"#;
        let read = passages(reply, Direction::Learn).unwrap();
        assert_eq!(read.texts, HashMap::from([("p01".to_owned(), "One.".to_owned())]));
        assert_eq!(read.corrections.len(), 1);
        assert!(passages(reply, Direction::Reverse).is_err());
    }
}
