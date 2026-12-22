//! The text of XML and HTML, read a piece at a time. Only enough is known of
//! either to tell what a reader sees: nothing is checked, no entity is ever
//! looked up or unfolded, and no nesting is followed.
use super::{Out, Source, Stop, charset, flow::Flow, window::Window};
use memchr::{memchr, memchr2};

/// What the text is in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Word, Excel and PowerPoint: in elements made for it.
    Office,
    /// OpenDocument: in paragraphs and headings.
    Open,
    /// Everywhere but scripts and styles.
    Html,
}

// As much of a tag as is looked at: its name and first attributes.
const TAG: usize = 256;

enum Place {
    Text,
    // After &.
    Entity,
    // In a tag, inside this quote if not 0.
    Tag(u8),
    // After <! or <?, and how many [ are open.
    Markup(u32),
    Comment,
    // CDATA, after this many ].
    Data(usize),
}

/// The text of a web page saved as a file.
pub fn html(source: &Source, out: Out) -> Result<(), Stop> {
    let read = |at, into: &mut [u8]| source.read(at, into);
    let mut window = Window::new(1 << 14, &read);
    let start = window.at(0, 1024)?;
    let start = start[..start.len().min(1024)].to_ascii_lowercase();
    let page = memchr::memmem::find(&start, b"charset=").and_then(|at| {
        let name = start[at + 8..].trim_ascii_start();
        let name = name.strip_prefix(b"\"").unwrap_or(name);
        let ends = |b: &u8| matches!(b, b'"' | b'\'' | b' ' | b'/' | b'>' | b';');
        charset::named(&name[..name.iter().position(ends)?])
    });
    let mut xml = Xml::new(Kind::Html);
    let mut line = vec![];
    let mut at = 0;
    loop {
        let data = window.at(at, 1)?;
        if data.is_empty() {
            return xml.end(out);
        }
        line.clear();
        charset::decode(page, data, &mut line);
        xml.push(&line, out)?;
        at += data.len() as u64;
    }
}

pub struct Xml {
    kind: Kind,
    place: Place,
    // The start of the tag, entity or markup being read.
    head: Vec<u8>,
    // The last two bytes of it.
    tail: [u8; 2],
    // An element passed over with all it holds, and how many of its name are
    // open.
    skip: Vec<u8>,
    skipped: u32,
    // Whether text now is text of the document, or how many paragraphs are
    // open, one inside another.
    within: u32,
    // This cell holds the number of a shared text, not a value. In
    // OpenDocument, tables are sheets.
    shared: bool,
    flow: Flow,
    line: Vec<u8>,
}

