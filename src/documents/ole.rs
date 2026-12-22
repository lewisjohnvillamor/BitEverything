//! Word, Excel and PowerPoint files from before 2007.
use super::{Out, Scratch, Source, Stop};

pub fn text(source: &Source, scratch: &mut Scratch, out: Out) -> Result<(), Stop> {
    source.plain(&mut scratch.piece, out)
}
