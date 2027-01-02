//! One Lookup from its text to its Result. It does the steps and keeps what they come to, so that an
//! app only draws it.
//!
//! `read`, `translate` and `explain` block until they are done. An app calls `read` and then
//! `translate` on one thread, and may `explain` on another once the Translation is in.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::analysis::OfflineAnalysis;
use crate::backend::{Backend, BackendError, Cancel, Event};
use crate::lookup::{Asking, ExplanationParts, LookupEngine, Pace, PassageProgress, PassageReplies, Progress, needs_translation};
use crate::passages::{self, Passage};
use crate::replies;
use crate::request::Direction;
use crate::text::has_han;

/// Everything a panel shows for one Lookup, so far.
#[derive(Clone, Debug)]
pub struct LookupState {
    pub source: String,
    pub direction: Direction,
    /// The Chinese, read: the source, or in Reverse its Translation once there is some.
    pub analysis: Option<Arc<OfflineAnalysis>>,
    pub status: Status,
    /// In Reverse, the Chinese. Partly there while it comes in, or when some Passages are missing.
    pub translation: String,
    /// Reverse: a remark on how formal it sounds, possibly empty.
    pub note: String,
    /// A long text's Passages; empty when it is shown whole.
    pub passages: Vec<PassageState>,
    pub explanation: Explanation,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    /// No Backend has been asked.
    #[default]
    Unasked,
    Translating {
        /// The model is thinking before it answers.
        is_thinking: bool,
        /// How many parts are done, and of how many if it is known; none when the text is sent whole.
        parts: Option<(usize, Option<usize>)>,
    },
    /// Some Passages may still be missing, if the model kept leaving them out.
    Done,
    Failed(String),
}

impl Status {
    const ASKED: Self = Self::Translating { is_thinking: false, parts: None };

