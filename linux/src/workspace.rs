//! The Workspace: Context, Terms and Vocabulary as plain files, in the Mac's format, so a folder can
//! be shared between the two. Files are read at each Lookup, so edits apply to the next one.

use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use csv::StringRecord;
use kandong_core::analysis::Segment;
use kandong_core::text::has_han;
pub use kandong_core::workspace::Term;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const TERMS: [&str; 3] = ["chinese", "english", "note"];
const VOCABULARY: [&str; 6] = ["simplified", "traditional", "pinyin", "gloss", "source_sentence", "added_at"];

const STARTERS: [(&str, &str); 3] = [
    (
        "context.md",
        "I'm an English speaker learning Chinese. I read messages from friends, social media posts, \
         articles and subtitles. Translate the way a native English speaker would say it, and keep \
         casual text casual.\n",
    ),
    (
        "terms.csv",
        "chinese,english,note\n\
         加油,you've got this,\"encouragement, not literally \"\"add oil\"\"\"\n\
         小明,Xiaoming,\"a name; keep it, don't translate it\"\n",
    ),
    ("vocabulary.csv", "simplified,traditional,pinyin,gloss,source_sentence,added_at\n"),
];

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
        fs::create_dir_all(&self.0)?;
        for (name, contents) in STARTERS {
            match fs::OpenOptions::new().write(true).create_new(true).open(self.0.join(name)) {
                Ok(mut file) => file.write_all(contents.as_bytes())?,
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    pub fn context(&self) -> String {
        fs::read_to_string(self.0.join("context.md")).unwrap_or_default().trim().to_owned()
    }

    /// Terms whose Chinese (or, for English text, whose English) appears in `text`. Longest first.
    pub fn matching_terms(&self, text: &str) -> Vec<Term> {
        let lowered = text.to_lowercase();
        let mut terms = self.terms().unwrap_or_default();
        terms.retain(|t| {
            text.contains(&t.chinese) || !has_han(text) && !t.english.is_empty() && lowered.contains(&t.english.to_lowercase())
        });
        terms.sort_by_key(|t| std::cmp::Reverse(t.chinese.chars().count()));
        terms
    }

    /// Every Term, in the file's order. Fails if the file can't be read, as an edit would lose it.
    pub fn terms(&self) -> Result<Vec<Term>> {
        let (header, rows) = read(&self.0.join("terms.csv"), &TERMS)?;
        let key = key(&header, "chinese")?;
        let rows = rows.iter().filter(|row| !field(row, Some(key)).is_empty());
        let [chinese, english, note] = TERMS.map(|name| column(&header, name));
        Ok(rows.map(|row| Term { chinese: field(row, chinese), english: field(row, english), note: field(row, note) }).collect())
    }

    /// Adds a Term, or replaces the one whose Chinese is `old` (or the new one's Chinese).
    pub fn save_term(&self, old: Option<&str>, term: &Term) -> Result<()> {
        let chinese = term.chinese.trim();
        if chinese.is_empty() {
            return Err("A Term needs its Chinese.".into());
        }
        self.edit("terms.csv", &TERMS, |header, rows| {
            let key = key(header, "chinese")?;
            let find = |rows: &[StringRecord], chinese: &str| rows.iter().position(|row| field(row, Some(key)) == chinese);
            let at = old.and_then(|old| find(rows, old.trim())).or_else(|| find(rows, chinese));
            let mut row = at.map_or_else(StringRecord::new, |at| rows[at].clone());
            for (name, value) in TERMS.iter().zip([chinese, term.english.trim(), term.note.trim()]) {
                match column(header, name) {
                    Some(at) => set(&mut row, at, value),
                    None if value.is_empty() => {}
                    // The user's file has no such column yet.
                    None => {
                        header.push_field(name);
                        set(&mut row, header.len() - 1, value);
                    }
                }
            }
            match at {
                Some(at) => rows[at] = row,
                None => rows.push(row),
            }
            // Another Term may have had the new Chinese already.
            let place = at.unwrap_or(rows.len() - 1);
            let mut index = 0..;
            rows.retain(|row| index.next() == Some(place) || field(row, Some(key)) != chinese);
            Ok(())
        })
    }

    pub fn remove_terms(&self, chinese: &[String]) -> Result<()> {
        self.remove("terms.csv", &TERMS, chinese)
    }

    /// Every saved word, in the file's order.
    pub fn vocabulary(&self) -> Result<Vec<Word>> {
        let (header, rows) = read(&self.0.join("vocabulary.csv"), &VOCABULARY)?;
        let key = key(&header, "simplified")?;
        let columns = VOCABULARY.map(|name| column(&header, name));
        let word = |row: &StringRecord| {
            let [simplified, traditional, pinyin, gloss, sentence, added] = columns.map(|at| field(row, at));
            Word { simplified, traditional, pinyin, gloss, sentence, added }
        };
        Ok(rows.iter().filter(|row| !field(row, Some(key)).is_empty()).map(word).collect())
    }

    pub fn remove_words(&self, simplified: &[String]) -> Result<()> {
        self.remove("vocabulary.csv", &VOCABULARY, simplified)
    }

    pub fn saved_words(&self) -> HashSet<String> {
        self.vocabulary().unwrap_or_default().into_iter().map(|word| word.simplified).collect()
    }

    /// Saves the word, or removes it if it is saved.
    pub fn toggle_word(&self, word: &Segment, sentence: &str, today: &str) -> Result<()> {
        self.edit("vocabulary.csv", &VOCABULARY, |header, rows| {
            let key = key(header, "simplified")?;
            let before = rows.len();
            rows.retain(|row| field(row, Some(key)) != word.text);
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
            Ok(())
        })
    }

    /// Removes the rows that have one of `values` in the file's first standard column.
    fn remove(&self, name: &str, columns: &[&str], values: &[String]) -> Result<()> {
        self.edit(name, columns, |header, rows| {
            let key = key(header, columns[0])?;
            rows.retain(|row| !values.contains(&field(row, Some(key))));
            Ok(())
        })
    }

    /// Every change to a file goes through here. Rows and columns `change` leaves alone are kept, and a
    /// file that can't be read is left as it is.
    fn edit(
        &self,
        name: &str,
        columns: &[&str],
        change: impl FnOnce(&mut StringRecord, &mut Vec<StringRecord>) -> Result<()>,
    ) -> Result<()> {
        // One at a time, so that neither of two loses what the other wrote.
        static EDITING: Mutex<()> = Mutex::new(());
        let _editing = EDITING.lock().unwrap_or_else(|broken| broken.into_inner());
        let path = self.0.join(name);
        let (mut header, mut rows) = read(&path, columns)?;
        change(&mut header, &mut rows)?;
        let mut writer = csv::WriterBuilder::new().flexible(true).from_writer(vec![]);
        writer.write_record(&header)?;
        for row in &rows {
            writer.write_record(row)?;
        }
        Ok(write(&path, &writer.into_inner()?)?)
    }
}

/// Writes a file in one step, so a crash can't leave half of it. A link stays a link.
pub fn write(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let mut partial = path.clone().into_os_string();
    partial.push(".partial");
    let mut file = fs::File::create(&partial)?;
    if let Ok(old) = fs::metadata(&path) {
        file.set_permissions(old.permissions())?;
    }
    file.write_all(contents)?;
    file.sync_all()?;
    fs::rename(partial, path)
}

fn key(header: &StringRecord, name: &str) -> Result<usize> {
    column(header, name).ok_or_else(|| format!("The file has no “{name}” column.").into())
}

fn field(row: &StringRecord, at: Option<usize>) -> String {
    at.and_then(|at| row.get(at)).unwrap_or_default().trim().to_owned()
}

/// A row may be shorter than the header.
fn set(row: &mut StringRecord, at: usize, value: &str) {
    let mut fields: Vec<&str> = row.iter().collect();
    fields.resize(fields.len().max(at + 1), "");
    fields[at] = value;
    *row = fields.into_iter().collect();
}

fn column(header: &StringRecord, name: &str) -> Option<usize> {
    header.iter().position(|h| h.trim().eq_ignore_ascii_case(name))
}

/// The header and rows; just `header` if the file is missing or empty.
fn read(path: &Path, header: &[&str]) -> Result<(StringRecord, Vec<StringRecord>)> {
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

    #[test]
    fn starts_with_files_and_never_overwrites_them() {
        let folder = std::env::temp_dir().join(format!("kandong-starter-{}", std::process::id()));
        let workspace = Workspace::new(folder.join("new/workspace"));
        workspace.ensure_exists().unwrap();
        assert!(workspace.context().ends_with("keep casual text casual."));
        assert_eq!(workspace.terms().unwrap()[0].note, "encouragement, not literally \"add oil\"");
        assert!(workspace.vocabulary().unwrap().is_empty());
        for (name, _) in STARTERS {
            fs::write(workspace.folder().join(name), "mine").unwrap();
        }
        workspace.ensure_exists().unwrap();
        assert!(STARTERS.iter().all(|(name, _)| fs::read_to_string(workspace.folder().join(name)).unwrap() == "mine"));
        // Without the column it goes by, a file isn't one of ours to edit.
        assert!(workspace.terms().is_err() && workspace.remove_terms(&["mine".into()]).is_err());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn edits_terms_in_place() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("kandong-terms-{}", std::process::id()));
        let workspace = Workspace::new(folder.join("workspace"));
        fs::create_dir_all(workspace.folder()).unwrap();
        // Kept elsewhere, as dotfiles are, and private.
        let (real, link) = (folder.join("real.csv"), workspace.folder().join("terms.csv"));
        fs::write(&real, "\u{FEFF}Mine,Chinese,English\na,油,oil\nb,加油\nc,小明,Xiaoming\n").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let term = |chinese: &str, english: &str, note: &str| Term {
            chinese: chinese.into(),
            english: english.into(),
            note: note.into(),
        };
        let written = || fs::read_to_string(&real).unwrap();

        workspace.save_term(None, &term("加油", "go on", "")).unwrap();
        assert_eq!(written(), "Mine,Chinese,English\na,油,oil\nb,加油,go on\nc,小明,Xiaoming\n");
        // Renamed to what another row has: that one goes. A note gets a column.
        workspace.save_term(Some("油"), &term(" 小明 ", "Ming", "a name")).unwrap();
        assert_eq!(written(), "Mine,Chinese,English,note\na,小明,Ming,a name\nb,加油,go on\n");
        workspace.save_term(None, &term("微信", "WeChat", "")).unwrap();
        assert_eq!(workspace.terms().unwrap().len(), 3);
        workspace.remove_terms(&["加油".into(), "没有".into()]).unwrap();
        assert_eq!(written(), "Mine,Chinese,English,note\na,小明,Ming,a name\n,微信,WeChat,\n");
        assert!(workspace.save_term(None, &term(" ", "x", "")).is_err());
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o600);

        fs::write(&real, [0xFF, 0xFE]).unwrap();
        assert!(workspace.terms().is_err());
        assert!(workspace.save_term(None, &term("好", "good", "")).is_err() && workspace.remove_terms(&["好".into()]).is_err());
        assert_eq!(fs::read(&real).unwrap(), [0xFF, 0xFE]);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn lists_and_removes_words() {
        let folder = std::env::temp_dir().join(format!("kandong-words-{}", std::process::id()));
        let workspace = Workspace::new(folder.clone());
        for text in ["你好", "火锅", "沟通"] {
            workspace.toggle_word(&word(text), &format!("{text}。"), "2027-01-02").unwrap();
        }
        workspace.remove_words(&["你好".into(), "沟通".into()]).unwrap();
        let hotpot = Word {
            simplified: "火锅".into(),
            traditional: "火锅".into(),
            sentence: "火锅。".into(),
            added: "2027-01-02".into(),
            ..Default::default()
        };
        assert_eq!(workspace.vocabulary().unwrap(), [hotpot]);
        fs::remove_dir_all(folder).unwrap();
    }
}
