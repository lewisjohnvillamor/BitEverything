//! PDF. Objects are read where they stand in the file as they are needed and
//! streams a piece at a time, so memory does not grow with the file: at most
//! `PLACES` for finding objects and pages, `KEPT` each for fonts and for
//! unpacked objects, and `LARGEST` for each of the few being read.
mod crypt;
mod filter;
mod font;
mod page;
mod syntax;

use super::{Out, Scratch, Source, Stop, inflate::Inflate};
use crypt::{Cipher, Lock};
use filter::{Ascii, Method, Packed};
use font::Font;
use memchr::memmem;
use std::{collections::HashSet, rc::Rc};
use syntax::{Token, get, items, name, reference, settle, token, unescape, value, whole};

// Most objects in a file, at eight bytes each. A file of 64 MiB has room for
// no more that are worth having.
const PLACES: usize = 1 << 20;
const KEPT: usize = 4 << 20;
// Most bytes of one object, but for the data of streams.
const LARGEST: usize = 1 << 20;

// Known by this number in `Doc::fonts`: no font at all.
const NONE: u32 = u32::MAX - 1;

const DAMAGED: Stop = Stop::Unreadable;

pub fn text(source: &Source, scratch: &mut Scratch, out: Out) -> Result<(), Stop> {
    let mut doc = Doc {
        source,
        inflate: Inflate::default(),
        piece: vec![],
        places: vec![],
        trailer: vec![],
        loose: vec![],
        lock: None,
        rebuilt: false,
        deep: 0,
        packs: vec![],
        fonts: vec![],
    };
    if soft(doc.open())?.is_none() || !doc.pages(&mut scratch.inflate, out)? {
        doc.rebuild()?;
        doc.pages(&mut scratch.inflate, out)?;
    }
    Ok(())
}

// What is damaged is passed over, and only a search that has ended ends it.
fn soft<T>(result: Result<T, Stop>) -> Result<Option<T>, Stop> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Stop::Unreadable) => Ok(None),
        Err(stop) => Err(stop),
    }
}

struct Object {
    number: u32,
    generation: u32,
    value: Vec<u8>,
    // Where its data starts, if it is a stream.
    data: Option<u64>,
}

// Where objects are: their number, and their place in the file or, with this
// bit, the number of the stream they are packed in.
type Place = (u32, u32);
const PACKED: u32 = 1 << 31;

// An unpacked stream of objects, and the number and place of each in it. In
// order, for a file can ask for them, or for one that is not there, without
// end.
struct Pack {
    data: Vec<u8>,
    places: Vec<Place>,
}

impl Pack {
    fn size(&self) -> usize {
        self.data.len() + self.places.len() * 8
    }
}

pub struct Doc<'a> {
    source: &'a Source<'a>,
    // For what is needed in the middle of a page.
    inflate: Inflate,
    piece: Vec<u8>,
    places: Vec<Place>,
    trailer: Vec<u8>,
    // Pages found without the list of them.
    loose: Vec<u32>,
    lock: Option<Lock>,
    rebuilt: bool,
    // Objects being read to read another.
    deep: usize,
    // Unpacked streams of objects, and fonts, the newest last.
    packs: Vec<(u32, Rc<Pack>)>,
    fonts: Vec<(u32, Rc<Font>)>,
}

