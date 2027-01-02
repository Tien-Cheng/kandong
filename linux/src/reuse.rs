//! Answers a request with an earlier answer when the same model was asked exactly the same thing (ADR 0011).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ring::digest::{Context, SHA256};
use serde_json::Value;

use crate::ai::{Backend, Cancel, Error, Model, Progress, Reply, Request, Status, Translator};
use crate::settings::{ReadingMode, Task};
use crate::store::Store;

/// Raise when replies are read differently, so older answers aren't used.
const VERSION: &str = "1";
/// How long what was looked up to measure a request is still right for sending it.
const MODEL_LIFETIME: Duration = Duration::from_secs(2);

/// Made for one Lookup, Retry or Explanation at a time. A reply is kept only once `accept` says it
/// was good.
pub struct Reusing {
    base: Arc<dyn Backend>,
    store: Arc<Store>,
    text: String,
    entry: Option<i64>,
    regenerate: bool,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Who would answer the requests that were measured and not sent yet, by what they ask.
    models: HashMap<String, (Option<String>, Instant)>,
    /// Whole replies nobody has accepted yet: their key and text, by what was asked.
    finished: HashMap<String, (String, String)>,
    has_asked: bool,
    oldest_reused: Option<f64>,
    regeneration: Regeneration,
}

/// The new answers of a Regenerate, until all of it is in.
#[derive(Default)]
struct Regeneration {
    staged: HashMap<String, String>,
    /// What was asked for, including what had to be asked in parts this time: the old answers to it go,
    /// or they would come back.
    superseded: HashSet<String>,
    model: Option<String>,
    /// Some of what is shown isn't worth keeping, or not all of it is one model's: the old answers stay.
    is_spoiled: bool,
    is_done: bool,
}

impl Reusing {
    /// `text` is the whole text looked up and `entry` its History entry: answers belong to them, and
    /// without an entry none are kept. `regenerate` always asks, and replaces what was kept.
    pub fn new(base: Arc<dyn Backend>, store: Arc<Store>, text: &str, entry: Option<i64>, regenerate: bool) -> Self {
        Self { base, store, text: text.to_owned(), entry, regenerate, state: Mutex::default() }
    }

    /// When everything so far was answered before: when the oldest answer was given, in Unix seconds.
    /// A Translation stays a Reused answer even if how it reads had to be asked again.
    pub fn reused_date(&self) -> Option<f64> {
        let state = self.state();
        state.oldest_reused.filter(|_| !state.has_asked)
    }

