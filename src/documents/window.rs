//! A document read in small steps, forwards or back, a piece at a time.
use super::Stop;

// Reads at a place, less than asked only at the end.
type Read<'a> = &'a dyn Fn(u64, &mut [u8]) -> Result<usize, Stop>;

pub struct Window<'a> {
    read: Read<'a>,
    piece: Vec<u8>,
    // Where the piece starts, how much of it there is, and whether the
    // document ends with it.
    from: u64,
    held: usize,
    last: bool,
}

impl<'a> Window<'a> {
    pub fn new(size: usize, read: Read<'a>) -> Self {
        Self {
            read,
            piece: vec![0; size],
            from: 0,
            held: 0,
            last: false,
        }
    }

    /// What there is from `at` on: at least `least` bytes, fewer only where
    /// the document ends.
    pub fn at(&mut self, at: u64, least: usize) -> Result<&[u8], Stop> {
        let end = self.from + self.held as u64;
        let inside = (self.from..=end).contains(&at);
        if !inside || (end - at < least as u64 && !self.last) {
            self.held = 0;
            self.held = (self.read)(at, &mut self.piece)?;
            self.from = at;
            self.last = self.held < self.piece.len();
        }
        Ok(&self.piece[(at - self.from) as usize..self.held])
    }
}
