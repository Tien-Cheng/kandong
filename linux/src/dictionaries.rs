//! Add-on dictionaries: files in CC-CEDICT format in the Workspace's `dictionaries` folder (ADR 0005).
//! A file's header names it: `# name: Technical terms`.

use std::collections::HashMap;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Duration;

use kandong_core::cedict::AddOn;
use kandong_core::text::is_han;

use crate::workspace;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// What its meanings are shown under.
    pub name: String,
    pub path: PathBuf,
    pub words: usize,
    /// From the download button, so it can be updated.
    pub is_technical_terms: bool,
}

/// The CSET-ETO Chinese Technical Glossary's file, and the sheet it is published as. Its license
/// doesn't allow commercial use, so it is downloaded by the user and never comes with Kandong.
const TECHNICAL_TERMS: &str = "eto-technical-terms.u8";
const TECHNICAL_TERMS_URL: &str = "https://docs.google.com/spreadsheets/d/e/2PACX-1vTO-PtXAf1aL98StTVimx_uzme-oX3FcZQuQVBiGiRI8cvh9l15Vk1cqKWy8Uu6RMGjxsnuTrGmgMJs/pub?output=csv";
const TECHNICAL_TERMS_HEADER: &str = "# name: Technical terms (CSET-ETO Chinese Technical Glossary)
# license: CC BY-NC 4.0 (https://creativecommons.org/licenses/by-nc/4.0/). Ben Murphy, \"CSET-ETO Chinese Technical Glossary\", https://glossary.eto.tech. Converted to CC-CEDICT format by Kandong.
# source: https://glossary.eto.tech
";

fn files(workspace: &Path) -> Vec<PathBuf> {
    let Ok(folder) = fs::read_dir(workspace.join("dictionaries")) else { return vec![] };
    let is_dictionary = |path: &PathBuf| {
        path.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("u8") || kind.eq_ignore_ascii_case("txt")) && path.is_file()
    };
    folder.flatten().map(|file| file.path()).filter(is_dictionary).collect()
}

fn describe(path: PathBuf, text: &str) -> Installed {
    let named = text.lines().filter_map(|line| line.strip_prefix('#')?.split_once(':'));
    let name =
        named.filter(|(key, _)| key.trim().eq_ignore_ascii_case("name")).next_back().map(|(_, name)| name.trim().to_owned());
    Installed {
        name: name.unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned()),
        words: text.lines().filter(|line| !line.is_empty() && !line.starts_with('#')).count(),
        is_technical_terms: path.file_name().is_some_and(|name| name == TECHNICAL_TERMS),
        path,
    }
}

fn read(workspace: &Path) -> Vec<(Installed, String)> {
    let mut all: Vec<_> = files(workspace)
        .into_iter()
        .filter_map(|path| {
            let text = fs::read_to_string(&path).ok()?;
            let text = text.trim_start_matches('\u{FEFF}').to_owned();
            Some((describe(path, &text), text))
        })
        .collect();
    all.sort_by(|(a, _), (b, _)| (&a.name, &a.path).cmp(&(&b.name, &b.path)));
    all
}

/// The dictionaries in the folder, by name.
pub fn installed(workspace: &Path) -> Vec<Installed> {
    read(workspace).into_iter().map(|(dictionary, _)| dictionary).collect()
}

/// The same, parsed for the Core.
pub fn load(workspace: &Path) -> Vec<AddOn> {
    read(workspace).into_iter().map(|(dictionary, text)| AddOn { name: dictionary.name, text }).collect()
}

/// Changes when a dictionary is added, edited or removed, so they are loaded again only then.
pub fn stamp(workspace: &Path) -> u64 {
    let mut files: Vec<_> = files(workspace)
        .into_iter()
        .map(|path| {
            let about = fs::metadata(&path).ok();
            (path, about.as_ref().map(fs::Metadata::len), about.and_then(|about| about.modified().ok()))
        })
        .collect();
    files.sort();
    let mut hash = DefaultHasher::new();
    files.hash(&mut hash);
    hash.finish()
}

