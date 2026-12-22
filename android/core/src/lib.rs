//! The search engine as the Android app uses it. `session` holds the index
//! and answers searches, `texts` keeps the text of pictures and documents, `documents` reads the latter; `bridge` is all that knows about Java.
pub mod documents;
pub mod session;
pub mod texts;

#[cfg(target_os = "android")]
mod bridge;