impl Xml {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            place: Place::Text,
            head: vec![],
            tail: [0; 2],
            skip: vec![],
            skipped: 0,
            within: u32::from(kind == Kind::Html),
            shared: false,
            flow: Flow::default(),
            line: vec![],
        }
    }

    pub fn push(&mut self, mut data: &[u8], out: Out) -> Result<(), Stop> {
        while let Some(&first) = data.first() {
            match self.place {
                Place::Text => {
                    let shown = self.within > 0 && self.skip.is_empty();
                    let next = if shown {
                        memchr2(b'<', b'&', data)
                    } else {
                        memchr(b'<', data)
                    };
                    let (text, rest) = data.split_at(next.unwrap_or(data.len()));
                    if shown {
                        self.show(text, out)?;
                    }
                    if let Some(&mark) = rest.first() {
                        self.head.clear();
                        self.place = match mark {
                            b'<' => Place::Tag(0),
                            _ => Place::Entity,
                        };
                    }
                    data = rest.get(1..).unwrap_or_default();
                }
                Place::Entity => {
                    // Not an entity after all, and shown as it is.
                    let long = self.head.len() > 10;
                    if first == b';' && !long {
                        data = &data[1..];
                        self.place = Place::Text;
                        self.entity(out)?;
                    } else if long || !(first.is_ascii_alphanumeric() || first == b'#') {
                        self.place = Place::Text;
                        self.show(b"&", out)?;
                        let head = std::mem::take(&mut self.head);
                        self.show(&head, out)?;
                        self.head = head;
                    } else {
                        self.head.push(first);
                        data = &data[1..];
                    }
                }
                Place::Tag(mut quote) => {
                    if self.head.is_empty() {
                        // In a script, < is a sign like any other.
                        let script = matches!(&self.skip[..], b"script" | b"style");
                        if matches!(first, b'!' | b'?') && !script {
                            self.place = Place::Markup(0);
                            continue;
                        }
                        if first != b'/'
                            && (script || !(first.is_ascii_alphabetic() || first == b'_'))
                        {
                            self.place = Place::Text;
                            if self.within > 0 && self.skip.is_empty() {
                                self.show(b"<", out)?;
                            }
                            continue;
                        }
                    }
                    let end = tag_end(data, &mut quote);
                    let (tag, rest) = data.split_at(end.unwrap_or(data.len()));
                    data = rest.get(1..).unwrap_or_default();
                    if end.is_some() && self.head.is_empty() {
                        self.place = Place::Text;
                        self.element(tag, tag.ends_with(b"/"), out)?;
                        continue;
                    }
                    // Cut off by the end of this piece, or the rest of such.
                    let room = TAG.saturating_sub(self.head.len()).min(tag.len());
                    self.head.extend_from_slice(&tag[..room]);
                    if let Some(&last) = tag.last() {
                        self.tail[1] = last;
                    }
                    if end.is_some() {
                        self.place = Place::Text;
                        let head = std::mem::take(&mut self.head);
                        self.element(&head, self.tail[1] == b'/', out)?;
                    } else {
                        self.place = Place::Tag(quote);
                    }
                }
                Place::Markup(open) => {
                    data = &data[1..];
                    if self.head.len() < 8 {
                        self.head.push(first);
                    }
                    let whole = self.head[0] == b'?' && self.kind != Kind::Html;
                    self.place = match first {
                        _ if self.head == b"!--" => {
                            self.tail = [0; 2];
                            Place::Comment
                        }
                        _ if self.head == b"![CDATA[" => Place::Data(0),
                        b'[' => Place::Markup(open.saturating_add(1)),
                        b']' => Place::Markup(open.saturating_sub(1)),
                        b'>' if open == 0 && (!whole || self.tail[1] == b'?') => Place::Text,
                        _ => Place::Markup(open),
                    };
                    self.tail[1] = first;
                }
                Place::Comment => {
                    data = &data[1..];
                    if first == b'>' && self.tail == *b"--" {
                        self.place = Place::Text;
                    }
                    self.tail = [self.tail[1], first];
                }
                Place::Data(closing) => {
                    let shown = self.within > 0 && self.skip.is_empty();
                    if first == b']' && closing < 2 {
                        self.place = Place::Data(closing + 1);
                        data = &data[1..];
                        continue;
                    }
                    if first == b'>' && closing == 2 {
                        self.place = Place::Text;
                        data = &data[1..];
                        continue;
                    }
                    if first == b']' {
                        // Three in a row: the first of them is text.
                        if shown {
                            self.show(b"]", out)?;
                        }
                        data = &data[1..];
                        continue;
                    }
                    let n = memchr(b']', data).unwrap_or(data.len());
                    if shown {
                        self.show(&b"]]"[..closing], out)?;
                        self.show(&data[..n], out)?;
                    }
                    data = &data[n..];
                    self.place = Place::Data(0);
                }
            }
        }
        Ok(())
    }

    /// The end of the document, or of one part of it.
    pub fn end(mut self, out: Out) -> Result<(), Stop> {
        self.flow.end(out)
    }

    // Text of the document.
    fn show(&mut self, text: &[u8], out: Out) -> Result<(), Stop> {
        if text.is_empty() {
            return Ok(());
        }
        // Outside Office, line ends and runs of spaces are one space.
        if self.kind == Kind::Office {
            return self.flow.give(text, out);
        }
        let mut line = std::mem::take(&mut self.line);
        line.clear();
        for &byte in text {
            let space = matches!(byte, b' ' | b'\n' | b'\r' | b'\t');
            if !space {
                line.push(byte);
            } else if !self.flow.spaced {
                line.push(b' ');
            }
            self.flow.spaced = space;
        }
        let result = self.flow.give(&line, out);
        self.line = line;
        result
    }

    fn entity(&mut self, out: Out) -> Result<(), Stop> {
        // From U+00A0 on. HTML has more, seldom written this way.
        const NAMES: &str = " nbsp iexcl cent pound curren yen brvbar sect uml copy ordf laquo not \
            shy reg macr deg plusmn sup2 sup3 acute micro para middot cedil sup1 ordm raquo \
            frac14 frac12 frac34 iquest Agrave Aacute Acirc Atilde Auml Aring AElig Ccedil \
            Egrave Eacute Ecirc Euml Igrave Iacute Icirc Iuml ETH Ntilde Ograve Oacute Ocirc \
            Otilde Ouml times Oslash Ugrave Uacute Ucirc Uuml Yacute THORN szlig agrave aacute \
            acirc atilde auml aring aelig ccedil egrave eacute ecirc euml igrave iacute icirc \
            iuml eth ntilde ograve oacute ocirc otilde ouml divide oslash ugrave uacute ucirc \
            uuml yacute thorn yuml ";
        let name = std::str::from_utf8(&self.head).unwrap_or_default();
        let code = if let Some(number) = name.strip_prefix('#') {
            match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => number.parse(),
            }
            .unwrap_or(0xfffd)
        } else {
            match name {
                "amp" => 0x26,
                "lt" => 0x3c,
                "gt" => 0x3e,
                "quot" => 0x22,
                "apos" => 0x27,
                "ndash" => 0x2013,
                "mdash" => 0x2014,
                "lsquo" => 0x2018,
                "rsquo" => 0x2019,
                "ldquo" => 0x201c,
                "rdquo" => 0x201d,
                "hellip" => 0x2026,
                "euro" => 0x20ac,
                _ => {
                    let at = memchr::memmem::find(NAMES.as_bytes(), format!(" {name} ").as_bytes());
                    let count = |at| NAMES[..at].bytes().filter(|b| *b == b' ').count() as u32;
                    at.map_or(0xfffd, |at| 0xa0 + count(at))
                }
            }
        };
        let letter = char::from_u32(code).unwrap_or('\u{fffd}');
        self.show(letter.encode_utf8(&mut [0; 4]).as_bytes(), out)
    }

    // A tag, or as much of its start as was kept. `alone` if it is <this/>.
    fn element(&mut self, head: &[u8], alone: bool, out: Out) -> Result<(), Stop> {
        let closing = head.starts_with(b"/");
        let full = &head[usize::from(closing)..];
        let ends = |b: &u8| matches!(b, b' ' | b'\n' | b'\r' | b'\t' | b'/');
        let full = &full[..full.iter().position(ends).unwrap_or(full.len())];
        // Whatever stands before a colon is up to who wrote the file.
        let name = &full[full.iter().position(|&b| b == b':').map_or(0, |i| i + 1)..];
        let mut lower = [0; 16];
        let mut name = name;
        if self.kind == Kind::Html {
            let Some(room) = lower.get_mut(..name.len()) else {
                return Ok(());
            };
            room.copy_from_slice(name);
            room.make_ascii_lowercase();
            name = room;
        }
        if !self.skip.is_empty() {
            if name == self.skip && !alone {
                if !closing {
                    self.skipped = self.skipped.saturating_add(1);
                } else if self.skipped > 0 {
                    self.skipped -= 1;
                } else {
                    self.skip.clear();
                }
            }
            return Ok(());
        }
        let opening = !closing && !alone;
        let skip = match self.kind {
            // How a word is said, set above it, what was moved elsewhere, and
            // the same text box again for old programs.
            Kind::Office => matches!(name, b"rt" | b"rPh" | b"moveFrom" | b"Fallback"),
            // And what a layout of slides asks to be clicked.
            Kind::Open => {
                matches!(name, b"ruby-text" | b"note-citation" | b"tracked-changes")
                    || name == b"frame" && attribute(head, b"layer") == Some(b"backgroundobjects")
            }
            Kind::Html => matches!(name, b"rt" | b"rp" | b"script" | b"style" | b"title"),
        };
        if opening && skip {
            self.skip.extend_from_slice(name);
            self.skipped = 0;
            return Ok(());
        }
        match (self.kind, name) {
            (Kind::Office, b"t" | b"v" | b"text") => {
                self.within = u32::from(opening && !(name == b"v" && self.shared));
                if closing && name != b"t" {
                    self.flow.pause(out)?;
                }
            }
            // The name of a sheet, which is kept nowhere else.
            (Kind::Office, b"sheet") if !closing => {
                let within = std::mem::replace(&mut self.within, 1);
                self.push(attribute(head, b"name").unwrap_or_default(), out)?;
                (self.place, self.within) = (Place::Text, within);
                self.flow.pause(out)?;
            }
            (
                Kind::Office,
                b"oddHeader" | b"oddFooter" | b"evenHeader" | b"evenFooter" | b"firstHeader"
                | b"firstFooter",
            ) => {
                self.within = u32::from(opening);
                self.flow.pause(out)?;
            }
            (Kind::Office, b"c") if !closing => {
                self.shared = attribute(head, b"t") == Some(b"s");
            }
            (Kind::Office, b"p" | b"c" | b"si") if closing => self.flow.pause(out)?,
            (Kind::Office, b"tab" | b"ptab" | b"br" | b"cr") if !closing => {
                self.flow.pause(out)?;
            }
            (Kind::Office, b"noBreakHyphen") if !closing => self.flow.give(b"-", out)?,
            (Kind::Office, b"txbxContent")
            | (Kind::Open, b"note" | b"annotation" | b"text-box") => {
                // One on a slide or a page of its own hangs on no paragraph.
                let hangs = self.kind == Kind::Office || self.within > 0;
                if closing || opening {
                    self.flow.aside(opening, hangs, out)?;
                }
            }
            // The name of a sheet, which a table in a text has too.
            (Kind::Open, b"spreadsheet") => self.shared = opening,
            (Kind::Open, b"table") if !closing && self.shared => {
                let within = std::mem::replace(&mut self.within, 1);
                self.push(attribute(head, b"name").unwrap_or_default(), out)?;
                (self.place, self.within) = (Place::Text, within);
                self.flow.pause(out)?;
            }
            (Kind::Open, b"p" | b"h") if !alone => {
                self.flow.pause(out)?;
                self.within = if closing {
                    self.within.saturating_sub(1)
                } else {
                    self.within.saturating_add(1)
                };
            }
            // The value, however the cell shows it.
            (Kind::Open, b"table-cell") if !closing => {
                if let Some(value) = attribute(head, b"value") {
                    self.flow.give(value, out)?;
                    self.flow.pause(out)?;
                }
            }
            (Kind::Open, b"tab" | b"line-break") if !closing => self.flow.pause(out)?,
            (Kind::Open, b"s") if !closing => {
                let times =
                    attribute(head, b"c").and_then(|c| std::str::from_utf8(c).ok()?.parse().ok());
                for _ in 0..times.unwrap_or(1).min(16) {
                    self.flow.give(b" ", out)?;
                }
            }
            (
                Kind::Html,
                b"address" | b"article" | b"aside" | b"blockquote" | b"body" | b"br" | b"caption"
                | b"center" | b"dd" | b"div" | b"dl" | b"dt" | b"figcaption" | b"figure"
                | b"footer" | b"form" | b"h1" | b"h2" | b"h3" | b"h4" | b"h5" | b"h6" | b"header"
                | b"hr" | b"li" | b"main" | b"nav" | b"ol" | b"option" | b"p" | b"pre" | b"section"
                | b"table" | b"tbody" | b"td" | b"tfoot" | b"th" | b"thead" | b"tr" | b"ul",
            ) => self.flow.pause(out)?,
            _ => {}
        }
        Ok(())
    }
}

