//! A ChatGPT plan, signed in to through the browser (ADR 0008) and asked through OpenAI's Responses API.

mod session;
#[cfg(test)]
mod stand;

use std::io::{BufRead, BufReader, Read};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{Value, json};

use super::{Backend, Cancel, Error, Fix, Model, Progress, Reply, Request, Status, limits};
use crate::settings::{BackendConfig, Kind, ReadingMode, Task, Vision};
use session::{Fault, Pass, Session, with_http};

const USAGE: &str = "https://chatgpt.com/settings/usage";

pub struct ChatGpt {
    config: BackendConfig,
    account: Option<String>,
    session: Arc<Session>,
    /// For tests.
    limit: Option<Duration>,
}

impl ChatGpt {
    pub fn new(config: &BackendConfig) -> Self {
        Self::with(config, Session::shared())
    }

    fn with(config: &BackendConfig, session: Arc<Session>) -> Self {
        let account = match &config.kind {
            Kind::ChatGpt { account } => account.clone(),
            _ => None,
        };
        Self { config: config.clone(), account, session, limit: None }
    }

    /// The account's models, in OpenAI's order.
    fn catalog(&self, pass: &Pass, cancel: &Cancel) -> Result<Vec<Model>, Error> {
        let url = format!("{}/v1/models", self.session.api);
        let response = with_http(Duration::from_secs(10), &[cancel, &pass.ended], |http| {
            let mut response = http.get(url).header("Authorization", format!("Bearer {}", pass.token)).call()?;
            let request_id = request_id(&response);
            Ok::<_, ureq::Error>((response.status().as_u16(), request_id, response.body_mut().read_to_vec()?))
        });
        cancel.check()?;
        if pass.ended.is_cancelled() {
            return Err(Fault::SignedOut.into());
        }
        let (status, request_id, body) = response.map_err(|e| unreachable(&e))?;
        if !(200..300).contains(&status) {
            return Err(self.refused(pass, status, &request_id, &body));
        }
        let catalog: Value = serde_json::from_slice(&body).unwrap_or_default();
        let listed = catalog["models"].as_array().ok_or_else(|| Error::BadReply("ChatGPT did not return its models.".into()))?;
        let model = |model: &Value| {
            let id = model["slug"].as_str().filter(|id| !id.is_empty() && model["visibility"] == "list")?;
            // Whether it reads images is never guessed from its name.
            let can = || Some(model["input_modalities"].as_array()?.iter().any(|kind| kind == "image"));
            let reads_images = model["supports_images"].as_bool().or(model["capabilities"]["vision"].as_bool()).or_else(can);
            let name = model["display_name"].as_str().unwrap_or(id).to_owned();
            Some(Model { id: id.into(), name, reads_images, thinking_levels: vec![] })
        };
        let models: Vec<Model> = listed.iter().filter_map(model).collect();
        self.session.keep_catalog(pass, &models);
        Ok(models)
    }

    /// The model to ask: never another one than the user chose.
    fn model(&self, models: &[Model]) -> Result<Model, Error> {
        let chosen = &self.config.model;
        let found = if chosen.is_empty() { models.first() } else { models.iter().find(|model| model.id == *chosen) };
        let hint = match chosen.as_str() {
            "" => "Your account currently offers none. Check your ChatGPT plan.",
            _ => "Choose one that this ChatGPT account offers in the AI section.",
        };
        found.cloned().ok_or_else(|| Error::Failed(format!("ChatGPT has no model available. {hint}")))
    }

    /// The model, from the list as it was a short while ago.
    fn recent_model(&self, pass: &Pass, cancel: &Cancel) -> Result<Model, Error> {
        match self.session.catalog(&pass.account) {
            Some(models) => self.model(&models),
            None => self.model(&self.catalog(pass, cancel)?),
        }
    }

