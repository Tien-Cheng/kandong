//! What the Backends spoken to over HTTP share: requests, streamed replies and their limits.

use std::io::{self, BufRead, BufReader, Read};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::Value;
use ureq::http::Response;

use super::{Cancel, Error, Request};
use crate::settings::{BackendConfig, Task};

/// The most one event of a streamed reply, or the body of an error, may hold.
const MOST: u64 = 1 << 20;
/// How often a wait looks at whether the user has moved on.
const LOOK: Duration = Duration::from_millis(100);

/// Why a request failed, for a Backend that may try again another way.
#[derive(Debug)]
pub enum Failure {
    /// A sentence for the user.
    Unreachable(String),
    Http {
        status: u16,
        /// As the server sent it: not to be shown, in case it says the key back.
        body: String,
        /// A sentence for the user.
        message: String,
    },
    Other(Error),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::Other(error)
    }
}

impl From<Failure> for Error {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Unreachable(message) | Failure::Http { message, .. } => Self::Failed(message),
            Failure::Other(error) => error,
        }
    }
}

/// Redirects are never followed: a key, or text meant for this computer, could go with them.
pub fn agent(is_on_device: bool) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(10)))
        // A proxy would take text for this computer off it.
        .proxy(if is_on_device { None } else { ureq::Proxy::try_from_env() })
        .build()
        .into()
}