    /// Regenerate: all of it worked, so the new answers replace the old.
    pub fn commit(&self) {
        let (staged, superseded) = {
            let regeneration = &mut self.state().regeneration;
            if std::mem::replace(&mut regeneration.is_done, true) || regeneration.is_spoiled || regeneration.staged.is_empty() {
                return;
            }
            (std::mem::take(&mut regeneration.staged), std::mem::take(&mut regeneration.superseded))
        };
        if let Some(entry) = self.entry {
            self.store.keep_answers(&staged, &superseded, &self.text, entry);
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    /// The key of an answer, and who would give it. `None` when it can't be reused: an image, or no
    /// telling which model would answer.
    fn key(&self, request: &Request, is_sending: bool) -> Option<(String, String)> {
        if request.image.is_some() {
            return None;
        }
        let content = content(request);
        let known = {
            let models = &mut self.state().models;
            if is_sending { models.remove(&content) } else { models.get(&content).cloned() }
        };
        let model = match known.filter(|(_, at)| at.elapsed() < MODEL_LIFETIME) {
            Some((model, _)) => model,
            None => {
                let model = self.base.identity(request.task);
                if !is_sending {
                    self.state().models.insert(content.clone(), (model.clone(), Instant::now()));
                }
                model
            }
        }?;
        Some((digest(&[VERSION, &model, &self.text, &content]), model))
    }
}

/// Everything the model is told.
fn content(request: &Request) -> String {
    let schema = request.schema.as_ref().map(Value::to_string).unwrap_or_default();
    let task = match request.task {
        Task::Translate => "translate",
        Task::Explain => "explain",
    };
    digest(&[&request.system, &request.user, &schema, task])
}

fn digest(parts: &[&str]) -> String {
    let mut hash = Context::new(&SHA256);
    for part in parts {
        // Lengths first, so text can't move between parts unnoticed.
        hash.update(format!("{}:", part.len()).as_bytes());
        hash.update(part.as_bytes());
    }
    hash.finish().as_ref().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether only readings are asked for. They go with a Translation that is there already, so they
/// don't decide whether it is new, or worth keeping.
fn is_only_readings(request: &Request) -> bool {
    let asked = request.schema.as_ref().and_then(|schema| schema["properties"].as_object());
    asked.is_some_and(|asked| asked.keys().all(|key| key == "readings" || key == "readingCorrections"))
}

impl Backend for Reusing {
    fn label(&self) -> String {
        self.base.label()
    }

    fn reading_mode(&self) -> ReadingMode {
        self.base.reading_mode()
    }

    fn supports_images(&self) -> bool {
        self.base.supports_images()
    }

    fn fits(&self, request: &Request) -> Option<bool> {
        // It was answered before, so it fits; measuring may be slow.
        if !self.regenerate && self.key(request, false).is_some_and(|(key, _)| self.store.has_answer(&key)) {
            return Some(true);
        }
        let fits = self.base.fits(request);
        // It will be asked another way, though it was answered whole before.
        if self.regenerate
            && fits == Some(false)
            && !is_only_readings(request)
            && let Some((key, _)) = self.key(request, false)
        {
            self.state().regeneration.superseded.insert(key);
        }
        fits
    }

    fn status(&self) -> Status {
        self.base.status()
    }

    fn models(&self) -> Result<Vec<Model>, Error> {
        self.base.models()
    }

    fn ask(&self, request: &Request, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> Result<Reply, Error> {
        let asking = self.key(request, true);
        cancel.check()?;
        if !self.regenerate
            && let Some((text, date)) = asking.as_ref().and_then(|(key, _)| self.store.answer(key))
        {
            let mut state = self.state();
            state.oldest_reused = Some(state.oldest_reused.map_or(date, |oldest| oldest.min(date)));
            drop(state);
            on_progress(Progress::Text(&text));
            return Ok(Reply { text, is_complete: true });
        }
        let matters = !is_only_readings(request);
        if matters {
            let mut state = self.state();
            state.has_asked = true;
            let regeneration = &mut state.regeneration;
            match &asking {
                Some((key, model)) => {
                    regeneration.superseded.insert(key.clone());
                    regeneration.is_spoiled |= regeneration.model.replace(model.clone()).is_some_and(|before| before != *model);
                }
                // No telling whose answer this will be, so it can't take the old one's place.
                None => regeneration.is_spoiled = true,
            }
        }
        let reply = self.base.ask(request, cancel, on_progress)?;
        // A Backend that was told to stop may return what it had.
        cancel.check()?;
        // With no model set, the server's first answers, and that may have changed meanwhile.
        let same = asking.filter(|(_, model)| reply.is_complete && self.base.identity(request.task).as_ref() == Some(model));
        let mut state = self.state();
        match same {
            Some((key, _)) => _ = state.finished.insert(content(request), (key, reply.text.clone())),
            None => state.regeneration.is_spoiled |= matters,
        }
        Ok(reply)
    }

    fn identity(&self, task: Task) -> Option<String> {
        self.base.identity(task)
    }

    /// Always asked afresh, as on the Mac.
    fn translator(&self) -> Option<&dyn Translator> {
        self.base.translator()
    }

    /// Keeps the reply, now that it has been read; a Regenerate's waits for `commit`.
    fn accept(&self, request: &Request, is_keepable: bool) {
        let mut state = self.state();
        let Some((key, reply)) = state.finished.remove(&content(request)) else { return };
        if !is_keepable {
            state.regeneration.is_spoiled |= !is_only_readings(request);
        } else if self.regenerate && !state.regeneration.is_done {
            state.regeneration.staged.insert(key, reply);
        } else if let Some(entry) = self.entry {
            drop(state);
            self.store.keep_answers(&HashMap::from([(key, reply)]), &HashSet::new(), &self.text, entry);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::json;

    use super::*;
    use crate::store::Source;

    #[derive(Clone, Copy, PartialEq)]
    enum Habit {
        Answers,
        StopsEarly,
        Fails,
        /// Returns half an answer when told to stop.
        IsStopped,
    }

    /// Answers with a numbered reply, so a reused one can be told from a new one.
    struct Numbered {
        model: Mutex<Option<&'static str>>,
        habit: Mutex<Habit>,
        fits: Mutex<bool>,
        asked: AtomicUsize,
        measured: AtomicUsize,
    }

    impl Backend for Numbered {
        fn label(&self) -> String {
            "Numbered".into()
        }
        fn reading_mode(&self) -> ReadingMode {
            ReadingMode::Off
        }
        fn fits(&self, _: &Request) -> Option<bool> {
            self.measured.fetch_add(1, Ordering::Relaxed);
            Some(*self.fits.lock().unwrap())
        }
        fn status(&self) -> Status {
            Status::Ready(String::new())
        }
        fn models(&self) -> Result<Vec<Model>, Error> {
            Ok(vec![])
        }
        fn identity(&self, _: Task) -> Option<String> {
            self.model.lock().unwrap().map(str::to_owned)
        }
        fn ask(&self, _: &Request, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> Result<Reply, Error> {
            let text = format!("reply {}", self.asked.fetch_add(1, Ordering::Relaxed) + 1);
            on_progress(Progress::Text(&text));
            let habit = *self.habit.lock().unwrap();
            match habit {
                Habit::Fails => return Err(Error::Failed("cut off".into())),
                Habit::IsStopped => cancel.cancel(),
                _ => {}
            }
            Ok(Reply { text, is_complete: habit != Habit::StopsEarly })
        }
    }

    struct Test {
        base: Arc<Numbered>,
        store: Arc<Store>,
        entry: i64,
    }

    fn request(user: &str) -> Request {
        Request { system: "s".into(), user: user.into(), ..Default::default() }
    }

    impl Test {
        fn new() -> Self {
            let base = Numbered {
                model: Mutex::new(Some("model-a")),
                habit: Mutex::new(Habit::Answers),
                fits: Mutex::new(true),
                asked: AtomicUsize::new(0),
                measured: AtomicUsize::new(0),
            };
            let store = Arc::new(Store::in_memory());
            let entry = store.record(Source::Selection, false, "你好").unwrap();
            Self { base: Arc::new(base), store, entry }
        }

        fn reusing(&self, regenerate: bool) -> Reusing {
            Reusing::new(self.base.clone(), self.store.clone(), "你好", Some(self.entry), regenerate)
        }

        /// Asks as each Lookup does, and accepts the reply.
        fn ask(&self, request: &Request, regenerate: bool) -> String {
            let backend = self.reusing(regenerate);
            let reply = send(&backend, request).unwrap();
            backend.accept(request, true);
            backend.commit();
            reply
        }

        fn reply(&self, user: &str) -> String {
            self.ask(&request(user), false)
        }

        fn set(&self, habit: Habit) {
            *self.base.habit.lock().unwrap() = habit;
        }

        fn load(&self, model: Option<&'static str>) {
            *self.base.model.lock().unwrap() = model;
        }
    }

    fn send(backend: &Reusing, request: &Request) -> Result<String, Error> {
        backend.ask(request, &Cancel::default(), &mut |_| {}).map(|reply| reply.text)
    }

    #[test]
    fn reuses_an_identical_request_only() {
        let test = Test::new();
        assert_eq!(test.reply("u"), "reply 1");
        let (again, mut shown) = (test.reusing(false), vec![]);
        assert_eq!(again.fits(&request("u")), Some(true));
        assert_eq!(test.base.measured.load(Ordering::Relaxed), 0);
        let reply = again.ask(&request("u"), &Cancel::default(), &mut |progress| {
            if let Progress::Text(text) = progress {
                shown.push(text.to_owned());
            }
        });
        assert_eq!((reply.unwrap().text, shown), ("reply 1".into(), vec!["reply 1".into()]));
        assert!(again.reused_date().is_some());
        send(&again, &request("new")).unwrap();
        assert_eq!(again.reused_date(), None);

        let base = request("u");
        for (number, changed) in [
            Request { system: "s2".into(), ..base.clone() },
            Request { system: "su".into(), user: String::new(), ..base.clone() },
            Request { schema: Some(json!({})), ..base.clone() },
            Request { task: Task::Explain, ..base.clone() },
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(test.ask(changed, false), format!("reply {}", number + 3));
        }
        test.load(Some("model-b"));
        assert_eq!(test.reply("u"), "reply 7");
        test.load(Some("model-a"));
        assert_eq!(test.reply("u"), "reply 1");
        // The same passage in another text has an answer of its own.
        let other = test.store.record(Source::Selection, false, "再见");
        let other = Reusing::new(test.base.clone(), test.store.clone(), "再见", other, false);
        assert_eq!(send(&other, &base).unwrap(), "reply 8");
    }

    #[test]
    fn keeps_only_good_whole_replies_of_a_known_model() {
        let test = Test::new();
        for (user, habit) in [("early", Habit::StopsEarly), ("fails", Habit::Fails), ("stopped", Habit::IsStopped)] {
            test.set(habit);
            let backend = test.reusing(false);
            let reply = send(&backend, &request(user));
            assert_eq!(reply.is_ok(), habit == Habit::StopsEarly);
            backend.accept(&request(user), true);
            test.set(Habit::Answers);
            assert!(!test.reusing(false).key(&request(user), false).is_some_and(|(key, _)| test.store.has_answer(&key)));
        }
        let (backend, asked) = (test.reusing(false), || test.base.asked.load(Ordering::Relaxed));
        send(&backend, &request("u")).unwrap(); // Never accepted.
        send(&backend, &request("v")).unwrap();
        backend.accept(&request("v"), false);
        let before = asked();
        test.reply("u");
        test.reply("v");
        assert_eq!(asked(), before + 2);
        test.load(None);
        test.reply("u");
        test.load(Some("model-a"));
        let image = Request { image: Some(vec![1]), ..request("u") };
        test.ask(&image, false);
        test.ask(&image, false);
        assert_eq!(asked(), before + 5);
        // Nor anything for a Lookup deleted meanwhile.
        let backend = test.reusing(false);
        send(&backend, &request("w")).unwrap();
        test.store.delete(test.entry);
        backend.accept(&request("w"), true);
        assert!(!test.store.has_answer(&backend.key(&request("w"), false).unwrap().0));
    }

    #[test]
    fn notices_a_model_loaded_between_requests() {
        let test = Test::new();
        test.reply("2");
        let backend = test.reusing(false);
        backend.fits(&request("1"));
        send(&backend, &request("1")).unwrap();
        test.load(Some("model-b"));
        assert_eq!(send(&backend, &request("2")).unwrap(), "reply 3");
    }

    #[test]
    fn regenerate_replaces_everything_together() {
        let test = Test::new();
        assert_eq!((test.reply("1"), test.reply("2")), ("reply 1".into(), "reply 2".into()));
        let backend = test.reusing(true);
        for (user, reply) in [("1", "reply 3"), ("2", "reply 4")] {
            assert_eq!(send(&backend, &request(user)).unwrap(), reply);
            backend.accept(&request(user), true);
            assert_eq!(test.reply("1"), "reply 1");
        }
        backend.commit();
        assert_eq!((test.reply("1"), test.reply("2")), ("reply 3".into(), "reply 4".into()));
    }

    #[test]
    fn a_regenerate_in_parts_drops_the_old_whole() {
        let test = Test::new();
        test.reply("u");
        let backend = test.reusing(true);
        // It no longer fits, so it is never even sent.
        *test.base.fits.lock().unwrap() = false;
        assert_eq!(backend.fits(&request("u")), Some(false));
        assert_eq!(send(&backend, &request("part")).unwrap(), "reply 2");
        backend.accept(&request("part"), true);
        backend.commit();
        assert_eq!((test.reply("part"), test.reply("u")), ("reply 2".into(), "reply 3".into()));
    }

    #[test]
    fn a_regenerate_that_goes_wrong_changes_nothing() {
        for (habit, model, is_keepable) in [
            (Habit::Fails, Some("model-a"), true),
            (Habit::StopsEarly, Some("model-a"), true),
            (Habit::Answers, Some("model-a"), false),
            (Habit::Answers, Some("model-b"), true),
            (Habit::Answers, None, true),
        ] {
            let test = Test::new();
            test.reply("1");
            test.reply("2");
            let backend = test.reusing(true);
            send(&backend, &request("1")).unwrap();
            backend.accept(&request("1"), true);
            test.set(habit);
            test.load(model);
            // The caller commits only what worked.
            if send(&backend, &request("2")).is_ok() {
                backend.accept(&request("2"), is_keepable);
                backend.commit();
            }
            test.set(Habit::Answers);
            test.load(Some("model-a"));
            assert_eq!((test.reply("1"), test.reply("2")), ("reply 1".into(), "reply 2".into()));
        }
    }

    #[test]
    fn readings_dont_decide_about_their_translation() {
        let test = Test::new();
        test.reply("u");
        let readings = Request { schema: Some(json!({ "properties": { "readings": {} } })), ..request("r") };
        let backend = test.reusing(false);
        send(&backend, &request("u")).unwrap();
        send(&backend, &readings).unwrap();
        assert!(backend.reused_date().is_some());

        let backend = test.reusing(true);
        for (request, is_keepable) in [(&request("u"), true), (&readings, false)] {
            send(&backend, request).unwrap();
            backend.accept(request, is_keepable);
        }
        backend.commit();
        assert_eq!(test.reply("u"), "reply 3");
    }
}
