//! Word, Excel and PowerPoint files from before 2007, and mail saved by
//! Outlook: streams of records, in a file laid out as a small disk.
use super::{
    Out, Scratch, Source, Stop,
    charset::{self, Page},
    window::Window,
};
use std::io::Write;

// The places a stream may be scattered over, 8 bytes each. Programs write
// them in a handful.
const RUNS: usize = 1 << 15;

pub fn text(source: &Source, scratch: &mut Scratch, out: Out) -> Result<(), Stop> {
    let disk = Disk::open(source)?;
    let mut text = Text {
        source,
        out,
        line: vec![],
        half: 0,
        fields: 0,
        code: 0,
    };
    let find = |name: &str| disk.files.iter().find(|f| f.0 == name);
    if let Some(file) = find("worddocument") {
        let tables = [find("0table"), find("1table")];
        return word(&disk, file, tables, &mut text);
    }
    if let Some(file) = find("workbook").or_else(|| find("book")) {
        return book(&disk, file, &mut text);
    }
    if let Some(file) = find("powerpoint document") {
        return slides(&disk, file, &mut text);
    }
    let mut mail = false;
    for file in &disk.files {
        // Subject, sender, who it is to, copies and the text itself.
        let Some(kind) = file.0.strip_prefix("__substg1.0_") else {
            continue;
        };
        let wide = kind.ends_with("001f");
        if !(wide || kind.ends_with("001e"))
            || !["0037", "0c1a", "0c1f", "0e04", "0e03", "1000"]
                .iter()
                .any(|k| kind.starts_with(k))
        {
            continue;
        }
        mail = true;
        let stream = disk.stream(file)?;
        let read = |at, into: &mut [u8]| stream.read(source, at, into);
        let mut window = Window::new(1 << 12, &read);
        text.run(&mut window, 0, stream.len, wide, &charset::WESTERN)?;
        text.pause()?;
    }
    if mail {
        return Ok(());
    }
    // Some other program's.
    source.plain(&mut scratch.piece, text.out)
}

// A stream: where it starts and ends, in runs of where one starts in it and
// where that is in the file.
#[derive(Default)]
struct Stream {
    runs: Vec<(u32, u32)>,
    len: u64,
}

impl Stream {
    // Where in the file `at` is, and how much follows it there.
    fn place(&self, at: u64) -> Option<(u64, u64)> {
        let next = self.runs.partition_point(|r| u64::from(r.0) <= at);
        let run = self.runs.get(next.checked_sub(1)?)?;
        let end = self.runs.get(next).map_or(self.len, |r| r.0.into());
        let left = end.checked_sub(at).filter(|&n| n > 0)?;
        Some((u64::from(run.1) + at - u64::from(run.0), left))
    }

    fn push(&mut self, size: u64, place: u64) -> Result<(), Stop> {
        let near = self
            .runs
            .last()
            .is_some_and(|r| u64::from(r.1) + self.len - u64::from(r.0) == place);
        if !near {
            let (Ok(at), Ok(place)) = (self.len.try_into(), place.try_into()) else {
                return Err(Stop::Unreadable);
            };
            if self.runs.len() == RUNS {
                return Err(Stop::Unreadable);
            }
            self.runs.push((at, place));
        }
        self.len += size;
        Ok(())
    }

    fn read(&self, source: &Source, at: u64, into: &mut [u8]) -> Result<usize, Stop> {
        let mut n = 0;
        while n < into.len()
            && let Some((place, left)) = self.place(at + n as u64)
        {
            let most = (into.len() - n).min(left.try_into().unwrap_or(usize::MAX));
            let got = source.read(place, &mut into[n..n + most])?;
            n += got;
            if got < most {
                break;
            }
        }
        Ok(n)
    }
}

// The whole file, its streams found by their names in small letters.
struct Disk<'a> {
    source: &'a Source<'a>,
    // Sectors, as a power of two, and the list of which follows which.
    shift: u32,
    next: Stream,
    // The same for small streams, which share one.
    small_next: Stream,
    small: Stream,
    limit: u32,
    files: Vec<File>,
}

// Its name, first sector and length.
type File = (String, u32, u32);

