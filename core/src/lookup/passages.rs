//! Long text, Passage by Passage, keeping whatever could be translated.

use std::collections::HashMap;

use super::{Asking, LookupEngine, Pace, Progress, PromptStep, balanced_middle, is_untranslated};
use crate::analysis::OfflineAnalysis;
use crate::backend::{BackendError, Event};
use crate::partial_json::{self, Entry};
use crate::passages::Passage;
use crate::prompts;
use crate::replies::{self, ReadingCorrection};
use crate::request::{Direction, ReadingMode, Request};
use crate::text::has_han;

/// Passages asked about at a time when the Backend left them out, or how they read: small models that
/// can't do all of a long text manage a few.
pub(super) const SMALL_BATCH: usize = 4;

/// How far a long text has got.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PassageProgress {
    /// The model is thinking before it answers.
    Thinking,
    Translating {
        /// By Passage id. One that was there and no longer is didn't count (a copy, say).
        texts: HashMap<i64, String>,
        /// The Passage still coming in.
        current: Option<i64>,
    },
}

/// What a long Lookup's Translation came to. Passages that were translated are kept whatever happened to
/// the others.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PassageReplies {
    /// By Passage id.
    pub texts: HashMap<i64, String>,
    /// Reverse: the first register remark.
    pub note: String,
    corrections: Vec<ReadingCorrection>,
    /// Why some are missing, when it wasn't just the model leaving them out.
    pub error: Option<BackendError>,
}

impl LookupEngine {
    /// Translates a long text's Passages (those in `wanted`). The analysis comes back with the readings a
    /// Free Backend corrected; a Choose one is asked for them afterwards (`passage_readings`): asked for
    /// both at once, small models copy long Chinese instead of translating it, and take several times as
    /// long.
    pub fn learn_passages(
        &self,
        analysis: &OfflineAnalysis,
        wanted: &[Passage],
        asking: Asking,
        on_progress: &mut dyn FnMut(PassageProgress),
    ) -> Result<(PassageReplies, OfflineAnalysis), BackendError> {
        let all: Vec<Passage> = analysis.passages.iter().map(|part| part.passage.clone()).collect();
        let corrects = asking.backend.reading_mode() == ReadingMode::Free;
        let translation = Batches {
            all: &all,
            direction: Direction::Learn,
            asking,
            request: &|batch, preceding, step| {
                let terms = self.matching_terms(&texts(batch).join("\n"));
                let steering = self.steering(&step.context, &terms);
                prompts::learn_passages(batch, all.len(), analysis, steering, step.asks_for_readings, preceding)
            },
            // Too long for this Backend even by itself: its sentences, in parts.
            alone: &|passage, on_progress| Ok(self.learn(&self.analyzer.analyze(&passage.text), asking, on_progress)?.0),
            on_progress,
            result: PassageReplies::default(),
        };
        let replies = translation.translate(wanted, &self.steps(corrects))?;
        let analysis = if corrects { self.apply_corrections(&replies.corrections, analysis) } else { analysis.clone() };
        Ok((replies, analysis))
    }

    /// Says a long English text's Passages in Chinese.
    pub fn reverse_passages(
        &self,
        wanted: &[Passage],
        all: &[Passage],
        asking: Asking,
        on_progress: &mut dyn FnMut(PassageProgress),
    ) -> Result<PassageReplies, BackendError> {
        let translation = Batches {
            all,
            direction: Direction::Reverse,
            asking,
            request: &|batch, preceding, step| {
                let terms = self.matching_terms(&texts(batch).join("\n"));
                prompts::reverse_passages(batch, all.len(), self.steering(&step.context, &terms), preceding)
            },
            alone: &|passage, on_progress| Ok(self.reverse(&passage.text, asking, on_progress)?.0.chinese),
            on_progress,
            result: PassageReplies::default(),
        };
        translation.translate(wanted, &self.steps(false))
    }
}

fn texts(passages: &[Passage]) -> Vec<&str> {
    passages.iter().map(|passage| passage.text.as_str()).collect()
}

/// A Passage by itself, when even that is too long to ask for by key.
type Alone<'a> = dyn Fn(&Passage, &mut dyn FnMut(Progress)) -> Result<String, BackendError> + 'a;

/// Builds the prompt for some Passages, with the text just before them.
type Prompt<'a> = dyn Fn(&[Passage], Option<&str>, &PromptStep) -> Request + 'a;

