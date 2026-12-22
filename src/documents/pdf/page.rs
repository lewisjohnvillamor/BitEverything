//! What a page or a form shows: the letters in the order they are drawn, with
//! spaces and line breaks where their places call for them.
use super::{
    super::{Out, Stop},
    Doc,
    font::{Font, as_drawn, leftward, unshaped},
    letters,
    syntax::{Token, Tokens, get, number, reference, token, unescape, value},
};
use std::{collections::HashSet, rc::Rc};

// How places are turned into others: x and y are multiplied and moved.
type Turn = [f32; 6];
const SAME: Turn = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn times(a: &Turn, b: &Turn) -> Turn {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

fn moved(x: f32, y: f32, by: &Turn) -> Turn {
    times(&[1.0, 0.0, 0.0, 1.0, x, y], by)
}

// How text is drawn, kept and brought back by q and Q.
#[derive(Clone)]
struct State {
    turn: Turn,
    font: Rc<Font>,
    size: f32,
    // Between letters, more after a space, and how far they are stretched.
    letter: f32,
    word: f32,
    stretch: f32,
    line: f32,
    rise: f32,
}

// What an operator is given: numbers, and texts and names as places in
// `texts`. More than any needs is not kept.
#[derive(Clone, Copy)]
enum Given {
    Number(f32),
    Text(u32, u32),
}
const MOST: usize = 1 << 13;
// Of q within q.
const DEEPEST: usize = 64;
// Of a name, as PDF has it.
const NAME: usize = 127;

pub struct Page<'a> {
    fonts: &'a [u8],
    objects: &'a [u8],
    // The fonts used so far, by name.
    named: Vec<(Vec<u8>, Rc<Font>)>,
    /// Forms and pictures it shows, and their names.
    pub shown: Vec<u32>,
    seen: HashSet<Vec<u8>>,
    tokens: Tokens,
    given: Vec<Given>,
    texts: Vec<u8>,
    state: State,
    before: Vec<State>,
    // Where the next letter goes, and where its line started.
    at: Turn,
    start: Turn,
    pen: Pen,
    // Marks open, one inside another, and the one that says what the letters
    // in it stand for, with that text until the first of them is shown.
    marks: u32,
    meant: Option<(u32, Option<String>)>,
}

impl<'a> Page<'a> {
    pub fn new(fonts: &'a [u8], objects: &'a [u8]) -> Self {
        Self {
            fonts,
            objects,
            named: vec![],
            shown: vec![],
            seen: HashSet::new(),
            tokens: Tokens::default(),
            given: vec![],
            texts: vec![],
            state: State {
                turn: SAME,
                font: Rc::default(),
                size: 1.0,
                letter: 0.0,
                word: 0.0,
                stretch: 1.0,
                line: 0.0,
                rise: 0.0,
            },
            before: vec![],
            at: SAME,
            start: SAME,
            pen: Pen::default(),
            marks: 0,
            meant: None,
        }
    }

    /// Read a piece of its content.
    pub fn push(&mut self, doc: &mut Doc, piece: &[u8], out: Out) -> Result<(), Stop> {
        let mut tokens = std::mem::take(&mut self.tokens);
        let result = tokens.push(piece, |token| self.take(doc, token, out));
        self.tokens = tokens;
        result
    }

    /// At the end.
    pub fn finish(mut self, doc: &Doc, out: Out) -> Result<Vec<u32>, Stop> {
        self.pen.rest();
        self.pen.flush(doc, out)?;
        Ok(self.shown)
    }

    fn take(&mut self, doc: &mut Doc, token: Token, out: Out) -> Result<(), Stop> {
        let from = self.texts.len();
        match token {
            Token::Name(name) => self.texts.extend_from_slice(name),
            Token::Text(_) | Token::Hex(_) => unescape(token, &mut self.texts),
            Token::Word(word) if !matches!(word[0], b'+'..=b'9') => {
                self.operate(doc, word, out)?;
                self.given.clear();
                self.texts.clear();
                if self.pen.text.len() > 1 << 12 {
                    self.pen.flush(doc, out)?;
                }
                return Ok(());
            }
            Token::Word(word) => {
                if self.given.len() < MOST {
                    self.given.push(Given::Number(number(word)));
                }
                return Ok(());
            }
            Token::Open | Token::Close => return Ok(()),
        }
        if self.given.len() < MOST && self.texts.len() < 1 << 16 {
            let place = Given::Text(from as u32, self.texts.len() as u32);
            self.given.push(place);
        } else {
            self.texts.truncate(from);
        }
        Ok(())
    }

