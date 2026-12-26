//! What kind of picture a file is and how large, from its first bytes, before
//! anything unpacks it.
use super::{MOST_PIXELS, Refused};
use std::io::{Read, Seek, SeekFrom};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Png,
    Jpeg,
    Gif,
    Bmp,
    Webp,
    Tiff,
    /// HEIC and AVIF, which share a container.
    Heif,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Picture {
    #[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
    pub kind: Kind,
    /// As stored, before any turning its camera asked for.
    pub width: u32,
    pub height: u32,
    /// Its camera asked for it to be turned. Looked for in JPEG files only.
    #[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
    pub turned: bool,
}

const DAMAGED: Refused = Refused::Picture("The picture is damaged.");

// How far into a HEIF file its sizes are looked for.
const HEIF_HEAD: u64 = 256 << 10;

/// Reads the header, or refuses what is damaged, too big or no picture.
pub fn read(file: &mut (impl Read + Seek)) -> Result<Picture, Refused> {
    let mut head = vec![];
    file.take(32)
        .read_to_end(&mut head)
        .map_err(|_| super::UNREADABLE)?;
    let kind = kind(&head).ok_or(Refused::Picture("Not a kind of picture that can be read."))?;
    let mut way = 1;
    let (width, height) = match kind {
        Kind::Png => png(&head),
        Kind::Gif => Some((u16le(&head, 6)?, u16le(&head, 8)?)),
        Kind::Bmp => bmp(&head),
        Kind::Webp => webp(&head),
        Kind::Jpeg => jpeg(file, &mut way),
        Kind::Tiff => tiff(file, 0).map(|t| (t.width, t.height)),
        Kind::Heif => heif(file),
    }
    .filter(|&(w, h)| w > 0 && h > 0)
    .ok_or(DAMAGED)?;
    if u64::from(width) * u64::from(height) > MOST_PIXELS {
        return Err(Refused::Picture("The picture is too large."));
    }
    Ok(Picture {
        kind,
        width,
        height,
        turned: way > 1,
    })
}

/// Which way up a JPEG is, 1 being as stored.
#[cfg(all(windows, feature = "desktop"))]
pub fn way(jpeg_file: &[u8]) -> Option<u32> {
    let mut way = 1;
    let jpeg_file = jpeg_file
        .starts_with(&[0xff, 0xd8, 0xff])
        .then_some(jpeg_file)?;
    jpeg(&mut std::io::Cursor::new(jpeg_file), &mut way).map(|_| way)
}

fn kind(head: &[u8]) -> Option<Kind> {
    let brand = head.get(8..12).unwrap_or_default();
    Some(match head {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Kind::Png,
        [0xff, 0xd8, 0xff, ..] => Kind::Jpeg,
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Kind::Gif,
        [b'B', b'M', ..] => Kind::Bmp,
        [b'R', b'I', b'F', b'F', ..] if brand == b"WEBP" => Kind::Webp,
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => Kind::Tiff,
        [_, _, _, _, b'f', b't', b'y', b'p', ..]
            if matches!(brand, b"heic" | b"heix" | b"mif1" | b"msf1" | b"avif") =>
        {
            Kind::Heif
        }
        _ => return None,
    })
}

fn part<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..)?.first_chunk().copied()
}

fn u16le(bytes: &[u8], at: usize) -> Result<u32, Refused> {
    part(bytes, at)
        .map(|b| u16::from_le_bytes(b).into())
        .ok_or(DAMAGED)
}

fn png(head: &[u8]) -> Option<(u32, u32)> {
    // The header has to come first, and is always 13 bytes long.
    (head.get(8..16)? == b"\0\0\0\rIHDR").then_some(())?;
    Some((
        u32::from_be_bytes(part(head, 16)?),
        u32::from_be_bytes(part(head, 20)?),
    ))
}

fn bmp(head: &[u8]) -> Option<(u32, u32)> {
    if u32::from_le_bytes(part(head, 14)?) == 12 {
        return Some((u16le(head, 18).ok()?, u16le(head, 20).ok()?));
    }
    // A height below nothing says the rows run downwards.
    Some((
        u32::try_from(i32::from_le_bytes(part(head, 18)?)).ok()?,
        i32::from_le_bytes(part(head, 22)?).unsigned_abs(),
    ))
}

