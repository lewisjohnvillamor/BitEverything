//! How PDF writes values. They are looked at where they stand and never
//! built up in memory, so a deep or endless one costs nothing.

#[derive(Clone, Copy, PartialEq)]
pub enum Token<'a> {
    /// A number, a keyword or an operator.
    Word(&'a [u8]),
    Name(&'a [u8]),
    /// The inside of a (text), escapes and all, and of a <hex text>.
    Text(&'a [u8]),
    Hex(&'a [u8]),
    /// Of an array or a dictionary.
    Open,
    Close,
}
use Token::*;

// What each byte is: part of a word, 1 for a space, 2 for a mark that ends
// words. Looked up, for it is asked of every byte.
const KINDS: [u8; 256] = {
    let mut kinds = [0; 256];
    let (spaces, marks) = (b"\0\t\n\x0c\r ", b"()<>[]{}/%");
    let mut i = 0;
    while i < marks.len() {
        if i < spaces.len() {
            kinds[spaces[i] as usize] = 1;
        }
        kinds[marks[i] as usize] = 2;
        i += 1;
    }
    kinds
};

fn is_space(b: u8) -> bool {
    KINDS[usize::from(b)] == 1
}

fn is_regular(b: u8) -> bool {
    KINDS[usize::from(b)] == 0
}

/// The token at `at`, which moves past it. None if it does not end within
/// `data`: `at` is then where it starts.
#[inline]
pub fn token<'a>(data: &'a [u8], at: &mut usize) -> Option<Token<'a>> {
    loop {
        let first = *data.get(*at)?;
        if is_space(first) || matches!(first, b'{' | b'}' | b')') {
            *at += 1;
            continue;
        }
        let from = *at + 1;
        let rest = &data[from..];
        let regular = |from: usize| data[from..].iter().position(|b| !is_regular(*b));
        let (token, len) = match first {
            b'%' => {
                *at = from + memchr::memchr2(b'\n', b'\r', rest)?;
                continue;
            }
            b'/' => {
                let n = regular(from)?;
                (Name(&rest[..n]), n)
            }
            b'(' => {
                let n = text_len(rest)?;
                (Text(&rest[..n]), n + 1)
            }
            b'[' => (Open, 0),
            b']' => (Close, 0),
            b'<' if *rest.first()? == b'<' => (Open, 1),
            b'<' => {
                let n = memchr::memchr(b'>', rest)?;
                (Hex(&rest[..n]), n + 1)
            }
            b'>' => (Close, usize::from(*rest.first()? == b'>')),
            _ => {
                let n = regular(*at)?;
                (Word(&data[*at..*at + n]), n - 1)
            }
        };
        *at = from + len;
        return Some(token);
    }
}

// Up to the bracket that closes a text.
fn text_len(data: &[u8]) -> Option<usize> {
    let (mut at, mut depth) = (0, 0);
    loop {
        at += memchr::memchr3(b'(', b')', b'\\', &data[at..])?;
        match data[at] {
            b'(' => depth += 1,
            b')' if depth == 0 => return Some(at),
            b')' => depth -= 1,
            _ => at += 1,
        }
        at += 1;
        if at > data.len() {
            return None;
        }
    }
}

/// The whole value at `at`, which moves past it. Asked for in many places, so
/// kept in one, as `get` is.
#[inline(never)]
pub fn value<'a>(data: &'a [u8], at: &mut usize) -> Option<&'a [u8]> {
    let first = token(data, at)?;
    let from = *at;
    let start = match first {
        Word(w) => from - w.len(),
        Name(n) => from - n.len() - 1,
        Text(t) | Hex(t) => from - t.len() - 2,
        Open if data[from - 1] == b'[' => from - 1,
        Open => from - 2,
        Close => return None,
    };
    if first == Open {
        let mut depth = 1;
        while depth > 0 {
            match token(data, at)? {
                Open => depth += 1,
                Close => depth -= 1,
                _ => {}
            }
        }
    } else if matches!(first, Word(w) if whole(w).is_some()) {
        // Two numbers and an R are one value, a reference.
        let mut ahead = *at;
        if let Word(w) = token(data, &mut ahead)?
            && whole(w).is_some()
            && token(data, &mut ahead)? == Word(b"R")
        {
            *at = ahead;
        }
    }
    data.get(start..*at)
}