/// One server, and the key it may have.
#[derive(Clone)]
pub struct Client {
    agent: ureq::Agent,
    pub name: String,
    /// The Backend's `label`.
    label: String,
    /// Without a `/` at the end.
    pub url: String,
    pub key: String,
    headers: Vec<(&'static str, String)>,
    /// What to do when the server can't be reached.
    hint: &'static str,
}

impl Client {
    /// `headers` go with every request, the key's among them.
    pub fn new(config: &BackendConfig, url: &str, key: &str, headers: Vec<(&'static str, String)>, hint: &'static str) -> Self {
        Self {
            agent: agent(config.is_on_device()),
            name: config.name.clone(),
            label: label(config),
            url: url.to_owned(),
            key: key.to_owned(),
            headers,
            hint,
        }
    }

    pub fn get(&self, url: &str, timeout: Duration) -> Result<Value, Failure> {
        self.json(self.with_headers(self.agent.get(url), timeout).call())
    }

    pub fn post(&self, url: &str, body: &Value, timeout: Duration) -> Result<Value, Failure> {
        let post = self.with_headers(self.agent.post(url), timeout).header("Content-Type", "application/json");
        self.json(post.send(body.to_string()))
    }

    /// Posts `body` and gives `on_event` the data of each event in the reply, until it returns true
    /// (it has all it needs) or the reply ends.
    pub fn stream(
        &self,
        url: &str,
        body: &Value,
        limit: Limit,
        cancel: &Cancel,
        on_event: &mut dyn FnMut(&str) -> Result<bool, Error>,
    ) -> Result<(), Failure> {
        let (sender, events) = mpsc::sync_channel(64);
        let (client, url, body) = (self.clone(), url.to_owned(), body.to_string());
        // Read on a thread of its own, since a read can't be interrupted when the user moves on. It
        // ends with the next event after that, or at the time limit.
        std::thread::spawn(move || {
            let post = client
                .with_headers(client.agent.post(url), limit.left() + Duration::from_secs(1))
                .header("Content-Type", "application/json")
                .header("Accept", "text/event-stream")
                .header("Accept-Encoding", "identity");
            let response = match client.checked(post.send(body)) {
                Ok(response) => response,
                Err(failure) => {
                    _ = sender.send(Err(failure));
                    return;
                }
            };
            let mut reader = BufReader::new(response.into_body().into_reader());
            loop {
                let event = match next_event(&mut reader) {
                    Ok(Some(event)) => Ok(event),
                    Ok(None) => return,
                    Err(_) => {
                        Err(Error::Failed(format!("{} stopped partway through its answer. Try again.", client.name)).into())
                    }
                };
                let is_last = event.is_err();
                if sender.send(event).is_err() || is_last {
                    return;
                }
            }
        });
        loop {
            cancel.check()?;
            if limit.left().is_zero() {
                return Err(Error::Failed(format!(
                    "{} didn't finish within {} seconds. If it thinks before answering, turn thinking down in the AI section, or try a smaller model.",
                    self.label, limit.seconds
                ))
                .into());
            }
            match events.recv_timeout(limit.left().min(LOOK)) {
                Ok(event) => {
                    if on_event(&event?)? {
                        return Ok(());
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }
    }

    /// What a failed answer means. `request` is the server's name for the request, if it gave one.
    pub fn failure(&self, status: u16, body: &str, request: Option<&str>) -> Failure {
        if is_context_overflow(status, body) {
            return Error::ContextTooLong.into();
        }
        let said = serde_json::from_str(body).ok().and_then(|json| error_message(&json)).unwrap_or_else(|| body.to_owned());
        let mut said: String = self.redacted(said.trim()).chars().take(300).collect();
        if let Some(request) = request {
            said += &format!(" Request: {request}.");
        }
        let name = &self.name;
        let message = match status {
            401 if self.key.is_empty() => format!("{name} needs an API key. Add one in the AI section. It said: {said}"),
            401 => format!("{name} rejected the API key. Check it in the AI section. It said: {said}"),
            429 => format!("{name} is busy or over its limit. Wait a little, then try again. It said: {said}"),
            _ => format!("{name} returned HTTP {status}: {said}"),
        };
        Failure::Http { status, body: body.to_owned(), message }
    }

    /// A server may say a key back in an error.
    pub fn redacted(&self, text: &str) -> String {
        if self.key.is_empty() { text.to_owned() } else { text.replace(&self.key, "[redacted]") }
    }

    fn with_headers<B>(&self, request: ureq::RequestBuilder<B>, timeout: Duration) -> ureq::RequestBuilder<B> {
        let request = self.headers.iter().fold(request, |request, (name, value)| request.header(*name, value));
        request.config().timeout_global(Some(timeout)).build()
    }

    fn checked(&self, result: Result<Response<ureq::Body>, ureq::Error>) -> Result<Response<ureq::Body>, Failure> {
        let response = match result {
            Ok(response) => response,
            Err(_) if !self.key.bytes().all(|b| b.is_ascii_graphic()) => {
                let message =
                    format!("{}'s API key has characters a key can't have. Enter it again in the AI section.", self.name);
                return Err(Error::Failed(message).into());
            }
            Err(_) => return Err(Failure::Unreachable(format!("{} isn't reachable at {}. {}", self.name, self.url, self.hint))),
        };
        let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        if let Some(to) = header("location").filter(|_| status.is_redirection()) {
            let to: String = self.redacted(&to).chars().take(200).collect();
            let message = format!(
                "{} has moved from {} to {to}. If you trust it, change the address in the AI section.",
                self.name, self.url
            );
            return Err(Error::Failed(message).into());
        }
        let request = header("request-id").or_else(|| header("x-request-id"));
        let mut body = vec![];
        _ = response.into_body().into_reader().take(MOST).read_to_end(&mut body);
        Err(self.failure(status.as_u16(), &String::from_utf8_lossy(&body), request.as_deref()))
    }

    fn json(&self, result: Result<Response<ureq::Body>, ureq::Error>) -> Result<Value, Failure> {
        let text = self.checked(result)?.body_mut().read_to_string().unwrap_or_default();
        serde_json::from_str(&text).map_err(|_| Error::BadReply(format!("{} sent something that isn't JSON.", self.name)).into())
    }
}

/// The data of the next server-sent event; `None` at the end.
fn next_event(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut data: Option<String> = None;
    loop {
        let mut line = vec![];
        let most = MOST - data.as_ref().map_or(0, |d| d.len() as u64).min(MOST);
        let read = reader.by_ref().take(most).read_until(b'\n', &mut line)?;
        if read as u64 == most {
            return Err(io::Error::other("an event is too long"));
        }
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() && (read == 0 || data.is_some()) {
            return Ok(data);
        }
        if let Some(more) = line.strip_prefix("data:") {
            let more = more.strip_prefix(' ').unwrap_or(more);
            data = Some(data.map_or_else(|| more.to_owned(), |data| data + "\n" + more));
        }
    }
}

/// How long a request may take in all. Thinking models can reason for minutes and a stuck one never
/// stops, so this is a hard limit, with more time for longer texts.
#[derive(Clone, Copy)]
pub struct Limit {
    end: Instant,
    seconds: u64,
}

impl Limit {
    pub fn new(seconds: u64) -> Self {
        Self { end: Instant::now() + Duration::from_secs(seconds), seconds }
    }

    pub fn of(request: &Request) -> Self {
        let base = if request.task == Task::Explain { 180 } else { 90 };
        Self::new(base + request.expected_length as u64 / 20)
    }

    fn left(&self) -> Duration {
        self.end.saturating_duration_since(Instant::now())
    }
}

/// Runs `work` on a thread of its own, and leaves it behind if the user moves on.
pub fn cancellable<T: Send + 'static>(cancel: &Cancel, work: impl FnOnce() -> T + Send + 'static) -> Result<T, Error> {
    let worker = std::thread::spawn(work);
    while !worker.is_finished() {
        cancel.check()?;
        std::thread::sleep(LOOK);
    }
    cancel.check()?;
    worker.join().map_err(|_| Error::Failed("Something went wrong in Kandong. Try again.".into()))
}

/// For the panel's badge.
pub fn label(config: &BackendConfig) -> String {
    if config.model.is_empty() { config.name.clone() } else { format!("{} · {}", config.name, config.model) }
}

/// The message of an `error`, which servers send as an object or as text.
pub fn error_message(json: &Value) -> Option<String> {
    let error = json.get("error").filter(|e| !e.is_null())?;
    Some(error["message"].as_str().or(error.as_str()).map_or_else(|| error.to_string(), str::to_owned))
}

/// Servers word this differently: OpenAI "maximum context length" or `context_length_exceeded`,
/// llama.cpp "exceeds the available context size", LM Studio "context length of only N tokens".
pub fn is_context_overflow(status: u16, body: &str) -> bool {
    let text = body.to_lowercase();
    [400, 413, 422, 500].contains(&status)
        && [
            "maximum context length",
            "context_length_exceeded",
            "exceeds the available context",
            "context length of only",
            "exceeds the context window",
            "too many tokens",
            "prompt is too long",
        ]
        .iter()
        .any(|words| text.contains(words))
}

pub fn stuck(who: &str) -> Error {
    Error::Failed(format!("{who} got stuck repeating itself. Try again, or pick another model in the AI section."))
}

pub fn cut_off(who: &str) -> Error {
    Error::Failed(format!(
        "{who} stopped before finishing: the reply ran far longer than expected or filled the model's context. Try again, or try a shorter text."
    ))
}

/// Text as it arrives from a model, watched for a loop.
#[derive(Default)]
pub struct Growing {
    pub text: String,
    checked: usize,
}

impl Growing {
    /// Adds `piece`, and says whether the model is stuck. Repeats in `source` may be copied; without a
    /// source, as for an image, anything may repeat.
    pub fn push(&mut self, piece: &str, source: Option<&str>) -> bool {
        self.text += piece;
        let is_due = self.text.len() - self.checked >= 64;
        if is_due {
            self.checked = self.text.len();
        }
        is_due && source.is_some_and(|source| is_repeating(&self.text, source))
    }
}

/// Whether `text` ends in a loop: one stretch of up to 120 characters at least three times over, for
/// at least 240. Repeats without words (a table's `| --- |` row, spaces) don't count, nor does one
/// that is in the `source` too.
pub fn is_repeating(text: &str, source: &str) -> bool {
    const LONGEST: usize = 120;
    const SPAN: usize = 240;
    let tail: Vec<char> = text.chars().rev().take(LONGEST * 3).collect();
    let period = (1..=LONGEST).find(|period| {
        let span = SPAN.max(period * 3);
        span <= tail.len() && tail[*period..span] == tail[..span - period]
    });
    period.is_some_and(|period| {
        let unit: String = tail[..period].iter().rev().collect();
        unit.contains(char::is_alphabetic) && !source.contains(&unit.repeat(3))
    })
}

/// Thinking levels from least to most. "on" is a model's own thinking when it can only be switched on
/// or off.
const LEVELS: [&str; 8] = ["off", "minimal", "low", "medium", "high", "xhigh", "max", "on"];

/// The level to use when a model only offers `allowed`: the wanted one, else the most thinking it
/// offers below it, else its least. "" keeps the model's default.
pub fn resolve_thinking<'a>(wanted: &'a str, allowed: &[&'a str]) -> &'a str {
    if wanted.is_empty() || allowed.contains(&wanted) {
        return wanted;
    }
    let rank = |level: &str| LEVELS.iter().position(|l| *l == level).unwrap_or(LEVELS.len());
    let below = allowed.iter().filter(|l| rank(l) <= rank(wanted)).max_by_key(|l| rank(l));
    below.or_else(|| allowed.iter().min_by_key(|l| rank(l))).copied().unwrap_or(wanted)
}

/// A server on 127.0.0.1 for tests.
#[cfg(test)]
pub mod stand_in {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Debug)]
    pub struct Sent {
        pub path: String,
        /// The request line and headers, in lower case.
        pub head: String,
        pub body: Value,
    }

    pub struct Answer {
        status: u16,
        header: String,
        body: String,
        /// Leaves the connection open and silent after the body.
        hangs: bool,
    }

    impl Answer {
        pub fn new(status: u16, body: impl ToString) -> Self {
            Self { status, header: String::new(), body: body.to_string(), hangs: false }
        }

        pub fn header(self, header: &str) -> Self {
            Self { header: format!("{header}\r\n"), ..self }
        }

        pub fn hanging(self) -> Self {
            Self { hangs: true, ..self }
        }
    }

    pub struct Server {
        pub url: String,
        pub log: Arc<Mutex<Vec<Sent>>>,
    }

    impl Server {
        pub fn new(answer: impl Fn(&Sent) -> Answer + Send + Sync + 'static) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let log: Arc<Mutex<Vec<Sent>>> = Arc::default();
            let (kept, answer) = (log.clone(), Arc::new(answer));
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let (mut stream, kept, answer) = (stream.unwrap(), kept.clone(), answer.clone());
                    std::thread::spawn(move || {
                        let mut reader = BufReader::new(stream.try_clone().unwrap());
                        let mut head = String::new();
                        while !head.ends_with("\r\n\r\n") {
                            if reader.read_line(&mut head).unwrap_or(0) == 0 {
                                return;
                            }
                        }
                        let path = head.split(' ').nth(1).unwrap().to_owned();
                        let head = head.to_lowercase();
                        let length = head.split("content-length: ").nth(1).and_then(|l| l.lines().next()?.parse().ok());
                        let mut body = vec![0; length.unwrap_or(0)];
                        reader.read_exact(&mut body).unwrap();
                        let sent = Sent { path, head, body: serde_json::from_slice(&body).unwrap_or_default() };
                        kept.lock().unwrap().push(sent.clone());
                        let Answer { status, header, body, hangs } = answer(&sent);
                        _ = write!(stream, "HTTP/1.1 {status} X\r\n{header}Connection: close\r\n\r\n{body}");
                        if hangs {
                            std::thread::sleep(Duration::from_secs(20));
                        }
                    });
                }
            });
            Self { url, log }
        }