    fn body(&self, request: &Request, model: &str) -> Value {
        let mut content = vec![json!({"type": "input_text", "text": request.user})];
        if let Some(image) = &request.image {
            let data = base64::engine::general_purpose::STANDARD.encode(image);
            content.push(json!({"type": "input_image", "image_url": format!("data:image/png;base64,{data}")}));
        }
        // The plan takes only these fields: no sampling settings or length limits.
        let mut body = json!({
            "model": model,
            "instructions": request.system,
            "input": [{"role": "user", "content": content}],
            "store": false,
            "stream": true,
        });
        if let Some(schema) = &request.schema {
            body["text"] = json!({"format": {"type": "json_schema", "name": "result", "strict": true, "schema": schema}});
        }
        match self.config.thinking().of(request.task) {
            "" | "on" => {}
            "off" => body["reasoning"] = json!({"effort": "none"}),
            level => body["reasoning"] = json!({"effort": level}),
        }
        body
    }

    /// What an HTTP error says, without the token if it repeats that.
    fn refused(&self, pass: &Pass, status: u16, request_id: &str, body: &[u8]) -> Error {
        let text = String::from_utf8_lossy(body).replace(&pass.token, "[redacted]");
        if [400, 413, 422, 500].contains(&status) && is_too_long(&text) {
            return Error::ContextTooLong;
        }
        let json: Value = serde_json::from_str(&text).unwrap_or_default();
        let error = if json["error"].is_null() { &json } else { &json["error"] };
        match self.known_problem(pass, error, request_id) {
            Some(problem) => problem,
            None => {
                let text: String = text.chars().take(300).collect();
                Error::Failed(format!("ChatGPT returned HTTP {status}: {text}{}", request_id.replace(&pass.token, "")))
            }
        }
    }

    /// The plan ran out, or can't be used now. Remembers the first.
    fn known_problem(&self, pass: &Pass, error: &Value, request_id: &str) -> Option<Error> {
        let code = error["code"].as_str()?;
        let is_used_up = code == "subscription_sharing_usage_limit_exceeded";
        if !is_used_up && !["subscription_sharing_usage_unavailable", "subscription_sharing_user_unavailable"].contains(&code) {
            return None;
        }
        let message = describe(pass, error, request_id);
        if is_used_up {
            self.session.keep_usage_limit(pass, &message);
        }
        Some(Error::Failed(message))
    }

    /// Reads the reply as it comes. Only `response.completed` ends one that is whole.
    fn read(
        &self,
        pass: &Pass,
        request: &Request,
        request_id: &str,
        stream: &mut impl BufRead,
        on_progress: &mut dyn FnMut(Progress),
    ) -> Result<String, Error> {
        let name = self.label();
        let (mut reply, mut checked, mut thoughts, mut has_thought) = (String::new(), 0, String::new(), false);
        let problem = |error: &Value| {
            self.known_problem(pass, error, request_id).unwrap_or_else(|| Error::Failed(describe(pass, error, request_id)))
        };
        while let Some((kind, data)) = next_event(stream)? {
            if data == "[DONE]" {
                break;
            }
            let event: Value =
                serde_json::from_str(&data).map_err(|_| Error::BadReply("ChatGPT sent something that isn't an event.".into()))?;
            match event["type"].as_str().unwrap_or(&kind) {
                "response.output_text.delta" => {
                    reply += event["delta"].as_str().ok_or_else(|| Error::BadReply("ChatGPT sent an empty event.".into()))?;
                    // Reading an image copies whatever it shows, repeats and all.
                    if request.image.is_none() && reply.len() - checked >= 64 {
                        checked = reply.len();
                        if limits::is_repeating(&reply, &request.user) {
                            return Err(limits::repeating(&name));
                        }
                    }
                    on_progress(Progress::Text(&reply));
                }
                "response.reasoning_text.delta" | "response.reasoning_summary_text.delta" => {
                    if !has_thought {
                        has_thought = true;
                        on_progress(Progress::Thinking);
                    }
                    thoughts += event["delta"].as_str().unwrap_or_default();
                    if limits::is_repeating(&thoughts, &request.user) {
                        return Err(limits::repeating(&name));
                    }
                }
                "response.refusal.delta" | "response.refusal.done" => return Err(limits::refused(&name)),
                "response.failed" | "error" => {
                    let places = [&event["response"]["error"], &event["error"], &event];
                    return Err(problem(places.into_iter().find(|error| !error.is_null()).unwrap_or(&event)));
                }
                "response.incomplete" => break,
                "response.completed" => {
                    let result = &event["response"];
                    if !result["error"].is_null() {
                        return Err(problem(&result["error"]));
                    }
                    if result["status"].as_str().is_some_and(|status| status != "completed") {
                        break;
                    }
                    let items = |value: &Value| value.as_array().cloned().unwrap_or_default();
                    let is_refusal = |part: &Value| part["type"] == "refusal";
                    if items(&result["output"]).iter().any(|item| items(&item["content"]).iter().any(is_refusal)) {
                        return Err(limits::refused(&name));
                    }
                    if reply.is_empty() {
                        return Err(Error::BadReply("ChatGPT finished without an answer.".into()));
                    }
                    return Ok(reply);
                }
                _ => {}
            }
        }
        Err(limits::cut_off(&name))
    }
}

