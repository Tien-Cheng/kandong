//! The Backend: any OpenAI-compatible API, such as Ollama, LM Studio or OpenRouter.
//!
//! The prompts are KandongKit's (`Prompts.swift`), to be replaced by the Core's once it has them (ADR 0013).

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::workspace::Term;

#[derive(Clone, Deserialize)]
pub struct Backend {
    /// The API's base, e.g. `http://localhost:11434/v1`.
    url: String,
    pub model: String,
}

pub struct Request {
    system: String,
    user: String,
}

const LEARN: &str = "You help an English-speaking learner read Chinese text they came across.

translation: natural, idiomatic English as a native speaker would say it. You MUST write it in English. Keep \
every non-Chinese fragment exactly as written (English words, @mentions, hashtags, URLs, numbers). \
Use the user's Terms exactly when their Chinese appears. Match the tone (casual chat stays casual).
Reply with one JSON object and nothing else: {\"translation\": string}";

const REVERSE: &str = "You help an English-speaking learner say things in Chinese. Translate the user's English into \
natural Simplified Chinese as a native speaker would write it, matching the user's tone. \
Keep @mentions, hashtags and URLs unchanged. Use the user's Terms exactly. \
If the text already mixes in some Chinese, keep that Chinese and translate the rest, so the \
whole reply reads as natural Chinese. \
Reply with one JSON object and nothing else: {\"chinese\": string, \"note\": string}. \
note: one short sentence in English on how formal or casual it sounds, or a common alternative \
phrasing; \"\" if nothing useful. You MUST write the note in English.";

const EXPLAIN: &str = "You are a patient Chinese teacher for an English-speaking adult learner. Explain the Chinese \
text the user gives, in English, using Markdown. Be concise and concrete; skip anything obvious. \
Cover, as relevant:
- **Structure**: how the sentence is built, chunk by chunk.
- **Grammar**: particles and patterns (了/过/着, 把/被, 是…的, complements, measure words) — what they do here.
- **Words**: notable words or idioms, with pinyin, nuance and a short example.
- **Register**: how formal or casual it is, and anything a native would read between the lines.
Write pinyin with tone marks. Keep non-Chinese fragments as they are; don't explain them. \
You MUST respond in English.";

fn steering(context: &str, terms: &[Term]) -> String {
    let mut user = String::new();
    if !context.is_empty() {
        user += &format!("About me:\n{context}\n\n");
    }
    if !terms.is_empty() {
        user += "My Terms (always translate these this way):\n";
        for Term { chinese, english, note } in terms {
            user += &format!("- {chinese} → {english}");
            user += &if note.is_empty() { "\n".into() } else { format!(" ({note})\n") };
        }
        user.push('\n');
    }
    user
}

pub fn learn(text: &str, context: &str, terms: &[Term]) -> Request {
    Request { system: LEARN.into(), user: format!("{}Text:\n{text}", steering(context, terms)) }
}

pub fn reverse(text: &str, context: &str, terms: &[Term]) -> Request {
    Request { system: REVERSE.into(), user: format!("{}English:\n{text}", steering(context, terms)) }
}

pub fn explain(text: &str, translation: &str, context: &str, terms: &[Term]) -> Request {
    let mut user = format!("{}Text:\n{text}", steering(context, terms));
    if !translation.is_empty() {
        user += &format!("\n\nTranslation (for reference):\n{translation}");
    }
    Request { system: EXPLAIN.into(), user }
}

/// A field of the JSON object in a reply, which may have other text around it.
pub fn field(reply: &str, name: &str) -> Result<String, String> {
    let text = visible(reply);
    let object = text.find('{').zip(text.rfind('}')).and_then(|(start, end)| text.get(start..=end));
    let value: Option<Value> = object.and_then(|json| serde_json::from_str(json).ok());
    value
        .and_then(|v| Some(v.get(name)?.as_str()?.to_owned()))
        .ok_or_else(|| format!("The model's reply wasn't in the form asked for: {}", text.chars().take(200).collect::<String>()))
}

/// The reply without the `<think>…</think>` some local models emit, finished or not.
pub fn visible(reply: &str) -> String {
    let mut text = reply.to_owned();
    while let Some(open) = text.find("<think>") {
        let end = text[open..].find("</think>").map_or(text.len(), |at| open + at + "</think>".len());
        text.replace_range(open..end, "");
    }
    text.trim().to_owned()
}

impl Backend {
    /// `None` when the user hasn't set one up: the Reading works without.
    pub fn load(folder: &Path) -> Result<Option<Self>, String> {
        match std::fs::read_to_string(folder.join("backend.json")) {
            Ok(text) => serde_json::from_str(&text).map(Some).map_err(|e| format!("backend.json can't be read: {e}")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("backend.json can't be read: {error}")),
        }
    }

    /// Blocks until the reply is whole, which it returns, giving `on_text` what has arrived so far.
    pub fn ask(&self, request: &Request, mut on_text: impl FnMut(&str)) -> Result<String, String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            // A local model may have to load first.
            .timeout_global(Some(Duration::from_secs(300)))
            .build()
            .into();
        let url = format!("{}/chat/completions", self.url.trim_end_matches('/'));
        let mut post = agent.post(url).header("Content-Type", "application/json");
        if let Some(key) = key() {
            post = post.header("Authorization", format!("Bearer {key}"));
        }
        let body = json!({
            "model": self.model,
            "stream": true,
            "messages": [{"role": "system", "content": request.system}, {"role": "user", "content": request.user}],
        });
        let mut response = post.send(body.to_string()).map_err(|e| format!("Can't reach {}: {e}", self.url))?;
        if !response.status().is_success() {
            let body = response.body_mut().read_to_string().unwrap_or_default();
            return Err(format!("{} answered {}: {}", self.model, response.status(), body.chars().take(300).collect::<String>()));
        }
        read_stream(BufReader::new(response.into_body().into_reader()), &mut on_text)
    }
}

