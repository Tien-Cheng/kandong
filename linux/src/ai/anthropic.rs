//! Claude, through the Anthropic Messages API.

use std::sync::OnceLock;
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use gtk::glib;
use serde_json::{Value, json};

use super::http::{self, Client, Failure, Growing, Limit};
use super::openrouter::{self, Credential};
use super::{Backend, Cancel, Error, Fix, Model, Progress, Reply, Request, Status};
use crate::settings::{BackendConfig, Kind, ReadingMode, Task, Vision};

const VERSION: &str = "2023-06-01";
const KEYS: &str = "https://console.anthropic.com/settings/keys";
const LEVELS: [&str; 5] = ["off", "low", "medium", "high", "max"];

/// Keeps the key and the model list it read, so make a new one for each Lookup.
pub struct Anthropic {
    config: BackendConfig,
    /// Without `/v1`.
    url: String,
    client: OnceLock<Client>,
    catalog: OnceLock<Vec<Claude>>,
}

/// A model as `/v1/models` describes it. What it doesn't say is `None`.
#[derive(Clone, Debug, Default)]
struct Claude {
    id: String,
    name: String,
    reads_images: Option<bool>,
    max_tokens: Option<usize>,
    can_disable: Option<bool>,
    can_think_between_tools: Option<bool>,
}

impl Claude {
    fn read(entry: &Value) -> Option<Self> {
        let id = entry["id"].as_str().filter(|id| !id.trim().is_empty())?;
        let (can, types) = (&entry["capabilities"], &entry["capabilities"]["thinking"]["types"]);
        Some(Self {
            id: id.to_owned(),
            name: entry["display_name"].as_str().unwrap_or(id).to_owned(),
            reads_images: can["image_input"]["supported"].as_bool(),
            max_tokens: entry["max_tokens"].as_u64().map(|n| n as usize),
            can_disable: types["disabled"]["supported"].as_bool(),
            can_think_between_tools: types["between_tools"]["supported"].as_bool(),
        })
    }