fn request_id(response: &ureq::http::Response<ureq::Body>) -> String {
    let id = response.headers().get("x-request-id").and_then(|id| id.to_str().ok());
    id.map_or(String::new(), |id| format!(" Request: {id}."))
}

/// An error of OpenAI's, without the token if it repeats that.
fn describe(pass: &Pass, error: &Value, request_id: &str) -> String {
    let message = error["message"].as_str().or(error["detail"].as_str()).or(error.as_str());
    let mut text = message.unwrap_or("ChatGPT could not complete this request.").to_owned();
    if let Some(code) = error["code"].as_str() {
        text += &format!(" ({code})");
    }
    if let Some(field) = error["param"].as_str() {
        text += &format!(" Parameter: {field}.");
    }
    (text + request_id).replace(&pass.token, "[redacted]")
}

fn is_too_long(body: &str) -> bool {
    const SIGNS: [&str; 7] = [
        "maximum context length",
        "context_length_exceeded",
        "exceeds the available context",
        "context length of only",
        "exceeds the context window",
        "too many tokens",
        "prompt is too long",
    ];
    let body = body.to_lowercase();
    SIGNS.iter().any(|sign| body.contains(sign))
}

fn unreachable(error: &ureq::Error) -> Error {
    Error::Failed(format!("ChatGPT could not be reached: {error}"))
}

/// The next server-sent event's type and data; `None` at the end of the stream, which also drops an
/// event that was cut short.
fn next_event(stream: &mut impl BufRead) -> Result<Option<(String, String)>, Error> {
    const LARGEST: usize = 1 << 20;
    let (mut kind, mut data, mut line) = (String::new(), String::new(), vec![]);
    loop {
        line.clear();
        let read = stream.take(LARGEST as u64).read_until(b'\n', &mut line);
        if read.map_err(|e| Error::Failed(format!("ChatGPT stopped before finishing: {e}")))? == 0 {
            return Ok(None);
        }
        if line.len() + data.len() >= LARGEST {
            return Err(Error::BadReply("ChatGPT sent an event that is too long.".into()));
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches(['\n', '\r']);
        if text.is_empty() {
            if data.pop().is_some() {
                return Ok(Some((kind, data)));
            }
            kind.clear();
            continue;
        }
        let Some((field, value)) = text.split_once(':') else { continue };
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "data" => data.extend([value, "\n"]),
            "event" => kind = value.into(),
            _ => {}
        }
    }
}

impl Backend for ChatGpt {
    fn label(&self) -> String {
        if self.config.model.is_empty() { "ChatGPT".into() } else { format!("ChatGPT · {}", self.config.model) }
    }

    fn reading_mode(&self) -> ReadingMode {
        self.config.reading_mode()
    }

