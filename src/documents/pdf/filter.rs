//! The data of a PDF stream, taken out of the ways it is packed in a piece
//! at a time.
use super::{
    super::{
        Out, Source, Stop,
        inflate::{Fill, Inflate},
    },
    crypt::Cipher,
};

pub enum Ascii {
    No,
    Hex,
    Base85,
}

pub enum Method {
    Stored,
    Flate,
    // Whether codes grow one entry early, as they nearly always do.
    Lzw(bool),
}

pub struct Packed {
    /// Where in the file it starts and ends.
    pub at: u64,
    pub end: u64,
    pub cipher: Cipher,
    pub ascii: Ascii,
    pub method: Method,
    /// Bytes in a row and in a pixel, if each row was written as how it
    /// differs from the one before.
    pub rows: Option<(usize, usize)>,
}

impl Packed {
    pub fn unfold(mut self, source: &Source, inflate: &mut Inflate, out: Out) -> Result<(), Stop> {
        let (mut group, mut n, mut done) = (0_u32, 0, false);
        let (cipher, at, end) = (&mut self.cipher, &mut self.at, self.end);
        let start = *at;
        let mut raw = |into: &mut [u8]| {
            let left = end.saturating_sub(*at).try_into().unwrap_or(usize::MAX);
            // Whole blocks of the cipher, as what is over would be lost to it.
            let most = left.min(into.len() / 16 * 16);
            let into = &mut into[..most];
            // Most streams end long before their first piece does.
            let read = match *at == start {
                true => source.read(*at, into)?,
                false => source.read_packed(*at, into)?,
            };
            *at += read as u64;
            Ok(cipher.apply(&mut into[..read]))
        };
        let mut fill = |into: &mut [u8]| match self.ascii {
            Ascii::No => raw(into),
            Ascii::Hex => {
                let mut to = 0;
                while to == 0 && !done {
                    let read = raw(into)?;
                    done = read == 0;
                    for i in 0..read {
                        done |= into[i] == b'>';
                        let digit = (into[i] as char).to_digit(16);
                        let Some(digit) = digit.filter(|_| !done) else {
                            continue;
                        };
                        group = group << 4 | digit;
                        n += 1;
                        if n % 2 == 0 {
                            into[to] = group as u8;
                            to += 1;
                        }
                    }
                }
                Ok(to)
            }
            // Read at the end of `into` and written from its start: one byte
            // can stand for four, so it never gets ahead.
            Ascii::Base85 => {
                let from = into.len() - into.len() / 5;
                let mut to = 0;
                while to == 0 && !done {
                    let read = raw(&mut into[from..])?;
                    let mut last = read == 0;
                    for i in from..from + read {
                        match into[i] {
                            b'z' if n == 0 => (group, n) = (0, 5),
                            b @ b'!'..=b'u' => {
                                group = group.wrapping_mul(85).wrapping_add((b - b'!').into());
                                n += 1;
                            }
                            b'~' => last = true,
                            _ => continue,
                        }
                        if last {
                            break;
                        }
                        if n == 5 {
                            into[to..to + 4].copy_from_slice(&group.to_be_bytes());
                            (group, n, to) = (0, 0, to + 4);
                        }
                    }
                    if last {
                        done = true;
                        // A short group at the end stands for fewer bytes.
                        for _ in n..5 {
                            group = group.wrapping_mul(85).wrapping_add(84);
                        }
                        let left = usize::saturating_sub(n, 1);
                        into[to..to + left].copy_from_slice(&group.to_be_bytes()[..left]);
                        to += left;
                    }
                }
                Ok(to)
            }
        };
        let mut row = Row::default();
        let rows = self.rows;
        let mut read = |piece: &[u8]| {
            source.spend(piece.len())?;
            match rows {
                Some((len, step)) => row.push(piece, len, step, out),
                None => out(piece),
            }
        };
        let result = match self.method {
            Method::Stored => inflate.copy(&mut fill, &mut read),
            Method::Lzw(early) => lzw(&mut fill, early, &mut read),
            Method::Flate => {
                // Two bytes say how it is packed, which is always the same.
                let mut head = 2;
                let mut fill = |into: &mut [u8]| {
                    loop {
                        let n = fill(into)?;
                        let skip = head.min(n);
                        head -= skip;
                        into.copy_within(skip..n, 0);
                        if n == 0 || n > skip {
                            return Ok(n - skip);
                        }
                    }
                };
                inflate.run(&mut fill, &mut read)
            }
        };
        // What came before any damage counts.
        if matches!(result, Ok(()) | Err(Stop::Unreadable)) {
            out(&row.done)?;
        }
        result
    }
}

// Rows and codes can stand for a byte each, and whoever reads them starts
// anew with every piece. So they are given out when this much is there.
const PIECE: usize = 1 << 14;

fn give(done: &mut Vec<u8>, out: Out) -> Result<(), Stop> {
    if done.len() >= PIECE {
        out(done)?;
        done.clear();
    }
    Ok(())
}

// Puts back together rows written as how they differ from the one before,
// as PNG has them.
#[derive(Default)]
struct Row {
    // How this row was written, and the row.
    now: Vec<u8>,
    before: Vec<u8>,
    done: Vec<u8>,
}