impl Doc<'_> {
    // Find the way in the file as it says itself.
    fn open(&mut self) -> Result<(), Stop> {
        let from = self.source.len.saturating_sub(2048);
        self.piece.resize(2048, 0);
        let n = self.source.read(from, &mut self.piece)?;
        let last = memmem::rfind(&self.piece[..n], b"startxref").ok_or(DAMAGED)?;
        let mut next = match token(&self.piece[..n], &mut (last + 9)) {
            Some(Token::Word(word)) => whole(word),
            _ => None,
        };
        // Each part leads to the one before it, and the newest counts.
        for _ in 0..256 {
            let Some(at) = next else {
                break;
            };
            let part = self.part(at.into())?;
            if let Some(more) = get(&part, b"XRefStm").and_then(whole) {
                self.part(more.into())?;
            }
            next = get(&part, b"Prev").and_then(whole);
            if self.trailer.is_empty() {
                self.trailer = part;
            }
        }
        settle(&mut self.places);
        self.unlock()
    }

    fn place(&mut self, number: u32, at: u32) {
        if self.places.len() < PLACES {
            self.places.push((number, at));
        }
    }

    // A part of the list of places, as a table or a stream. Returns the
    // dictionary with it.
    fn part(&mut self, at: u64) -> Result<Vec<u8>, Stop> {
        if let Some(object) = soft(self.parse(at, None))? {
            let widths = get(&object.value, b"W").ok_or(DAMAGED)?;
            let widths: Vec<usize> = items(widths)
                .filter_map(|w| Some(whole(w)? as usize))
                .collect();
            let [kind, place, last] = widths[..] else {
                return Err(DAMAGED);
            };
            let len = kind.saturating_add(place).saturating_add(last);
            if len == 0 || len > 32 {
                return Err(DAMAGED);
            }
            let runs = get(&object.value, b"Index").unwrap_or(b"[0 4294967295]");
            let runs: Vec<u32> = items(runs).filter_map(whole).collect();
            let mut numbers = runs
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|[from, n]| *from..from.saturating_add(*n));
            let mut row = Vec::with_capacity(len);
            let packed = self.packed(&object)?;
            let mut inflate = std::mem::take(&mut self.inflate);
            let result = packed.unfold(self.source, &mut inflate, &mut |bytes| {
                for &byte in bytes {
                    row.push(byte);
                    if row.len() < len {
                        continue;
                    }
                    let number = numbers.next().ok_or(DAMAGED)?;
                    let field = |from: usize, len: usize| {
                        row[from..from + len]
                            .iter()
                            .fold(0, |n, b| n << 8 | u32::from(*b))
                    };
                    match if kind == 0 { 1 } else { field(0, kind) } {
                        1 => self.place(number, field(kind, place) & !PACKED),
                        2 => self.place(number, field(kind, place) | PACKED),
                        _ => {}
                    }
                    row.clear();
                }
                Ok(())
            });
            self.inflate = inflate;
            soft(result)?;
            return Ok(object.value);
        }
        let mut at = at
            + self.grow(at, |data| {
                let mut at = 0;
                (token(data, &mut at)? == Token::Word(b"xref")).then_some(at as u64)
            })?;
        loop {
            // The first number, how many there are, and a row of twenty bytes
            // for each.
            let run = self.grow(at, |data| {
                let mut at = 0;
                let Token::Word(first) = token(data, &mut at)? else {
                    return None;
                };
                if first == b"trailer" {
                    return Some((at as u64, None));
                }
                let Token::Word(count) = token(data, &mut at)? else {
                    return None;
                };
                at += data[at..].iter().position(|b| b.is_ascii_alphanumeric())?;
                Some((at as u64, Some((whole(first)?, whole(count)?))))
            })?;
            at += run.0;
            let Some((first, count)) = run.1 else {
                return self.grow(at, |data| Some(value(data, &mut 0)?.to_vec()));
            };
            let mut numbers = first..first.saturating_add(count);
            while !numbers.is_empty() {
                let mut rows = [0; 20 * 256];
                let n = self.source.read(at, &mut rows)?;
                self.source.spend(n)?;
                if n < 20 {
                    return Err(DAMAGED);
                }
                for (row, number) in rows[..n].as_chunks::<20>().0.iter().zip(&mut numbers) {
                    at += 20;
                    match row[17] {
                        b'n' => self.place(number, whole(&row[..10]).ok_or(DAMAGED)? & !PACKED),
                        b'f' => {}
                        _ => return Err(DAMAGED),
                    }
                }
            }
        }
    }

    // What `read` makes of the file from `at` on, given more until it has
    // enough.
    fn grow<T>(&mut self, at: u64, read: impl Fn(&[u8]) -> Option<T>) -> Result<T, Stop> {
        let mut size = 2048;
        loop {
            self.piece.resize(size, 0);
            let n = self.source.read(at, &mut self.piece)?;
            // Nearly all are found at once.
            if size > 2048 {
                self.source.spend(n)?;
            }
            if let Some(found) = read(&self.piece[..n]) {
                return Ok(found);
            }
            if n < size || size >= LARGEST {
                return Err(DAMAGED);
            }
            size *= 8;
        }
    }

    // The object at `at`, which has to be `number` if that is known.
    fn parse(&mut self, at: u64, number: Option<u32>) -> Result<Object, Stop> {
        let parsed = self.grow(at, |data| {
            let mut from = 0;
            let mut next = || match token(data, &mut from) {
                Some(Token::Word(word)) => Some(word),
                _ => None,
            };
            let (Some(own), Some(generation), Some(b"obj")) = (next(), next(), next()) else {
                // Not one at all, however much is read.
                return (data.len() > 64).then_some(None);
            };
            let value = value(data, &mut from)?;
            let start = match token(data, &mut from) {
                Some(Token::Word(b"stream")) => {
                    let end = data.get(from..from + 2)?;
                    let end = usize::from(end[0] == b'\r') + usize::from(end.contains(&b'\n'));
                    Some(at + (from + end) as u64)
                }
                _ => None,
            };
            Some(Some(Object {
                number: whole(own)?,
                generation: whole(generation)?,
                value: value.to_vec(),
                data: start,
            }))
        })?;
        parsed
            .filter(|object| number.is_none_or(|n| n == object.number))
            .ok_or(DAMAGED)
    }

    #[inline(never)]
    fn object(&mut self, number: u32) -> Result<Object, Stop> {
        // An object that needs itself to be read ends here.
        if self.deep > 8 {
            return Err(DAMAGED);
        }
        self.deep += 1;
        let result = self.find(number);
        self.deep -= 1;
        result
    }

    fn find(&mut self, number: u32) -> Result<Object, Stop> {
        loop {
            let at = self.places.binary_search_by_key(&number, |p| p.0);
            let at = self.places[at.map_err(|_| DAMAGED)?].1;
            if at & PACKED != 0 {
                let value = self.unpack(at ^ PACKED, number)?;
                return Ok(Object {
                    number,
                    generation: 0,
                    value,
                    data: None,
                });
            }
            match soft(self.parse(at.into(), Some(number)))? {
                Some(object) => return Ok(object),
                // Not where it should be: look for them all.
                None if !self.rebuilt => self.rebuild()?,
                None => return Err(DAMAGED),
            }
        }
    }

    // Object `number` out of the stream of them that object `pack` is.
    fn unpack(&mut self, pack: u32, number: u32) -> Result<Vec<u8>, Stop> {
        self.source.spend(256)?;
        let pack = self.pack(pack)?;
        let at = pack.places.binary_search_by_key(&number, |p| p.0);
        let at = pack.places[at.map_err(|_| DAMAGED)?].1 as usize;
        let rest = pack.data.get(at..).ok_or(DAMAGED)?;
        let rest = &rest[..rest.len().min(LARGEST)];
        let value = value(rest, &mut 0);
        self.source.spend(value.map_or(rest.len(), <[u8]>::len))?;
        Ok(value.ok_or(DAMAGED)?.to_vec())
    }

    fn pack(&mut self, pack: u32) -> Result<Rc<Pack>, Stop> {
        if let Some((_, data)) = self.packs.iter().find(|p| p.0 == pack) {
            return Ok(data.clone());
        }
        let object = self.object(pack)?;
        let first = get(&object.value, b"First")
            .and_then(whole)
            .ok_or(DAMAGED)?;
        let mut data = vec![];
        let mut read = |piece: &[u8]| {
            if data.len() + piece.len() > KEPT {
                return Err(DAMAGED);
            }
            data.extend_from_slice(piece);
            Ok(())
        };
        soft(self.unfold_object(&object, &mut read))?;
        // So that a value at the very end is seen to end.
        data.extend_from_slice(b" . . ");
        data.shrink_to_fit();
        let mut places: Vec<_> = packed_in(&data, first).take(KEPT / 16).collect();
        settle(&mut places);
        let unpacked = Rc::new(Pack { data, places });
        self.packs.push((pack, unpacked.clone()));
        while self.packs.len() > 1 && self.packs.iter().map(|p| p.1.size()).sum::<usize>() > KEPT {
            self.packs.remove(0);
        }
        Ok(unpacked)
    }

    // The value itself, or the one it refers to. Nothing if there is none.
    fn resolve(&mut self, value: &[u8]) -> Result<Vec<u8>, Stop> {
        match reference(value) {
            Some(number) => Ok(soft(self.object(number))?.map_or(vec![], |o| o.value)),
            None => Ok(value.to_vec()),
        }
    }

    // What a dictionary has under `key`.
    #[inline(never)]
    fn look(&mut self, dict: &[u8], key: &[u8]) -> Result<Vec<u8>, Stop> {
        self.resolve(get(dict, key).unwrap_or_default())
    }

    // How the data of a stream is packed.
    fn packed(&mut self, object: &Object) -> Result<Packed, Stop> {
        let at = object.data.ok_or(DAMAGED)?;
        let dict = &object.value[..];
        let filters = self.look(dict, b"Filter")?;
        let settings = self.look(dict, b"DecodeParms")?;
        // One of each, or a list.
        let mut settings_of = items(&settings);
        let mut packed = Packed {
            at,
            end: self.source.len,
            cipher: Cipher::None,
            ascii: Ascii::No,
            method: Method::Stored,
            rows: None,
        };
        if let Some(lock) = &self.lock
            && get(dict, b"Type") != Some(b"/XRef")
        {
            packed.cipher = lock.cipher(object.number, object.generation);
        }
        let one = Some(&filters[..]).filter(|f| f.starts_with(b"/"));
        let list = one.into_iter().chain(items(&filters));
        for (i, filter) in list.enumerate() {
            let settings = if settings.starts_with(b"[") {
                let one = settings_of.next().unwrap_or_default();
                self.resolve(one)?
            } else if i == 0 {
                settings.clone()
            } else {
                vec![]
            };
            let setting = |key: &[u8], or| get(&settings, key).and_then(whole).unwrap_or(or);
            // A text form comes first, and is packed in one way at most.
            let stored = matches!(packed.method, Method::Stored);
            match name(filter).unwrap_or_default() {
                b"FlateDecode" | b"Fl" if stored => packed.method = Method::Flate,
                b"LZWDecode" | b"LZW" if stored => {
                    packed.method = Method::Lzw(setting(b"EarlyChange", 1) != 0);
                }
                b"ASCIIHexDecode" | b"AHx" if i == 0 => packed.ascii = Ascii::Hex,
                b"ASCII85Decode" | b"A85" if i == 0 => packed.ascii = Ascii::Base85,
                b"Crypt" => packed.cipher = Cipher::None,
                _ => return Err(DAMAGED),
            }
            if setting(b"Predictor", 1) >= 10 {
                let pixel = setting(b"Colors", 1).min(32) * setting(b"BitsPerComponent", 8).min(16);
                let row = u64::from(pixel) * u64::from(setting(b"Columns", 1));
                let row = row.div_ceil(8) as usize;
                if row == 0 || row > LARGEST {
                    return Err(DAMAGED);
                }
                packed.rows = Some((row, pixel.div_ceil(8) as usize));
            }
        }
        // Packed data says itself where it ends, and the length given is
        // wrong in many files.
        if matches!((&packed.ascii, &packed.method), (Ascii::No, Method::Stored)) {
            let len = whole(&self.look(dict, b"Length")?).ok_or(DAMAGED)?;
            packed.end = packed.end.min(at + u64::from(len));
        }
        Ok(packed)
    }

    fn unfold_object(&mut self, object: &Object, out: Out) -> Result<(), Stop> {
        let packed = self.packed(object)?;
        packed.unfold(self.source, &mut self.inflate, out)
    }

    fn unfold(&mut self, number: u32, out: Out) -> Result<(), Stop> {
        let object = self.object(number)?;
        self.unfold_object(&object, out)
    }

    // The font that `value` is or refers to.
    fn font(&mut self, value: &[u8]) -> Result<Rc<Font>, Stop> {
        // Any that are missing are the same one.
        let missing = if value.is_empty() { NONE } else { u32::MAX };
        let number = reference(value).unwrap_or(missing);
        if let Some((_, font)) = self
            .fonts
            .iter()
            .find(|f| f.0 == number && number != u32::MAX)
        {
            return Ok(font.clone());
        }
        self.source.spend(1 << 11)?;
        // Fonts that are not in use make room.
        let size = |fonts: &[(u32, Rc<Font>)]| fonts.iter().map(|f| f.1.size()).sum::<usize>();
        if size(&self.fonts) > KEPT || self.fonts.len() > 256 {
            self.fonts.retain(|f| Rc::strong_count(&f.1) > 1);
            if size(&self.fonts) > KEPT || self.fonts.len() > 256 {
                return Ok(Rc::default());
            }
        }
        let dict = self.resolve(value)?;
        let font = Rc::new(soft(Font::load(self, &dict))?.unwrap_or_default());
        self.fonts.push((number, font.clone()));
        Ok(font)
    }

    // Take the encryption off, if there is any.
    fn unlock(&mut self) -> Result<(), Stop> {
        let trailer = std::mem::take(&mut self.trailer);
        let dict = self.look(&trailer, b"Encrypt")?;
        let id = self.look(&trailer, b"ID")?;
        self.trailer = trailer;
        if !dict.is_empty() {
            let mut first = vec![];
            if let Some(id) = items(&id).next().and_then(|id| token(id, &mut 0)) {
                unescape(id, &mut first);
            }
            self.lock = Some(Lock::open(&dict, &first)?);
        }
        Ok(())
    }

    // Find objects by reading the whole file, where the list of them is
    // damaged or missing.
    fn rebuild(&mut self) -> Result<(), Stop> {
        if std::mem::replace(&mut self.rebuilt, true) {
            return Err(DAMAGED);
        }
        self.places.clear();
        self.packs.clear();
        self.lock = None;
        const SIZE: usize = 1 << 16;
        // An object starts at most this much before its `obj`, and what it is
        // is said this soon after.
        const BEFORE: usize = 32;
        const AFTER: usize = 1024;
        let mut piece = vec![0; SIZE];
        let (mut packs, mut root, mut trailer) = (vec![], None, None);
        let mut from = 0;
        loop {
            let n = self.source.read(from, &mut piece)?;
            self.source.spend(n)?;
            let data = &piece[..n];
            let end = if n < SIZE { n } else { n - AFTER };
            let ours = |at: &usize| (from == 0 || *at >= BEFORE) && *at < end;
            for at in memmem::find_iter(data, b"trailer").filter(ours) {
                trailer = Some(from + at as u64 + 7);
            }
            for at in memmem::find_iter(data, b"obj").filter(ours) {
                let mut words = data[at.saturating_sub(BEFORE)..at]
                    .rsplit(|b| !b.is_ascii_digit())
                    .filter(|w| !w.is_empty());
                let (Some(_), Some(number), true) =
                    (words.next(), words.next(), at > 0 && data[at - 1] != b'd')
                else {
                    continue;
                };
                let start = number.as_ptr() as usize - data.as_ptr() as usize;
                let Some(number) = whole(number) else {
                    continue;
                };
                self.place(number, (from as usize + start) as u32);
                let head = &data[at..n.min(at + AFTER)];
                let head = &head[..memmem::find(head, b"endobj").unwrap_or(head.len())];
                let head = &head[..memmem::find(head, b"stream").unwrap_or(head.len())];
                self.source.spend(head.len())?;
                let holds = |what: &[u8]| memmem::find(head, what);
                if holds(b"/ObjStm").is_some() {
                    if packs.len() < PLACES / 16 {
                        packs.push(number);
                    }
                } else if holds(b"/Root").is_some() {
                    trailer = Some(from + at as u64 + 3);
                } else if holds(b"/Catalog").is_some() {
                    root = Some(number);
                } else if holds(b"/Page").is_some_and(|at| head.get(at + 5) != Some(&b's'))
                    && holds(b"/Contents").is_some()
                    && self.loose.len() < PLACES
                {
                    self.loose.push(number);
                }
            }
            if n < SIZE || self.places.len() == PLACES {
                break;
            }
            from += (end - BEFORE) as u64;
        }
        // The last one counts.
        self.places.reverse();
        settle(&mut self.places);
        let read = |data: &[u8]| Some(value(data, &mut 0)?.to_vec());
        self.trailer = match trailer {
            Some(at) => soft(self.grow(at, read))?.unwrap_or_default(),
            None => vec![],
        };
        if get(&self.trailer, b"Root").is_none()
            && let Some(root) = root
        {
            self.trailer = format!("<</Root {root} 0 R>>").into_bytes();
        }
        self.unlock()?;
        let mut done = HashSet::new();
        for number in packs {
            if done.insert(number)
                && let Some(pack) = soft(self.pack(number))?
            {
                for (inside, _) in &pack.places {
                    self.place(*inside, number | PACKED);
                }
            }
        }
        settle(&mut self.places);
        Ok(())
    }

    // The text of all pages. Whether there are any.
    fn pages(&mut self, inflate: &mut Inflate, out: Out) -> Result<bool, Stop> {
        let source = self.source;
        let trailer = std::mem::take(&mut self.trailer);
        let root = self.look(&trailer, b"Root")?;
        self.trailer = trailer;
        // Pages and lists of them, and what they show, the next one last,
        // with the list that has the fonts and forms for them, or 0. Only its
        // number, for each could have a megabyte of them.
        let mut next: Vec<(u32, u32)> = vec![];
        next.extend(get(&root, b"Pages").and_then(reference).map(|n| (n, 0)));
        if next.is_empty() {
            next.extend(std::mem::take(&mut self.loose).into_iter().map(|n| (n, 0)));
        }
        // A bit for each place, as a file can name any number of objects that
        // are not in it.
        let mut done = vec![0_u64; self.places.len() / 64 + 1];
        let (mut any, mut rebuilt) = (false, self.rebuilt);
        while let Some((number, given)) = next.pop() {
            next.truncate(PLACES);
            source.spend(16)?;
            let Ok(at) = self.places.binary_search_by_key(&number, |p| p.0) else {
                continue;
            };
            // One shown on many pages is read once.
            if done[at / 64] >> (at % 64) & 1 != 0 {
                continue;
            }
            done[at / 64] |= 1 << (at % 64);
            let object = soft(self.object(number))?;
            // The places are others now. That happens once.
            if self.rebuilt != rebuilt {
                rebuilt = true;
                done = vec![0; self.places.len() / 64 + 1];
                if let Ok(at) = self.places.binary_search_by_key(&number, |p| p.0) {
                    done[at / 64] |= 1 << (at % 64);
                }
            }
            let Some(object) = object else {
                continue;
            };
            let dict = &object.value[..];
            let own = get(dict, b"Resources");
            let given = if own.is_some() { number } else { given };
            let kids = self.look(dict, b"Kids")?;
            if !kids.is_empty() {
                let from = next.len();
                next.extend(items(&kids).filter_map(reference).map(|n| (n, given)));
                next[from..].reverse();
                continue;
            }
            // What it shows, or a list of the parts of that. They are read one
            // at a time, for each could be large and named many times.
            let (mut part, mut list) = (None, vec![]);
            if object.data.is_none() {
                any = true;
                // What was filled in or noted on the page.
                let notes = self.look(dict, b"Annots")?;
                for note in items(&notes) {
                    let note = self.resolve(note)?;
                    // Where all is encrypted, so are these.
                    if self.lock.is_none() {
                        for key in [&b"Contents"[..], b"V"] {
                            let words = words(&self.look(&note, key)?);
                            if !words.is_empty() {
                                out(b"\n")?;
                                out(words.as_bytes())?;
                            }
                        }
                    }
                    let looks = self.look(&note, b"AP")?;
                    let looks = get(&looks, b"N").and_then(reference);
                    next.extend(looks.map(|n| (n, 0)));
                }
                list = get(dict, b"Contents").unwrap_or_default().to_vec();
                if let Some(content) = reference(&list) {
                    part = soft(self.object(content))?;
                    list = part.as_mut().map_or(vec![], |p| match p.data {
                        Some(_) => vec![],
                        None => std::mem::take(&mut p.value),
                    });
                }
            } else if get(dict, b"Subtype") != Some(b"/Form") {
                continue;
            }
            let own = match own {
                Some(own) => self.resolve(own)?,
                None => {
                    let from = soft(self.object(given))?.map_or(vec![], |o| o.value);
                    self.look(&from, b"Resources")?
                }
            };
            let fonts = self.look(&own, b"Font")?;
            let objects = self.look(&own, b"XObject")?;
            let mut page = page::Page::new(&fonts, &objects);
            if object.data.is_some() {
                part = Some(object);
            }
            let mut numbers = items(&list).filter_map(reference);
            loop {
                if let Some(part) = part
                    && let Some(packed) = soft(self.packed(&part))?
                {
                    let mut read = |piece: &[u8]| page.push(self, piece, out);
                    // What came before any damage counts.
                    soft(packed.unfold(source, inflate, &mut read))?;
                }
                page.push(self, b"\n", out)?;
                let Some(number) = numbers.next() else {
                    break;
                };
                part = soft(self.object(number))?;
            }
            let shown = page.finish(self, out)?;
            next.extend(shown.into_iter().map(|n| (n, given)));
        }
        Ok(any)
    }
}

