//! Coding agents spoken to over the Agent Client Protocol (ADR 0010).

use super::{Backend, Cancel, Error, Model, Progress, Reply, Request, Status};
use crate::settings::{BackendConfig, ReadingMode};

pub struct Acp {
    config: BackendConfig,
}

impl Acp {
    pub fn new(config: &BackendConfig) -> Self {
        Self { config: config.clone() }
    }
}

impl Backend for Acp {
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

/// The presets whose program is installed.
pub fn installed() -> Vec<crate::settings::AcpPreset> {
    vec![]
}

/// Ends any agent still running, when Kandong quits or a Backend is edited.
pub fn stop_all() {}
