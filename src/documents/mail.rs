//! Mail saved as a file, and web pages saved as one, which are packed the
//! same way: headers, and parts of text or of anything else between marks.
use super::{
    Out, Source, Stop,
    charset::{self, Page},
    window::Window,
    xml::{Kind, Xml},
};
use memchr::{memchr, memmem};

// As much of a header as is looked at, and marks remembered. A line is no
// longer than 1000 bytes in mail; one that is, is read in parts.
const HEADER: usize = 1 << 14;
const MARKS: usize = 64;
const LINE: usize = 1 << 10;
// The headers that a person looks at.
const SHOWN: [&str; 5] = ["From", "To", "Cc", "Subject", "Date"];

#[derive(Clone, Copy, Default, PartialEq)]
enum Coding {
    #[default]
    Plain,
    Quoted,
    Base64,
}

// What the headers of a part say it is.
#[derive(Default)]
struct Part {
    // Its kind in small letters. Nothing said means plain text.
    kind: Vec<u8>,
    coding: Coding,
    page: Option<&'static Page>,
    // Lines that end with a space go on in the next.
    flowed: bool,
}

enum Place {
    Headers,
    Text(Box<Body>),
    // In a picture or the like, or between parts.
    Passed,
}

/// What a mail says. Where it is `shown` to someone, that is of the headers
/// only those that matter, with their names. A search looks at all of them.
pub fn text(source: &Source, shown: bool, out: Out) -> Result<(), Stop> {
    let read = |at, into: &mut [u8]| source.read(at, into);
    let mut window = Window::new(1 << 14, &read);
    let mut marks: Vec<Vec<u8>> = vec![];
    let mut part = Part::default();
    let mut place = Place::Headers;
    let mut header: Vec<u8> = vec![];
    // At the start of a line.
    let mut start = true;
    let mut at = 0;
    loop {
        let data = window.at(at, LINE)?;
        if data.is_empty() {
            break;
        }
        let end = memchr(b'\n', data);
        let line = &data[..end.map_or(data.len(), |e| e + 1)];
        at += line.len() as u64;
        let first = std::mem::replace(&mut start, end.is_some());
        if first && let Some(name) = line.strip_prefix(b"--") {
            let name = name.trim_ascii_end();
            let last = name.strip_suffix(b"--").unwrap_or(name);
            if marks.iter().any(|m| m == name || m == last) {
                if let Place::Text(body) = place {
                    body.end(out)?;
                }
                let more = marks.iter().any(|m| m == name);
                place = if more { Place::Headers } else { Place::Passed };
                part = Part::default();
                header.clear();
                continue;
            }
        }
        match &mut place {
            Place::Passed => {}
            Place::Text(body) => body.push(line, out)?,
            Place::Headers => {
                // A header goes on in lines that start with a space.
                if !first || (matches!(line[0], b' ' | b'\t') && !header.is_empty()) {
                    let room = HEADER.saturating_sub(header.len()).min(line.len());
                    header.extend_from_slice(&line[..room]);
                    continue;
                }
                read_header(&header, &mut part, &mut marks, shown, out)?;
                header.clear();
                if !line.trim_ascii().is_empty() {
                    header.extend_from_slice(line);
                    continue;
                }
                let kind = &part.kind[..];
                place = if kind == b"message/rfc822" {
                    // Another mail in this one, with headers of its own.
                    part = Part::default();
                    Place::Headers
                } else if kind.is_empty() || kind.starts_with(b"text/") {
                    match kind {
                        b"text/css" | b"text/javascript" => Place::Passed,
                        _ => Place::Text(Box::new(Body::new(&part))),
                    }
                } else {
                    Place::Passed
                };
            }
        }
    }
    match place {
        Place::Text(body) => body.end(out),
        Place::Headers => read_header(&header, &mut part, &mut marks, shown, out),
        Place::Passed => Ok(()),
    }
}

