//! Compressed data (DEFLATE, RFC 1951) unfolded a piece at a time, in memory
//! that does not grow with it. The bytes are not trusted: whatever they are,
//! the worst they give is `Unreadable`.
use super::{Out, Stop};

/// Fills the memory given with the next compressed bytes. None are the end.
pub type Fill<'a> = &'a mut dyn FnMut(&mut [u8]) -> Result<usize, Stop>;

// Compressed bytes read at once.
const INPUT: usize = 1 << 14;
// How far back a repeat can reach.
const REACH: usize = 1 << 15;
// Given out when this much is there. A repeat is up to 258 bytes and is
// copied eight at a time, so it can run a little past its end.
const FULL: usize = 2 * REACH;
const SLACK: usize = 258 + 8;

const DAMAGED: Result<(), Stop> = Err(Stop::Unreadable);

#[derive(Default)]
pub struct Inflate {
    input: Vec<u8>,
    at: usize,
    end: usize,
    // Bits read ahead, the next one lowest. Above the `count` that are
    // counted there may be more of the same data.
    bits: u64,
    count: u32,
    // How many of them are made up, past the end of the input.
    made_up: u32,
    window: Vec<u8>,
    len: usize,
    sent: usize,
    // What has left the window.
    given: usize,
    letters: Codes,
    distances: Codes,
}

impl Inflate {
    /// Unfold what `fill` reads into `out`. What came before any damage is
    /// given out too.
    pub fn run(&mut self, fill: Fill, out: Out) -> Result<(), Stop> {
        self.input.resize(INPUT, 0);
        self.window.resize(FULL + SLACK, 0);
        (self.at, self.end, self.bits, self.count) = (0, 0, 0, 0);
        (self.made_up, self.len, self.sent, self.given) = (0, 0, 0, 0);
        let result = self.blocks(fill, out);
        if matches!(result, Ok(()) | DAMAGED) {
            out(&self.window[self.sent..self.len])?;
        }
        result
    }

    /// Give out what `fill` reads as it is.
    pub fn copy(&mut self, fill: Fill, out: Out) -> Result<(), Stop> {
        self.input.resize(INPUT, 0);
        loop {
            match fill(&mut self.input)? {
                0 => return Ok(()),
                n => out(&self.input[..n])?,
            }
        }
    }

    fn blocks(&mut self, fill: Fill, out: Out) -> Result<(), Stop> {
        // Tables cost time that no output pays for: a file of nothing but
        // tables is not a document.
        let mut tables = 0;
        // The usual codes are still set from the block before.
        let mut usual = false;
        loop {
            let last = self.take(1, fill)? == 1;
            match self.take(2, fill)? {
                0 => self.stored(fill, out)?,
                1 => {
                    if !std::mem::replace(&mut usual, true) {
                        let mut lengths = [8; 288];
                        lengths[144..256].fill(9);
                        lengths[256..280].fill(7);
                        self.letters.set(&lengths)?;
                        self.distances.set(&[5; 30])?;
                    }
                    self.codes(fill, out)?;
                }
                2 => {
                    usual = false;
                    tables += 1;
                    if tables > 500 + (self.given + self.len) / 128 {
                        return DAMAGED;
                    }
                    self.tables(fill)?;
                    self.codes(fill, out)?;
                }
                _ => return DAMAGED,
            }
            if self.count < self.made_up {
                return DAMAGED;
            }
            if last {
                return Ok(());
            }
        }
    }

    // At least 56 bits ahead.
    #[inline]
    fn refill(&mut self, fill: Fill) -> Result<(), Stop> {
        if let Some(next) = self.input[self.at..self.end].first_chunk() {
            self.bits |= u64::from_le_bytes(*next) << self.count;
            self.at += (63 - self.count as usize) / 8;
            self.count |= 56;
            return Ok(());
        }
        self.refill_slowly(fill)
    }

    #[cold]
    fn refill_slowly(&mut self, fill: Fill) -> Result<(), Stop> {
        if self.count < self.made_up {
            return DAMAGED;
        }
        while self.count < 56 {
            if self.at == self.end && self.made_up == 0 {
                self.at = 0;
                self.end = fill(&mut self.input)?;
            }
            if self.at == self.end {
                self.made_up += 8;
            } else {
                self.bits |= u64::from(self.input[self.at]) << self.count;
                self.at += 1;
            }
            self.count += 8;
        }
        Ok(())
    }

