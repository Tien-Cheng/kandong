//! History, Encounter counts and the answers that can be reused, in SQLite (ADR 0011).
//! The tables are the Mac's, so its database would open here.

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

/// Where a Lookup's text came from. Stored by the names KandongKit uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    Selection,
    ScreenCapture,
    Clipboard,
    /// A `kandong://lookup` link or `kandong lookup`.
    OtherApp,
    History,
    Vocabulary,
}

impl Source {
    const ALL: [Self; 6] =
        [Self::Selection, Self::ScreenCapture, Self::Clipboard, Self::OtherApp, Self::History, Self::Vocabulary];

    fn stored(self) -> &'static str {
        match self {
            Self::Selection => "selection",
            Self::ScreenCapture => "screenCapture",
            Self::Clipboard => "clipboard",
            Self::OtherApp => "otherApp",
            Self::History => "history",
            Self::Vocabulary => "vocabulary",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Selection => "Selection",
            Self::ScreenCapture => "Screen capture",
            Self::Clipboard => "Clipboard",
            Self::OtherApp => "Other app",
            Self::History => "History",
            Self::Vocabulary => "Vocabulary",
        }
    }
}

/// One past Lookup.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub id: i64,
    /// Unix seconds.
    pub date: f64,
    pub source: Source,
    /// English → Chinese.
    pub reverse: bool,
    pub text: String,
    /// The Translation; for Reverse, the Chinese.
    pub translation: String,
    /// A long text's Translation by Passage, in order ("" where there was none); empty otherwise.
    pub passages: Vec<String>,
    /// The Backend's label when it was asked.
    pub backend: String,
    pub backend_id: String,
    /// Whether that Backend kept the text on this computer.
    pub backend_was_local: bool,
}

/// What a Lookup's answer adds to its entry.
#[derive(Clone, Debug, Default)]
pub struct Answered<'a> {
    pub translation: &'a str,
    pub passages: &'a [String],
    pub backend: &'a str,
    pub backend_id: &'a str,
    pub backend_was_local: bool,
}

const TABLES: &str = "
    PRAGMA journal_mode = WAL;
    CREATE TABLE IF NOT EXISTS lookups (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        created_at REAL NOT NULL,
        source TEXT NOT NULL,
        direction TEXT NOT NULL,
        text TEXT NOT NULL,
        translation TEXT NOT NULL DEFAULT '',
        backend TEXT NOT NULL DEFAULT ''
    );
    CREATE INDEX IF NOT EXISTS lookups_created ON lookups(created_at);
    CREATE TABLE IF NOT EXISTS encounters (
        word TEXT PRIMARY KEY,
        count INTEGER NOT NULL,
        last_seen REAL NOT NULL
    );
    CREATE TABLE IF NOT EXISTS answers (
        key TEXT PRIMARY KEY,
        lookup_text TEXT NOT NULL,
        reply TEXT NOT NULL,
        answered_at REAL NOT NULL,
        last_used REAL NOT NULL
    );
    CREATE INDEX IF NOT EXISTS answers_lookup ON answers(lookup_text);
    CREATE INDEX IF NOT EXISTS answers_used ON answers(last_used);";

/// Added to `lookups` after the Mac's first release.
const LATER_COLUMNS: [(&str, &str); 3] = [
    ("passages", "TEXT NOT NULL DEFAULT ''"),
    ("backend_id", "TEXT NOT NULL DEFAULT ''"),
    ("backend_local", "INTEGER NOT NULL DEFAULT 0"),
];

/// Can be used from any thread.
pub struct Store(Mutex<Open>);

struct Open {
    db: Connection,
    /// How many days to keep what is here; 0 is for ever.
    days: u32,
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()
}

/// What can't be read or written is done without: a Lookup works without its History.
fn or_default<T: Default>(result: rusqlite::Result<T>) -> T {
    result.unwrap_or_else(|error| {
        eprintln!("History: {error}");
        T::default()
    })
}