fn webp(head: &[u8]) -> Option<(u32, u32)> {
    match head.get(12..16)? {
        b"VP8 " => (head.get(23..26)? == [0x9d, 1, 0x2a]).then_some((
            u16le(head, 26).ok()? & 0x3fff,
            u16le(head, 28).ok()? & 0x3fff,
        )),
        b"VP8L" => {
            let bits = u32::from_le_bytes(part(head, 21)?);
            (head[20] == 0x2f).then_some(((bits & 0x3fff) + 1, (bits >> 14 & 0x3fff) + 1))
        }
        b"VP8X" => {
            let size = |at| {
                let [a, b, c] = part(head, at)?;
                Some(u32::from_le_bytes([a, b, c, 0]) + 1)
            };
            Some((size(24)?, size(27)?))
        }
        _ => None,
    }
}

fn take<const N: usize>(file: &mut impl Read) -> Option<[u8; N]> {
    let mut held = [0; N];
    file.read_exact(&mut held).ok()?;
    Some(held)
}

/// Steps from part to part up to the one with the size.
fn jpeg(file: &mut (impl Read + Seek), way: &mut u32) -> Option<(u32, u32)> {
    file.seek(SeekFrom::Start(2)).ok()?;
    // Far more parts than any camera writes, and an end to a made-up file.
    for _ in 0..2000 {
        let [0xff, mut mark] = take(file)? else {
            return None;
        };
        // Any number of these may pad.
        for _ in 0..64 {
            if mark == 0xff {
                [mark] = take(file)?;
            }
        }
        match mark {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                let [_, _, _, h1, h2, w1, w2] = take(file)?;
                return Some((
                    u16::from_be_bytes([w1, w2]).into(),
                    u16::from_be_bytes([h1, h2]).into(),
                ));
            }
            0x01 => {}
            // The pixels or the end, with no size before them.
            0 | 0xd0..=0xda | 0xff => return None,
            _ => {
                let long: u16 = u16::from_be_bytes(take(file)?);
                let start = file.stream_position().ok()?;
                // What the camera noted is a small TIFF of its own.
                if mark == 0xe1 && long >= 16 && take(file)? == *b"Exif\0\0" {
                    *way = tiff(file, start + 6).map_or(*way, |t| t.way.max(*way));
                }
                let next = start + u64::from(long.saturating_sub(2));
                file.seek(SeekFrom::Start(next)).ok()?;
            }
        }
    }
    None
}

/// What a TIFF says of its first picture. Nothing is 0.
#[derive(Default)]
struct Tiff {
    width: u32,
    height: u32,
    /// Which way up it is, 1 being as stored.
    way: u32,
}

/// Reads the TIFF that starts at `base`.
fn tiff(file: &mut (impl Read + Seek), base: u64) -> Option<Tiff> {
    file.seek(SeekFrom::Start(base)).ok()?;
    let head: [u8; 8] = take(file)?;
    let little = head[0] == b'I';
    let short = |b: [u8; 2]| match little {
        true => u16::from_le_bytes(b),
        false => u16::from_be_bytes(b),
    };
    let long = |b: [u8; 4]| match little {
        true => u32::from_le_bytes(b),
        false => u32::from_be_bytes(b),
    };
    let at = base + u64::from(long(part(&head, 4)?));
    file.seek(SeekFrom::Start(at)).ok()?;
    let count = short(take(file)?);
    let mut said = Tiff::default();
    for _ in 0..count.min(1000) {
        let entry: [u8; 12] = take(file)?;
        let value = match short(part(&entry, 2)?) {
            3 => short(part(&entry, 8)?).into(),
            4 => long(part(&entry, 8)?),
            _ => continue,
        };
        match short(part(&entry, 0)?) {
            256 => said.width = value,
            257 => said.height = value,
            274 => said.way = value,
            _ => {}
        }
    }
    Some(said)
}

