//! Fonts: what letter each code in a shown text is, and how wide it is.
use super::{
    super::Stop,
    Doc, soft,
    syntax::{Token, Tokens, get, items, name, number, reference, settle, unescape, whole},
};

// Most codes looked at in one font. Two bytes make no more.
const CODES: usize = 1 << 16;

/// The text of one code: a character, or with this bit where in `texts` more
/// of them are. 0 is none.
const MANY: u32 = 1 << 31;

#[derive(Default)]
pub struct Font {
    /// Codes are two bytes, not one.
    pub wide: bool,
    /// Text goes down the page.
    pub down: bool,
    // They are UTF-16 themselves.
    unicode: bool,
    // The text and width of each code of one byte.
    simple: Vec<(u32, f32)>,
    // The text of codes of two bytes, and the widths of runs of them.
    letters: Vec<(u32, u32)>,
    widths: Vec<(u32, u32, f32)>,
    width: f32,
    // Each with its length before it.
    texts: Vec<u8>,
    /// How wide a unit of width is, and how high its letters are, both for a
    /// size of 1.
    pub scale: f32,
    pub high: f32,
}

impl Font {
    pub fn load(doc: &mut Doc, dict: &[u8]) -> Result<Self, Stop> {
        let mut font = Self {
            scale: 0.001,
            high: 1.0,
            ..Self::default()
        };
        let kind = get(dict, b"Subtype").and_then(name).unwrap_or_default();
        let mut map = Map::default();
        if let Some(at) = get(dict, b"ToUnicode").and_then(reference) {
            let mut tokens = Tokens::default();
            let mut read = |piece: &[u8]| tokens.push(piece, |token| map.take(token, &mut font));
            // What was read before any damage counts.
            soft(doc.unfold(at, &mut read))?;
        }
        // The last one said about a code counts.
        map.letters.reverse();
        settle(&mut map.letters);
        font.letters = map.letters;
        let encoding = doc.look(dict, b"Encoding")?;
        if kind == b"Type0" {
            font.wide = true;
            let encoding = name(&encoding).unwrap_or_default();
            let holds = |part| memchr::memmem::find(encoding, part).is_some();
            font.unicode = holds(b"UCS2") || holds(b"UTF16");
            font.down = encoding.ends_with(b"-V");
            let below = doc.look(dict, b"DescendantFonts")?;
            let below = doc.resolve(items(&below).next().unwrap_or_default())?;
            let width = doc.look(&below, b"DW")?;
            font.width = if width.is_empty() {
                1000.0
            } else {
                number(&width)
            };
            let widths = doc.look(&below, b"W")?;
            font.runs(&widths);
            return Ok(font);
        }
        let base = get(dict, b"BaseFont").and_then(name).unwrap_or_default();
        let descriptor = doc.look(dict, b"FontDescriptor")?;
        let mut codes = [0; 256];
        let named = name(&encoding).or_else(|| name(get(&encoding, b"BaseEncoding")?));
        let own = match get(&descriptor, b"FontFile").and_then(reference) {
            Some(at) if named.is_none() => own_names(doc, at, &mut font, &mut codes)?,
            _ => false,
        };
        // A font of signs, or with its own names for all codes, starts empty.
        if !own && !base.ends_with(b"Symbol") && !base.ends_with(b"Dingbats") {
            for (code, letter) in (0..=255).zip(&mut codes) {
                *letter = letter_of(named, kind, code).into();
            }
        }
        let mut code = 0;
        let differences = doc.look(&encoding, b"Differences")?;
        for item in items(&differences) {
            match name(item) {
                Some(name) => {
                    if let Some(letter) = codes.get_mut(code) {
                        *letter = match font.named(name) {
                            // Letters drawn as pictures often have made up
                            // names, but the codes they had as letters.
                            0 if kind == b"Type3" && name != b".notdef" => {
                                letter_of(None, b"TrueType", code as u8).into()
                            }
                            letter => letter,
                        };
                    }
                    code += 1;
                }
                None => code = whole(item).unwrap_or(0) as usize,
            }
        }
        let missing = get(&descriptor, b"MissingWidth").map_or(0.0, number);
        let widths = doc.look(dict, b"Widths")?;
        // The fonts every reader has may come without widths.
        let known = widths.is_empty();
        let table = if memchr::memmem::find(base, b"Times").is_some() {
            &TIMES
        } else {
            &HELVETICA
        };
        font.simple = (0..256)
            .map(|code: usize| {
                let to = font.letters.binary_search_by_key(&(code as u32), |l| l.0);
                let to = to.map_or(0, |at| font.letters[at].1);
                let letter = if to == 0 { codes[code] } else { to };
                let width = match code.checked_sub(32).and_then(|at| table.get(at)) {
                    _ if !known => missing,
                    _ if base.starts_with(b"Courier") => 600.0,
                    Some(width) => f32::from(*width) * 4.0,
                    None => 500.0,
                };
                (letter, width)
            })
            .collect();
        font.letters = vec![];
        let first = get(dict, b"FirstChar").and_then(whole).unwrap_or(0) as usize;
        for (code, width) in (first..256).zip(items(&widths)) {
            font.simple[code].1 = match reference(width) {
                Some(_) => number(&doc.resolve(width)?),
                None => number(width),
            };
        }
        if kind == b"Type3" {
            let matrix = doc.look(dict, b"FontMatrix")?;
            font.scale = items(&matrix).next().map_or(0.001, number);
            // They come in any size, but most letters are half as wide as high.
            let widths = || font.simple.iter().map(|s| s.1).filter(|w| *w > 0.0);
            font.high = widths().sum::<f32>() / widths().count().max(1) as f32 * 2.0 * font.scale;
        }
        Ok(font)
    }