    fn supports_images(&self) -> bool {
        let cancel = Cancel::default();
        match self.config.vision {
            Vision::Yes => true,
            Vision::No => false,
            Vision::Auto => self
                .session
                .pass(self.account.as_deref(), &cancel)
                .is_ok_and(|pass| self.recent_model(&pass, &cancel).is_ok_and(|model| model.reads_images == Some(true))),
        }
    }

    fn status(&self) -> Status {
        let cancel = Cancel::default();
        let usage = || Some(Fix::OpenUrl { url: USAGE.into(), label: "Manage usage".into() });
        let pass = match self.session.pass(self.account.as_deref(), &cancel) {
            Ok(pass) => pass,
            Err(Fault::SignedOut) => {
                return Status::NeedsSetup("Continue with ChatGPT to connect your plan.".into(), Some(Fix::ConnectChatGpt));
            }
            Err(Fault::NoPlan) => {
                return Status::NeedsSetup("Enable ChatGPT plan usage to translate.".into(), Some(Fix::ConnectChatGpt));
            }
            Err(Fault::Other(error)) => return Status::Unavailable(error.to_string()),
        };
        if let Some(message) = self.session.usage_limit(&pass.account) {
            return Status::NeedsSetup(message, usage());
        }
        match self.catalog(&pass, &cancel).and_then(|models| self.model(&models)) {
            Ok(model) => Status::Ready(format!("Using ChatGPT plan · {}", model.name)),
            Err(error) => match self.session.usage_limit(&pass.account) {
                Some(message) => Status::NeedsSetup(message, usage()),
                None => Status::Unavailable(error.to_string()),
            },
        }
    }

    fn models(&self) -> Result<Vec<Model>, Error> {
        let cancel = Cancel::default();
        self.catalog(&self.session.pass(self.account.as_deref(), &cancel)?, &cancel)
    }

    fn ask(&self, request: &Request, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> Result<Reply, Error> {
        cancel.check()?;
        let limit = self.limit.unwrap_or_else(|| limits::deadline(request));
        let start = Instant::now();
        let pass = self.session.pass(self.account.as_deref(), cancel)?;
        if let Some(message) = self.session.usage_limit(&pass.account) {
            return Err(Error::Failed(message));
        }
        let model = self.recent_model(&pass, cancel)?;
        let url = format!("{}/v1/responses", self.session.api);
        let body = self.body(request, &model.id).to_string();
        let left = limit.saturating_sub(start.elapsed()).max(Duration::from_millis(1));
        let result = with_http(left, &[cancel, &pass.ended], |http| {
            let post = http.post(url).header("Content-Type", "application/json").header("Accept", "text/event-stream");
            let post = post.header("Authorization", format!("Bearer {}", pass.token));
            let mut response = post.send(body).map_err(|e| unreachable(&e))?;
            let (status, id) = (response.status(), request_id(&response));
            let mut stream = BufReader::new(response.body_mut().as_reader());
            if !status.is_success() {
                let mut body = vec![];
                _ = stream.take(65_536).read_to_end(&mut body);
                return Err(self.refused(&pass, status.as_u16(), &id, &body));
            }
            self.read(&pass, request, &id, &mut stream, &mut |progress| {
                // What came just before is no longer wanted either.
                if !cancel.is_cancelled() && !pass.ended.is_cancelled() {
                    on_progress(progress);
                }
            })
        });
        cancel.check()?;
        if pass.ended.is_cancelled() {
            return Err(Fault::SignedOut.into());
        }
        match result {
            Ok(text) => Ok(Reply { text, is_complete: true }),
            Err(_) if start.elapsed() >= limit => Err(limits::timed_out(&self.label(), limit)),
            Err(error) => Err(error),
        }
    }

    fn identity(&self, task: Task) -> Option<String> {
        let mut model = self.config.model.clone();
        if model.is_empty() {
            let cancel = Cancel::default();
            model = self.recent_model(&self.session.pass(self.account.as_deref(), &cancel).ok()?, &cancel).ok()?.id;
        }
        Some(format!("chatgpt\u{1F}{model}\u{1F}{}", self.config.thinking().of(task)))
    }
}

/// A saved sign-in. Two can have the same email.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    /// What to show, e.g. the email.
    pub label: String,
}

