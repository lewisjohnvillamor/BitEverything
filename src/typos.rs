//! What was meant where nothing has what was typed: words with a mistake or
//! two in them are changed to the nearest ones that names have, or folders
//! where the search looks at paths. Words left out or in quotes, other
//! filters, patterns and numbers stay as they are.
mod above;

use crate::{
    folders::{Block, Folder, Needs},
    index::{Entry, Kind, MASK, Snapshot, canonical, fold, is_mark},
    search::{Corrected, Query, Rest, Results, holding, starts_word},
    syntax::{self, Place},
    system,
};
use above::Trail;
use memchr::memmem::Finder;
use std::{
    borrow::Cow,
    cmp::Reverse,
    collections::HashMap,
    ops::Range,
    sync::{Arc, atomic::AtomicBool, atomic::Ordering},
};

/// Shorter words are left alone, and none is changed to a shorter one: too
/// many others are near.
const SHORTEST: usize = 4;
/// From here on a word may have two mistakes. Tried on the names of a real
/// disk, that changes one in twenty of such words that are spelled right but
/// in no name, and one in twelve if words of nine letters may have two.
const LONG: usize = 10;
/// Longer ones are not words.
const LONGEST: usize = 48;
/// How many words may be wrong. More of them is another language, or noise.
const WRONG: usize = 4;
/// How many words are compared with those of every name. More is a pasted
/// text.
const WORDS: usize = 12;
/// How many folders the texts of paths may name to be compared with those of
/// every path.
const PARTS: usize = 32;
/// How many texts are looked for in every path at most.
const TEXTS: usize = 64;
/// How many queries are tried, best first. The first finds what it was made
/// from, unless a name is read another way there.
const TRIES: usize = 4;

// Whether it is in a word that is spelled letter by letter. In Chinese,
// Japanese and Korean one other sign is another word.
fn letter(c: char) -> bool {
    c.is_ascii_alphabetic()
        || c.is_alphabetic()
            && !matches!(c, '\u{1100}'..='\u{11ff}' | '\u{2e80}'..='\u{abff}' | '\u{ac00}'..='\u{d7ff}'
                | '\u{f900}'..='\u{faff}' | '\u{ff66}'..='\u{ffdc}' | '\u{20000}'..)
}

// A bit for each letter a word has, some of which share one.
fn bit(c: char) -> u32 {
    1 << (c as u32 & 31)
}

// The same for all of a name, or every bit where it has others than ASCII.
fn letters(name: &[u8]) -> u32 {
    let (bits, any) = (name.iter()).fold((0, 0), |(bits, any), b| (bits | 1 << (b & 31), any | b));
    if any.is_ascii() { bits } else { !0 }
}

// Whether no more than `most` bits are set. Quicker than to count them, as
// processors are not asked for a way of their own.
fn few(mut bits: u32, most: usize) -> bool {
    for _ in 0..most {
        bits &= bits.wrapping_sub(1);
    }
    bits == 0
}

struct Word {
    // Where it is in the query, in characters.
    at: Range<usize>,
    // As the index folds it.
    text: String,
    letters: Vec<char>,
    bits: u32,
    // How many mistakes it may have.
    most: usize,
}

impl Word {
    fn new(typed: &[char], at: Range<usize>) -> Option<Self> {
        let text = fold(&typed[at.clone()].iter().collect::<String>());
        let letters: Vec<char> = text.chars().collect();
        let fits = (SHORTEST..=LONGEST).contains(&letters.len());
        (fits && letters.iter().all(|c| letter(*c))).then(|| Self {
            at,
            text,
            bits: letters.iter().fold(0, |bits, c| bits | bit(*c)),
            most: if letters.len() < LONG { 1 } else { 2 },
            letters,
        })
    }

    // Whether something with these bits can have a word near enough. Letters it
    // has and the other has not are mistakes.
    fn may_be_in(&self, bits: u32) -> bool {
        few(self.bits & !bits, self.most)
    }

