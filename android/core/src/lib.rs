//! The search engine as the Android app uses it. `session` holds the index
//! and answers searches, `pictures` the text in pictures; `bridge` is all that knows about Java.
pub mod pictures;
pub mod session;

#[cfg(target_os = "android")]
mod bridge;