    fn number(&self, at: usize) -> f32 {
        match self.given.get(at) {
            Some(Given::Number(n)) => *n,
            _ => 0.0,
        }
    }

    fn turn(&self) -> Turn {
        std::array::from_fn(|at| self.number(at))
    }

    fn name(&self) -> &[u8] {
        match self.given.first() {
            Some(Given::Text(from, to)) if (to - from) as usize <= NAME => {
                &self.texts[*from as usize..*to as usize]
            }
            _ => b"",
        }
    }

    fn operate(&mut self, doc: &mut Doc, operator: &[u8], out: Out) -> Result<(), Stop> {
        let (first, second) = (self.number(0), self.number(1));
        let state = &mut self.state;
        match operator {
            b"q" if self.before.len() < DEEPEST => self.before.push(state.clone()),
            b"Q" => {
                if let Some(before) = self.before.pop() {
                    self.state = before;
                }
            }
            b"cm" => self.state.turn = times(&self.turn(), &self.state.turn),
            b"BT" => (self.at, self.start) = (SAME, SAME),
            b"Tf" => {
                state.size = second;
                self.state.font = self.font(doc)?;
            }
            b"Tc" => state.letter = first,
            b"Tw" => state.word = first,
            b"Tz" => state.stretch = first / 100.0,
            b"TL" => state.line = first,
            b"Ts" => state.rise = first,
            b"Td" => self.go(first, second),
            b"TD" => {
                state.line = -second;
                self.go(first, second);
            }
            b"Tm" => {
                self.start = self.turn();
                self.at = self.start;
            }
            b"T*" => self.go(0.0, -self.state.line),
            b"Tj" | b"TJ" => self.show(doc, out)?,
            b"'" => {
                self.go(0.0, -self.state.line);
                self.show(doc, out)?;
            }
            b"\"" => {
                (state.word, state.letter) = (first, second);
                self.given.drain(..self.given.len().min(2));
                self.go(0.0, -self.state.line);
                self.show(doc, out)?;
            }
            b"BMC" | b"BDC" => {
                self.marks = self.marks.saturating_add(1);
                // A word may be drawn with letters that make no sense alone,
                // and says so here.
                let text = |given: &Given| match given {
                    Given::Text(from, to) => &self.texts[*from as usize..*to as usize],
                    Given::Number(_) => b"",
                };
                let mut given = self.given.iter().map(text);
                if self.meant.is_none() && given.any(|name| name == b"ActualText") {
                    let text = letters(given.next().unwrap_or_default());
                    self.meant = Some((self.marks, Some(text)));
                }
            }
            b"EMC" => {
                if self.meant.as_ref().is_some_and(|m| m.0 >= self.marks) {
                    self.meant = None;
                }
                self.marks = self.marks.saturating_sub(1);
            }
            b"Do" => {
                let name = self.name();
                if !self.seen.contains(name) && self.seen.len() < MOST {
                    let name = name.to_vec();
                    doc.source.spend(self.objects.len())?;
                    self.shown.extend(shown(self.objects, &name));
                    self.seen.insert(name);
                }
            }
            _ => {}
        }
        Ok(())
    }

    // To the start of another line.
    fn go(&mut self, x: f32, y: f32) {
        self.start = moved(x, y, &self.start);
        self.at = self.start;
    }

    fn font(&mut self, doc: &mut Doc) -> Result<Rc<Font>, Stop> {
        let name = self.name();
        if let Some((_, font)) = self.named.iter().find(|(n, _)| n == name) {
            return Ok(font.clone());
        }
        let name = name.to_vec();
        doc.source.spend(self.fonts.len())?;
        // The fonts of a page that is done with one can be let go.
        if self.named.len() == DEEPEST {
            self.named.clear();
        }
        let font = doc.font(get(self.fonts, &name).unwrap_or_default())?;
        self.named.push((name, font.clone()));
        Ok(font)
    }