    /// About how much memory it takes.
    pub fn size(&self) -> usize {
        self.simple.capacity() * 8
            + self.letters.capacity() * 8
            + self.widths.capacity() * 12
            + self.texts.capacity()
    }

    /// The text of `code`, given to `out`, and its width.
    #[inline]
    pub fn letter(&self, code: u32, mut out: impl FnMut(char)) -> f32 {
        let (letter, width) = if self.wide {
            let at = self.letters.binary_search_by_key(&code, |l| l.0);
            let own = if self.unicode { code } else { 0 };
            let letter = at.map_or(own, |at| self.letters[at].1);
            let at = self.widths.partition_point(|w| w.0 <= code);
            let run = at.checked_sub(1).map(|at| self.widths[at]);
            let width = run.filter(|w| code <= w.1).map_or(self.width, |w| w.2);
            (letter, width)
        } else {
            // One that could not be loaded is read as plain text.
            let plain = (code, 500.0);
            self.simple.get(code as usize).copied().unwrap_or(plain)
        };
        if letter & MANY != 0 {
            let at = (letter ^ MANY) as usize;
            let text = &self.texts[at + 1..][..self.texts[at].into()];
            let text = std::str::from_utf8(text).unwrap_or_default();
            as_drawn(text, out);
        } else if letter != 0
            && let Some(letter) = char::from_u32(letter)
        {
            out(letter);
        } else if letter == 0 && width > 0.0 {
            // Often it is the space that a font says nothing of.
            out(' ');
        }
        width
    }

    // Keep a text of any length.
    fn keep(&mut self, text: impl Iterator<Item = char>) -> u32 {
        let mut text = text.filter(|c| !c.is_control() && *c != char::REPLACEMENT_CHARACTER);
        let Some(first) = text.next() else {
            return 0;
        };
        let Some(second) = text.next() else {
            return first.into();
        };
        let at = self.texts.len();
        if at > 4 * CODES {
            return first.into();
        }
        self.texts.push(0);
        for letter in [first, second].into_iter().chain(text) {
            let len = self.texts.len() - at - 1 + letter.len_utf8();
            if len > 255 {
                break;
            }
            let mut bytes = [0; 4];
            self.texts
                .extend_from_slice(letter.encode_utf8(&mut bytes).as_bytes());
            self.texts[at] = len as u8;
        }
        at as u32 | MANY
    }

    // The text of a letter known by its name, or 0.
    fn named(&mut self, name: &[u8]) -> u32 {
        let Ok(name) = std::str::from_utf8(name) else {
            return 0;
        };
        // What follows a dot is only how it looks.
        let name = name.split('.').next().unwrap_or_default();
        if name.contains('_') {
            let parts: Vec<u32> = name.split('_').map(named).collect();
            return self.keep(parts.into_iter().filter_map(char::from_u32));
        }
        if let Some(letter) = name.get(..1)
            && let Some((_, mark)) = MARKS.iter().find(|m| m.0 == &name[1..])
        {
            // Written as a letter and an accent, which is found all the same.
            return self.keep(letter.chars().chain([*mark]));
        }
        named(name)
    }

