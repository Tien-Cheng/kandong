//! Matches what KandongKit does, as recorded in `fixtures/logic.json`.

use kandong_core::analysis::{Kind, OfflineAnalysis, Segment};
use kandong_core::cedict::CeDict;
use kandong_core::passages::Passage;
use kandong_core::prompts::Steering;
use kandong_core::reading::{Face, Layout, Measure, Style};
use kandong_core::request::ReadingMode;
use kandong_core::workspace::Term;
use kandong_core::{chunker, csv, partial_json, passages, prompts, replies};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn logic() -> Value {
    serde_json::from_str(include_str!("../../fixtures/logic.json")).unwrap()
}

fn cases<'a>(logic: &'a Value, name: &str) -> &'a Vec<Value> {
    let cases = logic[name].as_array().unwrap();
    assert!(!cases.is_empty());
    cases
}

#[test]
fn passages_match() {
    for case in cases(&logic(), "passages") {
        let text = case["text"].as_str().unwrap();
        assert_eq!(serde_json::to_value(passages::split(text)).unwrap(), case["passages"], "{text}");
    }
}

#[test]
fn chunks_match() {
    for case in cases(&logic(), "chunks") {
        let text = case["text"].as_str().unwrap();
        assert_eq!(json!(chunker::sentences(text)), case["sentences"], "sentences of {text}");
        assert_eq!(json!(chunker::clauses(text)), case["clauses"], "clauses of {text}");
        assert_eq!(json!(chunker::halves(text)), case["halves"], "halves of {text}");
    }
}

/// Every character is as wide as its size, as in `GoldenTests.swift`.
struct Fixed(Style);

impl Measure for Fixed {
    fn width(&self, text: &str, face: Face) -> f64 {
        let count = kandong_core::text::graphemes(text).len() as f64;
        match face {
            Face::Han => count * self.0.han_size,
            Face::Latin => count * self.0.latin_size() / 2.0,
            Face::Pinyin => count * self.0.pinyin_size / 2.0,
        }
    }

    fn ascent(&self, face: Face) -> f64 {
        match face {
            Face::Han => 24.0,
            Face::Latin => 23.0,
            Face::Pinyin => 11.0,
        }
    }

    fn descent(&self, face: Face) -> f64 {
        match face {
            Face::Han => 7.0,
            Face::Latin => 5.0,
            Face::Pinyin => 3.0,
        }
    }
}

fn assert_close(actual: f64, expected: &Value, what: &str) {
    let expected = expected.as_f64().unwrap();
    assert!((actual - expected).abs() < 1e-6, "{what}: {actual}, not {expected}");
}

#[test]
fn layouts_match() {
    for case in cases(&logic(), "layouts") {
        let segments: Vec<Segment> = serde_json::from_value(case["segments"].clone()).unwrap();
        assert!(segments.iter().any(|s| s.kind == Kind::PassThrough));
        let style = if case["style"] == "short" { Style::SHORT } else { Style::PASSAGE };
        let width = case["width"].as_f64().unwrap();
        let layout = Layout::new(&segments, width, style, &Fixed(style));
        let name = format!("{} at {width}", case["style"]);

        assert_close(layout.height, &case["height"], &format!("{name} height"));
        let baselines = case["baselines"].as_array().unwrap();
        assert_eq!(layout.rows.len(), baselines.len(), "{name} rows");
        for (row, expected) in layout.rows.iter().zip(baselines) {
            assert_close(row.baseline, expected, &format!("{name} baseline"));
        }
        let items = case["items"].as_array().unwrap();
        assert_eq!(layout.items.len(), items.len(), "{name} items");
        for (item, expected) in layout.items.iter().zip(items) {
            assert_eq!(item.segment.map(|i| segments[i].id), expected["word"].as_i64(), "{name}");
            let f = item.frame;
            for (value, expected) in [f.x, f.y, f.width, f.height].into_iter().zip(expected["frame"].as_array().unwrap()) {
                assert_close(value, expected, &format!("{name} frame"));
            }
            let runs = expected["runs"].as_array().unwrap();
            assert_eq!(item.runs.len(), runs.len(), "{name} runs");
            for (run, expected) in item.runs.iter().zip(runs) {
                assert_eq!(run.text, expected["text"].as_str().unwrap());
                assert_eq!(format!("{:?}", run.face).to_lowercase(), expected["face"].as_str().unwrap());
                assert_eq!(run.tone.map(u64::from), expected["tone"].as_u64());
                assert_close(run.x, &expected["x"], &format!("{name} {} x", run.text));
                assert_close(run.y, &expected["y"], &format!("{name} {} y", run.text));
                assert_close(run.width, &expected["width"], &format!("{name} {} width", run.text));
            }
        }
    }
}

