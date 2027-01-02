//! Add-on dictionaries: files in CC-CEDICT format in the Workspace's `dictionaries` folder (ADR 0005).

use std::path::{Path, PathBuf};

use kandong_core::cedict::AddOn;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// What its meanings are shown under.
    pub name: String,
    pub path: PathBuf,
    pub words: usize,
    /// From the download button, so it can be updated.
    pub is_technical_terms: bool,
}

/// The dictionaries in the folder, by name.
pub fn installed(_workspace: &Path) -> Vec<Installed> {
    vec![]
}

/// The same, parsed for the Core.
pub fn load(_workspace: &Path) -> Vec<AddOn> {
    vec![]
}

/// Changes when a dictionary is added, edited or removed, so they are loaded again only then.
pub fn stamp(_workspace: &Path) -> u64 {
    0
}

/// Downloads the CSET-ETO Chinese Technical Glossary (CC BY-NC 4.0) and converts it. Blocks.
pub fn download_technical_terms(_workspace: &Path) -> Result<Installed, String> {
    Err("Not built yet.".into())
}

pub fn remove(dictionary: &Installed) -> Result<(), String> {
    std::fs::remove_file(&dictionary.path).map_err(|e| e.to_string())
}
