//! Matches what KandongKit does, as recorded in `fixtures/logic.json`.

use kandong_core::analysis::{Kind, Segment};
use kandong_core::reading::{Face, Layout, Measure, Style};
use kandong_core::{chunker, passages};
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
