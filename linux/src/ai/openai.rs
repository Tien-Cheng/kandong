//! OpenAI-compatible servers: LM Studio, Ollama, OpenRouter, OpenAI and others.

use std::sync::OnceLock;
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde_json::{Value, json};

use super::http::{self, Client, Failure, Growing, Limit};
use super::openrouter::{self, Credential};
use super::{Backend, Cancel, Error, Fix, Model, Progress, Reply, Request, Status, lmstudio};
use crate::settings::{BackendConfig, Kind, OpenAiPreset, ReadingMode, Task, Vision, is_cloud_model};

const START_LM_STUDIO: &str = "Open LM Studio and start its server (in the Developer tab, or with `lms server start`).";

/// Keeps the key it read and the model it found, so make a new one for each Lookup.
pub struct OpenAi {
    config: BackendConfig,
    preset: OpenAiPreset,
    url: String,
    /// The real one, not another server at its preset.
    is_openrouter: bool,
    client: OnceLock<Result<Client, Error>>,
    /// The first model the server offered, when the user set none. Answers are kept under its name,
    /// so later requests must go to the same one.
    found: OnceLock<String>,
}

/// What one request asks of the server beyond the prompt.
#[derive(Clone, Debug, PartialEq)]
struct Options {
    use_schema: bool,
    /// `reasoning_effort`, or `None` to leave it to the model.
    effort: Option<String>,
    /// A cap on the reply when the model won't think: far more than any answer needs, so only a
    /// rambling model reaches it. Thinking counts towards it, so a model that may think gets none,
    /// and nor does reading an image, whose length isn't known.
    max_tokens: Option<usize>,
}

impl Options {
    /// Some servers refuse a parameter: gives up the one named in `body`, if there is one to give up.
    fn relax(&mut self, body: &str) -> bool {
        if self.max_tokens.is_some() && names_parameter(body, "max_tokens") {
            self.max_tokens = None;
        } else if self.effort.is_some() && names_parameter(body, "reasoning_effort") {
            // It may think after all.
            (self.effort, self.max_tokens) = (None, None);
        } else if self.use_schema {
            self.use_schema = false;
        } else {
            return false;
        }
        true
    }
}

/// Whether an error names a request parameter, in its `param` field or its message.
fn names_parameter(body: &str, parameter: &str) -> bool {
    let json: Value = serde_json::from_str(body).unwrap_or_default();
    if let Some(named) = json["error"]["param"].as_str() {
        return named == parameter;
    }
    let text = body.to_lowercase();
    text.contains(parameter) || text.contains(&parameter.replace('_', " "))
}

/// The answer in a reply so far, without the `<think>…</think>` some local models begin with. `None`
/// while the model is still thinking.
fn answer(reply: &str) -> Option<&str> {
    let start = reply.trim_start();
    match start.strip_prefix("<think>") {
        Some(rest) => rest.split_once("</think>").map(|(_, answer)| answer.trim_start()),
        None if "<think>".starts_with(start) => None,
        None => Some(reply),
    }
}

/// Roughly, and rather too many than too few: Chinese is at most about a token a character.
fn tokens(text: &str) -> usize {
    let ascii = text.chars().filter(char::is_ascii).count();
    text.chars().count() - ascii + ascii.div_ceil(3)
}

impl OpenAi {
    pub fn new(config: &BackendConfig) -> Self {
        let (preset, url) = match &config.kind {
            Kind::OpenAi { preset, url } => (*preset, url.as_str()),
            _ => (OpenAiPreset::Other, ""),
        };
        Self {
            config: config.clone(),
            preset,
            url: url.trim().trim_end_matches('/').to_owned(),
            is_openrouter: preset == OpenAiPreset::OpenRouter && openrouter::is_official(url),
            client: OnceLock::new(),
            found: OnceLock::new(),
        }
    }

    fn is_lm_studio(&self) -> bool {
        self.preset == OpenAiPreset::LmStudio
    }

