//! 多音字 in context, for the rules in `context.rs`. Needs Data/, which scripts/fetch-data.sh fills.

use std::fs;
use std::path::Path;

use kandong_core::analyzer::OfflineAnalyzer;
use kandong_core::cedict::CeDict;
use kandong_core::hsk::HskTable;
use kandong_core::segmenter::JiebaSegmenter;

#[test]
fn reads_in_context() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../Data");
    let (Ok(dict), Ok(hsk)) = (fs::read_to_string(data.join("cedict_ts.u8")), fs::read_to_string(data.join("hsk.tsv"))) else {
        assert!(std::env::var_os("CI").is_none(), "Data/ is missing");
        eprintln!("skipped: Data/ is missing");
        return;
    };
    let analyzer = OfflineAnalyzer::new(CeDict::parse(&dict, &[]), HskTable::parse(&hsk), Box::new(JiebaSegmenter::new()));
    for (text, expected) in [
        ("上次的钱我还没还你", "shàng cì de qián wǒ hái méi huán nǐ"),
        ("她考试得了满分", "tā kǎo shì dé le mǎn fēn"),
        ("你吃得了吗", "nǐ chī de liǎo ma"),
        ("我们得出去", "wǒ men děi chū qù"),
        ("他高兴地跳了", "tā gāo xìng de tiào le"),
        ("老师耐心地讲", "lǎo shī nài xīn de jiǎng"),
        ("我吃过", "wǒ chī guo"),
        ("这一行字", "zhè yī háng zì"),
        ("問題還沒解決", "wèn tí hái méi jiě jué"),
    ] {
        let words = analyzer.analyze(text).segments;
        assert_eq!(words.iter().map(|w| w.pinyin()).collect::<Vec<_>>().join(" "), expected, "{text}");
        assert_eq!(words.iter().map(|w| w.original.as_str()).collect::<String>(), text);
    }
}