    fn show(&mut self, doc: &Doc, out: Out) -> Result<(), Stop> {
        let State {
            turn,
            font,
            size,
            letter,
            word,
            stretch,
            rise,
            ..
        } = &self.state;
        let mut whole = times(&self.at, turn);
        if font.down {
            whole = times(&[0.0, -1.0, 1.0, 0.0, 0.0, 0.0], &whole);
        }
        // How far a step along the line goes on the page, and which way.
        let step = whole[0].hypot(whole[1]);
        let way = match step {
            0.0 => (1.0, 0.0),
            _ => (whole[0] / step, whole[1] / step),
        };
        let high = (size * font.high * whole[2].hypot(whole[3])).abs();
        // From where the line starts, and so of all texts given together.
        let mut gone = 0.0;
        for given in &self.given {
            let text = match given {
                Given::Number(n) => {
                    let n = if font.down { -n } else { *n };
                    gone -= n / 1000.0 * size * stretch;
                    continue;
                }
                Given::Text(from, to) => &self.texts[*from as usize..*to as usize],
            };
            let place = (
                whole[4] + rise * whole[2] + gone * whole[0],
                whole[5] + rise * whole[3] + gone * whole[1],
            );
            let gap = self.pen.gap;
            self.pen.go(place, way, high);
            // Between letters whose text is given there is nothing more.
            if matches!(self.meant, Some((_, None))) {
                self.pen.gap = gap;
            }
            let from = self.pen.along;
            let begun = gone;
            for code in text.chunks(1 + usize::from(font.wide)) {
                let code = code.iter().fold(0, |code, b| code << 8 | u32::from(*b));
                self.pen.letter = from + (gone - begun) * step;
                let mut width = match &mut self.meant {
                    None => font.letter(code, |c| self.pen.put(c)),
                    Some((_, text)) => {
                        if let Some(text) = text.take() {
                            as_drawn(&text, |c| self.pen.put(c));
                        }
                        font.letter(code, |_| {})
                    }
                } * font.scale;
                if font.down {
                    width = 1.0;
                }
                width = width * size + letter;
                if code == 32 && !font.wide {
                    width += word;
                }
                gone += width * stretch;
                self.pen.along = from + (gone - begun) * step;
                // A letter now held ends here.
                if let Some((_, end @ f32::MAX)) = &mut self.pen.held {
                    *end = self.pen.along;
                }
                // One code can stand for many letters.
                if self.pen.text.len() > 1 << 16 {
                    self.pen.flush(doc, out)?;
                }
            }
            self.pen.last = Some((
                whole[4] + rise * whole[2] + gone * whole[0],
                whole[5] + rise * whole[3] + gone * whole[1],
            ));
        }
        self.at = match font.down {
            true => moved(0.0, -gone, &self.at),
            false => moved(gone, 0.0, &self.at),
        };
        Ok(())
    }
}

// The object known as `name` in a dictionary that can hold nothing but
// references. Looked for at once, as a drawing can show thousands.
fn shown(objects: &[u8], name: &[u8]) -> Option<u32> {
    let key = [b"/", name].concat();
    memchr::memmem::find_iter(objects, &key).find_map(|at| {
        let mut at = at;
        let whole = token(objects, &mut at)? == Token::Name(name);
        reference(value(objects, &mut at).filter(|_| whole)?)
    })
}

// What lies between two letters. Each is more than the one before.
#[derive(Default, Clone, Copy, PartialEq, PartialOrd)]
enum Gap {
    None,
    Space,
    // The end of a line in the middle of a text.
    Wrap,
    #[default]
    Break,
}

// Writes letters down with what lies between them.
#[derive(Default)]
struct Pen {
    text: String,
    gap: Gap,
    // Where the last text ended, which way it went and how high it was.
    last: Option<(f32, f32)>,
    way: (f32, f32),
    high: f32,
    // How far along its line the text is and the letter about to be put.
    along: f32,
    letter: f32,
    // The last letter, and a hyphen or an accent after it that waits for what
    // comes next, with where it ended.
    before: char,
    held: Option<(char, f32)>,
    // Where in `text` letters that are read from right to left start and end.
    leftward: Option<(usize, usize)>,
}