impl From<session::Registration> for Account {
    fn from(who: session::Registration) -> Self {
        Self { id: who.client_id, label: who.label }
    }
}

/// In the order they were added. One that OpenAI has signed out stays, to sign in to again.
pub fn accounts() -> Vec<Account> {
    Session::shared().accounts().unwrap_or_default().into_iter().map(Account::from).collect()
}

/// Signs in through the browser, which `open_browser` opens. Blocks until the user is done, or
/// `cancel` is set. `account` signs in to a saved one again; one that isn't there any more is new.
/// It succeeds without permission to use the plan too: `status` then says so.
pub fn sign_in(account: Option<&str>, cancel: &Cancel, open_browser: &dyn Fn(&str)) -> Result<Account, Error> {
    Session::shared().sign_in(account, cancel, open_browser).map(Account::from)
}

/// Forgets an account. An error means that something of it is left, and says what: it isn't used here
/// any more either way.
pub fn sign_out(account: &str) -> Result<(), Error> {
    Session::shared().sign_out(account)
}

/// To call before quitting: waits for a token being renewed, as the old one may no longer work.
pub fn finish() {
    Session::finish();
}

#[cfg(test)]
mod tests {
    use super::stand::{ID, NOW, Stand};
    use super::*;
    use crate::settings::Thinking;
    use std::thread;

    fn event(kind: &str, mut fields: Value) -> String {
        fields["type"] = kind.into();
        format!("event: {kind}\ndata: {fields}\n\n")
    }

    fn success(text: &str) -> String {
        event("response.output_text.delta", json!({"delta": text}))
            + &event("response.completed", json!({"response": {"status": "completed"}}))
    }

    /// Signed in, with a server that replies with this.
    fn stand(reply: &str) -> (Stand, ChatGpt) {
        let stand = Stand::new();
        stand.save(ID, json!({}));
        stand.script.lock().unwrap().reply = Some(reply.into());
        let backend = ChatGpt::with(&BackendConfig::chatgpt(), stand.session());
        (stand, backend)
    }

    fn request() -> Request {
        Request { system: "Translate".into(), user: "你好".into(), ..Request::new("", "") }
    }

    fn ask(backend: &ChatGpt) -> Result<String, Error> {
        backend.ask(&request(), &Cancel::default(), &mut |_| {}).map(|reply| reply.text)
    }

    fn asked(stand: &Stand) -> usize {
        stand.forms("/responses").len()
    }

    #[test]
    fn needs_an_account_with_the_plan() {
        let (stand, _) = stand(&success("Hello"));
        let fix = |backend: ChatGpt| match backend.status() {
            Status::NeedsSetup(message, Some(Fix::ConnectChatGpt)) => message,
            status => panic!("{status:?}"),
        };
        let with = |account: &str| {
            let mut config = BackendConfig::chatgpt();
            config.kind = Kind::ChatGpt { account: Some(account.into()) };
            ChatGpt::with(&config, stand.session())
        };
        stand.save("no-plan", json!({"scopes": ["openid"]}));
        assert!(fix(with("another")).contains("connect your plan"));
        assert!(fix(with("no-plan")).contains("Enable ChatGPT plan usage"));
        assert!(ask(&with("no-plan")).is_err() && ask(&with("another")).is_err());
        assert!(stand.script.lock().unwrap().calls.is_empty());
        assert!(with(ID).status().is_ready());
    }

