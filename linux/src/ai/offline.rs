//! Translation on this computer, with the models Firefox translates web pages with. They are downloaded
//! once, and need no server or account.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use flate2::read::GzDecoder;
use fxtranslate::engine::Engine;
use kandong_core::chunker;
use kandong_core::request::Direction;
use kandong_core::text::{has_han, is_han};
use kandong_core::translated::needs_translation;
use ring::digest::{Context, SHA256};

use super::{Backend, Cancel, Error, Model, Progress, Reply, Request, Status, Translator, http};
use crate::settings::{BackendConfig, ReadingMode};

/// Mozilla's public store of its models (https://github.com/mozilla/translations), which are under the
/// MPL 2.0. Each path there has its own training run in it, so what is at one doesn't change.
const STORE: &str = "https://storage.googleapis.com/moz-fx-translations-data--303e-prod-translations-data/models";

struct Part {
    name: &'static str,
    path: &'static str,
    /// Of the file, and of its download, which is compressed.
    bytes: u64,
    download: u64,
    sha256: &'static str,
}

const PARTS: [Part; 5] = [
    Part {
        name: "zh-en.model",
        path: "zh-en/cjk_icu_base_LQeOIbF7Sbq3XA8lsRPotw/exported/model.zhen.intgemm.alphas.bin.gz",
        bytes: 59_504_955,
        download: 44_369_188,
        sha256: "3535442962ec8f4a553cc19b206befcac689ee9cddaea44fa91e21527fc30ac2",
    },
    Part {
        name: "zh-en.words",
        path: "zh-en/cjk_icu_base_LQeOIbF7Sbq3XA8lsRPotw/exported/vocab.zhen.spm.gz",
        bytes: 1_359_697,
        download: 738_862,
        sha256: "dff594318ab7d8b7b60b844ab98ebe6b932ae8045fab15235404c787715965b3",
    },
    Part {
        name: "en-zh.model",
        path: "en-zh/llmaat_finetune10M_qe8_f2_ByQcSxGXQRqGi-UTxYE43g/exported/model.enzh.intgemm.alphas.bin.gz",
        bytes: 43_849_787,
        download: 33_375_922,
        sha256: "4e5accc141373565ddc8fa1565bceaa8d0c3482a82cab8131c719ebcc6c2157c",
    },
    Part {
        name: "en-zh.english",
        path: "en-zh/llmaat_finetune10M_qe8_f2_ByQcSxGXQRqGi-UTxYE43g/exported/srcvocab.enzh.spm.gz",
        bytes: 806_952,
        download: 407_784,
        sha256: "bd9b65504acc6d9726dd281f7defc2adb7c2c22d0688fe2f84697de25197c8c5",
    },
    Part {
        name: "en-zh.chinese",
        path: "en-zh/llmaat_finetune10M_qe8_f2_ByQcSxGXQRqGi-UTxYE43g/exported/trgvocab.enzh.spm.gz",
        bytes: 772_004,
        download: 425_748,
        sha256: "aded6993c36e440284d11cec3f6b8aef9c0e43188a772d80be342a713adf223d",
    },
];

/// The most of a sentence the models read at once: they cut off what is past 127 pieces.
const LONGEST: usize = 120;
/// A download that brings nothing for this long has stopped.
const STALLED: Duration = Duration::from_secs(30);

fn folder() -> PathBuf {
    gtk::glib::user_data_dir().join("kandong/offline")
}

fn is_there(folder: &Path, part: &Part) -> bool {
    fs::metadata(folder.join(part.name)).is_ok_and(|file| file.len() == part.bytes)
}

/// How much there is to download, in bytes.
pub fn download_size() -> u64 {
    PARTS.iter().map(|part| part.download).sum()
}

pub fn is_installed() -> bool {
    PARTS.iter().all(|part| is_there(&folder(), part))
}

pub fn remove() -> Result<(), String> {
    fs::remove_dir_all(folder()).map_err(|error| format!("The files couldn't be deleted: {error}"))
}