// The text a string outside of pages is: UTF-16 with its mark, UTF-8 with its
// own, or a letter each byte.
fn words(value: &[u8]) -> String {
    let mut bytes = vec![];
    if let Some(string) = token(value, &mut 0) {
        unescape(string, &mut bytes);
    }
    letters(&bytes)
}

fn letters(bytes: &[u8]) -> String {
    match bytes {
        [0xfe, 0xff, wide @ ..] => {
            let units = wide
                .as_chunks::<2>()
                .0
                .iter()
                .map(|u| u16::from_be_bytes(*u));
            char::decode_utf16(units).filter_map(Result::ok).collect()
        }
        [0xef, 0xbb, 0xbf, text @ ..] => String::from_utf8_lossy(text).into_owned(),
        plain => plain.iter().map(|b| char::from(*b)).collect(),
    }
}

// The number and place of each object in an unpacked stream of them, the
// first of which is at `first`.
fn packed_in(data: &[u8], first: u32) -> impl Iterator<Item = Place> {
    let list = &data[..data.len().min(first as usize)];
    let mut at = 0;
    std::iter::from_fn(move || {
        let mut next = || match token(list, &mut at) {
            Some(Token::Word(word)) => whole(word),
            _ => None,
        };
        Some((next()?, first.saturating_add(next()?)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn read(name: &str, data: &[u8]) -> String {
        read_after(0, name, data)
    }

    // With so much of the work a document may take done already.
    fn read_after(spent: u64, name: &str, data: &[u8]) -> String {
        let path = std::env::temp_dir().join(format!("bit-pdf-{name}-{}", std::process::id()));
        std::fs::File::create(&path)
            .unwrap()
            .write_all(data)
            .unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let mut all = vec![];
        let source = Source::new(&file, data.len() as u64, &|| false);
        source.spent.set(spent);
        let _ = text(&source, &mut Scratch::default(), &mut |piece| {
            all.extend_from_slice(piece);
            Ok(())
        });
        String::from_utf8(all).unwrap()
    }

    fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
        let head = format!("<<{dict}/Length {}>>stream\r\n", data.len());
        [head.as_bytes(), data, b"\nendstream"].concat()
    }

    // As zlib writes what it cannot make smaller.
    fn stored(data: &[u8]) -> Vec<u8> {
        let len = data.len() as u16;
        let ends = [len.to_le_bytes(), (!len).to_le_bytes()].concat();
        [&b"\x78\x01\x01"[..], &ends, data, &[0; 4]].concat()
    }

    // Objects one after another, and where each starts.
    fn objects<'a>(list: impl IntoIterator<Item = (usize, &'a [u8])>) -> (Vec<u8>, [usize; 15]) {
        let (mut file, mut starts) = (b"%PDF-1.7\n".to_vec(), [0; 15]);
        for (number, object) in list {
            starts[number] = file.len();
            file.extend(format!("{number} 0 obj\n").bytes());
            file.extend(object);
            file.extend(b"\nendobj\n");
        }
        (file, starts)
    }

    fn table(list: &[Vec<u8>]) -> Vec<u8> {
        let (mut file, starts) = objects((1..).zip(list.iter().map(|o| &o[..])));
        let at = file.len();
        file.extend(b"xref\n0 10\n0000000000 65535 f \n");
        for start in &starts[1..10] {
            file.extend(format!("{start:010} 00000 n \n").bytes());
        }
        file.extend(format!("trailer\n<</Root 1 0 R>>\nstartxref\n{at}\n%%EOF").bytes());
        file
    }

    // A page that shows `content`, with fonts for one byte, one byte with
    // names of its own, and two bytes, and a form.
    fn page(content: &str) -> Vec<Vec<u8>> {
        let map = b"1 begincodespacerange <0000> <FFFF> endcodespacerange 2 beginbfrange \
            <0001> <0003> <0041> <0010> <0011> [<00660069> <D83DDE00>] endbfrange \
            1 beginbfchar <0020> <05D0> endbfchar";
        vec![
            b"<</Pages 2 0 R>>".to_vec(),
            b"<</Kids[3 0 R]/Resources<</Font 5 0 R/XObject<</X 9 0 R/X1 3 0 R>>>>>>".to_vec(),
            b"<</Type/Page/Contents[4 0 R]/Annots[<</Contents(a \\(note\\))>>]>>".to_vec(),
            stream("", content.as_bytes()),
            b"<</A<</Subtype/Type1/BaseFont/Courier/Encoding/WinAnsiEncoding>>/B 6 0 R/C 7 0 R>>"
                .to_vec(),
            b"<</Subtype/Type1/FirstChar 97/Widths[500 500 500]/Encoding<</Differences[97/fi\
              /eacute/uni0416 1/acute 2/dotlessi/uniFE90/uniFEFB]>>>>"
                .to_vec(),
            b"<</Subtype/Type0/Encoding/Identity-H/ToUnicode 8 0 R/DescendantFonts[<</DW 500\
              /W[1[600 600]3 9 700]>>]>>"
                .to_vec(),
            stream("", map),
            stream("/Subtype/Form", b"BT /A 9 Tf (in the form) Tj ET"),
        ]
    }

    fn shown(content: &str) -> String {
        read("page", &table(&page(content))).trim().to_owned()
    }

    #[test]
    fn letters_stand_as_they_are_seen() {
        for (content, text) in [
            (
                "/A 10 Tf (Quar) Tj [(ter) -20 (ly) -400 (bud) 30 (get)] TJ",
                "Quarterly budget",
            ),
            // Placed apart: a space, and too far to be one text.
            (
                "/A 10 Tf (one) Tj 21 0 Td (two) Tj 90 0 Td (cell) Tj",
                "one two\ncell",
            ),
            // Lines of one text, a word cut in two, and another paragraph.
            (
                "/A 10 Tf 12 TL (a long) Tj (line, exam-) ' (ple well-) ' (Known) ' 0 -40 Td (new) Tj",
                "a long line, example well-Known\nnew",
            ),
            (
                "/A 10 Tf (big) Tj /A 24 Tf 0 -30 Td (small) Tj",
                "big\nsmall",
            ),
            // Turned, the next line is to the right.
            (
                "/A 10 Tf 0 1 -1 0 50 50 Tm (up) Tj 0 -12 Td (more) Tj",
                "up more",
            ),
            ("/B 10 Tf (abc\\1) Tj -500 0 Td", "ﬁe\u{301}Ж´"),
            // An accent drawn before the letter it is on.
            ("/A 10 Tf (caf\\264) Tj -6 0 Td", "caf´"),
            ("/A 10 Tf [(caf\\264) 600 (e)] TJ", "cafe\u{301}"),
            ("/C 10 Tf <000100020003> Tj <00100011> Tj", "ABCfi😀"),
            // Said to be something else: a place to cut a word, and letters
            // that are drawn as signs of their own.
            (
                "/A 10 Tf (docu) Tj /Span<</ActualText<FEFF00AD>>>BDC ( ) Tj EMC (ment) Tj",
                "document",
            ),
            (
                "/A 10 Tf (z) Tj /P<</MCID 1>>BDC /Span<</ActualText<FEFF00E9006C>>>BDC (abc) Tj \
                 9 0 Td (d) Tj EMC (e) Tj EMC (s) Tj",
                "zéles",
            ),
            // Shapes of Arabic letters are the letters.
            ("/B 10 Tf (\\4\\3) Tj", "\u{628}\u{644}\u{627}"),
            // Right to left, and drawn from its end.
            ("/C 10 Tf <00200020> Tj /A 10 Tf (x) Tj", "\u{5d0}\u{5d0}x"),
            (
                "q /A 10 Tf Q BI /W 9 ID (( EI Q /X Do /A 10 Tf (z) Tj",
                "z\nin the form",
            ),
        ] {
            let seen = shown(&format!("BT {content} ET"));
            assert_eq!(seen, format!("a (note)\n{text}"), "{content}");
        }
    }

    #[test]
    fn letters_that_stand_for_many_are_given_up() {
        let map = format!("beginbfchar <41> <{}>", "0061".repeat(250));
        let show = format!("({}) Tj ", "A".repeat(30_000));
        let font = "<</Font<</F<</Subtype/Type1/ToUnicode 5 0 R>>>>>>";
        let (file, _) = objects([
            (1, &b"<</Pages 2 0 R>>"[..]),
            (2, format!("<</Contents 4 0 R/Resources{font}>>").as_bytes()),
            (4, &stream("", format!("/F 1 Tf {}", show).as_bytes())),
            (5, &stream("", map.as_bytes())),
        ]);
        let file = [&file[..], b"trailer<</Root 1 0 R>>"].concat();
        assert_eq!(read("many", &file).len(), 30_000 * 250 + 1);
        let len = read_after(64 << 20, "many", &file).len();
        assert!((1 << 20..4 << 20).contains(&len), "{len}");
    }

    // The newer way: objects packed in a stream, and the list of them in
    // another, its rows written as how they differ.
    fn packed(content: &str) -> Vec<u8> {
        let page = page(content);
        let (mut list, mut inside) = (String::new(), vec![]);
        for number in [1, 2, 3, 5, 6, 7] {
            list += &format!("{number} {} ", inside.len());
            inside.extend(&page[number - 1]);
            inside.push(b' ');
        }
        let pack = stored(&[list.as_bytes(), &inside].concat());
        let head = format!("/Type/ObjStm/N 6/First {}/Filter/FlateDecode", list.len());
        let mut hex: String = content.bytes().map(|b| format!("{b:02x}")).collect();
        hex.push('>');
        let (mut file, starts) = objects([
            (4, &stream("/Filter[/ASCIIHexDecode]", hex.as_bytes())[..]),
            (8, &page[7]),
            (9, &page[8]),
            (10, &stream(&head, &pack)),
        ]);
        let at = file.len();
        let (mut rows, mut before) = (vec![], [0; 4]);
        for (number, start) in starts.iter().enumerate() {
            let [.., high, low] = start.to_be_bytes();
            let row = match number {
                1..=3 | 5..=7 => [2, 0, 10, 0],
                4 | 8..=10 => [1, high, low, 0],
                _ => [0; 4],
            };
            rows.push(2);
            rows.extend((0..4).map(|i| u8::wrapping_sub(row[i], before[i])));
            before = row;
        }
        let head = "/Type/XRef/W[1 2 1]/Size 15/Root 1 0 R/Filter/FlateDecode/DecodeParms\
            <</Predictor 12/Columns 4>>";
        file.extend(b"14 0 obj");
        file.extend(stream(head, &stored(&rows)));
        file.extend(format!("endobj\nstartxref\n{at}\n%%EOF").bytes());
        file
    }

    #[test]
    fn objects_packed_in_streams_are_found() {
        let file = packed("BT /B 9 Tf (abc) Tj ET /X Do");
        let text = "a (note)\nﬁe\u{301}Ж\nin the form";
        assert_eq!(read("packed", &file).trim(), text);
        // And without the list of them.
        let end = memmem::rfind(&file, b"14 0 obj").unwrap();
        let mut file = file[..end].to_vec();
        file.extend(b"trailer<</Root 1 0 R>>");
        assert_eq!(read("lost", &file).trim(), text);
    }

    #[test]
    fn a_damaged_file_is_read_as_far_as_it_goes() {
        let file = table(&page("BT /A 9 Tf (all) Tj 0 -99 Td (there) Tj ET"));
        let whole = "a (note)\nall\nthere";
        assert_eq!(read("whole", &file).trim(), whole);
        // Moved, without its end, and with a table that says nothing true.
        assert_eq!(
            read("moved", &[b"junk\n", &file[..]].concat()).trim(),
            whole
        );
        let end = memmem::rfind(&file, b"xref\n0").unwrap();
        assert_eq!(read("cut", &file[..end]).trim(), whole);
        let mut zero = file.clone();
        for byte in &mut zero[end + 30..file.len() - 60] {
            if byte.is_ascii_digit() {
                *byte = b'7';
            }
        }
        assert_eq!(read("wrong", &zero).trim(), whole);
        for file in [file, packed("BT /B 9 Tf (abc) Tj ET /X Do")] {
            for at in (0..file.len()).step_by(7) {
                read("short", &file[..at]);
                let mut odd = file.clone();
                odd[at] ^= 0x15;
                read("odd", &odd);
            }
        }
    }
}
