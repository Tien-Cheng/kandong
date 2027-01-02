//! The Workspace: Context, Terms and Vocabulary as plain files, in the Mac's format, so a folder can
//! be shared between the two. Files are read at each Lookup, so edits apply to the next one.

use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use kandong_core::analysis::Segment;
use kandong_core::text::has_han;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const VOCABULARY: [&str; 6] = ["simplified", "traditional", "pinyin", "gloss", "source_sentence", "added_at"];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Term {
    pub chinese: String,
    pub english: String,
    pub note: String,
}

/// A Vocabulary word, as `vocabulary.csv` has it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Word {
    pub simplified: String,
    pub traditional: String,
    pub pinyin: String,
    pub gloss: String,
    pub sentence: String,
    /// 2027-01-02
    pub added: String,
}

pub struct Workspace(PathBuf);

impl Workspace {
    pub fn new(folder: PathBuf) -> Self {
        Self(folder)
    }

    pub fn folder(&self) -> &Path {
        &self.0
    }

    /// Creates the folder and starter files if missing. Never overwrites.
    pub fn ensure_exists(&self) -> Result<()> {
        Ok(fs::create_dir_all(&self.0)?)
    }

    pub fn context(&self) -> String {
        fs::read_to_string(self.0.join("context.md")).unwrap_or_default().trim().to_owned()
    }

    /// Terms whose Chinese (or, for English text, whose English) appears in `text`. Longest first.
    pub fn matching_terms(&self, text: &str) -> Vec<Term> {
        let Ok((header, rows)) = read(&self.0.join("terms.csv"), &["chinese", "english", "note"]) else { return vec![] };
        let lowered = text.to_lowercase();
        let field =
            |row: &csv::StringRecord, name| column(&header, name).and_then(|at| row.get(at)).unwrap_or("").trim().to_owned();
        let mut terms: Vec<Term> = rows
            .iter()
            .map(|row| Term { chinese: field(row, "chinese"), english: field(row, "english"), note: field(row, "note") })
            .filter(|t| {
                !t.chinese.is_empty()
                    && (text.contains(&t.chinese)
                        || !has_han(text) && !t.english.is_empty() && lowered.contains(&t.english.to_lowercase()))
            })
            .collect();
        terms.sort_by_key(|t| std::cmp::Reverse(t.chinese.chars().count()));
        terms
    }

    /// Every Term, in the file's order. Fails if the file can't be read, as an edit would lose it.
    pub fn terms(&self) -> Result<Vec<Term>> {
        Ok(vec![])
    }

    /// Adds a Term, or replaces the one whose Chinese is `old` (or the new one's Chinese).
    pub fn save_term(&self, _old: Option<&str>, _term: &Term) -> Result<()> {
        Err("Not built yet.".into())
    }

    pub fn remove_terms(&self, _chinese: &[String]) -> Result<()> {
        Err("Not built yet.".into())
    }

    /// Every saved word, in the file's order.
    pub fn vocabulary(&self) -> Result<Vec<Word>> {
        Ok(vec![])
    }

    pub fn remove_words(&self, _simplified: &[String]) -> Result<()> {
        Err("Not built yet.".into())
    }

    pub fn saved_words(&self) -> HashSet<String> {
        let Ok((header, rows)) = read(&self.0.join("vocabulary.csv"), &VOCABULARY) else { return HashSet::new() };
        let Some(at) = column(&header, "simplified") else { return HashSet::new() };
        rows.iter().filter_map(|row| row.get(at)).map(|word| word.trim().to_owned()).collect()
    }

    /// Saves the word, or removes it if it is saved. Other rows, and columns the user added, are kept;
    /// a file that can't be read is left as it is.
    pub fn toggle_word(&self, word: &Segment, sentence: &str, today: &str) -> Result<()> {
        let path = self.0.join("vocabulary.csv");
        let (header, mut rows) = read(&path, &VOCABULARY)?;
        let key = column(&header, "simplified").ok_or("vocabulary.csv has no “simplified” column")?;
        let before = rows.len();
        rows.retain(|row| row.get(key).map(str::trim) != Some(&word.text));
        if rows.len() == before {
            let row = header.iter().map(|name| match name.trim().to_lowercase().as_str() {
                "simplified" => word.text.clone(),
                "traditional" => word.original.clone(),
                "pinyin" => word.pinyin(),
                "gloss" => word.gloss(),
                "source_sentence" => sentence.to_owned(),
                "added_at" => today.to_owned(),
                _ => String::new(),
            });
            rows.push(row.collect());
        }
        let mut writer = csv::WriterBuilder::new().flexible(true).from_writer(vec![]);
        writer.write_record(&header)?;
        for row in &rows {
            writer.write_record(row)?;
        }
        fs::create_dir_all(&self.0)?;
        // Replaced in one step, so a crash can't leave half a Vocabulary. A link stays a link.
        let path = fs::canonicalize(&path).unwrap_or(path);
        let partial = path.with_extension("csv.partial");
        fs::write(&partial, writer.into_inner()?)?;
        fs::rename(partial, path)?;
        Ok(())
    }
}

fn column(header: &csv::StringRecord, name: &str) -> Option<usize> {
    header.iter().position(|h| h.trim().eq_ignore_ascii_case(name))
}

/// The header and rows; just `header` if the file is missing or empty.
fn read(path: &Path, header: &[&str]) -> Result<(csv::StringRecord, Vec<csv::StringRecord>)> {
    let text = match fs::read_to_string(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        text => text?,
    };
    let text = text.trim_start_matches('\u{FEFF}');
    if text.trim().is_empty() {
        return Ok((header.iter().collect(), vec![]));
    }
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(text.as_bytes());
    let header = reader.headers()?.clone();
    Ok((header, reader.records().collect::<csv::Result<_>>()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str) -> Segment {
        Segment { kind: kandong_core::analysis::Kind::Word, ..Segment::pass_through(0, text.into(), text.into()) }
    }

    #[test]
    fn saving_keeps_what_is_there() {
        let folder = std::env::temp_dir().join(format!("kandong-test-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let workspace = Workspace::new(folder.clone());
        let path = folder.join("vocabulary.csv");

        // The user's own column, a comma and a line break inside a field.
        let original = "simplified,traditional,pinyin,gloss,source_sentence,added_at,mine\n火锅,火鍋,huǒ guō,hot pot,\"吃,\n火锅\",2027-01-01,yum\n";
        fs::write(&path, original).unwrap();
        workspace.toggle_word(&word("你好"), "你好，\"世界\"", "2027-01-02").unwrap();
        assert_eq!(workspace.saved_words(), HashSet::from(["火锅".into(), "你好".into()]));
        workspace.toggle_word(&word("你好"), "", "").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), original);

        // Not UTF-8: refused, not overwritten.
        fs::write(&path, [0xFF, 0xFE, 0x00]).unwrap();
        assert!(workspace.toggle_word(&word("你好"), "", "").is_err());
        assert_eq!(fs::read(&path).unwrap(), [0xFF, 0xFE, 0x00]);

        fs::write(folder.join("terms.csv"), "chinese,english,note\n加油,you've got this,\n油,oil,\n小明,Xiaoming,a name\n")
            .unwrap();
        let terms = |text| workspace.matching_terms(text).into_iter().map(|t| t.chinese).collect::<Vec<_>>();
        assert_eq!(terms("加油！"), ["加油", "油"]);
        assert_eq!(terms("tell xiaoming"), ["小明"]);
        fs::remove_dir_all(folder).unwrap();
    }
}
