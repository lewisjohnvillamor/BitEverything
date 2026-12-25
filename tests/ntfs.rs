//! The file table reader must agree with a filesystem driver about a real
//! volume and with the directory walker's rules about a crafted one, and
//! neither it nor the journal decoder may trust a byte of what they read.
use biteverything::{
    index::{Directory, Kind, Settings},
    mft::{self, Source},
    ntfs,
};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

const CLUSTER: usize = 4096;
// More threads than the crafted table has pieces, and fewer than the real one.
const THREADS: usize = 3;
// The table lies in two pieces with a hole between them, the second piece
// nearer the start of the volume than the first.
const FIRST: usize = 80;
const SECOND: usize = 16;

struct Memory(Vec<u8>);

impl Source for Memory {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        // A volume handle refuses anything but whole sectors.
        assert!(offset.is_multiple_of(512) && buf.len().is_multiple_of(512));
        let from = self
            .0
            .get(offset as usize..)
            .and_then(|b| b.get(..buf.len()));
        buf.copy_from_slice(from.ok_or(io::ErrorKind::UnexpectedEof)?);
        Ok(())
    }
}

fn ticks(unix: i64) -> i64 {
    (unix + 11_644_473_600) * 10_000_000
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn put(bytes: &mut [u8], at: usize, value: u64, len: usize) {
    bytes[at..at + len].copy_from_slice(&value.to_le_bytes()[..len]);
}

fn finish(mut attr: Vec<u8>) -> Vec<u8> {
    attr.resize(attr.len().next_multiple_of(8), 0);
    let len = attr.len() as u64;
    put(&mut attr, 4, len, 4);
    attr
}

// An attribute whose value is kept in the record.
fn held(kind: u32, name: &str, value: &[u8]) -> Vec<u8> {
    let name = wide(name);
    let mut attr = vec![0; (24 + 2 * name.len()).next_multiple_of(8)];
    put(&mut attr, 0, kind.into(), 4);
    attr[9] = name.len() as u8;
    put(&mut attr, 10, 24, 2);
    put(&mut attr, 16, value.len() as u64, 4);
    let at = attr.len() as u64;
    put(&mut attr, 20, at, 2);
    for (i, unit) in name.iter().enumerate() {
        put(&mut attr, 24 + 2 * i, (*unit).into(), 2);
    }
    attr.extend_from_slice(value);
    finish(attr)
}

// An attribute whose value lies elsewhere on the volume, from cluster `vcn`.
fn far(kind: u32, name: &str, vcn: u64, size: u64, runs: &[u8]) -> Vec<u8> {
    let name = wide(name);
    let mut attr = vec![0; 64 + 2 * name.len()];
    put(&mut attr, 0, kind.into(), 4);
    attr[8] = 1;
    attr[9] = name.len() as u8;
    put(&mut attr, 10, 64, 2);
    put(&mut attr, 16, vcn, 8);
    let at = attr.len() as u64;
    put(&mut attr, 32, at, 2);
    for field in [40, 48, 56] {
        put(&mut attr, field, size, 8);
    }
    for (i, unit) in name.iter().enumerate() {
        put(&mut attr, 64 + 2 * i, (*unit).into(), 2);
    }
    attr.extend_from_slice(runs);
    attr.push(0);
    finish(attr)
}

fn standard(modified: i64, changed: i64, attributes: u32) -> Vec<u8> {
    let mut value = [0; 48];
    put(&mut value, 8, modified as u64, 8);
    put(&mut value, 16, changed as u64, 8);
    put(&mut value, 32, attributes.into(), 4);
    held(0x10, "", &value)
}

fn named(parent: u64, text: &[u16], space: u8) -> Vec<u8> {
    let mut value = vec![0; 0x42 + 2 * text.len()];
    put(&mut value, 0, parent, 8);
    value[0x40] = text.len() as u8;
    value[0x41] = space;
    for (i, unit) in text.iter().enumerate() {
        put(&mut value, 0x42 + 2 * i, (*unit).into(), 2);
    }
    held(0x30, "", &value)
}

fn listed(entries: &[(u32, u64, u64)]) -> Vec<u8> {
    let mut value = vec![];
    for &(kind, vcn, record) in entries {
        let mut entry = [0; 32];
        put(&mut entry, 0, kind.into(), 4);
        put(&mut entry, 4, 32, 2);
        entry[7] = 26;
        put(&mut entry, 8, vcn, 8);
        put(&mut entry, 16, record, 8);
        value.extend_from_slice(&entry);
    }
    held(0x20, "", &value)
}

const USED: u16 = 1;
const FOLDER: u16 = 3;

fn record(
    size: usize,
    number: u32,
    sequence: u16,
    flags: u16,
    base: u64,
    attrs: &[Vec<u8>],
) -> Vec<u8> {
    let mut r = vec![0; size];
    let count = size / 512 + 1;
    let mut at = (48 + 2 * count).next_multiple_of(8);
    r[..4].copy_from_slice(b"FILE");
    put(&mut r, 4, 48, 2);
    put(&mut r, 6, count as u64, 2);
    put(&mut r, 16, sequence.into(), 2);
    put(&mut r, 20, at as u64, 2);
    put(&mut r, 22, flags.into(), 2);
    put(&mut r, 28, size as u64, 4);
    put(&mut r, 32, base, 8);
    put(&mut r, 44, number.into(), 4);
    for attr in attrs {
        r[at..at + attr.len()].copy_from_slice(attr);
        at += attr.len();
    }
    put(&mut r, at, 0xffff_ffff, 4);
    put(&mut r, 24, at as u64 + 8, 4);
    // The last two bytes of each sector swap places with a check value.
    put(&mut r, 48, 0xa55a, 2);
    for sector in 1..count {
        let end = sector * 512;
        r.copy_within(end - 2..end, 48 + 2 * sector);
        put(&mut r, end - 2, 0xa55a, 2);
    }
    r
}

fn at(number: u32, sequence: u16) -> u64 {
    u64::from(number) | u64::from(sequence) << 48
}

const ROOT: u64 = 5 | 5 << 48;
const NOW: i64 = 1_700_000_000;

// A small volume holding one of everything the reader has to get right.
// `split` describes the table's second piece from another record, as a
// table in many pieces does.
fn volume(size: usize, split: bool) -> Vec<u8> {
    marked(size, split, None)
}

// The same volume, with a bitmap in the table's first record that marks
// the records listed in `free` as unused.
fn marked(size: usize, split: bool, free: Option<&[usize]>) -> Vec<u8> {
    let per = CLUSTER / size;
    let (a, hole, b) = (8 / per, 8 / per, 32 / per);
    let mut bytes = vec![0; 96 * CLUSTER];
    bytes[3..11].copy_from_slice(b"NTFS    ");
    put(&mut bytes, 0x0b, 512, 2);
    bytes[0x0d] = (CLUSTER / 512) as u8;
    put(&mut bytes, 0x30, FIRST as u64, 8);
    // A record's size is a count of clusters, or the negated power of two.
    bytes[0x40] = if size == CLUSTER {
        1
    } else {
        (-(size.trailing_zeros() as i8)) as u8
    };

    let file = |modified: i64| standard(ticks(modified), ticks(modified), 0x20);
    let folder = |modified: i64| standard(ticks(modified), ticks(modified + 5), 0x10);
    let name = |parent: u64, text: &str| named(parent, &wide(text), 3);
    let small = |len: usize| held(0x80, "", &vec![7; len]);
    let large = |len: u64| far(0x80, "", 0, len, &[0x11, 1, 60]);
    let (docs, deep, git) = (at(16, 1), at(19, 7), at(23, 1));
    let (excluded, junction) = (at(25, 1), at(27, 1));
    let whole = ((a + hole + b) * CLUSTER) as u64;
    let (first, second) = (
        [0x11, a as u8, FIRST as u8, 0x01, hole as u8],
        [0x11, b as u8],
    );
    let back = (SECOND as i64 - FIRST as i64) as u8;
    let table = if split {
        vec![
            listed(&[(0x80, 0, at(0, 1)), (0x80, (a + hole) as u64, at(6, 1))]),
            far(0x80, "", 0, whole, &first),
        ]
    } else {
        vec![far(
            0x80,
            "",
            0,
            whole,
            &[&first[..], &second[..], &[back]].concat(),
        )]
    };
    let mut table = table;
    if let Some(free) = free {
        let mut bits = vec![0xff; 8];
        for &f in free {
            bits[f / 8] &= !(1 << (f % 8));
        }
        table.push(held(0xb0, "", &bits));
    }
    let mut records = vec![
        (0, record(size, 0, 1, USED, 0, &table)),
        (
            5,
            record(size, 5, 5, FOLDER, 0, &[folder(NOW), name(ROOT, ".")]),
        ),
        (
            16,
            record(size, 16, 1, FOLDER, 0, &[folder(NOW), name(ROOT, "Docs")]),
        ),
        // A long name beside its 8.3 alias.
        (
            17,
            record(
                size,
                17,
                1,
                USED,
                0,
                &[
                    file(NOW + 1),
                    named(docs, &wide("Café.JPG"), 1),
                    named(docs, &wide("CAF~1.JPG"), 2),
                    small(4),
                ],
            ),
        ),
        // One file under two names in two folders.
        (
            18,
            record(
                size,
                18,
                1,
                USED,
                0,
                &[
                    file(NOW + 2),
                    named(docs, &wide("report.txt"), 0),
                    name(ROOT, "linked.txt"),
                    large(3_000_000),
                ],
            ),
        ),
        (
            19,
            record(size, 19, 7, FOLDER, 0, &[folder(NOW), name(docs, "Deep")]),
        ),
        // Written before 1970.
        (
            20,
            record(
                size,
                20,
                1,
                USED,
                0,
                &[file(-86_400), name(deep, "😀.txt"), small(1)],
            ),
        ),
        // Half of a surrogate pair is not text.
        (
            21,
            record(
                size,
                21,
                1,
                USED,
                0,
                &[file(NOW), named(deep, &[0x61, 0xd800, 0x62], 1)],
            ),
        ),
        (
            22,
            record(
                size,
                22,
                1,
                USED,
                0,
                &[file(NOW), name(ROOT, ".secret"), small(2)],
            ),
        ),
        (
            23,
            record(size, 23, 1, FOLDER, 0, &[folder(NOW), name(ROOT, ".git")]),
        ),
        (
            24,
            record(
                size,
                24,
                1,
                USED,
                0,
                &[file(NOW), name(git, "config"), small(3)],
            ),
        ),
        (
            25,
            record(
                size,
                25,
                1,
                FOLDER,
                0,
                &[folder(NOW), name(ROOT, "Excluded")],
            ),
        ),
        (
            26,
            record(
                size,
                26,
                1,
                USED,
                0,
                &[file(NOW), name(excluded, "inside.txt")],
            ),
        ),
        // A junction, and a name that claims to lie behind it.
        (
            27,
            record(
                size,
                27,
                1,
                FOLDER,
                0,
                &[
                    standard(ticks(NOW), ticks(NOW), 0x410),
                    name(ROOT, "Junction"),
                    held(0xc0, "", &0xa000_0003_u32.to_le_bytes()),
                ],
            ),
        ),
        (
            28,
            record(
                size,
                28,
                1,
                USED,
                0,
                &[file(NOW), name(junction, "ghost.txt")],
            ),
        ),
        // A cloud file is an ordinary file with a tag, and a named stream
        // adds nothing to its size.
        (
            29,
            record(
                size,
                29,
                1,
                USED,
                0,
                &[
                    standard(ticks(NOW + 3), ticks(NOW + 3), 0x420),
                    name(ROOT, "cloud.docx"),
                    large(12_345),
                    held(0x80, "Zone.Identifier", &[1; 26]),
                    held(0xc0, "", &0x9000_001a_u32.to_le_bytes()),
                ],
            ),
        ),
        // Deleted: the record remains but is no longer in use.
        (
            30,
            record(size, 30, 2, 0, 0, &[file(NOW), name(ROOT, "deleted.txt")]),
        ),
        (
            31,
            record(size, 31, 1, USED, 0, &[file(NOW), name(ROOT, "torn.txt")]),
        ),
        // A file whose name and data outgrew its record.
        (
            32,
            record(
                size,
                32,
                4,
                USED,
                0,
                &[
                    file(NOW + 4),
                    listed(&[(0x30, 0, at(33, 1)), (0x80, 0, at(33, 1))]),
                ],
            ),
        ),
        (
            33,
            record(
                size,
                33,
                1,
                USED,
                at(32, 4),
                &[name(ROOT, "split.bin"), large(777_777)],
            ),
        ),
        // Named for a folder that has since been deleted and its record reused.
        (
            34,
            record(
                size,
                34,
                1,
                USED,
                0,
                &[file(NOW), name(at(16, 9), "stale.txt")],
            ),
        ),
        (
            35,
            record(size, 35, 1, USED, 0, &[file(NOW), name(ROOT, "a/b")]),
        ),
        (
            36,
            record(
                size,
                36,
                1,
                USED,
                0,
                &[
                    standard(ticks(NOW), ticks(NOW), 0x26),
                    name(ROOT, "hidden.sys"),
                ],
            ),
        ),
        (
            37,
            record(size, 37, 1, FOLDER, 0, &[folder(NOW), name(ROOT, "Empty")]),
        ),
        // Left over from a file whose record now belongs to another.
        (
            38,
            record(size, 38, 1, USED, at(17, 99), &[name(ROOT, "phantom.txt")]),
        ),
    ];
    if split {
        let rest = far(
            0x80,
            "",
            (a + hole) as u64,
            0,
            &[&second[..], &[SECOND as u8]].concat(),
        );
        records.push((6, record(size, 6, 1, USED, at(0, 1), &[rest])));
    }
    for (number, record) in records {
        let start = if number < 8 {
            FIRST * CLUSTER + number * size
        } else {
            SECOND * CLUSTER + (number - 16) * size
        };
        bytes[start..start + size].copy_from_slice(&record);
    }
    // A write that reached one sector of a record but not the other.
    bytes[SECOND * CLUSTER + (31 - 16) * size + 510] ^= 0xff;
    bytes
}

fn settings(hidden: bool, excluded: &[&str]) -> Settings {
    Settings {
        roots: vec![],
        hidden,
        excluded: excluded.iter().map(PathBuf::from).collect(),
    }
}

type Listing = BTreeMap<String, (bool, u64, i64)>;

// Every entry by path, and the folders that were laid out.
fn flatten(dirs: &[Directory], root: &Path) -> (Listing, Vec<String>) {
    let relative = |path: &Path| {
        let path = path.strip_prefix(root).unwrap().to_str().unwrap();
        path.replace('\\', "/")
    };
    let mut all = Listing::new();
    for dir in dirs {
        for e in &dir.entries {
            let path = relative(&dir.path.join(&*dir.name(e)));
            let folder = e.kind() == Kind::Folder;
            assert!(all.insert(path, (folder, e.size(), e.modified())).is_none());
        }
    }
    let mut folders: Vec<_> = dirs.iter().map(|d| relative(&d.path)).collect();
    folders.sort();
    (all, folders)
}

fn survey(
    bytes: Vec<u8>,
    id: u64,
    settings: &Settings,
) -> io::Result<(Listing, Vec<String>, usize)> {
    let root = Path::new("/volume");
    let (dirs, skipped) = mft::survey(
        &Memory(bytes),
        root,
        id,
        settings,
        &AtomicBool::new(false),
        THREADS,
    )?;
    let (all, folders) = flatten(&dirs, root);
    Ok((all, folders, skipped))
}

fn expected(hidden: bool, excluded: bool) -> (Listing, Vec<String>) {
    let mut all = vec![
        ("Docs", true, 0, NOW),
        ("Docs/Café.JPG", false, 4, NOW + 1),
        ("Docs/report.txt", false, 3_000_000, NOW + 2),
        ("linked.txt", false, 3_000_000, NOW + 2),
        ("Docs/Deep", true, 0, NOW),
        ("Docs/Deep/😀.txt", false, 1, 0),
        ("cloud.docx", false, 12_345, NOW + 3),
        ("split.bin", false, 777_777, NOW + 4),
        ("Empty", true, 0, NOW),
    ];
    let mut folders = vec!["", "Docs", "Docs/Deep", "Empty"];
    if hidden {
        all.extend([
            (".secret", false, 2, NOW),
            (".git", true, 0, NOW),
            (".git/config", false, 3, NOW),
        ]);
        folders.push(".git");
    }
    if !excluded {
        all.extend([
            ("Excluded", true, 0, NOW),
            ("Excluded/inside.txt", false, 0, NOW),
        ]);
        folders.push("Excluded");
    }
    // Windows hides what carries its hidden attribute. Elsewhere only a
    // leading dot hides a name, as the directory walker has it.
    if hidden || !cfg!(windows) {
        all.push(("hidden.sys", false, 0, NOW));
    }
    folders.sort();
    let all = all
        .into_iter()
        .map(|(path, folder, size, time)| (path.into(), (folder, size, time)));
    (
        all.collect(),
        folders.into_iter().map(String::from).collect(),
    )
}

#[test]
fn a_crafted_volume_is_laid_out_as_the_walker_would() {
    for (size, split) in [(1024, false), (4096, false), (1024, true), (4096, true)] {
        for hidden in [false, true] {
            let (all, folders, skipped) =
                survey(volume(size, split), ROOT, &settings(hidden, &[])).unwrap();
            assert_eq!(
                (all, folders),
                expected(hidden, false),
                "{size} {split} {hidden}"
            );
            // The broken surrogate pair and the name holding a separator.
            assert_eq!(skipped, 2);
        }
        let without = settings(false, &["/volume/Excluded"]);
        let (all, folders, _) = survey(volume(size, split), ROOT, &without).unwrap();
        assert_eq!((all, folders), expected(false, true));
        // The same by a pattern, for folders alone as well.
        for pattern in ["excl*", "Excluded/", "volume/excluded"] {
            let without = settings(false, &[pattern]);
            let (all, folders, _) = survey(volume(size, split), ROOT, &without).unwrap();
            assert_eq!((all, folders), expected(false, true), "{pattern}");
        }
    }
}

#[test]
fn records_the_bitmap_marks_free_are_not_read() {
    for (size, split) in [(1024, false), (4096, false), (1024, true), (4096, true)] {
        let all_used = survey(marked(size, split, Some(&[])), ROOT, &settings(true, &[]));
        let (all, folders, _) = all_used.unwrap();
        assert_eq!((all, folders), expected(true, false), "{size} {split}");
        // The empty folder's record, and the one beside it that is free anyway.
        let free = marked(size, split, Some(&[37, 38, 39]));
        let (all, folders, _) = survey(free, ROOT, &settings(true, &[])).unwrap();
        let (mut want, mut named) = expected(true, false);
        want.remove("Empty");
        named.retain(|f| f != "Empty");
        assert_eq!((all, folders), (want, named), "{size} {split}");
    }
}

#[test]
fn any_folder_can_be_the_root() {
    let root = Path::new("/volume/Docs");
    let (dirs, skipped) = mft::survey(
        &Memory(volume(1024, false)),
        root,
        at(16, 1),
        &settings(false, &[]),
        &AtomicBool::new(false),
        THREADS,
    )
    .unwrap();
    let (all, folders) = flatten(&dirs, root);
    assert_eq!(
        all.keys().collect::<Vec<_>>(),
        ["Café.JPG", "Deep", "Deep/😀.txt", "report.txt"]
    );
    assert_eq!((folders, skipped), (vec![String::new(), "Deep".into()], 1));
    // A reference to an earlier use of the record, to a file, or to nothing.
    for id in [at(16, 2), at(17, 1), at(47, 1), at(4000, 1)] {
        let missing = survey(volume(1024, false), id, &settings(false, &[])).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    }
}

#[test]
fn a_stopped_or_impossible_read_is_an_error() {
    let stopped = mft::survey(
        &Memory(volume(1024, false)),
        Path::new("/volume"),
        ROOT,
        &settings(false, &[]),
        &AtomicBool::new(true),
        THREADS,
    );
    assert_eq!(stopped.err().unwrap().kind(), io::ErrorKind::Interrupted);
    let invalid = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut bytes = volume(1024, false);
        change(&mut bytes);
        let kind = survey(bytes, ROOT, &settings(false, &[]))
            .unwrap_err()
            .kind();
        assert!(matches!(
            kind,
            io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
        ));
    };
    invalid(&|b| b[3] = b'X');
    invalid(&|b| b[0x0d] = 0);
    invalid(&|b| b[0x40] = 0xc0);
    invalid(&|b| put(b, 0x30, 1 << 40, 8));
    invalid(&|b| b.truncate(SECOND * CLUSTER));
    invalid(&|b| b[FIRST * CLUSTER] = b'B');
    // The table's second piece claims the clusters of its first.
    let overlap = FIRST * CLUSTER + 56 + 64 + 7;
    invalid(&|b| {
        assert_eq!(b[overlap] as i8, (SECOND as i64 - FIRST as i64) as i8);
        b[overlap] = 0;
    });
}

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

