//! LM Studio's own API, which says more about its models than the OpenAI one and can download them.

use std::time::Duration;

use gtk::gio;
use gtk::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

use super::http::{self, Client, Failure};
use super::{Cancel, Error, Model};
use crate::settings::BackendConfig;

/// A model downloaded in LM Studio.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub id: String,
    pub name: String,
    pub reads_images: bool,
    pub is_loaded: bool,
    /// The thinking levels it offers; empty when it doesn't think, `None` when LM Studio doesn't say
    /// (before 0.4).
    pub thinking: Option<Vec<String>>,
    /// The context it is loaded with, in tokens.
    pub context: Option<u64>,
}

impl From<Info> for Model {
    fn from(info: Info) -> Self {
        let thinking_levels = match info.thinking {
            // All a model that can't think offers.
            Some(levels) if levels.is_empty() => vec!["off".into()],
            levels => levels.unwrap_or_default(),
        };
        Self { id: info.id, name: info.name, reads_images: Some(info.reads_images), thinking_levels }
    }
}

/// The chat models, loaded ones first.
pub fn models(client: &Client) -> Result<Vec<Info>, Failure> {
    let mut models: Vec<Info> = match read(client, client.get(&address(client, "/api/v1/models"), Duration::from_secs(3))) {
        Ok(json) if json["models"].is_array() => items(&json["models"]).filter_map(info).collect(),
        // LM Studio before 0.4 only has the beta API.
        Ok(_) | Err(Failure::Http { status: 404, .. }) | Err(Failure::Other(Error::BadReply(_))) => {
            let json = read(client, client.get(&address(client, "/api/v0/models"), Duration::from_secs(3)))?;
            items(&json["data"]).filter_map(old_info).collect()
        }
        Err(failure) => return Err(failure),
    };
    models.sort_by_key(|m| !m.is_loaded);
    Ok(models)
}

fn items(list: &Value) -> impl Iterator<Item = &Value> {
    list.as_array().into_iter().flatten()
}

fn info(item: &Value) -> Option<Info> {
    let id = item["key"].as_str()?.to_owned();
    let loaded = item["loaded_instances"].as_array().and_then(|l| l.first());
    (item["type"].as_str().unwrap_or("llm") == "llm").then(|| Info {
        name: item["display_name"].as_str().unwrap_or(&id).to_owned(),
        id,
        reads_images: item["capabilities"]["vision"] == true,
        is_loaded: loaded.is_some(),
        thinking: Some(
            items(&item["capabilities"]["reasoning"]["allowed_options"]).filter_map(|l| l.as_str().map(str::to_owned)).collect(),
        ),
        context: loaded.and_then(|l| l["config"]["context_length"].as_u64()),
    })
}

fn old_info(item: &Value) -> Option<Info> {
    let id = item["id"].as_str()?.to_owned();
    let kind = item["type"].as_str().unwrap_or("llm");
    ["llm", "vlm"].contains(&kind).then(|| Info {
        name: id.clone(),
        id,
        reads_images: kind == "vlm",
        is_loaded: item["state"] == "loaded",
        thinking: None,
        context: item["loaded_context_length"].as_u64(),
    })
}

/// "http://localhost:1234/v1" → "http://localhost:1234/api…".
fn address(client: &Client, path: &str) -> String {
    format!("{}{path}", client.url.strip_suffix("/v1").unwrap_or(&client.url))
}

/// Older LM Studio answers an unknown address with 200 and an error.
fn read(client: &Client, result: Result<Value, Failure>) -> Result<Value, Failure> {
    let json = result?;
    match http::error_message(&json) {
        Some(message) => {
            let status = if message.to_lowercase().contains("unexpected endpoint") { 404 } else { 500 };
            Err(client.failure(status, &message, None))
        }
        None => Ok(json),
    }
}

/// A model for this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recommended {
    /// LM Studio's, like "google/gemma-4-e4b".
    pub id: String,
    pub name: String,
    /// Roughly how much there is to download.
    pub bytes: u64,
}

#[derive(Deserialize)]
struct Catalog {
    version: u32,
    models: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    name: String,
    #[serde(rename = "minMemoryGB")]
    min_memory_gb: f64,
    #[serde(rename = "downloadGB")]
    download_gb: f64,
}

/// Comes with Kandong, for when there is no newer list to be had.
const BUNDLED: &str = include_str!("../../../models.json");
/// Kept there so that the list can change without a release.
const LATEST: &str = "https://raw.githubusercontent.com/Tien-Cheng/kandong/main/models.json";