    /// Its thinking can be turned off one way or the other, unless the API says it can't.
    fn levels(&self) -> &'static [&'static str] {
        let is_always_on = self.can_disable == Some(false) && self.can_think_between_tools != Some(true);
        if is_always_on { &LEVELS[1..] } else { &LEVELS }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Thinking {
    /// Left to the model.
    Default,
    Disabled,
    /// No thinking up front, for models that refuse `disabled`.
    BetweenTools,
    Adaptive(Option<String>),
}

#[derive(Clone, Debug, PartialEq)]
struct Options {
    use_schema: bool,
    thinking: Thinking,
    /// The user turned thinking off: it may fall back to low, but never to as much as the model likes.
    is_off: bool,
}

impl Options {
    fn new(request: &Request, wanted: &str, model: &Claude) -> Self {
        let thinking = match http::resolve_thinking(wanted, model.levels()) {
            _ if ["", "on"].contains(&wanted) => Thinking::Default,
            "off" if model.can_disable == Some(false) => Thinking::BetweenTools,
            "off" => Thinking::Disabled,
            level => Thinking::Adaptive(Some(level.to_owned())),
        };
        Self { use_schema: request.schema.is_some(), thinking, is_off: wanted == "off" }
    }

    /// Gives up what the error in `body` refuses. False if there is nothing left to give up.
    fn relax(&mut self, body: &str, model: &Claude) -> Result<bool, Error> {
        let text = body.to_lowercase();
        let says = |word: &str| text.contains(word);
        let low = || Thinking::Adaptive(Some("low".into()));
        if self.use_schema && (says("json_schema") || says("output_config.format") || (says("format") && !says("effort"))) {
            self.use_schema = false;
            return Ok(true);
        }
        let next = match &self.thinking {
            Thinking::Disabled if says("thinking") || says("disabled") => {
                if model.can_think_between_tools == Some(false) {
                    low()
                } else {
                    Thinking::BetweenTools
                }
            }
            Thinking::BetweenTools if says("thinking") || says("between_tools") => low(),
            Thinking::Adaptive(_) if self.is_off && (says("thinking") || says("effort")) => {
                return Err(Error::Failed(format!(
                    "{} can't turn thinking off or down to low. Choose another thinking level in the AI section.",
                    model.name
                )));
            }
            Thinking::Adaptive(Some(_)) if says("effort") && !says("thinking") => Thinking::Adaptive(None),
            Thinking::Adaptive(_) if says("effort") || says("thinking") => Thinking::Default,
            _ => return Ok(std::mem::take(&mut self.use_schema)),
        };
        self.thinking = next;
        Ok(true)
    }
}

impl Anthropic {
    pub fn new(config: &BackendConfig) -> Self {
        let url = if let Kind::Anthropic { url } = &config.kind { url.trim().trim_end_matches('/') } else { "" };
        let url = url.strip_suffix("/v1").unwrap_or(url).trim_end_matches('/').to_owned();
        Self { config: config.clone(), url, client: OnceLock::new(), catalog: OnceLock::new() }
    }

    fn client(&self) -> &Client {
        self.client.get_or_init(|| match openrouter::credential(&self.config) {
            Credential::Key(key) => self.connect(&key),
            Credential::Withheld => self.connect(""),
        })
    }

    fn connect(&self, key: &str) -> Client {
        let headers = vec![("x-api-key", key.to_owned()), ("anthropic-version", VERSION.to_owned())];
        Client::new(&self.config, &self.url, key, headers, "Check your internet connection, and the address in the AI section.")
    }

    fn fetch(&self) -> Result<Vec<Claude>, Failure> {
        let client = self.client();
        if client.key.is_empty() {
            return Err(Error::Failed("Add your Anthropic API key in the AI section.".into()).into());
        }
        let mut models: Vec<Claude> = vec![];
        let mut after = String::new();
        // Far more pages than there are; a server that never stops giving them mustn't keep us.
        for _ in 0..50 {
            let json = client.get(&format!("{}/v1/models?limit=100{after}", self.url), Duration::from_secs(10))?;
            let page = json["data"]
                .as_array()
                .ok_or_else(|| Error::BadReply(format!("{} didn't send its model list.", self.config.name)))?;
            for model in page.iter().filter_map(Claude::read) {
                if !models.iter().any(|m| m.id == model.id) {
                    models.push(model);
                }
            }
            let last = json["last_id"].as_str().or_else(|| page.last()?["id"].as_str()).unwrap_or_default();
            let next = format!("&after_id={}", glib::Uri::escape_string(last, None, false));
            if json["has_more"] != true || last.is_empty() || next == after {
                break;
            }
            after = next;
        }
        Ok(models)
    }

    /// The models, asked for once.
    fn catalog(&self) -> Result<&[Claude], Failure> {
        if self.catalog.get().is_none() {
            _ = self.catalog.set(self.fetch()?);
        }
        Ok(self.catalog.get().map_or(&[], Vec::as_slice))
    }

    /// The model set, or the first one offered.
    fn pick<'a>(&self, catalog: &'a [Claude]) -> Result<&'a Claude, Error> {
        let wanted = &self.config.model;
        let found = if wanted.is_empty() { catalog.first() } else { catalog.iter().find(|m| m.id == *wanted) };
        found.ok_or_else(|| {
            Error::Failed(if wanted.is_empty() {
                format!("{} lists no models. Check your Anthropic account.", self.config.name)
            } else {
                format!("This Anthropic account doesn't offer {wanted}. Choose another model in the AI section.")
            })
        })
    }

    fn body(request: &Request, model: &Claude, options: &Options) -> Value {
        let content = match &request.image {
            Some(png) => json!([
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": BASE64_STANDARD.encode(png)}},
                {"type": "text", "text": request.user},
            ]),
            None => json!(request.user),
        };
        // Thinking counts towards the limit, so there is ample room when the model may think.
        let most = match options.thinking {
            Thinking::Disabled | Thinking::BetweenTools => request.expected_length * 3 + 2048,
            _ => (request.expected_length * 4 + 4096).max(16_384),
        };
        let mut body = json!({
            "model": model.id,
            "max_tokens": model.max_tokens.map_or(most, |max| most.min(max)),
            "stream": true,
            "messages": [{"role": "user", "content": content}],
        });
        if !request.system.is_empty() {
            body["system"] = json!(request.system);
        }
        match &options.thinking {
            Thinking::Default => {}
            Thinking::Disabled => body["thinking"] = json!({"type": "disabled"}),
            Thinking::BetweenTools => body["thinking"] = json!({"type": "between_tools"}),
            Thinking::Adaptive(effort) => {
                body["thinking"] = json!({"type": "adaptive"});
                if let Some(effort) = effort {
                    body["output_config"]["effort"] = json!(effort);
                }
            }
        }
        if let Some(schema) = request.schema.as_ref().filter(|_| options.use_schema) {
            body["output_config"]["format"] = json!({"type": "json_schema", "schema": schema});
        }
        body
    }

    fn stream(
        &self,
        request: &Request,
        body: &Value,
        who: &str,
        limit: Limit,
        cancel: &Cancel,
        on_progress: &mut dyn FnMut(Progress),
    ) -> Result<Reply, Failure> {
        let (client, name) = (self.client(), &self.config.name);
        let source = Some(request.user.as_str());
        let (mut reply, mut thinking) = (Growing::default(), Growing::default());
        let (mut has_thought, mut is_done, mut is_cut_off) = (false, false, false);
        client.stream(&format!("{}/v1/messages", self.url), body, limit, cancel, &mut |event| {
            let json: Value =
                serde_json::from_str(event).map_err(|_| Error::BadReply(format!("{name} sent something that isn't JSON.")))?;
            let delta = &json["delta"];
            let is_thinking = json["content_block"]["type"] == "thinking" || delta["type"] == "thinking_delta";
            if is_thinking && !has_thought {
                has_thought = true;
                on_progress(Progress::Thinking);
            }
            match json["type"].as_str().unwrap_or_default() {
                "content_block_delta" => {
                    if let Some(text) = delta["text"].as_str().filter(|t| !t.is_empty() && delta["type"] == "text_delta") {
                        // Reading an image copies whatever it shows, repeats and all.
                        let is_stuck = reply.push(text, source.filter(|_| request.image.is_none()));
                        on_progress(Progress::Text(&reply.text));
                        if is_stuck {
                            return Err(http::stuck(who));
                        }
                    }
                    if delta["thinking"].as_str().is_some_and(|text| thinking.push(text, source)) {
                        return Err(http::stuck(who));
                    }
                }
                "message_delta" => match delta["stop_reason"].as_str() {
                    Some("refusal") => return Err(Error::Failed(format!("{who} declined this text. Try another Backend."))),
                    Some("model_context_window_exceeded") => return Err(Error::ContextTooLong),
                    Some("max_tokens") => is_cut_off = true,
                    _ => {}
                },
                "error" => {
                    let message = http::error_message(&json).unwrap_or_else(|| format!("{name} stopped with an error."));
                    let is_overflow = http::is_context_overflow(400, &message);
                    return Err(if is_overflow { Error::ContextTooLong } else { Error::Failed(client.redacted(&message)) });
                }
                "message_stop" => is_done = true,
                _ => {}
            }
            Ok(is_done)
        })?;
        if is_cut_off || !is_done {
            return Err(http::cut_off(who).into());
        }
        // A picture may have no text in it.
        if reply.text.trim().is_empty() && request.image.is_none() {
            return Err(Error::Failed(format!("{who} sent an empty reply. Try again.")).into());
        }
        Ok(Reply { text: reply.text, is_complete: true })
    }
}

