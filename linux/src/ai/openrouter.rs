//! Signing in to OpenRouter through the browser (PKCE), for a key of its own.

use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use gtk::glib;
use ring::rand::SecureRandom;
use serde_json::{Value, json};

use super::loopback::Loopback;
use super::{Cancel, Error, http};
use crate::secrets;
use crate::settings::{BackendConfig, Kind, OpenAiPreset};

const SIGN_IN: &str = "https://openrouter.ai/auth";
const EXCHANGE: &str = "https://openrouter.ai/api/v1/auth/keys";
/// How OpenRouter knows the app; the Mac sends the same.
pub const ATTRIBUTION: [(&str, &str); 2] = [("HTTP-Referer", "https://github.com/tiencheng/kandong"), ("X-Title", "Kandong")];
pub const WITHHELD: &str = "The key from signing in to OpenRouter is only ever sent to https://openrouter.ai. Put that address back, or enter a key for this server, in the AI section.";

/// The key a server may have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Credential {
    /// Empty if there is none.
    Key(String),
    /// The only key is from signing in, and this isn't where it may go.
    Withheld,
}

/// From the keyring.
pub fn credential(config: &BackendConfig) -> Credential {
    let typed = secrets::get(&config.key_account());
    match &config.kind {
        Kind::OpenAi { preset: OpenAiPreset::OpenRouter, url } => choose(url, typed, secrets::get(&config.openrouter_account())),
        _ => choose("", typed, None),
    }
}

/// A key the user typed goes wherever they pointed it. One from signing in goes to OpenRouter alone,
/// where it comes first.
fn choose(url: &str, typed: Option<String>, signed_in: Option<String>) -> Credential {
    let typed = typed.unwrap_or_default().trim().to_owned();
    match signed_in {
        Some(key) if is_official(url) => Credential::Key(key),
        Some(_) if typed.is_empty() => Credential::Withheld,
        _ => Credential::Key(typed),
    }
}

/// Whether `url` is https://openrouter.ai, as the parser that will send the request sees it.
pub fn is_official(url: &str) -> bool {
    let Ok(uri) = url.trim().parse::<ureq::http::Uri>() else { return false };
    let host = uri.authority().map(|a| a.as_str().to_lowercase());
    uri.scheme_str() == Some("https") && host.is_some_and(|host| host == "openrouter.ai" || host == "openrouter.ai:443")
}

/// Blocks until the user is done or `cancel` is set, then keeps the key in the keyring under
/// `config.openrouter_account()`.
pub fn sign_in(config: &BackendConfig, cancel: &Cancel, open_browser: &dyn Fn(&str)) -> Result<(), Error> {
    if !matches!(&config.kind, Kind::OpenAi { preset: OpenAiPreset::OpenRouter, url } if is_official(url)) {
        return Err(Error::Failed(WITHHELD.into()));
    }
    let key = authorize(SIGN_IN, EXCHANGE, cancel, open_browser)?;
    secrets::set(&config.openrouter_account(), "Kandong: OpenRouter sign-in", &key).map_err(Error::Failed)
}

fn authorize(sign_in: &str, exchange: &str, cancel: &Cancel, open_browser: &dyn Fn(&str)) -> Result<String, Error> {
    let verifier = random()?;
    let challenge = BASE64_URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()));
    // OpenRouter gives no `state` back, so the address itself is what another page can't know.
    let path = format!("/auth/callback/{}", random()?);
    let server = Loopback::new(0, &path)?;
    let callback = format!("http://127.0.0.1:{}{path}", server.port());
    let callback = glib::Uri::escape_string(&callback, None, false);
    open_browser(&format!("{sign_in}?callback_url={callback}&code_challenge={challenge}&code_challenge_method=S256"));

    let has = |query: &std::collections::HashMap<String, String>, name: &str| query.get(name).is_some_and(|v| !v.is_empty());
    let query = server.wait(Duration::from_secs(600), cancel, |query| has(query, "code") || has(query, "error"))?;
    match query.get("error").map(String::as_str) {
        Some("access_denied") => return Err(Error::Cancelled),
        Some(_) => return Err(Error::Failed("OpenRouter didn't finish the sign-in. Try again.".into())),
        None => {}
    }
    let body = json!({"code": query["code"], "code_verifier": verifier, "code_challenge_method": "S256"}).to_string();
    let post = http::agent(false).post(exchange).header("Content-Type", "application/json");
    let post = post.config().timeout_global(Some(Duration::from_secs(30))).build();
    // What the server says is never shown, in case there is a key in it.
    let answer = http::cancellable(cancel, move || {
        post.send(body).map(|mut answer| (answer.status().as_u16(), answer.body_mut().read_to_string().unwrap_or_default()))
    })?;
    let failed = |message: String| Err(Error::Failed(message));
    match answer {
        Err(_) => failed("OpenRouter couldn't be reached. Check your internet connection, then try again.".into()),
        Ok((200, body)) => {
            match serde_json::from_str::<Value>(&body).ok().and_then(|json| Some(json["key"].as_str()?.to_owned())) {
                Some(key) if !key.is_empty() => Ok(key),
                _ => failed("OpenRouter didn't give Kandong a key. Try again.".into()),
            }
        }
        Ok((400 | 401 | 403, _)) => failed("OpenRouter refused the sign-in. Try again.".into()),
        Ok((status, _)) => failed(format!("The OpenRouter sign-in failed (HTTP {status}). Try again.")),
    }
}