/// Server-sent events, until `[DONE]` or the end.
fn read_stream(stream: impl BufRead, on_text: &mut impl FnMut(&str)) -> Result<String, String> {
    let mut reply = String::new();
    for line in stream.lines() {
        let line = line.map_err(|e| format!("The reply was cut off: {e}"))?;
        let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
        if data == "[DONE]" {
            break;
        }
        let Ok(event) = serde_json::from_str::<Value>(data) else { continue };
        if let Some(error) = event.get("error") {
            return Err(error["message"].as_str().map_or_else(|| error.to_string(), str::to_owned));
        }
        if let Some(text) = event["choices"][0]["delta"]["content"].as_str().filter(|t| !t.is_empty()) {
            reply += text;
            on_text(&reply);
        }
    }
    if visible(&reply).is_empty() { Err("The model sent an empty reply.".into()) } else { Ok(reply) }
}

/// From the environment, or the desktop's keyring. Local servers need none.
fn key() -> Option<String> {
    let clean = |key: String| Some(key.trim().to_owned()).filter(|k| !k.is_empty());
    if let Some(key) = std::env::var("KANDONG_API_KEY").ok().and_then(clean) {
        return Some(key);
    }
    let found = Command::new("secret-tool").args(["lookup", "app", "kandong"]).output().ok()?;
    String::from_utf8(found.stdout).ok().and_then(clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_replies() {
        let reply = "<think>{\"translation\": \"no\"}</think>```json\n{\"translation\": \"Hi {there}\"}\n```";
        assert_eq!(field(reply, "translation").unwrap(), "Hi {there}");
        assert!(field("sorry", "translation").is_err());
        assert!(field("} {", "translation").is_err());
        assert_eq!(visible("a<think>b"), "a");
    }

    #[test]
    fn reads_streams() {
        let stream = "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n: ping\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"你\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"好\"}}]}\n\ndata: {\"choices\":[]}\n\ndata: [DONE]\n";
        let mut seen = vec![];
        assert_eq!(read_stream(stream.as_bytes(), &mut |t: &str| seen.push(t.to_owned())).unwrap(), "你好");
        assert_eq!(seen, ["你", "你好"]);
        assert_eq!(
            read_stream("data: {\"error\":{\"message\":\"no credit\"}}\n".as_bytes(), &mut |_: &str| {}).unwrap_err(),
            "no credit"
        );
        assert!(read_stream("".as_bytes(), &mut |_: &str| {}).is_err());
    }
}