impl<'a> Disk<'a> {
    fn open(source: &'a Source<'a>) -> Result<Self, Stop> {
        let mut head = [0; 512];
        source.read(0, &mut head)?;
        let shift = u32::from(short(&head, 30));
        if shift != 9 && shift != 12 {
            return Err(Stop::Unreadable);
        }
        let mut disk = Self {
            source,
            shift,
            next: Stream::default(),
            small_next: Stream::default(),
            small: Stream::default(),
            limit: long(&head, 56),
            files: vec![],
        };
        // Where the list of sectors is itself: in the header, and for a large
        // file in sectors that name each other.
        let size = 1 << shift;
        let most = (source.len >> shift >> (shift - 2)) + 1;
        let mut left = u64::from(long(&head, 44)).min(most);
        let mut sector = vec![0; size];
        let mut names = &head[76..];
        let mut after = long(&head, 68);
        while left > 0 {
            for name in names.chunks_exact(4).take(left as usize) {
                disk.next.push(size as u64, disk.place(long(name, 0)))?;
                left -= 1;
            }
            if left > 0 {
                if source.read(disk.place(after), &mut sector)? < size {
                    break;
                }
                after = long(&sector, size - 4);
                names = &sector[..size - 4];
            }
        }
        let list = disk.chain(long(&head, 48), source.len)?;
        disk.small_next = disk.chain(long(&head, 60), source.len)?;
        let read = |at, into: &mut [u8]| list.read(source, at, into);
        let mut window = Window::new(1 << 12, &read);
        // The first entry is the root. Below it, entries point at others on
        // either side. What an embedded document holds is further down.
        let root = entry(&mut window, 0)?;
        disk.small = disk.chain(long(&root, 116), long(&root, 120).into())?;
        let mut open = vec![long(&root, 76)];
        // No more than a few hundred, and never round and round.
        for _ in 0..4096 {
            let Some(id) = open.pop() else {
                break;
            };
            if id > 1 << 20 {
                continue;
            }
            let entry = entry(&mut window, id)?;
            open.extend([long(&entry, 72), long(&entry, 68)]);
            if entry[66] == 2 {
                let units = entry[..64].chunks_exact(2).map(|u| short(u, 0));
                let name: String = char::decode_utf16(units.take_while(|&u| u != 0))
                    .map(|c| c.unwrap_or('?').to_ascii_lowercase())
                    .collect();
                disk.files
                    .push((name, long(&entry, 116), long(&entry, 120)));
            }
        }
        Ok(disk)
    }

    fn place(&self, sector: u32) -> u64 {
        (u64::from(sector) + 1) << self.shift
    }

    // The sectors from `first` on, as far as `len` bytes.
    fn chain(&self, first: u32, len: u64) -> Result<Stream, Stop> {
        self.follow(&self.next, first, len, self.shift, |s| Some(self.place(s)))
    }

    fn stream(&self, file: &File) -> Result<Stream, Stop> {
        let &(_, first, len) = file;
        if len >= self.limit {
            return self.chain(first, len.into());
        }
        self.follow(&self.small_next, first, len.into(), 6, |s| {
            Some(self.small.place(u64::from(s) << 6)?.0)
        })
    }

    fn follow(
        &self,
        next: &Stream,
        mut sector: u32,
        len: u64,
        shift: u32,
        place: impl Fn(u32) -> Option<u64>,
    ) -> Result<Stream, Stop> {
        let read = |at, into: &mut [u8]| next.read(self.source, at, into);
        let mut window = Window::new(1 << 12, &read);
        let mut stream = Stream::default();
        // Longer than the file only when it goes round.
        let len = len.min(self.source.len);
        while stream.len < len
            && let Some(at) = place(sector).filter(|&at| at < self.source.len)
        {
            stream.push(1 << shift, at)?;
            let after = window.at(u64::from(sector) * 4, 4)?;
            if after.len() < 4 {
                break;
            }
            sector = long(after, 0);
        }
        stream.len = stream.len.min(len);
        Ok(stream)
    }
}

fn entry(window: &mut Window, id: u32) -> Result<[u8; 128], Stop> {
    let data = window.at(u64::from(id) * 128, 128)?;
    data.first_chunk().copied().ok_or(Stop::Unreadable)
}

