//! Reads the words in pictures in the background, one picture at a time. What
//! unpacks and reads them is another process, so a picture that crashes it
//! costs that picture and not the app.
mod helper;
pub(crate) mod machine;
mod reader;
mod shelf;
pub mod words;

pub use helper::{ASK, Helper, serve};
pub use machine::Pause;
pub use reader::{Background, Found, Passed, Picture, Progress, Shelf, State, Stop};
pub use shelf::{IndexShelf, News, Pictures, Standing};

use crate::ocr::Refused;
use std::time::Duration;

/// What reads the words in one picture after another.
pub trait Engine: Send {
    /// The text in a picture, given up soon after `stop` says.
    fn read(
        &mut self,
        picture: Vec<u8>,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<String, Refused>;

    /// The processor time it has taken, as far as the system would count it
    /// as another program's.
    fn used(&self) -> Duration {
        Duration::ZERO
    }

    /// Nothing is to be read for a while.
    fn rest(&mut self) {}
}

/// The words in pictures as this system reads them: on Windows and macOS by
/// the app started once more, on Linux by the `tesseract` command, which is a
/// process of its own already.
pub fn engine() -> Box<dyn Engine> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        Box::new(Helper::new(std::env::current_exe().unwrap_or_default()))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Box::new(Command(None))
    }
}

/// Whether this computer can read pictures, or why not. Starts a process, so
/// not for every frame of the window.
pub fn ready() -> Result<(), Refused> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        Helper::new(std::env::current_exe().unwrap_or_default()).ready()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        crate::ocr::Reader::new().map(|_| ())
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
struct Command(Option<crate::ocr::Reader>);

#[cfg(not(any(windows, target_os = "macos")))]
impl Engine for Command {
    fn read(
        &mut self,
        picture: Vec<u8>,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<String, Refused> {
        let reader = match &mut self.0 {
            Some(reader) => reader,
            none => none.insert(crate::ocr::Reader::new()?),
        };
        reader.read_bytes(picture, stop)
    }
}