impl Store {
    /// Only the user can read the file and its folder.
    pub fn open(path: &Path) -> Result<Self, String> {
        let private = || -> std::io::Result<()> {
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
                std::fs::set_permissions(folder, PermissionsExt::from_mode(0o700))?;
            }
            // SQLite gives the files it puts beside it the same permissions.
            let file = std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(path)?;
            file.set_permissions(PermissionsExt::from_mode(0o600))
        };
        private().map_err(|e| e.to_string())?;
        Connection::open(path).and_then(Self::new).map_err(|e| e.to_string())
    }

    /// For tests, and when the file can't be opened.
    pub fn in_memory() -> Self {
        Connection::open_in_memory().and_then(Self::new).expect("SQLite works in memory")
    }

    fn new(db: Connection) -> rusqlite::Result<Self> {
        db.busy_timeout(Duration::from_secs(1))?;
        db.execute_batch(TABLES)?;
        let columns: HashSet<String> =
            db.prepare("PRAGMA table_info(lookups)")?.query_map([], |row| row.get(1))?.collect::<rusqlite::Result<_>>()?;
        for (name, kind) in LATER_COLUMNS.iter().filter(|(name, _)| !columns.contains(*name)) {
            db.execute_batch(&format!("ALTER TABLE lookups ADD COLUMN {name} {kind}"))?;
        }
        Ok(Self(Mutex::new(Open { db, days: 0 })))
    }

    /// The database, without what has become too old by `now`.
    fn at(&self, now: f64) -> MutexGuard<'_, Open> {
        let open = self.0.lock().unwrap_or_else(|broken| broken.into_inner());
        or_default(open.expire(now));
        open
    }

    /// The entry's id; `None` if it couldn't be saved.
    pub fn record(&self, source: Source, reverse: bool, text: &str) -> Option<i64> {
        self.record_at(now(), source, reverse, text)
    }

    fn record_at(&self, now: f64, source: Source, reverse: bool, text: &str) -> Option<i64> {
        let open = self.at(now);
        let direction = if reverse { "reverse" } else { "learn" };
        let saved = open.db.execute(
            "INSERT INTO lookups (created_at, source, direction, text) VALUES (?, ?, ?, ?)",
            params![now, source.stored(), direction, text],
        );
        or_default(saved.map(|_| Some(open.db.last_insert_rowid())))
    }

    pub fn set_answer(&self, id: i64, answer: &Answered) {
        let passages = if answer.passages.is_empty() { String::new() } else { serde_json::json!(answer.passages).to_string() };
        or_default(self.at(now()).db.execute(
            "UPDATE lookups SET translation = ?, backend = ?, passages = ?, backend_id = ?, backend_local = ? WHERE id = ?",
            params![answer.translation, answer.backend, passages, answer.backend_id, answer.backend_was_local, id],
        ));
    }

    /// Newest first. `search` is matched in the text and the Translation, and `%` in it is a plain %.
    pub fn recent(&self, limit: usize, search: &str) -> Vec<Entry> {
        let open = self.at(now());
        let pattern = format!("%{}%", search.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let read = || {
            let mut query = open.db.prepare(
                "SELECT id, created_at, source, direction, text, translation, passages, backend, backend_id, backend_local
                 FROM lookups WHERE text LIKE ?1 ESCAPE '\\' OR translation LIKE ?1 ESCAPE '\\'
                 ORDER BY created_at DESC, id DESC LIMIT ?2",
            )?;
            query.query_map(params![pattern, i64::try_from(limit).unwrap_or(i64::MAX)], entry)?.collect()
        };
        or_default(read())
    }

    /// Deletes a Lookup, and every answer about its text.
    pub fn delete(&self, id: i64) {
        let mut open = self.at(now());
        let delete = |db: &mut Connection| {
            let change = db.transaction()?;
            change.execute("DELETE FROM answers WHERE lookup_text = (SELECT text FROM lookups WHERE id = ?)", [id])?;
            change.execute("DELETE FROM lookups WHERE id = ?", [id])?;
            change.commit()
        };
        or_default(delete(&mut open.db));
    }

    /// Deletes every Lookup and answer. Encounters are Vocabulary's, and stay.
    pub fn clear(&self) {
        or_default(self.at(now()).db.execute_batch("BEGIN; DELETE FROM answers; DELETE FROM lookups; COMMIT"));
    }

    /// Deletes what is older than `days`, now and as time passes; 0 keeps everything. An answer's age
    /// is counted from when it was last used.
    pub fn set_retention(&self, days: u32) {
        self.0.lock().unwrap_or_else(|broken| broken.into_inner()).days = days;
        drop(self.at(now()));
    }

    /// The answer kept for `key` and when it was given; using it keeps it for longer.
    pub fn answer(&self, key: &str) -> Option<(String, f64)> {
        self.answer_at(now(), key)
    }

    fn answer_at(&self, now: f64, key: &str) -> Option<(String, f64)> {
        let open = self.at(now);
        let query = "UPDATE answers SET last_used = ? WHERE key = ? RETURNING reply, answered_at";
        or_default(open.db.query_row(query, params![now, key], |row| Ok((row.get(0)?, row.get(1)?))).optional())
    }

    pub fn has_answer(&self, key: &str) -> bool {
        or_default(self.at(now()).db.prepare("SELECT 1 FROM answers WHERE key = ?").and_then(|mut query| query.exists([key])))
    }

    /// Keeps answers, by key, about the `text` of Lookup `id`, and forgets those of `replacing`: all of
    /// it or, if anything fails, none. Only while that very Lookup is in History: it may have been
    /// deleted while they were being written, even if the same text is there from another time.
    pub fn keep_answers(&self, answers: &HashMap<String, String>, replacing: &HashSet<String>, text: &str, id: i64) {
        self.keep_answers_at(now(), answers, replacing, text, id);
    }

    fn keep_answers_at(&self, now: f64, answers: &HashMap<String, String>, replacing: &HashSet<String>, text: &str, id: i64) {
        let mut open = self.at(now);
        let keep = |db: &mut Connection| {
            let change = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !change.prepare("SELECT 1 FROM lookups WHERE id = ? AND text = ?")?.exists(params![id, text])? {
                return Ok(());
            }
            for key in replacing {
                change.execute("DELETE FROM answers WHERE key = ?", [key])?;
            }
            for (key, reply) in answers {
                change.execute(
                    "INSERT OR REPLACE INTO answers (key, lookup_text, reply, answered_at, last_used) VALUES (?1, ?2, ?3, ?4, ?4)",
                    params![key, text, reply, now],
                )?;
            }
            change.commit()
        };
        or_default(keep(&mut open.db));
    }

    /// Counts a later Lookup whose text has these Vocabulary words, once each.
    pub fn count_encounters(&self, words: &[String]) {
        let mut open = self.at(now());
        let count = |db: &mut Connection| {
            let change = db.transaction()?;
            for word in words.iter().collect::<HashSet<_>>() {
                change.execute(
                    "INSERT INTO encounters (word, count, last_seen) VALUES (?, 1, ?)
                     ON CONFLICT(word) DO UPDATE SET count = count + 1, last_seen = excluded.last_seen",
                    params![word, now()],
                )?;
            }
            change.commit()
        };
        or_default(count(&mut open.db));
    }

    pub fn encounters(&self) -> HashMap<String, u32> {
        let open = self.at(now());
        let read = || {
            let mut query = open.db.prepare("SELECT word, count FROM encounters")?;
            query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect()
        };
        or_default(read())
    }
}

