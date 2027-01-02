//! The AI that answers a Lookup.
//!
//! Calls block until they are done, so an app makes them off its interface's thread. A reply comes in
//! through a callback, and a `Cancel` stops it from any thread.

pub mod config;
mod http;
pub mod lm_studio;
pub mod openai;
pub mod reasoning;

use std::fmt;
use std::sync::Arc;

use tokio::sync::watch;

use crate::replies::BadReply;
use crate::request::{ReadingMode, Request};
use crate::text::graphemes;

pub trait Backend: Send + Sync {
    /// Short label for the panel's badge, e.g. "Ollama · qwen3".
    fn label(&self) -> String;

    /// How this Backend may change dictionary readings for the context (多音字).
    fn reading_mode(&self) -> ReadingMode {
        ReadingMode::Free
    }

    fn supports_images(&self, cancel: &Cancel) -> bool;

    /// Whether the request and its reply fit in the model's context; none when the Backend can't tell,
    /// in which case it reports `BackendError::ContextTooLong` if they don't.
    fn fits(&self, _request: &Request, _cancel: &Cancel) -> Option<bool> {
        None
    }

    /// Checks the Backend can answer, without sending a Lookup.
    fn status(&self, cancel: &Cancel) -> Status;

    /// Answers a request, passing on the reply as it comes in.
    fn respond(&self, request: &Request, cancel: &Cancel, on_event: &mut dyn FnMut(Event)) -> Result<Ending, BackendError>;

    /// The whole reply as one string.
    fn complete(&self, request: &Request, cancel: &Cancel) -> Result<String, BackendError> {
        let mut reply = String::new();
        self.respond(request, cancel, &mut |event| {
            if let Event::Text(text) = event {
                reply += text;
            }
        })?;
        Ok(reply)
    }
}

/// What happens while a Backend answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event<'a> {
    /// The model is thinking before it answers; comes at most once.
    Thinking,
    /// The next piece of the reply.
    Text(&'a str),
}

/// How a reply that isn't an error ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Finished,
    /// It stopped early (a content filter, a server hanging up): it can be shown, not reused.
    Incomplete,
}

/// Stops a Lookup's requests, from any thread. Once cancelled it stays so.
#[derive(Clone, Debug)]
pub struct Cancel(Arc<watch::Sender<bool>>);

impl Cancel {
    pub fn new() -> Self {
        Self(Arc::new(watch::Sender::new(false)))
    }

    pub fn cancel(&self) {
        self.0.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    /// An error once cancelled, for `?` between the steps of a Lookup.
    pub fn check(&self) -> Result<(), BackendError> {
        if self.is_cancelled() { Err(BackendError::Cancelled) } else { Ok(()) }
    }

    async fn cancelled(&self) {
        // Fails only when the sender is gone, and `self` holds it.
        let _ = self.0.subscribe().wait_for(|cancelled| *cancelled).await;
    }
}

impl Default for Cancel {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a Backend can answer right now, and if not, why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Ready { model: String },
    NeedsSetup { message: String, fix: Option<Fix> },
}

/// One thing the user can do to make a Backend ready.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    OpenLmStudio,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendError {
    /// The app stopped it; nothing to tell the user.
    Cancelled,
    ServerUnavailable {
        name: String,
        url: String,
        hint: String,
    },
    NoModel {
        name: String,
        hint: String,
    },
    Http {
        status: u16,
        body: String,
    },
    Failed(String),
    BadReply(BadReply),
    /// The prompt doesn't fit in the model's context window.
    ContextTooLong,
    /// The model declined to answer (content guardrails).
    Refused {
        name: String,
    },
    /// The model gave the text back, or only part of it, instead of translating it all.
    Untranslated,
    /// No complete answer within the time allowed.
    TimedOut {
        name: String,
        seconds: u64,
    },
    /// The model got stuck saying the same thing over and over.
    Repeating {
        name: String,
    },
    /// The reply reached its length limit (or the model's context) before it was finished.
    CutOff {
        name: String,
    },
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Stopped."),
            Self::ServerUnavailable { name, url, hint } => write!(f, "{name} isn't reachable at {url}. {hint}"),
            Self::NoModel { name, hint } => write!(f, "{name} has no model available. {hint}"),
            Self::Http { status, body } => {
                let start: String = graphemes(body).into_iter().take(300).collect();
                write!(f, "The AI server returned HTTP {status}: {start}")
            }
            Self::Failed(message) => f.write_str(message),
            Self::BadReply(reply) => reply.fmt(f),
            Self::ContextTooLong => f.write_str("The text is too long for this model."),
            Self::Untranslated => f.write_str("The AI didn't translate all of the text."),
            Self::Refused { name } => write!(f, "{name} declined this text — try another backend."),
            Self::TimedOut { name, seconds } => write!(
                f,
                "{name} didn't finish within {seconds} seconds. If it thinks before answering, turn thinking down in the AI \
                 tab, or try a smaller model."
            ),
            Self::Repeating { name } => {
                write!(f, "{name} got stuck repeating itself. Try again, or pick another model in the AI tab.")
            }
            Self::CutOff { name } => write!(
                f,
                "{name} stopped before finishing: the reply ran far longer than expected or filled the model's context. Try \
                 again, or try a shorter text."
            ),
        }
    }
}

impl std::error::Error for BackendError {}

impl From<BadReply> for BackendError {
    fn from(reply: BadReply) -> Self {
        Self::BadReply(reply)
    }
}
