//! The Lookup engine and session against Backends with one habit each.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use kandong_core::analyzer::OfflineAnalyzer;
use kandong_core::backend::{Backend, BackendError, Cancel, Ending, Event, Status as BackendStatus};
use kandong_core::cedict::CeDict;
use kandong_core::hsk::HskTable;
use kandong_core::lookup::{Asking, LookupEngine, PassageProgress, PassageReplies, Progress};
use kandong_core::passages::{self, Passage};
use kandong_core::replies::ReadingCorrection;
use kandong_core::request::{Direction, ReadingMode, Request};
use kandong_core::segmenter::JiebaSegmenter;
use kandong_core::session::{LookupState, PassageStatus, Session, Status};
use kandong_core::text::{has_han, is_han};
use kandong_core::workspace::Term;
use serde_json::json;

type Reply = dyn Fn(&Request, usize, &mut dyn FnMut(Event)) -> Result<Ending, BackendError> + Send + Sync;

/// Answers as its function does, which also hears how many requests came before.
struct Fake {
    mode: ReadingMode,
    /// The longest prompt it takes, and whether it says so beforehand.
    limit: Option<(usize, bool)>,
    reply: Box<Reply>,
    asked: Mutex<Vec<Request>>,
}

impl Fake {
    fn new(
        mode: ReadingMode,
        reply: impl Fn(&Request, usize, &mut dyn FnMut(Event)) -> Result<Ending, BackendError> + Send + Sync + 'static,
    ) -> Self {
        Self { mode, limit: None, reply: Box::new(reply), asked: Mutex::default() }
    }

    fn limited(self, limit: usize, measures: bool) -> Self {
        Self { limit: Some((limit, measures)), ..self }
    }

    fn prompts(&self) -> Vec<String> {
        self.asked.lock().unwrap().iter().map(|request| request.user.clone()).collect()
    }
}

impl Backend for Fake {
    fn label(&self) -> String {
        "Fake".into()
    }
    fn reading_mode(&self) -> ReadingMode {
        self.mode
    }
    fn supports_images(&self, _: &Cancel) -> bool {
        false
    }
    fn status(&self, _: &Cancel) -> BackendStatus {
        BackendStatus::Ready { model: "fake".into() }
    }
    fn fits(&self, request: &Request, _: &Cancel) -> Option<bool> {
        self.limit.filter(|(_, measures)| *measures).map(|(limit, _)| length(&request.user) <= limit)
    }
    fn respond(&self, request: &Request, cancel: &Cancel, on_event: &mut dyn FnMut(Event)) -> Result<Ending, BackendError> {
        cancel.check()?;
        let earlier = {
            let mut asked = self.asked.lock().unwrap();
            asked.push(request.clone());
            asked.len() - 1
        };
        if self.limit.is_some_and(|(limit, _)| length(&request.user) > limit) {
            return Err(BackendError::ContextTooLong);
        }
        let ending = (self.reply)(request, earlier, on_event)?;
        cancel.check()?;
        Ok(ending)
    }
}

fn length(text: &str) -> usize {
    text.chars().count()
}

fn engine() -> LookupEngine {
    let dict = "还 还 [hai2] /still/\n还 还 [huan2] /to return/\n長大 长大 [zhang3 da4] /to grow up/\n\
                長 长 [chang2] /long/\n長 长 [zhang3] /to grow/\n大 大 [da4] /big/\n";
    let dict = CeDict::parse(dict, &[]);
    let analyzer = OfflineAnalyzer::new(dict, HskTable::parse(""), Box::new(JiebaSegmenter::new()));
    LookupEngine { analyzer, context: String::new(), terms: vec![] }
}

/// The text a prompt asks about.
fn asked_text(request: &Request) -> &str {
    let text = request.user.split_once("Text:\n").or(request.user.split_once("English:\n")).unwrap().1;
    text.split("\n\nDictionary pinyin:").next().unwrap()
}

/// Chinese characters become "h".
fn fake_english(text: &str) -> String {
    text.replace(is_han, "h")
}

