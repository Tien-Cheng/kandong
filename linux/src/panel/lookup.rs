//! What happens in a Lookup, from text or a picture to its answer, and what can be asked after it.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use futures_util::future::{Either, select};
use gtk::{gdk, gio, glib};
use kandong_core::analysis::OfflineAnalysis;
use kandong_core::passages::{self, Passage};
use kandong_core::text::has_han;

use super::Panel;
use super::session::{self, Ask, Explanation, Part, Progress, Session, Status};
use crate::ai::{self, Error};
use crate::app::{Change, run};
use crate::engine::{Engine, Event};
use crate::reuse::Reusing;
use crate::settings::BackendConfig;
use crate::store::{Answered, Entry, Source};
use crate::{Lookup, capture};

/// A whole web page selected by mistake would be thousands of widgets, and as much to send.
const LONGEST_TEXT: usize = 20_000;
const BROKEN: &str = "Something went wrong in Kandong. Try again.";

impl Panel {
    pub fn open(self: Rc<Self>, source: Lookup, local: bool) {
        // Asked again while the panel still has the keyboard, the user hasn't gone back to select
        // something else: mixed Chinese and English is said the other way, and anything else closes.
        if source == Lookup::Selection && self.window.is_visible() && self.window.is_active() {
            let (can_flip, is_for) = (self.session.borrow().can_flip(), self.session.borrow().is_for(local));
            if !can_flip {
                return self.close();
            } else if is_for {
                return self.ask(Ask::Flip, None);
            }
            // The Local shortcut, on an answer from elsewhere: the same text, afresh.
            let (text, source) = (self.session.borrow().text.clone(), self.session.borrow().source);
            let config = self.app.settings().backend_for(local).cloned();
            return self.look_up(Session { source, local, config, ..Session::default() }, &text, None, false);
        }
        let config = self.app.settings().backend_for(local).cloned();
        let session = |source| Session { source, local, config: config.clone(), ..Session::default() };
        match source {
            Lookup::Text(text) => {
                self.present_when_drawn();
                self.look_up(session(Source::OtherApp), &text, None, false);
            }
            Lookup::Selection => {
                let (started, was_shown) = (session(Source::Selection), self.window.is_visible());
                self.present();
                glib::spawn_future_local(self.look_up_selection(started, was_shown));
            }
            Lookup::Clipboard => {
                let started = session(Source::Clipboard);
                self.present();
                glib::spawn_future_local(self.look_up_clipboard(started));
            }
            Lookup::Capture => {
                let started = session(Source::ScreenCapture);
                self.close();
                glib::spawn_future_local(self.capture(started));
            }
        }
    }

    /// Looks up text from the main window. `backend` is a `BackendConfig::id`; `None` is the Default one.
    pub fn look_up_text(self: Rc<Self>, text: &str, source: Source, backend: Option<&str>) {
        let settings = self.app.settings();
        let config = match backend {
            Some(id) => settings.backend(id),
            None => settings.backend_for(false),
        };
        self.present_when_drawn();
        self.look_up(Session { source, config: config.cloned(), ..Session::default() }, text, None, false);
    }

    async fn look_up_selection(self: Rc<Self>, started: Session, was_shown: bool) {
        // A Lookup on show stays until the selection is known, as it may be the same again.
        let id = if was_shown { self.current.get() } else { self.begin(started.clone()) };
        self.wait_for_keyboard().await;
        let text = self.window.primary_clipboard().read_text_future().await.ok().flatten().unwrap_or_default();
        if !self.is_current(id) {
            return;
        }
        if text.trim().is_empty() {
            let message =
                "Nothing is selected. Some apps don’t share their selection: copy the text and look up the clipboard instead.";
            self.begin(Session { status: Status::Message(message.into()), ..started });
        } else if was_shown
            && self.session.borrow().text == text.trim()
            && self.session.borrow().can_flip()
            && self.session.borrow().is_for(started.local)
        {
            // The same mixed Chinese and English again, with the panel pinned.
            self.ask(Ask::Flip, None);
        } else {
            self.look_up(started, &text, None, false);
        }
    }