    // What a word of a name is to this one, if that takes few enough mistakes:
    // the word itself, or else without the s of a plural. With any beginning
    // of a longer word, one in four words of five letters that are in no name
    // was changed to one, and mostly to no word at all.
    fn near<'a>(&self, run: &Run<'a>) -> Option<Near<'a>> {
        // The s of a plural is one letter more that the other may have.
        if !self.may_be_in(run.bits)
            || !few(run.bits & !self.bits, self.most + 1)
            || run.len + self.most < self.letters.len()
            || run.len > self.letters.len() + self.most + 1
        {
            return None;
        }
        let mut letters = ['\0'; LONGEST + 3];
        for (to, c) in letters.iter_mut().zip(run.text.chars()) {
            *to = c;
        }
        let near = |text: &'a str, len: usize, one| {
            Some(Near {
                mistakes: self.mistakes(&letters[..len])?,
                first: letters[0] != self.letters[0],
                one,
                text,
            })
        };
        near(run.text, run.len, false).or_else(|| {
            let one = run.text.strip_suffix('s')?;
            near(one, run.len - 1, true).filter(|_| run.len > SHORTEST)
        })
    }

    fn mistakes(&self, other: &[char]) -> Option<usize> {
        if other.len().abs_diff(self.letters.len()) > self.most {
            return None;
        }
        let n = edits(&self.letters, other, self.most)?;
        // With one letter changed most words of four are another one, so
        // there letters are only missing, too many or swapped. Few get the
        // first letter wrong, and it tells many words apart.
        let short = self.letters.len() == SHORTEST;
        let sum = |word: &[char]| word.iter().map(|c| *c as u32).sum::<u32>();
        let changed = other.len() == self.letters.len() && sum(other) != sum(&self.letters);
        let kept = other[0] == self.letters[0];
        let fits = if short {
            kept && !changed
        } else {
            kept || n == 1
        };
        fits.then_some(n)
    }
}

// What a name has near a word that was typed. The best comes first.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Near<'a> {
    mistakes: usize,
    // Whether the first letter is another.
    first: bool,
    // Whether the name has more than one, as `invoice` is of invoices.
    one: bool,
    text: &'a str,
}

// Letters in a row in a name, as many as a word has at least.
struct Run<'a> {
    text: &'a str,
    len: usize,
    bits: u32,
}

// The runs of a name, and the words in one that has capitals, as InvoiceList
// does. `may` tells whether something with these letters is of any use, and
// `starts` whether a word starts there.
fn runs<'a>(
    name: &'a str,
    may: impl Fn(u32) -> bool,
    starts: impl Fn(usize) -> bool,
    mut each: impl FnMut(Run<'a>),
) {
    let bytes = name.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let (from, mut bits, mut any) = (at, 0, 0);
        for b in &bytes[from..] {
            if b.wrapping_sub(b'a') >= 26 && b.is_ascii() {
                break;
            }
            bits |= 1_u32 << (b & 31);
            any |= b;
            at += 1;
        }
        let (end, plain) = (at, any.is_ascii());
        at += 1;
        // A word in it has no letters that all of it has not.
        if end - from < SHORTEST || plain && !may(bits) {
            continue;
        }
        let mut some = |text: &'a str| {
            let count = |(n, bits), c| (n + 1, bits | bit(c));
            let (len, bits) = text.chars().fold((0, 0), count);
            if len >= SHORTEST {
                each(Run { text, len, bits });
            }
        };
        if !plain {
            name[from..end].split(|c| !letter(c)).for_each(some);
            continue;
        }
        let mut word = from;
        for next in (from + 1..end).filter(|at| starts(*at)) {
            some(&name[word..next]);
            word = next;
        }
        if word > from {
            some(&name[word..end]);
        }
        each(Run {
            text: &name[from..end],
            len: end - from,
            bits,
        });
    }
}

