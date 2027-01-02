//! The steps of a Lookup that don't involve the interface. Everything blocks but `offline`, which is
//! quick enough to wait for off the main thread.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kandong_core::analysis::OfflineAnalysis;
use kandong_core::analyzer::OfflineAnalyzer;
use kandong_core::passages::{self, Passage};
use kandong_core::prompts::{self, Steering};
use kandong_core::replies::{self, ReadingCorrection, ReadingsReply};
use kandong_core::request::{Direction, ReadingMode, Request};
use kandong_core::text::{graphemes, has_han};
use kandong_core::{chunker, partial_json, translated};

use crate::ai::{Backend, Cancel, Error, Progress, Translator};
use crate::workspace::{Term, Workspace};

/// What has arrived is shown this often: each time reads the whole reply again and redraws the panel,
/// and a fast Backend sends hundreds of pieces a second.
const PACE: Duration = Duration::from_millis(80);
/// Reverse: how often the Chinese so far is read again.
const READING_PACE: Duration = Duration::from_millis(400);
/// Context is cut to about this many characters when a prompt is short of room.
const SHORT_CONTEXT: usize = 400;
/// Passages asked about at a time when the Backend left them out, or how they read: small models that
/// can't do all of a long text manage a few.
const SMALL_BATCH: usize = 4;

/// What has arrived of an answer.
#[derive(Clone, Debug)]
pub enum Event {
    /// The model is thinking before it answers.
    Thinking,
    /// A short text's Translation so far; for Reverse, the Chinese so far.
    Translation(String),
    /// A long text's so far, by `Passage::id`, and the one still being written.
    Passages { texts: BTreeMap<i64, String>, writing: Option<i64> },
    /// The same words with readings corrected for the context. For Reverse, the Chinese analysed: a
    /// short text's is whole by then, and only its readings are still to be corrected.
    Analysis(OfflineAnalysis),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    /// The whole Translation; for Reverse, the whole Chinese.
    pub translation: String,
    /// A long text's by `Passage::id`; empty for a short one. One with nothing to translate (a URL, say)
    /// isn't here. Others may be missing: `error` is always set then.
    pub passages: BTreeMap<i64, String>,
    /// Reverse: a remark on register or usage, or empty.
    pub note: String,
    /// The Chinese that was read or written, with its readings corrected.
    pub analysis: OfflineAnalysis,
    /// What stopped the rest from being translated, when some of it was.
    pub error: Option<Error>,
}

#[derive(Clone)]
pub struct Engine {
    pub analyzer: Arc<OfflineAnalyzer>,
    pub workspace: Arc<Workspace>,
}

impl Engine {
    /// The dictionary's Reading and Word breakdown, in Passages if the text is long.
    pub fn offline(&self, text: &str) -> OfflineAnalysis {
        let passages = passages::split(text);
        if passages.is_empty() { self.analyzer.analyze(text) } else { self.analyzer.analyze_passages(&passages, text) }
    }