    async fn look_up_clipboard(self: Rc<Self>, started: Session) {
        let id = self.begin(started);
        self.wait_for_keyboard().await;
        let clipboard = self.window.clipboard();
        let formats = clipboard.formats();
        let is_picture = formats.contain_mime_type("image/png") && !formats.contains_type(glib::Type::STRING);
        let picture = if is_picture { clipboard.read_texture_future().await.ok().flatten() } else { None };
        let text = if is_picture { None } else { clipboard.read_text_future().await.ok().flatten() };
        if !self.is_current(id) {
            return;
        }
        let started = self.session.take();
        if let Some(picture) = picture {
            self.look_up_picture(started, picture.save_to_png_bytes());
        } else if let Some(text) = text.filter(|text| !text.trim().is_empty()) {
            self.look_up(started, &text, None, false);
        } else {
            let message = if is_picture { "The picture couldn’t be read." } else { "The clipboard has no text or picture." };
            self.begin(Session { status: Status::Message(message.into()), ..started });
        }
    }

    async fn capture(self: Rc<Self>, started: Session) {
        let id = self.begin(started);
        let picture: Result<Option<gdk::Texture>, String> = capture::region().await;
        if !self.is_current(id) {
            return;
        }
        let started = self.session.take();
        match picture {
            Ok(None) => {}
            Ok(Some(picture)) => {
                self.present();
                self.look_up_picture(started, picture.save_to_png_bytes());
            }
            Err(error) => {
                self.present();
                self.begin(Session { status: Status::Message(error), ..started });
            }
        }
    }

    /// On Wayland only the app with the keyboard is told what is selected or copied.
    async fn wait_for_keyboard(&self) {
        for _ in 0..50 {
            if self.window.is_active() {
                break;
            }
            glib::timeout_future(Duration::from_millis(20)).await;
        }
    }

    /// The Backend reads the picture if it can, with Tesseract alongside, in case it can't after all
    /// and as a check on the order of its words.
    fn look_up_picture(self: &Rc<Self>, started: Session, png: glib::Bytes) {
        let config = started.config.clone();
        let started = Session { status: Status::ReadingPicture, picture: Some(png.clone()), ..started };
        let id = self.begin(started);
        let (this, cancel) = (Rc::clone(self), self.cancel.borrow().clone());
        glib::spawn_future_local(async move {
            let picture = png.clone();
            let printed = gio::spawn_blocking(move || capture::read_text(&picture));
            let mut read = Ok(String::new());
            if let Some(config) = config
                && let Ok(engine) = this.app.engine().await
            {
                let ask = gio::spawn_blocking(move || {
                    let backend = ai::backend(&config);
                    if backend.supports_images() { engine.transcribe(&png, &*backend, &cancel) } else { Ok(String::new()) }
                });
                read = ask.await.unwrap_or_else(|_| Err(Error::Failed(BROKEN.into())));
            }
            let has_read = read.as_ref().is_ok_and(|text| !text.trim().is_empty());
            // Once the Backend has read it, a slow Tesseract isn't worth waiting for.
            let printed = if has_read {
                match select(Box::pin(printed), Box::pin(glib::timeout_future(Duration::from_millis(1500)))).await {
                    Either::Left((printed, _)) => printed,
                    Either::Right(_) => Ok(Ok(String::new())),
                }
            } else {
                printed.await
            };
            if !this.is_current(id) {
                return;
            }
            let printed = printed.unwrap_or_else(|_| Err("Reading the picture failed.".into()));
            let text = capture::preferred(read.as_deref().unwrap_or_default(), printed.as_deref().unwrap_or_default());
            if text.is_empty() {
                let error = read.err().map(|error| error.to_string()).or(printed.err());
                let message = error.unwrap_or_else(|| "No text was found in the picture.".into());
                return this.set_status(Status::Message(message));
            }
            let started = this.session.take();
            this.look_up(started, &text, None, false);
        });
    }