// How many letters are to be put in, left out, changed or swapped with the
// next to make one word the other, if that is no more than `most`.
fn edits(a: &[char], b: &[char], most: usize) -> Option<usize> {
    let same = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[same..], &b[same..]);
    let ends = a.iter().rev().zip(b.iter().rev());
    let same = ends.take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[..a.len() - same], &b[..b.len() - same]);
    if most == 1 {
        return match (a, b) {
            ([], []) => Some(0),
            ([_], []) | ([], [_]) | ([_], [_]) => Some(1),
            ([p, q], [r, s]) if (p, q) == (s, r) => Some(1),
            _ => None,
        };
    }
    // The row of each letter of `a`, and the two before it.
    let mut rows = [[0; LONGEST + 3]; 3];
    for (j, n) in rows[0].iter_mut().enumerate() {
        *n = j;
    }
    for i in 1..=a.len() {
        let (now, last, before) = (i % 3, (i - 1) % 3, (i + 1) % 3);
        rows[now][0] = i;
        for j in 1..=b.len() {
            let other = usize::from(a[i - 1] != b[j - 1]);
            let mut n = (rows[last][j - 1] + other)
                .min(rows[last][j] + 1)
                .min(rows[now][j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                n = n.min(rows[before][j - 2] + 1);
            }
            rows[now][j] = n;
        }
    }
    let n = rows[a.len() % 3][b.len()];
    (n <= most).then_some(n)
}

// A word of the query, or the text between two.
enum Piece {
    Text(String),
    Word(usize),
}

// Text of the query without a slash in it.
struct Part {
    pieces: Vec<Piece>,
    // All of it, as the index folds it.
    text: Finder<'static>,
    // Of its bytes, as `letters` has them of a name.
    bits: u32,
    // Whether a name has to begin and to end with it, as it does where a slash
    // stands before it or after.
    begins: bool,
    ends: bool,
}

// A plain word of the query or the text of a path, of which a slash parts the
// parts.
struct Term {
    parts: Vec<Part>,
    place: Place,
    // Whether it ends in a slash.
    closed: bool,
}

// What a name is to have for each term at least, for a quick look at its
// letters. Of a text with slashes that is the last part.
struct Asks {
    // A bit for each letter, and how many of them may be missing.
    terms: Vec<(u32, usize)>,
    // The first terms, a bit each: all of them, those that a name can have,
    // plain words, and those that are looked for in the path.
    all: u64,
    own: u64,
    plain: u64,
    above: u64,
}

impl Asks {
    fn new(words: &[Word], wrong: &[usize], terms: &[Term], loose: bool) -> Self {
        let term = |term: &Term| {
            let (mut bits, mut missing) = (0, 0);
            for piece in term.parts.last().iter().flat_map(|p| &p.pieces) {
                bits |= match piece {
                    Piece::Text(text) => text.chars().fold(0, |bits, c| bits | bit(c)),
                    Piece::Word(i) => words[*i].bits,
                };
                // Only those are changed, by one letter for each mistake.
                missing += match piece {
                    Piece::Word(i) if wrong.contains(i) => words[*i].most,
                    _ => 0,
                };
            }
            (bits, missing)
        };
        let those = |fit: &dyn Fn(&Term) -> bool| {
            let first = terms.iter().take(TEXTS).enumerate();
            first.map(|(t, term)| u64::from(fit(term)) << t).sum()
        };
        Self {
            terms: terms.iter().take(TEXTS).map(term).collect(),
            all: those(&|_| true),
            own: those(&|t| t.place != Place::Path),
            plain: those(&|t| t.place == Place::Name),
            above: those(&|t| loose || t.place != Place::Name),
        }
    }

    // Whether something with these letters may have term `t`.
    fn one(&self, t: usize, has: u32) -> bool {
        let (bits, missing) = self.terms[t];
        few(bits & !has, missing)
    }

    // The terms that something with these letters may have.
    fn may(&self, has: u32) -> u64 {
        let one = |t| u64::from(self.one(t, has)) << t;
        (0..self.terms.len()).map(one).sum()
    }

    // Whether a name with these letters may have all the terms that its path
    // has not, all of them among `own`, and one of its own if any is plain.
    fn fits(&self, has: u32, above: u64, own: u64) -> bool {
        let mut left = self.all & !above;
        if left & !own != 0 {
            return false;
        }
        let some = left & self.plain != 0 || self.plain == 0;
        while left != 0 {
            if !self.one(left.trailing_zeros() as usize, has) {
                return false;
            }
            left &= left - 1;
        }
        some || self.may(has) & own != 0
    }
}