#[test]
fn damage_never_panics_or_hangs() {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let none = settings(true, &[]);
    for (size, split) in [(1024, false), (4096, true)] {
        let good = volume(size, split);
        for round in 0..1500 {
            let mut bytes = good.clone();
            for _ in 0..=random.below(6) {
                // Aim most damage at the boot sector and the table itself.
                let at = match random.below(8) {
                    0 => random.below(0x60),
                    1..=3 => FIRST * CLUSTER + random.below(8 * size),
                    4..=6 => SECOND * CLUSTER + random.below(32 * size),
                    _ => random.below(bytes.len()),
                };
                bytes[at] = match random.below(4) {
                    0 => 0,
                    1 => 0xff,
                    2 => bytes[at].wrapping_add(1),
                    _ => random.below(256) as u8,
                };
            }
            if round % 50 == 0 {
                bytes.truncate(random.below(bytes.len()));
            }
            // Whatever comes back, every name in it has to be usable.
            if let Ok((dirs, _)) = mft::survey(
                &Memory(bytes),
                Path::new("/volume"),
                ROOT,
                &none,
                &AtomicBool::new(false),
                THREADS,
            ) {
                for dir in &dirs {
                    assert!(dir.path.starts_with("/volume"));
                    for e in &dir.entries {
                        assert!(!dir.name(e).is_empty());
                    }
                }
            }
        }
    }
}