    /// Starts a Lookup of `text`. Without a direction, Chinese is read and anything else is said in Chinese.
    fn look_up(self: &Rc<Self>, started: Session, text: &str, reverse: Option<bool>, regenerate: bool) {
        let whole = text.trim();
        let text: String = whole.chars().take(LONGEST_TEXT).collect();
        let (reverse, is_cut) = (reverse.unwrap_or(!has_han(&text)), text.len() < whole.len());
        let entry = self.app.store.record(started.source, reverse, &text);
        if let (Some(id), Some(config)) = (entry, &started.config) {
            // Known even if it never answers, so that opening the entry again asks the same one.
            self.keep(id, config, "", &[]);
        }
        self.app.changed(Change::History);
        let started = Session { status: Status::Reading, text, is_cut, reverse, entry, ..started };
        let id = self.begin(started);
        glib::spawn_future_local(Rc::clone(self).run(id, regenerate));
    }

    fn keep(&self, entry: i64, config: &BackendConfig, translation: &str, passages: &[String]) {
        let answer = Answered {
            translation,
            passages,
            backend: &ai::backend(config).label(),
            backend_id: &config.id,
            backend_was_local: config.is_on_device(),
        };
        self.app.store.set_answer(entry, &answer);
    }

    async fn run(self: Rc<Self>, id: u64, regenerate: bool) {
        let Some(engine) = self.engine(id).await else { return };
        let (text, reverse, config) = {
            let session = self.session.borrow();
            (session.text.clone(), session.reverse, session.config.clone())
        };
        if reverse {
            let parts = passages::split(&text);
            self.session.borrow_mut().parts = parts.into_iter().map(|p| Part::new(p, true)).collect();
        } else {
            let offline = engine.clone();
            let Some(analysis) = self.analysed(id, move || offline.offline(&text)).await else { return };
            self.count_encounters(&analysis);
            let mut session = self.session.borrow_mut();
            session.parts = analysis.passages.iter().map(|p| Part::new(p.passage.clone(), false)).collect();
            session.analysis = analysis;
        }
        match config {
            Some(config) => self.translate(id, engine, config, regenerate).await,
            None => {
                self.session.borrow_mut().status = Status::NoBackend;
                self.draw();
            }
        }
    }

    /// The dictionaries; `None` if this Lookup is over, or they can't be read, which is then said.
    async fn engine(self: &Rc<Self>, id: u64) -> Option<Engine> {
        let engine = self.app.engine().await;
        if self.window.is_visible() && !self.was_active.get() {
            // Only just shown: GNOME is still finding it a place, by the height it has now.
            self.wait_for_keyboard().await;
        }
        if !self.is_current(id) {
            return None;
        }
        engine.map_err(|error| self.set_status(Status::Message(error))).ok()
    }

    async fn analysed(
        self: &Rc<Self>,
        id: u64,
        read: impl FnOnce() -> OfflineAnalysis + Send + 'static,
    ) -> Option<OfflineAnalysis> {
        let analysis = gio::spawn_blocking(read).await;
        if !self.is_current(id) {
            return None;
        }
        analysis.map_err(|_| self.set_status(Status::Message(BROKEN.into()))).ok()
    }

    fn count_encounters(&self, analysis: &OfflineAnalysis) {
        let saved = self.app.workspace().saved_words();
        let mut seen: Vec<String> = analysis.words().map(|w| w.text.clone()).filter(|word| saved.contains(word)).collect();
        seen.sort();
        seen.dedup();
        if !seen.is_empty() {
            self.app.store.count_encounters(&seen);
            self.app.changed(Change::Workspace);
        }
    }

