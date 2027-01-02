//! Scores the offline Reading against the marked sentences, beside what the Mac gave for them.
//!
//! `cargo run --release --example score [held] [differences]`. "held" scores the sentences kept for the final
//! check; "differences" also lists unmarked characters the Mac reads otherwise.

use std::collections::BTreeMap;
use std::time::Instant;
use std::{env, fs};

use kandong_core::analysis::OfflineAnalysis;
use kandong_core::analyzer::OfflineAnalyzer;
use kandong_core::cedict::CeDict;
use kandong_core::hsk::HskTable;
use kandong_core::segmenter::JiebaSegmenter;

/// The text without its marks, and each marked character's place and reading.
fn unmark(line: &str) -> (String, Vec<(usize, String)>) {
    let (mut text, mut marks) = (String::new(), vec![]);
    let mut rest = line;
    while let Some((before, after)) = rest.split_once('[') {
        let (mark, after) = after.split_once(']').expect("a closed mark");
        let (c, reading) = mark.split_once('|').expect("a reading");
        text += before;
        marks.push((text.chars().count(), reading.to_owned()));
        text += c;
        rest = after;
    }
    (text + rest, marks)
}

/// How each character reads, and the words, from (text, pinyin) pairs.
fn readings<'a>(words: impl Iterator<Item = (&'a str, Option<String>)>) -> (Vec<String>, String) {
    let (mut each, mut split) = (vec![], vec![]);
    for (text, pinyin) in words {
        let count = text.chars().count();
        let syllables: Vec<&str> = pinyin.as_deref().unwrap_or("").split(' ').collect();
        each.extend((0..count).map(|i| if syllables.len() == count { syllables[i].to_lowercase() } else { "?".into() }));
        split.push(text);
    }
    (each, split.join("|"))
}

fn ours(analysis: &OfflineAnalysis) -> (Vec<String>, String) {
    readings(analysis.segments.iter().map(|s| (s.text.as_str(), s.is_word().then(|| s.pinyin()))))
}

fn main() {
    let held = env::args().any(|a| a == "held");
    let read = |path: &str| fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let start = Instant::now();
    let dict = CeDict::parse(&read("Data/cedict_ts.u8"), &[]);
    let hsk = HskTable::parse(&read("Data/hsk.tsv"));
    println!("loaded in {:?}", start.elapsed());
    let analyzer = OfflineAnalyzer::new(dict, hsk, Box::new(JiebaSegmenter::new()));

    let golden: serde_json::Value = serde_json::from_str(&read("fixtures/readings.json")).unwrap();
    let mac: BTreeMap<&str, (Vec<String>, String)> = golden["sentences"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let words = s["words"].as_array().unwrap().iter();
            let words = words.map(|w| (w["text"].as_str().unwrap(), w["pinyin"].as_str().map(str::to_owned)));
            (s["text"].as_str().unwrap(), readings(words))
        })
        .collect();

    let mut section = String::new();
    let mut totals: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    let (mut same_split, mut sentences) = (0, 0);
    for line in read("fixtures/readings-sentences.txt").lines() {
        if let Some(name) = line.strip_prefix("## ") {
            section = name.to_owned();
        }
        if line.starts_with('#') || line.is_empty() || (section == "held") != held {
            continue;
        }
        let (text, marks) = unmark(line);
        let (we, our_split) = ours(&analyzer.analyze(&text));
        let (they, their_split) = &mac[text.as_str()];
        sentences += 1;
        if our_split == *their_split {
            same_split += 1;
        } else {
            println!("split  {our_split}   Mac {their_split}");
        }
        if env::args().any(|a| a == "differences") {
            for (at, c) in text.chars().enumerate().filter(|(at, _)| we[*at] != they[*at] && !marks.iter().any(|m| m.0 == *at)) {
                println!("DIFFERS  {c} {}, Mac {}  {text}", we[at], they[at]);
            }
        }
        let total = totals.entry(section.clone()).or_default();
        for (at, expected) in marks {
            total.0 += 1;
            total.1 += usize::from(we[at] == expected);
            total.2 += usize::from(they[at] == expected);
            if we[at] != expected {
                println!("WRONG  {line}  character {at} is {expected}: {}, Mac {}", we[at], they[at]);
            }
        }
    }
    for (name, (all, we, they)) in totals {
        println!("{name}: {we} of {all} right, Mac {they}");
    }
    println!("split the same: {same_split} of {sentences}");

    let long: String =
        "新能源汽车今年的销量又创下了新的纪录，根据行业协会上周公布的数据，你还得等两天。".chars().cycle().take(5000).collect();
    let start = Instant::now();
    for _ in 0..10 {
        std::hint::black_box(analyzer.analyze(&long));
    }
    println!("5,000 characters: {:?}", start.elapsed() / 10);
}
