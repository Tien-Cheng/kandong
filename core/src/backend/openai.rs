//! Any server speaking OpenAI's `/chat/completions` API: LM Studio, Ollama, hosted APIs.

use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use reqwest::{Client, RequestBuilder, Response, Url};
use serde_json::{Value, json};

use super::config::{OpenAiConfig, Preset, Vision};
use super::lm_studio::{self, Model};
use super::reasoning::{self, is_repeating};
use super::{Backend, BackendError, Cancel, Ending, Event, Fix, Status, http};
use crate::replies::BadReply;
use crate::request::{ReadingMode, Request, Task};

const CHECK_URL: &str = "Check the server URL in Settings.";
/// More than any event of a reply; only something that isn't one is longer.
const LONGEST_LINE: usize = 1 << 20;
/// More than any reply, in bytes; only a server gone wrong sends more.
const LONGEST_REPLY: usize = 1 << 20;

pub struct OpenAiBackend {
    config: OpenAiConfig,
    api_key: Option<String>,
    time_limit: Option<Duration>,
}

impl OpenAiBackend {
    pub fn new(config: OpenAiConfig, api_key: Option<String>) -> Self {
        let api_key = api_key.map(|key| key.trim().to_owned()).filter(|key| !key.is_empty());
        Self { config, api_key, time_limit: None }
    }

    /// Replaces the time a request may take, which otherwise depends on the request.
    pub fn with_time_limit(self, limit: Duration) -> Self {
        Self { time_limit: Some(limit), ..self }
    }

    fn base_url(&self) -> &str {
        self.config.settings.base_url.trim().trim_end_matches('/')
    }

    fn is_lm_studio(&self) -> bool {
        self.config.preset == Preset::LmStudio
    }

    fn unavailable(&self, hint: &str) -> BackendError {
        BackendError::ServerUnavailable { name: self.config.name.clone(), url: self.base_url().into(), hint: hint.into() }
    }