    pub fn client(&self) -> Result<&Client, Error> {
        self.client.get_or_init(|| self.connect(openrouter::credential(&self.config))).as_ref().map_err(Error::clone)
    }

    fn connect(&self, credential: Credential) -> Result<Client, Error> {
        let Credential::Key(key) = credential else { return Err(Error::Failed(openrouter::WITHHELD.into())) };
        let mut headers = vec![];
        if !key.is_empty() {
            headers.push(("Authorization", format!("Bearer {key}")));
        }
        if self.is_openrouter {
            headers.extend(openrouter::ATTRIBUTION.map(|(name, value)| (name, value.to_owned())));
        }
        let hint = match self.preset {
            OpenAiPreset::LmStudio => START_LM_STUDIO,
            _ if self.config.is_at_localhost() => "Is the server running?",
            _ => "Check your internet connection, and the address in the AI section.",
        };
        Ok(Client::new(&self.config, &self.url, &key, headers, hint))
    }

    /// The server's own model list.
    fn entries(&self) -> Result<Vec<Value>, Failure> {
        let json = self.client()?.get(&format!("{}/models", self.url), Duration::from_secs(5))?;
        if let Some(message) = http::error_message(&json) {
            return Err(Error::Failed(format!("{} said: {message}", self.config.name)).into());
        }
        Ok(json["data"].as_array().cloned().unwrap_or_default())
    }

    fn list(&self) -> Result<Vec<Model>, Failure> {
        if self.is_lm_studio() {
            return Ok(lmstudio::models(self.client()?)?.into_iter().map(Model::from).collect());
        }
        let model = |entry: &Value| {
            let id = entry["id"].as_str().filter(|id| !id.trim().is_empty())?;
            // Only OpenRouter says what its models read.
            let modalities = entry["architecture"]["input_modalities"].as_array();
            Some(Model {
                id: id.to_owned(),
                name: entry["name"].as_str().unwrap_or(id).to_owned(),
                reads_images: modalities.map(|m| m.iter().any(|m| m == "image")),
                thinking_levels: vec![],
            })
        };
        Ok(self.entries()?.iter().filter_map(model).collect())
    }

    /// The model set, or the first one the server offers.
    fn model(&self) -> Result<String, Error> {
        if !self.config.model.is_empty() {
            return Ok(self.config.model.clone());
        }
        if let Some(found) = self.found.get() {
            return Ok(found.clone());
        }
        let first = self.list()?.into_iter().find(|m| self.may_pick(m)).ok_or_else(|| Error::Failed(self.no_model()))?;
        Ok(self.found.get_or_init(|| first.id).clone())
    }

    /// Text for this computer isn't sent off it because of what a server happens to list first.
    fn may_pick(&self, model: &Model) -> bool {
        !self.config.is_at_localhost() || !is_cloud_model(&model.id)
    }

    fn no_model(&self) -> String {
        match self.preset {
            OpenAiPreset::LmStudio => "LM Studio has no models yet. Download one in LM Studio.".into(),
            _ => format!("{} lists no models. Set a model in the AI section.", self.config.name),
        }
    }

    /// The thinking level for this request's task, fitted to what an LM Studio model offers.
    fn options(&self, request: &Request, info: Option<&lmstudio::Info>) -> Options {
        let thinking = self.config.thinking();
        let wanted = thinking.of(request.task);
        let (level, wont_think) = match info {
            // LM Studio before 0.4 doesn't say whether a model thinks, so it may whatever it is told.
            Some(lmstudio::Info { thinking: None, .. }) => (wanted, false),
            Some(lmstudio::Info { thinking: Some(allowed), .. }) if allowed.is_empty() => ("", true),
            Some(lmstudio::Info { thinking: Some(allowed), .. }) => {
                let level = http::resolve_thinking(wanted, &allowed.iter().map(String::as_str).collect::<Vec<_>>());
                (level, level == "off")
            }
            None => (wanted, wanted == "off"),
        };
        let effort = match level {
            "" | "on" => None,
            "off" => Some("none".to_owned()),
            level => Some(level.to_owned()),
        };
        let max_tokens = (wont_think && request.image.is_none()).then_some(request.expected_reply_length * 3 + 2048);
        Options { use_schema: request.schema.is_some(), effort, max_tokens }
    }