/// Downloads what isn't there yet, saying how much is, from 0 to 1. Blocks.
pub fn download(cancel: &Cancel, on_progress: &mut dyn FnMut(f64)) -> Result<(), Error> {
    fetch(STORE, &PARTS, &folder(), cancel, on_progress)
}

fn fetch(
    store: &str,
    parts: &'static [Part],
    folder: &Path,
    cancel: &Cancel,
    on_progress: &mut dyn FnMut(f64),
) -> Result<(), Error> {
    let unsaved = |error: io::Error| Error::Failed(format!("The download couldn't be saved: {error}"));
    fs::create_dir_all(folder).map_err(unsaved)?;
    for file in fs::read_dir(folder).map_err(unsaved)?.flatten() {
        // What a download that was stopped left.
        if file.path().extension().is_some_and(|kind| kind == "partial") {
            _ = fs::remove_file(file.path());
        }
    }
    let total: u64 = parts.iter().map(|part| part.download).sum();
    let arrived = Arc::new(AtomicU64::new(0));
    // Its own, so that giving up on one that has stalled also ends it.
    let stop = Cancel::default();
    let worker = {
        let (store, folder, arrived, stop) = (store.to_owned(), folder.to_owned(), arrived.clone(), stop.clone());
        // A read can't be interrupted, so it has a thread that can be left behind.
        std::thread::spawn(move || {
            for part in parts {
                if is_there(&folder, part) {
                    arrived.fetch_add(part.download, Ordering::Relaxed);
                } else {
                    fetch_part(&store, part, &folder, &arrived, &stop)?;
                }
            }
            Ok(())
        })
    };
    let mut last = (0, Instant::now());
    while !worker.is_finished() {
        std::thread::sleep(Duration::from_millis(100));
        let now = arrived.load(Ordering::Relaxed);
        if now != last.0 {
            last = (now, Instant::now());
            on_progress(now as f64 / total as f64);
        }
        let has_stalled = last.1.elapsed() > STALLED;
        if cancel.is_cancelled() || has_stalled {
            stop.cancel();
            cancel.check()?;
            return Err(Error::Failed("The download stopped. Check the connection, then try again.".into()));
        }
    }
    worker.join().unwrap_or_else(|_| Err(Error::Failed("The download failed.".into())))
}

/// Counts what is read through it, and ends when it is told to.
struct Counted<R> {
    from: R,
    arrived: Arc<AtomicU64>,
    stop: Cancel,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.stop.is_cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        let read = self.from.read(buffer)?;
        self.arrived.fetch_add(read as u64, Ordering::Relaxed);
        Ok(read)
    }
}

fn fetch_part(store: &str, part: &Part, folder: &Path, arrived: &Arc<AtomicU64>, stop: &Cancel) -> Result<(), Error> {
    let failed = |why: String| Error::Failed(format!("Couldn't download the translation files ({why})."));
    let response = http::agent(false).get(format!("{store}/{}", part.path)).call().map_err(|e| failed(e.to_string()))?;
    if response.status() != 200 {
        return Err(failed(format!("HTTP {}", response.status().as_u16())));
    }
    let body = Counted { from: response.into_body().into_reader(), arrived: arrived.clone(), stop: stop.clone() };
    // No more than it should be, whatever it would unpack to.
    let mut file = GzDecoder::new(body).take(part.bytes + 1);
    let partial = folder.join(format!("{}.{}.partial", part.name, gtk::glib::uuid_string_random()));
    let mut save = || -> io::Result<bool> {
        let (mut to, mut hash, mut buffer) = (File::create(&partial)?, Context::new(&SHA256), vec![0; 1 << 16]);
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hash.update(&buffer[..read]);
            to.write_all(&buffer[..read])?;
        }
        to.sync_all()?;
        let hash: String = hash.finish().as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
        let is_right = hash == part.sha256 && !stop.is_cancelled();
        if is_right {
            fs::rename(&partial, folder.join(part.name))?;
        }
        Ok(is_right)
    };
    let saved = save();
    if !matches!(saved, Ok(true)) {
        _ = fs::remove_file(&partial);
    }
    stop.check()?;
    match saved {
        Ok(true) => Ok(()),
        Ok(false) => Err(failed("a file isn't the one that was expected".into())),
        Err(error) => Err(failed(error.to_string())),
    }
}

