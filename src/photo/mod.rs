//! A picture made small enough to look at, for the preview.
//!
//! Pictures are not trusted and the system's code for them is not memory
//! safe, so another process unpacks each one: the app started once more with
//! `ASK`. It is given the bytes through its input and never a path, may take
//! only so much memory and time, and ends with its one answer.
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod system;
#[cfg(windows)]
#[path = "windows.rs"]
mod system;

use crate::eject::Pass;
#[cfg(windows)]
use crate::pictures::machine;
use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{RecvTimeoutError, channel},
    time::{Duration, Instant},
};

/// The argument that makes the app the helper. The room for the picture
/// follows it, as a width and a height.
pub const ASK: &str = "--show-picture";

// Before every answer. Another version of the app, put in place while this
// one ran, has to say something else here if any of this changes.
const HELLO: &[u8; 8] = b"BitShow1";
/// The longest side ever asked for, which every graphics card can hold.
pub const MOST_SIDE: u32 = 2048;
// The largest file read, and the most pixels in it: twice what the cameras of
// phones store at most.
const MOST_BYTES: u64 = 100 << 20;
const MOST_PIXELS: u64 = 110_000_000;
// The most memory the helper may take.
const MEMORY: u64 = 1 << 30;
// The longest it may take once it has the whole file.
const LONGEST: Duration = Duration::from_secs(20);
// How often a wait looks up to ask whether to go on.
const STEP: Duration = Duration::from_millis(20);

/// A picture the right way up, no larger than was asked for.
#[derive(Debug, PartialEq)]
pub struct Photo {
    pub size: [u32; 2],
    /// Four bytes a pixel, with colors not multiplied by how opaque it is.
    pub rgba: Vec<u8>,
    /// The size it has in full.
    pub of: [u32; 2],
}

/// Whether a file with this extension, in lower case, is worth trying.
pub fn known(extension: &str) -> bool {
    crate::ocr::ENDINGS.contains(&extension)
        // Windows reads these too, the last with an extension from its Store.
        || cfg!(windows)
            && matches!(
                extension,
                "ico" | "dib" | "jxr" | "dng" | "cr2" | "cr3" | "nef" | "arw"
            )
}

/// The app as it runs now, also where a new version has since taken its place.
pub fn helper() -> PathBuf {
    if cfg!(target_os = "linux") {
        return "/proc/self/exe".into();
    }
    std::env::current_exe().unwrap_or_default()
}

/// Unpacks the one picture it is given and ends.
pub fn serve(room: impl Iterator<Item = std::ffi::OsString>) -> ! {
    #[cfg(windows)]
    machine::last_in_line();
    let room: Vec<u32> = room.filter_map(|n| n.to_str()?.parse().ok()).collect();
    if let [width, height] = room[..]
        && let Some(photo) = take(&mut io::stdin().lock(), [width, height])
    {
        let mut out = io::stdout().lock();
        let _ = put(&mut out, &photo).and_then(|()| out.flush());
    }
    std::process::exit(0)
}

