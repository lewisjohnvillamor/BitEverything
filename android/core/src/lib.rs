//! The search engine as the Android app uses it. `session` holds the index
//! and answers searches, `texts` keeps the text of pictures and documents,
//! which `documents` reads, and `files` moves and deletes. `bridge` is all
//! that knows about Java.
pub mod documents;
mod export;
pub mod files;
#[path = "../../../src/rename.rs"]
#[allow(dead_code)]
mod rename;
pub mod session;
pub mod texts;

#[cfg(target_os = "android")]
mod bridge;
