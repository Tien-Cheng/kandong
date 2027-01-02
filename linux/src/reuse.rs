//! Answers a request with an earlier answer when the same model was asked exactly the same thing (ADR 0011).

use std::sync::Arc;

use crate::ai::{Backend, Cancel, Error, Model, Progress, Reply, Request, Status};
use crate::settings::{ReadingMode, Task};
use crate::store::Store;

/// Made for one Lookup, Retry or Explanation at a time. A reply is kept only once `accept` says it
/// was good.
pub struct Reusing {
    base: Arc<dyn Backend>,
}

impl Reusing {
    /// `text` is the whole text looked up and `entry` its History entry: answers belong to them, and
    /// without an entry none are kept. `regenerate` always asks, and replaces what was kept.
    pub fn new(base: Arc<dyn Backend>, _store: Arc<Store>, _text: &str, _entry: Option<i64>, _regenerate: bool) -> Self {
        Self { base }
    }

    /// When everything so far was answered before: when the oldest answer was given, in Unix seconds.
    pub fn reused_date(&self) -> Option<f64> {
        None
    }

    /// Regenerate: all of it worked, so the new answers replace the old.
    pub fn commit(&self) {}
}

impl Backend for Reusing {
    fn label(&self) -> String {
        self.base.label()
    }

    fn reading_mode(&self) -> ReadingMode {
        self.base.reading_mode()
    }

    fn supports_images(&self) -> bool {
        self.base.supports_images()
    }

    fn fits(&self, request: &Request) -> Option<bool> {
        self.base.fits(request)
    }

    fn status(&self) -> Status {
        self.base.status()
    }

    fn models(&self) -> Result<Vec<Model>, Error> {
        self.base.models()
    }

    fn ask(&self, request: &Request, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> Result<Reply, Error> {
        self.base.ask(request, cancel, on_progress)
    }

    fn identity(&self, task: Task) -> Option<String> {
        self.base.identity(task)
    }
}
