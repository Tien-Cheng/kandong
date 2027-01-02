//! Text shown whole. Too long for the Backend, it is sent without the optional parts of the prompt, and
//! only as a last resort in parts.

use super::{
    Asking, LookupEngine, Pace, Progress, PromptStep, balanced_middle, english_needs_translation, is_untranslated, join,
};
use crate::analysis::OfflineAnalysis;
use crate::backend::{BackendError, Event};
use crate::partial_json;
use crate::replies::{self, LearnReply, ReverseReply};
use crate::request::{ReadingMode, Request};
use crate::text::has_han;
use crate::{chunker, prompts};

impl LookupEngine {
    /// Asks the Backend for the Translation and reading corrections, and applies the corrections.
    pub fn learn(
        &self,
        analysis: &OfflineAnalysis,
        asking: Asking,
        on_progress: &mut dyn FnMut(Progress),
    ) -> Result<(String, OfflineAnalysis), BackendError> {
        let mode = asking.backend.reading_mode();
        let parts = Parts {
            asking,
            separator: " ",
            request: &|part, preceding, step| {
                let terms = self.matching_terms(part);
                let readings = if step.asks_for_readings { mode } else { ReadingMode::Off };
                prompts::learn(part, analysis, self.steering(&step.context, &terms), readings, preceding)
            },
            parse: &|reply, part| {
                let reply = replies::learn(reply)?;
                if is_untranslated(&reply.translation, part) { Err(BackendError::Untranslated) } else { Ok(reply) }
            },
            text: |reply: &LearnReply| &reply.translation,
            on_progress,
            done: vec![],
            total: Some(1),
        };
        let parts = parts.translate(&analysis.source, self.steps(mode != ReadingMode::Off))?;
        let translation = join(parts.iter().map(|(text, reply)| (text.as_str(), reply.translation.as_str())), " ", None);
        // Only the kind of answer the Backend's mode asks for: a server that ignores the schema can't slip
        // free corrections past Choose or Off.
        let analysis = match mode {
            ReadingMode::Off => analysis.clone(),
            ReadingMode::Choose => {
                // A later part's answer to the same word doesn't replace an earlier one's.
                let chosen = parts.into_iter().rev().flat_map(|(_, reply)| reply.readings.chosen).collect();
                self.apply_readings(&chosen, analysis)
            }
            ReadingMode::Free => {
                let corrections: Vec<_> = parts.into_iter().flat_map(|(_, reply)| reply.readings.corrections).collect();
                self.apply_corrections(&corrections, analysis)
            }
        };
        Ok((translation, analysis))
    }

    /// Asks the Backend how to say English text in Chinese, then analyses that Chinese.
    pub fn reverse(
        &self,
        text: &str,
        asking: Asking,
        on_progress: &mut dyn FnMut(Progress),
    ) -> Result<(ReverseReply, OfflineAnalysis), BackendError> {
        let parts = Parts {
            asking,
            separator: "",
            request: &|part, preceding, step| {
                prompts::reverse(part, self.steering(&step.context, &self.matching_terms(part)), preceding)
            },
            parse: &|reply, part| {
                let reply = replies::reverse(reply)?;
                let is_untranslated = !has_han(&reply.chinese) && english_needs_translation(part);
                if is_untranslated { Err(BackendError::Untranslated) } else { Ok(reply) }
            },
            text: |reply: &ReverseReply| &reply.chinese,
            on_progress,
            done: vec![],
            total: Some(1),
        };
        let parts = parts.translate(text, self.steps(false))?;
        let chinese = join(parts.iter().map(|(text, reply)| (text.as_str(), reply.chinese.as_str())), "", None);
        let note = parts.into_iter().map(|(_, reply)| reply.note).find(|note| !note.is_empty()).unwrap_or_default();
        let analysis = self.analyzer.analyze(&chinese);
        Ok((ReverseReply { chinese, note }, analysis))
    }
}

/// A text on its way through a Backend, whole or in parts.
struct Parts<'a, R> {
    asking: Asking<'a>,
    separator: &'static str,
    request: &'a dyn Fn(&str, Option<&str>, &PromptStep) -> Request,
    parse: &'a dyn Fn(&str, &str) -> Result<R, BackendError>,
    text: fn(&R) -> &str,
    on_progress: &'a mut dyn FnMut(Progress),
    /// Each part sent and its reply, in order.
    done: Vec<(String, R)>,
    total: Option<usize>,
}