/// Translates whatever it is asked.
fn translator(mode: ReadingMode) -> Fake {
    Fake::new(mode, |request, _, on_event| {
        let text = asked_text(request);
        let reply = if request.stream_field == Some("chinese") {
            json!({"chinese": text.replace(|c: char| c.is_ascii_alphabetic(), "汉"), "note": "Casual."})
        } else {
            json!({"translation": fake_english(text), "readingCorrections": []})
        };
        on_event(Event::Text(&reply.to_string()));
        Ok(Ending::Finished)
    })
}

fn learn(engine: &LookupEngine, text: &str, backend: &Fake) -> Result<(String, Vec<Progress>), BackendError> {
    let mut progress = vec![];
    let asking = Asking { backend, cancel: &Cancel::new() };
    let learned = engine.learn(&engine.analyzer.analyze(text), asking, &mut |step| progress.push(step))?;
    Ok((learned.0, progress))
}

fn sentences(count: usize) -> String {
    (1..=count).map(|at| format!("第{at}句话说的是今天下午我们一起去图书馆看书。")).collect()
}

fn spaceless(text: &str) -> String {
    text.split_whitespace().collect()
}

// MARK: Text shown whole

#[test]
fn short_text_is_sent_whole() {
    let backend = translator(ReadingMode::Free).limited(2000, true);
    let text = "今天下午三点上中文课。";
    assert_eq!(learn(&engine(), text, &backend).unwrap().0, fake_english(text));
    assert_eq!(backend.prompts().len(), 1);
    assert!(backend.prompts()[0].contains("Dictionary pinyin"));
}

#[test]
fn long_text_drops_readings_before_it_is_split() {
    for measures in [true, false] {
        let text = sentences(3);
        let backend = translator(ReadingMode::Free).limited(length(&text) + 40, measures);
        assert_eq!(learn(&engine(), &text, &backend).unwrap().0, fake_english(&text));
        let last = backend.prompts().pop().unwrap();
        assert!(!last.contains("Dictionary pinyin") && last.contains(&text));
    }
}

#[test]
fn context_is_trimmed_before_the_text_is_split() {
    let context = "I read a lot of Chinese news about technology and business.\n".repeat(12);
    let text = sentences(1);
    let backend = translator(ReadingMode::Free).limited(length(&text) + 520, true);
    learn(&LookupEngine { context, ..engine() }, &text, &backend).unwrap();
    assert_eq!(backend.prompts().len(), 1);
    assert!(backend.prompts()[0].contains(" …"));
}

#[test]
fn text_that_does_not_fit_goes_in_parts() {
    for measures in [true, false] {
        let text = sentences(12);
        let backend = translator(ReadingMode::Free).limited(200, measures);
        let term = Term { chinese: "第12句".into(), english: "line twelve".into(), note: String::new() };
        let (translation, progress) = learn(&LookupEngine { terms: vec![term], ..engine() }, &text, &backend).unwrap();
        let prompts = backend.prompts();
        let parts: Vec<&String> = prompts.iter().filter(|prompt| length(prompt) <= 200).collect();
        assert!(parts.len() > 1);
        assert_eq!(translation.matches(' ').count(), parts.len() - 1, "joined with a space");
        assert_eq!(spaceless(&translation), fake_english(&text));
        assert!(parts[1..].iter().all(|part| part.contains("Preceding text")));
        assert_eq!(parts.iter().filter(|part| part.contains("line twelve")).count(), 1, "Terms go where they are used");
        let Some(Progress::Translating { completed, .. }) = progress.last() else { panic!() };
        assert_eq!(*completed, parts.len());
        if measures {
            assert_eq!(parts.len(), prompts.len(), "nothing is sent that can't fit");
        }
    }
}

#[test]
fn a_copied_text_is_asked_for_again_in_parts() {
    // Copies anything longer than one sentence.
    let backend = Fake::new(ReadingMode::Free, |request, _, on_event| {
        let text = asked_text(request);
        let copies = text.matches('。').count() > 1;
        let reply = if copies { text.to_owned() } else { "ab".repeat(length(text)) };
        on_event(Event::Text(&json!({"translation": reply}).to_string()));
        Ok(Ending::Finished)
    });
    assert_eq!(learn(&engine(), &sentences(4), &backend).unwrap().0.split(' ').count(), 4);
}

