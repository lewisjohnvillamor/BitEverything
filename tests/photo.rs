//! Pictures for the preview, unpacked by the app itself as people have it.
#![cfg(any(windows, target_os = "linux"))]
use biteverything::{
    eject::Pass,
    photo::{Photo, look},
};
use std::{
    fs::{File, remove_file, write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering::Relaxed},
    time::{Duration, Instant},
};

const APP: &str = env!("CARGO_BIN_EXE_biteverything");
// Four squares, red and green above blue and white, 32 by 16. The camera was
// held on its side, so it is to be turned.
const TURNED: &[u8] = include_bytes!("data/turned.jpg");
const WORDS: &[u8] = include_bytes!("../assets/words.png");

fn with(data: &[u8], room: [u32; 2]) -> Option<Photo> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let id = NEXT.fetch_add(1, Relaxed);
    let path: PathBuf = std::env::temp_dir().join(format!("bit-photo-{}-{id}", std::process::id()));
    write(&path, data).unwrap();
    let file = File::open(&path).unwrap();
    let photo = look(Path::new(APP), file, room, Pass::default(), &|| false);
    remove_file(&path).unwrap();
    photo
}

#[test]
fn a_photo_is_made_to_fit_the_right_way_up() {
    let photo = with(TURNED, [8, 100]).unwrap();
    assert_eq!((photo.size, photo.of), ([8, 16], [16, 32]));
    let near = |x: usize, y: usize, color: [u8; 3]| {
        let at = (y * 8 + x) * 4;
        let there = &photo.rgba[at..at + 4];
        let off = there.iter().zip(color).map(|(a, b)| a.abs_diff(b)).max();
        assert!(off.unwrap() < 40 && there[3] == 255, "{x} {y} {there:?}");
    };
    // A quarter turn to the right.
    near(1, 2, [0, 0, 255]);
    near(6, 2, [255, 0, 0]);
    near(1, 13, [255, 255, 255]);
    near(6, 13, [0, 255, 0]);
}

#[test]
fn a_small_picture_stays_as_large_as_it_is() {
    let photo = with(WORDS, [2000, 2000]).unwrap();
    assert_eq!(photo.size, photo.of);
    assert_eq!(
        photo.rgba.len(),
        photo.size[0] as usize * photo.size[1] as usize * 4
    );
}

#[test]
fn what_cannot_be_seen_gives_no_color_to_what_can() {
    // Columns of red, and of green that is not there at all.
    let photo = with(include_bytes!("data/see-through.png"), [16, 16]).unwrap();
    assert_eq!(photo.size, [16, 16]);
    for pixel in photo.rgba.chunks(4).filter(|p| p[3] > 0) {
        assert!(pixel[0] > 240 && pixel[1] < 15, "{pixel:?}");
    }
}

#[test]
fn what_is_no_picture_is_none() {
    assert_eq!(with(b"", [50, 50]), None);
    assert_eq!(with(b"no picture at all", [50, 50]), None);
    // The header alone, and one that says it has 4 thousand million rows.
    assert_eq!(with(&WORDS[..40], [50, 50]), None);
    let mut huge = WORDS.to_vec();
    huge[20..24].fill(0xff);
    assert_eq!(with(&huge, [50, 50]), None);
    // Damage anywhere never does more than lose the picture.
    for data in [WORDS, TURNED] {
        for at in (2..data.len()).step_by(data.len() / 12) {
            let mut bad = data.to_vec();
            bad[at] ^= 0x5a;
            if let Some(photo) = with(&bad, [50, 50]) {
                assert!(photo.size[0] <= 50 && photo.size[1] <= 50);
            }
        }
    }
}

#[test]
fn a_picture_nobody_waits_for_is_given_up() {
    let file = || File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/words.png")).unwrap();
    let begun = Instant::now();
    let stop = || begun.elapsed() > Duration::from_millis(5);
    let none = look(Path::new(APP), file(), [50, 50], Pass::default(), &stop);
    assert!(none.is_none() || begun.elapsed() < Duration::from_millis(100));
    assert!(begun.elapsed() < Duration::from_secs(5));
    // No such program.
    let gone = look(
        Path::new("/no/app"),
        file(),
        [50, 50],
        Pass::default(),
        &|| false,
    );
    assert_eq!(gone, None);
}

#[cfg(unix)]
#[test]
fn a_picture_is_not_done_with_while_its_disk_does_not_answer() {
    // Nothing comes out of the pipe, as from a disk that hangs.
    let (stuck, held) = std::io::pipe().unwrap();
    let file = File::from(std::os::fd::OwnedFd::from(stuck));
    let begun = Instant::now();
    let looking = std::thread::spawn(move || {
        let stop = || begun.elapsed() > Duration::from_millis(50);
        look(Path::new(APP), file, [50, 50], Pass::default(), &stop)
    });
    std::thread::sleep(Duration::from_millis(500));
    // Or those who count the files waited for would be told one too few.
    assert!(!looking.is_finished());
    drop(held);
    assert_eq!(looking.join().unwrap(), None);
}

#[cfg(windows)]
#[test]
fn an_icon_is_shown_in_its_largest_size() {
    let photo = with(include_bytes!("../assets/icon.ico"), [800, 600]).unwrap();
    assert_eq!((photo.size, photo.of), ([256, 256], [256, 256]));
}

#[cfg(windows)]
#[test]
fn the_helper_is_not_in_the_folder_the_app_was_in() {
    use std::cell::RefCell;
    // On a drive, that would keep it from being ejected.
    let before = std::env::current_dir().unwrap();
    let folder = std::env::temp_dir().join(format!("bit-photo-in-{}", std::process::id()));
    let away = folder.with_extension("moved");
    std::fs::create_dir_all(&folder).unwrap();
    std::env::set_current_dir(&folder).unwrap();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/words.png");
    let moved = RefCell::new(None);
    let asked = std::cell::Cell::new(0);
    // Asked once before the helper is begun, and next right after.
    let stop = || {
        asked.set(asked.get() + 1);
        if asked.get() == 2 {
            std::env::set_current_dir(&before).unwrap();
            *moved.borrow_mut() = Some(std::fs::rename(&folder, &away));
        }
        false
    };
    let file = File::open(path).unwrap();
    let photo = look(Path::new(APP), file, [50, 50], Pass::default(), &stop);
    std::env::set_current_dir(&before).unwrap();
    let _ = std::fs::remove_dir_all(&folder);
    let _ = std::fs::remove_dir_all(&away);
    moved.into_inner().unwrap().unwrap();
    assert!(photo.is_some());
}