/// The largest size a HEIF file names, for the picture itself or the tiles
/// and thumbnails with it.
fn heif(file: &mut (impl Read + Seek)) -> Option<(u32, u32)> {
    file.rewind().ok()?;
    let mut held = vec![];
    file.take(HEIF_HEAD).read_to_end(&mut held).ok()?;
    memchr::memmem::find_iter(&held, b"ispe")
        .filter_map(|at| {
            // The name, four bytes of version and flags, then the size.
            let width = u32::from_be_bytes(part(&held, at + 8)?);
            Some((width, u32::from_be_bytes(part(&held, at + 12)?)))
        })
        .max_by_key(|&(w, h)| u64::from(w) * u64::from(h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn size(bytes: &[u8]) -> Result<(Kind, u32, u32), Refused> {
        read(&mut Cursor::new(bytes)).map(|p| (p.kind, p.width, p.height))
    }

    fn examples() -> Vec<(Kind, Vec<u8>)> {
        let hex = |parts: &[&[u8]]| parts.concat();
        vec![
            (
                Kind::Png,
                hex(&[
                    b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR",
                    &[0, 0, 1, 44, 0, 0, 0, 200],
                ]),
            ),
            (Kind::Gif, hex(&[b"GIF89a", &[44, 1, 200, 0]])),
            (
                Kind::Bmp,
                hex(&[
                    b"BM",
                    &[0; 12],
                    &[40, 0, 0, 0, 44, 1, 0, 0],
                    &(-200_i32).to_le_bytes(),
                ]),
            ),
            (
                Kind::Bmp,
                hex(&[b"BM", &[0; 12], &[12, 0, 0, 0, 44, 1, 200, 0]]),
            ),
            (
                Kind::Webp,
                hex(&[
                    b"RIFF\0\0\0\0WEBPVP8 ",
                    &[0; 7],
                    &[0x9d, 1, 0x2a, 44, 1, 200, 0],
                ]),
            ),
            (
                Kind::Webp,
                hex(&[
                    b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0\x2f",
                    &(299_u32 | 199 << 14).to_le_bytes(),
                ]),
            ),
            (
                Kind::Webp,
                hex(&[b"RIFF\0\0\0\0WEBPVP8X", &[0; 8], &[43, 1, 0, 199, 0, 0]]),
            ),
            (
                Kind::Jpeg,
                hex(&[
                    &[0xff, 0xd8, 0xff, 0xe0, 0, 4, 9, 9],
                    &[0xff, 0xff, 0xc2, 0, 17, 8, 0, 200, 1, 44],
                ]),
            ),
            (
                Kind::Tiff,
                hex(&[
                    &[b'I', b'I', 42, 0, 8, 0, 0, 0, 2, 0],
                    &[0, 1, 3, 0, 1, 0, 0, 0, 44, 1, 0, 0],
                    &[1, 1, 4, 0, 1, 0, 0, 0, 200, 0, 0, 0],
                ]),
            ),
            (
                Kind::Tiff,
                hex(&[
                    &[b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 2],
                    &[1, 0, 0, 3, 0, 0, 0, 1, 1, 44, 0, 0],
                    &[1, 1, 0, 4, 0, 0, 0, 1, 0, 0, 0, 200],
                ]),
            ),
            (
                Kind::Heif,
                hex(&[
                    b"\0\0\0\x18ftypheic",
                    &[0; 12],
                    b"\0\0\0\x14ispe\0\0\0\0\0\0\0\x40\0\0\0\x40",
                    b"\0\0\0\x14ispe\0\0\0\0\0\0\x01\x2c\0\0\0\xc8",
                ]),
            ),
        ]
    }

    #[test]
    fn every_kind_tells_its_size() {
        for (kind, bytes) in examples() {
            assert_eq!(size(&bytes), Ok((kind, 300, 200)));
        }
    }

    #[test]
    fn a_turned_photo_is_known() {
        for (way, turned) in [(1, false), (6, true)] {
            let bytes = [
                &[0xff, 0xd8, 0xff, 0xe1, 0, 34][..],
                b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0",
                &[0x12, 1, 3, 0, 1, 0, 0, 0, way, 0, 0, 0],
                &[0, 0, 0, 0, 0xff, 0xc0, 0, 17, 8, 0, 200, 1, 44],
            ]
            .concat();
            let picture = read(&mut Cursor::new(&bytes)).unwrap();
            assert_eq!((picture.width, picture.height), (300, 200));
            assert_eq!(picture.turned, turned);
        }
    }

    #[test]
    fn damaged_and_huge_pictures_are_refused() {
        for (kind, bytes) in examples() {
            // Cut short anywhere, and with any one byte changed.
            for n in 0..bytes.len() {
                if let Ok((k, w, h)) = size(&bytes[..n]) {
                    // Only the smaller size of two was left.
                    assert_eq!((k, w, h), (Kind::Heif, 64, 64), "{kind:?} cut at {n}");
                }
                for b in 0..=255 {
                    let mut wrong = bytes.clone();
                    wrong[n] = b;
                    if let Ok((_, w, h)) = size(&wrong) {
                        assert!(w > 0 && h > 0 && u64::from(w) * u64::from(h) <= MOST_PIXELS);
                    }
                }
            }
        }
        let mut bomb = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bomb.extend([0x7f, 0xff, 0xff, 0xff, 0x7f, 0xff, 0xff, 0xff]);
        assert_eq!(
            size(&bomb),
            Err(Refused::Picture("The picture is too large."))
        );
        assert!(size(b"").is_err());
        assert!(size(b"/etc/passwd\n").is_err());
        // Padding or parts without end.
        assert!(size(&[0xff; 1 << 16]).is_err());
        let mut parts = vec![0xff, 0xd8];
        parts.extend([0xff, 0xe0, 0, 2].repeat(5000));
        assert!(size(&parts).is_err());
    }
}