#[test]
fn says_english_in_chinese_in_parts() {
    let english: String = (1..=10).map(|at| format!("Sentence number {at} is about going to the library. ")).collect();
    let backend = translator(ReadingMode::Off).limited(250, true);
    let cancel = Cancel::new();
    let (reply, analysis) = engine().reverse(&english, Asking { backend: &backend, cancel: &cancel }, &mut |_| {}).unwrap();
    assert!(backend.prompts().len() > 1);
    assert_eq!(spaceless(&reply.chinese), spaceless(&english.replace(|c: char| c.is_ascii_alphabetic(), "汉")));
    assert_eq!((reply.note.as_str(), analysis.source), ("Casual.", reply.chinese));

    // Nothing to translate comes back as it is.
    let kept = "123 @bob https://example.com";
    let echo = Fake::new(ReadingMode::Off, |request, _, on_event| {
        on_event(Event::Text(&json!({"chinese": asked_text(request)}).to_string()));
        Ok(Ending::Finished)
    });
    let asking = Asking { backend: &echo, cancel: &cancel };
    assert_eq!(engine().reverse(kept, asking, &mut |_| {}).unwrap().0.chinese, kept);
    assert_eq!(engine().reverse("See you", asking, &mut |_| {}).unwrap_err(), BackendError::Untranslated);
}

#[test]
fn shows_the_translation_as_it_comes_in() {
    let backend = Fake::new(ReadingMode::Off, |_, _, on_event| {
        on_event(Event::Thinking);
        for piece in [r#"{"transl"#, r#"ation": "Hel"#, "lo th", r#"ere"}"#] {
            on_event(Event::Text(piece));
            thread::sleep(Duration::from_millis(90));
        }
        Ok(Ending::Finished)
    });
    let (translation, progress) = learn(&engine(), "你好。", &backend).unwrap();
    assert_eq!(translation, "Hello there");
    assert_eq!(progress[0], Progress::Thinking);
    let shown = |text: &str| Progress::Translating { text: text.into(), completed: 0, total: Some(1) };
    assert_eq!(progress[1..], [shown("Hel"), shown("Hello th"), shown("Hello there")]);
}

#[test]
fn stopping_sends_nothing_more() {
    let text = sentences(12);
    let cancel = Cancel::new();
    let stop = cancel.clone();
    let backend = Fake::new(ReadingMode::Off, move |_, _, _| {
        stop.cancel();
        Err(BackendError::ContextTooLong)
    });
    let engine = engine();
    let asking = Asking { backend: &backend, cancel: &cancel };
    assert_eq!(engine.learn(&engine.offline(&text), asking, &mut |_| {}).unwrap_err(), BackendError::Cancelled);
    assert_eq!(backend.prompts().len(), 1);
}

// MARK: Readings

#[test]
fn only_the_readings_asked_for_change_anything() {
    let reading = |mode| {
        let backend = Fake::new(mode, |_, _, on_event| {
            let reply = json!({
                "translation": "Still.", "readings": {"w0": "HÁI"}, "readingCorrections": [{"word": "还", "pinyin": "hài"}],
            });
            on_event(Event::Text(&reply.to_string()));
            Ok(Ending::Finished)
        });
        let engine = engine();
        let analysis = engine.analyzer.analyze("还");
        assert_eq!(analysis.segments[0].pinyin(), "huán");
        let asking = Asking { backend: &backend, cancel: &Cancel::new() };
        engine.learn(&analysis, asking, &mut |_| {}).unwrap().1.segments.remove(0)
    };
    assert_eq!(reading(ReadingMode::Off).pinyin(), "huán");
    assert_eq!(reading(ReadingMode::Free).pinyin(), "hài", "Free takes the model's word");
    let chosen = reading(ReadingMode::Choose);
    assert_eq!((chosen.pinyin().as_str(), chosen.gloss().as_str()), ("hái", "still"));
    assert_eq!((chosen.alternative_readings, chosen.reading_corrected), (vec!["huán".to_owned()], true));
}

