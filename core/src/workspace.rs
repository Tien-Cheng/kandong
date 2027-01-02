//! What the user keeps as plain files: for now, only the Terms prompts need.

use serde::{Deserialize, Serialize};

/// The user's own translation of a word or phrase.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Term {
    pub chinese: String,
    pub english: String,
    #[serde(default)]
    pub note: String,
}