    #[test]
    fn asks_as_the_plan_needs() {
        let (stand, mut backend) = stand(&success("{\"translation\":\"Hello\"}"));
        let models = backend.models().unwrap();
        assert_eq!(
            models.iter().map(|m| (m.id.as_str(), m.name.as_str())).collect::<Vec<_>>(),
            [("first", "First model"), ("second", "second")]
        );
        assert_eq!(backend.status(), Status::Ready("Using ChatGPT plan · First model".into()));
        assert!(backend.supports_images());
        backend.config.thinking = Some(Thinking::new("off", "high"));
        assert_eq!(backend.identity(Task::Translate).unwrap(), "chatgpt\u{1F}first\u{1F}off");
        let schema = json!({"type": "object"});
        let request = Request { image: Some(vec![1, 2, 3]), schema: Some(schema.clone()), ..request() };
        backend.ask(&request, &Cancel::default(), &mut |_| {}).unwrap();
        {
            let script = stand.script.lock().unwrap();
            let call = script.calls.last().unwrap();
            assert_eq!(call.authorization, "Bearer prior-access");
            let content = json!([
                {"type": "input_text", "text": "你好"}, {"type": "input_image", "image_url": "data:image/png;base64,AQID"},
            ]);
            // Exactly these fields: the plan refuses others.
            assert_eq!(
                call.json,
                json!({
                    "model": "first", "instructions": "Translate", "input": [{"role": "user", "content": content}],
                    "store": false, "stream": true, "reasoning": {"effort": "none"},
                    "text": {"format": {"type": "json_schema", "name": "result", "strict": true, "schema": schema}},
                })
            );
        }
        backend.config.thinking = None;
        assert_eq!(backend.body(&request, "first")["reasoning"], Value::Null);

        backend.config.model = "second".into();
        assert!(!backend.supports_images());
        backend.config.vision = Vision::Yes;
        assert!(backend.supports_images());
        // Another account's model isn't swapped for one of this account's.
        backend.config.model = "elsewhere".into();
        assert!(ask(&backend).unwrap_err().to_string().contains("no model available"));
        assert!(!backend.status().is_ready());
        assert_eq!(asked(&stand), 1);
    }

    #[test]
    fn reads_streams() {
        let thought = event("response.reasoning_summary_text.delta", json!({"delta": "Hm"}));
        let text = ": keepalive\r\nevent: response.output_text.delta\r\ndata: {\"type\":\"response.output_text.delta\",\r\ndata: \"delta\":\"你好 🌞\"}\r\n\r\n";
        let (_stand, backend) = stand(&[&thought, &thought, text, &success("!")].concat());
        let (mut seen, mut thoughts) = (vec![], 0);
        let reply = backend.ask(&request(), &Cancel::default(), &mut |progress| match progress {
            Progress::Thinking => thoughts += 1,
            Progress::Text(text) => seen.push(text.to_owned()),
        });
        assert_eq!(reply, Ok(Reply { text: "你好 🌞!".into(), is_complete: true }));
        assert_eq!((seen, thoughts), (vec!["你好 🌞".to_owned(), "你好 🌞!".into()], 1));
    }

    #[test]
    fn a_reply_must_be_whole() {
        let part = event("response.output_text.delta", json!({"delta": "part"}));
        let refusal = json!({"response": {"status": "completed", "output": [{"content": [{"type": "refusal"}]}]}});
        for (stream, error) in [
            (part.clone(), limits::cut_off("ChatGPT")),
            (format!("{part}data: [DONE]\n\n"), limits::cut_off("ChatGPT")),
            (part.clone() + &event("response.incomplete", json!({})), limits::cut_off("ChatGPT")),
            (part.clone() + &event("response.refusal.delta", json!({})), limits::refused("ChatGPT")),
            (part + &event("response.completed", refusal), limits::refused("ChatGPT")),
            (success(&"Oops. ".repeat(100)), limits::repeating("ChatGPT")),
            (event("error", json!({"message": "No", "code": "bad"})), Error::Failed("No (bad) Request: request-test.".into())),
            ("data: {bad}\n\n".into(), Error::BadReply("ChatGPT sent something that isn't an event.".into())),
            (success(""), Error::BadReply("ChatGPT finished without an answer.".into())),
        ] {
            let (_stand, backend) = stand(&stream);
            assert_eq!(ask(&backend).unwrap_err(), error, "{stream}");
        }
    }