    /// Asks for the Translation, or what is missing of it.
    async fn translate(self: Rc<Self>, id: u64, engine: Engine, config: BackendConfig, regenerate: bool) {
        let (text, reverse, entry, analysis, have) = {
            let mut session = self.session.borrow_mut();
            let have = session.translated();
            for part in session.parts.iter_mut().filter(|part| part.progress != Progress::Done) {
                (part.progress, part.translation) = (Progress::Waiting, String::new());
            }
            (session.status, session.is_thinking, session.question) = (Status::Translating, false, None);
            (session.is_translated, session.is_kept_early) = (false, false);
            (session.text.clone(), session.reverse, session.entry, session.analysis.clone(), have)
        };
        self.draw();
        let backend = Arc::new(Reusing::new(ai::backend(&config), Arc::clone(&self.app.store), &text, entry, regenerate));
        let (asked, cancel, had) = (Arc::clone(&backend), self.cancel.borrow().clone(), have.clone());
        let work = move |heard: &mut dyn FnMut(Event)| {
            if reverse {
                engine.reverse(&text, &have, &*asked, &cancel, heard)
            } else {
                engine.learn(&analysis, &have, &*asked, &cancel, heard)
            }
        };
        let answer = run(work, |event| {
            if self.is_current(id) {
                self.heard(event, &had);
                self.keep_early(&config);
            }
        });
        let answer = answer.await.unwrap_or_else(|| Err(Error::Failed(BROKEN.into())));
        if !self.is_current(id) {
            return;
        }
        let was_told;
        let answer = {
            let mut session = self.session.borrow_mut();
            session.is_thinking = false;
            was_told = std::mem::take(&mut session.is_translated);
            let answer = answer.unwrap_or_else(|error| {
                // What was there before this try stays.
                let (analysis, passages) = (session.analysis.clone(), had.clone());
                let translation = if passages.is_empty() { String::new() } else { session.translation.clone() };
                crate::engine::Answer { analysis, passages, translation, error: Some(error), ..Default::default() }
            });
            for part in session.parts.iter_mut().filter(|part| part.needs_translation) {
                part.translation = answer.passages.get(&part.passage.id).cloned().unwrap_or_default();
                part.progress = if part.translation.is_empty() { Progress::Missing } else { Progress::Done };
            }
            if !answer.analysis.segments.is_empty() {
                session.analysis = answer.analysis.clone();
            }
            session.translation = answer.translation.clone();
            if !answer.note.is_empty() {
                session.note = answer.note.clone();
            }
            // Only if this was all of the Translation: the rest may be new.
            session.reused = if had.is_empty() && answer.error.is_none() { backend.reused_date() } else { None };
            session.status = answer.error.as_ref().map_or(Status::Done, |error| Status::Failed(error.to_string()));
            answer
        };
        if answer.error.is_none() {
            backend.commit();
        } else {
            self.check_backends();
        }
        let has_more = !answer.translation.is_empty() && answer.passages.len() != had.len();
        let was_kept = self.session.borrow().is_kept_early;
        if was_kept || has_more || answer.error.is_none() {
            self.keep_answer(&config);
            if !was_told && !answer.translation.is_empty() {
                self.announce(if reverse { "Chinese ready" } else { "Translation ready" });
            }
        }
        self.draw();
        if answer.error.is_none() && config.can_explain() && self.app.settings().always_explain {
            let session = self.session.borrow();
            let part = session.parts.iter().position(|part| part.chinese(reverse).is_some());
            let is_explained = session.explanation.is_shown() || session.parts.iter().any(|part| part.explanation.is_shown());
            let is_ready = !is_explained && (part.is_some() || !session.is_long());
            drop(session);
            if is_ready {
                self.explain(part, config, false, false);
            }
        }
    }

    /// Keeps the Translation in History with the Backend that gave it.
    fn keep_answer(&self, config: &BackendConfig) {
        let (entry, translation, passages) = {
            let session = self.session.borrow();
            let passages: Vec<String> = session.parts.iter().map(|part| part.translation.clone()).collect();
            (session.entry, session.translation.clone(), passages)
        };
        if let Some(entry) = entry {
            self.keep(entry, config, &translation, &passages);
            self.app.changed(Change::History);
        }
    }