/// What the engine was built for; without it the program would be stopped.
fn can_run() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::arch::is_x86_feature_detected!("avx2");
    #[cfg(target_arch = "aarch64")]
    return std::arch::is_aarch64_feature_detected!("i8mm");
    #[allow(unreachable_code)]
    true
}

pub struct Offline {
    name: String,
    folder: PathBuf,
}

impl Offline {
    pub fn new(config: &BackendConfig) -> Self {
        Self { name: config.name.clone(), folder: folder() }
    }
}

impl Backend for Offline {
    fn label(&self) -> String {
        self.name.clone()
    }

    fn reading_mode(&self) -> ReadingMode {
        ReadingMode::Off
    }

    fn status(&self) -> Status {
        if !can_run() {
            return Status::Unavailable("This computer's processor is too old for it.".into());
        }
        if PARTS.iter().all(|part| is_there(&self.folder, part)) {
            return Status::Ready("Works without the internet".into());
        }
        let size = download_size() / 1_000_000;
        Status::NeedsSetup(format!("Needs a download of {size} MB first, in AI → {}.", self.name), None)
    }

    fn models(&self) -> Result<Vec<Model>, Error> {
        Ok(vec![])
    }

    fn ask(&self, _: &Request, _: &Cancel, _: &mut dyn FnMut(Progress)) -> Result<Reply, Error> {
        Err(super::only_translates(&self.name))
    }

    fn translator(&self) -> Option<&dyn Translator> {
        Some(self)
    }
}

impl Translator for Offline {
    fn translate(
        &self,
        texts: &[String],
        direction: Direction,
        cancel: &Cancel,
        on_text: &mut dyn FnMut(usize, String),
    ) -> Result<(), Error> {
        if let Status::NeedsSetup(message, _) | Status::Unavailable(message) = self.status() {
            return Err(Error::Failed(message));
        }
        let file = |name: &str| self.folder.join(name);
        // Mapped rather than read, so opening it for each Lookup takes a moment and keeps no memory.
        let engine = match direction {
            Direction::Learn => Engine::load_mmapped(file("zh-en.model"), file("zh-en.words"), file("zh-en.words")),
            Direction::Reverse => Engine::load_mmapped(file("en-zh.model"), file("en-zh.english"), file("en-zh.chinese")),
        };
        let engine = engine.map_err(|error| {
            Error::Failed(format!(
                "The translation files can't be read. Delete them in the AI section and download them again. ({error})"
            ))
        })?;
        for (at, text) in texts.iter().enumerate() {
            let fits = |text: &str| engine.src_ids(text).len() <= LONGEST;
            on_text(at, by_sentence(text, direction, cancel, &fits, &|text| engine.translate(text))?);
        }
        Ok(())
    }
}

/// The models know one sentence at a time, and leave out the rest of a longer text.
fn by_sentence(
    text: &str,
    direction: Direction,
    cancel: &Cancel,
    fits: &dyn Fn(&str) -> bool,
    translate: &dyn Fn(&str) -> String,
) -> Result<String, Error> {
    let needs = |text: &str| needs_translation(text, direction);
    let mut result = String::new();
    for sentence in chunker::sentences(text) {
        let pieces = chunker::pack(vec![sentence], |piece, _| Ok::<_, Error>(!needs(piece) || fits(piece)))?;
        for piece in pieces.ok_or(Error::ContextTooLong)? {
            for (words, is_kept) in parts(&piece.text, direction) {
                cancel.check()?;
                let words = words.trim();
                // English has spaces between its sentences, and Chinese none.
                if direction == Direction::Learn && !words.is_empty() && !result.is_empty() && !result.ends_with('\n') {
                    result.push(' ');
                }
                result += &if is_kept || !needs(words) { words.to_owned() } else { tidy(&translate(words), direction) };
            }
            if piece.text.contains('\n') {
                result.push('\n');
            }
        }
    }
    Ok(result.trim().to_owned())
}