    #[inline]
    fn drop(&mut self, n: u32) {
        self.bits >>= n;
        self.count -= n;
    }

    // The next `n` bits of those ahead.
    #[inline]
    fn next(&mut self, n: u32) -> usize {
        let value = self.bits & ((1 << n) - 1);
        self.drop(n);
        value as usize
    }

    fn take(&mut self, n: u32, fill: Fill) -> Result<usize, Stop> {
        if self.count < n {
            self.refill(fill)?;
        }
        Ok(self.next(n))
    }

    // Room for one more repeat, after giving out what is full.
    #[inline]
    fn room(&mut self, out: Out) -> Result<(), Stop> {
        if self.len >= FULL {
            out(&self.window[self.sent..self.len])?;
            self.window.copy_within(self.len - REACH..self.len, 0);
            self.given += self.len - REACH;
            (self.len, self.sent) = (REACH, REACH);
        }
        Ok(())
    }

    fn stored(&mut self, fill: Fill, out: Out) -> Result<(), Stop> {
        self.drop(self.count % 8);
        let len = self.take(16, fill)?;
        if self.take(16, fill)? != len ^ 0xffff {
            return DAMAGED;
        }
        for _ in 0..len {
            self.room(out)?;
            let byte = self.take(8, fill)?;
            self.window[self.len] = byte as u8;
            self.len += 1;
        }
        Ok(())
    }

    fn tables(&mut self, fill: Fill) -> Result<(), Stop> {
        const ORDER: [usize; 19] = [
            16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
        ];
        let letters = self.take(5, fill)? + 257;
        let total = letters + self.take(5, fill)? + 1;
        let given = self.take(4, fill)? + 4;
        let mut lengths = [0; 320];
        for &at in &ORDER[..given] {
            lengths[at] = self.take(3, fill)? as u8;
        }
        self.letters.set(&lengths[..19])?;
        lengths[..19].fill(0);
        let mut at = 0;
        while at < total {
            self.refill(fill)?;
            let symbol = self.letters.next(self.bits);
            self.drop(symbol & 15);
            let (value, times) = match symbol >> 4 {
                16 if at > 0 => (lengths[at - 1], 3 + self.next(2)),
                17 => (0, 3 + self.next(3)),
                18 => (0, 11 + self.next(7)),
                length @ 0..16 if symbol != 0 => (length as u8, 1),
                _ => return DAMAGED,
            };
            let Some(run) = lengths[..total].get_mut(at..at + times) else {
                return DAMAGED;
            };
            run.fill(value);
            at += times;
        }
        self.letters.set(&lengths[..letters])?;
        self.distances.set(&lengths[letters..total])
    }

    fn codes(&mut self, fill: Fill, out: Out) -> Result<(), Stop> {
        const LENGTHS: [(u16, u8); 29] = steps(3, 4, 28);
        const DISTANCES: [(u16, u8); 30] = steps(1, 2, 30);
        loop {
            self.room(out)?;
            // A length, a distance and what follows both take up to 48 bits.
            if self.count < 48 {
                self.refill(fill)?;
            }
            let code = self.letters.next(self.bits);
            self.drop(code & 15);
            let symbol = (code >> 4) as usize;
            if symbol < 256 {
                if code == 0 {
                    return DAMAGED;
                }
                self.window[self.len] = symbol as u8;
                self.len += 1;
                continue;
            }
            if symbol == 256 {
                return Ok(());
            }
            let Some(&(base, more)) = LENGTHS.get(symbol - 257) else {
                return DAMAGED;
            };
            let len = usize::from(base) + self.next(more.into());
            let code = self.distances.next(self.bits);
            self.drop(code & 15);
            let Some(&(base, more)) = DISTANCES.get((code >> 4) as usize) else {
                return DAMAGED;
            };
            let back = usize::from(base) + self.next(more.into());
            if code == 0 || back > self.len {
                return DAMAGED;
            }
            let (from, to) = (self.len - back, self.len);
            if back >= 8 {
                for at in (0..len).step_by(8) {
                    let mut eight = [0; 8];
                    eight.copy_from_slice(&self.window[from + at..from + at + 8]);
                    self.window[to + at..to + at + 8].copy_from_slice(&eight);
                }
            } else {
                for at in 0..len {
                    self.window[to + at] = self.window[from + at];
                }
            }
            self.len += len;
        }
    }
}

