//! `cargo xtask fetch-data [--force]`: downloads the dictionaries and the Reading's typeface into Data/,
//! as `scripts/fetch-data.sh` does, but without needing Bash or Python. Keep the two in step.
//!
//! `cargo xtask package`: builds target/package/Kandong.msix for the Microsoft Store.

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
        ["package"] => package(),
        _ => Err("usage: cargo xtask fetch-data [--force] | package".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// The package isn't signed, as the Store does that. Windows won't install it until then.
fn package() -> Result<()> {
    fetch_data(false)?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let app = build(&root)?;
    let target = root.join("target/package");
    let files = target.join("files");
    if files.exists() {
        fs::remove_dir_all(&files)?;
    }
    copy(&app, &files.join("kandong.exe"))?;
    // Where the app looks for them: see `resource` in windows/src/main.rs.
    for (from, to) in [
        ("windows/package/AppxManifest.xml", "AppxManifest.xml"),
        ("windows/package/Assets", "Assets"),
        ("windows/assets/kandong.ico", "windows/assets/kandong.ico"),
        ("Data/cedict_ts.u8", "Data/cedict_ts.u8"),
        ("Data/hsk.tsv", "Data/hsk.tsv"),
        ("Data/LXGWWenKaiLite-Regular.ttf", "Data/LXGWWenKaiLite-Regular.ttf"),
        ("LICENSE", "LICENSE"),
    ] {
        copy(&root.join(from), &files.join(to))?;
    }
    // Lets Windows find the icons for each size.
    let index = files.join("resources.pri");
    let config = target.join("priconfig.xml");
    run(Command::new(sdk_tool("makepri.exe")?).args(["createconfig", "/o", "/dq", "en-US", "/cf"]).arg(&config))?;
    run(Command::new(sdk_tool("makepri.exe")?)
        .args(["new", "/o", "/pr"])
        .arg(&files)
        .arg("/cf")
        .arg(&config)
        .arg("/mn")
        .arg(files.join("AppxManifest.xml"))
        .arg("/of")
        .arg(&index))?;
    let package = target.join("Kandong.msix");
    run(Command::new(sdk_tool("makeappx.exe")?).args(["pack", "/o", "/d"]).arg(&files).arg("/p").arg(&package))?;
    println!("{}", package.display());
    Ok(())
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    if from.is_dir() {
        for file in fs::read_dir(from)? {
            let file = file?;
            copy(&file.path(), &to.join(file.file_name()))?;
        }
        return Ok(());
    }
    fs::create_dir_all(to.parent().ok_or("no folder to copy to")?)?;
    fs::copy(from, to).map_err(|error| format!("{}: {error}", from.display()))?;
    Ok(())
}

/// Builds the app, for the processor the manifest names, and returns where Cargo says it put it: that
/// depends on the user's settings.
fn build(root: &Path) -> Result<PathBuf> {
    let options = ["--release", "--locked", "--target", "x86_64-pc-windows-msvc", "--message-format", "json-render-diagnostics"];
    let said = run(Command::new("cargo").args(["build", "-p", "kandong-windows"]).args(options).current_dir(root))?;
    built_app(&said).ok_or_else(|| "Cargo didn't say where it put kandong.exe".into())
}

fn built_app(said: &[u8]) -> Option<PathBuf> {
    let messages = said.split(|byte| *byte == b'\n').filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok());
    let apps = messages.filter(|message| message["reason"] == "compiler-artifact" && message["target"]["name"] == "kandong");
    apps.filter_map(|app| Some(PathBuf::from(app["executable"].as_str()?))).next_back()
}

/// What it printed, if it succeeded.
fn run(command: &mut Command) -> Result<Vec<u8>> {
    let output = command.output()?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let said = [output.stdout, output.stderr].concat();
    Err(format!("{} failed:\n{}", command.get_program().display(), String::from_utf8_lossy(&said).trim()).into())
}

/// From the newest Windows SDK here that has it.
fn sdk_tool(name: &str) -> Result<PathBuf> {
    let kits = PathBuf::from(std::env::var("ProgramFiles(x86)")?).join("Windows Kits/10/bin");
    let mut tools: Vec<PathBuf> = fs::read_dir(kits)?
        .filter_map(|version| Some(version.ok()?.path().join("x64").join(name)))
        .filter(|p| p.exists())
        .collect();
    tools.sort();
    tools.pop().ok_or_else(|| format!("{name} isn't here: install the Windows SDK").into())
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
    fn packs_the_app_cargo_has_just_built() {
        let said = r#"{"reason":"compiler-artifact","target":{"name":"kandong_core"},"executable":null}
{"reason":"compiler-artifact","target":{"name":"kandong"},"executable":"D:/elsewhere/kandong.exe"}
{"reason":"build-finished","success":true}"#;
        assert_eq!(built_app(said.as_bytes()), Some(PathBuf::from("D:/elsewhere/kandong.exe")));
        assert_eq!(built_app(b""), None);
    }

    #[test]
    fn keeps_the_lowest_new_level() {
        let json = r#"[{"s":"爱","l":["o1","n3","n1"],"q":130},{"s":"旧","l":["o4"]},{"s":"新","l":["n7"]}]"#;
        assert_eq!(hsk_table(json.as_bytes()).unwrap(), "爱\t1\t130\n新\t7\t999999\n");
    }
}