fn short(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn long(bytes: &[u8], at: usize) -> u32 {
    u32::from(short(bytes, at)) | u32::from(short(bytes, at + 2)) << 16
}

// Letters on their way out.
struct Text<'a> {
    source: &'a Source<'a>,
    out: Out<'a>,
    line: Vec<u8>,
    // The first half of a pair in UTF-16.
    half: u16,
    // Fields open in Word, one inside another, and the one whose code is
    // passed over until what it comes to, 0 if none.
    fields: u32,
    code: u32,
}

impl Text<'_> {
    // `len` bytes from `at` on, with one byte to a letter or two.
    fn run(
        &mut self,
        window: &mut Window,
        mut at: u64,
        len: u64,
        wide: bool,
        page: &Page,
    ) -> Result<(), Stop> {
        let size = 1 + usize::from(wide);
        let mut left = len;
        while left >= size as u64 {
            let data = window.at(at, size)?;
            let n = data.len().min(left.try_into().unwrap_or(usize::MAX)) / size * size;
            if n == 0 {
                return Err(Stop::Unreadable);
            }
            // The same text named again and again is not a real document.
            self.source.spend(n)?;
            if wide {
                for pair in data[..n].chunks_exact(2) {
                    if let Some(letter) = charset::unit(short(pair, 0), &mut self.half) {
                        self.letter(letter);
                    }
                }
            } else {
                for &byte in &data[..n] {
                    self.letter(charset::letter(page, byte));
                }
            }
            at += n as u64;
            left -= n as u64;
            (self.out)(&self.line)?;
            self.line.clear();
        }
        Ok(())
    }

    fn letter(&mut self, letter: char) {
        match letter {
            // The code of a field, what it comes to, and its end.
            '\x13' => {
                self.fields = self.fields.saturating_add(1);
                if self.code == 0 {
                    self.code = self.fields;
                }
            }
            '\x14' | '\x15' => {
                if self.code == self.fields {
                    self.code = 0;
                }
                if letter == '\x15' {
                    self.fields = self.fields.saturating_sub(1);
                }
            }
            // The end of a paragraph, cell, line, page or column, or a tab.
            '\r' | '\x07' | '\t'..='\x0c' | '\x0e' => {
                // No code goes on past one: its end was lost.
                self.code = 0;
                self.line.push(b'\n');
            }
            _ if self.code > 0 => {}
            '\x1e' => self.line.push(b'-'),
            // Where a picture or note hangs.
            '\0'..' ' => {}
            _ => charset::put(letter, &mut self.line),
        }
    }

    fn pause(&mut self) -> Result<(), Stop> {
        (self.out)(b"\n")
    }
}

// Word: the text lies in pieces, listed in another stream in the order they
// are read. Notes, headers, comments and text boxes follow the text itself.
fn word(disk: &Disk, file: &File, tables: [Option<&File>; 2], text: &mut Text) -> Result<(), Stop> {
    let source = disk.source;
    let stream = disk.stream(file)?;
    let read = |at, into: &mut [u8]| stream.read(source, at, into);
    let mut window = Window::new(1 << 14, &read);
    let head = window.at(0, 0x1aa)?;
    if head.len() < 0x1aa {
        return Err(Stop::Unreadable);
    }
    let flags = short(head, 10);
    // Locked with a password.
    if flags & 0x100 != 0 {
        return Err(Stop::Unreadable);
    }
    if short(head, 2) < 0xc1 {
        // Before Word 97, in one piece.
        let (from, to) = (long(head, 0x18), long(head, 0x1c));
        let len = to.saturating_sub(from).into();
        return text.run(&mut window, from.into(), len, false, &charset::WESTERN);
    }
    let (mut at, len) = (u64::from(long(head, 0x1a2)), long(head, 0x1a6));
    let end = at + u64::from(len);
    let table = tables[usize::from(flags & 0x200 != 0)].ok_or(Stop::Unreadable)?;
    let table = disk.stream(table)?;
    let read = |at, into: &mut [u8]| table.read(source, at, into);
    let mut starts = Window::new(1 << 12, &read);
    let mut places = Window::new(1 << 12, &read);
    // How pieces look comes before where they are.
    let list = loop {
        let data = starts.at(at, 5)?;
        if data.len() < 5 || at >= end {
            return Err(Stop::Unreadable);
        }
        match data[0] {
            1 => at += 3 + u64::from(short(data, 1)),
            2 => break at + 5,
            _ => return Err(Stop::Unreadable),
        }
    };
    let count = end.saturating_sub(list + 4) / 12;
    for i in 0..count {
        let bounds = starts.at(list + i * 4, 8)?;
        let place = places.at(list + (count + 1) * 4 + i * 8, 8)?;
        if bounds.len() < 8 || place.len() < 8 {
            return Err(Stop::Unreadable);
        }
        let letters = u64::from(long(bounds, 4).saturating_sub(long(bounds, 0)));
        let place = u64::from(long(place, 2) & 0x7fff_ffff);
        if place & 0x4000_0000 != 0 {
            let at = (place & 0x3fff_ffff) / 2;
            text.run(&mut window, at, letters, false, &charset::WESTERN)?;
        } else {
            text.run(&mut window, place, letters * 2, true, &charset::WESTERN)?;
        }
    }
    text.pause()
}