#[test]
fn applies_readings_where_they_belong() {
    let engine = engine();
    let analysis = engine.analyzer.analyze("还，还，长大");
    let words: Vec<i64> = analysis.words().map(|word| word.id).collect();
    let readings = |analysis: &kandong_core::analysis::OfflineAnalysis| {
        analysis.words().map(|word| (word.pinyin(), word.reading_corrected)).collect::<Vec<_>>()
    };
    let chosen = HashMap::from([(format!("w{}", words[1]), "hái".into()), ("w999".into(), "x".into())]);
    let expected = |second: &str| {
        [("huán", false), (second, second != "huán"), ("zhǎng dà", false)].map(|(reading, changed)| (reading.to_owned(), changed))
    };
    assert_eq!(readings(&engine.apply_readings(&chosen, &analysis)), expected("hái"));
    let invented = HashMap::from([(format!("w{}", words[1]), "hài".into())]);
    assert_eq!(readings(&engine.apply_readings(&invented, &analysis)), expected("huán"), "not one of the dictionary's");

    let correct = |corrections: &[(String, &str)]| {
        let corrections: Vec<_> = corrections
            .iter()
            .map(|(word, pinyin)| ReadingCorrection { word: word.clone(), pinyin: pinyin.to_string() })
            .collect();
        readings(&engine.apply_corrections(&corrections, &analysis))
    };
    assert_eq!(correct(&[(format!("还#{}", words[1]), "hái")]), expected("hái"));
    // A label wins over the plain word.
    let both = correct(&[(format!("还#{}", words[0]), "huán"), ("还".into(), "hái")]);
    assert_eq!(both, expected("hái"));
    assert_eq!(correct(&[("还#999".into(), "hái")]), expected("huán"));
    // Written together, as models do, and the same as before.
    assert_eq!(correct(&[("长大".into(), "zhǎngdà")]), expected("huán"));
    assert_eq!(correct(&[("长大".into(), "chángdà")])[2], ("cháng dà".to_owned(), true));
}

// MARK: Passages

const SENTENCE: &str = "今天下午我们一起去图书馆看书，然后回家吃饭。";

fn long_text() -> String {
    vec![SENTENCE.repeat(5); 8].join("\n")
}

/// Answers for each `[p01]` in the prompt with what `reply` makes of its key and text, if anything.
fn by_passage(reply: impl Fn(&str, &str, usize) -> Option<String> + Send + Sync + 'static) -> Box<Reply> {
    Box::new(move |request, earlier, on_event| {
        let object = if request.user.contains("English:\n") { "chinese" } else { "passages" };
        let passages = request.user.lines().filter_map(|line| line.strip_prefix('[')?.split_once("] "));
        let replies: serde_json::Map<_, _> =
            passages.filter_map(|(key, text)| Some((key.to_owned(), reply(key, text, earlier)?.into()))).collect();
        on_event(Event::Text(&json!({ object: replies }).to_string()));
        Ok(Ending::Finished)
    })
}

fn words(text: &str) -> String {
    "word ".repeat(length(text) / 2)
}

fn learn_passages(backend: &Fake) -> PassageReplies {
    let engine = engine();
    let analysis = engine.offline(&long_text());
    let wanted: Vec<Passage> = analysis.passages.iter().map(|part| part.passage.clone()).collect();
    assert_eq!(wanted.len(), 8);
    let asking = Asking { backend, cancel: &Cancel::new() };
    engine.learn_passages(&analysis, &wanted, asking, &mut |_| {}).unwrap().0
}

fn ids(replies: &PassageReplies) -> Vec<i64> {
    let mut ids: Vec<i64> = replies.texts.keys().copied().collect();
    ids.sort();
    ids
}

#[test]
fn translates_every_passage_in_one_request() {
    let backend = Fake::new(ReadingMode::Off, by_passage(|key, text, _| Some(format!(" [{key}] {}", words(text)))));
    let replies = learn_passages(&backend);
    assert_eq!((ids(&replies), backend.prompts().len()), ((0..8).collect(), 1));
    assert!(replies.texts[&0].starts_with("word"), "without the mark some models repeat");
    assert_eq!(replies.error, None);
}