/// Downloads the CSET-ETO Chinese Technical Glossary (CC BY-NC 4.0) and converts it. Blocks.
pub fn download_technical_terms(workspace: &Path) -> Result<Installed, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .into();
    let failed = |why: String| format!("Couldn't download the technical glossary ({why}).");
    let mut response = agent.get(TECHNICAL_TERMS_URL).call().map_err(|error| failed(error.to_string()))?;
    if response.status() != 200 {
        return Err(failed(format!("HTTP {}", response.status().as_u16())));
    }
    let csv = response.body_mut().with_config().limit(50_000_000).read_to_vec().map_err(|error| failed(error.to_string()))?;
    let today = gtk::glib::DateTime::now_local().and_then(|now| now.format("%Y-%m-%d")).unwrap_or_default();
    install_technical_terms(workspace, &csv, &today)
}

/// One much smaller than the copy it would replace is refused, in case the sheet came back cut short.
fn install_technical_terms(workspace: &Path, csv: &[u8], today: &str) -> Result<Installed, String> {
    let path = workspace.join("dictionaries").join(TECHNICAL_TERMS);
    let text = format!("{TECHNICAL_TERMS_HEADER}# updated: {today}\n{}", convert(csv));
    let new = describe(path.clone(), &text);
    let old = fs::read_to_string(&path).map_or(0, |old| describe(path.clone(), &old).words);
    if new.words <= 1000 || new.words * 2 <= old {
        return Err(format!(
            "The technical glossary download looks incomplete ({} words){}",
            new.words,
            if old > 0 { "; the copy you have is kept." } else { "." }
        ));
    }
    workspace::write(&path, text.as_bytes()).map_err(|error| format!("The technical glossary couldn't be saved: {error}"))?;
    Ok(new)
}

/// The glossary's CSV as CC-CEDICT lines. Each term, and each abbreviation in its brackets, becomes an
/// entry; those that aren't all Chinese characters, or whose pinyin doesn't match them, are left out.
fn convert(csv: &[u8]) -> String {
    let mut reader = csv::ReaderBuilder::new().has_headers(false).flexible(true).from_reader(csv);
    // A banner comes before the header row.
    let is_header = |row: &csv::ByteRecord| row.get(0).is_some_and(|cell| text(cell).to_lowercase().starts_with("chinese term"));
    let rows = reader.byte_records().filter_map(Result::ok).skip_while(|row| !is_header(row)).skip(1);
    // One entry per spelling and reading; a term listed twice with different senses (微管: microtubule,
    // and micropipe) keeps them all.
    let (mut order, mut senses) = (vec![], HashMap::<String, Vec<String>>::new());
    for row in rows {
        let [Some(chinese), Some(english), _, Some(pinyin)] = [0, 1, 2, 3].map(|at| row.get(at).map(text)) else { continue };
        if english.contains("Error retrieving definition") {
            continue;
        }
        let definitions = definitions(&english);
        for (term, reading) in with_abbreviations(&chinese, "").iter().zip(with_abbreviations(&pinyin, "abbreviated:")) {
            let Some(pinyin) = numbered(&reading, term).filter(|_| !definitions.is_empty()) else { continue };
            let key = format!("{term} {term} [{pinyin}]");
            let known = senses.entry(key.clone()).or_insert_with(|| {
                order.push(key);
                vec![]
            });
            for definition in &definitions {
                if !known.contains(definition) {
                    known.push(definition.clone());
                }
            }
        }
    }
    order.iter().map(|key| format!("{key} /{}/\n", senses[key].join("/"))).collect()
}

fn text(cell: &[u8]) -> String {
    String::from_utf8_lossy(cell).trim_start_matches('\u{FEFF}').trim().to_owned()
}