    fn start_hint(&self) -> &'static str {
        if self.is_lm_studio() { lm_studio::START_HINT } else { "Is the server running?" }
    }

    fn url(&self, path: &str) -> Result<Url, BackendError> {
        let url = Url::parse(&format!("{}{path}", self.base_url())).map_err(|_| self.unavailable(CHECK_URL))?;
        if matches!(url.scheme(), "http" | "https") { Ok(url) } else { Err(self.unavailable(CHECK_URL)) }
    }

    fn client(&self) -> Result<Client, BackendError> {
        http::client(&self.url("")?).map_err(|error| BackendError::Failed(error.to_string()))
    }

    fn authorized(&self, request: RequestBuilder) -> RequestBuilder {
        match &self.api_key {
            Some(key) => request.bearer_auth(key),
            None => request,
        }
    }

    async fn send(&self, request: RequestBuilder) -> Result<Response, BackendError> {
        self.authorized(request).send().await.map_err(|error| {
            if error.is_builder() {
                BackendError::Failed(format!("{}'s API key has characters that can't be sent.", self.config.name))
            } else {
                self.unavailable(self.start_hint())
            }
        })
    }

    /// The model ids the server offers (LM Studio: chat models, loaded ones first).
    async fn available_models(&self, client: &Client) -> Result<Vec<String>, BackendError> {
        if self.is_lm_studio() {
            return Ok(lm_studio::models(client, self.base_url()).await?.into_iter().map(|model| model.id).collect());
        }
        let reply = self.send(client.get(self.url("/models")?).timeout(Duration::from_secs(5))).await?;
        let status = reply.status();
        let body = http::text(reply).await.map_err(|_| self.unavailable(self.start_hint()))?;
        if !status.is_success() {
            return Err(BackendError::Http { status: status.as_u16(), body });
        }
        let list: Value = serde_json::from_str(&body).unwrap_or_default();
        Ok(list["data"].as_array().into_iter().flatten().filter_map(|model| Some(model["id"].as_str()?.into())).collect())
    }

    /// The configured model, or the first the server offers.
    async fn model(&self, client: &Client, lm_studio: Option<&[Model]>) -> Result<String, BackendError> {
        if !self.config.settings.model.is_empty() {
            return Ok(self.config.settings.model.clone());
        }
        let first = match lm_studio {
            Some(models) => models.first().map(|model| model.id.clone()),
            None => self.available_models(client).await?.into_iter().next(),
        };
        first.ok_or_else(|| BackendError::NoModel {
            name: self.config.name.clone(),
            hint: if self.is_lm_studio() {
                "Download a model in LM Studio, e.g. Qwen3 or Gemma 3.".into()
            } else {
                "Set a model name in Settings.".into()
            },
        })
    }

    /// Thinking models can reason for minutes and a stuck one never stops, so this is a hard limit, with
    /// more time for longer texts.
    fn deadline(&self, request: &Request) -> Duration {
        let least = if request.task == Task::Explain { 180 } else { 90 };
        self.time_limit.unwrap_or(Duration::from_secs(least + request.expected_reply_length as u64 / 20))
    }

    /// The thinking level for this request's task, fitted to what an LM Studio model offers.
    fn options(&self, request: &Request, model: &str, lm_studio: Option<&[Model]>) -> Options {
        let reasoning = self.config.reasoning();
        let wanted = reasoning.level(request.task);
        let options = |level: &str, wont_think: bool| Options {
            uses_schema: request.schema.is_some(),
            effort: reasoning::effort(level).map(str::to_owned),
            wont_think,
        };
        match lm_studio.and_then(|models| models.iter().find(|known| known.id == model)) {
            None => options(wanted, wanted == "off"),
            Some(Model { reasoning_options: None, .. }) => options(wanted, false),
            Some(Model { reasoning_options: Some(allowed), .. }) if allowed.is_empty() => options("", true),
            Some(Model { reasoning_options: Some(allowed), .. }) => {
                let level = reasoning::resolve(wanted, allowed);
                options(level, level == "off")
            }
        }
    }

    async fn answer(&self, request: &Request, cancel: &Cancel, on_event: &mut dyn FnMut(Event)) -> Result<Ending, BackendError> {
        let client = self.client()?;
        let lm_studio = if self.is_lm_studio() { Some(lm_studio::models(&client, self.base_url()).await) } else { None };
        let lm_studio = match lm_studio {
            // Without a model there is nothing to ask for; with one, LM Studio needn't list them.
            Some(Err(error)) if self.config.settings.model.is_empty() => return Err(error),
            models => models.and_then(Result::ok),
        };
        let model = self.model(&client, lm_studio.as_deref()).await?;
        let mut options = self.options(request, &model, lm_studio.as_deref());
        loop {
            let sent = client.post(self.url("/chat/completions")?).json(&body(request, &model, &options));
            let reply = self.send(sent).await?;
            let status = reply.status().as_u16();
            if reply.status().is_success() {
                let name = format!("{} · {model}", self.config.name);
                return self.read(reply, Reply::new(request, name, cancel), on_event).await;
            }
            let body = http::text(reply).await.unwrap_or_default();
            if [400, 413, 422, 500].contains(&status) && is_context_overflow(&body) {
                return Err(BackendError::ContextTooLong);
            }
            // Some servers reject `reasoning_effort` or `response_format`; again without the one they named.
            if [400, 422].contains(&status) && options.effort.is_some() && refuses_effort(&body) {
                options.effort = None;
                options.wont_think = false;
            } else if [400, 422].contains(&status) && options.uses_schema {
                options.uses_schema = false;
            } else {
                return Err(BackendError::Http { status, body });
            }
        }
    }

    /// Passes on a reply's server-sent events.
    async fn read(
        &self,
        mut response: Response,
        mut reply: Reply<'_>,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Ending, BackendError> {
        let mut waiting: Vec<u8> = vec![];
        loop {
            let chunk = response.chunk().await;
            let chunk = chunk.map_err(|_| BackendError::Failed(format!("The connection to {} was lost.", self.config.name)))?;
            let Some(chunk) = chunk else { break };
            let mut rest = &chunk[..];
            while let Some(end) = rest.iter().position(|byte| *byte == b'\n') {
                waiting.extend_from_slice(&rest[..end]);
                rest = &rest[end + 1..];
                if reply.take(&waiting, on_event)? {
                    return Ok(reply.ending(true));
                }
                waiting.clear();
            }
            waiting.extend_from_slice(rest);
            if waiting.len() > LONGEST_LINE {
                return Err(BadReply(format!("{} sent an oversized stream event.", self.config.name)).into());
            }
        }
        let is_done = reply.take(&waiting, on_event)?;
        Ok(reply.ending(is_done))
    }
}

impl Backend for OpenAiBackend {
    fn label(&self) -> String {
        let OpenAiConfig { name, settings, .. } = &self.config;
        if settings.model.is_empty() { name.clone() } else { format!("{name} · {}", settings.model) }
    }

