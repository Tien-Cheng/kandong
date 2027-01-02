//! A ChatGPT plan, signed in to through the browser (ADR 0008).

use super::{Backend, Cancel, Error, Model, Progress, Reply, Request, Status};
use crate::settings::{BackendConfig, ReadingMode};

pub struct ChatGpt {
    config: BackendConfig,
}

impl ChatGpt {
    pub fn new(config: &BackendConfig) -> Self {
        Self { config: config.clone() }
    }
}

impl Backend for ChatGpt {
    fn label(&self) -> String {
        self.config.name.clone()
    }

    fn reading_mode(&self) -> ReadingMode {
        self.config.reading_mode()
    }

    fn status(&self) -> Status {
        Status::Unavailable("Not built yet.".into())
    }

    fn models(&self) -> Result<Vec<Model>, Error> {
        Err(Error::Failed("Not built yet.".into()))
    }

    fn ask(&self, _request: &Request, _cancel: &Cancel, _on_progress: &mut dyn FnMut(Progress)) -> Result<Reply, Error> {
        Err(Error::Failed("Not built yet.".into()))
    }
}

/// A saved sign-in. Two can have the same email.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    /// What to show, e.g. the email.
    pub label: String,
}

pub fn accounts() -> Vec<Account> {
    vec![]
}

/// Signs in through the browser, which `open_browser` opens. Blocks until the user is done, or
/// `cancel` is set. `account` signs in to a saved one again.
pub fn sign_in(_account: Option<&str>, _cancel: &Cancel, _open_browser: &dyn Fn(&str)) -> Result<Account, Error> {
    Err(Error::Failed("Not built yet.".into()))
}

pub fn sign_out(_account: &str) -> Result<(), Error> {
    Ok(())
}