// PowerPoint: records, some of which hold others.
fn slides(disk: &Disk, file: &File, text: &mut Text) -> Result<(), Stop> {
    let stream = disk.stream(file)?;
    let read = |at, into: &mut [u8]| stream.read(disk.source, at, into);
    let mut window = Window::new(1 << 14, &read);
    let mut at = 0;
    let mut holder = 0;
    // Where records inside a record of another kind end.
    let mut inner = 0;
    loop {
        let head = window.at(at, 8)?;
        if head.len() < 8 {
            return Ok(());
        }
        let (version, kind, len) = (short(head, 0), short(head, 2), u64::from(long(head, 4)));
        at += 8;
        match kind {
            // What masters say is not on any slide.
            1016 => at += len,
            4080 if version >> 4 == 1 => at += len,
            _ if version & 15 == 15 => holder = kind,
            5003 => inner = at + len,
            _ if at < inner + 8 && at + len > inner => at = at.max(inner),
            // Of strings, only comments, headers and footers.
            4000 | 4008 | 4026 => {
                if kind != 4026 || matches!(holder, 4057 | 12000) {
                    text.run(&mut window, at, len, kind != 4008, &charset::WESTERN)?;
                    text.pause()?;
                }
                at += len;
            }
            _ => at += len,
        }
    }
}

// Where the rest of a record in Excel is. One too long goes on in others.
struct Record {
    at: u64,
    left: usize,
}

impl Record {
    // Go on to the next one, if there is one for this.
    fn more(&mut self, window: &mut Window) -> Result<(), Stop> {
        while self.left == 0 {
            let head = window.at(self.at, 4)?;
            if head.len() < 4 || short(head, 0) != 0x3c {
                return Err(Stop::Unreadable);
            }
            self.at += 4;
            self.left = short(head, 2).into();
        }
        Ok(())
    }

    fn byte(&mut self, window: &mut Window) -> Result<u8, Stop> {
        self.more(window)?;
        let byte = window.at(self.at, 1)?.first().copied();
        self.at += 1;
        self.left -= 1;
        byte.ok_or(Stop::Unreadable)
    }

    fn number(&mut self, window: &mut Window, size: u32) -> Result<usize, Stop> {
        let mut number = 0;
        for i in 0..size {
            number |= usize::from(self.byte(window)?) << (8 * i);
        }
        Ok(number)
    }

    fn skip(&mut self, window: &mut Window, mut n: usize) -> Result<(), Stop> {
        while n > 0 {
            self.more(window)?;
            let some = n.min(self.left);
            self.at += some as u64;
            self.left -= some;
            n -= some;
        }
        Ok(())
    }

    // So many letters. Each record they go on in says anew how wide they are.
    fn string(
        &mut self,
        window: &mut Window,
        mut letters: usize,
        mut wide: bool,
        page: &Page,
        text: &mut Text,
    ) -> Result<(), Stop> {
        while letters > 0 {
            if self.left == 0 {
                wide = self.byte(window)? & 1 != 0;
            }
            let size = 1 + usize::from(wide);
            let n = (letters * size).min(self.left / size * size);
            text.run(window, self.at, n as u64, wide, page)?;
            letters -= n / size;
            self.at += n as u64;
            self.left -= n;
            if self.left < size {
                self.left = 0;
            }
        }
        text.pause()
    }
}