/// "多模态 (多模)" → 多模态, 多模; "duo1 mo2 tai4 (abbreviated: duo1 mo2)" → duo1 mo2 tai4, duo1 mo2.
fn with_abbreviations(field: &str, marker: &str) -> Vec<String> {
    let bracketed = field.strip_suffix(')').and_then(|text| text.rsplit_once(" ("));
    let inner = bracketed.and_then(|(main, inner)| {
        let marked = inner.get(..marker.len()).is_some_and(|start| start.eq_ignore_ascii_case(marker));
        marked.then(|| (main, &inner[marker.len()..]))
    });
    let Some((main, inner)) = inner else { return vec![field.to_owned()] };
    // Separated by semicolons, sometimes commas.
    let abbreviations = inner.split([';', ',', '，', '、', '；']).filter(|text| !text.is_empty());
    std::iter::once(main).chain(abbreviations).map(|text| text.trim().to_owned()).collect()
}

/// "Rock sugar. Alternatives: Crystal sugar, rock candy" → Rock sugar, Crystal sugar, rock candy.
fn definitions(english: &str) -> Vec<String> {
    let english = english.split("(abbreviated:").next().unwrap_or_default();
    let (main, alternatives) = english.split_once("Alternatives:").unwrap_or((english, ""));
    std::iter::once(main)
        .chain(alternatives.split(','))
        // CC-CEDICT separates senses with "/", so a slash inside one becomes "or"; and it has one line for each.
        .map(|sense| sense.split('/').map(str::trim).collect::<Vec<_>>().join(" or ").replace(['\n', '\r'], " "))
        .map(|sense| sense.trim_matches(|c: char| c.is_whitespace() || c == '.' || c == ';').to_owned())
        .filter(|sense| !sense.is_empty())
        .collect()
}

/// The glossary's pinyin in CC-CEDICT's form ("lv4" → "lu:4", neutral "de0" → "de5"), or `None`
/// unless the term is all Chinese characters with one syllable each.
fn numbered(reading: &str, term: &str) -> Option<String> {
    let syllables: Vec<String> =
        reading.to_lowercase().split_whitespace().map(|s| s.replace('v', "u:").replace('0', "5")).collect();
    let is_syllable = |s: &String| {
        s.strip_suffix(|c: char| c.is_ascii_digit()).is_some_and(|letters| letters.chars().all(|c| c.is_alphabetic() || c == ':'))
    };
    let fits = !term.is_empty() && term.chars().all(is_han) && syllables.len() == term.chars().count();
    (fits && syllables.iter().all(is_syllable)).then(|| syllables.join(" "))
}