impl Part {
    // What it takes for a name with these near words to have it. One it has
    // as typed stays, inside another word as well, as `voice` is in invoice.
    // `has` are the letters of the name.
    fn fit(&self, name: &str, has: u32, words: &[Word], best: &[Option<Near>]) -> Option<Fit> {
        if self.bits & !has == 0 && self.holds(name, &self.text) {
            return Some(Fit::default());
        }
        if best.is_empty() {
            return None;
        }
        let (mut fit, mut text) = (Fit::default(), String::new());
        for piece in &self.pieces {
            text += match piece {
                Piece::Text(text) => text,
                Piece::Word(i) if name.contains(&words[*i].text) => &words[*i].text,
                Piece::Word(i) => {
                    let near = best[*i].as_ref()?;
                    fit.mistakes += near.mistakes;
                    fit.first += usize::from(near.first);
                    fit.ones += usize::from(near.one);
                    fit.changes.push((*i, near.text.to_owned()));
                    near.text
                }
            };
        }
        (!fit.changes.is_empty() && self.holds(name, &Finder::new(&text))).then_some(fit)
    }

    fn holds(&self, name: &str, text: &Finder<'_>) -> bool {
        let (name, find, text) = (name.as_bytes(), text, text.needle());
        match (self.begins, self.ends) {
            (false, false) => find.find(name).is_some(),
            (true, false) => name.starts_with(text),
            (false, true) => name.ends_with(text),
            (true, true) => name == text,
        }
    }
}

// The words to change for a name or a path to have some text, and how good
// that is. The best comes first, and that without any before all.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Fit {
    mistakes: usize,
    // How many first letters are others.
    first: usize,
    // Of how many words a name has more than one.
    ones: usize,
    changes: Vec<(usize, String)>,
}

impl Fit {
    fn cost(&self) -> [usize; 3] {
        [self.mistakes, self.first, self.ones]
    }

    fn add(&mut self, other: &Fit) {
        self.mistakes += other.mistakes;
        self.first += other.first;
        self.ones += other.ones;
        self.changes.extend_from_slice(&other.changes);
    }
}

// What is to stand for each word, or none where it stays as typed, and how
// good that is.
type Ways = HashMap<Vec<Option<String>>, Way>;

struct Way {
    mistakes: usize,
    first: usize,
    // Whether some plain word is only in the folder's path.
    above: bool,
    // In the name of fewest.
    ones: usize,
    // How many names it finds.
    times: usize,
}

impl Way {
    // The same words changed for other names.
    fn join(&mut self, other: &Way) {
        self.above &= other.above;
        self.ones = self.ones.min(other.ones);
        self.times += other.times;
    }
}

fn add(ways: &mut Ways, texts: Vec<Option<String>>, way: Way) {
    let Some(all) = ways.get_mut(&texts) else {
        ways.insert(texts, way);
        return;
    };
    all.join(&way);
}

// What names say of the words typed: which of them begin a word of any name,
// and what can stand for them.
struct Seen {
    known: Vec<bool>,
    ways: Ways,
}

impl Query {
    /// What a query that found nothing may have meant: close matches, or
    /// those of a query with the typing mistakes put right.
    pub fn meant(
        &self,
        snapshot: Arc<Snapshot>,
        cancel: impl Fn() -> bool + Sync,
    ) -> Option<Results> {
        self.meant_again(&mut None, snapshot, cancel)
    }

