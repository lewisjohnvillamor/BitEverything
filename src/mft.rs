//! The NTFS file table, read straight from a volume. One sequential pass
//! over its fixed-size records stands in for a visit to every folder. The
//! bytes come from beneath the filesystem, so nothing in them is trusted:
//! every offset is checked and a damaged table is an error, never a panic.
use crate::{
    index::{Directory, Settings},
    system,
};
use std::{
    ffi::OsStr,
    io::{self, ErrorKind::InvalidData},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Random-access bytes of a volume. Offsets and lengths passed by this module
/// are always multiples of the volume's sector size, which Windows volume
/// handles require.
pub trait Source {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()>;
}

impl Source for std::fs::File {
    #[cfg(unix)]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        std::os::unix::fs::FileExt::read_exact_at(self, buf, offset)
    }
    #[cfg(windows)]
    fn read_at(&self, mut offset: u64, mut buf: &mut [u8]) -> io::Result<()> {
        while !buf.is_empty() {
            let read = std::os::windows::fs::FileExt::seek_read(self, buf, offset)?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            offset += read as u64;
            buf = &mut { buf }[read..];
        }
        Ok(())
    }
}

// The low 48 bits of a file reference number a record. The rest count reuse.
const RECORD: u64 = (1 << 48) - 1;
// NTFS counts time in 100 ns ticks from 1601. This many pass before 1970.
const EPOCH: i64 = 116_444_736_000_000_000;
const CHUNK: u64 = 1 << 20;
// The attributes read here. A record keeps its attributes sorted by type,
// so nothing of interest follows its link.
const STANDARD: u32 = 0x10;
const LIST: u32 = 0x20;
const NAME: u32 = 0x30;
const DATA: u32 = 0x80;
const BITMAP: u32 = 0xb0;
const LINK: u32 = 0xc0;
// HIDDEN is the bit Windows reports as a file attribute.
const USED: u16 = 1;
const HIDDEN: u16 = 2;
const FOLDER: u16 = 0x10;
const LINKED: u16 = 0x400;
const SEEN: u16 = 0x8000;
const NONE: u32 = u32::MAX;

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn le64(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// A little-endian integer of one to eight bytes, sign-extended.
fn signed(bytes: &[u8]) -> Option<i64> {
    let mut raw = [0; 8];
    raw.get_mut(..bytes.len())?.copy_from_slice(bytes);
    let spare = 64 - 8 * bytes.len() as u32;
    Some(i64::from_le_bytes(raw).checked_shl(spare)? >> spare)
}

/// Append a UTF-16 name. One with an unpaired surrogate appends nothing.
fn utf8(wide: &[u8], out: &mut String) -> bool {
    let start = out.len();
    let units = wide
        .chunks_exact(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]));
    let whole = wide.len().is_multiple_of(2)
        && char::decode_utf16(units).all(|c| c.map(|c| out.push(c)).is_ok());
    if !whole {
        out.truncate(start);
    }
    whole
}

/// Cluster size, record size and the file table's first cluster.
fn geometry(boot: &[u8]) -> Option<(u64, usize, u64)> {
    let sector = u64::from(le16(boot, 0x0b)?);
    let count = *boot.get(0x0d)?;
    // Both sizes are stored as a negative power of two when a count cannot say them.
    let cluster = sector.checked_mul(if count > 0x80 {
        1_u64.checked_shl(256 - u32::from(count))?
    } else {
        count.into()
    })?;
    let size = *boot.get(0x40)? as i8;
    let record = if size < 0 {
        1_u64.checked_shl(u32::from(size.unsigned_abs()))?
    } else {
        cluster.checked_mul(size as u64)?
    };
    let sound = boot.get(3..11)? == b"NTFS    "
        && sector.is_power_of_two()
        && (512..=4096).contains(&sector)
        && cluster.is_power_of_two()
        && cluster <= 2 << 20
        && record.is_power_of_two()
        && (512..=65536).contains(&record);
    sound.then_some((cluster, record as usize, le64(boot, 0x30)?))
}

