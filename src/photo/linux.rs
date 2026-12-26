//! JPEG, PNG and BMP, by the code that already comes with the window.
use super::{Photo, aim, turned};
use image::{ExtendedColorType::*, ImageDecoder, ImageReader, Limits};
use std::io::Cursor;

// The most a picture may take once unpacked, before it is made smaller.
const MOST_UNPACKED: u64 = 600 << 20;

pub fn read(bytes: Vec<u8>, room: [u32; 2]) -> Option<Photo> {
    let mut reader = ImageReader::new(Cursor::new(bytes));
    let mut limits = Limits::default();
    limits.max_alloc = Some(MOST_UNPACKED);
    reader.limits(limits);
    let mut decoder = reader.with_guessed_format().ok()?.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    let of = [width, height];
    let way = decoder.orientation().map_or(1, |o| o.to_exif().into());
    let size = aim(of, way, room)?;
    // How many numbers a pixel has, and whether each takes two bytes.
    let (parts, wide) = match decoder.color_type().into() {
        L8 => (1, false),
        La8 => (2, false),
        Rgb8 => (3, false),
        Rgba8 => (4, false),
        L16 => (1, true),
        La16 => (2, true),
        Rgb16 => (3, true),
        Rgba16 => (4, true),
        _ => return None,
    };
    let total = decoder.total_bytes();
    let row = width as usize * parts * if wide { 2 } else { 1 };
    if total > MOST_UNPACKED || total != row as u64 * u64::from(height) {
        return None;
    }
    let mut held = vec![0; total as usize];
    decoder.read_image(&mut held).ok()?;
    let rows = held.chunks_exact(row);
    let rgba = match (parts, wide) {
        (1, false) => shrink(rows, of, size, |[l]: [u8; 1]| [l, l, l, 255]),
        (2, false) => shrink(rows, of, size, |[l, a]: [u8; 2]| [l, l, l, a]),
        (3, false) => shrink(rows, of, size, |[r, g, b]: [u8; 3]| [r, g, b, 255]),
        (4, false) => shrink(rows, of, size, |pixel: [u8; 4]| pixel),
        // Of two bytes only the higher one can be seen.
        (1, _) => shrink(rows, of, size, |p: [u8; 2]| {
            let l = high(p);
            [l, l, l, 255]
        }),
        (2, _) => shrink(rows, of, size, |[a, b, c, d]: [u8; 4]| {
            let l = high([a, b]);
            [l, l, l, high([c, d])]
        }),
        (3, _) => shrink(rows, of, size, |[a, b, c, d, e, f]: [u8; 6]| {
            [high([a, b]), high([c, d]), high([e, f]), 255]
        }),
        _ => shrink(rows, of, size, |[a, b, c, d, e, f, g, h]: [u8; 8]| {
            [high([a, b]), high([c, d]), high([e, f]), high([g, h])]
        }),
    };
    Some(turned(rgba, size, of, way))
}

fn high(two: [u8; 2]) -> u8 {
    (u16::from_ne_bytes(two) >> 8) as u8
}

/// Which of `to` places the one at `at` of `from` falls in, how much of it
/// does, and how much falls in the next. All of them together make one whole.
fn falls(at: u32, from: u32, to: u32) -> (usize, f32, f32) {
    let (at, from, to) = (u64::from(at), u64::from(from), u64::from(to));
    let (begins, ends) = (at * to, (at + 1) * to);
    let place = begins / from;
    let here = ends.min((place + 1) * from) - begins;
    let all = from as f32;
    let next = to - here;
    (place as usize, here as f32 / all, next as f32 / all)
}

/// Makes a picture smaller by weighing every pixel by how much of it falls in
/// each new one. `N` is how many bytes one takes, and `color` what they mean.
fn shrink<'a, const N: usize>(
    rows: impl Iterator<Item = &'a [u8]>,
    of: [u32; 2],
    size: [u32; 2],
    color: impl Fn([u8; N]) -> [u8; 4],
) -> Vec<u8> {
    let wide = size[0] as usize;
    let mut out = Vec::with_capacity(wide * size[1] as usize * 4);
    let across: Vec<_> = (0..of[0]).map(|x| falls(x, of[0], size[0])).collect();
    // One place more, for the nothing that falls beyond the last.
    let mut line = vec![[0_f32; 4]; wide + 1];
    let mut sum = line.clone();
    let mut finish = |sum: &mut Vec<[f32; 4]>| {
        for pixel in &mut sum[..wide] {
            let [r, g, b, a] = *pixel;
            let full = if a > 0. { 255. / a } else { 0. };
            out.extend([r * full, g * full, b * full, a].map(|n| (n + 0.5) as u8));
        }
        sum.fill([0.; 4]);
    };
    for (y, row) in (0..of[1]).zip(rows) {
        line.fill([0.; 4]);
        for (pixel, &(place, here, next)) in row.as_chunks::<N>().0.iter().zip(&across) {
            let [r, g, b, a] = color(*pixel).map(f32::from);
            // What cannot be seen gives no color to what is beside it.
            let by = a / 255.;
            let pixel = [r * by, g * by, b * by, a];
            for i in 0..4 {
                line[place][i] += pixel[i] * here;
                line[place + 1][i] += pixel[i] * next;
            }
        }
        let (_, here, next) = falls(y, of[1], size[1]);
        let add = |sum: &mut Vec<[f32; 4]>, by: f32| {
            for (to, from) in sum.iter_mut().zip(&line) {
                for i in 0..4 {
                    to[i] += from[i] * by;
                }
            }
        };
        add(&mut sum, here);
        // The row that ends here is done.
        let ends = u64::from(y + 1) * u64::from(size[1]);
        if ends / u64::from(of[1]) > u64::from(y) * u64::from(size[1]) / u64::from(of[1]) {
            finish(&mut sum);
            add(&mut sum, next);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pixel_counts_by_how_much_of_it_is_there() {
        let gray = |l: [u8; 1]| [l[0], l[0], l[0], 255];
        let small = |from: &[u8], of: [u32; 2], size| {
            let out = shrink(from.chunks(of[0] as usize), of, size, gray);
            out.chunks(4).map(|p| p[0]).collect::<Vec<_>>()
        };
        assert_eq!(small(&[0, 100, 200, 40], [2, 2], [1, 1]), [85]);
        assert_eq!(small(&[1, 2, 3, 4], [2, 2], [2, 2]), [1, 2, 3, 4]);
        // Three into two: each takes one and half of the middle one.
        assert_eq!(small(&[0, 90, 240], [3, 1], [2, 1]), [30, 190]);
        assert_eq!(small(&[0, 90, 240], [1, 3], [1, 2]), [30, 190]);
        for (w, h) in [(1_u32, 1_u32), (7, 5), (100, 3), (333, 222)] {
            for size in [[1, 1], [w, h], [w.div_ceil(2), h.div_ceil(3)]] {
                let all = small(&vec![200; (w * h) as usize], [w, h], size);
                assert_eq!(all, vec![200; (size[0] * size[1]) as usize], "{w} {h}");
            }
        }
        // What cannot be seen has no color to give.
        let pair = [[255, 0, 0, 255], [0, 255, 0, 0]].concat();
        let out = shrink(pair.chunks(8), [2, 1], [1, 1], |p: [u8; 4]| p);
        assert_eq!(out, [255, 0, 0, 128]);
    }
}
