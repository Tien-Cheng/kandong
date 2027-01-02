//! Scores the offline Reading on a published set of marked sentences (kakaobrain/g2pM's CPP).
//!
//! `cargo run --release --example cpp <file.sent> <file.lb>`

use std::collections::HashMap;
use std::{env, fs};

use kandong_core::analyzer::OfflineAnalyzer;
use kandong_core::cedict::CeDict;
use kandong_core::hsk::HskTable;
use kandong_core::pinyin::Syllable;
use kandong_core::segmenter::JiebaSegmenter;

fn main() {
    let read = |path: &str| fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let args: Vec<String> = env::args().collect();
    let analyzer = OfflineAnalyzer::new(
        CeDict::parse(&read("Data/cedict_ts.u8"), &[]),
        HskTable::parse(&read("Data/hsk.tsv")),
        Box::new(JiebaSegmenter::new()),
    );
    let (mut right, mut all) = (0, 0);
    let mut wrong: HashMap<(String, String, String), Vec<String>> = HashMap::new();
    for (line, label) in read(&args[1]).lines().zip(read(&args[2]).lines()) {
        let expected = Syllable::numbered(label.trim()).text;
        let mut parts = line.split('▁');
        let (before, c, after) = (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap());
        let at = before.chars().count();
        let analysis = analyzer.analyze(&format!("{before}{c}{after}"));
        let mut start = 0;
        for s in &analysis.segments {
            let count = s.text.chars().count();
            if at < start + count {
                let ours = if s.is_aligned() { s.syllables[at - start].text.to_lowercase() } else { "?".into() };
                all += 1;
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
}