    fn steering<'s>(&'s self, context: &'s str, terms: &'s [Term]) -> Steering<'s> {
        Steering { context, terms, dict: &self.analyzer.dict }
    }

    /// Chinese → English. `analysis` is `offline`'s. `have` is what earlier tries translated, by
    /// `Passage::id`: only the rest is asked for, and the answer has both. With `have`, `analysis` can be
    /// the earlier answer's, which keeps the readings corrected then.
    pub fn learn(
        &self,
        analysis: &OfflineAnalysis,
        have: &BTreeMap<i64, String>,
        backend: &dyn Backend,
        cancel: &Cancel,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Answer, Error> {
        if let Some(translator) = backend.translator() {
            let all: Vec<Passage> = analysis.passages.iter().map(|p| p.passage.clone()).collect();
            let plain = Plain { translator, cancel, direction: Direction::Learn };
            let answer = self.plainly(&analysis.source, &all, have, plain, on_event)?;
            return Ok(Answer { analysis: analysis.clone(), ..answer });
        }
        let asking = Asking::new(self, backend, cancel, Direction::Learn);
        if !analysis.passages.is_empty() {
            return asking.learn_passages(analysis, have, on_event);
        }
        let parts = asking.learn(analysis, on_event)?;
        let mut answer = Answer { translation: join(&parts, " ", None), analysis: analysis.clone(), ..Default::default() };
        for (_, reply) in &parts {
            asking.apply(&reply.readings, &mut answer.analysis);
        }
        Ok(answer)
    }

    /// English, or mixed text, → Chinese. Long text goes by the Passages of `text`.
    pub fn reverse(
        &self,
        text: &str,
        have: &BTreeMap<i64, String>,
        backend: &dyn Backend,
        cancel: &Cancel,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Answer, Error> {
        let asking = Asking::new(self, backend, cancel, Direction::Reverse);
        let passages = passages::split(text);
        let mut answer = if let Some(translator) = backend.translator() {
            self.plainly(text, &passages, have, Plain { translator, cancel, direction: Direction::Reverse }, on_event)?
        } else if passages.is_empty() {
            let parts = asking.reverse(text, on_event)?;
            let chinese = join(&parts, "", None);
            let note = parts.into_iter().map(|(_, reply)| reply.note).find(|note| !note.is_empty()).unwrap_or_default();
            Answer { analysis: self.analyzer.analyze(&chinese), translation: chinese, note, ..Default::default() }
        } else {
            asking.reverse_passages(&passages, have, on_event)?
        };
        on_event(Event::Analysis(answer.analysis.clone()));
        // Asked once the Chinese exists, as Choose can only offer the readings of words that are there.
        if !matches!(answer.error, Some(Error::Failed(_))) {
            let chinese = OfflineAnalysis { passages: vec![], ..answer.analysis.clone() };
            asking.read_in_context(&chinese, text, &mut answer.analysis).or_else(keep_dictionary_readings)?;
        }
        Ok(answer)
    }

    /// With a Backend that only translates. The text is made Simplified first, as some know nothing else.
    fn plainly(
        &self,
        text: &str,
        all: &[Passage],
        have: &BTreeMap<i64, String>,
        Plain { translator, cancel, direction }: Plain,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Answer, Error> {
        let simplified = |text: &str| self.analyzer.analyze(text).segments.into_iter().map(|s| s.text).collect::<String>();
        let needs = |p: &&Passage| translated::needs_translation(&p.text, direction);
        let wanted: Vec<&Passage> = all.iter().filter(needs).filter(|p| !have.contains_key(&p.id)).collect();
        let sent: Vec<String> =
            if all.is_empty() { vec![simplified(text)] } else { wanted.iter().map(|p| simplified(&p.text)).collect() };
        let (mut whole, mut texts) = (String::new(), have.clone());
        let result = translator.translate(&sent, direction, cancel, &mut |at, translation| {
            if cancel.is_cancelled() || translation.is_empty() {
            } else if let Some(passage) = wanted.get(at) {
                texts.insert(passage.id, translation);
                on_event(Event::Passages { texts: texts.clone(), writing: None });
            } else {
                whole.clone_from(&translation);
                on_event(Event::Translation(translation));
            }
        });
        cancel.check()?;
        let is_whole =
            if all.is_empty() { !whole.is_empty() } else { all.iter().filter(needs).all(|p| texts.contains_key(&p.id)) };
        let error = (!is_whole).then(|| result.err().unwrap_or(Error::Untranslated));
        if let Some(error) = error.clone().filter(|_| texts.is_empty()) {
            return Err(error);
        }
        let analysis = match direction {
            Direction::Learn => OfflineAnalysis::default(),
            Direction::Reverse if all.is_empty() => self.analyzer.analyze(&whole),
            Direction::Reverse => self.chinese(all, &texts, None),
        };
        let translation = match direction {
            _ if all.is_empty() => whole,
            Direction::Learn => joined(all, &texts),
            Direction::Reverse => analysis.source.clone(),
        };
        Ok(Answer { translation, passages: texts, analysis, error, ..Default::default() })
    }

    /// Reverse: the Chinese so far, as Passages of its own.
    fn chinese(&self, all: &[Passage], texts: &BTreeMap<i64, String>, writing: Option<i64>) -> OfflineAnalysis {
        let finished = all.iter().filter(|p| writing != Some(p.id));
        let passages = finished.filter_map(|p| {
            let text = texts.get(&p.id).cloned().unwrap_or_else(|| kept_as_it_is(p, Direction::Reverse)).replace('\n', "");
            (!text.is_empty()).then(|| Passage { text, ..p.clone() })
        });
        let passages: Vec<Passage> = passages.collect();
        self.analyzer.analyze_passages(&passages, &passages::join(&passages, false, |p| &p.text))
    }

    /// Markdown about `chinese`, giving `on_text` what has arrived so far. Text too long for the
    /// Backend is explained in parts, one after another, with a rule between them. If one of them fails,
    /// `on_text` was last given the parts before it.
    pub fn explain(
        &self,
        chinese: &str,
        translation: &str,
        backend: &dyn Backend,
        cancel: &Cancel,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<String, Error> {
        let asking = Asking::new(self, backend, cancel, Direction::Learn);
        let context = self.workspace.context();
        let request = |text: &str, translation: &str| {
            let words = if self.analyzer.has_add_ons() { self.analyzer.analyze(text) } else { OfflineAnalysis::default() };
            let terms = self.workspace.matching_terms(text);
            prompts::explain(text, Some(translation), self.steering(&context, &terms), words.unique_words())
        };
        let mut waiting = vec![chinese.to_owned()];
        if asking.fits(&request(chinese, translation))? == Some(false) {
            let pieces = chunker::pack(chunker::sentences(chinese), |part, _| {
                Ok::<_, Error>(asking.fits(&request(part, ""))?.unwrap_or(true))
            })?;
            if let Some(pieces) = pieces {
                waiting = pieces.into_iter().map(|piece| piece.text).collect();
            }
        }
        waiting.reverse();
        let mut done: Vec<String> = vec![];
        while let Some(part) = waiting.pop() {
            let total = done.len() + 1 + waiting.len();
            let so_far = |done: &[String], current: &str| {
                let current = replies::unfenced(&replies::visible_text(current));
                let texts = done.iter().map(String::as_str).chain(Some(current.as_str()).filter(|text| !text.is_empty()));
                if total == 1 {
                    return texts.collect::<String>();
                }
                let parts = texts.enumerate().map(|(at, text)| format!("**Part {} of {total}**\n\n{text}", at + 1));
                parts.collect::<Vec<_>>().join("\n\n---\n\n")
            };
            let request = request(&part, if total == 1 { translation } else { "" });
            let (reply, result) = asking.ask(&request, &mut |_| {}, &mut |reply, _| on_text(&so_far(&done, reply)));
            match result {
                Ok(()) => {
                    backend.accept(&request, !replies::visible_text(&reply).is_empty());
                    on_text(&so_far(&done, &reply));
                    done.push(replies::unfenced(&replies::visible_text(&reply)));
                    if waiting.is_empty() {
                        return Ok(so_far(&done, ""));
                    }
                }
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(error) => {
                    on_text(&if done.is_empty() { String::new() } else { so_far(&done, "") });
                    // Backends that can't measure only find out by trying.
                    let smaller = if error == Error::ContextTooLong { halved(&part) } else { None };
                    waiting.extend(smaller.ok_or(error)?.into_iter().rev());
                }
            }
        }
        Ok(String::new())
    }

    /// The text in a picture, for a Backend that reads images.
    pub fn transcribe(&self, png: &[u8], backend: &dyn Backend, cancel: &Cancel) -> Result<String, Error> {
        let request = prompts::transcribe(png.to_vec());
        let (reply, result) = Asking::new(self, backend, cancel, Direction::Learn).ask(&request, &mut |_| {}, &mut |_, _| {});
        result.map(|()| replies::visible_text(&reply))
    }
}

/// Who translates a text without a prompt, and which way.
struct Plain<'a> {
    translator: &'a dyn Translator,
    cancel: &'a Cancel,
    direction: Direction,
}

/// Learn: a long text's English as one.
fn joined(all: &[Passage], texts: &BTreeMap<i64, String>) -> String {
    let text = |p: &Passage| texts.get(&p.id).cloned().unwrap_or_else(|| kept_as_it_is(p, Direction::Learn));
    let joined: Vec<Passage> = all.iter().map(|p| Passage { text: text(p), ..p.clone() }).collect();
    passages::join(&joined, true, |p| &p.text)
}

/// Chinese mixed with English worth translating, which the user may want either way: read as it is,
/// or said all in Chinese. URLs, @mentions and numbers aren't worth translating.
pub fn is_mixed(text: &str) -> bool {
    has_han(text) && translated::needs_translation(text, Direction::Reverse)
}

/// Two smaller parts of a text to explain, or `None` if it can't get smaller.
fn halved(text: &str) -> Option<Vec<String>> {
    let sentences = chunker::sentences(text);
    let smaller = if sentences.len() > 1 {
        let (first, second) = sentences.split_at(sentences.len() / 2);
        vec![first.concat(), second.concat()]
    } else {
        chunker::smaller(text)
    };
    (smaller.len() > 1).then_some(smaller)
}

/// Where to split units so both sides hold about half the characters.
fn balanced_middle(units: &[&str]) -> usize {
    let total: usize = units.iter().map(|unit| unit.chars().count()).sum();
    let mut running = 0;
    let half = units.iter().position(|unit| {
        running += unit.chars().count();
        running * 2 >= total
    });
    half.map_or(units.len() / 2, |at| (at + 1).clamp(1, units.len() - 1))
}

/// The reply for a text, either way.
struct Reply {
    translation: String,
    note: String,
    readings: ReadingsReply,
}

impl Reply {
    fn read(reply: &str, direction: Direction) -> Result<Self, Error> {
        Ok(match direction {
            Direction::Learn => {
                let reply = replies::learn(reply)?;
                Self { translation: reply.translation, note: String::new(), readings: reply.readings }
            }
            Direction::Reverse => {
                let reply = replies::reverse(reply)?;
                Self { translation: reply.chinese, note: reply.note, readings: ReadingsReply::default() }
            }
        })
    }
}

/// A part of a text that was sent by itself, and the reply to it.
type Part = (String, Reply);

/// The replies for consecutive parts, keeping the source's line breaks between them, then the part
/// still coming in.
fn join(parts: &[Part], separator: &str, current: Option<&str>) -> String {
    let mut result = String::new();
    for (at, (source, reply)) in parts.iter().enumerate() {
        result.push_str(reply.translation.trim());
        if at + 1 < parts.len() || current.is_some() {
            let gap = &source[source.trim_end().len()..];
            result.push_str(if gap.contains(['\n', '\r', '\u{2028}', '\u{2029}']) { "\n" } else { separator });
        }
    }
    result + current.unwrap_or_default()
}

/// Without corrections the dictionary's readings stand, and so does the Translation.
fn keep_dictionary_readings(error: Error) -> Result<(), Error> {
    if error == Error::Cancelled {
        return Err(error);
    }
    eprintln!("The readings weren't corrected: {error}");
    Ok(())
}

/// How much optional material a prompt carries.
struct Step {
    asks_for_readings: bool,
    context: String,
}

/// One Lookup being answered.
struct Asking<'a> {
    engine: &'a Engine,
    backend: &'a dyn Backend,
    cancel: &'a Cancel,
    direction: Direction,
    readings: ReadingMode,
}

type OnEvent<'e> = &'e mut dyn FnMut(Event);

impl<'a> Asking<'a> {
    fn new(engine: &'a Engine, backend: &'a dyn Backend, cancel: &'a Cancel, direction: Direction) -> Self {
        let readings = backend.reading_mode();
        Self { engine, backend, cancel, direction, readings }
    }

    /// The whole prompt; then without the dictionary's readings; then with Context cut short.
    fn steps(&self, asks_for_readings: bool) -> Vec<Step> {
        let context = self.engine.workspace.context();
        let mut steps = vec![Step { asks_for_readings, context: context.clone() }];
        if asks_for_readings {
            steps.push(Step { asks_for_readings: false, context: context.clone() });
        }
        if graphemes(&context).len() > SHORT_CONTEXT {
            steps.push(Step { asks_for_readings: false, context: prompts::trimmed_context(&context, SHORT_CONTEXT) });
        }
        steps
    }

    fn fits(&self, request: &Request) -> Result<Option<bool>, Error> {
        self.cancel.check()?;
        let fits = self.backend.fits(request);
        self.cancel.check()?;
        Ok(fits)
    }

    /// Sends one request, giving `show` what has arrived now and then. Returns the reply, or as much
    /// of it as there was when it failed.
    fn ask(&self, request: &Request, on_event: OnEvent, show: &mut dyn FnMut(&str, OnEvent)) -> (String, Result<(), Error>) {
        let (mut arrived, mut shown) = (String::new(), None::<Instant>);
        if let Err(cancelled) = self.cancel.check() {
            return (arrived, Err(cancelled));
        }
        let result = self.backend.ask(request, self.cancel, &mut |progress| {
            if self.cancel.is_cancelled() {
                return;
            }
            match progress {
                Progress::Thinking => on_event(Event::Thinking),
                Progress::Text(text) => {
                    arrived.clear();
                    arrived.push_str(text);
                    if shown.is_none_or(|at| at.elapsed() >= PACE) {
                        shown = Some(Instant::now());
                        show(&arrived, on_event);
                    }
                }
            }
        });
        let result = self.cancel.check().and(result).map(|reply| arrived = reply.text);
        (arrived, result)
    }

    // Short text

    fn learn(&self, analysis: &OfflineAnalysis, on_event: OnEvent) -> Result<Vec<Part>, Error> {
        let prompt = |part: &str, preceding: Option<&str>, step: &Step| {
            let readings = if step.asks_for_readings { self.readings } else { ReadingMode::Off };
            let terms = self.engine.workspace.matching_terms(part);
            prompts::learn(part, analysis, self.engine.steering(&step.context, &terms), readings, preceding)
        };
        self.whole_or_parts(&analysis.source, &self.steps(self.readings != ReadingMode::Off), &prompt, on_event)
    }

    fn reverse(&self, text: &str, on_event: OnEvent) -> Result<Vec<Part>, Error> {
        let prompt = |part: &str, preceding: Option<&str>, step: &Step| {
            let terms = self.engine.workspace.matching_terms(part);
            prompts::reverse(part, self.engine.steering(&step.context, &terms), preceding)
        };
        self.whole_or_parts(text, &self.steps(false), &prompt, on_event)
    }

    /// Sends the text whole with the first step that fits, else in the fewest, largest parts the last
    /// step allows, one after another. Backends that can't measure are tried, and their parts halved
    /// until each one fits.
    fn whole_or_parts(
        &self,
        text: &str,
        steps: &[Step],
        prompt: &dyn Fn(&str, Option<&str>, &Step) -> Request,
        on_event: OnEvent,
    ) -> Result<Vec<Part>, Error> {
        let mut parts = Parts { asking: self, prompt, step: &steps[steps.len() - 1], done: vec![], on_event };
        let mut failure = Error::ContextTooLong;
        for step in steps {
            let request = prompt(text, None, step);
            if self.fits(&request)? == Some(false) {
                continue;
            }
            match parts.ask(text, &request) {
                Err(Error::ContextTooLong) => {}
                Err(Error::Untranslated) => {
                    // Small models sometimes copy a long text instead of translating it; shorter parts help.
                    parts.step = step;
                    failure = Error::Untranslated;
                    break;
                }
                result => return result.map(|()| parts.done),
            }
        }
        let fits = |part: &str, preceding: Option<&str>| self.fits(&prompt(part, preceding, parts.step));
        let sentences = chunker::sentences(text);
        if failure == Error::Untranslated || fits(text, None)?.is_none() {
            // The Backend already failed on the whole text, so start from its halves.
            parts.show(None);
            parts.split(sentences, None, failure)?;
            return Ok(parts.done);
        }
        let pieces = chunker::pack(sentences, |part, preceding| Ok::<_, Error>(fits(part, preceding)?.unwrap_or(true)))?;
        for piece in pieces.ok_or(Error::ContextTooLong)? {
            parts.send(chunker::sentences(&piece.text), piece.preceding)?;
        }
        Ok(parts.done)
    }

    /// Takes only the kind of answer the Backend's mode asks for: a server that ignores the schema can't
    /// slip free corrections past Choose or Off.
    fn apply(&self, reply: &ReadingsReply, analysis: &mut OfflineAnalysis) {
        match self.readings {
            ReadingMode::Off => {}
            ReadingMode::Choose => self.engine.analyzer.apply_choices(reply, analysis),
            ReadingMode::Free => self.engine.analyzer.apply_corrections(&reply.corrections, analysis),
        }
    }

    /// Asks how `part` of `analysis`, which means `english`, reads in context. Nothing is asked when the
    /// mode is Off, no word has more than one reading or the request doesn't fit.
    fn read_in_context(&self, part: &OfflineAnalysis, english: &str, analysis: &mut OfflineAnalysis) -> Result<(), Error> {
        let Some(request) = prompts::readings(part, english, self.readings) else { return Ok(()) };
        if self.fits(&request)? == Some(false) {
            return Ok(());
        }
        let (reply, result) = self.ask(&request, &mut |_| {}, &mut |_, _| {});
        match result {
            Err(Error::ContextTooLong) => return Ok(()),
            result => result?,
        }
        let parsed = replies::readings(&reply)?;
        self.backend.accept(&request, replies::answers_readings(&reply, &request));
        self.apply(&parsed, analysis);
        Ok(())
    }

    // Long text

    fn learn_passages(
        &self,
        analysis: &OfflineAnalysis,
        have: &BTreeMap<i64, String>,
        on_event: OnEvent,
    ) -> Result<Answer, Error> {
        let all: Vec<Passage> = analysis.passages.iter().map(|p| p.passage.clone()).collect();
        // A Choose Backend is asked for readings afterwards: asked for both at once, small models copy
        // long Chinese instead of translating it, and take several times as long.
        let steps = self.steps(self.readings == ReadingMode::Free);
        let mut long = LongText::new(self, &all, have, steps, analysis);
        long.translate(on_event)?;
        let LongText { texts, corrections, error, .. } = long;
        let mut analysis = analysis.clone();
        if self.readings == ReadingMode::Free {
            self.engine.analyzer.apply_corrections(&corrections, &mut analysis);
        } else if self.readings == ReadingMode::Choose && !matches!(error, Some(Error::Failed(_))) {
            // An analysis with corrections is an earlier answer's, and what it had then has been read.
            let is_earlier = analysis.segments.iter().any(|s| s.reading_corrected);
            let translated = |p: &&Passage| texts.contains_key(&p.id) && !(is_earlier && have.contains_key(&p.id));
            let ids: Vec<i64> = all.iter().filter(translated).map(|p| p.id).collect();
            for batch in ids.chunks(SMALL_BATCH) {
                let part = analysis.part(batch);
                let english = batch.iter().map(|id| texts[id].as_str()).collect::<Vec<_>>().join("\n");
                if let Err(error) = self.read_in_context(&part, &english, &mut analysis) {
                    keep_dictionary_readings(error)?;
                    break;
                }
                on_event(Event::Analysis(analysis.clone()));
            }
        }
        Ok(Answer { translation: joined(&all, &texts), passages: texts, analysis, error, ..Default::default() })
    }

    fn reverse_passages(&self, all: &[Passage], have: &BTreeMap<i64, String>, on_event: OnEvent) -> Result<Answer, Error> {
        let nothing = OfflineAnalysis::default();
        let mut long = LongText::new(self, all, have, self.steps(false), &nothing);
        long.translate(on_event)?;
        let analysis = long.chinese(&long.texts, None);
        let LongText { texts, note, error, .. } = long;
        Ok(Answer { translation: analysis.source.clone(), passages: texts, note, analysis, error })
    }
}

/// A Passage with nothing to translate (a URL, say) stands for itself; another is missing.
fn kept_as_it_is(passage: &Passage, direction: Direction) -> String {
    if translated::needs_translation(&passage.text, direction) { String::new() } else { passage.text.clone() }
}

/// A short text, or one Passage, on its way through the Backend.
struct Parts<'a, 'e> {
    asking: &'a Asking<'a>,
    prompt: &'a dyn Fn(&str, Option<&str>, &Step) -> Request,
    step: &'a Step,
    done: Vec<Part>,
    on_event: OnEvent<'e>,
}

impl Parts<'_, '_> {
    fn separator(&self) -> &'static str {
        if self.asking.direction == Direction::Learn { " " } else { "" }
    }

    fn show(&mut self, current: Option<&str>) {
        let text = join(&self.done, self.separator(), current);
        (self.on_event)(Event::Translation(text));
    }

    /// Translates `part` and adds it to what is done.
    fn ask(&mut self, part: &str, request: &Request) -> Result<(), Error> {
        let (direction, separator) = (self.asking.direction, self.separator());
        let field = if direction == Direction::Learn { "translation" } else { "chinese" };
        let done = &self.done;
        let (reply, result) = self.asking.ask(request, self.on_event, &mut |reply, on_event| {
            if let Some(current) = partial_json::string_value(field, &replies::visible_text(reply)) {
                on_event(Event::Translation(join(done, separator, Some(&current))));
            }
        });
        result?;
        let parsed = Reply::read(&reply, direction)?;
        let is_untranslated = match direction {
            Direction::Learn => translated::is_untranslated(&parsed.translation, part),
            Direction::Reverse => !has_han(&parsed.translation) && translated::needs_translation(part, direction),
        };
        if is_untranslated {
            return Err(Error::Untranslated);
        }
        let is_keepable =
            translated::is_keepable(&parsed.translation, part, direction) && replies::answers_readings(&reply, request);
        self.asking.backend.accept(request, is_keepable);
        self.done.push((part.to_owned(), parsed));
        self.show(None);
        Ok(())
    }

    /// Sends one part, in halves if it still doesn't fit or comes back untranslated.
    fn send(&mut self, units: Vec<String>, preceding: Option<String>) -> Result<(), Error> {
        let part = units.concat();
        let request = (self.prompt)(&part, preceding.as_deref(), self.step);
        match self.ask(&part, &request) {
            Err(error @ (Error::ContextTooLong | Error::Untranslated)) => self.split(units, preceding, error),
            result => result,
        }
    }

    fn split(&mut self, units: Vec<String>, preceding: Option<String>, error: Error) -> Result<(), Error> {
        let mut first = if units.len() > 1 { units } else { chunker::smaller(&units.concat()) };
        if first.len() < 2 {
            return Err(error);
        }
        let second = first.split_off(balanced_middle(&first.iter().map(String::as_str).collect::<Vec<_>>()));
        let before = first.last().cloned();
        self.send(first, preceding)?;
        self.send(second, before)
    }
}