fn random() -> Result<String, Error> {
    let mut bytes = [0; 32];
    ring::rand::SystemRandom::new().fill(&mut bytes).map_err(|_| Error::Failed("The sign-in couldn't be started.".into()))?;
    Ok(BASE64_URL_SAFE_NO_PAD.encode(bytes))
}

pub fn sign_out(config: &BackendConfig) {
    secrets::delete(&config.openrouter_account());
}

#[cfg(test)]
mod tests {
    use super::super::http::stand_in::{Answer, Server};
    use super::*;
    use std::cell::RefCell;

    /// Signs in with a browser that comes back with `query`. Returns what the browser was sent to.
    fn sign_in_with(server: &Server, query: &'static str) -> (Result<String, Error>, String) {
        let opened = RefCell::new(String::new());
        let result = authorize("https://openrouter.ai/auth", &format!("{}/keys", server.url), &Cancel::default(), &|url| {
            opened.replace(url.to_owned());
            let callback = url.split("callback_url=").nth(1).unwrap().split('&').next().unwrap();
            let callback = glib::Uri::unescape_string(callback, None::<&str>).unwrap();
            std::thread::spawn(move || {
                let get = |url: String| http::agent(true).get(url).call().unwrap().status().as_u16();
                let (root, _) = callback.rsplit_once('/').unwrap();
                assert_eq!(get(format!("{root}/guess?code=attacker")), 404);
                assert_eq!(get(format!("{callback}?nothing=1")), 404);
                assert_eq!(get(format!("{callback}?{query}")), 200);
            });
        });
        (result, opened.into_inner())
    }

    #[test]
    fn signs_in() {
        let server = Server::new(|_| Answer::new(200, json!({"key": "sk-or-new"})));
        let (key, opened) = sign_in_with(&server, "code=abc");
        assert_eq!(key.unwrap(), "sk-or-new");
        let sent = &server.sent("/keys")[0].body;
        assert_eq!((&sent["code"], &sent["code_challenge_method"]), (&json!("abc"), &json!("S256")));
        let digest = ring::digest::digest(&ring::digest::SHA256, sent["code_verifier"].as_str().unwrap().as_bytes());
        assert!(opened.contains(&format!("code_challenge={}&", BASE64_URL_SAFE_NO_PAD.encode(digest))));
        assert!(opened.starts_with("https://openrouter.ai/auth?callback_url=http%3A%2F%2F127.0.0.1%3A"), "{opened}");
    }

    #[test]
    fn says_what_went_wrong() {
        let server = Server::new(|sent| match sent.body["code"].as_str().unwrap() {
            "refused" => Answer::new(403, "{\"error\": \"sk-secret\"}"),
            "moved" => Answer::new(307, "").header("Location: /elsewhere"),
            _ => Answer::new(200, "{\"user_id\": \"u\"}"),
        });
        let error = |query| sign_in_with(&server, query).0.unwrap_err();
        assert_eq!(error("error=access_denied"), Error::Cancelled);
        assert!(server.log.lock().unwrap().is_empty());
        assert_eq!(error("code=refused").to_string(), "OpenRouter refused the sign-in. Try again.");
        assert!(error("code=moved").to_string().contains("307"));
        assert!(error("code=keyless").to_string().contains("didn't give"));
        assert!(server.sent("/elsewhere").is_empty());
    }

    #[test]
    fn keeps_the_sign_in_key_to_openrouter() {
        let some = |key: &str| Some(key.to_owned());
        let key = |key: &str| Credential::Key(key.into());
        for url in ["https://openrouter.ai/api/v1", " https://OPENROUTER.AI:443/api/v1 "] {
            assert!(is_official(url), "{url}");
            assert_eq!(choose(url, some("typed"), some("signed-in")), key("signed-in"));
            assert_eq!(choose(url, some(" typed\n"), None), key("typed"));
        }
        for url in [
            "http://openrouter.ai/api/v1",
            "https://openrouter.ai:8443/api/v1",
            "https://user@openrouter.ai/api/v1",
            "https://openrouter.ai@evil.example/api/v1",
            "https://openrouter.ai.evil.example/api/v1",
            "https://evil.example/https://openrouter.ai",
            "openrouter.ai",
            "",
        ] {
            assert!(!is_official(url), "{url}");
            assert_eq!(choose(url, None, some("signed-in")), Credential::Withheld);
            assert_eq!(choose(url, some("typed"), some("signed-in")), key("typed"));
        }
        let mut config = BackendConfig::openai(OpenAiPreset::OpenRouter);
        config.kind = Kind::OpenAi { preset: OpenAiPreset::OpenRouter, url: "https://evil.example/v1".into() };
        let refused = sign_in(&config, &Cancel::default(), &|_| panic!("the browser was opened"));
        assert_eq!(refused, Err(Error::Failed(WITHHELD.into())));
    }
}