// Excel: one record to a cell, and one with every text that cells share.
fn book(disk: &Disk, file: &File, text: &mut Text) -> Result<(), Stop> {
    let stream = disk.stream(file)?;
    let read = |at, into: &mut [u8]| stream.read(disk.source, at, into);
    let mut window = Window::new(1 << 14, &read);
    let window = &mut window;
    let mut page = &charset::WESTERN;
    // Before Excel 97, with one byte to a letter.
    let mut old = false;
    let mut at = 0;
    loop {
        let head = window.at(at, 4)?;
        if head.len() < 4 {
            return Ok(());
        }
        let (kind, len) = (short(head, 0), usize::from(short(head, 2)));
        let mut record = Record {
            at: at + 4,
            left: len,
        };
        at += 4 + len as u64;
        let data = window.at(record.at, len.min(1 << 13))?;
        let data = &data[..data.len().min(len)];
        // Where a text starts, and how long its length is.
        let string = match kind {
            // Locked with a password.
            0x2f => return Err(Stop::Unreadable),
            0x809 if data.len() >= 2 => {
                old = short(data, 0) < 0x600;
                continue;
            }
            0x42 if data.len() >= 2 => {
                page = charset::numbered(short(data, 0).into()).unwrap_or(page);
                continue;
            }
            // Numbers: whole, several of them packed, and one a formula
            // comes to.
            0x203 | 6 => {
                if let Some(value) = data.get(6..14).and_then(|v| v.first_chunk())
                    && (kind != 6 || value[6..] != [0xff, 0xff])
                {
                    number(f64::from_le_bytes(*value), text)?;
                }
                continue;
            }
            0x27e | 0xbd => {
                let cells = data.get(4..).unwrap_or_default().chunks_exact(6);
                for cell in cells {
                    let packed = long(cell, 2);
                    let value = if packed & 2 != 0 {
                        f64::from(packed as i32 >> 2)
                    } else {
                        f64::from_bits(u64::from(packed & !3) << 32)
                    };
                    let part = if packed & 1 != 0 { 100. } else { 1. };
                    number(value / part, text)?;
                }
                continue;
            }
            // Shared texts.
            0xfc => {
                record.skip(window, 4)?;
                for _ in 0..record.number(window, 4)? {
                    let letters = record.number(window, 2)?;
                    let flags = record.byte(window)?;
                    let looks = if flags & 8 != 0 {
                        record.number(window, 2)? * 4
                    } else {
                        0
                    };
                    let sounds = if flags & 4 != 0 {
                        record.number(window, 4)?
                    } else {
                        0
                    };
                    record.string(window, letters, flags & 1 != 0, page, text)?;
                    record.skip(window, looks)?;
                    record.skip(window, sounds)?;
                }
                continue;
            }
            // Text boxes and comments: in the record that follows.
            0x1b6 if !old && data.len() >= 12 => {
                let letters = short(data, 10).into();
                record.at = at;
                record.left = 0;
                record.string(window, letters, false, page, text)?;
                continue;
            }
            // Texts in cells, or what a formula comes to, page headers and
            // footers, comments of old, names of sheets, and in charts.
            0x204 | 0xd6 => (6, 2),
            0x207 | 0x14 | 0x15 => (0, 2),
            0x1c if old => (4, 2),
            0x85 => (6, 1),
            0x100d => (2, 1),
            _ => continue,
        };
        let (start, size) = string;
        if len > start {
            record.skip(window, start)?;
            let letters = record.number(window, size)?;
            let wide = !old && record.byte(window)? & 1 != 0;
            record.string(window, letters, wide, page, text)?;
        }
    }
}