/// The values of an array, or the names and values of a dictionary.
pub fn items(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut at = 0;
    let open = token(data, &mut at) == Some(Open);
    std::iter::from_fn(move || value(data, &mut at).filter(|_| open))
}

/// What a dictionary has under `key`.
#[inline(never)]
pub fn get<'a>(dict: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    if !dict.starts_with(b"<<") {
        return None;
    }
    let mut items = items(dict);
    loop {
        // A value without a name before it is passed over.
        if let Some(name) = name(items.next()?)
            && let Some(value) = items.next()
            && name == key
        {
            return Some(value);
        }
    }
}

pub fn name(value: &[u8]) -> Option<&[u8]> {
    value.strip_prefix(b"/")
}

/// The number of the object that `value` refers to.
#[inline(never)]
pub fn reference(value: &[u8]) -> Option<u32> {
    let value = value.strip_suffix(b"R")?;
    let Some(Word(first)) = token(value, &mut 0) else {
        return None;
    };
    whole(first)
}

pub fn whole(word: &[u8]) -> Option<u32> {
    std::str::from_utf8(word).ok()?.parse().ok()
}

/// A number as content has them, or 0. Never not a number.
#[inline]
pub fn number(word: &[u8]) -> f32 {
    let (mut value, mut scale, mut negative) = (0_f64, 0_f64, false);
    for &b in word {
        match b {
            b'0'..=b'9' => {
                value = value * 10.0 + f64::from(b - b'0');
                scale *= 10.0;
            }
            b'.' if scale == 0.0 => scale = 1.0,
            b'-' => negative = true,
            b'+' => {}
            _ => break,
        }
    }
    let value = if scale > 1.0 { value / scale } else { value };
    let value = if value < 1e9 { value as f32 } else { 0.0 };
    if negative { -value } else { value }
}

/// Add the bytes a text or hex text stands for to `into`.
pub fn unescape(token: Token, into: &mut Vec<u8>) {
    match token {
        Hex(hex) => {
            let mut high = None;
            for digit in hex.iter().filter_map(|b| (*b as char).to_digit(16)) {
                match high.take() {
                    Some(h) => into.push((h << 4 | digit) as u8),
                    None => high = Some(digit),
                }
            }
            into.extend(high.map(|h| (h << 4) as u8));
        }
        Text(mut text) => {
            while let Some(at) = memchr::memchr(b'\\', text) {
                into.extend_from_slice(&text[..at]);
                text = &text[at + 1..];
                let octal = text.iter().take(3);
                let octal = octal.take_while(|b| matches!(b, b'0'..=b'7')).count();
                let mut skip = 1;
                match text.first() {
                    Some(_) if octal > 0 => {
                        let digits = text[..octal].iter();
                        into.push(digits.fold(0, |n: u8, d| n << 3 | (d - b'0')));
                        skip = octal;
                    }
                    Some(b'n') => into.push(b'\n'),
                    Some(b'r') => into.push(b'\r'),
                    Some(b't') => into.push(b'\t'),
                    Some(b'b') => into.push(8),
                    Some(b'f') => into.push(12),
                    // The text goes on in the next line.
                    Some(b'\r') if text.get(1) == Some(&b'\n') => skip = 2,
                    Some(b'\r' | b'\n') => {}
                    Some(&other) => into.push(other),
                    None => return,
                }
                text = &text[skip..];
            }
            into.extend_from_slice(text);
        }
        _ => {}
    }
}