// The lengths and distances that codes stand for: each the first of a run,
// and how many bits say which of the run. After the first `per` twice over,
// runs double every `per` codes. The 29th length is 258 alone.
const fn steps<const N: usize>(first: u16, per: usize, last: usize) -> [(u16, u8); N] {
    let mut table = [(258, 0); N];
    let (mut at, mut base) = (0, first);
    while at < last {
        let more = if at < 2 * per { 0 } else { at / per - 1 };
        table[at] = (base, more as u8);
        base = base + (1 << more);
        at += 1;
    }
    table
}

// Most codes are looked up at once, and the few longer ones bit by bit.
const QUICK: u32 = 10;

// A set of Huffman codes. Each entry is a symbol and, in the low four bits,
// the length of its code: nothing at all where there is no such code.
struct Codes {
    quick: [u16; 1 << QUICK],
    counts: [u16; 16],
    symbols: [u16; 288],
}

impl Default for Codes {
    fn default() -> Self {
        Self {
            quick: [0; 1 << QUICK],
            counts: [0; 16],
            symbols: [0; 288],
        }
    }
}

impl Codes {
    // From the length of each symbol's code. Too many codes cannot be told
    // apart. Too few are fine until one that does not exist is met.
    fn set(&mut self, lengths: &[u8]) -> Result<(), Stop> {
        self.quick.fill(0);
        self.counts.fill(0);
        for &len in lengths {
            self.counts[usize::from(len)] += 1;
        }
        self.counts[0] = 0;
        let mut starts = [0; 16];
        let mut codes = [0_u32; 16];
        for len in 1..16 {
            starts[len] = starts[len - 1] + self.counts[len - 1];
            codes[len] = (codes[len - 1] + u32::from(self.counts[len - 1])) << 1;
            if codes[len] + u32::from(self.counts[len]) > 1 << len {
                return DAMAGED;
            }
        }
        for (symbol, &len) in lengths.iter().enumerate().filter(|(_, len)| **len > 0) {
            let entry = &mut starts[usize::from(len)];
            self.symbols[usize::from(*entry)] = symbol as u16;
            *entry += 1;
            let code = codes[usize::from(len)];
            codes[usize::from(len)] += 1;
            if u32::from(len) <= QUICK {
                let first = (code << (32 - len)).reverse_bits() as usize;
                for at in (first..1 << QUICK).step_by(1 << len) {
                    self.quick[at] = (symbol as u16) << 4 | u16::from(len);
                }
            }
        }
        Ok(())
    }

    #[inline]
    fn next(&self, bits: u64) -> u32 {
        match self.quick[bits as usize & ((1 << QUICK) - 1)] {
            0 => self.long(bits),
            entry => entry.into(),
        }
    }