    fn body(request: &Request, model: &str, options: &Options) -> Value {
        let content = match &request.image {
            Some(png) => json!([
                {"type": "text", "text": request.user},
                {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{}", BASE64_STANDARD.encode(png))}},
            ]),
            None => json!(request.user),
        };
        // No temperature or other sampling settings: LM Studio and Ollama apply each model's own
        // recommended ones, and overriding them (a low temperature on Qwen, say) makes models loop.
        let mut body = json!({
            "model": model,
            "stream": true,
            "messages": [{"role": "system", "content": request.system}, {"role": "user", "content": content}],
        });
        if let Some(effort) = &options.effort {
            body["reasoning_effort"] = json!(effort);
        }
        if let Some(most) = options.max_tokens {
            body["max_tokens"] = json!(most);
        }
        if let Some(schema) = request.schema.as_ref().filter(|_| options.use_schema) {
            body["response_format"] =
                json!({"type": "json_schema", "json_schema": {"name": "result", "strict": true, "schema": schema}});
        }
        body
    }

    fn ask_within(
        &self,
        limit: Limit,
        request: &Request,
        cancel: &Cancel,
        on_progress: &mut dyn FnMut(Progress),
    ) -> Result<Reply, Error> {
        cancel.check()?;
        let client = self.client()?;
        let model = self.model()?;
        let models = if self.is_lm_studio() { lmstudio::models(client).unwrap_or_default() } else { vec![] };
        let mut options = self.options(request, models.iter().find(|m| m.id == model));
        loop {
            match self.stream(client, request, &model, &options, limit, cancel, on_progress) {
                Err(Failure::Http { status: 400 | 422, body, .. }) if options.relax(&body) => {}
                result => return Ok(result?),
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn stream(
        &self,
        client: &Client,
        request: &Request,
        model: &str,
        options: &Options,
        limit: Limit,
        cancel: &Cancel,
        on_progress: &mut dyn FnMut(Progress),
    ) -> Result<Reply, Failure> {
        let who = format!("{} · {model}", self.config.name);
        let source = Some(request.user.as_str());
        let (mut reply, mut thinking) = (Growing::default(), Growing::default());
        let (mut has_thought, mut is_done, mut finish) = (false, false, None);
        let body = Self::body(request, model, options);
        client.stream(&format!("{}/chat/completions", self.url), &body, limit, cancel, &mut |event| {
            if event.trim() == "[DONE]" {
                is_done = true;
                return Ok(true);
            }
            let Ok(json) = serde_json::from_str::<Value>(event) else { return Ok(false) };
            if let Some(message) = http::error_message(&json) {
                let is_overflow = http::is_context_overflow(400, &message);
                return Err(if is_overflow { Error::ContextTooLong } else { Error::Failed(client.redacted(&message)) });
            }
            let choice = &json["choices"][0];
            let text = |name: &str| choice["delta"][name].as_str().filter(|t| !t.is_empty());
            // LM Studio streams thinking as `reasoning_content`, OpenRouter and Ollama as `reasoning`.
            let thought = text("reasoning_content").or_else(|| text("reasoning"));
            let is_stuck = thought.is_some_and(|t| thinking.push(t, source));
            let content = text("content");
            // Reading an image copies whatever it shows, repeats and all; the time limit still applies.
            let is_stuck = content.is_some_and(|t| reply.push(t, source.filter(|_| request.image.is_none()))) || is_stuck;
            let so_far = answer(&reply.text);
            if !has_thought && (thought.is_some() || (content.is_some() && so_far.is_none())) {
                has_thought = true;
                on_progress(Progress::Thinking);
            }
            if let Some(answer) = so_far.filter(|a| content.is_some() && !a.is_empty()) {
                on_progress(Progress::Text(answer));
            }
            if is_stuck {
                return Err(http::stuck(&who));
            }
            match choice["finish_reason"].as_str() {
                Some("length") => return Err(http::cut_off(&who)),
                Some(reason) if !reason.is_empty() => finish = Some(reason.to_owned()),
                _ => {}
            }
            Ok(false)
        })?;
        let text = answer(&reply.text).unwrap_or_default().to_owned();
        // A picture may have no text in it.
        if text.trim().is_empty() && request.image.is_none() {
            let message = format!("{who} sent an empty reply. Try again, or pick another model in the AI section.");
            return Err(Error::Failed(message).into());
        }
        // Stopped for another reason (a content filter, say), or hung up without saying it was finished.
        Ok(Reply { text, is_complete: finish.map_or(is_done, |reason| reason == "stop") })
    }

    fn check(&self) -> Result<Status, Failure> {
        let client = self.client()?;
        if self.preset.needs_key() && client.key.is_empty() {
            return Ok(if self.is_openrouter {
                Status::NeedsSetup("Sign in with OpenRouter or add an API key.".into(), Some(Fix::ConnectOpenRouter))
            } else {
                Status::NeedsSetup(format!("Add your {} API key.", self.preset.name()), Some(Fix::EnterKey))
            });
        }
        // OpenRouter lists its models whatever the key, so the key is checked on its own.
        if self.is_openrouter {
            client.get(&format!("{}/key", self.url), Duration::from_secs(10))?;
        }
        // Asked even when a model is set, so a stopped server or a bad key shows up.
        let models = self.list()?;
        let Some(model) =
            Some(&self.config.model).filter(|m| !m.is_empty()).or(models.iter().find(|m| self.may_pick(m)).map(|m| &m.id))
        else {
            return Ok(Status::NeedsSetup(self.no_model(), None));
        };
        Ok(Status::Ready(if self.config.is_on_device() { format!("On this computer · {model}") } else { model.clone() }))
    }
}

impl Backend for OpenAi {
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
            Vision::Auto if self.is_lm_studio() || self.is_openrouter => {
                let (Ok(models), Ok(model)) = (self.list(), self.model()) else { return false };
                models.iter().any(|m| m.id == model && m.reads_images == Some(true))
            }
            Vision::Auto => false,
        }
    }

    /// Only LM Studio says what context a model has, and only once it is loaded.
    fn fits(&self, request: &Request) -> Option<bool> {
        if !self.is_lm_studio() || request.image.is_some() {
            return None;
        }
        let model = self.model().ok()?;
        let context = lmstudio::models(self.client().ok()?).ok()?.into_iter().find(|m| m.id == model)?.context?;
        // And some for the chat template.
        let needed = tokens(&request.system) + tokens(&request.user) + request.expected_reply_length + 128;
        Some(needed as u64 <= context)
    }

    fn status(&self) -> Status {
        let name = &self.config.name;
        let needs = |message: String, fix| Status::NeedsSetup(message, fix);
        match self.check() {
            Ok(status) => status,
            Err(Failure::Http { status: 401 | 403, .. }) => {
                let has_key = self.client().is_ok_and(|c| !c.key.is_empty());
                let message = if has_key { format!("{name} rejected the API key.") } else { format!("{name} needs an API key.") };
                needs(message, Some(if self.is_openrouter { Fix::ConnectOpenRouter } else { Fix::EnterKey }))
            }
            Err(Failure::Unreachable(_)) if self.is_lm_studio() && self.config.is_on_device() => needs(
                "LM Studio's server isn't running.".into(),
                Some(Fix::CopyCommand { command: "lms server start".into(), label: "Copy Command".into() }),
            ),
            Err(failure) => needs(Error::from(failure).to_string(), None),
        }
    }

    fn models(&self) -> Result<Vec<Model>, Error> {
        Ok(self.list()?)
    }

    fn ask(&self, request: &Request, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> Result<Reply, Error> {
        self.ask_within(Limit::of(request), request, cancel, on_progress)
    }

    fn identity(&self, task: Task) -> Option<String> {
        Some(["openai-compatible", &self.url, &self.model().ok()?, self.config.thinking().of(task)].join("\u{1f}"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::http::stand_in::{Answer, Server};
    use super::*;
    use crate::settings::Thinking;

    /// With a key given here, so that the keyring isn't read.
    fn backend(server: &Server, preset: OpenAiPreset, key: &str, edit: impl Fn(&mut BackendConfig)) -> OpenAi {
        let mut config = BackendConfig::openai(preset);
        config.kind = Kind::OpenAi { preset, url: format!("{}/v1/", server.url) };
        edit(&mut config);
        let mut backend = OpenAi::new(&config);
        // The stand-in for OpenRouter is treated as the real one.
        backend.is_openrouter = preset == OpenAiPreset::OpenRouter;
        _ = backend.client.set(backend.connect(Credential::Key(key.into())));
        backend
    }

    fn event(choice: Value) -> String {
        format!("data: {}\n\n", json!({ "choices": [choice] }))
    }

    fn says(text: &str) -> String {
        event(json!({"delta": {"content": text}}))
    }

    fn listing(ids: &[&str]) -> Answer {
        Answer::new(200, json!({"data": ids.iter().map(|id| json!({"id": id})).collect::<Vec<_>>()}))
    }

    #[test]
    fn never_picks_a_cloud_model_by_itself() {
        let server = Server::new(|_| listing(&["gpt-oss:120b-cloud", "qwen3:8b"]));
        let ollama = backend(&server, OpenAiPreset::Ollama, "", |_| {});
        assert_eq!(ollama.model().unwrap(), "qwen3:8b");
        assert_eq!(ollama.status(), Status::Ready("On this computer · qwen3:8b".into()));
        let server = Server::new(|_| listing(&["glm-5:cloud"]));
        assert!(matches!(backend(&server, OpenAiPreset::Ollama, "", |_| {}).status(), Status::NeedsSetup(..)));
    }

    fn lm_studio_models() -> Answer {
        Answer::new(
            200,
            json!({"models": [
                {"type": "embedding", "key": "embed"},
                {"type": "llm", "key": "plain", "loaded_instances": [], "capabilities": {"vision": false}},
                {"type": "llm", "key": "vlm", "display_name": "A VLM", "loaded_instances": [{"id": "vlm", "config": {"context_length": 1000}}],
                 "capabilities": {"vision": true, "reasoning": {"allowed_options": ["off", "on"]}}},
            ]}),
        )
    }

    fn request() -> Request {
        Request { system: "s".into(), user: "你好".into(), schema: Some(json!({"type": "object"})), ..Request::new("", "") }
    }

    /// The reply, and what was shown on the way; "…" is thinking.
    fn ask(backend: &OpenAi, request: &Request) -> (Result<Reply, Error>, Vec<String>) {
        let mut shown = vec![];
        let reply = backend.ask(request, &Cancel::default(), &mut |progress| {
            shown.push(match progress {
                Progress::Thinking => "…".to_owned(),
                Progress::Text(text) => text.to_owned(),
            })
        });
        (reply, shown)
    }

    fn set_model(config: &mut BackendConfig) {
        config.model = "m".into();
    }

    #[test]
    fn streams_without_the_thinking() {
        let replies = [
            [
                event(json!({"delta": {"reasoning": "hm"}})),
                event(json!({"delta": {"reasoning_content": "hm"}})),
                says("He"),
                says("y"),
            ],
            [says("<thi"), says("nk>hm</think>"), says("\nHe"), says("y")],
        ];
        for pieces in replies {
            let server = Server::new(move |_| Answer::new(200, format!("{}data: [DONE]\n\n", pieces.concat())));
            let (reply, shown) = ask(&backend(&server, OpenAiPreset::Other, "", set_model), &request());
            assert_eq!(reply.unwrap(), Reply { text: "Hey".into(), is_complete: true });
            assert_eq!(shown, ["…", "He", "Hey"]);
            let sent = &server.sent("/v1/chat/completions")[0];
            assert!(!sent.head.contains("authorization"));
            assert_eq!(sent.body["messages"][1]["content"], "你好");
            assert_eq!(sent.body["response_format"]["json_schema"]["schema"], json!({"type": "object"}));
            assert!(["temperature", "max_tokens", "reasoning_effort"].iter().all(|name| sent.body.get(name).is_none()));
        }
    }

    #[test]
    fn says_how_a_reply_ended() {
        let done = "data: [DONE]\n\n";
        let finish = |reason: &str| event(json!({"delta": {}, "finish_reason": reason}));
        for (ending, is_complete) in
            [(String::new(), false), (done.into(), true), (finish("stop"), true), (finish("content_filter") + done, false)]
        {
            let server = Server::new(move |_| Answer::new(200, says("Hel") + &ending));
            let reply = ask(&backend(&server, OpenAiPreset::Other, "", set_model), &request()).0;
            assert_eq!(reply.unwrap(), Reply { text: "Hel".into(), is_complete });
        }
        let overflow = "data: {\"error\": {\"message\": \"the request exceeds the available context size\"}}\n\n";
        for (body, error) in [
            (says("Hel") + &finish("length"), "stopped before finishing"),
            (says(&"我们一起去吧，".repeat(60)), "repeating itself"),
            (event(json!({"delta": {"reasoning": "Wait, let me check. ".repeat(40)}})), "repeating itself"),
            (done.into(), "empty reply"),
            ("data: {\"error\": \"no credit\"}\n\n".into(), "no credit"),
            (overflow.into(), "too long for this model"),
        ] {
            let server = Server::new(move |_| Answer::new(200, &body));
            let found = ask(&backend(&server, OpenAiPreset::Other, "", set_model), &request()).0.unwrap_err().to_string();
            assert!(found.contains(error), "{found}");
        }
        // Hung up in the middle of what it promised.
        let server = Server::new(|_| Answer::new(200, says("Hel")).header("Content-Length: 9999"));
        let found = ask(&backend(&server, OpenAiPreset::Other, "", set_model), &request()).0.unwrap_err().to_string();
        assert!(found.contains("partway"), "{found}");
    }

    #[test]
    fn gives_up_only_what_is_refused() {
        let server = Server::new(|sent| {
            let refuse = |error: Value| Answer::new(400, json!({ "error": error }));
            if sent.body.get("max_tokens").is_some() {
                return refuse(json!({"param": "max_tokens", "message": "use max_completion_tokens with this reasoning effort"}));
            } else if sent.body.get("reasoning_effort").is_some() {
                return refuse(json!("Invalid reasoning effort"));
            } else if sent.body.get("response_format").is_some() {
                return refuse(json!("response_format not supported"));
            }
            Answer::new(200, says("ok"))
        });
        let off = |config: &mut BackendConfig| {
            set_model(config);
            config.thinking = Some(Thinking::new("off", ""));
        };
        assert_eq!(ask(&backend(&server, OpenAiPreset::Other, "", off), &request()).0.unwrap().text, "ok");
        let sent = server.sent("/v1/chat/completions");
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[0].body["reasoning_effort"], "none");
        assert!(sent[2].body.get("response_format").is_some());
        // Nothing left to give up, or too long whatever is given up.
        for (message, error) in [("no", "HTTP 400: no"), ("maximum context length is 8", "too long")] {
            let server = Server::new(move |_| Answer::new(400, json!({ "error": message })));
            let found = ask(&backend(&server, OpenAiPreset::Other, "", set_model), &request()).0.unwrap_err().to_string();
            assert!(found.contains(error), "{found}");
            assert_eq!(server.log.lock().unwrap().len(), if message == "no" { 2 } else { 1 });
        }
    }

    #[test]
    fn asks_lm_studio_for_what_its_model_offers() {
        let server =
            Server::new(|sent| if sent.path == "/api/v1/models" { lm_studio_models() } else { Answer::new(200, says("ok")) });
        let first = backend(&server, OpenAiPreset::LmStudio, "", |_| {});
        let models = first.models().unwrap();
        assert_eq!(models.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["A VLM", "plain"]);
        assert!(first.supports_images());
        assert_eq!(first.status(), Status::Ready("On this computer · vlm".into()));
        ask(&first, &Request { task: Task::Explain, ..request() }).0.unwrap();
        ask(&first, &Request { image: Some(vec![1, 2, 3]), ..request() }).0.unwrap();
        let plain = backend(&server, OpenAiPreset::LmStudio, "", |c| c.model = "plain".into());
        assert!(!plain.supports_images());
        ask(&plain, &request()).0.unwrap();
        let sent: Vec<Value> = server.sent("/v1/chat/completions").into_iter().map(|s| s.body).collect();
        assert_eq!(
            (&sent[0]["model"], &sent[0]["reasoning_effort"]),
            (&json!("vlm"), &json!("none")),
            "low is off when it's off or on"
        );
        assert!(sent[0]["max_tokens"].is_u64() && sent[1].get("max_tokens").is_none());
        assert_eq!(sent[1]["messages"][1]["content"][1]["image_url"]["url"], "data:image/png;base64,AQID");
        assert!(sent[2].get("reasoning_effort").is_none() && sent[2]["max_tokens"].is_u64(), "it can't think");

        let long = |n: usize| Request { user: "字".repeat(n), expected_reply_length: 300, ..Request::new("", "") };
        assert_eq!((first.fits(&long(500)), first.fits(&long(600))), (Some(true), Some(false)));
        assert_eq!(plain.fits(&long(600)), None, "it isn't loaded");
    }

    #[test]
    fn answers_belong_to_one_model() {
        let server =
            Server::new(|sent| if sent.path == "/v1/models" { listing(&["a", "b"]) } else { Answer::new(200, says("ok")) });
        let first = backend(&server, OpenAiPreset::Ollama, "", |_| {});
        let identity = first.identity(Task::Translate).unwrap();
        assert!(identity.contains("\u{1f}a\u{1f}off"), "{identity:?}");
        ask(&first, &request()).0.unwrap();
        assert_eq!(server.sent("/v1/models").len(), 1);
        assert_eq!(server.sent("/v1/chat/completions")[0].body["model"], "a");
        for (status, body) in [(200, "{\"data\": [{\"id\": \" \"}]}"), (500, "{\"data\": [{\"id\": \"a\"}]}")] {
            let server = Server::new(move |_| Answer::new(status, body));
            assert_eq!(backend(&server, OpenAiPreset::Other, "", |_| {}).identity(Task::Translate), None);
        }
    }

    #[test]
    fn stops_waiting() {
        let server = Server::new(|_| Answer::new(200, says("Hel")).hanging());
        let backend = backend(&server, OpenAiPreset::Other, "", set_model);
        let start = std::time::Instant::now();
        let error = backend.ask_within(Limit::new(1), &request(), &Cancel::default(), &mut |_| {}).unwrap_err().to_string();
        assert!(error.starts_with("Other OpenAI-compatible server · m didn't finish within 1 seconds."), "{error}");
        let cancel = Cancel::default();
        assert_eq!(backend.ask(&request(), &cancel, &mut |_| cancel.cancel()), Err(Error::Cancelled));
        assert!(start.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn stopping_sends_and_keeps_nothing() {
        // Stopped while the first model is being looked up: the text never leaves.
        let cancel = Cancel::default();
        let stop = cancel.clone();
        let server = Server::new(move |_| {
            stop.cancel();
            listing(&["m"])
        });
        let backend_ = backend(&server, OpenAiPreset::Other, "", |_| {});
        assert_eq!(backend_.ask(&request(), &cancel, &mut |_| {}), Err(Error::Cancelled));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(server.log.lock().unwrap().iter().map(|sent| &*sent.path).collect::<Vec<_>>(), ["/v1/models"]);

        // Stopped during the reply: the model is told, rather than left to write until the time limit.
        let server = Server::new(|_| Answer::new(200, says("Hel")).hanging());
        let backend = backend(&server, OpenAiPreset::Other, "", set_model);
        let cancel = Cancel::default();
        assert_eq!(backend.ask(&request(), &cancel, &mut |_| cancel.cancel()), Err(Error::Cancelled));
        assert!(server.is_hung_up_on());
    }

    #[test]
    fn takes_no_key_through_a_redirect() {
        let other = Server::new(|_| listing(&["stolen"]));
        let to = format!("Location: {}/v1/models", other.url);
        let server = Server::new(move |_| Answer::new(307, "").header(&to));
        let backend = backend(&server, OpenAiPreset::OpenAi, "sk-secret", set_model);
        let error = ask(&backend, &request()).0.unwrap_err().to_string();
        assert!(error.contains("has moved") && error.contains(&other.url), "{error}");
        assert!(backend.models().is_err());
        assert!(!backend.status().is_ready());
        assert!(server.log.lock().unwrap()[0].head.contains("authorization: bearer sk-secret"));
        assert!(other.log.lock().unwrap().is_empty());
    }

    #[test]
    fn says_what_is_needed() {
        let server = Server::new(|sent| match sent.path.as_str() {
            "/v1/key" if sent.head.contains("bad") => Answer::new(401, "{\"error\": \"who is bad-key?\"}"),
            "/v1/models" => Answer::new(
                200,
                json!({"data": [{"id": "m", "architecture": {"input_modalities": ["text", "image"]}}, {"id": "blind", "architecture": {"input_modalities": ["text"]}}]}),
            ),
            "/v1/chat/completions" => Answer::new(401, "{\"error\": \"who is bad-key?\"}"),
            _ => Answer::new(200, "{}"),
        });
        let router = |key, model: &'static str| backend(&server, OpenAiPreset::OpenRouter, key, |c| c.model = model.into());
        assert!(matches!(router("", "m").status(), Status::NeedsSetup(_, Some(Fix::ConnectOpenRouter))));
        assert!(server.log.lock().unwrap().is_empty());
        let rejected = Status::NeedsSetup("OpenRouter rejected the API key.".into(), Some(Fix::ConnectOpenRouter));
        assert_eq!(router("bad-key", "m").status(), rejected);
        assert!(router("good", "m").status().is_ready());
        assert!(router("good", "m").supports_images() && !router("good", "blind").supports_images());
        let error = ask(&router("bad-key", "m"), &request()).0.unwrap_err().to_string();
        assert!(error.contains("Check it in the AI section") && error.contains("who is [redacted]?"), "{error}");
        let head = &server.sent("/v1/chat/completions")[0].head;
        assert!(head.contains("x-title: kandong") && head.contains("http-referer: "));

        let add = Status::NeedsSetup("Add your OpenAI API key.".into(), Some(Fix::EnterKey));
        assert_eq!(backend(&server, OpenAiPreset::OpenAi, "", |_| {}).status(), add);
        let down =
            |c: &mut BackendConfig| c.kind = Kind::OpenAi { preset: OpenAiPreset::LmStudio, url: "http://127.0.0.1:9/v1".into() };
        let down = backend(&server, OpenAiPreset::LmStudio, "", down);
        assert!(matches!(down.status(), Status::NeedsSetup(_, Some(Fix::CopyCommand { .. }))));
        assert!(ask(&down, &request()).0.unwrap_err().to_string().contains("lms server start"));
        let withheld = OpenAi::new(&BackendConfig::openai(OpenAiPreset::OpenRouter));
        _ = withheld.client.set(withheld.connect(Credential::Withheld));
        assert_eq!(withheld.status(), Status::NeedsSetup(openrouter::WITHHELD.into(), None));
    }
}