impl<R> Parts<'_, R> {
    /// Sends the text whole with the first step that fits, else in the fewest, largest parts the last
    /// step allows, one after another. Backends that can't measure are tried and their parts halved until
    /// each one fits.
    fn translate(mut self, text: &str, mut steps: Vec<PromptStep>) -> Result<Vec<(String, R)>, BackendError> {
        let mut is_untranslated = false;
        let mut last = None;
        for step in steps.drain(..) {
            let whole = (self.request)(text, None, &step);
            last = Some(step);
            if self.asking.fits(&whole)? == Some(false) {
                continue;
            }
            match self.ask(&whole, text) {
                Ok(reply) => return Ok(vec![(text.to_owned(), reply)]),
                Err(BackendError::ContextTooLong) => {}
                // Small models sometimes copy a long text instead of translating it; shorter parts help.
                Err(BackendError::Untranslated) => {
                    is_untranslated = true;
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        let step = last.expect("there is always a first step");

        if is_untranslated || self.asking.fits(&(self.request)(text, None, &step))?.is_none() {
            // The Backend already failed on the whole text; start from its halves.
            self.total = None;
            self.report(None);
            let error = if is_untranslated { BackendError::Untranslated } else { BackendError::ContextTooLong };
            self.split(chunker::sentences(text), None, &step, error)?;
            return Ok(self.done);
        }
        let pieces = chunker::pack(chunker::sentences(text), |part, preceding| {
            Ok::<_, BackendError>(self.asking.fits(&(self.request)(part, preceding, &step))?.unwrap_or(true))
        })?;
        let pieces = pieces.ok_or(BackendError::ContextTooLong)?;
        self.total = Some(pieces.len());
        self.report(None);
        for piece in pieces {
            self.send(chunker::sentences(&piece.text), piece.preceding.as_deref(), &step)?;
        }
        Ok(self.done)
    }

    /// Sends one part; if it still doesn't fit, or comes back untranslated, halves it.
    fn send(&mut self, units: Vec<String>, preceding: Option<&str>, step: &PromptStep) -> Result<(), BackendError> {
        let part = units.concat();
        match self.ask(&(self.request)(&part, preceding, step), &part) {
            Ok(reply) => {
                self.done.push((part, reply));
                self.total = self.total.map(|total| total.max(self.done.len()));
                self.report(None);
                Ok(())
            }
            Err(error @ (BackendError::ContextTooLong | BackendError::Untranslated)) => {
                self.total = self.total.map(|total| total + 1);
                self.split(units, preceding, step, error)
            }
            Err(error) => Err(error),
        }
    }

    fn split(
        &mut self,
        units: Vec<String>,
        preceding: Option<&str>,
        step: &PromptStep,
        error: BackendError,
    ) -> Result<(), BackendError> {
        let mut first = if units.len() > 1 { units } else { chunker::smaller(&units.concat()) };
        if first.len() < 2 {
            return Err(error);
        }
        let second = first.split_off(balanced_middle(&first));
        let before_second = first.last().cloned();
        self.send(first, preceding, step)?;
        self.send(second, before_second.as_deref(), step)
    }

    /// Sends one request, reporting the reply's `stream_field` as it comes in.
    fn ask(&mut self, request: &Request, part: &str) -> Result<R, BackendError> {
        self.asking.cancel.check()?;
        let (mut reply, mut pace, mut shown) = (String::new(), Pace::default(), None);
        let Asking { backend, cancel } = self.asking;
        backend.respond(request, cancel, &mut |event| match event {
            Event::Thinking => (self.on_progress)(Progress::Thinking),
            Event::Text(text) => {
                reply += text;
                if pace.is_due() {
                    self.show(request, &reply, &mut shown);
                }
            }
        })?;
        self.show(request, &reply, &mut shown);
        (self.parse)(&reply, part)
    }

    fn show(&mut self, request: &Request, reply: &str, shown: &mut Option<String>) {
        let partial = request.stream_field.and_then(|field| partial_json::string_value(field, &replies::visible_text(reply)));
        if partial.is_some() && partial != *shown {
            self.report(partial.as_deref());
            *shown = partial;
        }
    }

    fn report(&mut self, current: Option<&str>) {
        let done = self.done.iter().map(|(text, reply)| (text.as_str(), (self.text)(reply)));
        let text = join(done, self.separator, current);
        (self.on_progress)(Progress::Translating { text, completed: self.done.len(), total: self.total });
    }
}