/// The biggest model this computer has the memory and disk for. `None` when it has too little of
/// either for any.
pub fn recommended() -> Option<Recommended> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
    let space = gio::File::for_path(gtk::glib::home_dir())
        .query_filesystem_info(gio::FILE_ATTRIBUTE_FILESYSTEM_FREE, gio::Cancellable::NONE)
        .map(|info| info.attribute_uint64(gio::FILE_ATTRIBUTE_FILESYSTEM_FREE));
    let request = http::agent(false).get(LATEST).config().timeout_global(Some(Duration::from_secs(5))).build();
    let latest = request.call().ok().filter(|r| r.status() == 200).and_then(|mut r| r.body_mut().read_to_string().ok());
    recommend(&catalog(latest.as_deref()), total_memory(&meminfo)?, space.ok())
}

/// `latest` if it is in the form this version reads, else the bundled one.
fn catalog(latest: Option<&str>) -> Catalog {
    let bundled: Catalog = serde_json::from_str(BUNDLED).expect("a test reads it");
    let latest = latest.and_then(|text| serde_json::from_str::<Catalog>(text).ok());
    latest.filter(|c| c.version == bundled.version && !c.models.is_empty()).unwrap_or(bundled)
}

/// In GB of 1024³ bytes.
fn total_memory(meminfo: &str) -> Option<f64> {
    let line = meminfo.lines().find_map(|line| line.strip_prefix("MemTotal:"))?;
    Some(line.trim().trim_end_matches(" kB").parse::<f64>().ok()? / 1_048_576.0)
}

fn recommend(catalog: &Catalog, memory_gb: f64, free_bytes: Option<u64>) -> Option<Recommended> {
    let fits = |m: &&Entry| {
        // The kernel and built-in graphics keep some to themselves: 16 GB is often reported as under 15.
        m.min_memory_gb * 0.9 <= memory_gb && free_bytes.is_none_or(|free| free as f64 / 1e9 >= m.download_gb + 2.0)
    };
    let best = catalog.models.iter().filter(fits).max_by(|a, b| a.min_memory_gb.total_cmp(&b.min_memory_gb))?;
    Some(Recommended { id: best.id.clone(), name: best.name.clone(), bytes: (best.download_gb * 1e9) as u64 })
}

/// Downloads `model` into LM Studio and loads it, so one too big for this computer fails here and not
/// in a Lookup. The fraction stays at 1 while it loads. Cancelling only stops the wait: LM Studio has
/// no way to be told to stop, and carries on.
pub fn download(config: &BackendConfig, model: &str, cancel: &Cancel, on_progress: &mut dyn FnMut(f64)) -> Result<(), Error> {
    let client = super::openai::OpenAi::new(config).client()?.clone();
    download_from(&client, model, Duration::from_secs(1), cancel, on_progress)
}

fn download_from(
    client: &Client,
    model: &str,
    pause: Duration,
    cancel: &Cancel,
    on_progress: &mut dyn FnMut(f64),
) -> Result<(), Error> {
    on_progress(0.0);
    let body = json!({ "model": model });
    let started = match read(client, client.post(&address(client, "/api/v1/models/download"), &body, Duration::from_secs(30))) {
        Err(Failure::Http { status: 404, .. }) => {
            return Err(Error::Failed(format!(
                "This version of LM Studio can't download models for Kandong. Update it to 0.4 or later, or search for {model} in LM Studio and download it there."
            )));
        }
        started => started?,
    };
    if started["status"] != "already_downloaded" {
        let job = started["job_id"].as_str().ok_or_else(|| Error::BadReply("LM Studio didn't start the download.".into()))?;
        let status = address(client, &format!("/api/v1/models/download/status/{job}"));
        loop {
            cancel.check()?;
            let json = read(client, client.get(&status, Duration::from_secs(10)))?;
            match json["status"].as_str().unwrap_or("nothing") {
                "completed" => break,
                "downloading" | "queued" | "pending" | "paused" => {
                    let total = json["total_size_bytes"].as_f64().filter(|t| *t > 0.0);
                    on_progress(total.map_or(0.0, |t| (json["downloaded_bytes"].as_f64().unwrap_or(0.0) / t).clamp(0.0, 1.0)));
                }
                "failed" => {
                    let why = http::error_message(&json).unwrap_or_else(|| "LM Studio didn't say why.".into());
                    return Err(Error::Failed(format!("The download failed: {why}")));
                }
                other => return Err(Error::BadReply(format!("LM Studio reported the download as {other}."))),
            }
            std::thread::sleep(pause);
        }
    }
    on_progress(1.0);
    let (there, url) = (client.clone(), address(client, "/api/v1/models/load"));
    let loaded = http::cancellable(cancel, move || read(&there, there.post(&url, &body, Duration::from_secs(300))))?;
    match loaded {
        Err(Failure::Http { body, .. }) if is_out_of_memory(&body) => Err(Error::Failed(format!(
            "This computer doesn't have enough free memory to load {model}. Close some apps, or unload other models in LM Studio, then try again."
        ))),
        loaded => Ok(loaded.map(|_| ())?),
    }
}