// A journal record of the second or third layout.
fn change(
    version: u16,
    id: u64,
    parent: u64,
    usn: i64,
    time: i64,
    reason: u32,
    name: &str,
) -> Vec<u8> {
    let name = wide(name);
    let (wide_ids, head) = if version == 3 { (16, 76) } else { (8, 60) };
    let mut r = vec![0; (head + 2 * name.len()).next_multiple_of(8)];
    let len = r.len() as u64;
    put(&mut r, 0, len, 4);
    put(&mut r, 4, version.into(), 2);
    put(&mut r, 8, id, 8);
    put(&mut r, 8 + wide_ids, parent, 8);
    let rest = 8 + 2 * wide_ids;
    put(&mut r, rest, usn as u64, 8);
    put(&mut r, rest + 8, time as u64, 8);
    put(&mut r, rest + 16, reason.into(), 4);
    put(&mut r, head - 4, 2 * name.len() as u64, 2);
    put(&mut r, head - 2, head as u64, 2);
    for (i, unit) in name.iter().enumerate() {
        put(&mut r, head + 2 * i, (*unit).into(), 2);
    }
    r
}

// What changed, the folder holding its name, the position and the time.
type Changes = Vec<(u64, u64, i64, i64)>;

fn decoded(buffer: &[u8]) -> Option<(i64, Changes)> {
    let (next, records) = ntfs::decode(buffer)?;
    let kept = records.filter(ntfs::Change::matters);
    Some((
        next,
        kept.map(|c| (c.id, c.parent, c.usn, c.time)).collect(),
    ))
}

