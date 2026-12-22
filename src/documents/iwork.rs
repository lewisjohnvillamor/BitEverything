//! Pages, Numbers and Keynote: records in Snappy blocks, in a zip. Texts are
//! whole in them, so the unpacked bytes are searched as they are, between
//! signs no text has.
use super::{Out, Source, Stop, window::Window};

// What a block unpacks to at most, and texts do not lean on others.
const BLOCK: usize = 1 << 16;

/// The member of the archive from `at` to `end`.
pub fn text(source: &Source, mut at: u64, end: u64, out: Out) -> Result<(), Stop> {
    let read = |at, into: &mut [u8]| source.read_packed(at, into);
    let mut window = Window::new(1 << 14, &read);
    let mut block = Vec::with_capacity(BLOCK);
    while at < end {
        let &[0, a, b, c, ..] = window.at(at, 4)? else {
            return Err(Stop::Unreadable);
        };
        at += 4;
        let stop = at + u64::from(u32::from_le_bytes([a, b, c, 0]));
        // How long it will be, which its end shows as well.
        while window.at(at, 1)?.first().is_some_and(|b| b & 0x80 != 0) {
            at += 1;
        }
        at += 1;
        block.clear();
        while at < stop {
            let data = window.at(at, 5)?;
            let mut parts = [0; 5];
            let n = data.len().min(5);
            parts[..n].copy_from_slice(&data[..n]);
            let [tag, a, b, c, d] = parts;
            let size = usize::from(tag >> 2);
            let (len, back, step) = match tag & 3 {
                // Bytes as they are.
                0 => {
                    let more = size.saturating_sub(59);
                    let long = u32::from_le_bytes([a, b, c, d]) as usize;
                    let mut len = match more {
                        0 => size,
                        4 => long,
                        _ => long & ((1 << (8 * more)) - 1),
                    }
                    .saturating_add(1);
                    at += 1 + more as u64;
                    if len > BLOCK - block.len() {
                        return Err(Stop::Unreadable);
                    }
                    while len > 0 {
                        let data = window.at(at, 1)?;
                        let n = data.len().min(len);
                        if n == 0 {
                            return Err(Stop::Unreadable);
                        }
                        block.extend_from_slice(&data[..n]);
                        at += n as u64;
                        len -= n;
                    }
                    continue;
                }
                // Bytes from further back, again.
                1 => (4 + size % 8, usize::from(tag >> 5) << 8 | usize::from(a), 2),
                2 => (size + 1, u16::from_le_bytes([a, b]).into(), 3),
                _ => (size + 1, u32::from_le_bytes([a, b, c, d]) as usize, 5),
            };
            if back == 0 || back > block.len() || len > BLOCK - block.len() || n < step {
                return Err(Stop::Unreadable);
            }
            for from in block.len() - back..block.len() - back + len {
                block.push(block[from]);
            }
            at += step as u64;
        }
        source.spend(block.len())?;
        out(&block)?;
    }
    out(b"\n")
}

#[cfg(test)]
mod tests {
    use crate::documents::{Format, Stop, tests::read};

    // An archive with this one member, which is not packed.
    fn archive(data: &[u8]) -> Vec<u8> {
        const NAME: &[u8] = b"Index/Document.iwa";
        let len = (data.len() as u32).to_le_bytes();
        let own = [b"PK\x03\x04", &[0; 22][..], &[18, 0, 0, 0], NAME, data].concat();
        let entry = [
            &b"PK\x01\x02"[..],
            &[0; 16],
            &len,
            &len,
            &[18, 0],
            &[0; 16],
            NAME,
            b"PK\x05\x06",
            &[0; 8],
            &64_u32.to_le_bytes(),
            &(own.len() as u32).to_le_bytes(),
            &[0; 2],
        ];
        [own, entry.concat()].concat()
    }

    #[test]
    fn blocks_unpack_and_damage_is_given_up() {
        // Each way a copy or a length is written, and one that overlaps
        // itself.
        let whole = b"\0\x17\0\0\x14\x10budge\x0d\x05\x06\x05\0\xf0\x03 end\x07\x04\0\0\0";
        let text = |data: &[u8]| read(Format::Zip, &archive(data));
        assert_eq!(text(whole), (Ok(()), "budgebudgebudg end e\n".into()));
        for cut in 0..whole.len() {
            assert!(!text(&whole[..cut]).1.contains("end e"));
        }
        // From before the start, no way back, and longer than a block.
        for odd in [
            &b"\0\x04\0\0\x05\x0d\x05\0"[..],
            b"\0\x05\0\0\x05\0a\x01\0",
            b"\0\x06\0\0\x05\xfc\xff\xff\xff\xff",
        ] {
            assert_eq!(text(odd), (Ok(()), String::new()));
        }
        assert_eq!(read(Format::Zip, b"PK\x03\x04").0, Err(Stop::Unreadable));
    }
}