    #[test]
    fn explains_refusals_without_the_token() {
        let (stand, backend) = stand(r#"{"detail": "Restricted for prior-access"}"#);
        stand.script.lock().unwrap().reply_status = 403;
        let message = ask(&backend).unwrap_err().to_string();
        assert!(message.contains("403") && message.contains("Restricted for [redacted]") && message.contains("request-test"));
        stand.script.lock().unwrap().reply = Some(r#"{"error": {"code": "context_length_exceeded"}}"#.into());
        stand.script.lock().unwrap().reply_status = 400;
        assert_eq!(ask(&backend).unwrap_err(), Error::ContextTooLong);
    }

    #[test]
    fn remembers_that_the_plan_ran_out() {
        let limit = json!({"code": "subscription_sharing_usage_limit_exceeded", "message": "Limit for prior-access"});
        let late = event("response.output_text.delta", json!({"delta": "part"}))
            + &event("response.failed", json!({"response": {"error": limit}}));
        for (status, reply) in [(429, json!({"error": limit}).to_string()), (200, late)] {
            let (stand, backend) = stand(&reply);
            stand.script.lock().unwrap().reply_status = status;
            let message = ask(&backend).unwrap_err().to_string();
            assert!(message.contains("Limit for [redacted] (subscription_sharing_usage_limit_exceeded)"), "{message}");
            // Another Backend for the same account knows, and doesn't ask.
            let again = ChatGpt::with(&backend.config, backend.session.clone());
            let Status::NeedsSetup(said, Some(Fix::OpenUrl { url, .. })) = again.status() else { panic!() };
            assert_eq!((said, url.as_str()), (message, USAGE));
            assert!(ask(&again).is_err());
            assert_eq!(asked(&stand), 1);
        }
        // This one passes by itself.
        let (stand, backend) = stand(r#"{"error": {"code": "subscription_sharing_usage_unavailable", "message": "Later"}}"#);
        stand.script.lock().unwrap().reply_status = 503;
        assert!(ask(&backend).is_err() && backend.status().is_ready());
        assert_eq!(asked(&stand), 1);
    }

    #[test]
    fn stops_waiting() {
        let (stand, mut backend) = stand("");
        stand.script.lock().unwrap().reply = None;
        let start = Instant::now();
        let cancel = Cancel::default();
        // The user moves on, or signs out, while nothing comes.
        for (count, stop) in [(1, &(|| cancel.cancel()) as &(dyn Fn() + Sync)), (2, &|| backend.session.sign_out(ID).unwrap())] {
            thread::scope(|scope| {
                let wanted = if count == 1 { cancel.clone() } else { Cancel::default() };
                let waiting = scope.spawn(|| backend.ask(&request(), &{ wanted }, &mut |_| {}));
                while asked(&stand) < count {
                    thread::sleep(Duration::from_millis(5));
                }
                stop();
                let error = waiting.join().unwrap().unwrap_err();
                assert_eq!(error, if count == 1 { Error::Cancelled } else { Fault::SignedOut.into() });
            });
        }
        backend.session.sign_in(None, &Cancel::default(), &|url| stand.browse(url)).unwrap();
        backend.limit = Some(Duration::from_millis(600));
        assert_eq!(ask(&backend), Err(limits::timed_out("ChatGPT", Duration::from_secs(1))));
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    }

    #[test]
    fn renews_before_asking() {
        let (stand, backend) = stand(&success("Hello"));
        *stand.now.lock().unwrap() = NOW + 3590.0;
        assert_eq!(ask(&backend).unwrap(), "Hello");
        assert_eq!(stand.script.lock().unwrap().calls.last().unwrap().authorization, "Bearer access-secret");
    }
}