    pub fn is_translating(&self) -> bool {
        matches!(self, Self::Translating { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassageState {
    pub passage: Passage,
    pub translation: String,
    pub progress: PassageStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassageStatus {
    Waiting,
    Translating,
    /// Translated, or nothing in it to translate: then its Translation is its text.
    Done,
    /// It was asked for and didn't come.
    Missing,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Explanation {
    /// Markdown.
    pub text: String,
    pub is_running: bool,
    pub is_thinking: bool,
    pub error: Option<String>,
    /// Text too long for the Backend is explained a part at a time, as the user asks for more.
    pub parts: ExplanationParts,
}

impl Explanation {
    pub fn has_more(&self) -> bool {
        self.parts.current().is_some()
    }
}

impl LookupState {
    fn missing(&self) -> Vec<Passage> {
        let missing = self.passages.iter().filter(|state| state.progress != PassageStatus::Done);
        missing.map(|state| state.passage.clone()).collect()
    }

    /// Whether the Backend left some of a long text out.
    pub fn is_partial(&self) -> bool {
        self.passages.iter().any(|state| state.progress == PassageStatus::Missing)
    }

    /// Whether there is Chinese still to explain, and nothing it must wait for.
    pub fn can_explain(&self) -> bool {
        let has_chinese = self.analysis.as_ref().is_some_and(|analysis| analysis.words().next().is_some());
        let is_explained = self.explanation.parts.count() > 0 && !self.explanation.has_more();
        has_chinese && !self.status.is_translating() && !self.explanation.is_running && !is_explained
    }

    fn join_passages(&mut self) {
        let texts: HashMap<i64, &str> =
            self.passages.iter().map(|state| (state.passage.id, state.translation.as_str())).collect();
        let passages: Vec<Passage> = self.passages.iter().map(|state| state.passage.clone()).collect();
        self.translation = passages::join(&passages, self.direction == Direction::Learn, |passage| texts[&passage.id]);
    }
}

pub struct Session {
    engine: Arc<LookupEngine>,
    state: Mutex<LookupState>,
    cancel: Cancel,
    /// Stops asking how a long text reads in context, when more of it is translated: it would write its
    /// readings over the new Passages'.
    reading: Mutex<Cancel>,
    on_change: Box<dyn Fn(&LookupState) + Send + Sync>,
}

impl Session {
    /// `on_change` hears of every change, in order, on the thread that made it; it mustn't call the
    /// session. Without a direction, text with any Chinese in it is read, and other text said in Chinese.
    pub fn new(
        engine: Arc<LookupEngine>,
        text: &str,
        direction: Option<Direction>,
        on_change: impl Fn(&LookupState) + Send + Sync + 'static,
    ) -> Self {
        let source = text.trim().to_owned();
        let state = LookupState {
            direction: direction.unwrap_or_else(|| Direction::of(&source)),
            source,
            analysis: None,
            status: Status::default(),
            translation: String::new(),
            note: String::new(),
            passages: vec![],
            explanation: Explanation::default(),
        };
        Self {
            engine,
            state: Mutex::new(state),
            cancel: Cancel::new(),
            reading: Mutex::new(Cancel::new()),
            on_change: Box::new(on_change),
        }
    }

    pub fn state(&self) -> LookupState {
        self.locked().clone()
    }

    /// Ends the Lookup: whatever is running stops, and nothing changes any more.
    pub fn cancel(&self) {
        self.cancel.cancel();
        self.reading.lock().unwrap().cancel();
    }

    fn locked(&self) -> MutexGuard<'_, LookupState> {
        self.state.lock().unwrap()
    }

    fn change(&self, change: impl FnOnce(&mut LookupState)) {
        self.change_unless(&self.cancel, change);
    }

    fn change_unless(&self, cancel: &Cancel, change: impl FnOnce(&mut LookupState)) {
        let mut state = self.locked();
        if !cancel.is_cancelled() {
            change(&mut state);
            (self.on_change)(&state);
        }
    }

    /// The Reading and Word breakdown, from the dictionary alone. Reverse has none until its Chinese is in.
    pub fn read(&self) {
        let LookupState { source, direction, .. } = self.state();
        let analysis = (direction == Direction::Learn).then(|| self.engine.offline(&source));
        let passages = match &analysis {
            Some(analysis) => analysis.passages.iter().map(|part| part.passage.clone()).collect(),
            None => passages::split(&source),
        };
        let passages = passages.into_iter().map(|passage| {
            let waits = needs_translation(&passage, direction);
            PassageState {
                translation: if waits { String::new() } else { passage.text.clone() },
                progress: if waits { PassageStatus::Waiting } else { PassageStatus::Done },
                passage,
            }
        });
        let passages = passages.collect();
        self.change(|state| {
            state.analysis = analysis.map(Arc::new);
            state.passages = passages;
        });
    }

    // MARK: Translation

    /// Asks a Backend for the Translation, or after a failure for what is missing of it.
    pub fn translate(&self, backend: &dyn Backend) {
        let mut is_ready = false;
        self.change(|state| {
            is_ready = !state.status.is_translating();
            state.status = if is_ready { Status::ASKED } else { state.status.clone() };
        });
        if !is_ready {
            return;
        }
        let reading = Cancel::new();
        std::mem::replace(&mut *self.reading.lock().unwrap(), reading.clone()).cancel();
        let LookupState { source, direction, analysis, passages, .. } = self.state();
        let asking = Asking { backend, cancel: &self.cancel };
        let result = if !passages.is_empty() {
            self.translate_passages(asking)
        } else if let (Direction::Learn, Some(analysis)) = (direction, analysis) {
            self.learn(&analysis, asking)
        } else {
            self.reverse(&source, asking)
        };
        if let Err(error) = result {
            self.change(|state| {
                state.status = Status::Failed(error.to_string());
                for passage in state.passages.iter_mut().filter(|passage| passage.progress != PassageStatus::Done) {
                    passage.progress = PassageStatus::Missing;
                    passage.translation.clear();
                }
                // What came in of a text shown whole isn't a Translation of it.
                if state.passages.is_empty() { state.translation.clear() } else { state.join_passages() }
            });
        } else if !self.cancel.is_cancelled() {
            self.read_in_context(Asking { backend, cancel: &reading });
        }
    }

    fn show(&self, progress: Progress) {
        self.change(|state| match progress {
            Progress::Thinking => think(&mut state.status),
            Progress::Translating { text, completed, total } => {
                let parts = (total != Some(1)).then_some((completed, total));
                state.status = Status::Translating { is_thinking: false, parts };
                state.translation = text;
            }
        });
    }

    fn learn(&self, analysis: &OfflineAnalysis, asking: Asking) -> Result<(), BackendError> {
        let (translation, analysis) = self.engine.learn(analysis, asking, &mut |progress| self.show(progress))?;
        self.change(|state| {
            state.analysis = Some(Arc::new(analysis));
            state.translation = translation;
            state.status = Status::Done;
        });
        Ok(())
    }

    fn reverse(&self, text: &str, asking: Asking) -> Result<(), BackendError> {
        let (reply, analysis) = self.engine.reverse(text, asking, &mut |progress| self.show(progress))?;
        self.change(|state| {
            state.analysis = Some(Arc::new(analysis));
            state.translation = reply.chinese;
            state.note = reply.note;
            state.status = Status::Done;
        });
        Ok(())
    }

    fn translate_passages(&self, asking: Asking) -> Result<(), BackendError> {
        let LookupState { direction, analysis, passages, .. } = self.state();
        let wanted = self.locked().missing();
        self.change(|state| {
            for passage in state.passages.iter_mut().filter(|passage| passage.progress != PassageStatus::Done) {
                passage.progress = PassageStatus::Waiting;
            }
        });
        let mut on_progress = |progress| self.show_passages(&wanted, progress);
        let (replies, corrected) = match (direction, analysis) {
            (Direction::Learn, Some(analysis)) => {
                let (replies, corrected) = self.engine.learn_passages(&analysis, &wanted, asking, &mut on_progress)?;
                (replies, Some(corrected))
            }
            _ => {
                let all: Vec<Passage> = passages.into_iter().map(|state| state.passage).collect();
                (self.engine.reverse_passages(&wanted, &all, asking, &mut on_progress)?, None)
            }
        };
        let PassageReplies { mut texts, note, error, .. } = replies;
        self.change(|state| {
            for passage in state.passages.iter_mut().filter(|state| wanted.contains(&state.passage)) {
                let text = texts.remove(&passage.passage.id);
                passage.progress = if text.is_some() { PassageStatus::Done } else { PassageStatus::Missing };
                passage.translation = text.unwrap_or_default();
            }
            state.join_passages();
            if state.note.is_empty() {
                state.note = note;
            }
            match corrected {
                Some(corrected) => state.analysis = Some(Arc::new(corrected)),
                None => self.analyze_chinese(state),
            }
            state.status = error.map_or(Status::Done, |error| Status::Failed(error.to_string()));
        });
        Ok(())
    }

    fn show_passages(&self, wanted: &[Passage], progress: PassageProgress) {
        let PassageProgress::Translating { mut texts, current } = progress else {
            return self.change(|state| think(&mut state.status));
        };
        self.change(|state| {
            state.status = Status::ASKED;
            for passage in state.passages.iter_mut().filter(|state| wanted.contains(&state.passage)) {
                let id = passage.passage.id;
                let text = texts.remove(&id);
                passage.progress = match &text {
                    None => PassageStatus::Waiting,
                    Some(_) if current == Some(id) => PassageStatus::Translating,
                    Some(_) => PassageStatus::Done,
                };
                passage.translation = text.unwrap_or_default();
            }
            state.join_passages();
            if state.direction == Direction::Reverse {
                self.analyze_chinese(state);
            }
        });
    }

    /// Reverse: reads the Chinese of the Passages that have come in, if there are more of them.
    fn analyze_chinese(&self, state: &mut LookupState) {
        let finished = state.passages.iter().filter(|passage| passage.progress == PassageStatus::Done);
        let chinese: Vec<Passage> = finished
            .map(|PassageState { passage, translation, .. }| Passage { text: translation.replace('\n', ""), ..passage.clone() })
            .collect();
        let source = passages::join(&chinese, false, |passage| &passage.text);
        let is_read = state.analysis.as_ref().is_some_and(|analysis| analysis.source == source);
        if has_han(&source) && !is_read {
            state.analysis = Some(Arc::new(self.engine.analyzer.analyze_passages(&chinese, &source)));
        }
    }

    /// The dictionary's readings stand until the Backend says how the words read in context. The
    /// Translation is ready either way, so a failure here only keeps those.
    fn read_in_context(&self, asking: Asking) {
        let LookupState { source, direction, analysis: Some(analysis), passages, .. } = self.state() else { return };
        let show = |analysis: &OfflineAnalysis| {
            self.change_unless(asking.cancel, |state| state.analysis = Some(Arc::new(analysis.clone())));
        };
        // Learn asked about a text shown whole together with its Translation.
        if direction == Direction::Reverse {
            if let Ok(corrected) = self.engine.context_readings(&analysis, &source, asking)
                && corrected != *analysis
            {
                show(&corrected);
            }
            return;
        }
        let done = passages.into_iter().filter(|state| state.progress == PassageStatus::Done);
        let translations = done.map(|state| (state.passage.id, state.translation)).collect();
        let _ = self.engine.passage_readings(&analysis, &translations, asking, &mut |corrected, _| show(corrected));
    }

    // MARK: Explanation

    /// Explains the text, or for a text too long for the Backend, its next part.
    pub fn explain(&self, backend: &dyn Backend) {
        let asking = Asking { backend, cancel: &self.cancel };
        let mut is_ready = false;
        self.change(|state| {
            is_ready = state.can_explain();
            if is_ready {
                state.explanation.is_running = true;
                state.explanation.error = None;
            }
        });
        if !is_ready {
            return;
        }
        // A failed attempt is rolled back, so that trying again never repeats a heading or half an answer.
        let before = self.state().explanation.text;
        let result = self.explain_next(asking, &before);
        self.change(|state| {
            state.explanation.is_running = false;
            state.explanation.is_thinking = false;
            if let Err(error) = result {
                state.explanation.text = before;
                state.explanation.error = Some(error.to_string());
            }
        });
    }

    fn explain_next(&self, asking: Asking, before: &str) -> Result<(), BackendError> {
        let LookupState { source, direction, analysis, translation, explanation, .. } = self.state();
        let Some(analysis) = analysis else { return Ok(()) };
        let reference = if direction == Direction::Learn { translation } else { source };
        let mut parts = explanation.parts;
        if parts.count() == 0 {
            parts = self.engine.explanation_parts(&analysis.source, Some(&reference), asking)?;
        }
        while let Some(part) = parts.current() {
            self.change(|state| state.explanation.parts = parts.clone());
            let mut raw = String::new();
            if !before.is_empty() {
                raw = format!("{before}\n\n---\n\n");
            }
            if parts.count() > 1 {
                raw += &format!("**Part {} of {}**\n\n", parts.done() + 1, parts.count());
            }
            let reference = (parts.count() == 1).then_some(reference.as_str());
            let mut pace = Pace::default();
            let explained = self.engine.explain(part, reference, asking, &mut |event| match event {
                Event::Thinking => self.change(|state| state.explanation.is_thinking = true),
                Event::Text(text) => {
                    raw += text;
                    if pace.is_due() {
                        self.change(|state| {
                            state.explanation.is_thinking = false;
                            state.explanation.text = replies::unfenced(&replies::visible_text(&raw));
                        });
                    }
                }
            });
            match explained {
                // Backends that can't measure only find out by trying; a smaller part, if there is one.
                Err(BackendError::ContextTooLong) if parts.split_current() => {}
                Err(error) => return Err(error),
                Ok(()) => {
                    parts.finish_current();
                    self.change(|state| {
                        state.explanation.text = replies::unfenced(&replies::visible_text(&raw));
                        state.explanation.parts = parts.clone();
                    });
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn think(status: &mut Status) {
    if let Status::Translating { is_thinking, .. } = status {
        *is_thinking = true;
    }
}