    /// The same for a query that may have been asked before. `right` keeps
    /// the query without its mistakes, or that there is none, once that was
    /// looked for, which takes longest.
    pub fn meant_again(
        &self,
        right: &mut Option<Option<String>>,
        snapshot: Arc<Snapshot>,
        cancel: impl Fn() -> bool + Sync,
    ) -> Option<Results> {
        // One form of it, or all of the search is built again for each.
        let cancel: &(dyn Fn() -> bool + Sync) = &cancel;
        let close = self.loosely(snapshot.clone(), cancel);
        // One mistyped word is by chance the starts of words in some names,
        // as `strign` is of stripIgnoredCharacters. What finds more is meant.
        if close.is_some() && !self.is_one_word() {
            return close;
        }
        let found = match right {
            Some(text) => text
                .as_ref()
                .and_then(|text| self.search_as(text, snapshot, cancel)),
            None => {
                let found = self.corrected(snapshot, cancel);
                if !cancel() {
                    let shown = found.as_ref().and_then(|f| f.corrected.as_ref());
                    *right = Some(shown.map(|c| c.shown.clone()));
                }
                found
            }
        };
        match (found, close) {
            (Some(found), Some(close)) if found.total < close.total => Some(close),
            (found, close) => found.or(close),
        }
    }

    fn is_one_word(&self) -> bool {
        let typed = syntax::typed(&self.text, self.kind == Some(Kind::Folder));
        typed.is_some_and(|all| all.iter().filter(|t| t.place == Place::Name).count() == 1)
    }

    // Whether its close matches have some of the words in the folder's path.
    fn reads_paths(&self) -> bool {
        syntax::parse_loose(&self.text, self.kind == Some(Kind::Folder))
            .is_some_and(|(words, _)| (2..=16).contains(&words.len()))
    }

    /// Search with the words changed that no name has to the nearest that
    /// some name has, or some folder in the path. All else in the query holds
    /// as it is. None where that finds nothing either.
    pub fn corrected(
        &self,
        snapshot: Arc<Snapshot>,
        cancel: impl Fn() -> bool + Sync,
    ) -> Option<Results> {
        let cancel: &(dyn Fn() -> bool + Sync) = &cancel;
        // Another program is told of no word outside its folders.
        if !self.within.is_empty() {
            return None;
        }
        let typed: Vec<char> = self.text.chars().collect();
        let mut texts = syntax::typed(&self.text, self.kind == Some(Kind::Folder))?;
        let (mut words, mut terms) = words_typed(&typed, &texts);
        let paths = terms.iter().filter(|t| t.place != Place::Name);
        let many = terms.len() > TEXTS && terms.iter().any(|t| t.place != Place::Name);
        if many || words.len() > WORDS || paths.map(|t| t.parts.len()).sum::<usize>() > PARTS {
            // Those of names alone may be few enough.
            texts.retain(|t| t.place == Place::Name);
            (words, terms) = words_typed(&typed, &texts);
        }
        if words.is_empty() || words.len() > WORDS {
            return None;
        }
        let mut rest = typed.clone();
        texts.into_iter().for_each(|t| rest[t.at].fill(' '));
        let rest = Rest::new(self, &rest.into_iter().collect::<String>(), &snapshot)?;
        let seen = near(self, &words, &terms, &rest, &snapshot, cancel)?;
        // A word that some name has is not wrong.
        let wrong = |texts: &[Option<String>]| {
            let mut changed = seen.known.iter().zip(texts).filter(|(_, t)| t.is_some());
            changed.clone().count() <= WRONG && changed.all(|(known, _)| !known)
        };
        let mut ways: Vec<_> = seen.ways.iter().filter(|(t, _)| wrong(t)).collect();
        ways.sort_unstable_by_key(|(texts, w)| {
            (
                w.mistakes,
                w.first,
                w.above,
                w.ones,
                Reverse(w.times),
                *texts,
            )
        });
        let with = |texts: &[Option<String>]| {
            let mut text = String::new();
            let mut from = 0;
            for (word, right) in words.iter().zip(texts) {
                if let Some(right) = right {
                    text.extend(&typed[from..word.at.start]);
                    text.push_str(right);
                    from = word.at.end;
                }
            }
            text.extend(&typed[from..]);
            text
        };
        ways.iter().take(TRIES).find_map(|(texts, _)| {
            let mut found = self.search_as(&with(texts), snapshot.clone(), cancel)?;
            // Shown with the accents it has in the best of what it finds.
            if !found.hits.is_empty() {
                let (folder, e) = found.row(0);
                // Its name first, then the folders it is in.
                let path = folder.path().join(&*folder.name(e));
                let names: Vec<_> = path.iter().rev().map(|n| n.to_string_lossy()).collect();
                let spelled = |text: &Option<String>| Some(spelled(&names, text.as_deref()?));
                let shown = with(&texts.iter().map(spelled).collect::<Vec<_>>());
                found.corrected.as_mut()?.shown = shown.trim().into();
            }
            Some(found)
        })
    }

