//! LM Studio's own API, which says more about its models than the OpenAI-compatible one.

use std::time::Duration;

use reqwest::{Client, Url};
use serde_json::Value;

use super::{BackendError, http};
use crate::replies::BadReply;

pub const START_HINT: &str = "Open LM Studio and start the local server (Developer tab, or `lms server start`).";

/// A model downloaded in LM Studio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub can_read_images: bool,
    pub is_loaded: bool,
    /// The thinking levels it offers, e.g. ["off", "on"]; empty when it doesn't think, none when LM
    /// Studio doesn't say (before 0.4).
    pub reasoning_options: Option<Vec<String>>,
}

/// Chat-capable models, loaded ones first.
pub async fn models(client: &Client, base_url: &str) -> Result<Vec<Model>, BackendError> {
    let mut models = match get(client, base_url, "/api/v1/models").await.and_then(|reply| read(&reply)) {
        // LM Studio before 0.4 only has the beta API.
        Err(BackendError::Http { status: 404, .. } | BackendError::BadReply(_)) => {
            read_beta(&get(client, base_url, "/api/v0/models").await?)
        }
        models => models?,
    };
    models.sort_by_key(|model| !model.is_loaded);
    Ok(models)
}

fn read(reply: &Value) -> Result<Vec<Model>, BackendError> {
    let models = reply["models"].as_array().ok_or_else(|| BadReply("no model list".into()))?;
    let chat = models.iter().filter(|model| !is_embedding(model));
    let read = chat.filter_map(|model| {
        let options = model["capabilities"]["reasoning"]["allowed_options"].as_array();
        Some(Model {
            id: model["key"].as_str()?.to_owned(),
            can_read_images: model["type"] == "vlm" || model["capabilities"]["vision"] == true,
            is_loaded: model["loaded_instances"].as_array().is_some_and(|loaded| !loaded.is_empty()),
            reasoning_options: Some(options.into_iter().flatten().filter_map(|option| Some(option.as_str()?.into())).collect()),
        })
    });
    Ok(read.collect())
}

fn read_beta(reply: &Value) -> Vec<Model> {
    let models = reply["data"].as_array().into_iter().flatten().filter(|model| !is_embedding(model));
    let read = models.filter_map(|model| {
        Some(Model {
            id: model["id"].as_str()?.to_owned(),
            can_read_images: model["type"] == "vlm",
            is_loaded: model["state"] == "loaded",
            reasoning_options: None,
        })
    });
    read.collect()
}

fn is_embedding(model: &Value) -> bool {
    model["type"] == "embedding" || model["type"] == "embeddings"
}

async fn get(client: &Client, base_url: &str, path: &str) -> Result<Value, BackendError> {
    let unavailable =
        |hint: &str| BackendError::ServerUnavailable { name: "LM Studio".into(), url: base_url.into(), hint: hint.into() };
    let root = base_url.strip_suffix("/v1").unwrap_or(base_url);
    let url = Url::parse(&format!("{root}{path}")).map_err(|_| unavailable("Check the server URL."))?;
    let reply = client.get(url).timeout(Duration::from_secs(3)).send().await.map_err(|_| unavailable(START_HINT))?;
    let status = reply.status();
    let body = http::text(reply).await.map_err(|_| unavailable(START_HINT))?;
    let json: Option<Value> = serde_json::from_str(&body).ok();
    let message = json.as_ref().and_then(|json| json["error"]["message"].as_str().or(json["error"].as_str()));
    if !status.is_success() {
        return Err(BackendError::Http { status: status.as_u16(), body: message.unwrap_or(&body).into() });
    }
    // Older LM Studio answers an unknown endpoint with 200 and an error.
    if let Some(message) = message {
        let status = if message.to_lowercase().contains("unexpected endpoint") { 404 } else { 500 };
        return Err(BackendError::Http { status, body: message.into() });
    }
    json.ok_or_else(|| BadReply("LM Studio sent something that isn't JSON".into()).into())
}