#[test]
fn asks_again_only_for_what_is_left_out() {
    let backend = Fake::new(
        ReadingMode::Off,
        by_passage(|key, text, earlier| (earlier > 0 || !["p03", "p06"].contains(&key)).then(|| words(text))),
    );
    assert_eq!(ids(&learn_passages(&backend)).len(), 8);
    let prompts = backend.prompts();
    assert_eq!(prompts.len(), 2);
    assert!(prompts[1].contains("[p03]") && prompts[1].contains("[p06]") && !prompts[1].contains("[p01]"));

    // One that never comes, or is always copied, doesn't lose the rest.
    let dropped = Fake::new(ReadingMode::Off, by_passage(|key, text, _| (key != "p02").then(|| words(text))));
    let copied =
        Fake::new(ReadingMode::Off, by_passage(|key, text, _| Some(if key == "p02" { text.into() } else { words(text) })));
    for backend in [dropped, copied] {
        let replies = learn_passages(&backend);
        assert_eq!((ids(&replies), replies.error), (vec![0, 2, 3, 4, 5, 6, 7], None));
    }
}

#[test]
fn keeps_what_an_unfinished_reply_finished() {
    // In an order of its own: p02 is finished, p01 isn't. After that the server is gone.
    let backend = Fake::new(ReadingMode::Off, |_, earlier, on_event| {
        if earlier > 0 {
            return Err(BackendError::Failed("gone".into()));
        }
        let reply = format!(r#"{{"passages": {{"p02": "{0}", "p01": "{0}"#, "word ".repeat(60));
        on_event(Event::Text(&reply));
        Err(BackendError::CutOff { name: "Fake".into() })
    });
    let replies = learn_passages(&backend);
    assert_eq!((ids(&replies), replies.error), (vec![1], Some(BackendError::Failed("gone".into()))));
    assert_eq!(backend.prompts().len(), 2, "a server that is gone isn't asked again");
}

#[test]
fn a_refused_passage_loses_only_its_batch() {
    let answer = by_passage(|_, text, _| Some(words(text)));
    let backend = Fake::new(ReadingMode::Off, move |request, earlier, on_event| {
        if request.user.contains("[p02]") {
            return Err(BackendError::Refused { name: "Fake".into() });
        }
        answer(request, earlier, on_event)
    });
    let replies = learn_passages(&backend);
    assert_eq!(ids(&replies), [4, 5, 6, 7]);
    assert_eq!(replies.error, Some(BackendError::Refused { name: "Fake".into() }));
}

#[test]
fn sends_as_many_passages_as_fit() {
    for measures in [true, false] {
        let backend = Fake::new(ReadingMode::Off, by_passage(|_, text, _| Some(words(text)))).limited(300, measures);
        assert_eq!(ids(&learn_passages(&backend)).len(), 8);
        let prompts = backend.prompts();
        assert!(prompts.len() > 1 && prompts.iter().any(|prompt| prompt.contains("Preceding text")));
        assert!(!measures || prompts.iter().all(|prompt| length(prompt) <= 300));
    }
    // So small a limit that each Passage goes in parts.
    let keyed = by_passage(|_, text, _| Some(words(text)));
    let whole = translator(ReadingMode::Off).reply;
    let backend = Fake::new(ReadingMode::Off, move |request, earlier, on_event| {
        if request.user.contains("[p0") { keyed(request, earlier, on_event) } else { whole(request, earlier, on_event) }
    });
    assert_eq!(ids(&learn_passages(&backend.limited(100, true))).len(), 8);
}

#[test]
fn says_which_passage_is_coming_in() {
    let backend = Fake::new(ReadingMode::Off, |_, _, on_event| {
        for piece in [r#"{"chinese": {"p01": "我们"#, r#"走了。", "p02": "再"#, r#"见。"}, "note": "Casual."}"#] {
            on_event(Event::Text(piece));
            thread::sleep(Duration::from_millis(90));
        }
        Ok(Ending::Finished)
    });
    let paragraph = "We went for a walk in the park together. ".repeat(6);
    let passages = passages::split(&[paragraph.as_str(); 2].join("\n\n"));
    assert_eq!(passages.len(), 2);
    let mut seen = vec![];
    let asking = Asking { backend: &backend, cancel: &Cancel::new() };
    let replies = engine().reverse_passages(&passages, &passages, asking, &mut |progress| {
        let PassageProgress::Translating { texts, current } = progress else { return };
        seen.push((texts.len(), current));
    });
    assert_eq!(seen, [(1, Some(0)), (2, Some(1)), (2, None), (2, None)]);
    assert_eq!(replies.unwrap().note, "Casual.");
}

// MARK: The session

/// A session, and the states it went through.
fn session(text: &str) -> (Arc<Session>, mpsc::Receiver<LookupState>) {
    let (send, states) = mpsc::channel();
    let session = Session::new(Arc::new(engine()), text, None, move |state| {
        let _ = send.send(state.clone());
    });
    (Arc::new(session), states)
}

#[test]
fn a_lookup_goes_from_its_reading_to_its_explanation() {
    let (session, states) = session(" 我还没吃。\n");
    session.read();
    let read = states.recv().unwrap();
    assert_eq!((read.source.as_str(), read.direction, &read.status), ("我还没吃。", Direction::Learn, &Status::Unasked));
    assert!(read.analysis.is_some() && read.can_explain());

    session.translate(&translator(ReadingMode::Free));
    assert!(states.recv().unwrap().status.is_translating());
    let done = session.state();
    assert_eq!((done.translation.as_str(), &done.status), ("hhhh。", &Status::Done));

    let explains = Fake::new(ReadingMode::Off, |request, _, on_event| {
        assert!(request.user.contains("Translation (for reference):\nhhhh。"));
        on_event(Event::Thinking);
        on_event(Event::Text("```markdown\n**Structure**"));
        on_event(Event::Text(": plain\n```"));
        Ok(Ending::Finished)
    });
    session.explain(&explains);
    let explained = session.state().explanation;
    assert_eq!((explained.text.as_str(), explained.is_running, explained.has_more()), ("**Structure**: plain", false, false));
    session.explain(&explains);
    assert_eq!(explains.prompts().len(), 1, "there is nothing more to explain");
}

#[test]
fn a_failed_translation_can_be_asked_for_again() {
    let (session, _states) = session("我还没吃。");
    session.read();
    session.translate(&Fake::new(ReadingMode::Off, |_, _, on_event| {
        on_event(Event::Text(r#"{"translation": "I hav"#));
        Err(BackendError::Failed("model crashed".into()))
    }));
    let failed = session.state();
    assert_eq!((failed.status, failed.translation.as_str()), (Status::Failed("model crashed".into()), ""));
    session.translate(&translator(ReadingMode::Off));
    assert_eq!(session.state().translation, "hhhh。");
}

#[test]
fn a_long_lookup_asks_again_only_for_what_is_missing() {
    let (session, _states) = session(&long_text());
    session.read();
    session.translate(&Fake::new(ReadingMode::Off, by_passage(|key, text, _| (key < "p07").then(|| words(text)))));
    let partial = session.state();
    assert!(partial.is_partial() && partial.status == Status::Done);
    assert_eq!(partial.passages.iter().filter(|state| state.progress == PassageStatus::Done).count(), 6);
    assert_eq!(partial.translation.lines().count(), 6);

    let rest = Fake::new(ReadingMode::Off, by_passage(|_, text, _| Some(words(text))));
    session.translate(&rest);
    assert!(!session.state().is_partial());
    assert_eq!(session.state().translation.lines().count(), 8);
    assert!(!rest.prompts()[0].contains("[p01]"));
}

#[test]
fn a_long_lookup_is_read_in_context_afterwards() {
    let (session, _states) = session(&long_text().replace(SENTENCE, "书还他。今天下午我们一起去图书馆看书。"));
    session.read();
    let before = session.state().analysis.unwrap();
    let was_huan = before.words().filter(|word| word.pinyin() == "huán").count();
    assert!(was_huan > 4, "{was_huan}");
    let translates = by_passage(|_, text, _| Some(words(text)));
    session.translate(&Fake::new(ReadingMode::Choose, move |request, earlier, on_event| {
        let Some((_, choices)) = request.user.split_once("Words with more than one reading:\n") else {
            return translates(request, earlier, on_event);
        };
        // The second Backend request for readings fails: the first one's stay.
        if earlier > 1 {
            return Err(BackendError::Failed("gone".into()));
        }
        let keys = choices.lines().filter_map(|line| line.split_once(' '));
        let readings: HashMap<&str, &str> = keys.map(|(key, _)| (key, "hái")).collect();
        on_event(Event::Text(&json!({ "readings": readings }).to_string()));
        Ok(Ending::Finished)
    }));
    let state = session.state();
    assert_eq!(state.status, Status::Done);
    let analysis = state.analysis.unwrap();
    let corrected = |part: usize| analysis.segments[analysis.passages[part].range()].iter().any(|word| word.reading_corrected);
    assert_eq!((0..8).map(corrected).collect::<Vec<_>>(), [true, true, true, true, false, false, false, false]);
}

#[test]
fn long_english_is_read_as_its_chinese_comes_in() {
    let paragraph = "We went for a walk in the park together. ".repeat(6);
    let (session, states) = session(&[paragraph.as_str(); 3].join("\n\n"));
    session.read();
    assert!(!session.state().can_explain());
    session.translate(&Fake::new(ReadingMode::Off, |_, _, on_event| {
        for piece in [r#"{"chinese": {"p01": "我们走了。", "p02": "再"#, r#"见。", "p03": "你好。"}}"#] {
            on_event(Event::Text(piece));
            thread::sleep(Duration::from_millis(90));
        }
        Ok(Ending::Finished)
    }));
    let first = states.iter().find_map(|state| state.analysis).unwrap();
    assert_eq!(first.source, "我们走了。");
    let state = session.state();
    assert_eq!(state.translation, "我们走了。\n\n再见。\n\n你好。");
    assert_eq!(state.analysis.as_ref().unwrap().source, state.translation);
    assert!(state.can_explain());
}

#[test]
fn a_long_explanation_comes_a_part_at_a_time() {
    let text = "一二三四五六七八九十。二二三四五六七八九十。";
    for measures in [true, false] {
        let (session, _states) = session(text);
        session.read();
        let explains = Fake::new(ReadingMode::Off, |request, earlier, on_event| {
            on_event(Event::Text("About "));
            if earlier % 2 == 1 {
                return Err(BackendError::Failed("busy".into()));
            }
            on_event(Event::Text(asked_text(request)));
            Ok(Ending::Finished)
        });
        let explains = explains.limited(20, measures);
        let mut tries = 0;
        while !session.state().explanation.text.contains("Part 2") {
            session.explain(&explains);
            tries += 1;
            assert!(tries < 6);
        }
        let explained = session.state().explanation;
        let expected =
            "**Part 1 of 2**\n\nAbout 一二三四五六七八九十。\n\n---\n\n**Part 2 of 2**\n\nAbout 二二三四五六七八九十。";
        assert_eq!((explained.text.as_str(), explained.has_more(), explained.error), (expected, false, None));
    }
}

#[test]
fn nothing_changes_once_it_is_over() {
    let (session, states) = session("我还没吃。");
    session.read();
    let (started, has_started) = mpsc::channel();
    let (go_on, may_go_on) = mpsc::channel::<()>();
    let may_go_on = Mutex::new(may_go_on);
    let backend = Fake::new(ReadingMode::Off, move |_, _, on_event| {
        started.send(()).unwrap();
        may_go_on.lock().unwrap().recv().unwrap();
        on_event(Event::Text(r#"{"translation": "Late"}"#));
        Ok(Ending::Finished)
    });
    thread::scope(|scope| {
        scope.spawn(|| session.translate(&backend));
        has_started.recv_timeout(Duration::from_secs(10)).unwrap();
        session.cancel();
        while states.try_recv().is_ok() {}
        go_on.send(()).unwrap();
    });
    session.explain(&backend);
    assert!(states.try_recv().is_err());
    assert_eq!(session.state().translation, "");
    assert!(!has_han(&session.state().translation));
}