#[test]
fn journal_records_reduce_to_the_folders_they_touch() {
    const CLOSE: u32 = 0x8000_0000;
    let mut buffer = 4096_i64.to_le_bytes().to_vec();
    let mut wanted = vec![];
    let cases = [
        // Created, deleted, both halves of a rename, a hard link, a link target.
        (0x100, true),
        (0x200 | CLOSE, true),
        (0x1000, true),
        (0x2000 | CLOSE, true),
        (0x1_0000, true),
        (0x10_0000, true),
        // Size, date and attributes count once the file is closed.
        (0x1, false),
        (0x2 | 0x4, false),
        (0x2 | CLOSE, true),
        (0x8000, false),
        (0x8000 | CLOSE, true),
        // Security, streams and a bare close change nothing the index holds.
        (0x800 | CLOSE, false),
        (0x20_0000 | CLOSE, false),
        (CLOSE, false),
    ];
    for (i, (reason, kept)) in cases.into_iter().enumerate() {
        let i = i as u64;
        let version = 2 + (i % 2) as u16;
        let name = ["", "name.txt", "ü"][i as usize % 3];
        let (id, parent, usn, time) = (
            at(100 + i as u32, 3),
            at(50, 2),
            1000 + i as i64,
            ticks(NOW) + i as i64,
        );
        buffer.extend(change(version, id, parent, usn, time, reason, name));
        if kept {
            wanted.push((id, parent, usn, time));
        }
    }
    assert_eq!(decoded(&buffer), Some((4096, wanted.clone())));

    // Layouts from the future are stepped over by their length.
    let mut newer = buffer.clone();
    newer.extend(change(4, 1, 2, 3, 4, 0x100, ""));
    newer.extend(change(2, 7, 8, 9, 10, 0x100, ""));
    wanted.push((7, 8, 9, 10));
    assert_eq!(decoded(&newer), Some((4096, wanted.clone())));
    wanted.pop();

    // A length of zero, one too short for a record, or one past the end of
    // the buffer ends the walk with what came before.
    for bad in [0_u32, 4, 7, 4096] {
        let mut cut = buffer.clone();
        cut.extend(bad.to_le_bytes());
        cut.extend([0; 12]);
        cut.extend(change(2, 7, 8, 9, 10, 0x100, ""));
        assert_eq!(decoded(&cut), Some((4096, wanted.clone())), "{bad}");
    }
    assert_eq!(decoded(&buffer[..8]), Some((4096, vec![])));
    assert_eq!(decoded(&buffer[..7]), None);
    // A record cut short of its reason is skipped, not read past its end.
    let mut short = 1_i64.to_le_bytes().to_vec();
    short.extend(&change(3, 1, 2, 3, 4, 0x100, "")[..56]);
    put(&mut short, 8, 56, 4);
    assert_eq!(decoded(&short), Some((1, vec![])));

    let mut random = Random(0x2545_f491_4f6c_dd1d);
    for _ in 0..4000 {
        let mut bytes = buffer.clone();
        for _ in 0..=random.below(8) {
            let at = random.below(bytes.len());
            bytes[at] = random.below(256) as u8;
        }
        bytes.truncate(random.below(bytes.len() + 1));
        if let Some((_, records)) = ntfs::decode(&bytes) {
            assert!(records.count() <= bytes.len() / 8);
        }
    }
}