fn take(from: &mut impl Read, room: [u32; 2]) -> Option<Photo> {
    let mut bytes = vec![];
    from.take(MOST_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MOST_BYTES {
        return None;
    }
    system::read(bytes, room.map(|side| side.clamp(1, MOST_SIDE)))
}

fn put(to: &mut impl Write, photo: &Photo) -> io::Result<()> {
    to.write_all(HELLO)?;
    for n in photo.size.iter().chain(&photo.of) {
        to.write_all(&n.to_le_bytes())?;
    }
    to.write_all(&photo.rgba)
}

/// The answer, if it is one and no larger than asked for.
fn answer(from: &mut impl Read, room: [u32; 2]) -> Option<Photo> {
    let mut head = [0; 24];
    from.read_exact(&mut head).ok()?;
    let number = |at: usize| u32::from_le_bytes([8, 9, 10, 11].map(|i| head[at * 4 + i]));
    let (size, of) = ([number(0), number(1)], [number(2), number(3)]);
    if !head.starts_with(HELLO)
        || size.contains(&0)
        || size[0] > room[0].min(MOST_SIDE)
        || size[1] > room[1].min(MOST_SIDE)
    {
        return None;
    }
    let mut rgba = vec![0; size[0] as usize * size[1] as usize * 4];
    from.read_exact(&mut rgba).ok()?;
    Some(Photo { size, rgba, of })
}

/// Ends the helper when dropped.
struct Running {
    child: Child,
    #[cfg(windows)]
    _job: Option<std::os::windows::io::OwnedHandle>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn begin(program: &Path, room: [u32; 2]) -> io::Result<Running> {
    let mut command = Command::new(program);
    command
        .arg(ASK)
        .args(room.map(|side| side.to_string()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
        machine::step_off(&mut command);
    }
    #[cfg(unix)]
    {
        command.current_dir("/");
        // Only plain system calls are made between the fork and the start.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut command, || {
                crate::ocr::bounds(LONGEST, MEMORY);
                Ok(())
            });
        }
    }
    #[cfg_attr(unix, expect(unused_mut))]
    let mut running = Running {
        child: command.spawn()?,
        #[cfg(windows)]
        _job: None,
    };
    // Before it is given anything, so it never reads without limits.
    #[cfg(windows)]
    {
        running._job = Some(machine::job(&running.child, MEMORY)?);
    }
    Ok(running)
}

/// The picture in `file`, no larger than `room`, unpacked by `program`, which
/// has to call `serve` when its first argument is `ASK`. Holds on to `pass`
/// only while the file is read. Given up soon after `stop` says, but not
/// before a disk that does not answer lets go of the file: the caller counts
/// how many wait for it.
pub fn look(
    program: &Path,
    mut file: File,
    room: [u32; 2],
    pass: Pass,
    stop: &dyn Fn() -> bool,
) -> Option<Photo> {
    if stop() || file.metadata().ok()?.len() > MOST_BYTES {
        return None;
    }
    let mut running = begin(program, room).ok()?;
    let mut input = running.child.stdin.take()?;
    let mut output = running.child.stdout.take()?;
    let (tx, rx) = channel();
    // Another thread, as a disk or the helper can hold it up for as long as
    // it likes. It ends with the helper.
    let begun = std::thread::Builder::new().spawn(move || {
        let mut piece = vec![0; 1 << 16];
        let mut left = MOST_BYTES as usize;
        loop {
            let most = left.min(piece.len());
            match file.read(&mut piece[..most]) {
                Ok(0) => break,
                Ok(n) if !pass.leaving() && input.write_all(&piece[..n]).is_ok() => left -= n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                _ => return,
            }
        }
        drop((piece, file, input, pass));
        if tx.send(None).is_ok() {
            let _ = tx.send(answer(&mut output, room));
        }
    });
    let reader = begun.ok()?;
    let mut fed = None;
    let photo = loop {
        if stop() || fed.is_some_and(|at: Instant| at.elapsed() >= LONGEST) {
            break None;
        }
        match rx.recv_timeout(STEP) {
            Ok(None) if fed.is_none() => fed = Some(Instant::now()),
            Ok(photo) => break photo,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break None,
        }
    };
    // Without the helper there is only the disk left to wait for.
    drop(running);
    let _ = reader.join();
    photo
}

/// The largest size of the same shape that fits in `room`, never larger than
/// it is.
fn fit([width, height]: [u32; 2], room: [u32; 2]) -> [u32; 2] {
    let (w, h) = (f64::from(width), f64::from(height));
    let scale = (f64::from(room[0]) / w).min(f64::from(room[1]) / h).min(1.);
    [
        ((w * scale).round() as u32).clamp(1, room[0]),
        ((h * scale).round() as u32).clamp(1, room[1]),
    ]
}