/// A long text on its way through the Backend. Passages that were translated are kept whatever happens
/// to the others.
struct LongText<'a> {
    asking: &'a Asking<'a>,
    all: &'a [Passage],
    /// The ones to translate.
    wanted: Vec<Passage>,
    steps: Vec<Step>,
    /// Learn: of the whole text.
    analysis: &'a OfflineAnalysis,

    texts: BTreeMap<i64, String>,
    note: String,
    corrections: Vec<ReadingCorrection>,
    error: Option<Error>,

    /// When the last request was sent, and whether any of a reply came.
    /// Failures in a row that gave no Passage, and how many Passages there were before them.
    fruitless: u32,
    counted: usize,
    /// Reverse: when the Chinese was last analysed, and how many Passages of it.
    read: Option<(Instant, usize)>,
}

impl<'a> LongText<'a> {
    fn new(
        asking: &'a Asking<'a>,
        all: &'a [Passage],
        have: &BTreeMap<i64, String>,
        steps: Vec<Step>,
        analysis: &'a OfflineAnalysis,
    ) -> Self {
        let wanted = |p: &&Passage| translated::needs_translation(&p.text, asking.direction) && !have.contains_key(&p.id);
        Self {
            asking,
            all,
            wanted: all.iter().filter(wanted).cloned().collect(),
            steps,
            analysis,
            texts: have.clone(),
            note: String::new(),
            corrections: vec![],
            error: None,
            fruitless: 0,
            counted: have.len(),
            read: None,
        }
    }