    /// Once the whole Translation is here it can be copied and is kept, even if the panel is closed
    /// while the Backend is still asked about readings.
    fn keep_early(self: &Rc<Self>, config: &BackendConfig) {
        let reverse = {
            let mut session = self.session.borrow_mut();
            let is_whole = if session.is_long() {
                session.untranslated() == 0 && session.parts.iter().all(|part| part.progress == Progress::Done)
            } else {
                // A short text's Chinese is read once it is whole. English comes with its readings.
                session.reverse && session.has_chinese()
            };
            if session.is_translated || !is_whole {
                return;
            }
            if session.is_long() {
                session.translation = session.joined();
            }
            (session.is_translated, session.is_kept_early) = (true, true);
            session.reverse
        };
        self.keep_answer(config);
        self.announce(if reverse { "Chinese ready" } else { "Translation ready" });
        self.draw_answer();
        self.draw_foot();
    }

    /// Shows what has arrived of the Translation. `had` is what was there before.
    fn heard(self: &Rc<Self>, event: Event, had: &BTreeMap<i64, String>) {
        let mut session = self.session.borrow_mut();
        let was_thinking = std::mem::replace(&mut session.is_thinking, matches!(event, Event::Thinking));
        match event {
            Event::Thinking => {
                drop(session);
                self.draw_answer();
            }
            Event::Translation(text) => {
                let is_first = was_thinking || session.translation.is_empty() != text.is_empty();
                session.translation = text;
                drop(session);
                self.draw_row(0);
                if is_first {
                    self.draw_answer();
                }
            }
            Event::Passages { texts, writing } => {
                let mut changed = vec![];
                for (at, part) in session.parts.iter_mut().enumerate() {
                    let id = part.passage.id;
                    if !part.needs_translation || had.contains_key(&id) {
                        continue;
                    }
                    // One that was shown but didn't count (a copy, say) is waiting again.
                    let text = texts.get(&id).cloned().unwrap_or_default();
                    let progress = match writing {
                        Some(writing) if writing == id => Progress::Writing,
                        _ if text.is_empty() => Progress::Waiting,
                        _ => Progress::Done,
                    };
                    if part.translation != text || part.progress != progress {
                        (part.translation, part.progress) = (text, progress);
                        changed.push(at);
                    }
                }
                // The engine looks at each one once it is whole, and asks again for a copy or half a Translation.
                let is_turned_down = session.untranslated() > 0 && std::mem::take(&mut session.is_translated);
                drop(session);
                changed.into_iter().for_each(|at| self.draw_row(at));
                if is_turned_down {
                    self.draw_foot();
                }
                self.draw_progress();
            }
            Event::Analysis(analysis) => {
                session.analysis = analysis;
                // For Reverse the words before it may have changed.
                session.selected = session.selected.filter(|at| session.analysis.segments.get(*at).is_some_and(|s| s.is_word()));
                drop(session);
                self.draw_rows();
                self.draw_grammar();
                self.draw_words();
            }
        }
    }