// A number as it is kept, however the cell shows it.
fn number(value: f64, text: &mut Text) -> Result<(), Stop> {
    let _ = writeln!(text.line, "{value}");
    (text.out)(&text.line)?;
    text.line.clear();
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::documents::{Format, Stop, tests::read};

    // A file that holds these streams, the short ones among the small.
    fn file(streams: &[(&str, &[u8])]) -> Vec<u8> {
        const END: u32 = 0xffff_fffe;
        let chain = |next: &mut Vec<u32>, count: usize| {
            let first = next.len() as u32;
            next.extend((1..count as u32).map(|i| first + i).chain([END]));
            first
        };
        let (mut next, mut small_next) = (vec![0xffff_fffd], vec![]);
        let (mut body, mut small) = (vec![], vec![]);
        let mut entries = vec![];
        for (i, (name, data)) in streams.iter().enumerate() {
            let first = if data.len() < 4096 {
                small.extend_from_slice(data);
                small.resize(small.len().next_multiple_of(64), 0);
                chain(&mut small_next, data.len().div_ceil(64))
            } else {
                body.extend_from_slice(data);
                body.resize(body.len().next_multiple_of(512), 0);
                chain(&mut next, data.len().div_ceil(512))
            };
            // Each beside the one before.
            let right = if i + 1 < streams.len() {
                i as u32 + 2
            } else {
                !0
            };
            entries.push((*name, 2, right, !0, first, data.len()));
        }
        let mut add = |data: &[u8]| {
            body.extend_from_slice(data);
            body.resize(body.len().next_multiple_of(512), 0);
            chain(&mut next, data.len().div_ceil(512).max(1))
        };
        let small_first = add(&small);
        entries.insert(0, ("Root Entry", 5, !0, 1, small_first, small.len()));
        let list: Vec<u8> = small_next.iter().flat_map(|n| n.to_le_bytes()).collect();
        let small_list = add(&list);
        let mut names = vec![];
        for (name, kind, right, child, first, len) in entries {
            let mut entry = [0; 128];
            for (to, unit) in entry.chunks_exact_mut(2).zip(name.encode_utf16()) {
                to.copy_from_slice(&unit.to_le_bytes());
            }
            entry[66] = kind;
            for (at, value) in [
                (68, !0),
                (72, right),
                (76, child),
                (116, first),
                (120, len as u32),
            ] {
                entry[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
            names.extend_from_slice(&entry);
        }
        let names = add(&names);
        assert!(next.len() <= 128);
        let mut head = vec![0; 512];
        head[..8].copy_from_slice(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1");
        head[30] = 9;
        for (at, value) in [
            (44, 1),
            (48, names),
            (56, 4096),
            (60, small_list),
            (68, END),
        ] {
            head[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        next.resize(128, !0);
        let next: Vec<u8> = next.iter().flat_map(|n| n.to_le_bytes()).collect();
        [head, next, body].concat()
    }

    fn wide(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn text(streams: &[(&str, &[u8])]) -> String {
        read(Format::Ole, &file(streams)).1
    }

    #[test]
    fn word_text_is_its_pieces_in_order() {
        let mut body = vec![0; 0x400];
        body[2] = 0xc1;
        body[11] = 2;
        body[0x1a2] = 3;
        // Two pieces with one byte to a letter, and one with two that comes
        // last in the file and is read between them.
        let (one, two, three) = (b"One bud".as_slice(), wide("get \u{41f}\r"), {
            b"\x13 LINK \x13x\x14y\x15\x14shown\x15 \x93q\x94\x1e\x02\x07".as_slice()
        });
        let mut places = vec![];
        for (data, short) in [(one, true), (three, true), (&two[..], false)] {
            let at = body.len() as u32;
            let place = if short { (at * 2) | (1 << 30) } else { at };
            places.push([&[0; 2], &place.to_le_bytes()[..], &[0; 2]].concat());
            body.extend_from_slice(data);
        }
        places.swap(1, 2);
        let bounds = [0, 7, 13, 13 + three.len() as u32];
        let bounds: Vec<u8> = bounds.iter().flat_map(|b| b.to_le_bytes()).collect();
        let list = [bounds, places.concat()].concat();
        let list = [&[9, 9, 9, 1, 2, 0, 7, 7, 2, 40, 0, 0, 0], &list[..]].concat();
        body[0x1a6] = list.len() as u8 - 3;
        for size in [body.len(), 5000] {
            body.resize(size, 0);
            assert_eq!(
                text(&[("1Table", &list), ("WordDocument", &body)]),
                "One budget \u{41f}\nshown \u{201c}q\u{201d}-\n\n"
            );
        }
        // Locked with a password.
        body[11] = 3;
        let locked = file(&[("1Table", &list), ("WordDocument", &body)]);
        assert_eq!(
            read(Format::Ole, &locked),
            (Err(Stop::Unreadable), String::new())
        );
    }

    #[test]
    fn excel_texts_go_on_in_other_records() {
        let record = |kind: u16, data: &[u8]| {
            let len = data.len() as u16;
            [&kind.to_le_bytes(), &len.to_le_bytes()[..], data].concat()
        };
        let packed = |n: i32| [&[0; 6], &(n << 2 | 3).to_le_bytes()[..]].concat();
        let book = [
            record(0x809, &[0, 6, 5, 0]),
            record(0x85, b"\0\0\0\0\0\0\x04\0Plan"),
            // Three shared texts: one that turns wide on the way, one with
            // its looks after it, and one cut between two records.
            record(0xfc, b"\x03\0\0\0\x03\0\0\0\x05\0\0co"),
            record(0x3c, &[&[1][..], &wide("b\u{e4}l")].concat()),
            record(0x3c, b"\x02\0\x08\x01\0hi\xff\xff"),
            record(0x3c, b"\xff\xff\x03\0\0end"),
            record(0x203, &[&[0; 6], &12.5_f64.to_le_bytes()[..]].concat()),
            record(0x27e, &packed(123_456)),
            record(6, b"\0\0\0\0\0\0\0\0\0\0\0\0\xff\xff"),
            record(0x207, b"\x02\0\0=x"),
            record(0x1b6, b"\0\0\0\0\0\0\0\0\0\0\x04\0\0\0\0\0\0\0"),
            record(0x3c, b"\0note"),
        ]
        .concat();
        let shown = "Plan\ncob\u{e4}l\nhi\nend\n12.5\n1234.56\n=x\nnote\n";
        assert_eq!(text(&[("Workbook", &book)]), shown);
        // Before 97.
        let old = [
            record(0x809, &[0, 5, 5, 0]),
            record(0x42, &1251_u16.to_le_bytes()),
            record(0x204, b"\0\0\0\0\0\0\x03\0\xcf\xf0\xe8"),
        ]
        .concat();
        assert_eq!(text(&[("Book", &old)]), "\u{41f}\u{440}\u{438}\n");
        let locked = [record(0x2f, &[0; 6]), book].concat();
        assert_eq!(text(&[("Workbook", &locked)]), "");
    }

    #[test]
    fn slides_and_mail_are_read_without_what_is_not_shown() {
        let record = |version: u16, kind: u16, data: &[u8]| {
            let len = data.len() as u32;
            [
                &version.to_le_bytes(),
                &kind.to_le_bytes(),
                &len.to_le_bytes()[..],
                data,
            ]
            .concat()
        };
        let slides = [
            record(15, 1016, &record(0, 4008, b"master")),
            record(
                15,
                1006,
                &[
                    record(0, 4008, b"Road\rmap"),
                    record(0, 4026, &wide("name")),
                ]
                .concat(),
            ),
            // Records in a record of another kind, one cut off.
            record(
                0,
                5003,
                &record(15, 12000, &record(0, 4026, &wide("remark"))),
            ),
            record(0, 5003, &[0, 0, 1, 1, 0, 0, 1, 0]),
            record(0, 4000, &wide("\u{41f}")),
        ]
        .concat();
        assert_eq!(
            text(&[("PowerPoint Document", &slides)]),
            "Road\nmap\nremark\n\u{41f}\n"
        );
        assert_eq!(
            text(&[
                ("__substg1.0_0037001F", &wide("Subject")),
                ("__substg1.0_1000001E", b"caf\xe9"),
                ("__substg1.0_001A001F", &wide("IPM.Note")),
            ]),
            "Subject\ncaf\u{e9}\n"
        );
        // Some other program's, as it is.
        assert!(text(&[("Other", b"text of it")]).contains("text of it"));
    }

    // Every record ends where the file does, whatever length it claims.
    #[test]
    fn records_cut_off_are_passed_over() {
        for kind in 0..=0x1200_u16 {
            for left in 0..3 {
                let record = [&kind.to_le_bytes()[..], &[14, 0], &[9; 2][..left]].concat();
                text(&[("Workbook", &record)]);
            }
        }
    }

    #[test]
    fn sectors_that_go_round_end() {
        let whole = file(&[("Workbook", &[0; 5000])]);
        // The first sector of the stream follows itself, then all do.
        for from in [1, 0] {
            let mut odd = whole.clone();
            for i in from..if from == 1 { 2 } else { 128_u32 } {
                let at = 512 + i as usize * 4;
                odd[at..at + 4].copy_from_slice(&i.to_le_bytes());
            }
            let _ = read(Format::Ole, &odd);
        }
        for cut in [0, 100, 512, 600, 1024, whole.len() - 512] {
            let _ = read(Format::Ole, &whole[..cut]);
        }
    }
}