impl Backend for Anthropic {
    fn label(&self) -> String {
        http::label(&self.config)
    }

    fn reading_mode(&self) -> ReadingMode {
        self.config.reading_mode()
    }

    fn supports_images(&self) -> bool {
        match self.config.vision {
            Vision::Yes => true,
            Vision::No => false,
            // Only as the API says; never guessed from a model's name.
            Vision::Auto => {
                let model = self.catalog().ok().and_then(|catalog| self.pick(catalog).ok());
                model.is_some_and(|m| m.reads_images == Some(true))
            }
        }
    }

    fn status(&self) -> Status {
        if self.client().key.is_empty() {
            let fix = Fix::OpenUrl { url: KEYS.into(), label: "Get API Key".into() };
            return Status::NeedsSetup("Add your Anthropic API key.".into(), Some(fix));
        }
        let model = self.fetch().and_then(|catalog| Ok(self.pick(&catalog)?.name.clone()));
        match model {
            Ok(model) if self.config.is_on_device() => Status::Ready(format!("On this computer · {model}")),
            Ok(model) => Status::Ready(model),
            Err(Failure::Http { status: 401 | 403, .. }) => {
                Status::NeedsSetup(format!("{} rejected the API key.", self.config.name), Some(Fix::EnterKey))
            }
            Err(failure) => Status::NeedsSetup(Error::from(failure).to_string(), None),
        }
    }