/// The used part of an in-use record. On disk the last two bytes of each
/// 512-byte sector hold a check value, so that a write torn between sectors
/// shows, and the bytes they displaced wait in the record's header.
fn open(record: &mut [u8]) -> Option<&[u8]> {
    if record.get(..4)? != b"FILE" || le16(record, 22)? & 1 == 0 {
        return None;
    }
    let (at, count) = (usize::from(le16(record, 4)?), usize::from(le16(record, 6)?));
    if count != record.len() / 512 + 1 || at + 2 * count > 510 {
        return None;
    }
    for sector in 1..count {
        let end = sector * 512;
        if record[end - 2..end] != record[at..at + 2] {
            return None;
        }
        record.copy_within(at + 2 * sector..at + 2 * sector + 2, end - 2);
    }
    record.get(..le32(record, 24)? as usize)
}

/// Which records of the table are in use, a bit each, from the table's
/// own bitmap in its first record. None when it cannot be read there, and
/// then every record is read.
fn in_use(source: &impl Source, map: &Map, size: usize, records: u64) -> Option<Vec<u8>> {
    let first = map.fetch(source, size, 0).ok()?;
    let unnamed = |&(kind, attr): &(u32, &[u8])| kind == BITMAP && attr.get(9) == Some(&0);
    let (_, attr) = attributes(&first).find(unnamed)?;
    if let Some(value) = value(attr) {
        return Some(value.to_vec());
    }
    // A bit for each record there can be, and some slack the system keeps.
    let len = le64(attr, 48)?.min(le64(attr, 56)?);
    if len > records.div_ceil(8) + (1 << 20) {
        return None;
    }
    let mut far = Map {
        cluster: map.cluster,
        runs: vec![],
    };
    far.extend(attr)?;
    let mut buf = vec![0; (len as usize).next_multiple_of(map.cluster as usize)];
    far.read(source, 0, &mut buf).ok()?;
    buf.truncate(len as usize);
    Some(buf)
}

/// A record's attributes in order, as far as its link.
fn attributes(record: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    let mut at = le16(record, 20).map_or(record.len(), usize::from);
    std::iter::from_fn(move || {
        let (kind, len) = (le32(record, at)?, le32(record, at + 4)? as usize);
        let attr = record.get(at..)?.get(..len)?;
        at += len;
        (kind <= LINK && len >= 24).then_some((kind, attr))
    })
}

/// The contents of an attribute that are kept in the record itself.
fn value(attr: &[u8]) -> Option<&[u8]> {
    if *attr.get(8)? != 0 {
        return None;
    }
    attr.get(usize::from(le16(attr, 20)?)..)?
        .get(..le32(attr, 16)? as usize)
}

// A stretch of a file, in clusters: where it starts in the file, how long
// it is and where it lies on the volume. A hole lies nowhere and reads as zero.
struct Run {
    vcn: u64,
    count: u64,
    lcn: Option<u64>,
}

struct Map {
    cluster: u64,
    runs: Vec<Run>,
}

impl Map {
    fn end(&self) -> u64 {
        self.runs.last().map_or(0, |r| r.vcn + r.count)
    }

    /// Append the runs of one attribute record. Each is packed as a byte of
    /// two field sizes, a length, and a signed step from where the run
    /// before it began. A run without a step is a hole.
    fn extend(&mut self, attr: &[u8]) -> Option<()> {
        let mut pairs = attr.get(usize::from(le16(attr, 32)?)..)?;
        let (mut vcn, mut lcn) = (self.end(), 0_i64);
        while let Some((&sizes, rest)) = pairs.split_first()
            && sizes != 0
        {
            let (count, rest) = rest.split_at_checked(usize::from(sizes & 15))?;
            let (step, rest) = rest.split_at_checked(usize::from(sizes >> 4))?;
            pairs = rest;
            let count = u64::try_from(signed(count)?).ok().filter(|&c| c > 0)?;
            let place = if step.is_empty() {
                None
            } else {
                lcn = lcn.checked_add(signed(step)?)?;
                Some(u64::try_from(lcn).ok()?)
            };
            self.runs.push(Run {
                vcn,
                count,
                lcn: place,
            });
            vcn = vcn.checked_add(count)?;
        }
        Some(())
    }

    /// Fill `buf`, a whole number of clusters, from cluster `vcn` of the file.
    fn read(&self, source: &impl Source, mut vcn: u64, mut buf: &mut [u8]) -> io::Result<()> {
        while !buf.is_empty() {
            let run = self.runs[..self.runs.partition_point(|r| r.vcn <= vcn)]
                .last()
                .filter(|r| vcn - r.vcn < r.count)
                .ok_or(InvalidData)?;
            let skip = vcn - run.vcn;
            let len = (run.count - skip)
                .saturating_mul(self.cluster)
                .min(buf.len() as u64);
            let (head, tail) = buf.split_at_mut(len as usize);
            match run.lcn.map(|lcn| (lcn + skip).checked_mul(self.cluster)) {
                Some(offset) => source.read_at(offset.ok_or(InvalidData)?, head)?,
                None => head.fill(0),
            }
            vcn += len / self.cluster;
            buf = tail;
        }
        Ok(())
    }