    /// Search for `text`, which `corrected` chose, instead, or for its close
    /// matches with some words in the folder's path. None where that finds
    /// nothing.
    pub fn search_as(
        &self,
        text: &str,
        snapshot: Arc<Snapshot>,
        cancel: impl Fn() -> bool + Sync,
    ) -> Option<Results> {
        let cancel: &(dyn Fn() -> bool + Sync) = &cancel;
        let query = Query {
            text: text.into(),
            // Not looking into files or pictures.
            inside: false,
            pictures: false,
            ..self.clone()
        };
        let mut found = query.search(snapshot.clone(), cancel)?;
        if found.total == 0 && query.reads_paths() {
            found = query.loosely(snapshot, cancel)?;
        }
        found.loose = true;
        found.corrected = Some(Corrected {
            typed: self.text.trim().into(),
            shown: text.trim().into(),
        });
        (found.total > 0).then_some(found)
    }
}

// The folded word `text` with its accents, as a word in one of `names` begins
// with it, or itself.
fn spelled(names: &[Cow<'_, str>], text: &str) -> String {
    let mut runs = names
        .iter()
        .flat_map(|name| name.split(|c| !letter(c) && !is_mark(c)));
    let found = runs.find_map(|run| {
        // The most of it, or a mark at the end would be lost.
        let ends = run.char_indices().map(|(at, c)| at + c.len_utf8());
        let same = |end: &usize| fold(&run[..*end]) == text;
        ends.rev().find(same).map(|end| canonical(&run[..end]))
    });
    found.unwrap_or_else(|| text.into())
}

// The words that may have mistakes in them, in the order they stand, and what
// each text is made of.
fn words_typed(typed: &[char], texts: &[syntax::Typed]) -> (Vec<Word>, Vec<Term>) {
    let mut words = vec![];
    let is_word = |c: char| letter(c) || is_mark(c);
    let mut pieces = |part: Range<usize>| {
        let mut end = part.start;
        let parts = typed[part].chunk_by(|a, b| is_word(*a) == is_word(*b));
        let piece = |part: &[char]| {
            let at = end..end + part.len();
            end = at.end;
            match Word::new(typed, at) {
                Some(word) => words.push(word),
                None => return Piece::Text(fold(&part.iter().collect::<String>())),
            }
            Piece::Word(words.len() - 1)
        };
        parts.map(piece).collect()
    };
    let slash = |at: &usize| std::path::is_separator(typed[*at]);
    let term = |text: &syntax::Typed| {
        let closed = text.at.len() > 1 && slash(&(text.at.end - 1));
        let end = text.at.end - usize::from(closed);
        let (mut parts, mut from) = (vec![], text.at.start);
        loop {
            let to = (from..end).find(slash).unwrap_or(end);
            let text = fold(&typed[from..to].iter().collect::<String>());
            parts.push(Part {
                pieces: pieces(from..to),
                bits: text.bytes().fold(0, |bits, b| bits | 1 << (b & 31)),
                text: Finder::new(&text).into_owned(),
                begins: !parts.is_empty(),
                ends: to < end || closed,
            });
            if to == end {
                break;
            }
            from = to + 1;
        }
        Term {
            parts,
            place: text.place,
            closed,
        }
    };
    let terms = texts.iter().map(term).collect();
    (words, terms)
}

// Note what a run is to the words that no name has, where that is nearer than
// what the name had before.
fn nearest<'a>(best: &mut Vec<Option<Near<'a>>>, words: &[Word], wrong: &[usize], run: &Run<'a>) {
    for i in wrong {
        if let Some(near) = words[*i].near(run) {
            best.resize_with(words.len(), || None);
            if best[*i].as_ref().is_none_or(|b| near < *b) {
                best[*i] = Some(near);
            }
        }
    }
}