impl Open {
    fn expire(&self, now: f64) -> rusqlite::Result<()> {
        if self.days == 0 {
            return Ok(());
        }
        let oldest = now - f64::from(self.days) * 86_400.0;
        self.db.execute("DELETE FROM answers WHERE last_used < ?", [oldest])?;
        if self.db.execute("DELETE FROM lookups WHERE created_at < ?", [oldest])? > 0 {
            // Without its Lookup, there would be no way to delete an answer.
            self.db.execute("DELETE FROM answers WHERE lookup_text NOT IN (SELECT text FROM lookups)", [])?;
        }
        Ok(())
    }
}

fn entry(row: &Row) -> rusqlite::Result<Entry> {
    let (source, direction, passages): (String, String, String) = (row.get(2)?, row.get(3)?, row.get(6)?);
    Ok(Entry {
        id: row.get(0)?,
        date: row.get(1)?,
        source: Source::ALL.into_iter().find(|s| s.stored() == source).unwrap_or_default(),
        reverse: direction == "reverse",
        text: row.get(4)?,
        translation: row.get(5)?,
        passages: serde_json::from_str(&passages).unwrap_or_default(),
        backend: row.get(7)?,
        backend_id: row.get(8)?,
        backend_was_local: row.get(9)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: f64 = 86_400.0;

    fn answers(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(key, reply)| ((*key).to_owned(), (*reply).to_owned())).collect()
    }

    fn keep(store: &Store, at: f64, pairs: &[(&str, &str)], text: &str, id: i64) {
        store.keep_answers_at(at, &answers(pairs), &HashSet::new(), text, id);
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("kandong-store-{name}-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn records_and_searches() {
        let store = Store::in_memory();
        let id = store.record(Source::ScreenCapture, true, "100% sure").unwrap();
        let answered = Answered {
            translation: "百分之百",
            passages: &["一".into(), String::new()],
            backend: "B",
            backend_id: "b",
            backend_was_local: true,
        };
        store.set_answer(id, &answered);
        store.record(Source::Clipboard, false, "100 a_b").unwrap();
        let found = |search| store.recent(9, search).into_iter().map(|e| e.text).collect::<Vec<_>>();
        assert_eq!(found(""), ["100 a_b", "100% sure"]);
        assert_eq!(
            (found("0%"), found("百分"), found("a_"), found("\\")),
            (vec!["100% sure".into()], vec!["100% sure".into()], vec!["100 a_b".into()], vec![])
        );
        let entry = &store.recent(1, "SURE")[0];
        assert_eq!((entry.source, entry.reverse, entry.passages.len()), (Source::ScreenCapture, true, 2));
        assert!(entry.backend == "B" && entry.backend_id == "b" && entry.backend_was_local);

        store.count_encounters(&["沟通".into(), "发音".into(), "沟通".into()]);
        store.count_encounters(&["沟通".into()]);
        store.clear();
        assert!(store.recent(9, "").is_empty());
        assert_eq!(store.encounters(), HashMap::from([("沟通".into(), 2), ("发音".into(), 1)]));
    }

    #[test]
    fn old_entries_and_answers_go_as_time_passes() {
        let (store, start) = (Store::in_memory(), now());
        let old = store.record_at(start - 100.0 * DAY, Source::Selection, false, "旧").unwrap();
        keep(&store, start, &[("old", "recent, but its Lookup goes")], "旧", old);
        let id = store.record_at(start - DAY, Source::Selection, false, "新").unwrap();
        keep(&store, start - 80.0 * DAY, &[("used", "a"), ("unused", "b")], "新", id);
        store.set_retention(90);
        assert_eq!(store.recent(9, "").len(), 1);
        assert!(!store.has_answer("old") && store.has_answer("used"));
        store.answer_at(start + 5.0 * DAY, "used").unwrap();
        // Kandong can stay open for weeks: what is too old by then isn't shown or revived.
        assert_eq!(store.answer_at(start + 20.0 * DAY, "unused"), None);
        // Using it doesn't make it a newer answer.
        assert_eq!(store.answer_at(start + 20.0 * DAY, "used"), Some(("a".into(), start - 80.0 * DAY)));
        store.record_at(start + 200.0 * DAY, Source::Selection, false, "x");
        assert!(!store.has_answer("used"));
        assert_eq!(store.recent(9, "").len(), 1);
    }

    #[test]
    fn answers_belong_to_their_lookup() {
        let store = Store::in_memory();
        let record = |text| store.record(Source::Selection, false, text).unwrap();
        let (a, again, b) = (record("A"), record("A"), record("B"));
        keep(&store, now(), &[("a", "1")], "A", a);
        keep(&store, now(), &[("b", "2")], "B", b);
        store.delete(a);
        assert!(!store.has_answer("a") && store.has_answer("b"));
        // Deleted while it was being answered; the same text from another time doesn't count.
        keep(&store, now(), &[("a", "1")], "A", a);
        keep(&store, now(), &[("a", "1")], "A", b);
        assert!(!store.has_answer("a"));
        keep(&store, now(), &[("a", "1")], "A", again);
        assert!(store.has_answer("a"));
    }

    #[test]
    fn replaces_all_or_nothing() {
        let folder = folder("replace");
        let (path, old) = (folder.join("history.sqlite"), HashSet::from(["a".to_owned(), "b".to_owned()]));
        let store = Store::open(&path).unwrap();
        let id = store.record(Source::Selection, false, "x").unwrap();
        store.keep_answers(&answers(&[("a", "old a"), ("b", "old b")]), &HashSet::new(), "x", id);
        let other = Connection::open(&path).unwrap();
        let fail = "CREATE TRIGGER fail BEFORE INSERT ON answers WHEN NEW.key = 'b' BEGIN SELECT RAISE(ABORT, 'no'); END";
        other.execute_batch(fail).unwrap();
        let new = answers(&[("a", "new a"), ("b", "new b")]);
        store.keep_answers(&new, &old, "x", id);
        assert_eq!((store.answer("a").unwrap().0, store.answer("b").unwrap().0), ("old a".into(), "old b".into()));
        other.execute_batch("DROP TRIGGER fail").unwrap();
        store.keep_answers(&new, &old, "x", id);
        assert_eq!(store.answer("b").unwrap().0, "new b");

        // While another process writes, a Lookup isn't saved, rather than given another's id.
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert_eq!(store.record(Source::Selection, false, "y"), None);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn opens_an_older_history_and_keeps_it_private() {
        let folder = folder("older");
        let path = folder.join("history.sqlite");
        std::fs::create_dir_all(&folder).unwrap();
        let old = "CREATE TABLE lookups (id INTEGER PRIMARY KEY AUTOINCREMENT, created_at REAL NOT NULL, source TEXT NOT NULL,
                direction TEXT NOT NULL, text TEXT NOT NULL, translation TEXT NOT NULL DEFAULT '', backend TEXT NOT NULL DEFAULT '');
            INSERT INTO lookups (created_at, source, direction, text, translation) VALUES (1, 'selection', 'learn', '你好', 'Hello');";
        Connection::open(&path).unwrap().execute_batch(old).unwrap();
        for _ in 0..2 {
            let store = Store::open(&path).unwrap();
            let entries = store.recent(9, "");
            assert_eq!((entries.len(), entries[0].translation.as_str(), entries[0].passages.len()), (1, "Hello", 0));
            store.count_encounters(&["你好".into()]);
            for entry in std::fs::read_dir(&folder).unwrap() {
                let entry = entry.unwrap();
                assert_eq!(entry.metadata().unwrap().permissions().mode() & 0o777, 0o600, "{entry:?}");
            }
        }
        assert_eq!(std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::write(&path, "not a database, but long enough to look at").unwrap();
        assert!(Store::open(&path).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