    /// The used part of record `number` of the file table, read through
    /// however much of the table is mapped so far.
    fn fetch(&self, source: &impl Source, size: usize, number: u64) -> io::Result<Vec<u8>> {
        let at = number.checked_mul(size as u64).ok_or(InvalidData)?;
        let skip = (at % self.cluster) as usize;
        let mut buf = vec![0; (skip + size).next_multiple_of(self.cluster as usize)];
        self.read(source, at / self.cluster, &mut buf)?;
        Ok(open(&mut buf[skip..skip + size])
            .ok_or(InvalidData)?
            .to_vec())
    }

    /// Map the whole file table from its first record, and return with it
    /// the number of bytes that hold records.
    fn table(source: &impl Source, cluster: u64, size: usize, lcn: u64) -> io::Result<(Self, u64)> {
        let mut map = Map {
            cluster,
            runs: vec![Run {
                vcn: 0,
                count: (size as u64).div_ceil(cluster),
                lcn: Some(lcn),
            }],
        };
        let first = map.fetch(source, size, 0)?;
        let unnamed = |&(kind, attr): &(u32, &[u8])| kind == DATA && attr.get(9) == Some(&0);
        let (_, data) = attributes(&first).find(unnamed).ok_or(InvalidData)?;
        let limit = le64(data, 48).min(le64(data, 56)).ok_or(InvalidData)?;
        map.runs.clear();
        if data[8] == 0 || map.extend(data).is_none() {
            return Err(InvalidData.into());
        }

        // A table in too many pieces for one record lists the records that
        // describe the rest. Those lie in the part already mapped.
        let listed = attributes(&first).find(|a| a.0 == LIST).map(|a| a.1);
        let list = match listed.map(|attr| (attr, value(attr))) {
            None => vec![],
            Some((_, Some(value))) => value.to_vec(),
            Some((attr, None)) => {
                // NTFS lets the list grow to 256 KiB and no further.
                let len = le64(attr, 48).filter(|&len| len <= 256 << 10);
                let len = len.ok_or(InvalidData)? as usize;
                let mut far = Map {
                    cluster,
                    runs: vec![],
                };
                far.extend(attr).ok_or(InvalidData)?;
                let mut buf = vec![0; len.next_multiple_of(cluster as usize)];
                far.read(source, 0, &mut buf)?;
                buf.truncate(len);
                buf
            }
        };
        let mut extents = vec![];
        let mut rest = &list[..];
        while let (Some(kind), Some(len)) = (le32(rest, 0), le16(rest, 4))
            && len >= 26
            && let Some((entry, tail)) = rest.split_at_checked(len.into())
        {
            rest = tail;
            if kind == DATA
                && entry[6] == 0
                && let (Some(vcn), Some(record)) = (le64(entry, 8), le64(entry, 16))
                && vcn != 0
            {
                extents.push((vcn, record & RECORD));
            }
        }
        extents.sort_unstable();
        for (vcn, number) in extents {
            let record = map.fetch(source, size, number)?;
            let attr = attributes(&record)
                .filter(unnamed)
                .find(|a| le64(a.1, 16) == Some(vcn));
            if vcn != map.end() || attr.and_then(|a| map.extend(a.1)).is_none() {
                return Err(InvalidData.into());
            }
        }
        // No two stretches of a real table share clusters. One that claims
        // they do could ask for far more memory than its volume holds.
        let mut placed: Vec<_> = map
            .runs
            .iter()
            .filter_map(|r| Some((r.lcn?, r.count)))
            .collect();
        placed.sort_unstable();
        if placed
            .windows(2)
            .any(|pair| pair[0].0 + pair[0].1 > pair[1].0)
        {
            return Err(InvalidData.into());
        }
        Ok((map, limit))
    }
}

#[derive(Clone, Copy)]
struct Node {
    // Last data change in NTFS time.
    time: i64,
    // A folder has no size to show. Its field holds when its record last
    // changed, which no program can set back.
    size: u64,
    // The first name in this folder. Each name leads to the next.
    child: u32,
    sequence: u16,
    flags: u16,
}