/// Put pairs in the order of their first number, with one of each: the first
/// that came.
#[inline(never)]
pub fn settle(pairs: &mut Vec<(u32, u32)>) {
    pairs.sort_by_key(|p| p.0);
    pairs.dedup_by_key(|p| p.0);
}

/// Cuts what comes a piece at a time into tokens.
#[derive(Default)]
pub struct Tokens {
    held: Vec<u8>,
    // In a picture written into the content, which is not tokens.
    picture: bool,
}

// No token of a real document is longer.
const LONGEST: usize = 1 << 16;

impl Tokens {
    pub fn push<E>(
        &mut self,
        piece: &[u8],
        mut take: impl FnMut(Token) -> Result<(), E>,
    ) -> Result<(), E> {
        self.held.extend_from_slice(piece);
        let data = &self.held;
        let mut at = 0;
        loop {
            if self.picture {
                // It ends with an EI that stands alone.
                let end = memchr::memmem::find_iter(&data[at..], b"EI").find(|e| {
                    let around = [(at + e).wrapping_sub(1), at + e + 2];
                    around
                        .iter()
                        .all(|i| data.get(*i).is_some_and(|b| is_space(*b)))
                });
                let Some(end) = end else {
                    at = at.max(data.len().saturating_sub(3));
                    break;
                };
                at += end + 2;
                self.picture = false;
            }
            match token(data, &mut at) {
                Some(Word(b"ID")) => self.picture = true,
                Some(token) => take(token)?,
                None => break,
            }
        }
        if data.len() - at > LONGEST {
            at = data.len();
        }
        self.held.drain(..at);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_found_where_they_stand() {
        let dict = b"<</A 1/B 12 0 R /C[(a\\)(b)) <</B 3>>]/D<41 4>/E/F /G 7 8>> ";
        let get = |key: &[u8]| get(dict, key);
        assert_eq!(get(b"A"), Some(&b"1"[..]));
        assert_eq!(get(b"B").and_then(reference), Some(12));
        let array: Vec<_> = items(get(b"C").unwrap()).collect();
        assert_eq!(array, [&b"(a\\)(b))"[..], b"<</B 3>>"]);
        assert_eq!(get(b"E").and_then(name), Some(&b"F"[..]));
        assert_eq!(get(b"H"), None);
        let mut text = vec![];
        unescape(Hex(b"41 4"), &mut text);
        unescape(Text(b"\\101\\53x\\\r\ny\\)\\n"), &mut text);
        assert_eq!(text, b"A@A+xy)\n");
        // Cut anywhere, or closed too often, it is only not there.
        for at in 0..dict.len() - 1 {
            assert_eq!(value(&dict[..at], &mut 0), None);
        }
        assert_eq!(value(b"]>>", &mut 0), None);
        for (word, is) in [("-1.25", -1.25), (".5", 0.5), ("7", 7.0), ("x", 0.0)] {
            assert_eq!(number(word.as_bytes()), is);
        }
    }

    #[test]
    fn tokens_are_the_same_however_they_are_cut() {
        let data = b"BT (one) Tj BI /W 1 ID \x00(<EI x EI Q % (note\n[<01>-2.5]TJ ET ";
        let all = |cut: usize| {
            let (mut tokens, mut all) = (Tokens::default(), vec![]);
            for piece in data.chunks(cut) {
                let _ = tokens.push(piece, |token| {
                    all.push(match token {
                        Word(t) | Name(t) | Text(t) | Hex(t) => t.to_vec(),
                        _ => b"[".to_vec(),
                    });
                    Ok::<_, ()>(())
                });
            }
            all
        };
        let whole = all(data.len());
        let words: Vec<&[u8]> = vec![
            b"BT", b"one", b"Tj", b"BI", b"W", b"1", b"Q", b"[", b"01", b"-2.5", b"[", b"TJ", b"ET",
        ];
        assert_eq!(whole, words);
        for cut in 1..20 {
            assert_eq!(all(cut), whole, "cut every {cut}");
        }
    }
}