    /// Fails only when cancelled, or with nothing translated.
    fn translate(&mut self, on_event: OnEvent) -> Result<(), Error> {
        let wanted = std::mem::take(&mut self.wanted);
        if let Err(error) = self.try_all(&wanted, on_event) {
            if error == Error::Cancelled {
                return Err(error);
            }
            self.error = Some(error);
        }
        if self.missing(&wanted).is_empty() {
            self.error = None;
            return Ok(());
        }
        // Left out without a word, or copied.
        let error = self.error.take().unwrap_or(Error::Untranslated);
        if self.texts.is_empty() {
            return Err(error);
        }
        self.error = Some(error);
        Ok(())
    }

    fn missing(&self, wanted: &[Passage]) -> Vec<Passage> {
        wanted.iter().filter(|p| !self.texts.contains_key(&p.id)).cloned().collect()
    }

    fn try_all(&mut self, wanted: &[Passage], on_event: OnEvent) -> Result<(), Error> {
        if wanted.is_empty() {
            return Ok(());
        }
        // Whole if it fits, else without the optional parts of the prompt, else in batches.
        let last = self.steps.len() - 1;
        let mut is_asked = false;
        for step in 0..=last {
            let whole = self.request(wanted, step);
            if self.asking.fits(&whole)? == Some(false) {
                continue;
            }
            let result = self.ask(wanted, &whole, on_event);
            if result != Err(Error::ContextTooLong) {
                self.go_on(result)?;
                is_asked = true;
                break;
            }
        }
        if !is_asked {
            let measures = self.asking.fits(&self.request(&wanted[..1], last))?.is_some();
            // A Backend that can't measure has just turned it all away: halves, halved until they fit.
            let batches = if measures { self.packed(wanted, last)? } else { halves(wanted) };
            for batch in batches {
                let result = self.send(batch, last, on_event);
                self.go_on(result)?;
            }
        }
        // Again for the ones it left out, copied or cut short: a few at a time, then one by one, so that
        // one it won't translate doesn't take its neighbours with it.
        let missing = self.missing(wanted);
        if !missing.is_empty() {
            self.error = None;
        }
        for batch in missing.chunks(SMALL_BATCH) {
            let result = self.send(batch, last, on_event);
            self.go_on(result)?;
        }
        if self.missing(wanted).len() < wanted.len() {
            for passage in missing.chunks(SMALL_BATCH).filter(|batch| batch.len() > 1).flatten() {
                if !self.texts.contains_key(&passage.id) {
                    let result = self.send(std::slice::from_ref(passage), last, on_event);
                    self.go_on(result)?;
                }
            }
        }
        Ok(())
    }

    /// Notes a failure the Backend may manage the rest after: it answered, if badly. One that can't be
    /// reached, or is out of time, isn't asked again.
    fn go_on(&mut self, result: Result<(), Error>) -> Result<(), Error> {
        let has_more = self.texts.len() > std::mem::replace(&mut self.counted, self.texts.len());
        let Err(error) = result else {
            self.fruitless = 0;
            return Ok(());
        };
        self.fruitless = if has_more { 0 } else { self.fruitless + 1 };
        let may_go_on = !matches!(error, Error::Cancelled | Error::Failed(_));
        if !may_go_on || self.fruitless > 2 {
            return Err(error);
        }
        self.error = Some(error);
        Ok(())
    }

    fn request(&self, batch: &[Passage], step: usize) -> Request {
        let (step, count) = (&self.steps[step], self.all.len());
        let preceding = self.all.iter().rfind(|p| p.id < batch[0].id).map(|p| p.text.as_str());
        let text = batch.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n");
        let terms = self.asking.engine.workspace.matching_terms(&text);
        let steering = self.asking.engine.steering(&step.context, &terms);
        match self.asking.direction {
            Direction::Learn => {
                let asks = step.asks_for_readings;
                prompts::learn_passages(batch, count, self.analysis, steering, asks, preceding)
            }
            Direction::Reverse => prompts::reverse_passages(batch, count, steering, preceding),
        }
    }

    /// The largest consecutive batches that fit.
    fn packed<'p>(&self, mut passages: &'p [Passage], step: usize) -> Result<Vec<&'p [Passage]>, Error> {
        let mut batches = vec![];
        while !passages.is_empty() {
            let (mut low, mut high) = (1, passages.len() + 1);
            while high - low > 1 {
                let middle = (low + high) / 2;
                let fits = self.asking.fits(&self.request(&passages[..middle], step))?.unwrap_or(true);
                *(if fits { &mut low } else { &mut high }) = middle;
            }
            let (batch, rest) = passages.split_at(low);
            batches.push(batch);
            passages = rest;
        }
        Ok(batches)
    }

    /// Sends a batch that may be too big, in halves if it is.
    fn send(&mut self, batch: &[Passage], step: usize, on_event: OnEvent) -> Result<(), Error> {
        let request = self.request(batch, step);
        let result = if self.asking.fits(&request)? == Some(false) {
            Err(Error::ContextTooLong)
        } else {
            self.ask(batch, &request, on_event)
        };
        if result != Err(Error::ContextTooLong) {
            return result;
        }
        let left = self.missing(batch);
        if let [passage] = left.as_slice() {
            // Too long for this Backend even by itself: its sentences, in parts.
            self.alone(passage, on_event)?;
            self.show(self.texts.clone(), None, on_event);
            return Ok(());
        }
        for half in halves(&left) {
            self.send(half, step, on_event)?;
        }
        Ok(())
    }

    fn alone(&mut self, passage: &Passage, on_event: OnEvent) -> Result<(), Error> {
        let asking = self.asking;
        let mut on_thinking = |event| {
            if matches!(event, Event::Thinking) {
                on_event(event);
            }
        };
        let (parts, separator) = match asking.direction {
            Direction::Learn => (asking.learn(&asking.engine.analyzer.analyze(&passage.text), &mut on_thinking)?, " "),
            Direction::Reverse => (asking.reverse(&passage.text, &mut on_thinking)?, ""),
        };
        let text = join(&parts, separator, None);
        if !text.is_empty() {
            self.texts.insert(passage.id, text);
        }
        Ok(())
    }

    /// Sends one batch and keeps the Passages it translated; fails with what stopped it from finishing.
    fn ask(&mut self, batch: &[Passage], request: &Request, on_event: OnEvent) -> Result<(), Error> {
        let (asking, direction, count) = (self.asking, self.asking.direction, self.all.len());
        let named = |key: &str| batch.iter().find(|p| prompts::passage_key(p, count) == key);
        let so_far = |reply: &str| partial_json::string_values(prompts::passages_key(direction), &replies::visible_text(reply));
        let (reply, result) = asking.ask(request, on_event, &mut |reply, on_event| {
            let (mut texts, mut writing) = (self.texts.clone(), None);
            for property in so_far(reply).iter().filter(|property| !property.value.is_empty()) {
                let Some(passage) = named(&property.key) else { continue };
                texts.insert(passage.id, unmarked(&property.value).to_owned());
                if !property.is_complete {
                    writing = Some(passage.id);
                }
            }
            self.show(texts, writing, on_event);
        });
        if result == Err(Error::Cancelled) {
            return result;
        }
        let parsed = result.and_then(|()| replies::passages(&reply, direction).map_err(Error::from));
        let texts = match &parsed {
            Ok(parsed) => parsed.texts.clone(),
            // Cut off or malformed: the Passages it did finish still count.
            Err(_) => so_far(&reply).into_iter().filter(|p| p.is_complete).map(|p| (p.key, p.value)).collect(),
        };
        for (key, text) in &texts {
            let (Some(passage), text) = (named(key), unmarked(text)) else { continue };
            let is_good = match direction {
                Direction::Learn => !translated::is_untranslated(text, &passage.text),
                Direction::Reverse => has_han(text),
            };
            if !text.is_empty() && is_good {
                self.texts.insert(passage.id, text.to_owned());
            }
        }
        self.show(self.texts.clone(), None, on_event);
        let parsed = parsed?;
        // Only one that translated all it was asked for; what is missing is asked for again.
        if self.missing(batch).is_empty() {
            let is_keepable = |p: &Passage| translated::is_keepable(&self.texts[&p.id], &p.text, direction);
            let has_readings = replies::answers_readings(&reply, request);
            asking.backend.accept(request, has_readings && batch.iter().all(is_keepable));
        }
        self.corrections.extend(parsed.corrections);
        if self.note.is_empty() {
            self.note = parsed.note;
        }
        Ok(())
    }

    fn show(&mut self, texts: BTreeMap<i64, String>, writing: Option<i64>, on_event: OnEvent) {
        // Reverse: each Passage's Reading comes soon after its Chinese, rather than all at the end.
        let finished = texts.len() - usize::from(writing.is_some());
        let is_due = self.read.is_none_or(|(at, count)| finished > count && at.elapsed() >= READING_PACE);
        let chinese = (self.asking.direction == Direction::Reverse && finished > 0 && is_due).then(|| {
            self.read = Some((Instant::now(), finished));
            self.chinese(&texts, writing)
        });
        on_event(Event::Passages { texts, writing });
        if let Some(chinese) = chinese {
            on_event(Event::Analysis(chinese));
        }
    }

    fn chinese(&self, texts: &BTreeMap<i64, String>, writing: Option<i64>) -> OfflineAnalysis {
        self.asking.engine.chinese(self.all, texts, writing)
    }
}