fn read_header(
    header: &[u8],
    part: &mut Part,
    marks: &mut Vec<Vec<u8>>,
    shown: bool,
    out: Out,
) -> Result<(), Stop> {
    let Some(colon) = memchr(b':', header) else {
        return Ok(());
    };
    let value = header[colon + 1..].trim_ascii();
    let mut line = vec![];
    let says = match &header[..colon].to_ascii_lowercase()[..] {
        b"content-type" => {
            let kind = value.split(|&b| b == b';').next().unwrap_or_default();
            part.kind = kind.trim_ascii().to_ascii_lowercase();
            part.page = setting(value, b"charset").and_then(charset::named);
            part.flowed =
                setting(value, b"format").is_some_and(|f| f.eq_ignore_ascii_case(b"flowed"));
            if let Some(mark) = setting(value, b"boundary")
                && marks.len() < MARKS
                && !mark.is_empty()
            {
                marks.push(mark.to_vec());
            }
            return Ok(());
        }
        b"content-transfer-encoding" => {
            part.coding = match &value.to_ascii_lowercase()[..] {
                b"quoted-printable" => Coding::Quoted,
                b"base64" => Coding::Base64,
                _ => Coding::Plain,
            };
            return Ok(());
        }
        // What an attachment is called.
        b"content-disposition" => {
            // Or as filename*=utf-8''caf%C3%A9.txt
            if let Some(name) = setting(value, b"filename*") {
                let mut parts = name.splitn(3, |&b| b == b'\'');
                let page = parts.next().and_then(charset::named);
                let mut name = parts.nth(1).unwrap_or_default().to_vec();
                swap(&mut name, b'%', b'=');
                let mut bytes = vec![];
                quoted(&mut vec![], &name, &mut bytes);
                charset::decode(page, &bytes, &mut line);
            }
            setting(value, b"filename").unwrap_or_default()
        }
        name if shown => {
            let of = |n: &&&str| n.as_bytes().eq_ignore_ascii_case(name);
            let Some(name) = SHOWN.iter().find(of) else {
                return Ok(());
            };
            line.extend_from_slice(name.as_bytes());
            line.extend_from_slice(b": ");
            value
        }
        // Of the others, what they say.
        _ => value,
    };
    words(says, &mut line);
    line.push(b'\n');
    out(&line)
}

fn swap(text: &mut [u8], from: u8, to: u8) {
    for byte in text.iter_mut().filter(|b| **b == from) {
        *byte = to;
    }
}

// The value of `name` in `a/b; name=value; other="one more"`.
fn setting<'a>(value: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let mut rest = value;
    loop {
        rest = &rest[memchr(b';', rest)? + 1..];
        let after = rest.trim_ascii_start();
        if let Some((start, value)) = after.split_at_checked(name.len())
            && start.eq_ignore_ascii_case(name)
            && let Some(value) = value.trim_ascii_start().strip_prefix(b"=")
        {
            let value = value.trim_ascii_start();
            return Some(match value.strip_prefix(b"\"") {
                Some(quoted) => &quoted[..memchr(b'"', quoted).unwrap_or(quoted.len())],
                None => {
                    let end = value.iter().position(|&b| b == b';' || b <= b' ');
                    &value[..end.unwrap_or(value.len())]
                }
            });
        }
    }
}

// A header, with words such as =?utf-8?Q?caf=C3=A9?= as they are meant.
fn words(mut text: &[u8], line: &mut Vec<u8>) {
    let mut after = false;
    while let Some(start) = memmem::find(text, b"=?") {
        let (before, rest) = text.split_at(start);
        let mut parts = rest[2..].splitn(4, |&b| b == b'?');
        let (set, coding, word, left) = (parts.next(), parts.next(), parts.next(), parts.next());
        let found = left.and_then(|left| {
            let bytes = match coding? {
                b"q" | b"Q" => {
                    let mut word = word?.to_vec();
                    swap(&mut word, b'_', b' ');
                    let mut bytes = vec![];
                    quoted(&mut vec![], &word, &mut bytes);
                    bytes
                }
                b"b" | b"B" => {
                    let mut bytes = vec![];
                    base64(&mut (0, 0), word?, &mut bytes);
                    bytes
                }
                _ => return None,
            };
            Some((bytes, left.strip_prefix(b"=")?))
        });
        // The space between two such words is not part of either.
        if !after || found.is_none() || !before.trim_ascii().is_empty() {
            unfold(before, line);
        }
        after = found.is_some();
        text = match found {
            Some((bytes, left)) => {
                // A language may follow, after a star.
                let set = set.and_then(|s| s.split(|&b| b == b'*').next());
                charset::decode(set.and_then(charset::named), &bytes, line);
                left
            }
            None => {
                line.extend_from_slice(b"=?");
                &rest[2..]
            }
        };
    }
    unfold(text, line);
}

// A header without the ends of the lines it is spread over.
fn unfold(text: &[u8], line: &mut Vec<u8>) {
    line.extend(text.iter().filter(|b| !matches!(b, b'\r' | b'\n')));
}

// Text that comes four letters for three bytes. `held` is the bits not put
// out yet, and how many.
fn base64(held: &mut (u32, u32), data: &[u8], into: &mut Vec<u8>) {
    for &byte in data {
        let six = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        held.0 = held.0 << 6 | u32::from(six);
        held.1 += 6;
        if held.1 >= 8 {
            held.1 -= 8;
            into.push((held.0 >> held.1) as u8);
        }
    }
}

// Text with =E9 for what is not ASCII, and = at the end of a line that goes
// on. `held` is as much of such a sign as was read.
fn quoted(held: &mut Vec<u8>, data: &[u8], into: &mut Vec<u8>) {
    for &byte in data {
        match (held.len(), byte) {
            (0, b'=') => held.push(byte),
            (0, _) => into.push(byte),
            // Spaces may have been put at the end of the line since.
            (_, b'\n') if held[1..].iter().all(|b| b" \t\r".contains(b)) => held.clear(),
            (1..16, b'\r' | b' ' | b'\t') => held.push(byte),
            (1, _) if byte.is_ascii_hexdigit() => held.push(byte),
            (2, _) if held[1].is_ascii_hexdigit() && byte.is_ascii_hexdigit() => {
                let digit = |b: u8| char::from(b).to_digit(16).unwrap_or(0) as u8;
                into.push(digit(held[1]) << 4 | digit(byte));
                held.clear();
            }
            // Not one after all, and as it is.
            _ => {
                into.append(held);
                into.push(byte);
            }
        }
    }
}

