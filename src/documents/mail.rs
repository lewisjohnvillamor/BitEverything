//! Mail saved as a file.
use super::{Out, Scratch, Source, Stop};

pub fn text(source: &Source, scratch: &mut Scratch, out: Out) -> Result<(), Stop> {
    source.plain(&mut scratch.piece, out)
}
