//! Kandong's Core: how a Lookup becomes a Result, whichever app it is in (ADR 0013).
//!
//! It has no interface and calls nothing in the operating system. Swift's KandongKit is the
//! reference until the Mac uses this: `fixtures/` holds what it does, and the tests here match it.

pub mod analysis;
pub mod analyzer;
pub mod cedict;
pub mod chunker;
pub mod context;
pub mod corrections;
pub mod csv;
pub mod grammar;
pub mod hsk;
pub mod partial_json;
pub mod passages;
pub mod pinyin;
pub mod prompts;
pub mod reading;
pub mod replies;
pub mod request;
pub mod script;
pub mod segmenter;
pub mod text;
pub mod translated;
pub mod workspace;
