//! Scores the offline Reading on a published set of marked sentences (kakaobrain/g2pM's CPP).
//!
//! `cargo run --release --example cpp <file.sent> <file.lb> [the Mac's readings.json]`

use std::collections::HashMap;
use std::{env, fs};

use kandong_core::analyzer::OfflineAnalyzer;
use kandong_core::cedict::CeDict;
use kandong_core::hsk::HskTable;
use kandong_core::pinyin::Syllable;
use kandong_core::segmenter::JiebaSegmenter;

/// How each character reads, in words as `GoldenTests.swift` writes them.
fn by_character(words: &[serde_json::Value]) -> Vec<String> {
    let mut each = vec![];
    for word in words {
        let count = word["text"].as_str().unwrap().chars().count();
        let pinyin = word["pinyin"].as_str().unwrap_or("").to_lowercase();
        let syllables: Vec<&str> = pinyin.split(' ').collect();
        each.extend((0..count).map(|i| if syllables.len() == count { syllables[i].to_owned() } else { "?".into() }));
    }
    each
}

fn main() {
    let read = |path: &str| fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let args: Vec<String> = env::args().collect();
    let analyzer = OfflineAnalyzer::new(
        CeDict::parse(&read("Data/cedict_ts.u8"), &[]),
        HskTable::parse(&read("Data/hsk.tsv")),
        Box::new(JiebaSegmenter::new()),
    );
    let mac: HashMap<String, Vec<String>> = args.get(3).map_or_else(HashMap::new, |path| {
        let readings: serde_json::Value = serde_json::from_str(&read(path)).unwrap();
        let sentences = readings["sentences"].as_array().unwrap().iter();
        sentences.map(|s| (s["text"].as_str().unwrap().to_owned(), by_character(s["words"].as_array().unwrap()))).collect()
    });
    let (mut right, mut all, mut mac_right, mut only_mac, mut only_ours) = (0, 0, 0, 0, 0);
    let mut wrong: HashMap<(String, String, String), Vec<String>> = HashMap::new();
    for (line, label) in read(&args[1]).lines().zip(read(&args[2]).lines()) {
        let expected = Syllable::numbered(label.trim()).text;
        let mut parts = line.split('▁');
        let (before, c, after) = (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap());
        let at = before.chars().count();
        let analysis = analyzer.analyze(&format!("{before}{c}{after}"));
        let mac_is_right = mac.get(&analysis.source).is_some_and(|m| m[at] == expected);
        mac_right += i32::from(mac_is_right);
        let mut start = 0;
        for s in &analysis.segments {
            let count = s.text.chars().count();
            if at < start + count {
                let ours = if s.is_aligned() { s.syllables[at - start].text.to_lowercase() } else { "?".into() };
                all += 1;
                only_mac += i32::from(mac_is_right && ours != expected);
                only_ours += i32::from(!mac_is_right && ours == expected);
                if ours == expected {
                    right += 1;
                } else {
                    let tail: String = before.chars().skip(at.saturating_sub(7)).collect();
                    let head: String = after.chars().take(7).collect();
                    wrong.entry((c.to_owned(), expected.clone(), ours)).or_default().push(format!("{tail}[{}]{head}", s.text));
                }
                break;
            }
            start += count;
        }
    }
    let mut wrong: Vec<_> = wrong.into_iter().collect();
    wrong.sort_by_key(|(_, examples)| std::cmp::Reverse(examples.len()));
    for ((c, expected, ours), examples) in wrong.iter().take(45) {
        println!("{c} is {expected}, not {ours}: {}  {}", examples.len(), examples[..examples.len().min(3)].join(" / "));
    }
    println!("{right} of {all} right ({:.2}%)", 100.0 * f64::from(right) / f64::from(all));
    if !mac.is_empty() {
        println!(
            "Mac: {mac_right} ({:.2}%); only the Mac right {only_mac}, only we are {only_ours}",
            100.0 * f64::from(mac_right) / f64::from(all)
        );
    }
}