    /// Does what only a Backend can do: `with` the one the user picked, else the one this Lookup used.
    /// Never another one: if it is gone, the user is asked.
    pub(super) fn ask(self: &Rc<Self>, ask: Ask, with: Option<BackendConfig>) {
        let settings = self.app.settings();
        let config = {
            let mut session = self.session.borrow_mut();
            if session.text.is_empty() && session.picture.is_none() || ask == Ask::Flip && !session.can_flip() {
                return;
            }
            let explains = matches!(ask, Ask::Explain { .. });
            if let Ask::Explain { part, .. } = ask
                && session.to_explain(part).is_none()
            {
                return;
            }
            let explainer = session.explainer.as_ref().filter(|_| explains);
            let used = explainer.or(session.config.as_ref()).map(|used| session::latest(&settings, used));
            let used = used.filter(|used| !explains || used.can_explain());
            let Some(config) = with.clone().or(used) else {
                // Flipping text that has no Backend to ask still reads it the other way.
                if session.missing.is_none() && !explains {
                    drop(session);
                    return self.look_up_again(None, ask);
                }
                session.question = (session.missing.is_some() || session.config.is_some()).then_some(ask);
                let is_asking = session.question.is_some();
                drop(session);
                return if is_asking {
                    self.draw()
                } else {
                    self.say_briefly("Explaining needs a Backend, and there is none yet.")
                };
            };
            session.question = None;
            config
        };
        match ask {
            Ask::Explain { part, regenerate } => {
                self.explain(part, config, with.is_some(), regenerate);
                // Where a long text's question was.
                self.draw_foot();
                self.scroll_to_explanation(part);
            }
            Ask::Rest if self.session.borrow().untranslated() > 0 => {
                let id = self.current.get();
                {
                    let mut session = self.session.borrow_mut();
                    if session.status == Status::Translating {
                        return;
                    }
                    (session.config, session.missing, session.status) = (Some(config.clone()), None, Status::Translating);
                    session.reused = None;
                }
                let this = Rc::clone(self);
                glib::spawn_future_local(async move {
                    let Some(engine) = this.engine(id).await else { return };
                    this.translate(id, engine, config, false).await;
                });
            }
            _ => self.look_up_again(Some(config), ask),
        }
    }

    fn look_up_again(self: &Rc<Self>, config: Option<BackendConfig>, ask: Ask) {
        let old = self.session.borrow();
        let (text, reverse, picture) = (old.text.clone(), old.reverse, old.picture.clone());
        let started = Session { source: old.source, local: old.local, config, is_cut: old.is_cut, ..Session::default() };
        drop(old);
        match picture {
            Some(picture) if text.is_empty() => self.look_up_picture(started, picture),
            _ => self.look_up(Session { picture, ..started }, &text, Some(reverse != (ask == Ask::Flip)), ask == Ask::Regenerate),
        }
    }

    /// Tries what went wrong, or else the whole Lookup, with a Backend the user picked. Settings stay
    /// as they are.
    pub(super) fn try_with(self: &Rc<Self>, config: BackendConfig) {
        let ask = {
            let session = self.session.borrow();
            let is_partly_done = !session.translated().is_empty() && session.untranslated() > 0;
            if is_partly_done && session.status != Status::Translating {
                Ask::Rest
            } else if session.status == Status::Done && session.explanation.error.is_some() && config.can_explain() {
                Ask::Explain { part: None, regenerate: false }
            } else {
                Ask::Again
            }
        };
        self.ask(ask, Some(config));
    }

    fn explain(self: &Rc<Self>, part: Option<usize>, config: BackendConfig, was_picked: bool, regenerate: bool) {
        let id = self.current.get();
        let (chinese, english, text, entry) = {
            let mut session = self.session.borrow_mut();
            let Some((chinese, english)) = session.to_explain(part) else { return };
            let Some(explanation) = session.explanation_mut(part) else { return };
            if explanation.is_writing || explanation.is_shown() && explanation.error.is_none() && !regenerate && !was_picked {
                return;
            }
            *explanation = Explanation { is_writing: true, ..Explanation::default() };
            if was_picked {
                session.explainer = Some(config.clone());
            }
            (chinese, english, session.text.clone(), session.entry)
        };
        self.draw_explanation(part);
        // The buttons that ask for one go.
        self.draw_answer();
        let backend = Arc::new(Reusing::new(ai::backend(&config), Arc::clone(&self.app.store), &text, entry, regenerate));
        let (this, asked, cancel) = (Rc::clone(self), Arc::clone(&backend), self.cancel.borrow().clone());
        glib::spawn_future_local(async move {
            let Some(engine) = this.engine(id).await else { return };
            let work = move |heard: &mut dyn FnMut(String)| {
                engine.explain(&chinese, &english, &*asked, &cancel, &mut |text| heard(text.to_owned()))
            };
            let show = |edit: &dyn Fn(&mut Explanation)| {
                if this.is_current(id) {
                    this.session.borrow_mut().explanation_mut(part).into_iter().for_each(edit);
                    this.draw_explanation(part);
                }
            };
            let answer = run(work, |text| show(&|explanation| explanation.text.clone_from(&text))).await;
            if !this.is_current(id) {
                return;
            }
            match answer.unwrap_or_else(|| Err(Error::Failed(BROKEN.into()))) {
                Ok(text) => {
                    backend.commit();
                    show(&|explanation| (explanation.text, explanation.is_writing) = (text.clone(), false));
                    this.announce("Explanation ready");
                }
                Err(error) => {
                    show(&|explanation| (explanation.error, explanation.is_writing) = (Some(error.to_string()), false));
                    this.check_backends();
                }
            }
        });
    }