pub fn remove(dictionary: &Installed) -> Result<(), String> {
    fs::remove_file(&dictionary.path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The glossary's shape: a banner, a blank row, then the header.
    const CSV: &str = r#""This glossary is shared under a Creative Commons BY-NC 4.0 license.
See https://eto.tech",,,,
,,,,
Chinese term,English translation,Translator's notes,Pinyin,Last modified
多摸,Multimodal,"Multimodality is the application of multiple literacies, within one medium.",duo1 mo2,5/4/2023
多模态 (多模),Multimodal. Alternatives: Multiple modalities (abbreviated: Multimodal),,duo1 mo2 tai4 (abbreviated: duo1 mo2),1/2/2024
绿色能源,Green energy,,lv4 se4 neng2 yuan2,1/2/2024
处,Error retrieving definition.,,chu4,1/2/2024
3D打印,3D printing,,3D da3 yin4,1/2/2024
多摸,Multimodal,,duo1 mo2,5/4/2023
关系,Relationship / relation,,guan1 xi0,1/2/2024
微管,Microtubule,,wei1 guan3,1/2/2024
微管,Micropipe. Alternatives: Micropore,,wei1 guan3,1/2/2024
短,,,duan3,1/2/2024
"光华国际教育 (光华教育, 光华)",Guanghua,,"guang1 hua2 guo2 ji4 jiao4 yu4 (abbreviated: guang1 hua2 jiao4 yu4, guang1 hua2)",1/2/2024
"#;

    #[test]
    fn converts_the_glossary() {
        assert_eq!(
            convert(CSV.as_bytes()).lines().collect::<Vec<_>>(),
            [
                "多摸 多摸 [duo1 mo2] /Multimodal/",
                "多模态 多模态 [duo1 mo2 tai4] /Multimodal/Multiple modalities/",
                "多模 多模 [duo1 mo2] /Multimodal/Multiple modalities/",
                "绿色能源 绿色能源 [lu:4 se4 neng2 yuan2] /Green energy/",
                "关系 关系 [guan1 xi5] /Relationship or relation/",
                "微管 微管 [wei1 guan3] /Microtubule/Micropipe/Micropore/",
                "光华国际教育 光华国际教育 [guang1 hua2 guo2 ji4 jiao4 yu4] /Guanghua/",
                "光华教育 光华教育 [guang1 hua2 jiao4 yu4] /Guanghua/",
                "光华 光华 [guang1 hua2] /Guanghua/",
            ]
        );
        assert_eq!(convert(b"<html>Sign in</html>"), "");
    }

    #[test]
    fn lists_what_is_in_the_folder() {
        let workspace = std::env::temp_dir().join(format!("kandong-dictionaries-{}", std::process::id()));
        let folder = workspace.join("dictionaries");
        let empty = stamp(&workspace);
        assert!(installed(&workspace).is_empty());
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("tech.U8"), "# Name: Technical: terms\n# license: x\n多摸 多摸 [duo1 mo2] /Multimodal/\n\nodd\n")
            .unwrap();
        fs::write(folder.join("mine.txt"), "\u{FEFF}多摸 多摸 [duo1 mo2] /Multimodal/").unwrap();
        fs::write(folder.join("notes.md"), "# name: Not one").unwrap();
        fs::write(folder.join("broken.u8"), [0xFF]).unwrap();
        let found = installed(&workspace);
        assert_eq!(found.iter().map(|d| (d.name.as_str(), d.words)).collect::<Vec<_>>(), [("Technical: terms", 2), ("mine", 1)]);
        assert!(load(&workspace)[1].text.starts_with('多'));
        let before = stamp(&workspace);
        assert!(before != empty && before == stamp(&workspace));
        fs::write(&found[1].path, "").unwrap();
        assert_ne!(stamp(&workspace), before);

        // Cut short: refused, and the copy there is kept.
        let rows = |count| {
            let words = (0..count).map(|n| format!("{},x,,yi1,\n", char::from_u32(0x4E00 + n).unwrap()));
            format!("Chinese term\n{}", words.collect::<String>())
        };
        assert!(install_technical_terms(&workspace, rows(900).as_bytes(), "").is_err());
        let new = install_technical_terms(&workspace, rows(2500).as_bytes(), "2027-01-02").unwrap();
        assert!(new.words == 2500 && new.is_technical_terms && installed(&workspace).contains(&new));
        assert!(install_technical_terms(&workspace, rows(1100).as_bytes(), "").unwrap_err().contains("kept"));
        remove(&new).unwrap();
        assert_eq!(installed(&workspace).len(), 2);
        fs::remove_dir_all(workspace).unwrap();
    }

    /// Opt in: `cargo test -p kandong-linux -- --ignored downloads`.
    #[test]
    #[ignore = "downloads the real glossary"]
    fn downloads_the_glossary() {
        let workspace = std::env::temp_dir().join(format!("kandong-glossary-{}", std::process::id()));
        let glossary = download_technical_terms(&workspace).unwrap();
        println!("{glossary:?}");
        assert!(glossary.words > 12_000);
        assert!(load(&workspace)[0].text.contains("\n多模态 多模态 [duo1 mo2 tai4] /"));
        fs::remove_dir_all(workspace).unwrap();
    }
}