// With `BIT_NTFS_IMAGE` naming a folder made by bench/ntfs-image.sh, compare
// a raw read of that volume with what a filesystem driver listed from it.
#[test]
fn a_raw_read_matches_the_mounted_view_of_a_real_volume() {
    let Some(folder) = std::env::var_os("BIT_NTFS_IMAGE").map(PathBuf::from) else {
        return;
    };
    let image = std::fs::File::open(folder.join("ntfs.img")).unwrap();
    let manifest = std::fs::read_to_string(folder.join("listing.tsv")).unwrap();
    let root = Path::new("/volume");
    for hidden in [true, false] {
        let mut wanted = Listing::new();
        for line in manifest.lines() {
            let fields: Vec<_> = line.split('\t').collect();
            let folder = fields[1] == "d";
            let size = if folder {
                0
            } else {
                fields[2].parse().unwrap()
            };
            let time = fields[3].parse::<i64>().unwrap().max(0);
            if hidden || !fields[0].split('/').any(|part| part.starts_with('.')) {
                wanted.insert(fields[0].into(), (folder, size, time));
            }
        }
        let started = std::time::Instant::now();
        let (dirs, skipped) = mft::survey(
            &image,
            root,
            ROOT,
            &settings(hidden, &[]),
            &AtomicBool::new(false),
            THREADS,
        )
        .unwrap();
        let took = started.elapsed();
        let (found, folders) = flatten(&dirs, root);
        eprintln!(
            "hidden {hidden}: {} entries in {} folders, {took:.3?}, {:.0} entries/s",
            found.len(),
            dirs.len(),
            found.len() as f64 / took.as_secs_f64()
        );
        assert_eq!(skipped, 0);
        for (path, entry) in &wanted {
            assert_eq!(found.get(path), Some(entry), "{path}");
        }
        assert_eq!(found.len(), wanted.len());
        // Each folder listed has a block of its own, and so does the root.
        let mut listed: Vec<_> = wanted
            .iter()
            .filter(|e| e.1.0)
            .map(|e| e.0.clone())
            .collect();
        listed.push(String::new());
        listed.sort();
        assert_eq!(folders, listed);
    }
}

// On Windows the volume holding the temporary folder is asked for real.
// `BIT_EXPECT_NTFS` makes an unreadable journal a failure, and a value of
// `admin` an unreadable file table too, where a test machine promises both.
#[cfg(windows)]
#[test]
fn a_live_volume_reports_its_changes_and_its_file_table() {
    use std::{fs, time::Duration};
    let expect = std::env::var("BIT_EXPECT_NTFS")
        .ok()
        .filter(|v| !v.is_empty());
    let tmp = std::env::temp_dir().join(format!("bit-ntfs-{}", std::process::id()));
    fs::create_dir_all(tmp.join("watched")).unwrap();
    let Some(mut volume) = ntfs::Volume::open(&tmp) else {
        assert!(expect.is_none(), "the temporary folder is not on NTFS");
        return;
    };
    let Some((id, next)) = volume.journal() else {
        assert!(expect.is_none(), "the change journal cannot be read");
        return;
    };
    assert!(volume.holds(id, next));
    assert!(!volume.holds(id ^ 1, next));
    assert!(!volume.holds(id, next + (1 << 40)));
    // A journal position from the past lies at or before the present one,
    // and further back the longer ago it was.
    let started = std::time::Instant::now();
    let recent = volume.since(id, Duration::from_secs(300)).unwrap();
    let took = started.elapsed();
    let older = volume.since(id, Duration::from_secs(86_400)).unwrap();
    eprintln!(
        "journal held position {older} a day ago and {recent} five minutes ago, found in {took:.3?}"
    );
    assert!(older <= recent && recent <= next);

    fs::write(tmp.join("watched/new.txt"), b"new").unwrap();
    fs::rename(tmp.join("watched/new.txt"), tmp.join("watched/renamed.txt")).unwrap();
    fs::remove_file(tmp.join("watched/renamed.txt")).unwrap();
    let (mut from, mut seen) = (next, vec![]);
    loop {
        let (to, more) = volume
            .changes(id, from, |c| seen.push((c.id, c.parent, c.usn)))
            .unwrap();
        assert!(to >= from);
        from = to;
        if !more {
            break;
        }
    }
    eprintln!(
        "journal {id:#x}: {} records between {next} and {from}",
        seen.len()
    );
    // The create, both halves of the rename and the delete name one file
    // in one folder, whatever else the machine was doing meanwhile.
    let mut same: BTreeMap<(u64, u64), usize> = BTreeMap::new();
    for (id, parent, usn) in &seen {
        assert!(*id != 0 && *parent != 0 && (next..from).contains(usn));
        *same.entry((*id, *parent)).or_default() += 1;
    }
    assert!(same.values().any(|&count| count >= 4), "{same:?}");

    // A folder that has long been on disk, so the table holds all of it.
    let root = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32\\drivers");
    let table = ntfs::Volume::open(&root).and_then(|v| {
        let started = std::time::Instant::now();
        let read = v.survey(
            &root,
            &settings(true, &[]),
            &AtomicBool::new(false),
            THREADS,
        );
        eprintln!(
            "file table: {:?} in {:.3?}",
            read.as_ref().map(|r| r.0.len()),
            started.elapsed()
        );
        read
    });
    let Some((dirs, _)) = table else {
        assert!(
            expect.as_deref() != Some("admin"),
            "the file table cannot be read"
        );
        fs::remove_dir_all(&tmp).unwrap();
        return;
    };
    let (found, _) = flatten(&dirs, &root);
    fn walk(root: &Path, at: &Path, all: &mut BTreeMap<String, bool>) {
        use std::os::windows::fs::MetadataExt;
        for item in fs::read_dir(at).unwrap().flatten() {
            let meta = item.metadata().unwrap();
            // Links to other places are not followed by either reader.
            if meta.file_attributes() & 0x400 != 0 {
                continue;
            }
            let path = item.path();
            let relative = path.strip_prefix(root).unwrap().to_str().unwrap();
            all.insert(relative.replace('\\', "/"), meta.is_dir());
            if meta.is_dir() {
                walk(root, &path, all);
            }
        }
    }
    let mut walked = BTreeMap::new();
    walk(&root, &root, &mut walked);
    let found: BTreeMap<String, bool> = found.into_iter().map(|(path, e)| (path, e.0)).collect();
    eprintln!("{} entries beneath {}", found.len(), root.display());
    assert!(found.len() > 100);
    assert_eq!(found, walked);
    fs::remove_dir_all(&tmp).unwrap();
}