    fn reading_mode(&self) -> ReadingMode {
        self.config.reading_mode()
    }

    fn supports_images(&self, cancel: &Cancel) -> bool {
        match self.config.settings.vision {
            Vision::Yes => true,
            Vision::No => false,
            Vision::Auto if self.is_lm_studio() => http::run(cancel, async {
                let client = self.client()?;
                let models = lm_studio::models(&client, self.base_url()).await?;
                let model = self.model(&client, Some(&models)).await?;
                Ok(models.iter().any(|known| known.id == model && known.can_read_images))
            })
            .unwrap_or(false),
            Vision::Auto => false,
        }
    }

    fn status(&self, cancel: &Cancel) -> Status {
        let name = &self.config.name;
        let needs = |message: String| Status::NeedsSetup { message, fix: None };
        if self.config.preset.needs_key() && self.api_key.is_none() {
            return needs(format!("Add your {} API key.", self.config.preset.display_name()));
        }
        // Asks the server even when a model is configured, so a stopped server or a bad key shows up.
        match http::run(cancel, async { self.available_models(&self.client()?).await }) {
            Ok(models) => match Some(&self.config.settings.model).filter(|model| !model.is_empty()).or(models.first()) {
                Some(model) => Status::Ready { model: model.clone() },
                None if self.is_lm_studio() => needs("LM Studio has no models yet. Download one in LM Studio.".into()),
                None => needs(format!("{name} lists no models. Set a model name.")),
            },
            Err(BackendError::Http { status: 401 | 403, .. }) => needs(format!("{name} rejected the API key.")),
            Err(_) if self.is_lm_studio() => {
                Status::NeedsSetup { message: "LM Studio's server isn't running.".into(), fix: Some(Fix::OpenLmStudio) }
            }
            Err(_) => needs(format!("{name} isn't reachable at {}.", self.config.settings.base_url)),
        }
    }

    fn respond(&self, request: &Request, cancel: &Cancel, on_event: &mut dyn FnMut(Event)) -> Result<Ending, BackendError> {
        let limit = self.deadline(request);
        http::run(cancel, async {
            let answer = tokio::time::timeout(limit, self.answer(request, cancel, on_event)).await;
            answer.unwrap_or_else(|_| Err(BackendError::TimedOut { name: self.label(), seconds: limit.as_secs() }))
        })
    }
}

/// What one request asks of the server beyond the prompt.
struct Options {
    uses_schema: bool,
    /// `reasoning_effort`, or none to leave it to the model.
    effort: Option<String>,
    /// Known not to think: it can't, or is told not to.
    wont_think: bool,
}

fn body(request: &Request, model: &str, options: &Options) -> Value {
    let user = match &request.image {
        None => json!(request.user),
        Some(png) => json!([
            {"type": "text", "text": request.user},
            {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{}", BASE64_STANDARD.encode(png))}},
        ]),
    };
    // No temperature or other sampling settings: LM Studio and Ollama apply each model's own recommended
    // ones, and overriding them (e.g. a low temperature on Qwen) makes models loop.
    let mut body = json!({
        "model": model,
        "stream": true,
        "messages": [{"role": "system", "content": request.system}, {"role": "user", "content": user}],
    });
    if let Some(effort) = &options.effort {
        body["reasoning_effort"] = json!(effort);
    }
    // Far more than any answer needs, so only a rambling model reaches it. Thinking counts towards it, so
    // a model that may think gets none, and nor does reading an image, whose length isn't known.
    if options.wont_think && request.image.is_none() {
        body["max_tokens"] = json!(request.expected_reply_length * 3 + 2048);
    }
    if let Some(schema) = request.schema.as_ref().filter(|_| options.uses_schema) {
        body["response_format"] =
            json!({"type": "json_schema", "json_schema": {"name": "result", "strict": true, "schema": schema}});
    }
    body
}

/// Whether an error is about `reasoning_effort`, in its `param` field or its message.
fn refuses_effort(body: &str) -> bool {
    let json: Value = serde_json::from_str(body).unwrap_or_default();
    if let Some(param) = json["error"]["param"].as_str() {
        return param == "reasoning_effort";
    }
    let text = body.to_lowercase();
    // The last is Ollama's, for a model that can't.
    ["reasoning_effort", "reasoning effort", "does not support thinking"].iter().any(|phrase| text.contains(phrase))
}

/// Servers word this differently: OpenAI "maximum context length" / context_length_exceeded, llama.cpp
/// "exceeds the available context size", LM Studio "context length of only N tokens".
fn is_context_overflow(message: &str) -> bool {
    let text = message.to_lowercase();
    let phrases = [
        "maximum context length",
        "context_length_exceeded",
        "exceeds the available context",
        "context length of only",
        "exceeds the context window",
        "too many tokens",
        "prompt is too long",
    ];
    phrases.iter().any(|phrase| text.contains(phrase))
}

/// A reply as its events come in.
struct Reply<'a> {
    request: &'a Request,
    cancel: &'a Cancel,
    name: String,
    text: String,
    /// The end of the model's thinking, enough to see it repeat.
    thinking: String,
    has_thought: bool,
    /// How much of `text` has come in since it was last checked for repetition.
    unchecked: usize,
    finish: Option<String>,
}