    fn long(&self, bits: u64) -> u32 {
        let (mut code, mut first, mut at) = (0, 0, 0);
        for len in 1..16 {
            code |= (bits >> (len - 1)) as u32 & 1;
            let count = u32::from(self.counts[len]);
            if code < first + count {
                let symbol = self.symbols[(at + code - first) as usize];
                return u32::from(symbol) << 4 | len as u32;
            }
            at += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 150 letters and 32,000 dots, four times over, so repeats reach back
    // nearly as far as they can and past several windows.
    const FAR: &[u8] = b"\
        \xed\xdd\xdba\x83\x20\x00\x00\xc0\x8d\xba\x13\x08V%F\xf1\x11\x95\xe9\xfb\xd3!\xf2q\xb7\xc8\
        \xd5\xb3\xb5\xf5\x18\xb7+\x1f\xb1\xe4W\x1cb\xaa\xf39\xac\xfd\x13\xef=\x8f[\xe9\xd2\xb6\xbc\
        \xb7<\xe78\xb5\xe7\xf8\xcc\xf9\xde\xf7a\x09\xa1\xef\xd3\xdd\xf7]\xb7\xfdN\xe9\x5c\xba\xb3\
        \x94R\xefi>\xae\xe9\xda\xd3\xeb\xfdL\xe3\xda\x87\xd8jZ\xa6\xeeX^g*k\xf7\xb4<\x9ci\xbfBh5\
        \xfc~\x8e\x10?\xd7z\xd72\x86\x96\xcb;\xdf)MO\xbf\xb4#\xfe\x00\x00\x00\x00\x00\x00\x00\x00\
        \x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\
        \x00\xfc\xabVv\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\
        \x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\xe0\xabY\xd9\x01\x00\x00\x00\x00\x00\x00\x00\
        \x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\
        \x80\xeffe\x07\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\
        \x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\xbe\xdb\x1f";

    // What `data` unfolds to, read `cut` bytes at a time.
    fn unfold(data: &[u8], cut: usize) -> (Vec<u8>, Result<(), Stop>) {
        let (mut rest, mut all) = (data, vec![]);
        let mut fill = |into: &mut [u8]| {
            let n = rest.len().min(cut).min(into.len());
            into[..n].copy_from_slice(&rest[..n]);
            rest = &rest[n..];
            Ok(n)
        };
        let result = Inflate::default().run(&mut fill, &mut |piece| {
            assert!(piece.len() <= FULL + SLACK);
            all.extend_from_slice(piece);
            Ok(())
        });
        (all, result)
    }

    #[test]
    fn every_kind_of_block_is_unfolded_however_it_is_cut() {
        let mut far = vec![];
        let mut x = 1_u32;
        for _ in 0..150 {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            far.push(b'a' + ((x >> 16) % 26) as u8);
        }
        far.resize(32150, b'.');
        let far = far.repeat(4);
        let fixed = b"\xcbH\xcd\xc9\xc9W\xc8@\x90:\x0aI\x99%\xa9\x00";
        // One that is not the last, then one in the block after it.
        let stored = b"\x00\x03\x00\xfc\xffabc\x01\x02\x00\xfd\xffde";
        for cut in [1, 7, INPUT] {
            assert!(unfold(FAR, cut) == (far.clone(), Ok(())));
            assert_eq!(
                unfold(fixed, cut),
                (b"hello hello hello, bite".to_vec(), Ok(()))
            );
            assert_eq!(unfold(stored, cut), (b"abcde".to_vec(), Ok(())));
        }
    }

    #[test]
    fn damage_is_never_more_than_unreadable() {
        for at in 0..FAR.len() {
            assert_eq!(unfold(&FAR[..at], INPUT).1, DAMAGED, "cut at {at}");
            let mut bad = FAR.to_vec();
            bad[at] ^= 1 << (at % 8);
            let _ = unfold(&bad, INPUT);
        }
    }

    // Blocks that hold nothing but their own tables.
    #[test]
    fn tables_without_text_are_given_up() {
        let mut lengths = [0; 18];
        // Of the codes for lengths, only those for 18 and 1 are there.
        (lengths[2], lengths[17]) = (1, 1);
        let mut block = vec![(0, 1), (2, 2), (0, 5), (0, 5), (14, 4)];
        block.extend(lengths.map(|len| (len, 3)));
        // 256 nothings, then one code for the end of the block and one for a
        // distance, then that end.
        block.extend([(1, 1), (127, 7), (1, 1), (107, 7), (0, 1), (0, 1), (0, 1)]);
        let mut data = vec![];
        let (mut bits, mut count) = (0_u64, 0);
        for (value, len) in block.repeat(1000) {
            bits |= value << count;
            count += len;
            while count >= 8 {
                data.push(bits as u8);
                bits >>= 8;
                count -= 8;
            }
        }
        let mut tables = Inflate::default();
        let mut left = data.len();
        let mut fill = |into: &mut [u8]| {
            let n = left.min(into.len()).min(16);
            into[..n].copy_from_slice(&data[data.len() - left..][..n]);
            left -= n;
            Ok(n)
        };
        assert_eq!(tables.run(&mut fill, &mut |_| Ok(())), DAMAGED);
        // Half way, not at the end of the data.
        assert!(left > data.len() / 3 && left < data.len() * 2 / 3);
    }

    #[test]
    fn nothing_is_read_after_enough() {
        let mut rest = FAR;
        let mut fill = |into: &mut [u8]| {
            let n = rest.len().min(into.len());
            into[..n].copy_from_slice(&rest[..n]);
            rest = &rest[n..];
            Ok(n)
        };
        let mut calls = 0;
        let result = Inflate::default().run(&mut fill, &mut |_| {
            calls += 1;
            Err(Stop::Enough)
        });
        assert_eq!((result, calls), (Err(Stop::Enough), 1));
    }
}
