//! OpenAI-compatible servers: LM Studio, Ollama, OpenRouter, OpenAI and others.

use super::{Backend, Cancel, Error, Model, Progress, Reply, Request, Status};
use crate::settings::{BackendConfig, ReadingMode};

pub struct OpenAi {
    config: BackendConfig,
}

impl OpenAi {
    pub fn new(config: &BackendConfig) -> Self {
        Self { config: config.clone() }
    }
}

impl Backend for OpenAi {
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