/// Without the "[p01]" some models repeat.
fn unmarked(text: &str) -> &str {
    let text = text.trim();
    let after = text.strip_prefix("[p").map(|rest| rest.trim_start_matches(|c: char| c.is_ascii_digit()));
    after.and_then(|rest| rest.strip_prefix(']')).unwrap_or(text).trim_start()
}

fn halves(batch: &[Passage]) -> Vec<&[Passage]> {
    if batch.len() < 2 {
        return vec![batch];
    }
    let (first, second) = batch.split_at(balanced_middle(&batch.iter().map(|p| p.text.as_str()).collect::<Vec<_>>()));
    vec![first, second]
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, Ordering};

    use kandong_core::cedict::CeDict;
    use kandong_core::hsk::HskTable;
    use kandong_core::segmenter::JiebaSegmenter;

    use super::*;
    use crate::ai::{Model, Reply, Status};
    use crate::reuse::Reusing;
    use crate::store::{Source, Store};

    type Answering = Box<dyn Fn(usize, &Request, &mut dyn FnMut(Progress)) -> Result<String, Error> + Send + Sync>;

    /// Answers from a script, which is given the number of the request.
    struct Scripted {
        mode: ReadingMode,
        /// The longest prompt it takes, in characters, and whether it can tell beforehand.
        limit: usize,
        measures: bool,
        status: Status,
        sent: Mutex<Vec<Request>>,
        /// Called with the number of each measurement.
        on_measure: Box<dyn Fn(usize) + Send + Sync>,
        measured: Mutex<usize>,
        answer: Answering,
    }

    fn scripted(
        mode: ReadingMode,
        answer: impl Fn(usize, &Request, &mut dyn FnMut(Progress)) -> Result<String, Error> + Send + Sync + 'static,
    ) -> Scripted {
        Scripted {
            mode,
            limit: usize::MAX,
            measures: false,
            status: Status::Ready(String::new()),
            sent: Mutex::default(),
            on_measure: Box::new(|_| {}),
            measured: Mutex::new(0),
            answer: Box::new(answer),
        }
    }

    impl Scripted {
        fn limited(self, limit: usize, measures: bool) -> Self {
            Self { limit, measures, ..self }
        }

        fn sent(&self) -> Vec<String> {
            self.sent.lock().unwrap().iter().map(|request| request.user.clone()).collect()
        }
    }

    impl Backend for Scripted {
        fn label(&self) -> String {
            "Scripted".into()
        }
        fn reading_mode(&self) -> ReadingMode {
            self.mode
        }
        fn fits(&self, request: &Request) -> Option<bool> {
            let number = {
                let mut measured = self.measured.lock().unwrap();
                *measured += 1;
                *measured
            };
            (self.on_measure)(number);
            self.measures.then(|| request.user.chars().count() <= self.limit)
        }
        fn status(&self) -> Status {
            self.status.clone()
        }
        fn models(&self) -> Result<Vec<Model>, Error> {
            Ok(vec![])
        }
        fn identity(&self, _: kandong_core::request::Task) -> Option<String> {
            Some("model".into())
        }
        fn ask(&self, request: &Request, _: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> Result<Reply, Error> {
            let number = {
                let mut sent = self.sent.lock().unwrap();
                sent.push(request.clone());
                sent.len()
            };
            if request.user.chars().count() > self.limit {
                return Err(Error::ContextTooLong);
            }
            let text = (self.answer)(number, request, on_progress)?;
            on_progress(Progress::Text(&text));
            Ok(Reply { text, is_complete: true })
        }
    }

    fn engine_with(context: &str) -> Engine {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let dict = "還 还 [huan2] /to pay back/\n还 还 [hai2] /still/\n我 我 [wo3] /I/\n沒 没 [mei2] /not/\n你 你 [ni3] /you/";
        let analyzer = OfflineAnalyzer::new(CeDict::parse(dict, &[]), HskTable::parse(""), Box::new(JiebaSegmenter::new()));
        let name = format!("kandong-engine-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        let folder = std::env::temp_dir().join(name);
        if !context.is_empty() {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("context.md"), context).unwrap();
        }
        Engine { analyzer: Arc::new(analyzer), workspace: Arc::new(Workspace::new(folder)) }
    }

    fn engine() -> Engine {
        engine_with("")
    }

    fn learn(engine: &Engine, text: &str, backend: &dyn Backend) -> Result<Answer, Error> {
        engine.learn(&engine.offline(text), &BTreeMap::new(), backend, &Cancel::default(), &mut |_| {})
    }

    fn reverse(engine: &Engine, text: &str, backend: &dyn Backend) -> Result<Answer, Error> {
        engine.reverse(text, &BTreeMap::new(), backend, &Cancel::default(), &mut |_| {})
    }

    /// The text a short request is about.
    fn asked(request: &Request) -> &str {
        let after = request.user.split_once("Text:\n").or_else(|| request.user.split_once("English:\n")).unwrap().1;
        after.split("\n\nDictionary pinyin:").next().unwrap()
    }

    /// Stand-in translations: each Chinese character becomes "ab"; each English letter 汉.
    fn english(text: &str) -> String {
        text.chars().map(|c| if has_han(c.encode_utf8(&mut [0; 4])) { "ab".into() } else { c.to_string() }).collect()
    }

    fn translate(_: usize, request: &Request, _: &mut dyn FnMut(Progress)) -> Result<String, Error> {
        Ok(serde_json::json!({ "translation": english(asked(request)) }).to_string())
    }

    fn sentences(count: usize) -> String {
        (0..count).map(|n| format!("第{n}句话说的是今天下午我们一起去图书馆看书。")).collect()
    }

    fn pinyin(analysis: &OfflineAnalysis) -> Vec<String> {
        analysis.words().filter(|w| w.text == "还").map(|w| w.pinyin()).collect()
    }

    #[test]
    fn applies_only_what_the_mode_asks_for() {
        let engine = engine();
        let before = engine.offline("我还没还你。");
        let ids: Vec<i64> = before.words().filter(|w| w.text == "还").map(|w| w.id).collect();
        let both = pinyin(&before);
        let other = if both[0] == "hái" { "huán" } else { "hái" };
        // A server that ignores the schema answers both ways, one of them made up.
        let reply = format!(
            r#"{{"translation": "I haven't paid you.", "readings": {{"w{0}": "{other}"}}, "readingCorrections": [{{"word": "还#{0}", "pinyin": "hài"}}]}}"#,
            ids[0]
        );
        for (mode, first) in [(ReadingMode::Off, both[0].as_str()), (ReadingMode::Choose, other), (ReadingMode::Free, "hài")] {
            let reply = reply.clone();
            let answer = learn(&engine, "我还没还你。", &scripted(mode, move |_, _, _| Ok(reply.clone()))).unwrap();
            assert_eq!(answer.translation, "I haven't paid you.");
            assert_eq!(pinyin(&answer.analysis), [first, &both[1]], "{mode:?}");
        }
    }

    #[test]
    fn makes_room_before_splitting() {
        let text = sentences(3);
        for measures in [true, false] {
            let backend = scripted(ReadingMode::Free, translate).limited(text.chars().count() + 40, measures);
            assert_eq!(learn(&engine(), &text, &backend).unwrap().translation, english(&text));
            let last = backend.sent().pop().unwrap();
            assert!(last.ends_with(&text) && backend.sent().len() == if measures { 1 } else { 2 });
        }
        let context = "I read a lot of Chinese news about technology and business.\n".repeat(12);
        let backend = scripted(ReadingMode::Free, translate).limited(520, true);
        let engine = engine_with(&context);
        assert_eq!(learn(&engine, &sentences(1), &backend).unwrap().translation, english(&sentences(1)));
        assert!(backend.sent()[0].contains("business. …\n"));
        std::fs::remove_dir_all(engine.workspace.folder()).unwrap();
    }

    #[test]
    fn splits_what_doesnt_fit() {
        // Each just short of being shown in Passages.
        let text = sentences(5);
        for measures in [true, false] {
            let backend = scripted(ReadingMode::Off, translate).limited(110, measures);
            let answer = learn(&engine(), &text, &backend).unwrap();
            assert_eq!(answer.translation.replace(' ', ""), english(&text));
            let parts: Vec<String> = backend.sent().into_iter().filter(|user| user.chars().count() <= 110).collect();
            assert_eq!(answer.translation.matches(' ').count(), parts.len() - 1);
            assert!(parts.len() > 1 && parts[1..].iter().all(|user| user.contains("Preceding text")));
        }
        let english = "Sentence about the library. ".repeat(8);
        let chinese = |_: usize, request: &Request, _: &mut dyn FnMut(Progress)| {
            Ok(serde_json::json!({ "chinese": "汉".repeat(asked(request).matches('.').count()), "note": "" }).to_string())
        };
        let backend = scripted(ReadingMode::Off, chinese).limited(150, true);
        assert_eq!(reverse(&engine(), &english, &backend).unwrap().translation, "汉".repeat(8));
        // Never anything that fits.
        assert_eq!(
            learn(&engine(), "你好。", &scripted(ReadingMode::Off, translate).limited(0, true)),
            Err(Error::ContextTooLong)
        );
    }

    #[test]
    fn splits_what_comes_back_untranslated() {
        let text = sentences(4);
        let backend = scripted(ReadingMode::Free, |number, request, on_progress| {
            if chunker::sentences(asked(request)).len() > 1 {
                return Ok(serde_json::json!({ "translation": asked(request) }).to_string());
            }
            translate(number, request, on_progress)
        });
        assert_eq!(learn(&engine(), &text, &backend).unwrap().translation.replace(' ', ""), english(&text));
        let copies = |_: usize, request: &Request, _: &mut dyn FnMut(Progress)| {
            Ok(serde_json::json!({ "translation": asked(request), "chinese": asked(request) }).to_string())
        };
        // Parts too short to judge are shown as they come back.
        assert!(learn(&engine(), &text, &scripted(ReadingMode::Off, copies)).is_ok());
        // What is kept as it is in Chinese too isn't a copy.
        let kept = "123 @bob https://example.com";
        assert_eq!(reverse(&engine(), kept, &scripted(ReadingMode::Off, copies)).unwrap().translation, kept);
        assert_eq!(reverse(&engine(), "Hi", &scripted(ReadingMode::Off, copies)).unwrap_err(), Error::Untranslated);
    }

    #[test]
    fn shows_the_translation_as_it_arrives() {
        let backend = scripted(ReadingMode::Off, |_, _, on_progress| {
            let reply = r#"{"translation": "Hello there"}"#;
            on_progress(Progress::Thinking);
            for end in 1..reply.len() {
                on_progress(Progress::Text(&reply[..end]));
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(reply.into())
        });
        let (engine, mut shown, mut has_thought) = (engine(), vec![], false);
        let analysis = engine.offline("你好。");
        let start = Instant::now();
        let answer = engine.learn(&analysis, &BTreeMap::new(), &backend, &Cancel::default(), &mut |event| match event {
            Event::Thinking => has_thought = true,
            Event::Translation(text) => shown.push(text),
            _ => panic!("{event:?}"),
        });
        assert_eq!(answer.unwrap().translation, "Hello there");
        assert!(has_thought && shown.last().unwrap() == "Hello there");
        let most = start.elapsed().as_millis() / PACE.as_millis() + 2;
        assert!(shown.len() > 1 && shown.len() as u128 <= most, "{shown:?}");
        assert!(shown.iter().all(|text| "Hello there".starts_with(text)), "{shown:?}");
    }

    #[test]
    fn reverse_reads_its_own_chinese() {
        let engine = engine();
        let dictionary = pinyin(&engine.analyzer.analyze("我还没还你。"));
        let other = if dictionary[0] == "hái" { "huán" } else { "hái" };
        let run = |second: Result<String, Error>| {
            let backend = scripted(ReadingMode::Choose, move |number, request, _| {
                if number == 1 {
                    return Ok(r#"{"chinese": "我还没还你。", "note": "Casual."}"#.into());
                }
                let key = request.user.lines().find_map(|line| line.strip_suffix(&format!(" 还: {}", line.split(": ").nth(1)?)));
                second.clone().map(|reply| reply.replace("KEY", key.unwrap()))
            });
            let mut first = None;
            let answer = engine.reverse("I haven't paid you.", &BTreeMap::new(), &backend, &Cancel::default(), &mut |event| {
                if let Event::Analysis(analysis) = event {
                    first.get_or_insert(analysis);
                }
            });
            assert_eq!(pinyin(&first.unwrap()), dictionary, "shown with the dictionary's meanwhile");
            answer
        };
        let answer = run(Ok(format!(r#"{{"readings": {{"KEY": "{other}"}}}}"#))).unwrap();
        assert_eq!((answer.translation.as_str(), answer.note.as_str()), ("我还没还你。", "Casual."));
        assert_eq!(pinyin(&answer.analysis), [other, &dictionary[1]]);
        // The Chinese stands whatever happens to its readings, unless the user has moved on.
        for failure in [Error::ContextTooLong, Error::Failed("gone".into())] {
            assert_eq!(pinyin(&run(Err(failure)).unwrap().analysis), dictionary);
        }
        assert_eq!(pinyin(&run(Ok("no idea".into())).unwrap().analysis), dictionary);
        assert_eq!(run(Err(Error::Cancelled)).unwrap_err(), Error::Cancelled);
    }

    const SENTENCE: &str = "今天下午我们一起去图书馆看书。";

    /// Eight Passages.
    fn long() -> String {
        vec![SENTENCE.repeat(5); 8].join("\n")
    }

    /// The Passages asked for, by key.
    fn listed(request: &Request) -> Vec<(String, String)> {
        let lines = request.user.lines().filter_map(|line| line.strip_prefix('[')?.split_once("] "));
        lines.map(|(key, text)| (key.to_owned(), text.to_owned())).collect()
    }

    fn reply(passages: &[(String, String)]) -> String {
        let entries = passages.iter().map(|(key, text)| {
            // The mark some models repeat is taken off.
            format!("{}: {}", serde_json::json!(key), serde_json::json!(format!("[{key}] {}", english(text))))
        });
        format!(r#"{{"passages": {{{}}}}}"#, entries.collect::<Vec<_>>().join(", "))
    }

    fn done(answer: &Answer) -> Vec<i64> {
        answer.passages.keys().copied().collect()
    }

    #[test]
    fn translates_every_passage_in_one_request() {
        let backend = scripted(ReadingMode::Off, |_, request, on_progress| {
            // In an order of its own, and cut in the middle of one.
            let mut passages = listed(request);
            passages.reverse();
            let whole = reply(&passages);
            on_progress(Progress::Text(&whole[..whole.find("p06").unwrap() + 20]));
            Ok(whole)
        });
        let (engine, mut events) = (engine(), vec![]);
        let analysis = engine.offline(&long());
        let answer = engine.learn(&analysis, &BTreeMap::new(), &backend, &Cancel::default(), &mut |e| events.push(e)).unwrap();
        assert_eq!((done(&answer), answer.error), ((0..8).collect(), None));
        assert_eq!(answer.translation, vec![english(&SENTENCE.repeat(5)); 8].join("\n"));
        assert_eq!(backend.sent().len(), 1);
        let Event::Passages { texts, writing } = &events[0] else { panic!() };
        assert_eq!((texts.keys().copied().collect::<Vec<_>>(), *writing), (vec![5, 6, 7], Some(5)));
        assert!(matches!(events.last(), Some(Event::Passages { texts, writing: None }) if texts.len() == 8));
    }

    #[test]
    fn asks_again_for_the_ones_left_out() {
        let backend = scripted(ReadingMode::Off, |number, request, _| {
            let mut passages = listed(request);
            passages.retain(|(key, _)| number > 1 || key != "p03" && key != "p06");
            Ok(reply(&passages))
        });
        assert_eq!(learn(&engine(), &long(), &backend).unwrap().error, None);
        let again = backend.sent().pop().unwrap();
        assert!(backend.sent().len() == 2 && again.contains("[p03]") && again.contains("[p06]") && !again.contains("[p01]"));
    }

    #[test]
    fn one_bad_passage_doesnt_cost_the_others() {
        let without_second = [0, 2, 3, 4, 5, 6, 7];
        let refused = || Error::GaveUp("Scripted declined this text.".into());
        let refuses = scripted(ReadingMode::Off, move |_, request, _| {
            let passages = listed(request);
            if passages.iter().any(|(key, _)| key == "p02") { Err(refused()) } else { Ok(reply(&passages)) }
        });
        let answer = learn(&engine(), &long(), &refuses).unwrap();
        assert_eq!((done(&answer).as_slice(), answer.error), (&without_second[..], Some(refused())));
        // Left out, or copied.
        for copies in [true, false] {
            let backend = scripted(ReadingMode::Off, move |_, request, _| {
                let (bad, good): (Vec<_>, Vec<_>) = listed(request).into_iter().partition(|(key, _)| key == "p02");
                let copy = bad.iter().filter(|_| copies).map(|(key, text)| format!(r#""{key}": "{text}""#)).collect::<String>();
                let separator = if copy.is_empty() || good.is_empty() { "" } else { ", " };
                Ok(reply(&good).replace(r#"{"passages": {"#, &format!(r#"{{"passages": {{{copy}{separator}"#)))
            });
            let answer = learn(&engine(), &long(), &backend).unwrap();
            assert_eq!((done(&answer).as_slice(), answer.error), (&without_second[..], Some(Error::Untranslated)));
        }
    }

    #[test]
    fn keeps_what_an_unfinished_reply_finished() {
        // Goes away for good after three Passages and a half.
        let backend = Scripted {
            status: Status::Unavailable(String::new()),
            ..scripted(ReadingMode::Off, |number, request, on_progress| {
                if number == 1 {
                    let whole = reply(&listed(request));
                    on_progress(Progress::Text(&whole[..whole.find("p04").unwrap() + 90]));
                }
                Err(Error::Failed("gone".into()))
            })
        };
        let answer = learn(&engine(), &long(), &backend).unwrap();
        assert_eq!((done(&answer), answer.error), (vec![0, 1, 2], Some(Error::Failed("gone".into()))));
        assert_eq!(backend.sent().len(), 1, "one that is gone isn't asked again and again");
        assert_eq!(learn(&engine(), &long(), &backend).unwrap_err(), Error::Failed("gone".into()));
        assert_eq!(backend.sent().len(), 2);
        // Nor is one that always gives up, for ever.
        let failing = scripted(ReadingMode::Off, |_, _, _| Err(Error::GaveUp("stuck".into())));
        let twice = format!("{}\n{}", long(), long());
        assert!(learn(&engine(), &twice, &failing).is_err() && failing.sent().len() == 3);
    }

    #[test]
    fn sends_the_passages_that_fit() {
        for measures in [true, false] {
            let backend = scripted(ReadingMode::Free, |_, request, _| Ok(reply(&listed(request)))).limited(300, measures);
            let answer = learn(&engine(), &long(), &backend).unwrap();
            assert_eq!((done(&answer).len(), answer.error), (8, None));
            assert!(backend.sent().iter().any(|user| user.contains("Preceding text")));
            assert!(!measures || backend.sent().iter().all(|user| user.chars().count() <= 300));
        }
        // Too small for even one of them: its sentences, by themselves.
        let backend = scripted(ReadingMode::Off, translate).limited(100, true);
        let answer = learn(&engine(), &vec![SENTENCE.repeat(7); 2].join("\n"), &backend).unwrap();
        assert_eq!((done(&answer), answer.error), (vec![0, 1], None));
        assert_eq!(answer.passages[&1].replace(' ', ""), english(&SENTENCE.repeat(7)));
    }

    #[test]
    fn asks_only_for_what_is_wanted() {
        let engine = engine();
        let text = format!("{}\n\nhttps://example.com/{}\n\n{}", SENTENCE.repeat(5), "a".repeat(200), SENTENCE.repeat(5));
        let analysis = engine.offline(&text);
        let backend = scripted(ReadingMode::Off, |_, request, _| Ok(reply(&listed(request))));
        let have = BTreeMap::from([(0, "Had.".to_owned())]);
        let answer = engine.learn(&analysis, &have, &backend, &Cancel::default(), &mut |_| {}).unwrap();
        assert_eq!((done(&answer), answer.error), (vec![0, 2], None));
        assert!(answer.translation.starts_with("Had.\n\nhttps://example.com/a"));
        assert!(!backend.sent()[0].contains("[p01]") && !backend.sent()[0].contains("[p02]"));
        engine.learn(&analysis, &answer.passages, &backend, &Cancel::default(), &mut |_| {}).unwrap();
        assert_eq!(backend.sent().len(), 1, "nothing is left to ask");
    }

    #[test]
    fn says_long_english_in_chinese() {
        let paragraph = "We went for a walk in the park together. ".repeat(6);
        let text = [&paragraph, "https://example.com", &paragraph].map(str::trim).join("\n\n");
        let backend = scripted(ReadingMode::Off, |_, request, _| {
            let passages = listed(request).into_iter().map(|(key, _)| format!(r#""{key}": "我们\n去。""#));
            Ok(format!(r#"{{"chinese": {{{}}}, "note": "Plain."}}"#, passages.collect::<Vec<_>>().join(", ")))
        });
        let (engine, mut events) = (engine(), vec![]);
        let answer = engine.reverse(&text, &BTreeMap::new(), &backend, &Cancel::default(), &mut |e| events.push(e)).unwrap();
        assert_eq!(
            (answer.translation.as_str(), answer.note.as_str()),
            ("我们去。\n\nhttps://example.com\n\n我们去。", "Plain.")
        );
        assert_eq!((done(&answer), answer.analysis.passages.len()), (vec![0, 2], 3));
        // Its words keep their ids while the rest comes in.
        assert_eq!(answer.analysis.segments.last().unwrap().id / 10_000, 2);
        assert!(events.iter().any(|event| matches!(event, Event::Analysis(_))));
    }

    /// Answers a request for readings with the last option of each.
    fn last_readings(request: &Request) -> Option<String> {
        let (_, words) = request.user.split_once("more than one reading:\n")?;
        let chosen = words.lines().map(|line| {
            let (key, options) = line.split_once(' ').unwrap();
            format!(r#""{key}": "{}""#, options.rsplit(" | ").next().unwrap())
        });
        Some(format!(r#"{{"readings": {{{}}}}}"#, chosen.collect::<Vec<_>>().join(", ")))
    }

    #[test]
    fn asks_for_readings_once_translated() {
        let text = vec![format!("{}还。", SENTENCE.repeat(3)); 6].join("\n");
        let backend = scripted(ReadingMode::Choose, |_, request, _| {
            last_readings(request).map_or_else(
                || {
                    let mut passages = listed(request);
                    passages.retain(|(key, _)| key != "p06");
                    Ok(reply(&passages))
                },
                Ok,
            )
        });
        let (engine, mut steps) = (engine(), vec![]);
        let analysis = engine.offline(&text);
        assert_eq!(analysis.passages.len(), 6);
        let mut on_event = |event| {
            if let Event::Analysis(analysis) = event {
                steps.push(analysis);
            }
        };
        let answer = engine.learn(&analysis, &BTreeMap::new(), &backend, &Cancel::default(), &mut on_event).unwrap();
        // Four Passages, then one; the last wasn't translated, so it isn't asked about.
        let corrected =
            |a: &OfflineAnalysis| a.words().filter(|w| w.text == "还").map(|w| w.reading_corrected).collect::<Vec<_>>();
        assert_eq!(corrected(&answer.analysis), [true, true, true, true, true, false]);
        assert_eq!(steps.iter().map(|a| corrected(a).iter().filter(|c| **c).count()).collect::<Vec<_>>(), [4, 5]);

        // Trying again keeps them, and asks only how the new one reads.
        let backend =
            scripted(ReadingMode::Choose, |_, request, _| Ok(last_readings(request).unwrap_or_else(|| reply(&listed(request)))));
        let answer = engine.learn(&answer.analysis, &answer.passages, &backend, &Cancel::default(), &mut |_| {}).unwrap();
        assert_eq!(corrected(&answer.analysis), [true; 6]);
        assert!(backend.sent().len() == 2 && backend.sent()[1].matches(" 还: ").count() == 1);
    }

    #[test]
    fn stopping_sends_nothing_more() {
        let engine = engine();
        let text = vec![format!("{}还。", SENTENCE.repeat(7)); 2].join("\n");
        // Stopped during each measurement in turn.
        let run = |stop: usize, limit: usize, is_reverse: bool| {
            let cancel = Cancel::default();
            let stopping = cancel.clone();
            let backend = Scripted {
                on_measure: Box::new(move |number| {
                    if number == stop {
                        stopping.cancel();
                    }
                }),
                ..scripted(ReadingMode::Choose, move |number, request, on_progress| {
                    if let Some(readings) = last_readings(request) {
                        Ok(readings)
                    } else if is_reverse {
                        Ok(r#"{"chinese": "我还没还你。", "note": ""}"#.into())
                    } else if listed(request).is_empty() {
                        translate(number, request, on_progress)
                    } else {
                        Ok(reply(&listed(request)))
                    }
                })
                .limited(limit, true)
            };
            let have = BTreeMap::new();
            let result = if is_reverse {
                engine.reverse("I haven't paid you.", &have, &backend, &cancel, &mut |_| {})
            } else {
                engine.learn(&engine.offline(&text), &have, &backend, &cancel, &mut |_| {})
            };
            (result, backend.sent().len(), *backend.measured.lock().unwrap())
        };
        for (limit, is_reverse) in [(usize::MAX, false), (100, false), (usize::MAX, true)] {
            let (result, _, measurements) = run(0, limit, is_reverse);
            assert!(result.is_ok() && measurements > 1, "{result:?}");
            let mut before = 0;
            for stop in 1..=measurements {
                let (result, sent, measured) = run(stop, limit, is_reverse);
                assert_eq!((result.unwrap_err(), measured), (Error::Cancelled, stop));
                assert!(sent >= before && sent <= stop);
                before = sent;
            }
        }
    }

    #[test]
    fn explains_long_text_in_parts() {
        let text = sentences(4);
        for measures in [true, false] {
            let explains = |number: usize, _: &Request, _: &mut dyn FnMut(Progress)| {
                Ok(format!("<think>hm</think>```markdown\n- note {number}\n```"))
            };
            let backend = scripted(ReadingMode::Off, explains).limited(75, measures);
            let mut shown = String::new();
            let explain = |backend: &dyn Backend, text: &str, on_text: &mut dyn FnMut(&str)| {
                engine().explain(text, "English", backend, &Cancel::default(), on_text)
            };
            let explanation = explain(&backend, &text, &mut |text| text.clone_into(&mut shown)).unwrap();
            assert_eq!(explanation, shown);
            let sent: Vec<String> = backend.sent().into_iter().filter(|user| user.chars().count() <= 75).collect();
            let parts: String = sent.iter().map(|user| user.strip_prefix("Text:\n").unwrap()).collect();
            assert_eq!(parts, text, "every part, in order, without the Translation of the whole");
            assert!(explanation.starts_with(&format!("**Part 1 of {}**\n\n- note ", sent.len())), "{explanation}");
            assert_eq!(explanation.matches("\n\n---\n\n**Part ").count(), sent.len() - 1);

            let backend = scripted(ReadingMode::Off, explains);
            assert_eq!(explain(&backend, &text, &mut |_| {}).unwrap(), "- note 1");
            assert!(backend.sent()[0].ends_with("Translation (for reference):\nEnglish"));
        }
        // When the second part fails, the first is still shown.
        let backend = scripted(ReadingMode::Off, |number, _, on_progress| {
            on_progress(Progress::Text("half"));
            if number == 1 { Ok("one".into()) } else { Err(Error::Failed("gone".into())) }
        });
        let mut shown = String::new();
        let result =
            engine().explain(&text, "", &backend.limited(75, true), &Cancel::default(), &mut |text| text.clone_into(&mut shown));
        assert!(result.is_err() && shown.starts_with("**Part 1 of ") && shown.ends_with("one"), "{shown}");
    }

    #[test]
    fn keeps_only_answers_worth_showing_again() {
        let engine = engine();
        let store = Arc::new(Store::in_memory());
        let look_up = |text: &str, base: &Arc<Scripted>| {
            let entry = store.record(Source::Selection, false, text);
            let backend = Reusing::new(base.clone(), store.clone(), text, entry, false);
            (learn(&engine, text, &backend).unwrap().translation, backend.reused_date().is_some())
        };
        // Too short to call a copy, so it is shown, but the next Lookup asks again.
        let copies_once = Arc::new(scripted(ReadingMode::Off, |number, _, _| {
            Ok(if number == 1 { r#"{"translation": "你好"}"# } else { r#"{"translation": "Hello"}"# }.into())
        }));
        assert_eq!(look_up("你好", &copies_once), ("你好".into(), false));
        assert_eq!(look_up("你好", &copies_once), ("Hello".into(), false));
        assert_eq!(look_up("你好", &copies_once), ("Hello".into(), true));
        // Passages, only when all of them came.
        let drops_once = Arc::new(scripted(ReadingMode::Off, |number, request, _| {
            let mut passages = listed(request);
            passages.truncate(if number == 1 { 6 } else { 8 });
            Ok(reply(&passages))
        }));
        for (is_reused, requests) in [(false, 2), (false, 3), (true, 3)] {
            assert_eq!(look_up(&long(), &drops_once).1, is_reused);
            assert_eq!(drops_once.sent().len(), requests);
        }
    }

    /// Only translates: each text in brackets, until `fails_at`.
    struct Bracketing {
        fails_at: usize,
        sent: Mutex<Vec<String>>,
    }

    impl Backend for Bracketing {
        fn label(&self) -> String {
            "Bracketing".into()
        }
        fn reading_mode(&self) -> ReadingMode {
            ReadingMode::Off
        }
        fn status(&self) -> Status {
            Status::Ready(String::new())
        }
        fn models(&self) -> Result<Vec<Model>, Error> {
            Ok(vec![])
        }
        fn ask(&self, _: &Request, _: &Cancel, _: &mut dyn FnMut(Progress)) -> Result<Reply, Error> {
            panic!("it was sent a prompt")
        }
        fn translator(&self) -> Option<&dyn Translator> {
            Some(self)
        }
    }

    impl Translator for Bracketing {
        fn translate(
            &self,
            texts: &[String],
            _: Direction,
            _: &Cancel,
            on_text: &mut dyn FnMut(usize, String),
        ) -> Result<(), Error> {
            for (at, text) in texts.iter().enumerate() {
                if at == self.fails_at {
                    return Err(Error::Failed("gone".into()));
                }
                self.sent.lock().unwrap().push(text.clone());
                on_text(at, format!("好[{text}]"));
            }
            Ok(())
        }
    }

    #[test]
    fn translates_plainly() {
        let engine = engine();
        let plain = |fails_at| Bracketing { fails_at, sent: Mutex::default() };
        // Traditional is sent as Simplified, and nothing but the text is.
        let backend = plain(9);
        assert_eq!(learn(&engine, "還沒還", &backend).unwrap().translation, "好[还没还]");
        let said = reverse(&engine, "See you", &backend).unwrap();
        assert_eq!((said.translation.as_str(), said.analysis.source.as_str()), ("好[See you]", "好[See you]"));
        assert_eq!(*backend.sent.lock().unwrap(), ["还没还", "See you"]);
        assert_eq!(learn(&engine, "还没", &plain(0)), Err(Error::Failed("gone".into())));

        // A long text keeps what was translated, and only the rest is asked for again.
        let text = long();
        let (analysis, backend) = (engine.offline(&text), plain(1));
        let mut shown = 0;
        let first = engine.learn(&analysis, &BTreeMap::new(), &backend, &Cancel::default(), &mut |_| shown += 1).unwrap();
        assert_eq!((first.passages.len(), &first.error, shown), (1, &Some(Error::Failed("gone".into())), 1));
        let backend = plain(99);
        let rest = engine.learn(&analysis, &first.passages, &backend, &Cancel::default(), &mut |_| {}).unwrap();
        let wanted = analysis.passages.iter().filter(|p| has_han(&p.passage.text)).count();
        assert_eq!((rest.passages.len(), &rest.error, backend.sent.lock().unwrap().len()), (wanted, &None, wanted - 1));
        let stopped = Cancel::default();
        stopped.cancel();
        let result = engine.learn(&analysis, &BTreeMap::new(), &plain(99), &stopped, &mut |_| panic!("shown after stopping"));
        assert_eq!(result, Err(Error::Cancelled));
    }

    #[test]
    fn knows_mixed_text() {
        assert!(is_mixed("这个 feature 明天 ship 吗？"));
        for text in ["你好", "Hello there", "@张三 看 https://example.com #AI 2026"] {
            assert!(!is_mixed(text), "{text}");
        }
    }

    #[test]
    fn reads_pictures() {
        let backend = scripted(ReadingMode::Off, |_, request, _| {
            assert_eq!(request.image.as_deref(), Some(&[1, 2][..]));
            Ok("<think>…</think>\n你好\n".into())
        });
        assert_eq!(engine().transcribe(&[1, 2], &backend, &Cancel::default()).unwrap(), "你好");
    }
}