const EMPTY: Node = Node {
    time: 0,
    size: 0,
    child: NONE,
    sequence: 0,
    flags: 0,
};

// The text of a name runs up to where the next name starts.
struct Name {
    // The parent's record, then the next name in the same folder.
    link: u32,
    owner: u32,
    start: u32,
    // How often the parent's record and the owner's had been reused when
    // the name was written. A record reused since holds something else.
    sequence: u16,
    from: u16,
}

// Records `record..end` lie on disk, and the first has this place among the
// nodes. A table with a hole would otherwise claim nodes that no read backs.
struct Span {
    record: u64,
    end: u64,
    slot: u64,
}

fn node<'a>(spans: &[Span], nodes: &'a mut [Node], record: u32) -> Option<&'a mut Node> {
    let record = u64::from(record);
    let span = spans[..spans.partition_point(|s| s.record <= record)].last()?;
    nodes
        .get_mut((span.slot + record.checked_sub(span.record)?) as usize)
        .filter(|_| record < span.end)
}

#[derive(Default)]
struct Table {
    nodes: Vec<Node>,
    names: Vec<Name>,
    text: String,
    // File sizes found outside the record they belong to, which may be read later.
    sizes: Vec<(u32, u64)>,
}

impl Table {
    fn add(&mut self, raw: &mut [u8], number: u32, slot: usize) {
        let Some(record) = open(raw) else {
            return;
        };
        let (Some(sequence), Some(flags), Some(base)) =
            (le16(record, 16), le16(record, 22), le64(record, 32))
        else {
            return;
        };
        // Attributes that outgrow a record move to others that name it as their base.
        let (whole, from) = if base == 0 {
            (number.into(), sequence)
        } else {
            (base & RECORD, (base >> 48) as u16)
        };
        let Ok(owner) = u32::try_from(whole) else {
            return;
        };
        let folder = flags & 2 != 0;
        let mut node = Node {
            sequence,
            flags: if folder { USED | FOLDER } else { USED },
            ..EMPTY
        };
        for (kind, attr) in attributes(record) {
            match kind {
                STANDARD => {
                    if let Some(value) = value(attr)
                        && let (Some(time), Some(changed)) = (le64(value, 8), le64(value, 16))
                        && let Some(attributes) = le32(value, 32)
                    {
                        node.time = time as i64;
                        node.size = if folder { changed } else { 0 };
                        node.flags |= attributes as u16 & HIDDEN;
                    }
                }
                // The first sixteen records are the volume's own files. A
                // name of kind 2 is the 8.3 alias of a longer one beside it.
                NAME => {
                    if let Some(value) = value(attr)
                        && let (Some(parent), Some(&len)) = (le64(value, 0), value.get(0x40))
                        && let Some(wide) = value.get(0x42..0x42 + 2 * usize::from(len))
                        && let Ok(link) = u32::try_from(parent & RECORD)
                        && value[0x41] != 2
                        && owner >= 16
                    {
                        self.names.push(Name {
                            link,
                            owner,
                            start: self.text.len() as u32,
                            sequence: (parent >> 48) as u16,
                            from,
                        });
                        // A name that is not Unicode keeps its place without
                        // text, to be counted once its folder is laid out.
                        utf8(wide, &mut self.text);
                    }
                }
                DATA if !folder && attr.get(9) == Some(&0) => {
                    let size = match attr.get(8) {
                        Some(0) => le32(attr, 16).map(u64::from),
                        // Only the first piece of a file in pieces knows its length.
                        _ if le64(attr, 16) == Some(0) => le64(attr, 48),
                        _ => None,
                    };
                    match size {
                        Some(size) if base == 0 => node.size = size,
                        Some(size) => self.sizes.push((owner, size)),
                        None => {}
                    }
                }
                // A junction or symbolic link stands in for another place and
                // is not followed. Other tags mark ordinary files that a
                // driver fills in, such as cloud or compressed system files.
                LINK if value(attr).and_then(|v| le32(v, 0)).unwrap_or(0) & 0x2000_0000 != 0 => {
                    node.flags |= LINKED;
                }
                _ => {}
            }
        }
        if base == 0 {
            self.nodes[slot] = node;
        }
    }
}