    fn models(&self) -> Result<Vec<Model>, Error> {
        let model = |m: Claude| Model {
            thinking_levels: m.levels().iter().map(|l| (*l).to_owned()).collect(),
            reads_images: m.reads_images,
            id: m.id,
            name: m.name,
        };
        Ok(self.fetch()?.into_iter().map(model).collect())
    }

    fn ask(&self, request: &Request, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> Result<Reply, Error> {
        cancel.check()?;
        let limit = Limit::of(request);
        if self.client().key.is_empty() {
            return Err(Error::Failed("Add your Anthropic API key in the AI section.".into()));
        }
        let wanted = &self.config.model;
        let model = match self.catalog().map_err(Error::from).and_then(|catalog| self.pick(catalog).cloned()) {
            Ok(model) => model,
            Err(error) if wanted.is_empty() => return Err(error),
            // One that isn't listed may still answer.
            Err(_) => Claude { id: wanted.clone(), name: wanted.clone(), ..Claude::default() },
        };
        let who = format!("{} · {}", self.config.name, model.id);
        let mut options = Options::new(request, self.config.thinking().of(request.task), &model);
        loop {
            match self.stream(request, &Self::body(request, &model, &options), &who, limit, cancel, on_progress) {
                Err(Failure::Http { status: 400 | 422, body, .. }) if options.relax(&body, &model)? => {}
                result => return Ok(result?),
            }
        }
    }

    fn identity(&self, task: Task) -> Option<String> {
        let model = match self.config.model.as_str() {
            "" => &self.pick(self.catalog().ok()?).ok()?.id,
            model => model,
        };
        Some(["anthropic", &self.url, model, self.config.thinking().of(task)].join("\u{1f}"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::http::stand_in::{Answer, Server};
    use super::*;
    use crate::settings;

    /// With a key given here, so that the keyring isn't read.
    fn backend(server: &Server, key: &str, model: &str, thinking: &str) -> Anthropic {
        let mut config = BackendConfig::anthropic();
        config.kind = Kind::Anthropic { url: format!("{}/v1/", server.url) };
        config.model = model.into();
        config.thinking = Some(settings::Thinking::new(thinking, thinking));
        let backend = Anthropic::new(&config);
        _ = backend.client.set(backend.connect(key));
        backend
    }

    fn listing() -> Answer {
        let thinking = |disabled: bool, between: bool| json!({"types": {"disabled": {"supported": disabled}, "between_tools": {"supported": between}}});
        Answer::new(
            200,
            json!({"data": [
                {"id": "sees", "display_name": "Claude Sees", "max_tokens": 5000, "capabilities": {"image_input": {"supported": true}}},
                {"id": "between", "capabilities": {"image_input": {"supported": false}, "thinking": thinking(false, true)}},
                {"id": "always", "capabilities": {"thinking": thinking(false, false)}},
            ]}),
        )
    }

    fn event(json: &Value) -> String {
        format!("event: {}\ndata: {json}\n\n", json["type"].as_str().unwrap())
    }

    fn says(text: &str) -> String {
        event(&json!({"type": "content_block_delta", "delta": {"type": "text_delta", "text": text}}))
    }

    fn ends(reason: &str) -> String {
        event(&json!({"type": "message_delta", "delta": {"stop_reason": reason}})) + &event(&json!({"type": "message_stop"}))
    }

    /// Lists the models, and answers a message with `answer`, given its body.
    fn server(answer: impl Fn(&Value) -> Answer + Send + Sync + 'static) -> Server {
        Server::new(move |sent| if sent.path.starts_with("/v1/models") { listing() } else { answer(&sent.body) })
    }

    fn request() -> Request {
        Request { system: "s".into(), user: "你好".into(), schema: Some(json!({"type": "object"})), ..Request::default() }
    }

    fn ask(backend: &Anthropic, request: &Request) -> Result<Reply, Error> {
        backend.ask(request, &Cancel::default(), &mut |_| {})
    }

    #[test]
    fn speaks_the_messages_api() {
        let server = server(|_| {
            let thinking = event(&json!({"type": "content_block_start", "content_block": {"type": "thinking", "thinking": ""}}))
                + &event(&json!({"type": "content_block_delta", "delta": {"type": "thinking_delta", "thinking": "hm"}}));
            Answer::new(200, thinking + ": ping\n\n" + &says("你") + &says("好") + &ends("end_turn"))
        });
        let backend = backend(&server, "sk-ant", "", "off");
        let mut shown = vec![];
        let request = Request { image: Some(vec![1, 2, 3]), ..request() };
        let reply = backend.ask(&request, &Cancel::default(), &mut |progress| {
            shown.push(match progress {
                Progress::Thinking => "…".to_owned(),
                Progress::Text(text) => text.to_owned(),
            })
        });
        assert_eq!(reply, Ok(Reply { text: "你好".into(), is_complete: true }));
        assert_eq!(shown, ["…", "你", "你好"]);
        ask(&backend, &request).unwrap();
        assert_eq!(server.sent("/v1/models?limit=100").len(), 1, "the list is asked for once");
        let sent = &server.sent("/v1/messages")[0];
        assert!(sent.head.contains("x-api-key: sk-ant") && sent.head.contains("anthropic-version: 2023-06-01"));
        let expected = json!({
            "model": "sees", "stream": true, "system": "s", "max_tokens": 2048, "thinking": {"type": "disabled"},
            "output_config": {"format": {"type": "json_schema", "schema": {"type": "object"}}},
            "messages": [{"role": "user", "content": [
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AQID"}},
                {"type": "text", "text": "你好"},
            ]}],
        });
        assert_eq!(sent.body, expected);
        let identity = backend.identity(Task::Explain).unwrap();
        assert_eq!(identity, format!("anthropic\u{1f}{}\u{1f}sees\u{1f}off", server.url));
    }

    #[test]
    fn says_how_a_reply_ended() {
        let error = |message: &str| event(&json!({"type": "error", "error": {"type": "x", "message": message}}));
        for (body, expected) in [
            (ends("refusal"), "declined this text"),
            (says("Hel") + &ends("max_tokens"), "stopped before finishing"),
            (says("Hel"), "stopped before finishing"),
            (says("Hel") + &ends("model_context_window_exceeded"), "too long for this model"),
            (error("prompt is too long: 9 > 8"), "too long for this model"),
            (error("Overloaded sk-ant"), "Overloaded [redacted]"),
            (says(&"我们一起去吧，".repeat(60)), "repeating itself"),
            (ends("end_turn"), "empty reply"),
            ("data: {nonsense\n\n".into(), "isn't JSON"),
        ] {
            let server = server(move |_| Answer::new(200, &body));
            let found = ask(&backend(&server, "sk-ant", "", ""), &request()).unwrap_err().to_string();
            assert!(found.contains(expected), "{found}");
        }
        let server = server(|_| Answer::new(401, "{\"error\": {\"message\": \"Bad key sk-ant\"}}").header("request-id: req_1"));
        let found = ask(&backend(&server, "sk-ant", "", ""), &request()).unwrap_err().to_string();
        assert_eq!(found, "Claude rejected the API key. Check it in the AI section. It said: Bad key [redacted] Request: req_1.");
    }

    /// What was sent in `thinking`, `effort` and `format`, when the server refuses each of `refused`.
    fn attempts(model: &str, wanted: &str, refused: &'static [&'static str]) -> (Result<Reply, Error>, Vec<String>) {
        let server = server(move |body| {
            let (thinking, config) = (&body["thinking"]["type"], &body["output_config"]);
            let refuse = |what: &str| Answer::new(400, json!({"error": {"message": format!("{what} is not supported")}}));
            for what in refused {
                let is_sent = match *what {
                    "output_config.format" => config.get("format").is_some(),
                    "output_config.effort" => config.get("effort").is_some(),
                    what => thinking == what.trim_start_matches("thinking "),
                };
                if is_sent {
                    return refuse(what);
                }
            }
            Answer::new(200, says("ok") + &ends("end_turn"))
        });
        let reply = ask(&backend(&server, "k", model, wanted), &request());
        let sent = server.sent("/v1/messages").into_iter().map(|sent| {
            let (thinking, config) = (&sent.body["thinking"]["type"], &sent.body["output_config"]);
            let parts = [thinking.as_str(), config["effort"].as_str(), config.get("format").map(|_| "format")];
            parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
        });
        (reply, sent.collect())
    }

    #[test]
    fn fits_thinking_to_the_model() {
        for (model, wanted, refused, expected) in [
            ("sees", "", &[][..], &["format"][..]),
            ("sees", "on", &[], &["format"]),
            ("sees", "xhigh", &[], &["adaptive high format"]),
            ("between", "off", &[], &["between_tools format"]),
            ("always", "off", &[], &["adaptive low format"]),
            ("always", "minimal", &[], &["adaptive low format"]),
            ("unlisted", "max", &[], &["adaptive max format"]),
            (
                "sees",
                "off",
                &["thinking disabled", "thinking between_tools", "output_config.format"],
                &["disabled format", "between_tools format", "adaptive low format", "adaptive low"],
            ),
            (
                "sees",
                "high",
                &["output_config.effort", "thinking adaptive"],
                &["adaptive high format", "adaptive format", "format"],
            ),
        ] {
            let (reply, sent) = attempts(model, wanted, refused);
            assert_eq!(reply.unwrap().text, "ok");
            assert_eq!(sent, expected, "{model} {wanted}");
        }
        // Off must never become as much thinking as the model likes.
        let (reply, sent) = attempts("always", "off", &["output_config.effort"]);
        assert!(reply.unwrap_err().to_string().contains("can't turn thinking off"));
        assert_eq!(sent, ["adaptive low format"]);
    }

    #[test]
    fn says_what_is_needed() {
        let server = Server::new(|sent| match sent.path.as_str() {
            _ if sent.head.contains("x-api-key: bad") => Answer::new(401, "{}"),
            "/v1/models?limit=100" => Answer::new(200, json!({"data": [{"id": "a b"}], "has_more": true})),
            "/v1/models?limit=100&after_id=a%20b" => Answer::new(
                200,
                json!({"data": [{"id": "a b"}, {"id": "c", "display_name": "C", "capabilities": {"image_input": {"supported": true}}}]}),
            ),
            _ => Answer::new(404, ""),
        });
        assert!(matches!(backend(&server, "", "", "").status(), Status::NeedsSetup(_, Some(Fix::OpenUrl { .. }))));
        assert!(ask(&backend(&server, "", "c", ""), &request()).unwrap_err().to_string().starts_with("Add your"));
        assert!(server.log.lock().unwrap().is_empty());
        assert!(matches!(backend(&server, "bad", "", "").status(), Status::NeedsSetup(_, Some(Fix::EnterKey))));
        assert_eq!(backend(&server, "k", "c", "").status(), Status::Ready("On this computer · C".into()));
        assert!(!backend(&server, "k", "gone", "").status().is_ready());
        assert!(backend(&server, "k", "c", "").supports_images() && !backend(&server, "k", "", "").supports_images());
        assert_eq!(backend(&server, "k", "", "").models().unwrap().len(), 2);
    }

    #[test]
    fn takes_no_key_through_a_redirect() {
        let other = Server::new(|_| listing());
        let to = format!("Location: {}/v1/messages", other.url);
        let server = server(move |_| Answer::new(308, "").header(&to));
        let error = ask(&backend(&server, "sk-ant", "", ""), &request()).unwrap_err().to_string();
        assert!(error.contains("has moved"), "{error}");
        assert!(other.log.lock().unwrap().is_empty());
    }
}