// Drives that go away and come back, on a real volume with a real journal.
#[cfg(windows)]
mod back {
    use super::*;
    use biteverything::index::{self, Snapshot};
    use std::{
        fs,
        path::PathBuf,
        process::Command,
        sync::{Arc, Mutex, atomic::Ordering},
        thread::sleep,
        time::{Duration, Instant},
    };

    type Tree = BTreeMap<PathBuf, Option<u64>>;

    fn held(s: &Snapshot) -> Tree {
        let mut all = Tree::new();
        for dir in &s.listings() {
            for e in &dir.entries {
                let size = (e.kind() != index::Kind::Folder).then_some(e.size());
                all.insert(dir.path.join(&*dir.name(e)), size);
            }
        }
        all
    }

    // What a drive has on it, but for what Windows keeps there for itself.
    fn disk(at: &Path, all: &mut Tree) {
        for item in fs::read_dir(at).into_iter().flatten().flatten() {
            let (path, Ok(meta)) = (item.path(), item.metadata()) else {
                continue;
            };
            all.insert(path.clone(), (!meta.is_dir()).then_some(meta.len()));
            if meta.is_dir() {
                disk(&path, all);
            }
        }
    }

    fn until(what: &str, done: impl Fn() -> bool) {
        let began = Instant::now();
        while !done() {
            assert!(began.elapsed().as_secs() < 90, "{what} took over 90 s");
            sleep(Duration::from_millis(50));
        }
    }

    // Windows moves no folder while something in it is open.
    fn shift(from: &Path, to: &Path) {
        let began = Instant::now();
        while let Err(e) = fs::rename(from, to) {
            assert!(began.elapsed().as_secs() < 90, "{e}");
            sleep(Duration::from_millis(1));
        }
    }