/// Read the whole file table and lay out every folder beneath the folder
/// whose NTFS file reference is `id`, reporting paths under `root`. The low
/// 48 bits of a reference number a record, and record 5 is the volume root.
/// Returns the folders, `root` and empty ones included, and the number of
/// names skipped because they could not be represented.
pub fn survey(
    source: &(impl Source + Sync),
    root: &Path,
    id: u64,
    settings: &Settings,
    stop: &AtomicBool,
    threads: usize,
) -> io::Result<(Vec<Directory>, usize)> {
    let halt = || match stop.load(Ordering::Relaxed) {
        true => Err(io::ErrorKind::Interrupted),
        false => Ok(()),
    };
    // A drive with 4096-byte sectors cannot return less.
    let mut boot = [0; 4096];
    source.read_at(0, &mut boot)?;
    let (cluster, size, first) = geometry(&boot).ok_or(InvalidData)?;
    let (map, limit) = Map::table(source, cluster, size, first)?;
    let record = size as u64;
    let limit = limit.min(map.end().saturating_mul(cluster));
    if limit / record > u32::MAX.into() {
        return Err(InvalidData.into());
    }
    let short = |_| io::ErrorKind::OutOfMemory;

    let mut spans: Vec<Span> = vec![];
    let mut joined = false;
    for run in &map.runs {
        if run.lcn.is_some() {
            let end = (run.vcn + run.count).saturating_mul(cluster).min(limit) / record;
            match spans.last_mut() {
                // With clusters smaller than records, one record can
                // straddle two runs. Only a hole ends a span.
                Some(span) if joined => span.end = end,
                _ => spans.push(Span {
                    record: run.vcn.saturating_mul(cluster).div_ceil(record).min(end),
                    end,
                    slot: 0,
                }),
            }
        }
        joined = run.lcn.is_some();
    }
    let mut slots = 0;
    for span in &mut spans {
        span.slot = slots;
        slots += span.end - span.record;
    }

    // Whole clusters and whole records both divide a chunk. Each thread
    // reads its own stretch of the table from start to end, chunk by chunk.
    // Where a disk has no arm to move, the stretches are read side by side.
    let chunk = CHUNK.max(cluster) as usize;
    let per = (chunk as u64 / record).max(1);
    let mut stretches = vec![];
    for span in &spans {
        let share = (span.end - span.record).div_ceil(threads.max(1) as u64);
        let share = share.next_multiple_of(per).max(per);
        let mut number = span.record;
        while number < span.end {
            let end = span.end.min(number + share);
            stretches.push((number, end));
            number = end;
        }
    }
    // Records the table's bitmap marks free are not read. On a volume that
    // has seen many files come and go they can be most of the table.
    let used = in_use(source, &map, size, limit / record);
    let used = |n: u64| {
        let byte = used
            .as_ref()
            .map_or(Some(&0xff), |u| u.get((n / 8) as usize));
        byte.is_none_or(|b| b >> (n % 8) & 1 != 0)
    };
    // Reads start and end on whole clusters.
    let step = (cluster / record).max(1);
    let read = |&(mut number, end): &(u64, u64)| -> io::Result<(Table, u64)> {
        let mut table = Table::default();
        let mut buffer = vec![0; chunk];
        let mut fetched = 0;
        while number < end {
            halt()?;
            let count = (end - number).min(per);
            let slot = table.nodes.len();
            table.nodes.try_reserve(count as usize).map_err(short)?;
            table.nodes.resize(slot + count as usize, EMPTY);
            let first = (0..count).find(|&i| used(number + i));
            if let Some(first) = first {
                let last = (first..count)
                    .rev()
                    .find(|&i| used(number + i))
                    .unwrap_or(first);
                let from = first / step * step;
                let to = (last + 1).next_multiple_of(step).min(count);
                let bytes = ((to - from) * record) as usize;
                let buf = &mut buffer[..bytes.next_multiple_of(cluster as usize)];
                map.read(source, (number + from) * record / cluster, buf)?;
                fetched += to - from;
                for (i, raw) in buf[..bytes].chunks_exact_mut(size).enumerate() {
                    let i = from as usize + i;
                    if used(number + i as u64) {
                        table.add(raw, number as u32 + i as u32, slot + i);
                    }
                }
            }
            number += count;
        }
        Ok((table, fetched))
    };
    let parts = system::spread(&stretches, threads, read);
    let mut table = Table::default();
    let mut fetched = 0;
    for part in parts {
        let (part, count) = part?;
        fetched += count;
        // A folder's names are stored twice over in a block of at most 4 GiB.
        if table.text.len() + part.text.len() > 1 << 30
            || table.names.len() + part.names.len() >= NONE as usize
        {
            return Err(InvalidData.into());
        }
        let text = table.text.len() as u32;
        table.nodes.try_reserve(part.nodes.len()).map_err(short)?;
        table.nodes.extend(part.nodes);
        table.names.extend(part.names.into_iter().map(|name| Name {
            start: name.start + text,
            ..name
        }));
        table.text.push_str(&part.text);
        table.sizes.extend(part.sizes);
    }

    crate::index::trace(|| format!("{}: {fetched} of {slots} records read", root.display()));
    let Table {
        mut nodes,
        mut names,
        text,
        sizes,
    } = table;
    for (owner, size) in sizes {
        if let Some(node) = node(&spans, &mut nodes, owner).filter(|n| n.flags & FOLDER == 0) {
            node.size = size;
        }
    }
    // Thread the names in each folder into a list, last name first so that
    // every list runs in the order of the table. A name written for an
    // earlier use of its parent's record belongs to no folder that exists.
    for i in (0..names.len()).rev() {
        let sequence = names[i].sequence;
        let parent = node(&spans, &mut nodes, names[i].link).filter(|p| p.sequence == sequence);
        names[i].link = parent.map_or(NONE, |p| std::mem::replace(&mut p.child, i as u32));
    }

    let start = u32::try_from(id & RECORD).ok();
    let start = start.and_then(|record| node(&spans, &mut nodes, record));
    let start = start.filter(|n| n.flags & FOLDER != 0 && u64::from(n.sequence) == id >> 48);
    let start = start.ok_or(io::ErrorKind::NotFound)?;
    start.flags |= SEEN;
    let mut pending = vec![(id & RECORD, *start, Arc::<Path>::from(root))];
    let (mut dirs, mut skipped) = (vec![], 0);
    while let Some((record, folder, path)) = pending.pop() {
        halt()?;
        let mut dir = Directory::new(path.clone());
        dir.id = record | u64::from(folder.sequence) << 48;
        let changed = folder.time.max(folder.size as i64);
        dir.stamp = system::settled(changed.saturating_sub(EPOCH).saturating_mul(100));
        let excluded: Vec<_> = settings
            .excluded
            .iter()
            .filter(|p| p.parent() == Some(&path))
            .filter_map(|p| p.file_name())
            .collect();
        let mut next = folder.child;
        let mut named = std::collections::HashSet::new();
        while let Some(name) = names.get(next as usize) {
            let end = names
                .get(next as usize + 1)
                .map_or(text.len(), |n| n.start as usize);
            next = name.link;
            // The checks follow the order of the directory walker. A name
            // that would lead a path somewhere else is no name at all.
            let plain = |t: &&str| {
                !matches!(*t, "" | "." | "..")
                    && !t.contains(|c| c == '\0' || std::path::is_separator(c))
            };
            let Some(text) = text.get(name.start as usize..end).filter(plain) else {
                skipped += 1;
                continue;
            };
            if (!settings.hidden && text.starts_with('.')) || excluded.contains(&OsStr::new(text)) {
                continue;
            }
            let Some(child) = node(&spans, &mut nodes, name.owner) else {
                continue;
            };
            if child.flags & USED == 0
                || child.sequence != name.from
                || child.flags & LINKED != 0
                || (cfg!(windows) && !settings.hidden && child.flags & HIDDEN != 0)
            {
                continue;
            }
            // A file replaced while the table was read can leave its old
            // record and its new one both naming it. One is enough: the
            // journal read after the table lists the folder again.
            if !named.insert(text) {
                continue;
            }
            let folder = child.flags & FOLDER != 0;
            let seconds = (child.time.saturating_sub(EPOCH) / 10_000_000).max(0);
            dir.push(text, folder, if folder { 0 } else { child.size }, seconds);
            // A folder is laid out once, however many names lead to it.
            if folder && child.flags & SEEN == 0 {
                child.flags |= SEEN;
                pending.push((name.owner.into(), *child, path.join(text).into()));
            }
        }
        dir.entries.shrink_to_fit();
        dir.names.shrink_to_fit();
        dirs.push(dir);
    }
    Ok((dirs, skipped))
}