impl Row {
    fn push(&mut self, mut piece: &[u8], len: usize, step: usize, out: Out) -> Result<(), Stop> {
        self.before.resize(len + 1, 0);
        while !piece.is_empty() {
            let n = piece.len().min(len + 1 - self.now.len());
            self.now.extend_from_slice(&piece[..n]);
            piece = &piece[n..];
            if self.now.len() <= len {
                break;
            }
            let (now, before) = (&mut self.now, &self.before);
            for i in 1..=len {
                let left = if i > step { now[i - step] } else { 0 };
                let corner = if i > step { before[i - step] } else { 0 };
                let up = before[i];
                now[i] = now[i].wrapping_add(match now[0] {
                    1 => left,
                    2 => up,
                    3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                    4 => {
                        let far = |x: u8| {
                            let guess = i16::from(left) + i16::from(up) - i16::from(corner);
                            (guess - i16::from(x)).abs()
                        };
                        // The first of the nearest.
                        [left, up, corner]
                            .into_iter()
                            .min_by_key(|x| far(*x))
                            .unwrap_or(0)
                    }
                    _ => 0,
                });
            }
            self.done.extend_from_slice(&now[1..]);
            give(&mut self.done, out)?;
            std::mem::swap(&mut self.now, &mut self.before);
            self.now.clear();
        }
        Ok(())
    }
}

// The way of packing before Flate. Each code stands for that of an earlier
// one and a byte more.
fn lzw(fill: Fill, early: bool, out: Out) -> Result<(), Stop> {
    let mut done = vec![];
    let result = codes(fill, early, &mut done, out);
    if matches!(result, Ok(()) | Err(Stop::Unreadable)) {
        out(&done)?;
    }
    result
}

fn codes(fill: Fill, early: bool, done: &mut Vec<u8>, out: Out) -> Result<(), Stop> {
    const CLEAR: usize = 256;
    const END: usize = 257;
    const MOST: usize = 4096;
    let mut input = vec![0; 1 << 12];
    let mut table = vec![(0_u16, 0_u8); MOST];
    for (i, entry) in table[..256].iter_mut().enumerate() {
        entry.1 = i as u8;
    }
    let mut whole = [0; MOST];
    let (mut next, mut before) = (END + 1, None);
    let (mut bits, mut count) = (0_u32, 0);
    loop {
        let read = fill(&mut input)?;
        if read == 0 {
            return Ok(());
        }
        for &byte in &input[..read] {
            bits = bits << 8 | u32::from(byte);
            count += 8;
            let width = (next + usize::from(early)).ilog2().clamp(8, 11) + 1;
            if count < width {
                continue;
            }
            count -= width;
            let code = (bits >> count) as usize & ((1 << width) - 1);
            if code == END {
                return Ok(());
            }
            if code == CLEAR {
                (next, before) = (END + 1, None);
                continue;
            }
            // Its bytes from the last to the first. The code about to be made
            // is the one before with its own first byte again.
            let mut from = MOST;
            let mut at = code;
            if code >= next {
                at = before.filter(|_| code == next).ok_or(Stop::Unreadable)?;
                from -= 1;
            }
            loop {
                from = from.checked_sub(1).ok_or(Stop::Unreadable)?;
                whole[from] = table[at].1;
                if at < 256 {
                    break;
                }
                at = table[at].0.into();
            }
            let first = whole[from];
            if code >= next {
                whole[MOST - 1] = first;
            }
            if let Some(before) = before
                && next < MOST
            {
                table[next] = (before as u16, first);
                next += 1;
            }
            before = Some(code);
            done.extend_from_slice(&whole[from..]);
            give(done, out)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // As a file that grows while it is read can have them.
    #[test]
    fn data_after_the_end_is_none() {
        let path = std::env::temp_dir().join(format!("bit-grown-{}", std::process::id()));
        std::fs::write(&path, "longer than it was").unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let packed = Packed {
            at: 10,
            end: 5,
            cipher: Cipher::None,
            ascii: Ascii::No,
            method: Method::Stored,
            rows: None,
        };
        let source = Source::new(&file, 5, &|| false);
        let mut n = 0;
        let mut out = |piece: &[u8]| {
            n += piece.len();
            Ok(())
        };
        let end = packed.unfold(&source, &mut Inflate::default(), &mut out);
        assert_eq!((end, n), (Ok(()), 0));
    }

    #[test]
    fn rows_and_codes_come_out_as_they_went_in() {
        // From the PDF reference.
        let packed = [0x80, 0x0b, 0x60, 0x50, 0x22, 0x0c, 0x0c, 0x85, 0x01];
        let mut rest = &packed[..];
        let mut fill = |into: &mut [u8]| {
            let n = rest.len().min(2);
            into[..n].copy_from_slice(&rest[..n]);
            rest = &rest[n..];
            Ok(n)
        };
        let mut all = vec![];
        let mut out = |piece: &[u8]| {
            all.extend_from_slice(piece);
            Ok(())
        };
        assert_eq!(lzw(&mut fill, true, &mut out), Ok(()));
        assert_eq!(all, b"-----A---B");

        // Plain, left, up, mean, and nearest of the three.
        let rows = b"\0abc\x01a\x01\x01\x02\0\x01\0\x03\x01\x01\x01\x04\x01\0\x01";
        for cut in [1, 3, 20] {
            let (mut row, mut all) = (Row::default(), vec![]);
            for piece in rows.chunks(cut) {
                let mut out = |piece: &[u8]| {
                    all.extend_from_slice(piece);
                    Ok(())
                };
                row.push(piece, 3, 1, &mut out).unwrap();
            }
            all.extend(row.done);
            assert_eq!(all, b"abcabcacc1KX2KY");
        }
        // Rows of one byte are not given out one by one.
        let mut pieces = 0;
        let mut out = |_: &[u8]| {
            pieces += 1;
            Ok(())
        };
        let mut row = Row::default();
        row.push(&[0; 1 << 20], 1, 1, &mut out).unwrap();
        assert_eq!(pieces, 32);
    }
}