impl Pen {
    // Another text starts at `to`.
    fn go(&mut self, to: (f32, f32), way: (f32, f32), high: f32) {
        let before = std::mem::replace(&mut self.high, high);
        let turned = way.0 * self.way.0 + way.1 * self.way.1 < 0.9;
        self.way = way;
        let Some(last) = self.last else {
            self.gap = Gap::Break;
            self.along = 0.0;
            return;
        };
        let (x, y) = (to.0 - last.0, to.1 - last.1);
        let ahead = x * way.0 + y * way.1;
        let down = x * way.1 - y * way.0;
        let (small, large) = (high.min(before), high.max(before));
        let long = self.along;
        let along = long + ahead;
        let gap = if turned {
            Gap::Break
        } else if down.abs() <= 0.5 * large {
            // Far apart, or back over what is there, are other texts.
            if ahead > 2.0 * large || ahead < -large {
                Gap::Break
            } else if ahead > 0.15 * small {
                Gap::Space
            } else {
                Gap::None
            }
        // The next line of the same text is a little lower and starts under
        // or near the last one. Lines far apart are so only if they are long.
        } else if down > 0.0
            && (down < 2.0 * large || down < 2.9 * large && long > 20.0 * large)
            && small > 0.8 * large
            && ahead < 0.0
            && along > -8.0 * large
        {
            Gap::Wrap
        } else {
            Gap::Break
        };
        if gap > self.gap {
            self.gap = gap;
        }
        self.along = if gap < Gap::Wrap { along } else { 0.0 };
    }

    fn put(&mut self, letter: char) {
        if letter.is_whitespace() {
            if self.gap == Gap::None {
                self.gap = Gap::Space;
            }
            return;
        }
        if letter.is_control() {
            return;
        }
        if let Some((letter, joined)) = unshaped(letter) {
            self.put(letter);
            if joined {
                self.put('\u{644}');
            }
            return;
        }
        let gap = std::mem::replace(&mut self.gap, Gap::None);
        if let Some((held, end)) = self.held.take() {
            let accent = accent(held);
            // An accent drawn first and the letter under it are one letter.
            if let Some(accent) = accent
                && gap == Gap::None
                && letter.is_alphabetic()
                && self.letter < end - 0.1 * self.high
            {
                let letter = match letter {
                    'ı' => 'i',
                    'ȷ' => 'j',
                    other => other,
                };
                self.text.extend([letter, accent]);
                self.before = letter;
                return;
            }
            // A word cut in two at the end of a line is one word.
            let cut = accent.is_none() && gap == Gap::Wrap && self.before.is_alphabetic();
            if cut && letter.is_lowercase() {
                self.text.push(letter);
                self.before = letter;
                return;
            }
            // Inside a line, it only says where the word could be cut.
            if held != '\u{ad}' || gap > Gap::None {
                self.text.push(held);
                self.before = held;
            }
            if cut {
                self.text.push(letter);
                self.before = letter;
                return;
            }
        }
        // Chinese and Japanese have no spaces to break lines at.
        let east = |c| matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}');
        match gap {
            Gap::Break => {
                self.straighten();
                self.text.push('\n');
            }
            Gap::Space | Gap::Wrap if !(east(self.before) && east(letter)) => self.text.push(' '),
            _ => {}
        }
        if leftward(letter) {
            let from = self.text.len();
            let to = from + letter.len_utf8();
            self.leftward = Some((self.leftward.map_or(from, |l| l.0), to));
        } else if !letter.is_ascii_punctuation() || gap > Gap::None {
            self.straighten();
        }
        if matches!(letter, '-' | '\u{ad}' | '\u{2010}') || accent(letter).is_some() {
            self.held = Some((letter, f32::MAX));
        } else {
            self.text.push(letter);
            self.before = letter;
        }
    }

    // Letters read from right to left stand in the file as they stand on the
    // page, the last one first.
    fn straighten(&mut self) {
        if let Some((from, to)) = self.leftward.take() {
            let straight: String = self.text[from..to].chars().rev().collect();
            self.text.replace_range(from..to, &straight);
        }
    }

    fn flush(&mut self, doc: &Doc, out: Out) -> Result<(), Stop> {
        self.straighten();
        doc.source.spend(self.text.len())?;
        out(self.text.as_bytes())?;
        self.text.clear();
        Ok(())
    }

    // Nothing follows.
    fn rest(&mut self) {
        self.straighten();
        self.text.extend(self.held.take().map(|h| h.0));
    }
}

// The accent that `letter` is by itself, as it follows the letter it is on.
fn accent(letter: char) -> Option<char> {
    Some(match letter {
        '`' | 'ˋ' => '\u{300}',
        '´' => '\u{301}',
        'ˆ' => '\u{302}',
        '˜' => '\u{303}',
        '¯' => '\u{304}',
        '˘' => '\u{306}',
        '˙' => '\u{307}',
        '¨' => '\u{308}',
        '˚' => '\u{30a}',
        '˝' => '\u{30b}',
        'ˇ' => '\u{30c}',
        '¸' => '\u{327}',
        '˛' => '\u{328}',
        _ => return None,
    })
}