// Do some work for every block at once, or say that it was given up.
fn each_block<R: Send>(
    data: &Snapshot,
    cancel: &(dyn Fn() -> bool + Sync),
    look: impl Fn(usize) -> R + Sync,
) -> Option<Vec<R>> {
    let given_up = AtomicBool::new(false);
    let share = |shelves: &Range<usize>| -> Vec<R> {
        let mut all = vec![];
        for shelf in shelves.clone() {
            if given_up.load(Ordering::Relaxed) || cancel() {
                given_up.store(true, Ordering::Relaxed);
                break;
            }
            all.push(look(shelf));
        }
        all
    };
    let threads = system::cores();
    let count = data.shelves.len();
    let size = count / (threads * 4) + 1;
    let shares: Vec<_> = (0..count)
        .step_by(size)
        .map(|from| from..(from + size).min(count))
        .collect();
    let all = system::spread(&shares, threads, share);
    (!given_up.into_inner()).then(|| all.into_iter().flatten().collect())
}

// Whether each word begins one in some name, wherever that is.
fn known(words: &[Word], data: &Snapshot, cancel: &(dyn Fn() -> bool + Sync)) -> Option<Vec<bool>> {
    let all: Vec<_> = words
        .iter()
        .map(|word| {
            let text = word.text.as_bytes();
            let needs = Needs::of(std::iter::once(text));
            (word, Finder::new(text), needs, AtomicBool::new(false))
        })
        .collect();
    each_block(data, cancel, |shelf| {
        let block = &data.shelves[shelf].block;
        for (word, finder, needs, known) in &all {
            if known.load(Ordering::Relaxed) || !needs.may_be_in(block) {
                continue;
            }
            let mut live = None;
            holding(block, 0..block.entries.len(), finder, |ei| {
                if known.load(Ordering::Relaxed) {
                    return;
                }
                let e = &block.entries[ei];
                let start = e.start as usize;
                let name = &block.names[start..start + e.len()];
                runs(
                    name,
                    |has: u32| word.bits & !has == 0,
                    |at| capital(block, e, at),
                    |run| {
                        let mut live = || {
                            let live = live.get_or_insert_with(|| data.live(shelf, None));
                            live.binary_search(&block.holder(ei)).is_ok()
                        };
                        if run.text.starts_with(&word.text) && live() {
                            known.store(true, Ordering::Relaxed);
                        }
                    },
                );
            });
        }
    })?;
    Some(all.into_iter().map(|w| w.3.into_inner()).collect())
}

// Whether a capital starts a word there, between two letters of a name.
fn capital(block: &Block, e: &Entry, at: usize) -> bool {
    e.case() == MASK && starts_word(block.names.as_bytes(), e, at)
}