    // How wide codes of two bytes are: `first [widths]` or `first last width`.
    fn runs(&mut self, widths: &[u8]) {
        let mut list = items(widths);
        while let Some(first) = list.next().and_then(whole)
            && let Some(second) = list.next()
            && self.widths.len() < CODES
        {
            if second.starts_with(b"[") {
                let codes = (first..u32::MAX).zip(items(second)).take(CODES);
                self.widths
                    .extend(codes.map(|(code, w)| (code, code, number(w))));
            } else if let (Some(last), Some(width)) = (whole(second), list.next()) {
                self.widths.push((first, last, number(width)));
            }
        }
        let mut order: Vec<_> = (0..).zip(&self.widths).map(|(i, w)| (w.0, i)).collect();
        settle(&mut order);
        self.widths = order.iter().map(|o| self.widths[o.1 as usize]).collect();
    }
}

/// Whether `letter` is of a script written from right to left.
pub fn leftward(letter: char) -> bool {
    matches!(letter, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefe}')
}

/// Give the letters of `text` to `out` as they stand on the page, from left to
/// right.
pub fn as_drawn(text: &str, out: impl FnMut(char)) {
    if text.chars().next().is_some_and(leftward) {
        text.chars().rev().for_each(out);
    } else {
        text.chars().for_each(out);
    }
}

/// The letter whose shape at the start, in the middle or at the end of a word
/// `shape` is, and whether it is joined to a lam before it. Some fonts for
/// Arabic know only shapes, and nobody types those.
pub fn unshaped(shape: char) -> Option<(char, bool)> {
    // Letters in the order of their shapes, with how many each has.
    #[rustfmt::skip]
    const MORE: [(u16, u8); 30] = [
        (0x671, 2), (0x67b, 4), (0x67e, 4), (0x680, 4), (0x67a, 4), (0x67f, 4), (0x679, 4),
        (0x6a4, 4), (0x6a6, 4), (0x684, 4), (0x683, 4), (0x686, 4), (0x687, 4), (0x68d, 2),
        (0x68c, 2), (0x68e, 2), (0x688, 2), (0x698, 2), (0x691, 2), (0x6a9, 4), (0x6af, 4),
        (0x6b3, 4), (0x6b1, 4), (0x6ba, 2), (0x6bb, 4), (0x6c0, 2), (0x6c1, 4),
        (0x6be, 4), (0x6d2, 2), (0x6d3, 2),
    ];
    #[rustfmt::skip]
    const USUAL: [(u16, u8); 40] = [
        (0x621, 1), (0x622, 2), (0x623, 2), (0x624, 2), (0x625, 2), (0x626, 4), (0x627, 2),
        (0x628, 4), (0x629, 2), (0x62a, 4), (0x62b, 4), (0x62c, 4), (0x62d, 4), (0x62e, 4),
        (0x62f, 2), (0x630, 2), (0x631, 2), (0x632, 2), (0x633, 4), (0x634, 4), (0x635, 4),
        (0x636, 4), (0x637, 4), (0x638, 4), (0x639, 4), (0x63a, 4), (0x641, 4), (0x642, 4),
        (0x643, 4), (0x644, 4), (0x645, 4), (0x646, 4), (0x647, 4), (0x648, 2), (0x649, 2),
        (0x64a, 4),
        // Joined to a lam.
        (0x622, 2), (0x623, 2), (0x625, 2), (0x627, 2),
    ];
    let code = u32::from(shape);
    let (mut at, table) = match code {
        0xfb50..=0xfbb1 => (0xfb50, &MORE[..]),
        0xfbfc..=0xfbff => (0xfbfc, &[(0x6cc, 4)][..]),
        0xfe80..=0xfefc => (0xfe80, &USUAL[..]),
        _ => return None,
    };
    let of = table.iter().find(|(_, shapes)| {
        at += u32::from(*shapes);
        code < at
    })?;
    Some((char::from_u32(of.0.into())?, code >= 0xfef5))
}

