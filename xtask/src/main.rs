//! `cargo xtask fetch-data [--force]`: downloads the dictionaries and the Reading's typeface into Data/,
//! as `scripts/fetch-data.sh` does, but without needing Bash or Python. Keep the two in step.

use std::error::Error;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde::Deserialize;
use sha2::{Digest, Sha256};

const CEDICT: &str = "https://www.mdbg.net/chinese/export/cedict/cedict_1_0_ts_utf-8_mdbg.txt.gz";
const HSK: &str = "https://raw.githubusercontent.com/drkameleon/complete-hsk-vocabulary/main/complete.min.json";
const FONT: &str = "https://github.com/lxgw/LxgwWenKai-Lite/releases/download/v1.522/LXGWWenKaiLite-Regular.ttf";
const FONT_SHA256: &str = "140c99ba4e28e817cec49bf82a0c5fcdc4fe633fb9dfda16d0ee8d59a8545f15";

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let result = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["fetch-data"] => fetch_data(false),
        ["fetch-data", "--force"] => fetch_data(true),
        _ => Err("usage: cargo xtask fetch-data [--force]".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn fetch_data(force: bool) -> Result<()> {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../Data");
    fs::create_dir_all(&data)?;
    let missing = |name: &str| force || fs::metadata(data.join(name)).map_or(true, |file| file.len() == 0);

    if missing("cedict_ts.u8") {
        println!("Fetching CC-CEDICT…");
        let mut dictionary = Vec::new();
        flate2::read::MultiGzDecoder::new(&download(CEDICT)?[..]).read_to_end(&mut dictionary)?;
        save(&data.join("cedict_ts.u8"), &dictionary)?;
    }
    if missing("hsk.tsv") {
        println!("Fetching HSK vocabulary…");
        save(&data.join("hsk.tsv"), hsk_table(&download(HSK)?)?.as_bytes())?;
    }
    if missing("LXGWWenKaiLite-Regular.ttf") {
        println!("Fetching LXGW WenKai Lite…");
        let font = download(FONT)?;
        let hash: String = Sha256::digest(&font).iter().map(|byte| format!("{byte:02x}")).collect();
        if hash != FONT_SHA256 {
            return Err(format!("The font isn't the expected one: its SHA-256 is {hash}").into());
        }
        save(&data.join("LXGWWenKaiLite-Regular.ttf"), &font)?;
    }
    println!("Data ready");
    Ok(())
}

/// Windows 11, macOS and most Linux systems come with curl.
fn download(url: &str) -> Result<Vec<u8>> {
    let output = Command::new("curl").args(["-fsSL", "--retry", "3", url]).output()?;
    if !output.status.success() {
        return Err(format!("Couldn't download {url}: {}", String::from_utf8_lossy(&output.stderr).trim()).into());
    }
    Ok(output.stdout)
}

/// Never leaves half a file, which the next run would take for a whole one.
fn save(path: &Path, contents: &[u8]) -> Result<()> {
    let mut partial = PathBuf::from(path);
    // Each process has its own, as two worktrees or checks may fetch at once.
    partial.add_extension(format!("{}.partial", std::process::id()));
    fs::write(&partial, contents)?;
    Ok(fs::rename(&partial, path)?)
}

#[derive(Deserialize)]
struct HskWord {
    #[serde(rename = "s")]
    simplified: String,
    #[serde(rename = "l", default)]
    levels: Vec<String>,
    #[serde(rename = "q", default = "unranked")]
    rank: u32,
}

fn unranked() -> u32 {
    999_999
}

/// A line a word: the word, its HSK 3.0 level (7 is the band 7–9) and its frequency rank.
fn hsk_table(json: &[u8]) -> Result<String> {
    let words: Vec<HskWord> = serde_json::from_slice(json)?;
    let mut table = String::new();
    for word in words {
        let level = word.levels.iter().filter_map(|level| level.strip_prefix('n')?.parse::<u8>().ok()).min();
        if let Some(level) = level {
            table += &format!("{}\t{level}\t{}\n", word.simplified, word.rank);
        }
    }
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_lowest_new_level() {
        let json = r#"[{"s":"爱","l":["o1","n3","n1"],"q":130},{"s":"旧","l":["o4"]},{"s":"新","l":["n7"]}]"#;
        assert_eq!(hsk_table(json.as_bytes()).unwrap(), "爱\t1\t130\n新\t7\t999999\n");
    }
}
