//! Text on its way out: breaks between paragraphs, and what hangs on one set
//! aside until it ends.
use super::{Out, Stop};

// Text set aside until its paragraph ends.
const ASIDE: usize = 1 << 14;

pub struct Flow {
    // Text boxes and notes lie inside the paragraph they hang on, which
    // reads on around them: they wait in `aside` until it ends, and what
    // `broken` and `spaced` were before them waits in `outer`.
    boxes: u32,
    waiting: bool,
    aside: Vec<u8>,
    outer: (bool, bool),
    // Nothing was given out since the last break.
    broken: bool,
    /// The same, or since a space where several count as one.
    pub spaced: bool,
}

impl Default for Flow {
    fn default() -> Self {
        Self {
            boxes: 0,
            waiting: false,
            aside: vec![],
            outer: (true, true),
            broken: true,
            spaced: true,
        }
    }
}

impl Flow {
    pub fn give(&mut self, text: &[u8], out: Out) -> Result<(), Stop> {
        if text.is_empty() {
            return Ok(());
        }
        self.broken = false;
        if !self.waiting {
            return out(text);
        }
        if self.aside.len() + text.len() <= ASIDE {
            self.aside.extend_from_slice(text);
            return Ok(());
        }
        // One too long to keep cuts its paragraph in two.
        self.waiting = false;
        out(b"\n")?;
        out(&self.aside)?;
        self.aside.clear();
        out(text)
    }

    /// Something that text does not run on across.
    pub fn pause(&mut self, out: Out) -> Result<(), Stop> {
        if !self.broken {
            self.give(b"\n", out)?;
        }
        (self.broken, self.spaced) = (true, true);
        if !self.waiting && !self.aside.is_empty() {
            out(&self.aside)?;
            self.aside.clear();
        }
        Ok(())
    }

    /// The end of the document, or of one part of it.
    pub fn end(&mut self, out: Out) -> Result<(), Stop> {
        self.waiting = false;
        self.pause(out)
    }

    /// The start or end of a text box or note, one inside another too. One
    /// that hangs on no paragraph is read where it is.
    pub fn aside(&mut self, opening: bool, hangs: bool, out: Out) -> Result<(), Stop> {
        if opening && (hangs || self.boxes > 0) {
            self.boxes = self.boxes.saturating_add(1);
            if self.boxes == 1 {
                self.waiting = true;
                self.outer = (self.broken, self.spaced);
                (self.broken, self.spaced) = (true, true);
            }
        } else if !opening && self.boxes > 0 {
            self.boxes -= 1;
            if self.boxes == 0 {
                self.pause(out)?;
                self.waiting = false;
                (self.broken, self.spaced) = self.outer;
            }
        }
        Ok(())
    }
}