    fn grow(at: &Path) {
        for i in 0..300 {
            let folder = at.join(format!("{}/{i}", i / 50));
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("file.txt"), "1").unwrap();
        }
    }

    // Changes of every kind, each time in other folders.
    fn change(at: &Path, turn: usize) {
        let folder = |i: usize| at.join(format!("{}/{i}", i / 50));
        fs::write(folder(turn).join("made.txt"), "12").unwrap();
        fs::remove_dir_all(folder(100 + turn)).unwrap();
        fs::write(folder(200 + turn).join("file.txt"), "now longer").unwrap();
        fs::rename(folder(150 + turn), at.join(format!("moved-{turn}"))).unwrap();
        fs::create_dir_all(folder(250 + turn).join("new/deep")).unwrap();
        fs::write(folder(250 + turn).join("new/deep/a.txt"), "123").unwrap();
    }

    // Index `root` while `scene` runs, which is given the latest state and how
    // often a scan began.
    fn indexed(root: &Path, scene: impl FnOnce(&dyn Fn() -> (Arc<Snapshot>, usize))) {
        let settings = Settings {
            roots: vec![root.to_owned()],
            hidden: true,
            excluded: vec!["System Volume Information".into(), "$RECYCLE.BIN".into()]
                .into_iter()
                .map(|name: PathBuf| root.join(name))
                .collect(),
        };
        let last = Mutex::new((Arc::<Snapshot>::default(), 0));
        let stop = Arc::new(AtomicBool::new(false));
        struct End(Arc<AtomicBool>);
        impl Drop for End {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        std::thread::scope(|threads| {
            let _end = End(stop.clone());
            threads.spawn(|| {
                index::run(settings, None, stop.clone(), |s| {
                    let mut last = last.lock().unwrap();
                    last.1 += usize::from(s.scanning && !last.0.scanning);
                    last.0 = s;
                })
            });
            scene(&|| last.lock().unwrap().clone());
        });
    }

    fn exact(s: &Snapshot, root: &Path) -> bool {
        let mut wanted = Tree::new();
        disk(root, &mut wanted);
        wanted.retain(|path, _| {
            let top = path.strip_prefix(root).unwrap().components().next();
            let top = top.unwrap().as_os_str().to_ascii_lowercase();
            top != "system volume information" && top != "$recycle.bin"
        });
        let mut held = held(s);
        held.retain(|path, _| wanted.contains_key(path) || path.exists());
        !s.scanning && held == wanted
    }

    #[test]
    fn a_location_that_is_back_goes_on_in_the_journal() {
        let tmp = std::env::temp_dir().join(format!("bit-back-{}", std::process::id()));
        fs::create_dir_all(tmp.join("drive")).unwrap();
        let tmp = index::real(&tmp);
        let (drive, away) = (tmp.join("drive"), tmp.join("away"));
        if ntfs::Volume::open(&drive).is_none_or(|v| v.journal().is_none()) {
            println!("skipped: there is no journal here");
            return;
        }
        grow(&drive);
        indexed(&drive, |now| {
            let proven = || !now().0.cursors.is_empty();
            until("the scan", || proven() && exact(&now().0, &drive));
            for turn in 0..4 {
                shift(&drive, &away);
                until("its going", || now().0.find(&drive).is_none());
                change(&away, turn);
                shift(&away, &drive);
                until("its return", || now().0.find(&drive).is_some());
                until("its changes", || proven() && exact(&now().0, &drive));
            }
            assert_eq!(now().1, 1, "every folder was compared as in a scan");
        });
        fs::remove_dir_all(&tmp).unwrap();
    }

    // A disk in a file, which only an administrator can attach.
    struct Disk(PathBuf, PathBuf);
    impl Disk {
        fn part(&self, commands: &str) -> bool {
            let script = self.0.with_extension("txt");
            let disk = self.0.display();
            fs::write(
                &script,
                format!("select vdisk file=\"{disk}\"\n{commands}\n"),
            )
            .unwrap();
            let done = Command::new("diskpart").arg("/s").arg(&script).output();
            let _ = fs::remove_file(&script);
            match &done {
                Ok(done) if done.status.success() => return true,
                Ok(done) => println!("{commands}: {} {}", done.status, told(done)),
                Err(e) => println!("{commands}: {e}"),
            }
            false
        }
        // Take the disk away as a person does, or put it back. Windows itself
        // may look at a new disk for a moment, so ask more than once.
        fn attach(&self, on: bool) {
            let (verb, disk) = (["Dismount", "Mount"][usize::from(on)], self.0.display());
            let ask =
                format!("$ErrorActionPreference='Stop'; {verb}-DiskImage -ImagePath '{disk}'");
            let there = || self.1.exists() == on;
            for _ in 0..20 {
                let done = Command::new("powershell")
                    .args(["-NoProfile", "-NonInteractive", "-Command", &ask])
                    .output()
                    .unwrap();
                let began = Instant::now();
                while done.status.success() && began.elapsed().as_secs() < 10 {
                    if there() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                println!("{verb}: {} {}", done.status, told(&done));
                std::thread::sleep(Duration::from_millis(500));
            }
            panic!("{verb} did not work");
        }
        // Have Windows look for the disk again after it was ejected, as one
        // that is plugged in anew. Until then it is not there, though its file
        // is still in use.
        fn plug_in(&self) {
            for _ in 0..20 {
                let done = Command::new("pnputil").arg("/scan-devices").output();
                let began = Instant::now();
                while began.elapsed().as_secs() < 3 {
                    if self.1.exists() {
                        return;
                    }
                    sleep(Duration::from_millis(20));
                }
                println!(
                    "pnputil: {}",
                    done.map_or_else(|e| e.to_string(), |o| told(&o))
                );
                self.part("rescan");
            }
            panic!("the ejected disk did not come back");
        }
    }
    fn told(done: &std::process::Output) -> String {
        [&done.stdout, &done.stderr]
            .map(|text| String::from_utf8_lossy(text).trim().to_owned())
            .join(" ")
    }
    impl Drop for Disk {
        fn drop(&mut self) {
            if !self.part("detach vdisk") {
                // An ejected one has to be there to be detached.
                let _ = Command::new("pnputil").arg("/scan-devices").output();
                sleep(Duration::from_secs(1));
                self.part("detach vdisk");
            }
            if let Err(e) = fs::remove_file(&self.0) {
                println!("{} stays: {e}", self.0.display());
            }
        }
    }

    // Disks take turns, or two would take the same letter.
    static TURN: Mutex<()> = Mutex::new(());

    // A new disk formatted with `fs`, with a journal if that is NTFS, and its
    // top folder. None, said in the output, where none can be made.
    fn disk_with(fs: &str) -> Option<(Disk, PathBuf)> {
        let mut letters = ('G'..='Z').rev().map(|l| PathBuf::from(format!("{l}:\\")));
        let root = letters.find(|root| !root.exists())?;
        // Never one that an earlier test could not delete.
        static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let nth = MADE.fetch_add(1, Ordering::Relaxed);
        let file = format!("bit-{fs}-{}-{nth}.vhd", std::process::id());
        let file = std::env::temp_dir().join(file);
        let disk = Disk(file.clone(), root.clone());
        let letter = root.to_str().unwrap()[..1].to_owned();
        let made = fs::write(file.with_extension("make"), {
            let file = file.display();
            format!(
                "create vdisk file=\"{file}\" maximum=64 type=fixed\nattach vdisk\n\
                 create partition primary\nformat fs={fs} quick\nassign letter={letter}\n"
            )
        });
        made.unwrap();
        let done = Command::new("diskpart")
            .arg("/s")
            .arg(file.with_extension("make"))
            .output();
        let _ = fs::remove_file(file.with_extension("make"));
        if !done.as_ref().is_ok_and(|o| o.status.success()) || !disk.1.exists() {
            let why = done.map_or_else(|e| e.to_string(), |o| told(&o));
            // Where one is sure to be possible, that is a failure.
            let sure = std::env::var("BIT_EXPECT_NTFS").is_ok_and(|v| v == "admin");
            assert!(!sure, "no {fs} disk was made: {why}");
            println!("skipped: no {fs} disk can be attached here: {why}");
            return None;
        }
        if fs == "ntfs" {
            // A new volume has no journal until one is asked for.
            let journal = ["usn", "createjournal", "m=8388608", "a=1048576"];
            let journal = Command::new("fsutil")
                .args(journal)
                .arg(format!("{letter}:"))
                .output();
            assert!(journal.unwrap().status.success());
        }
        Some((disk, root))
    }

    #[test]
    fn a_disk_attached_again_and_again_ends_exact() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let Some((disk, root)) = disk_with("ntfs") else {
            return;
        };
        grow(&root);
        // It can be taken away while nothing here has it open.
        disk.attach(false);
        disk.attach(true);
        indexed(&root, |now| {
            until("the scan", || exact(&now().0, &root));
            for turn in 0..4 {
                disk.attach(false);
                until("its going", || now().0.find(&root).is_none());
                disk.attach(true);
                change(&root, turn);
                until("its return", || now().0.find(&root).is_some());
            }
            until("the last changes", || exact(&now().0, &root));
            // Whether Windows had written its journal out before the disk went
            // decides whether that can be gone on in.
            println!("{} scans in 4 returns", now().1);
        });
    }

    // What Windows knows the disk with this top folder by.
    fn device(root: &Path) -> Vec<u16> {
        let letter = &root.to_str().unwrap()[..1];
        let ask = format!(
            "$n = (Get-Partition -DriveLetter {letter}).DiskNumber; \
             (Get-CimInstance Win32_DiskDrive | Where-Object Index -eq $n).PNPDeviceID"
        );
        let done = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &ask])
            .output()
            .unwrap();
        let id = String::from_utf8_lossy(&done.stdout).trim().to_owned();
        assert!(id.contains('\\'), "no device for {letter}: {}", told(&done));
        id.encode_utf16().chain([0]).collect()
    }

    // An administrator may remove devices, once that right is turned on.
    fn may_remove() {
        use windows_sys::Win32::{
            Foundation::*, Security::*, System::Threading::GetCurrentProcess,
            System::Threading::OpenProcessToken,
        };
        let name: Vec<u16> = "SeLoadDriverPrivilege\0".encode_utf16().collect();
        let mut token = std::ptr::null_mut();
        let mut wanted = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            ..Default::default()
        };
        wanted.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        // The name is NUL terminated and the token is closed again.
        let status = unsafe {
            assert!(
                OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token) != 0
            );
            LookupPrivilegeValueW(
                std::ptr::null(),
                name.as_ptr(),
                &mut wanted.Privileges[0].Luid,
            );
            let none = std::ptr::null_mut();
            AdjustTokenPrivileges(token, 0, &wanted, 0, none, none.cast());
            let status = GetLastError();
            CloseHandle(token);
            status
        };
        if status != 0 {
            println!("the right to remove devices was not given: error {status}");
        }
    }

    // Have Windows remove the disk, as ejecting it in the taskbar does. Says
    // what was against it.
    fn eject(device: &[u16]) -> Result<(), String> {
        use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
        let (mut node, mut veto, mut name) = (0, 0, [0_u16; 260]);
        // The id is NUL terminated and the buffer as long as stated.
        let status = unsafe {
            match CM_Locate_DevNodeW(&mut node, device.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) {
                CR_SUCCESS => CM_Query_And_Remove_SubTreeW(
                    node,
                    &mut veto,
                    name.as_mut_ptr(),
                    name.len() as u32,
                    CM_REMOVE_NO_RESTART,
                ),
                status => return Err(format!("the disk was not found: CONFIGRET {status}")),
            }
        };
        if status == CR_SUCCESS {
            return Ok(());
        }
        let name = String::from_utf16_lossy(&name);
        let name = name.split('\0').next().unwrap_or_default();
        let kinds = [
            (PNP_VetoOutstandingOpen, "something is open there"),
            (PNP_VetoPendingClose, "something is being closed"),
            (PNP_VetoWindowsApp, "a program is against it"),
            (PNP_VetoWindowsService, "a service is against it"),
            (PNP_VetoDevice, "the device is against it"),
            (PNP_VetoDriver, "its driver is against it"),
            (PNP_VetoInsufficientRights, "rights are missing"),
        ];
        let kind = kinds.iter().find(|k| k.0 == veto);
        let kind = kind.map_or("see PNP_VETO_TYPE", |k| k.1);
        Err(format!(
            "CONFIGRET {status} (23 is a veto), veto {veto}: {kind}, {name:?}"
        ))
    }

    // Windows and its virus scanner look at a new disk for a moment, so ask
    // more than once.
    fn patiently(mut ask: impl FnMut() -> Result<(), String>) -> Result<(), String> {
        let mut said = vec![];
        for _ in 0..20 {
            match ask() {
                Ok(()) => return Ok(()),
                Err(why) => said.push(why),
            }
            sleep(Duration::from_millis(500));
        }
        said.dedup();
        Err(said.join("; then "))
    }

    // Lock the volume, as programs that eject or format one do, and hold it
    // until the file returned is dropped.
    fn lock(root: &Path) -> Result<fs::File, String> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::{IO::DeviceIoControl, Ioctl::FSCTL_LOCK_VOLUME};
        let name = format!(r"\\.\{}:", &root.to_str().unwrap()[..1]);
        let open = fs::OpenOptions::new().read(true).write(true).open(&name);
        let volume = open.map_err(|e| format!("{name} was not opened: {e}"))?;
        let none = std::ptr::null_mut();
        let mut got = 0;
        // Takes and gives nothing but the lock.
        let ok = unsafe {
            let handle = volume.as_raw_handle().cast();
            DeviceIoControl(
                handle,
                FSCTL_LOCK_VOLUME,
                none,
                0,
                none,
                0,
                &mut got,
                none.cast(),
            )
        };
        match ok {
            0 => Err(format!("no lock: {}", std::io::Error::last_os_error())),
            _ => Ok(volume),
        }
    }

    // A disk with this filesystem is indexed and followed, and Windows is asked
    // to remove it.
    fn ejected(fs: &str) {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let Some((disk, root)) = disk_with(fs) else {
            return;
        };
        grow(&root);
        may_remove();
        let back = || {
            until("the disk to go", || !root.exists());
            disk.plug_in();
        };
        if let Err(why) = patiently(|| eject(&device(&root))) {
            panic!("{fs}: this disk cannot be removed even before it is indexed: {why}");
        }
        back();
        indexed(&root, |now| {
            let there = || now().0.find(&root).is_some();
            until("the scan", || exact(&now().0, &root));

            // Another program has a file open, so the disk stays.
            let open = fs::File::open(root.join("0/1/file.txt")).unwrap();
            match eject(&device(&root)) {
                Ok(()) => panic!("{fs}: the disk was removed though a file on it was open"),
                Err(why) => println!("{fs}: refused as it should be: {why}"),
            }
            until("its return after a refused removal", there);
            fs::write(root.join("0/1/after.txt"), "12").unwrap();
            until("a change after a refused removal", || {
                exact(&now().0, &root)
            });
            drop(open);

            // Nobody has, so it goes, and what was on it stays known.
            let folders = now().0.folders();
            if let Err(why) = patiently(|| eject(&device(&root))) {
                panic!("{fs}: the disk cannot be removed while it is indexed: {why}");
            }
            until("its going", || now().0.find(&root).is_none());
            assert_eq!(
                now().0.dormant(),
                folders,
                "{fs}: folders still known of the ejected disk"
            );
            back();
            change(&root, 0);
            until("its return", there);
            until("what changed after its return", || exact(&now().0, &root));

            // The other way, which the disk does not leave by.
            let mut volume = None;
            let locked = patiently(|| lock(&root).map(|file| volume = Some(file)));
            if let Err(why) = locked {
                panic!("{fs}: the volume cannot be locked while it is indexed: {why}");
            }
            println!("{fs}: locked");
            drop(volume);
            until("its return after a lock", there);
            change(&root, 1);
            until("a change after a lock", || exact(&now().0, &root));
        });
    }

    #[test]
    fn a_disk_followed_by_its_journal_can_be_ejected() {
        ejected("ntfs");
    }

    // As most USB drives are.
    #[test]
    fn a_disk_that_is_watched_can_be_ejected() {
        ejected("exfat");
    }
}