// A part of text on its way out.
struct Body {
    coding: Coding,
    bits: (u32, u32),
    sign: Vec<u8>,
    page: Option<&'static Page>,
    flowed: bool,
    // The last byte given out was a space.
    space: bool,
    xml: Option<Xml>,
    bytes: Vec<u8>,
    line: Vec<u8>,
}

impl Body {
    fn new(part: &Part) -> Self {
        Self {
            coding: part.coding,
            bits: (0, 0),
            sign: vec![],
            page: part.page,
            flowed: part.flowed,
            space: false,
            xml: (part.kind == b"text/html").then(|| Xml::new(Kind::Html)),
            bytes: vec![],
            line: vec![],
        }
    }

    fn push(&mut self, data: &[u8], out: Out) -> Result<(), Stop> {
        self.bytes.clear();
        match self.coding {
            Coding::Plain => self.bytes.extend_from_slice(data),
            Coding::Quoted => quoted(&mut self.sign, data, &mut self.bytes),
            Coding::Base64 => base64(&mut self.bits, data, &mut self.bytes),
        }
        if self.xml.is_none() {
            let space = &mut self.space;
            let flowed = self.flowed;
            self.bytes.retain(|&byte| {
                let kept = byte != b'\r' && !(byte == b'\n' && *space && flowed);
                *space = byte == b' ' || (byte == b'\r' && *space);
                kept
            });
        }
        self.line.clear();
        charset::decode(self.page, &self.bytes, &mut self.line);
        match &mut self.xml {
            Some(xml) => xml.push(&self.line, out),
            None => out(&self.line),
        }
    }

    fn end(self, out: Out) -> Result<(), Stop> {
        match self.xml {
            Some(xml) => xml.end(out),
            None => out(b"\n"),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::documents::{Format, tests::read};

    fn text(mail: &str) -> String {
        read(Format::Mail, mail.replace('\n', "\r\n").as_bytes()).1
    }

    #[test]
    fn mail_is_read_as_it_is_shown() {
        let mail = "From: =?iso-8859-1?Q?J=FCrgen_K?= <j@example.com>\n\
             Message-ID: <id-5>\n\
             Subject: =?utf-8?B?0J/RgNC4?=\n =?UTF-8?q?=D0=B2=D0=B5=D1=82?= to =? all\n\
             Content-Type: multipart/mixed;\n\tboundary=\"a b\"\n\npassed\n--a b\n\
             Content-Type: multipart/alternative; boundary=inner\n\n--inner\n\
             Content-Type: text/plain; charset=\"windows-1252\"; format=flowed\n\
             Content-Transfer-Encoding: quoted-printable\n\n\
             caf=E9 and a long li=\nne that =\n\ngoes on \nhere = 5=\n--inner\n\
             Content-Type: TEXT/HTML; charset=utf-8\nContent-Transfer-Encoding: base64\n\n\
             PHA+UiZhbXA7RCA8Yj5i\ndWQ8L2I+Z2V0PC9wPg==\n--inner--\nbetween\n--a b\n\
             Content-Type: image/png; name=x.png\n\
             Content-Disposition: attachment;\n filename*=utf-8''h%C3%B6lz.png\n\nhidden\n--a b\n\
             Content-Type: message/rfc822\n\nSubject: inside\n\n--not a mark\n--a b--\nhidden\n";
        assert_eq!(
            text(mail),
            "J\u{fc}rgen K <j@example.com>\n<id-5>\n\u{41f}\u{440}\u{438}\u{432}\u{435}\u{442} to =? all\n\
             caf\u{e9} and a long line that goes on here = 5\nR&D budget\nh\u{f6}lz.png\n\
             inside\n--not a mark\n\n"
        );
    }

    #[test]
    fn odd_mail_is_read_to_its_end() {
        assert_eq!(text("no header\n\nbody"), "body\n");
        assert_eq!(text("Subject: only"), "only\n");
        // Lines longer than any piece, a header among them.
        let long = "word ".repeat(10_000);
        assert_eq!(
            text(&format!("To: {long}\n\n{long}end")).len(),
            16_384 - 5 + 50_005
        );
        for odd in [
            "",
            "\n",
            ":\n\n",
            "Content-Type: multipart/x; boundary=\n\n--\n",
            "Content-Type: multipart/x; boundary=\"\n\n--",
            "Subject: =?=?=?a?b?c?=?==?x?q?=?=\n\n",
            "Content-Transfer-Encoding: quoted-printable\n\n=4",
        ] {
            text(odd);
        }
    }
}
