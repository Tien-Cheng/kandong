//! The AI answering a Lookup. Everything here blocks, and is called off the main thread.

pub mod acp;
pub mod anthropic;
pub mod chatgpt;
mod google;
pub mod http;
mod limits;
pub mod lmstudio;
pub mod loopback;
pub mod offline;
pub mod openai;
pub mod openrouter;

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use kandong_core::prompts::Direction;
use serde_json::Value;

use crate::settings::{BackendConfig, Kind, ReadingMode, Task};

/// Set when the user has moved on. A Backend looks between the pieces of a reply, and stops.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub fn check(&self) -> Result<(), Error> {
        if self.is_cancelled() { Err(Error::Cancelled) } else { Ok(()) }
    }
}

/// One prompt to a Backend.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub system: String,
    pub user: String,
    /// A PNG; only for a Backend whose `supports_images` said yes.
    pub image: Option<Vec<u8>>,
    /// When set, the reply must be one JSON object matching this JSON Schema.
    pub schema: Option<Value>,
    /// Roughly how many characters the reply will be.
    pub expected_length: usize,
    pub task: Task,
}

pub enum Progress<'a> {
    /// The model is thinking before it answers. Said once at most.
    Thinking,
    /// The whole reply so far.
    Text(&'a str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub text: String,
    /// False if it stopped early in a way that isn't an error: it can be shown, not reused.
    pub is_complete: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Cancelled,
    /// The prompt doesn't fit in the model's context.
    ContextTooLong,
    /// The model gave the text back instead of translating it.
    Untranslated,
    /// The model declined the text, repeated itself or ran out of room: a sentence for the user. It may
    /// still answer about another text.
    GaveUp(String),
    /// The server can't be reached, has no model, timed out, answered with an HTTP error...: a sentence
    /// for the user.
    Failed(String),
    /// The reply wasn't in the form asked for.
    BadReply(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Cancelled."),
            Self::ContextTooLong => f.write_str("The text is too long for this model."),
            Self::Untranslated => f.write_str("The AI didn't translate all of the text."),
            Self::GaveUp(message) | Self::Failed(message) => f.write_str(message),
            Self::BadReply(message) => write!(f, "Couldn't read the AI's answer: {message}"),
        }
    }
}

impl std::error::Error for Error {}

/// One thing the user can do to make a Backend ready.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fix {
    ConnectChatGpt,
    /// Sign in to OpenRouter for the Backend being asked about.
    ConnectOpenRouter,
    /// Type a key in the AI section.
    EnterKey,
    OpenUrl {
        url: String,
        label: String,
    },
    CopyCommand {
        command: String,
        label: String,
    },
}

/// Whether a Backend can answer right now, and if not, why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Ready(String),
    NeedsSetup(String, Option<Fix>),
    Unavailable(String),
}

impl Status {
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready(_))
    }

    pub fn message(&self) -> &str {
        let (Self::Ready(message) | Self::NeedsSetup(message, _) | Self::Unavailable(message)) = self;
        message
    }
}

/// A model a Backend offers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    /// What to show; the id if the Backend gives no name.
    pub name: String,
    /// `None` when the Backend doesn't say.
    pub reads_images: Option<bool>,
    /// The thinking levels it offers; empty when the Backend doesn't say.
    pub thinking_levels: Vec<String>,
}

pub trait Backend: Send + Sync {
    /// For the panel's badge, e.g. "ChatGPT · gpt-6.1-sol".
    fn label(&self) -> String;
    fn reading_mode(&self) -> ReadingMode;
    fn supports_images(&self) -> bool {
        false
    }
    /// Whether the request and its reply fit in the model's context; `None` when it can't tell, and
    /// then `ask` fails with `ContextTooLong` if they don't.
    fn fits(&self, _request: &Request) -> Option<bool> {
        None
    }
    /// Checks that it can answer, without sending a Lookup.
    fn status(&self) -> Status;
    fn models(&self) -> Result<Vec<Model>, Error>;
    /// Returns the whole reply, giving `on_progress` what has arrived so far.
    fn ask(&self, request: &Request, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> Result<Reply, Error>;
    /// Who would answer: the address, model and thinking level. Answers are reused only while this
    /// stays the same; `None` when it can't be told.
    fn identity(&self, _task: Task) -> Option<String> {
        None
    }
    /// Set for one that only translates, which is given the text itself rather than a prompt: `ask` always fails.
    fn translator(&self) -> Option<&dyn Translator> {
        None
    }
    /// Hears that the reply to `request` was read and used, and whether it is good enough to reuse.
    fn accept(&self, _request: &Request, _is_keepable: bool) {}
}

/// Translates without being told how, so without Terms, Context or corrected readings.
pub trait Translator {
    /// Gives `on_text` each Translation, with the place its text has in `texts`, as it is done. The
    /// Chinese is Simplified, in both directions.
    fn translate(
        &self,
        texts: &[String],
        direction: Direction,
        cancel: &Cancel,
        on_text: &mut dyn FnMut(usize, String),
    ) -> Result<(), Error>;
}

fn only_translates(name: &str) -> Error {
    Error::Failed(format!("{name} only translates. Choose another Backend for this."))
}

/// The Backend for a config. Cheap: nothing is asked until it is used.
pub fn backend(config: &BackendConfig) -> Arc<dyn Backend> {
    match &config.kind {
        Kind::ChatGpt { .. } => Arc::new(chatgpt::ChatGpt::new(config)),
        Kind::Anthropic { .. } => Arc::new(anthropic::Anthropic::new(config)),
        Kind::OpenAi { .. } => Arc::new(openai::OpenAi::new(config)),
        Kind::Acp { .. } => Arc::new(acp::Acp::new(config)),
        Kind::Google { .. } => Arc::new(google::Google::new(config)),
        Kind::Offline => Arc::new(offline::Offline::new(config)),
    }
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