// The accents a letter may have, by name, by themselves, and as they follow
// the letter they are on.
const MARKS: [(&str, char); 16] = [
    ("grave", '\u{300}'),
    ("acute", '\u{301}'),
    ("circumflex", '\u{302}'),
    ("tilde", '\u{303}'),
    ("macron", '\u{304}'),
    ("breve", '\u{306}'),
    ("dotaccent", '\u{307}'),
    ("dieresis", '\u{308}'),
    ("hookabove", '\u{309}'),
    ("ring", '\u{30a}'),
    ("hungarumlaut", '\u{30b}'),
    ("caron", '\u{30c}'),
    ("dotbelow", '\u{323}'),
    ("commaaccent", '\u{327}'),
    ("cedilla", '\u{327}'),
    ("ogonek", '\u{328}'),
];

// The letter known by `name`, or 0.
fn named(name: &str) -> u32 {
    if name.len() == 1 {
        return name.bytes().next().unwrap_or(0).into();
    }
    // Russian letters are numbered.
    if let Some(number) = name.strip_prefix("afii").and_then(|n| whole(n.as_bytes())) {
        return match number {
            10017..=10022 => number - 10017 + 0x410,
            10024..=10049 => number - 10024 + 0x416,
            10065..=10070 => number - 10065 + 0x430,
            10072..=10097 => number - 10072 + 0x436,
            10023 => 0x401,
            10071 => 0x451,
            _ => 0,
        };
    }
    let key = format!(" {name} ");
    if let Some(at) = memchr::memmem::find(NAMES.as_bytes(), key.as_bytes()) {
        return NAMES[at + key.len()..].chars().next().map_or(0, u32::from);
    }
    let digits = name.strip_prefix("uni").or(name.strip_prefix('u'));
    let digits = digits.filter(|d| (4..=6).contains(&d.len()));
    digits
        .and_then(|d| u32::from_str_radix(d, 16).ok())
        .unwrap_or(0)
}

// The letter that `code` is in one of the encodings every reader knows.
fn letter_of(encoding: Option<&[u8]>, kind: &[u8], code: u8) -> char {
    let at = usize::from(code.wrapping_sub(0x80));
    let table = match encoding {
        Some(b"MacRomanEncoding") => MAC,
        Some(b"WinAnsiEncoding") => WINDOWS,
        None if kind == b"TrueType" => WINDOWS,
        _ => match code {
            b'\'' => return '’',
            b'`' => return '‘',
            _ => STANDARD,
        },
    };
    match code {
        0..32 => '\0',
        32..0x80 => code.into(),
        // From 0xa0 on Windows has them as Unicode has.
        _ => match table.chars().nth(at) {
            Some('.') => '\0',
            Some(letter) => letter,
            None => code.into(),
        },
    }
}

// The names a font that was made for print gives its codes, where the file
// does not say: `dup 12 /fi put`. Whether it has any of its own.
fn own_names(
    doc: &mut Doc,
    at: u32,
    font: &mut Font,
    codes: &mut [u32; 256],
) -> Result<bool, Stop> {
    let mut tokens = Tokens::default();
    let (mut inside, mut one, mut own) = (false, false, false);
    let (mut code, mut left) = (0, 20_000);
    let mut read = |piece: &[u8]| {
        tokens.push(piece, |token| {
            left -= 1;
            match token {
                Token::Name(b"Encoding") => inside = true,
                Token::Name(name) if one => {
                    if let Some(letter) = codes.get_mut(code) {
                        *letter = font.named(name);
                    }
                }
                Token::Word(b"dup") if inside => one = true,
                Token::Word(b"put") if one => (one, own) = (false, true),
                Token::Word(word) if one => code = whole(word).unwrap_or(256) as usize,
                // The rest is the shapes of the letters.
                Token::Word(b"eexec") => left = 0,
                Token::Word(b"def" | b"readonly") if inside => left = 0,
                _ => {}
            }
            if left == 0 {
                return Err(Stop::Unreadable);
            }
            Ok(())
        })
    };
    soft(doc.unfold(at, &mut read))?;
    Ok(own)
}

// Reads the table that says what text codes are:
// `beginbfchar <code> <text>` and `beginbfrange <first> <last> <text>`, where
// in place of the text there can be one for each code, in brackets.
#[derive(Default)]
struct Map {
    letters: Vec<(u32, u32)>,
    // How many codes come before a text, 0 outside of either.
    codes: usize,
    seen: usize,
    first: u32,
    last: u32,
    list: bool,
    bytes: Vec<u8>,
}