// What there is in names for the words typed, in those that all else in the
// query fits.
fn near(
    query: &Query,
    words: &[Word],
    terms: &[Term],
    rest: &Rest,
    data: &Snapshot,
    cancel: &(dyn Fn() -> bool + Sync),
) -> Option<Seen> {
    let known = known(words, data, cancel)?;
    // Only these can be changed, so nothing else is compared.
    let wrong: Vec<usize> = (0..words.len()).filter(|i| !known[*i]).collect();
    if wrong.is_empty() {
        return None;
    }
    let given_up = AtomicBool::new(false);
    // Paths take time, and mostly no term is looked for there.
    let loose = query.reads_paths();
    let deep = loose || terms.iter().any(|t| t.place != Place::Name);
    let asks = Asks::new(words, &wrong, terms, loose);
    let look = |shelf: usize| {
        let mut seen = Seen {
            known: vec![false; words.len()],
            ways: Ways::new(),
        };
        let block = &*data.shelves[shelf].block;
        let mut trail = deep.then(|| Trail::new(block, words, &wrong, terms, &asks, loose));
        for i in data.live(shelf, query.scope.as_deref()) {
            if let Some(trail) = &mut trail {
                trail.go_to(i);
                trail.tell(&mut seen.known);
            }
            let above = trail.as_ref().map_or(0, Trail::may);
            let f = Folder { block, index: i };
            let first = block.range(i).start;
            let mut here = None;
            // The last way found here. All names may be found so because of
            // the folder.
            let mut last: Option<(Vec<Option<String>>, Way)> = None;
            for (n, e) in f.entries().iter().enumerate() {
                if n % 1024 == 0 && (given_up.load(Ordering::Relaxed) || cancel()) {
                    given_up.store(true, Ordering::Relaxed);
                    return seen;
                }
                if query.kind.is_some_and(|k| k != e.kind()) {
                    continue;
                }
                let name = f.folded(e);
                let has = letters(name.as_bytes());
                // First by what the path may have, then by what it has.
                if !asks.fits(has, above, asks.own) {
                    continue;
                }
                let mut changed = false;
                if let Some(trail) = &mut trail {
                    let (above, own) = trail.compare();
                    if !asks.fits(has, above, own) {
                        continue;
                    }
                    changed = trail.changes();
                }
                let mut best: Vec<Option<Near>> = vec![];
                let may = |has: u32| wrong.iter().any(|i| words[*i].may_be_in(has));
                if may(has) {
                    let starts = |at| capital(block, e, at);
                    runs(name, may, starts, |run| {
                        nearest(&mut best, words, &wrong, &run)
                    });
                }
                if best.is_empty() && !changed {
                    continue;
                }
                let folder = e.kind() == Kind::Folder;
                let Some((texts, way)) = has_all(name, folder, words, terms, &best, trail.as_ref())
                else {
                    continue;
                };
                let at = *here.get_or_insert_with(|| rest.at(block, i));
                if !rest.fits(at, block, first + n) {
                    continue;
                }
                match &mut last {
                    Some((same, all)) if *same == texts => all.join(&way),
                    _ => {
                        if let Some((texts, way)) = last.replace((texts, way)) {
                            add(&mut seen.ways, texts, way);
                        }
                    }
                }
            }
            if let Some((texts, way)) = last {
                add(&mut seen.ways, texts, way);
            }
        }
        seen
    };
    let parts = each_block(data, cancel, look)?;
    let mut all = Seen {
        known,
        ways: Ways::new(),
    };
    for part in parts {
        for (all, known) in all.known.iter_mut().zip(part.known) {
            *all |= known;
        }
        for (texts, way) in part.ways {
            add(&mut all.ways, texts, way);
        }
    }
    (!given_up.into_inner()).then_some(all)
}

// What to change for a name to have all the terms, some in the path of its
// folder. Nothing where it has them as typed or some not at all.
fn has_all(
    name: &str,
    folder: bool,
    words: &[Word],
    terms: &[Term],
    best: &[Option<Near>],
    trail: Option<&Trail>,
) -> Option<(Vec<Option<String>>, Way)> {
    let mut all = Fit::default();
    let has = letters(name.as_bytes());
    let (mut above, mut own) = (false, false);
    for (t, term) in terms.iter().enumerate() {
        let part = term.parts.last()?;
        let here = match term.place {
            Place::Path => None,
            Place::Name => part.fit(name, has, words, best),
            // Of a folder only, if a slash comes after it.
            Place::Whole if term.closed && !folder => None,
            Place::Whole => trail
                .and_then(|trail| trail.head(t))
                .cloned()
                .and_then(|mut fit| {
                    fit.add(&part.fit(name, has, words, best)?);
                    Some(fit)
                }),
        };
        let there = trail.and_then(|trail| trail.fit(t));
        // The name first where both do as well.
        if let Some(there) = there
            && here.as_ref().is_none_or(|here| there.cost() < here.cost())
        {
            above |= term.place == Place::Name;
            all.add(there);
            continue;
        }
        own = true;
        all.add(&here?);
    }
    // Close matches have at least one in the name.
    if all.changes.is_empty() || above && !own {
        return None;
    }
    let mut texts = vec![None; words.len()];
    for (i, text) in all.changes {
        texts[i] = Some(text);
    }
    let way = Way {
        mistakes: all.mistakes,
        first: all.first,
        above,
        ones: all.ones,
        times: 1,
    };
    Some((texts, way))
}