    /// Shows a History entry with its saved Translation, without asking a Backend; looks it up again
    /// if it has none.
    pub fn reopen(self: Rc<Self>, entry: &Entry) {
        let settings = self.app.settings();
        let config = session::backend_of(&settings, entry);
        self.present_when_drawn();
        if entry.translation.is_empty() {
            // The Backend it was meant for, else the Default if that keeps text on this computer; else ask.
            let fallback = settings.backend_for(false).filter(|b| entry.backend_id.is_empty() && b.is_on_device());
            if let Some(config) = config.as_ref().or(fallback) {
                let started = Session { source: Source::History, config: Some(config.clone()), ..Session::default() };
                return self.look_up(started, &entry.text, Some(entry.reverse), false);
            }
        }
        let missing = config.is_none().then(|| entry.backend.clone());
        let id = self.begin(Session {
            source: entry.source,
            question: (missing.is_some() && entry.translation.is_empty()).then_some(Ask::Again),
            missing,
            config,
            text: entry.text.clone(),
            reverse: entry.reverse,
            translation: entry.translation.clone(),
            entry: Some(entry.id),
            is_reopened: true,
            ..Session::default()
        });
        let entry = entry.clone();
        glib::spawn_future_local(async move {
            let Some(engine) = self.engine(id).await else { return };
            let split = passages::split(&entry.text);
            // Passages read the way they were translated; an older entry's Translation is shown whole.
            let is_kept = !split.is_empty() && split.len() == entry.passages.len();
            let mut parts: Vec<Part> = split.into_iter().map(|p| Part::new(p, entry.reverse)).collect();
            for (at, part) in parts.iter_mut().enumerate() {
                let translation = entry.passages.get(at).filter(|_| is_kept).cloned().unwrap_or_default();
                let is_missing = is_kept && translation.is_empty() && part.needs_translation;
                (part.translation, part.progress) = (translation, if is_missing { Progress::Missing } else { Progress::Done });
            }
            let chinese: Option<Vec<Passage>> = (entry.reverse && is_kept).then(|| {
                let text = |part: &Part| Some(Passage { text: part.chinese(true)?.replace('\n', ""), ..part.passage.clone() });
                parts.iter().filter_map(text).collect()
            });
            let text = if entry.reverse { entry.translation.clone() } else { entry.text.clone() };
            let read = move || match chinese {
                Some(chinese) => engine.analyzer.analyze_passages(&chinese, &text),
                None => engine.offline(&text),
            };
            let Some(analysis) = self.analysed(id, read).await else { return };
            {
                let mut session = self.session.borrow_mut();
                if entry.reverse && !is_kept {
                    // An old entry's Chinese, long enough for Passages of its own, has no English beside them.
                    parts = analysis.passages.iter().map(|p| Part::new(p.passage.clone(), false)).collect();
                    for part in &mut parts {
                        (part.translation, part.progress) = (part.passage.text.clone(), Progress::Done);
                    }
                    session.hides_source = !parts.is_empty();
                }
                (session.parts, session.analysis, session.status) = (parts, analysis, Status::Done);
            }
            self.draw();
        });
    }
}