/// A long text on its way through a Backend.
struct Batches<'a> {
    all: &'a [Passage],
    direction: Direction,
    asking: Asking<'a>,
    request: &'a Prompt<'a>,
    alone: &'a Alone<'a>,
    on_progress: &'a mut dyn FnMut(PassageProgress),
    result: PassageReplies,
}

impl Batches<'_> {
    fn translate(mut self, wanted: &[Passage], steps: &[PromptStep]) -> Result<PassageReplies, BackendError> {
        if wanted.is_empty() {
            return Ok(self.result);
        }
        if let Err(error) = self.send_all(wanted, steps) {
            // Cancelled, nothing is wanted; anything else keeps what there is.
            self.asking.cancel.check()?;
            self.result.error = Some(error);
        }
        if self.missing(wanted).is_empty() {
            self.result.error = None;
        }
        Ok(self.result)
    }

    /// Whole if it fits, else without the optional parts of the prompt, else in batches; then once more
    /// for the Passages left out.
    fn send_all(&mut self, wanted: &[Passage], steps: &[PromptStep]) -> Result<(), BackendError> {
        let last = steps.last().expect("there is always a first step");
        if !self.send_whole(wanted, steps)? {
            // A Backend that can't measure has just turned it all away: halves, halved until they fit.
            let measures = self.asking.fits(&self.request(&wanted[..1], last))?.is_some();
            let batches = if measures { self.packed(wanted, last)? } else { halves(wanted) };
            for batch in batches {
                let sent = self.send(batch, last);
                self.carry_on(sent)?;
            }
        }
        // The ones it left out, copied or cut short, a few at a time.
        let missing = self.missing(wanted);
        if !missing.is_empty() {
            self.result.error = None;
        }
        for batch in missing.chunks(SMALL_BATCH) {
            let sent = self.send(batch, last);
            self.carry_on(sent)?;
        }
        Ok(())
    }

    /// Whether the whole was taken, if badly answered, rather than turned away as too long.
    fn send_whole(&mut self, wanted: &[Passage], steps: &[PromptStep]) -> Result<bool, BackendError> {
        for step in steps {
            let whole = self.request(wanted, step);
            if self.asking.fits(&whole)? == Some(false) {
                continue;
            }
            match self.ask(wanted, &whole) {
                Err(BackendError::ContextTooLong) => {}
                sent => return self.carry_on(sent).map(|()| true),
            }
        }
        Ok(false)
    }

    /// Notes an error the Backend may get past with the next batch; passes on any other. One that
    /// can't be reached, or turned the request away, isn't asked again.
    fn carry_on(&mut self, sent: Result<(), BackendError>) -> Result<(), BackendError> {
        match sent {
            Err(
                error @ (BackendError::BadReply(_)
                | BackendError::Untranslated
                | BackendError::Refused { .. }
                | BackendError::CutOff { .. }
                | BackendError::Repeating { .. }
                | BackendError::ContextTooLong),
            ) => {
                self.result.error = Some(error);
                Ok(())
            }
            sent => sent,
        }
    }

    /// Sends a batch that may be too big, in halves if it is.
    fn send(&mut self, batch: &[Passage], step: &PromptStep) -> Result<(), BackendError> {
        let request = self.request(batch, step);
        let sent = if self.asking.fits(&request)? == Some(false) {
            Err(BackendError::ContextTooLong)
        } else {
            self.ask(batch, &request)
        };
        if sent != Err(BackendError::ContextTooLong) {
            return sent;
        }
        match &self.missing(batch)[..] {
            [] => Ok(()),
            [passage] => {
                let on_progress = &mut self.on_progress;
                let text = (self.alone)(passage, &mut |progress| {
                    if progress == Progress::Thinking {
                        on_progress(PassageProgress::Thinking);
                    }
                })?;
                if !text.is_empty() {
                    self.result.texts.insert(passage.id, text);
                }
                self.report(&[]);
                Ok(())
            }
            left => halves(left).into_iter().try_for_each(|half| self.send(half, step)),
        }
    }

    /// Sends one request and keeps the Passages it translated, even if something stopped it finishing.
    fn ask(&mut self, batch: &[Passage], request: &Request) -> Result<(), BackendError> {
        self.asking.cancel.check()?;
        let by_key: HashMap<String, &Passage> =
            batch.iter().map(|passage| (prompts::passage_key(passage, self.all.len()), passage)).collect();
        let object = prompts::passages_key(self.direction);
        let read = |reply: &str| -> Vec<(&Passage, Entry)> {
            let entries = partial_json::string_values(object, &replies::visible_text(reply));
            entries.into_iter().filter_map(|entry| Some((*by_key.get(&entry.key)?, entry))).collect()
        };
        let (mut reply, mut pace) = (String::new(), Pace::default());
        let Asking { backend, cancel } = self.asking;
        let answered = backend.respond(request, cancel, &mut |event| match event {
            Event::Thinking => (self.on_progress)(PassageProgress::Thinking),
            Event::Text(text) => {
                reply += text;
                if pace.is_due() {
                    self.report(&read(&reply));
                }
            }
        });
        match answered.and_then(|_| Ok(replies::passages(&reply, self.direction)?)) {
            Ok(parsed) => {
                for (key, text) in &parsed.texts {
                    if let Some(passage) = by_key.get(key) {
                        self.keep(passage, text);
                    }
                }
                self.result.corrections.extend(parsed.corrections);
                if self.result.note.is_empty() {
                    self.result.note = parsed.note;
                }
                self.report(&[]);
                Ok(())
            }
            Err(error) => {
                // Cut off or malformed: the Passages it did finish still count.
                for (passage, entry) in read(&reply) {
                    if entry.is_complete {
                        self.keep(passage, &entry.value);
                    }
                }
                self.report(&[]);
                Err(error)
            }
        }
    }

    fn keep(&mut self, passage: &Passage, text: &str) {
        let text = without_mark(text);
        let is_good = match self.direction {
            Direction::Learn => !is_untranslated(text, &passage.text),
            Direction::Reverse => has_han(text),
        };
        if !text.is_empty() && is_good {
            self.result.texts.insert(passage.id, text.to_owned());
        }
    }

    /// What is kept, and what is coming in.
    fn report(&mut self, coming_in: &[(&Passage, Entry)]) {
        let mut texts = self.result.texts.clone();
        for (passage, entry) in coming_in.iter().filter(|(_, entry)| !entry.value.is_empty()) {
            texts.insert(passage.id, without_mark(&entry.value).to_owned());
        }
        let current = coming_in.iter().filter(|(_, entry)| !entry.is_complete).map(|(passage, _)| passage.id).max();
        (self.on_progress)(PassageProgress::Translating { texts, current });
    }

    fn missing(&self, passages: &[Passage]) -> Vec<Passage> {
        passages.iter().filter(|passage| !self.result.texts.contains_key(&passage.id)).cloned().collect()
    }

    fn request(&self, batch: &[Passage], step: &PromptStep) -> Request {
        let before = self.all.iter().rev().find(|passage| passage.id < batch[0].id);
        (self.request)(batch, before.map(|passage| passage.text.as_str()), step)
    }

    /// The largest consecutive batches that fit.
    fn packed<'p>(&self, passages: &'p [Passage], step: &PromptStep) -> Result<Vec<&'p [Passage]>, BackendError> {
        let mut rest = passages;
        let mut batches = vec![];
        while !rest.is_empty() {
            let (mut low, mut high) = (1, rest.len() + 1);
            while high - low > 1 {
                let middle = usize::midpoint(low, high);
                let fits = self.asking.fits(&self.request(&rest[..middle], step))?;
                if fits.unwrap_or(true) { low = middle } else { high = middle }
            }
            let (batch, after) = rest.split_at(low);
            batches.push(batch);
            rest = after;
        }
        Ok(batches)
    }
}

fn halves(batch: &[Passage]) -> Vec<&[Passage]> {
    if batch.len() < 2 {
        return vec![batch];
    }
    let (first, second) = batch.split_at(balanced_middle(&texts(batch)));
    vec![first, second]
}

/// Without the `[p01]` some models repeat from the prompt.
fn without_mark(text: &str) -> &str {
    let text = text.trim();
    let unmarked = text.strip_prefix("[p").and_then(|rest| rest.split_once(']'));
    match unmarked {
        Some((number, rest)) if !number.is_empty() && number.bytes().all(|c| c.is_ascii_digit()) => rest.trim_start(),
        _ => text,
    }
}