// Where the tag that `data` goes on with ends. A > in quotes does not end it:
// `quote` is the one open, 0 if none, before `data` and after it.
fn tag_end(data: &[u8], quote: &mut u8) -> Option<usize> {
    // Nearly always the first > does, after as many quotes as close, which
    // the processor counts many at a time.
    if *quote == 0
        && let Some(end) = memchr(b'>', data)
    {
        let (odd, other) = data[..end].iter().fold((false, false), |(odd, other), &b| {
            (odd ^ (b == b'"'), other | (b == b'\''))
        });
        if !odd && !other {
            return Some(end);
        }
    }
    data.iter().position(|&b| {
        if *quote != 0 {
            if b == *quote {
                *quote = 0;
            }
        } else if matches!(b, b'"' | b'\'') {
            *quote = b;
        }
        b == b'>' && *quote == 0
    })
}

// The value of the attribute `name`, whatever stands before its colon, in
// the start of a tag.
fn attribute<'a>(head: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let mut rest = head;
    while let Some(at) = rest.iter().position(|&b| b == b'=') {
        let (before, after) = (&rest[..at], &rest[at + 1..]);
        let (&quote, value) = after.split_first()?;
        let end = value.iter().position(|&b| b == quote)?;
        if before
            .strip_suffix(name)
            .is_some_and(|b| matches!(b.last(), Some(b' ' | b':' | b'\n')))
        {
            return Some(&value[..end]);
        }
        rest = &value[end + 1..];
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    // The text of `data`, the same however it is cut.
    fn text(kind: Kind, data: &str) -> String {
        let read = |cut| {
            let mut all = vec![];
            let mut out = |piece: &[u8]| {
                all.extend_from_slice(piece);
                Ok(())
            };
            let mut xml = Xml::new(kind);
            for piece in data.as_bytes().chunks(cut) {
                xml.push(piece, &mut out).unwrap();
            }
            xml.end(&mut out).unwrap();
            String::from_utf8_lossy(&all).into_owned()
        };
        let whole = read(data.len().max(1));
        for cut in [1, 2, 3, 5, 16] {
            assert_eq!(read(cut), whole, "{data} by {cut}");
        }
        whole
    }

    #[test]
    fn office_text_reads_on_across_runs_and_stops_at_paragraphs() {
        let word = |body: &str| text(Kind::Office, body);
        assert_eq!(
            word(
                "<w:p><w:pPr><w:tabs><w:tab w:val=\"left\"/></w:tabs></w:pPr>\n \
                 <w:r><w:t>bud</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t xml:space=\"preserve\">get \
                 </w:t></w:r><w:r><w:t>R&amp;D &#x3c;1&#62;</w:t><w:tab/><w:t>x</w:t></w:r></w:p>\
                 <w:p><w:r><w:t/><w:instrText>PAGE</w:instrText><w:t>non</w:t><w:noBreakHyphen/>\
                 <w:t>stop</w:t></w:r></w:p>"
            ),
            "budget R&D <1>\nx\nnon-stop\n"
        );
        // Moved text is where it went, and readings over a word are not in it.
        assert_eq!(
            word(
                "<w:p><w:moveFrom><w:r><w:t>gone</w:t></w:r></w:moveFrom><w:ruby><w:rt><w:r><w:t>r\
                 </w:t></w:r></w:rt><w:rubyBase><w:r><w:t>base</w:t></w:r></w:rubyBase></w:ruby>\
                 <w:t>s</w:t></w:p>"
            ),
            "bases\n"
        );
        // A text box hangs on the middle of a word.
        assert_eq!(
            word(
                "<w:p><w:t>wo</w:t><mc:AlternateContent><mc:Choice><w:txbxContent><w:p><w:t>in \
                 it</w:t></w:p></w:txbxContent></mc:Choice><mc:Fallback><w:t>again</w:t>\
                 </mc:Fallback></mc:AlternateContent><w:t>rd</w:t></w:p><w:p><w:t>next</w:t></w:p>"
            ),
            "word\nin it\nnext\n"
        );
    }

    #[test]
    fn a_long_text_box_costs_no_more_memory() {
        let long = "<w:p><w:t>0123456789abcdef</w:t></w:p>".repeat(3000);
        let whole = text(
            Kind::Office,
            &format!("<w:p><w:t>a</w:t><w:txbxContent>{long}</w:txbxContent><w:t>b</w:t></w:p>"),
        );
        assert_eq!(whole.matches("0123456789abcdef\n").count(), 3000);
        assert!(whole.starts_with("a\n0") && whole.ends_with("f\nb\n"));
    }

    #[test]
    fn cells_are_apart_and_shared_texts_are_not_numbers() {
        assert_eq!(
            text(
                Kind::Office,
                "<row><c r=\"A1\" s=\"4\" t=\"s\"><v>12</v></c><c r=\"B1\"><v>34.5</v></c><c \
                 t='s'><v>7</v></c><c t=\"str\"><f>A1</f><v>say</v></c><c t=\"inlineStr\"><is>\
                 <r><t>in</t></r><r><t>line</t></r></is></c></row><si><t>one</t><rPh><t>wan</t></rPh>\
                 </si><si><t>two</t></si><sheets><sheet name=\"R&amp;D &lt;1\" sheetId=\"1\"/><sheet \
                 name='x&amp;'/></sheets><oddHeader>&amp;CTop</oddHeader>"
            ),
            "34.5\nsay\ninline\none\ntwo\nR&D <1\nx&\n&CTop\n"
        );
    }

    #[test]
    fn opendocument_text_is_its_paragraphs() {
        assert_eq!(
            text(
                Kind::Open,
                "<office:meta>no</office:meta><text:tracked-changes><text:p>deleted</text:p>\
                 </text:tracked-changes><text:h>Top</text:h>\n  <text:p>one\n    <text:span>t</text:span>\
                 wo<text:s text:c=\"2\"/>gap<text:note><text:note-citation>1</text:note-citation>\
                 <text:note-body><text:p>under</text:p></text:note-body></text:note> end</text:p>\
                 <table:table-cell office:value-type=\"float\" office:value=\"1234.5\"><text:p>1,234.50\
                 </text:p></table:table-cell><draw:text-box><text:p>slide</text:p></draw:text-box>"
            ),
            "Top\none two  gap end\nunder\n1234.5\n1,234.50\nslide\n"
        );
        // Sheets have names that show, and tables in a text do not. What a
        // layout says is on no slide.
        assert_eq!(
            text(
                Kind::Open,
                "<table:table table:name=\"No\"/><office:spreadsheet><table:table \
                 table:name=\"Plan &amp; cost\"><text:p>x</text:p></table:table>\
                 </office:spreadsheet><draw:frame draw:layer=\"backgroundobjects\"><text:p>Click\
                 </text:p></draw:frame><draw:frame draw:layer=\"layout\"><text:p>y</text:p>\
                 </draw:frame>"
            ),
            "Plan & cost\nx\ny\n"
        );
    }

    #[test]
    fn html_text_is_what_is_shown() {
        assert_eq!(
            text(
                Kind::Html,
                "<!DOCTYPE html PUBLIC \"-//W3C//DTD\" \"x\"><html><head><title>T</title><style>p > a \
                 {}</style><script>if (a<b && '</b>') x(\"it's\")</script></head><BODY><P>A \
                 line\n wrapped</P><!-- it's <p>hidden --><div>caf&eacute;&nbsp;1 < 2 &amp; AT&T; \
                 <b>bo</b>ld &yuml;&nbs;</div><td>l</td><td>r<br/>s</td>"
            ),
            "A line wrapped\ncafé\u{a0}1 < 2 & AT\u{fffd} bold \u{ff}\u{fffd}\nl\nr\ns\n"
        );
    }

    #[test]
    fn odd_markup_is_passed_over() {
        let office = |data: &str| text(Kind::Office, data);
        assert_eq!(
            office("<?xml version='1.0'?><!--<t>no</t>--><t><![CDATA[a<b]]]]><![CDATA[>c]]></t>"),
            "a<b]]>c\n"
        );
        assert_eq!(office("<x a=\"<t>no</t>\" b='>'><t>yes</t>"), "yes\n");
        // Entities a file names itself are not unfolded.
        assert_eq!(
            office("<!DOCTYPE x [<!ENTITY e SYSTEM \"file:///etc/passwd\">]><t>&e;</t>"),
            "\u{fffd}\n"
        );
        for odd in [
            "<",
            "<t",
            "<t a=\"",
            "</",
            "<!--",
            "<![CDATA[x",
            "<!DOCTYPE [",
            "<t>&",
            "<t>&#;",
            "<t>&#x110000;",
            "<t>&#99999999999;",
            "<>",
            "< a>",
            "<t/",
            "<?x",
            "<é>é</é>",
        ] {
            for kind in [Kind::Office, Kind::Open, Kind::Html] {
                text(kind, odd);
            }
        }
        // However deep, nothing is kept for it.
        text(Kind::Open, &"<text:p>".repeat(100_000));
    }
}