fn from_golden<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap()
}

#[test]
fn requests_match() {
    use ReadingMode::{Choose, Free, Off};
    let logic = logic();
    let inputs = &logic["inputs"];
    let (analysis, long): (OfflineAnalysis, OfflineAnalysis) =
        (from_golden(&inputs["analysis"]), from_golden(&inputs["longAnalysis"]));
    let terms: Vec<Term> = from_golden(&inputs["terms"]);
    let [english, context, preceding, translation] =
        ["english", "context", "preceding", "translation"].map(|name| inputs[name].as_str().unwrap());
    let dict = CeDict::parse("", &[]);
    let (full, bare) = (Steering { context, terms: &terms, dict: &dict }, Steering { context: "", terms: &[], dict: &dict });
    let passages: Vec<Passage> = long.passages.iter().map(|part| part.passage.clone()).collect();
    let (text, before) = (&analysis.source, Some(preceding));

    for case in cases(&logic, "requests") {
        let name = case["name"].as_str().unwrap();
        let request = match name {
            "learn-off" => prompts::learn(text, &analysis, full, Off, before),
            "learn-choose" => prompts::learn(text, &analysis, full, Choose, before),
            "learn-free" => prompts::learn(text, &analysis, full, Free, before),
            "learn-bare-off" => prompts::learn(text, &analysis, bare, Off, None),
            "learn-bare-choose" => prompts::learn(text, &analysis, bare, Choose, None),
            "learn-bare-free" => prompts::learn(text, &analysis, bare, Free, None),
            "readings-choose" => prompts::readings(&analysis, english, Choose).unwrap(),
            "readings-free" => prompts::readings(&analysis, english, Free).unwrap(),
            "learn-passages-true" => prompts::learn_passages(&passages, 120, &long, full, true, before),
            "learn-passages-false" => prompts::learn_passages(&passages, 120, &long, full, false, before),
            "reverse" => prompts::reverse(english, full, None),
            "reverse-passages" => prompts::reverse_passages(&passages, 2, full, before),
            "explain" => prompts::explain(text, Some(translation), full, analysis.unique_words()),
            _ => panic!("{name} isn't tested"),
        };
        let expected = &case["request"];
        assert_eq!(request.system, expected["system"].as_str().unwrap(), "{name} system");
        assert_eq!(request.user, expected["user"].as_str().unwrap(), "{name} user");
        assert_eq!(request.schema.unwrap_or_default(), expected["schema"], "{name} schema");
        assert_eq!(json!(request.expected_reply_length), expected["expectedReplyLength"], "{name} length");
        assert_eq!(request.stream_field, expected["streamField"].as_str(), "{name} stream field");
    }
}

#[test]
fn replies_match() {
    for case in cases(&logic(), "replies") {
        let reply = case["reply"].as_str().unwrap();
        assert_eq!(json!(replies::learn(reply).ok()), case["learn"], "learn: {reply}");
        assert_eq!(json!(replies::reverse(reply).ok()), case["reverse"], "reverse: {reply}");
        assert_eq!(replies::visible_text(reply), case["visible"].as_str().unwrap());
        assert_eq!(replies::unfenced(reply), case["unfenced"].as_str().unwrap());
    }
}

#[test]
fn unfinished_json_matches() {
    for case in cases(&logic(), "partial") {
        let text = case["text"].as_str().unwrap();
        assert_eq!(partial_json::string_value("translation", text).as_deref(), case["translation"].as_str(), "{text}");
        let passages = partial_json::string_values("passages", text);
        let passages = passages.iter().map(|p| json!({"key": p.key, "value": p.value, "isComplete": p.is_complete}));
        assert_eq!(json!(passages.collect::<Vec<_>>()), case["passages"], "{text}");
    }
}

#[test]
fn csv_matches() {
    for case in cases(&logic(), "csv") {
        let rows = csv::parse(case["text"].as_str().unwrap());
        assert_eq!(json!(rows), case["rows"]);
        let (header, rows) = rows.split_first().map_or((&[][..], &[][..]), |(header, rows)| (&header[..], rows));
        assert_eq!(csv::write(header, rows), case["written"].as_str().unwrap());
    }
}
