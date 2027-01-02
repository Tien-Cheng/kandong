//! Google Translate, through the Cloud Translation API (Basic, v2) and the user's own key.

use std::sync::OnceLock;
use std::time::Duration;

use kandong_core::request::Direction;
use serde_json::{Value, json};

use super::http::{self, Client, Failure};
use super::{Backend, Cancel, Error, Fix, Model, Progress, Reply, Request, Status, Translator};
use crate::settings::{BackendConfig, Kind, ReadingMode};

/// The most texts one request may have, and the most characters Google recommends for it.
const MOST_TEXTS: usize = 128;
const MOST_CHARACTERS: usize = 5000;
const TIMEOUT: Duration = Duration::from_secs(30);

pub struct Google {
    config: BackendConfig,
    client: OnceLock<Client>,
}

impl Google {
    pub fn new(config: &BackendConfig) -> Self {
        Self { config: config.clone(), client: OnceLock::new() }
    }

    fn client(&self) -> &Client {
        self.client.get_or_init(|| self.connect(&self.config.typed_key().unwrap_or_default()))
    }

    fn connect(&self, key: &str) -> Client {
        let url = if let Kind::Google { url } = &self.config.kind { url } else { "" };
        let headers = vec![("X-goog-api-key", key.to_owned())];
        Client::new(&self.config, url, key, headers, "Check your internet connection.")
    }
}

impl Backend for Google {
    fn label(&self) -> String {
        self.config.name.clone()
    }

    fn reading_mode(&self) -> ReadingMode {
        ReadingMode::Off
    }

    fn status(&self) -> Status {
        let client = self.client();
        if client.key.is_empty() {
            return Status::NeedsSetup("Add your Google Cloud API key.".into(), Some(Fix::EnterKey));
        }
        // Costs nothing, and shows up a wrong key or an API that isn't turned on.
        match client.get(&format!("{}/languages", client.url), Duration::from_secs(10)) {
            Ok(_) => Status::Ready(String::new()),
            Err(Failure::Http { status: 400..=403, message, .. }) => Status::NeedsSetup(message, Some(Fix::EnterKey)),
            Err(failure) => Status::Unavailable(Error::from(failure).to_string()),
        }
    }

    fn models(&self) -> Result<Vec<Model>, Error> {
        Ok(vec![])
    }

    fn ask(&self, _: &Request, _: &Cancel, _: &mut dyn FnMut(Progress)) -> Result<Reply, Error> {
        Err(super::only_translates(&self.config.name))
    }

    fn translator(&self) -> Option<&dyn Translator> {
        Some(self)
    }
}

impl Translator for Google {
    fn translate(
        &self,
        texts: &[String],
        direction: Direction,
        cancel: &Cancel,
        on_text: &mut dyn FnMut(usize, String),
    ) -> Result<(), Error> {
        let client = self.client();
        if client.key.is_empty() {
            return Err(Error::Failed(self.status().message().to_owned()));
        }
        // Said rather than left to Google, which could take a few characters for Japanese.
        let (source, target) = if direction == Direction::Learn { ("zh-CN", "en") } else { ("en", "zh-CN") };
        for (start, batch) in batches(texts) {
            cancel.check()?;
            let body = json!({"q": batch, "source": source, "target": target, "format": "text"});
            let asked = client.clone();
            let reply = http::cancellable(cancel, move || asked.post(&asked.url, &body, TIMEOUT));
            let reply = reply.inspect_err(|_| client.stop())??;
            let translated = reply["data"]["translations"].as_array().filter(|all| all.len() == batch.len());
            let translated = translated.ok_or_else(|| Error::BadReply("it isn't as many texts as were sent".into()))?;
            for (at, text) in translated.iter().map(|one| &one["translatedText"]).map(Value::as_str).enumerate() {
                on_text(start + at, text.unwrap_or_default().trim().to_owned());
            }
        }
        Ok(())
    }
}