        pub fn sent(&self, path: &str) -> Vec<Sent> {
            self.log.lock().unwrap().iter().filter(|s| s.path == path).cloned().collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_events() {
        let mut stream: &[u8] = ": ping\n\nevent: a\r\ndata: {\"a\":\r\ndata: 1}\r\n\r\ndata:你好\n\n\ndata: last".as_bytes();
        let events: Vec<String> = std::iter::from_fn(|| next_event(&mut stream).unwrap()).collect();
        assert_eq!(events, ["{\"a\":\n1}", "你好", "last"]);
        let long = format!("data: {}\n\n", "x".repeat(MOST as usize));
        assert!(next_event(&mut long.as_bytes()).is_err());
    }

    #[test]
    fn spots_loops() {
        let stuck = |text: &str| is_repeating(text, "");
        assert!(stuck(&"我们一起去吧，".repeat(60)));
        assert!(stuck(&format!("Sure. {}", "Wait, let me check the reading again. ".repeat(10))));
        assert!(!stuck(&"哈".repeat(30)), "a short burst of laughter is fine");
        assert!(!stuck(&format!("| a | b |\n|{}", " --- |".repeat(64))), "a table's separator row isn't a loop");
        let words: Vec<String> = (0..200).map(|n| format!("word {n}")).collect();
        assert!(!stuck(&words.join(" ")));
        let laughter = "哈".repeat(260);
        assert!(stuck(&laughter));
        assert!(!is_repeating(&laughter, &format!("他笑了：{laughter}")), "the source's own repeats aren't a loop");
    }

    #[test]
    fn fits_thinking_to_the_model() {
        assert_eq!(resolve_thinking("low", &["off", "on"]), "off");
        assert_eq!(resolve_thinking("high", &["on", "xhigh", "off", "medium", "low"]), "medium");
        assert_eq!(resolve_thinking("off", &["high", "low"]), "low", "a model that always thinks gets its least");
        assert_eq!(resolve_thinking("", &["off", "on"]), "");
        assert_eq!(resolve_thinking("medium", &[]), "medium");
    }

    #[test]
    fn gives_longer_texts_longer() {
        let seconds = |task, expected_length| Limit::of(&Request { task, expected_length, ..Request::default() }).seconds;
        assert_eq!((seconds(Task::Explain, 2000), seconds(Task::Translate, 2000)), (280, 190));
    }

    #[test]
    fn recognises_overflows() {
        for message in [
            "This model's maximum context length is 8192 tokens.",
            r#"{"error":{"code":"context_length_exceeded"}}"#,
            "the request exceeds the available context size, try increasing it",
            "the model is loaded with context length of only 4096 tokens",
        ] {
            assert!(is_context_overflow(400, message), "{message}");
        }
        assert!(!is_context_overflow(400, "Invalid value for n_ctx: must be positive"));
        assert!(!is_context_overflow(401, "maximum context length"));
    }
}