/// What to make a picture of this size into before it is turned, or nothing
/// where it is empty or too large.
fn aim(of: [u32; 2], way: u16, room: [u32; 2]) -> Option<[u32; 2]> {
    let pixels = u64::from(of[0]) * u64::from(of[1]);
    let room = if on_its_side(way) {
        [room[1], room[0]]
    } else {
        room
    };
    (1..=MOST_PIXELS).contains(&pixels).then(|| fit(of, room))
}

fn on_its_side(way: u16) -> bool {
    (5..=8).contains(&way)
}

/// Turns what was stored so that it is the right way up. `way` is what the
/// camera noted: 1 is as stored, 3 upside down, 6 and 8 on its side, and the
/// others are mirrored too.
fn turned(rgba: Vec<u8>, size: [u32; 2], of: [u32; 2], way: u16) -> Photo {
    if !(2..=8).contains(&way) {
        return Photo { size, rgba, of };
    }
    let flip = |[a, b]: [u32; 2]| if on_its_side(way) { [b, a] } else { [a, b] };
    let ([w, h], to) = (size.map(|n| n as usize), flip(size));
    let mut out = Vec::with_capacity(rgba.len());
    for y in 0..to[1] as usize {
        for x in 0..to[0] as usize {
            let (x, y) = match way {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            let at = (y * w + x) * 4;
            out.extend(&rgba[at..at + 4]);
        }
    }
    Photo {
        size: to,
        rgba: out,
        of: flip(of),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_fitted_and_never_grows() {
        assert_eq!(fit([8000, 6000], [800, 800]), [800, 600]);
        assert_eq!(fit([64, 32], [800, 800]), [64, 32]);
        assert_eq!(fit([100_000, 1], [800, 800]), [800, 1]);
        assert_eq!(aim([4000, 3000], 6, [600, 800]), Some([800, 600]));
        assert_eq!(aim([0, 5], 1, [600, 800]), None);
        assert_eq!(aim([u32::MAX, u32::MAX], 1, [600, 800]), None);
    }

    #[test]
    fn every_way_a_camera_is_held_ends_the_right_way_up() {
        // Three rows of two, "ab", "cd" and "ef", as each way stores them.
        let stored: [(u16, [u32; 2], &[u8]); 8] = [
            (1, [2, 3], b"abcdef"),
            (2, [2, 3], b"badcfe"),
            (3, [2, 3], b"fedcba"),
            (4, [2, 3], b"efcdab"),
            (5, [3, 2], b"acebdf"),
            (6, [3, 2], b"bdface"),
            (7, [3, 2], b"fdbeca"),
            (8, [3, 2], b"ecafdb"),
        ];
        for (way, size, pixels) in stored {
            let rgba = pixels.iter().flat_map(|&p| [p; 4]).collect();
            let photo = turned(rgba, size, size, way);
            let seen: Vec<_> = photo.rgba.chunks(4).map(|p| p[0]).collect();
            assert_eq!((photo.size, photo.of), ([2, 3], [2, 3]), "{way}");
            assert_eq!(seen, b"abcdef", "{way}");
        }
    }

    #[test]
    fn an_answer_that_is_none_is_refused() {
        let photo = Photo {
            size: [2, 1],
            rgba: vec![7; 8],
            of: [20, 10],
        };
        let mut sent = vec![];
        put(&mut sent, &photo).unwrap();
        assert_eq!(answer(&mut &sent[..], [2, 2]).as_ref(), Some(&photo));
        // Larger than asked for, cut short, and from another version.
        assert_eq!(answer(&mut &sent[..], [1, 2]), None);
        for end in 0..sent.len() {
            assert_eq!(answer(&mut &sent[..end], [2, 2]), None);
        }
        sent[7] = b'2';
        assert_eq!(answer(&mut &sent[..], [2, 2]), None);
    }
}
