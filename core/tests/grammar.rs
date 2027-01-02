//! The patterns in `data/grammar.txt`. Needs Data/, which scripts/fetch-data.sh fills.

use std::fs;
use std::path::Path;

use kandong_core::analyzer::OfflineAnalyzer;
use kandong_core::cedict::CeDict;
use kandong_core::grammar::{self, Found};
use kandong_core::hsk::HskTable;
use kandong_core::segmenter::JiebaSegmenter;

fn analyzer() -> Option<OfflineAnalyzer> {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../Data");
    let (Ok(dict), Ok(hsk)) = (fs::read_to_string(data.join("cedict_ts.u8")), fs::read_to_string(data.join("hsk.tsv"))) else {
        assert!(std::env::var_os("CI").is_none(), "Data/ is missing");
        eprintln!("skipped: Data/ is missing");
        return None;
    };
    Some(OfflineAnalyzer::new(CeDict::parse(&dict, &[]), HskTable::parse(&hsk), Box::new(JiebaSegmenter::new())))
}

fn names(found: &[Found]) -> Vec<&str> {
    found.iter().map(|found| found.pattern.name).collect()
}

#[test]
fn finds_each_pattern_in_its_example() {
    let Some(analyzer) = analyzer() else { return };
    let mut wrong = vec![];
    for pattern in grammar::patterns() {
        let analysis = analyzer.analyze(pattern.example);
        let found = grammar::find(&analysis);
        match found.iter().find(|found| found.pattern.name == pattern.name) {
            Some(found) if found.why.contains(['{', '}']) || found.why.contains("“”") => wrong.push(found.why.clone()),
            Some(_) if !pattern.example_meaning.is_empty() => {}
            _ => {
                let words: Vec<_> = analysis.segments.iter().map(|s| format!("{}({})", s.text, s.pinyin())).collect();
                wrong.push(format!("{}: {} has {:?}", pattern.name, words.join(" "), names(&found)));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn finds_only_what_is_there() {
    let Some(analyzer) = analyzer() else { return };
    for (text, expected) in [
        ("上次的钱我还没还你", &["还没"][..]),
        ("他不小心摔倒了", &["…了"]),
        ("他说的话很对", &[]),
        ("这把刀很好用", &[]),
        ("你了解他吗？", &[]),
        ("这条被子很厚。", &[]),
        ("今天有比赛。", &[]),
        ("照片上的人是谁？", &[]),
        ("他在看书", &["正在"]),
        ("太贵了", &["太…了"]),
        ("如果下雨，我就不去。", &["如果…就"]),
        ("他很有才能。", &[]),
        ("我有一个弟弟。", &[]),
    ] {
        assert_eq!(names(&grammar::find(&analyzer.analyze(text))), expected, "{text}");
    }
}

#[test]
fn says_why_with_the_texts_own_words() {
    let Some(analyzer) = analyzer() else { return };
    // The first has no full stop, so only its Passage says where it ends.
    let text = format!("新能源汽车卖得很好\n\n雖然價格便宜，但是利潤很低，充電也慢。\n\n{}", "北京很大。".repeat(40));
    let split = kandong_core::passages::split(&text);
    assert!(split.len() > 2);
    for analysis in [analyzer.analyze(&text), analyzer.analyze_passages(&split, &text)] {
        let found = grammar::find(&analysis);
        assert_eq!(names(&found), ["verb + 得", "虽然…但是"]);
        let said = |at: std::ops::Range<usize>| analysis.segments[at].iter().map(|s| s.original.as_str()).collect::<String>();
        assert_eq!(said(found[1].place.clone()), "雖然價格便宜，但是利潤很低");
        assert_eq!(found[1].words.iter().map(|at| said(*at..at + 1)).collect::<Vec<_>>(), ["雖然", "但是"]);
        assert!(found[0].why.contains("links “卖” to"), "{}", found[0].why);
    }
}

/// Shows what is found in real sentences, or in those of the file `KANDONG_TEXT`:
/// `cargo test -p kandong-core --test grammar -- --ignored --nocapture`
#[test]
#[ignore = "for reading"]
fn shows_what_is_found() {
    let Some(analyzer) = analyzer() else { return };
    let sentences = include_str!("../../fixtures/readings-sentences.txt").to_owned();
    let sentences = std::env::var_os("KANDONG_TEXT").map_or(sentences, |file| fs::read_to_string(file).unwrap());
    for line in sentences.lines().filter(|line| !line.starts_with('#')) {
        // [字|zì] is 字.
        let text: String = line
            .split('[')
            .map(|part| {
                part.split_once('|')
                    .map_or(part.to_owned(), |(c, rest)| c.to_owned() + rest.split_once(']').map_or("", |(_, rest)| rest))
            })
            .collect();
        let analysis = analyzer.analyze(&text);
        println!("{text}");
        for found in grammar::find(&analysis) {
            let words: Vec<_> = found.words.iter().map(|at| analysis.segments[*at].text.as_str()).collect();
            println!("    {} [{}] {}", found.pattern.name, words.join(" "), found.why);
        }
    }
}