fn is_out_of_memory(body: &str) -> bool {
    let text = body.to_lowercase();
    ["insufficient", "not enough memory", "out of memory", "system resources", "guardrail"].iter().any(|w| text.contains(w))
}

#[cfg(test)]
mod tests {
    use super::super::http::stand_in::{Answer, Server};
    use super::*;
    use crate::settings::OpenAiPreset;

    fn client(server: &Server) -> Client {
        Client::new(&BackendConfig::openai(OpenAiPreset::LmStudio), &format!("{}/v1", server.url), "", vec![], "")
    }

    #[test]
    fn recommends_by_memory_and_disk() {
        let catalog = catalog(Some("{\"version\": 2, \"models\": []}"));
        assert_eq!(catalog.models.len(), 2, "the bundled list stands in for one from the future");
        let pick = |memory, free| recommend(&catalog, memory, free).map(|r| r.id);
        let (small, big) = (Some("google/gemma-4-e4b".to_owned()), Some("google/gemma-4-12b".to_owned()));
        assert_eq!(pick(7.6, None), None);
        assert_eq!(pick(total_memory("MemTotal:       15728640 kB\nMemFree: 1 kB").unwrap(), None), small);
        assert_eq!(pick(31.0, None), big);
        assert_eq!(pick(31.0, Some(3_000_000_000)), None);
        assert_eq!(recommend(&catalog, 16.0, None).unwrap().bytes, 6_900_000_000);
    }

    #[test]
    fn downloads_then_loads() {
        let polls = std::sync::atomic::AtomicU64::new(0);
        let server = Server::new(move |sent| match sent.path.as_str() {
            "/api/v1/models/download" if sent.body["model"] == "here" => {
                Answer::new(200, json!({"status": "already_downloaded"}))
            }
            "/api/v1/models/download" => Answer::new(200, json!({"status": "downloading", "job_id": "j"})),
            "/api/v1/models/download/status/j" => {
                let n = polls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let status = if n == 2 { "completed" } else { "downloading" };
                Answer::new(200, json!({"status": status, "downloaded_bytes": n * 2, "total_size_bytes": 4}))
            }
            "/api/v1/models/load" if sent.body["model"] == "here" => {
                Answer::new(500, json!({"error": {"message": "stopped due to insufficient system resources."}}))
            }
            _ => Answer::new(200, json!({"status": "loaded"})),
        });
        let (client, cancel) = (client(&server), Cancel::default());
        let mut seen = vec![];
        let mut download = |model: &str, cancel: &Cancel| {
            download_from(&client, model, Duration::ZERO, cancel, &mut |fraction| seen.push(fraction))
        };
        download("new", &cancel).unwrap();
        assert!(download("here", &cancel).unwrap_err().to_string().contains("enough free memory"));
        // The server's job never ends now, until the user gives up.
        let stop = cancel.clone();
        let waiting = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            stop.cancel();
        });
        assert_eq!(download("another", &cancel), Err(Error::Cancelled));
        waiting.join().unwrap();
        assert_eq!(seen[..4], [0.0, 0.0, 0.5, 1.0]);
        assert_eq!(server.sent("/api/v1/models/load")[0].body["model"], "new");
    }

    #[test]
    fn old_versions() {
        let server = Server::new(|sent| match sent.path.as_str() {
            "/api/v0/models" => Answer::new(
                200,
                json!({"data": [{"id": "e", "type": "embeddings"}, {"id": "a", "type": "llm"}, {"id": "b", "type": "vlm", "state": "loaded"}]}),
            ),
            _ => Answer::new(200, json!({"error": "Unexpected endpoint or method."})),
        });
        let found = models(&client(&server)).unwrap();
        assert_eq!(found.iter().map(|m| (m.id.as_str(), m.reads_images)).collect::<Vec<_>>(), [("b", true), ("a", false)]);
        assert_eq!(found[0].thinking, None);
        let error = download_from(&client(&server), "x/y", Duration::ZERO, &Cancel::default(), &mut |_| {}).unwrap_err();
        assert!(error.to_string().contains("Update it"), "{error}");
    }
}