/// What to translate in a sentence, and what to keep: emoji, which make the models leave words out, and
/// for Reverse the Chinese there is already, which the English one can't read.
fn parts(sentence: &str, direction: Direction) -> Vec<(String, bool)> {
    let is_emoji = |c: char| matches!(c, '\u{2600}'..='\u{27BF}' | '\u{1F000}'..='\u{1FAFF}' | '\u{200D}' | '\u{FE0F}');
    let is_chinese = |c: char| is_han(c) || "，。！？；：、“”（）《》…".contains(c);
    let keeps_chinese = direction == Direction::Reverse && has_han(sentence);
    let mut parts: Vec<(String, bool)> = vec![];
    for c in sentence.chars() {
        let is_kept = is_emoji(c) || keeps_chinese && is_chinese(c);
        match parts.last_mut() {
            Some((text, kept)) if *kept == is_kept => text.push(c),
            _ => parts.push((c.to_string(), is_kept)),
        }
    }
    parts
}

/// Characters the model doesn't know come as their bytes: `<0xE9><0x8A>…`. And its
/// Chinese has English punctuation.
fn tidy(text: &str, direction: Direction) -> String {
    let (mut bytes, mut rest) = (vec![], text);
    while let Some(at) = rest.find("<0x") {
        bytes.extend(rest[..at].bytes());
        let code = rest.get(at + 3..at + 5).filter(|_| rest[at + 5..].starts_with('>'));
        match code.and_then(|code| u8::from_str_radix(code, 16).ok()) {
            Some(byte) => {
                bytes.push(byte);
                rest = &rest[at + 6..];
            }
            None => {
                bytes.extend(b"<0x");
                rest = &rest[at + 3..];
            }
        }
    }
    bytes.extend(rest.bytes());
    let text = String::from_utf8_lossy(&bytes).replace('\u{FFFD}', "");
    if direction == Direction::Learn {
        return text;
    }
    let mut chinese = String::new();
    for c in text.chars() {
        let last = chinese.chars().last();
        let wide = match c {
            ',' => '，',
            '?' => '？',
            '!' => '！',
            ':' => '：',
            ';' => '；',
            _ => c,
        };
        if c == ' ' && last.is_some_and(|last| "，？！：；。".contains(last)) {
            continue;
        }
        chinese.push(if last.is_some_and(|last| is_han(last) || "”）》".contains(last)) { wide } else { c });
    }
    chinese
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    use flate2::{Compression, write::GzEncoder};

    use super::*;

    #[test]
    fn translates_by_sentence() {
        let asked = std::cell::RefCell::new(vec![]);
        let run = |text: &str, direction| {
            asked.borrow_mut().clear();
            let translate = |text: &str| {
                asked.borrow_mut().push(text.to_owned());
                format!("<{}>", text.chars().count())
            };
            by_sentence(text, direction, &Cancel::default(), &|text| text.chars().count() <= 12, &translate).unwrap()
        };
        assert_eq!(run("你好。再见！\nhttps://a.example\n走吧", Direction::Learn), "<3> <3>\nhttps://a.example\n<2>");
        assert_eq!(run("好的👍🏻 明天见", Direction::Learn), "<2> 👍🏻 <3>");
        assert_eq!(run("这个 weekend 去看海，带 camera。", Direction::Reverse), "这个<7>去看海，带<6>。");
        assert_eq!(run("One. Two.", Direction::Reverse), "<4><4>");
        // Too long for the model: cut after a comma, not in the middle.
        run("我们今天一起去吃饭，然后回家休息吧。", Direction::Learn);
        assert_eq!(*asked.borrow(), ["我们今天一起去吃饭，", "然后回家休息吧。"]);
        let stopped = Cancel::default();
        stopped.cancel();
        assert_eq!(by_sentence("你好", Direction::Learn, &stopped, &|_| true, &|_| "Hi".into()), Err(Error::Cancelled));
    }

    #[test]
    fn tidies_what_the_model_writes() {
        assert_eq!(tidy("OK <0xF0><0x9F><0x91><0x8D> <0xZZ> <0xE9>", Direction::Learn), "OK 👍 <0xZZ> ");
        assert_eq!(tidy("好吗? 我,你3:30见,OK, fine", Direction::Reverse), "好吗？我，你3:30见，OK, fine");
    }

    /// Serves one body, any number of times.
    fn serve(body: Vec<u8>, promised: usize) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                while lines.next().is_some_and(|line| line.is_ok_and(|line| !line.is_empty())) {}
                _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {promised}\r\n\r\n");
                _ = stream.write_all(&body);
                if promised > body.len() {
                    std::thread::sleep(Duration::from_secs(20));
                }
            }
        });
        url
    }

    #[test]
    fn downloads_only_what_it_should() {
        static RIGHT: [Part; 1] = [Part {
            name: "a.model",
            path: "a.gz",
            bytes: 5,
            download: 25,
            sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
        }];
        static WRONG: [Part; 1] = [Part { sha256: "00", ..RIGHT[0] }];
        let folder = std::env::temp_dir().join(format!("kandong-offline-{}", std::process::id()));
        let mut gz = GzEncoder::new(vec![], Compression::default());
        gz.write_all(b"hello").unwrap();
        let gz = gz.finish().unwrap();
        let url = serve(gz.clone(), gz.len());
        let files = || fs::read_dir(&folder).unwrap().count();
        let mut progress = vec![];

        let refused = fetch(&url, &WRONG, &folder, &Cancel::default(), &mut |_| {});
        assert!(matches!(refused, Err(Error::Failed(_))) && files() == 0, "{refused:?}");

        // One that hangs is left behind as soon as the user stops it.
        let (hanging, cancel) = (serve(gz[..10].to_vec(), gz.len()), Cancel::default());
        let stop = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            stop.cancel();
        });
        let started = Instant::now();
        assert_eq!(fetch(&hanging, &RIGHT, &folder, &cancel, &mut |_| {}), Err(Error::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(5) && !is_there(&folder, &RIGHT[0]));

        fetch(&url, &RIGHT, &folder, &Cancel::default(), &mut |at| progress.push(at)).unwrap();
        assert_eq!((fs::read(folder.join("a.model")).unwrap(), files()), (b"hello".to_vec(), 1));
        assert!(progress.iter().all(|at| (0.0..=1.0).contains(at)), "{progress:?}");
        // What is there isn't fetched again.
        fetch("http://127.0.0.1:9", &RIGHT, &folder, &Cancel::default(), &mut |_| {}).unwrap();
        fs::remove_dir_all(folder).unwrap();
    }

    /// Needs the real files: `KANDONG_MODELS=folder cargo test -p kandong-linux real_models -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_models() {
        let offline = Offline { name: "Offline".into(), folder: std::env::var("KANDONG_MODELS").unwrap().into() };
        for (direction, texts) in [
            (
                Direction::Learn,
                vec![
                    "上次的钱我还没还你，今晚我请你吃火锅，行吗？",
                    "好的👍 明天见！",
                    "他昨天刚从北京回来，就被老板叫去开会了。你说气不气人？",
                    "第一行\n第二行",
                    "看看 https://example.com/a 这个链接",
                ],
            ),
            (
                Direction::Reverse,
                vec![
                    "I'll be there before seven. Don't order anything too spicy.",
                    "这个 weekend 我们一起去看海，带上你的 camera。",
                    "我想 cancel 明天的 meeting，你 OK 吗？",
                    "@老王 这个 feature 下周 launch，deadline 是 Friday",
                    "See you at 3:30, OK? 😀",
                ],
            ),
        ] {
            let texts: Vec<String> = texts.into_iter().map(str::to_owned).collect();
            let started = Instant::now();
            let show = &mut |at: usize, text: String| {
                println!("{}\n  → {text}", texts[at]);
                assert!(!text.trim().is_empty() && !text.contains("<0x"));
            };
            offline.translate(&texts, direction, &Cancel::default(), show).unwrap();
            println!("  {:?}", started.elapsed());
        }
    }
}