impl Map {
    fn take(&mut self, token: Token, font: &mut Font) -> Result<(), Stop> {
        match token {
            Token::Word(b"beginbfchar") => (self.codes, self.seen) = (1, 0),
            Token::Word(b"beginbfrange") => (self.codes, self.seen) = (2, 0),
            Token::Word(b"endbfchar" | b"endbfrange") => self.codes = 0,
            Token::Open => self.list = true,
            Token::Close => (self.list, self.seen) = (false, 0),
            Token::Hex(_) if self.codes > 0 => {
                self.bytes.clear();
                unescape(token, &mut self.bytes);
                if self.seen < self.codes {
                    let code = self.bytes.iter().fold(0, |n, b| n << 8 | u32::from(*b));
                    if self.seen == 0 {
                        self.first = code;
                    }
                    self.last = code;
                    self.seen += 1;
                    return Ok(());
                }
                self.add(font);
            }
            _ => {}
        }
        Ok(())
    }

    fn add(&mut self, font: &mut Font) {
        // One byte alone is a letter as it is.
        if let [one] = self.bytes[..] {
            self.bytes = vec![0, one];
        }
        let units = self
            .bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|u| u16::from_be_bytes(*u));
        let letters = char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER));
        let text = font.keep(letters);
        if self.list {
            if self.letters.len() < CODES {
                self.letters.push((self.first, text));
            }
            self.first = self.first.wrapping_add(1);
            return;
        }
        self.seen = 0;
        for (i, code) in (self.first..=self.last).enumerate() {
            if self.letters.len() >= CODES {
                break;
            }
            // Only the last letter counts up, and texts of more than one are
            // not given to more than one code.
            let letter = if text & MANY == 0 {
                text + i as u32
            } else {
                text
            };
            self.letters.push((code, letter));
        }
    }
}

// Letters by the name fonts have for them, but for those that are a letter
// and an accent.
const NAMES: &str = "\
    \u{20}AE Æ Alpha Α Beta Β Cdot Ċ Chi Χ Dcroat Đ Delta ∆ Deltagreek Δ Dslash Đ Edot Ė Eng Ŋ\
    \u{20}Epsilon Ε Eta Η Eth Ð Euro € Gamma Γ Gdot Ġ Hbar Ħ IJ Ĳ Idot İ Iota Ι Iotadieresis Ϊ\
    \u{20}Kappa Κ Lambda Λ Ldot Ŀ Lslash Ł Mu Μ Nu Ν OE Œ Odblacute Ő Ohm Ω Omega Ω Omegagreek Ω\
    \u{20}Omicron Ο Oslash Ø Phi Φ Pi Π Psi Ψ Rho Ρ Sigma Σ Tau Τ Tbar Ŧ Theta Θ Thorn Þ\
    \u{20}Udblacute Ű Upsilon Υ Upsilondieresis Ϋ Xi Ξ Zdot Ż Zeta Ζ acute ´ ae æ alpha α\
    \u{20}ampersand & anoteleia · approxequal ≈ arrowdown ↓ arrowleft ← arrowright → arrowup ↑\
    \u{20}asciicircum ^ asciitilde ~ asterisk * at @ backslash \\ bar | beta β braceleft {\
    \u{20}braceright } bracketleft [ bracketright ] breve ˘ brokenbar ¦ bullet • caron ˇ cdot ċ\
    \u{20}cedilla ¸ cent ¢ chi χ circumflex ˆ colon : colonsign ₡ comma , copyright © currency ¤\
    \u{20}dagger † daggerdbl ‡ dblverticalbar ‖ dcroat đ degree ° delta δ dieresis ¨ divide ÷\
    \u{20}dollar $ dotaccent ˙ dotlessi ı edot ė eight 8 ellipsis … emdash — endash – eng ŋ\
    \u{20}epsilon ε equal = eta η eth ð euro € exclam ! exclamdown ¡ ff ﬀ ffi ﬃ ffl ﬄ fi ﬁ\
    \u{20}figuredash ‒ five 5 fl ﬂ florin ƒ four 4 fraction ⁄ gamma γ gdot ġ germandbls ß grave `\
    \u{20}greater > greaterequal ≥ guillemotleft « guillemotright » guilsinglleft ‹\
    \u{20}guilsinglright › hbar ħ horizontalbar ― hungarumlaut ˝ hyphen - hyphentwo ‐ ij ĳ\
    \u{20}increment ∆ infinity ∞ integral ∫ iota ι iotadieresis ϊ kappa κ kgreenlandic ĸ lambda λ\
    \u{20}ldot ŀ less < lessequal ≤ lira ₤ logicalnot ¬ longs ſ lslash ł macron ¯ middot ·\
    \u{20}minus − minute ′ mu µ mu1 µ mugreek μ multiply × napostrophe ŉ nine 9 notequal ≠ nu ν\
    \u{20}numbersign # numero № odblacute ő oe œ ogonek ˛ omega ω omicron ο one 1\
    \u{20}onedotenleader ․ onehalf ½ onequarter ¼ onesuperior ¹ ordfeminine ª ordmasculine º\
    \u{20}oslash ø overscore ¯ paragraph ¶ parenleft ( parenright ) partialdiff ∂ percent %\
    \u{20}period . periodcentered · perthousand ‰ phi φ pi π plus + plusminus ± primereversed ‵\
    \u{20}product ∏ psi ψ question ? questiondown ¿ questiongreek ; quotedbl \" quotedblbase „\
    \u{20}quotedblleft “ quotedblright ” quoteleft ‘ quoteleftreversed ‛ quotereversed ‛\
    \u{20}quoteright ’ quoterightn ŉ quotesinglbase ‚ quotesingle ' radical √ registered ® rho ρ\
    \u{20}ring ˚ second ″ section § semicolon ; seven 7 sigma σ sigma1 ς sigmafinal ς six 6\
    \u{20}slash / softhyphen \u{ad}\
    \u{20}space  \
    \u{20}sterling £ summation ∑ tau τ tbar ŧ theta θ thorn þ three 3 threequarters ¾\
    \u{20}threesuperior ³ tilde ˜ trademark ™ two 2 twodotenleader ‥ twodotleader ‥ twosuperior ²\
    \u{20}udblacute ű underscore _ upsilon υ upsilondieresis ϋ verticalbar | xi ξ yen ¥\
    \u{20}ypogegrammeni ͺ zdot ż zero 0 zeta ζ";