impl<'a> Reply<'a> {
    fn new(request: &'a Request, name: String, cancel: &'a Cancel) -> Self {
        Self {
            request,
            cancel,
            name,
            text: String::new(),
            thinking: String::new(),
            has_thought: false,
            unchecked: 0,
            finish: None,
        }
    }

    /// Reads one line; true when it says the reply is done.
    fn take(&mut self, line: &[u8], on_event: &mut dyn FnMut(Event)) -> Result<bool, BackendError> {
        let Some(data) = line.strip_prefix(b"data:").map(<[u8]>::trim_ascii) else { return Ok(false) };
        if data == b"[DONE]" {
            return Ok(true);
        }
        let Ok(event) = serde_json::from_slice::<Value>(data) else { return Ok(false) };
        if let Some(message) = event["error"]["message"].as_str().or(event["error"].as_str()) {
            return Err(if is_context_overflow(message) {
                BackendError::ContextTooLong
            } else {
                BackendError::Failed(message.into())
            });
        }
        let choice = &event["choices"][0];
        let delta = &choice["delta"];
        // LM Studio streams thinking as `reasoning_content`, Ollama as `reasoning`.
        let thought = delta["reasoning_content"].as_str().or(delta["reasoning"].as_str()).unwrap_or_default();
        if !thought.is_empty() {
            if !self.has_thought {
                self.has_thought = true;
                on_event(Event::Thinking);
                self.cancel.check()?;
            }
            self.thinking += thought;
            self.check(&self.thinking)?;
            let start = self.thinking.char_indices().rev().nth(999).map_or(0, |(at, _)| at);
            self.thinking.drain(..start);
        }
        let text = delta["content"].as_str().unwrap_or_default();
        if !text.is_empty() {
            on_event(Event::Text(text));
            self.cancel.check()?;
            self.text += text;
            if self.text.len() > LONGEST_REPLY {
                return Err(BackendError::CutOff { name: self.name.clone() });
            }
            self.unchecked += text.chars().count();
            // Reading an image copies whatever it shows, repeats and all; the time limit still applies.
            if self.request.image.is_none() && self.unchecked >= 64 {
                self.unchecked = 0;
                self.check(&self.text)?;
            }
        }
        match choice["finish_reason"].as_str() {
            Some("length") => return Err(BackendError::CutOff { name: self.name.clone() }),
            Some(reason) if !reason.is_empty() => self.finish = Some(reason.into()),
            _ => {}
        }
        Ok(false)
    }

    fn check(&self, text: &str) -> Result<(), BackendError> {
        if is_repeating(text, &self.request.user) { Err(BackendError::Repeating { name: self.name.clone() }) } else { Ok(()) }
    }

    fn ending(&self, is_done: bool) -> Ending {
        // Stopped for another reason (a content filter, say), or hung up without saying it was finished.
        let is_finished = self.finish.as_ref().map_or(is_done, |reason| reason == "stop");
        if is_finished { Ending::Finished } else { Ending::Incomplete }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_only_the_parameter_the_server_named() {
        let unrecognized = r#"{"error":{"message":"Unrecognized request argument supplied: reasoning_effort"}}"#;
        let schema = "response_format is not supported by this reasoning model";
        assert!(refuses_effort(unrecognized));
        assert!(refuses_effort("Invalid reasoning effort"));
        assert!(refuses_effort(r#"{"error":{"message":"\"gemma3\" does not support thinking","param":null}}"#));
        assert!(!refuses_effort(&json!({"error": {"param": "response_format", "message": schema}}).to_string()));
        assert!(!refuses_effort(schema));
    }
}