/// The texts as few requests, each with the place of its first.
fn batches(texts: &[String]) -> Vec<(usize, &[String])> {
    let (mut batches, mut start, mut characters) = (vec![], 0, 0);
    for (at, text) in texts.iter().enumerate() {
        let more = text.chars().count();
        if at > start && (at - start == MOST_TEXTS || characters + more > MOST_CHARACTERS) {
            batches.push((start, &texts[start..at]));
            (start, characters) = (at, 0);
        }
        characters += more;
    }
    if start < texts.len() {
        batches.push((start, &texts[start..]));
    }
    batches
}

#[cfg(test)]
mod tests {
    use super::super::http::stand_in::{Answer, Sent, Server};
    use super::*;

    fn google(server: &Server, key: &str) -> Google {
        let mut config = BackendConfig::google();
        config.kind = Kind::Google { url: format!("{}/v2", server.url) };
        let google = Google::new(&config);
        _ = google.client.set(google.connect(key));
        google
    }

    fn said(sent: &Sent) -> Answer {
        let texts = sent.body["q"].as_array().cloned().unwrap_or_default();
        let all: Vec<Value> = texts.iter().map(|q| json!({"translatedText": format!("[{}]", q.as_str().unwrap())})).collect();
        Answer::new(200, json!({"data": {"translations": all}}))
    }

    #[test]
    fn sends_texts_together() {
        let server = Server::new(said);
        let texts: Vec<String> = (0..130).map(|n| format!("第{n}句")).collect();
        let mut heard = vec![String::new(); texts.len()];
        let mut keep = |at: usize, text| heard[at] = text;
        google(&server, "secret").translate(&texts, Direction::Learn, &Cancel::default(), &mut keep).unwrap();
        assert!(texts.iter().zip(&heard).all(|(text, heard)| *heard == format!("[{text}]")), "{heard:?}");
        let sent = server.sent("/v2");
        assert_eq!(sent.iter().map(|s| s.body["q"].as_array().unwrap().len()).collect::<Vec<_>>(), [128, 2]);
        let body = &sent[1].body;
        assert_eq!((&body["source"], &body["target"], &body["format"]), (&json!("zh-CN"), &json!("en"), &json!("text")));
        assert!(sent[0].head.contains("x-goog-api-key: secret") && !sent[0].path.contains("secret"));

        let long = ["字".repeat(3000), "字".repeat(3000), "字".repeat(9000)].map(String::from);
        assert_eq!(batches(&long).iter().map(|(at, batch)| (*at, batch.len())).collect::<Vec<_>>(), [(0, 1), (1, 1), (2, 1)]);
        assert!(batches(&[]).is_empty());
    }

    #[test]
    fn stopping_ends_the_request() {
        let cancel = Cancel::default();
        let stop = cancel.clone();
        let server = Server::new(move |_| {
            stop.cancel();
            Answer::new(200, "").hanging()
        });
        let result = google(&server, "k").translate(&["你好".into()], Direction::Learn, &cancel, &mut |_, _| {});
        assert_eq!(result, Err(Error::Cancelled));
        assert!(server.is_hung_up_on());
    }

    #[test]
    fn says_what_is_wrong() {
        let refused = |_: &Sent| Answer::new(400, json!({"error": {"code": 400, "message": "API key not valid: secret"}}));
        let server = Server::new(refused);
        let Status::NeedsSetup(message, Some(Fix::EnterKey)) = google(&server, "secret").status() else { panic!() };
        assert!(message.contains("API key not valid") && !message.contains("secret"), "{message}");
        // Without a key nothing is sent.
        let keyless = google(&server, "");
        assert!(!keyless.status().is_ready());
        let before = server.log.lock().unwrap().len();
        let result = keyless.translate(&["你好".into()], Direction::Learn, &Cancel::default(), &mut |_, _| {});
        assert!(matches!(result, Err(Error::Failed(_))) && server.log.lock().unwrap().len() == before);

        let server = Server::new(|_| Answer::new(200, json!({"data": {"translations": []}})));
        let result = google(&server, "k").translate(&["你好".into()], Direction::Learn, &Cancel::default(), &mut |_, _| {});
        assert!(matches!(result, Err(Error::BadReply(_))));
    }
}