// Codes from 0x80 on. A dot is none.
const WINDOWS: &str = "€.‚ƒ„…†‡ˆ‰Š‹Œ.Ž..‘’“”•–—˜™š›œ.žŸ";
const MAC: &str = "\
    ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø¿¡¬√ƒ≈∆«»…\u{a0}ÀÃÕŒœ\
    –—“”‘’÷◊ÿŸ⁄€‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔ.ÒÚÛÙıˆ˜¯˘˙˚¸˝˛ˇ";
const STANDARD: &str = "\
    .................................¡¢£⁄¥ƒ§¤'“«‹›ﬁﬂ.–†‡·.¶•‚„”»…‰.¿.`´ˆ˜¯˘˙¨.˚¸.˝˛ˇ—\
    ................Æ.ª....ŁØŒº.....æ...ı..łøœß....";

// A quarter of how wide the letters from the space on are.
#[rustfmt::skip]
const HELVETICA: [u8; 95] = [
    70, 70, 89, 139, 139, 222, 167, 48, 83, 83, 97, 146, 70, 83, 70, 70, 139, 139, 139, 139, 139,
    139, 139, 139, 139, 139, 70, 70, 146, 146, 146, 139, 254, 167, 167, 180, 180, 167, 153, 194,
    180, 70, 125, 167, 139, 208, 180, 194, 167, 194, 180, 167, 153, 180, 167, 236, 167, 167, 153,
    70, 70, 70, 117, 139, 83, 139, 139, 125, 139, 139, 70, 139, 139, 56, 56, 125, 56, 208, 139,
    139, 139, 139, 83, 125, 70, 139, 125, 180, 125, 125, 125, 84, 65, 84, 146,
];
#[rustfmt::skip]
const TIMES: [u8; 95] = [
    62, 83, 102, 125, 125, 208, 194, 45, 83, 83, 125, 141, 62, 83, 62, 70, 125, 125, 125, 125,
    125, 125, 125, 125, 125, 125, 70, 70, 141, 141, 141, 111, 230, 180, 167, 167, 180, 153, 139,
    180, 180, 83, 97, 180, 153, 222, 180, 180, 139, 180, 167, 139, 153, 180, 180, 236, 180, 180,
    153, 83, 70, 83, 117, 125, 83, 111, 125, 111, 125, 111, 83, 125, 125, 70, 70, 125, 70, 194,
    125, 125, 125, 125, 83, 97, 70, 125, 125, 180, 125, 125, 111, 120, 50, 120, 135,
];
