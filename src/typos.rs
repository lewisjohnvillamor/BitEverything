//! What was meant where nothing has what was typed: words with a mistake or
//! two in them are changed to the nearest ones that names have. Words left
//! out or in quotes, filters, patterns, paths and numbers stay as they are.
use crate::{
    folders::Folder,
    index::{Kind, MASK, Snapshot, canonical, fold, is_mark},
    search::{Corrected, Query, Rest, Results, starts_word},
    syntax, system,
};
use std::{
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

    // What a word of a name is to this one, if that takes few enough mistakes:
    // the word itself, or else without the s of a plural. With any beginning
    // of a longer word, one in four words of five letters that are in no name
    // was changed to one, and mostly to no word at all.
    fn near<'a>(&self, run: &Run<'a>) -> Option<Near<'a>> {
        // Letters it has and the other has not are mistakes.
        if (self.bits & !run.bits).count_ones() as usize > self.most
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
// does. `starts` tells whether one starts there.
fn runs<'a>(name: &'a str, starts: impl Fn(usize) -> bool, mut each: impl FnMut(Run<'a>)) {
    let bytes = name.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let (from, mut bits, mut plain) = (at, 0, true);
        while let Some(b) = bytes.get(at)
            && (b.is_ascii_lowercase() || !b.is_ascii())
        {
            bits |= 1_u32 << (b & 31);
            plain &= b.is_ascii();
            at += 1;
        }
        let end = at;
        at += 1;
        if end - from < SHORTEST {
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

// What is to stand for each word, or none where it stays as typed, and how
// good that is.
type Ways = HashMap<Vec<Option<String>>, Way>;

struct Way {
    mistakes: usize,
    // How many first letters are others.
    first: usize,
    // Of how many words a name has more than one, in the name of fewest.
    ones: usize,
    // How many names it finds.
    times: usize,
}

fn add(ways: &mut Ways, texts: Vec<Option<String>>, way: Way) {
    let Some(all) = ways.get_mut(&texts) else {
        ways.insert(texts, way);
        return;
    };
    all.ones = all.ones.min(way.ones);
    all.times += way.times;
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
        let folders = self.kind == Some(Kind::Folder);
        syntax::plain_words(&self.text, folders).is_some_and(|words| words.len() == 1)
    }

    /// Search with the words changed that no name has to the nearest that
    /// some name has. All else in the query holds as it is. None where that
    /// finds nothing either.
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
        let plain = syntax::plain_words(&self.text, self.kind == Some(Kind::Folder))?;
        let (words, terms) = words_typed(&typed, &plain);
        if words.is_empty() || words.len() > WORDS {
            return None;
        }
        let mut rest = typed.clone();
        plain.into_iter().for_each(|at| rest[at].fill(' '));
        let rest = Rest::new(self, &rest.into_iter().collect::<String>(), &snapshot)?;
        let seen = near(self, &words, &terms, &rest, &snapshot, cancel)?;
        // A word that some name has is not wrong.
        let wrong = |texts: &[Option<String>]| {
            let mut changed = seen.known.iter().zip(texts).filter(|(_, t)| t.is_some());
            changed.clone().count() <= WRONG && changed.all(|(known, _)| !known)
        };
        let mut ways: Vec<_> = seen.ways.iter().filter(|(t, _)| wrong(t)).collect();
        ways.sort_unstable_by_key(|(texts, w)| {
            (w.mistakes, w.first, w.ones, Reverse(w.times), *texts)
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
                let name = folder.name(e);
                let spelled = |text: &Option<String>| Some(spelled(&name, text.as_deref()?));
                let shown = with(&texts.iter().map(spelled).collect::<Vec<_>>());
                found.corrected.as_mut()?.shown = shown.trim().into();
            }
            Some(found)
        })
    }

    /// Search for `text`, which `corrected` chose, instead. None where that
    /// finds nothing.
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
        let mut found = query.search(snapshot, cancel)?;
        found.loose = true;
        found.corrected = Some(Corrected {
            typed: self.text.trim().into(),
            shown: text.trim().into(),
        });
        (found.total > 0).then_some(found)
    }
}

// The folded word `text` with its accents, as a word in `name` begins with it,
// or itself.
fn spelled(name: &str, text: &str) -> String {
    let mut runs = name.split(|c| !letter(c) && !is_mark(c));
    let found = runs.find_map(|run| {
        // The most of it, or a mark at the end would be lost.
        let ends = run.char_indices().map(|(at, c)| at + c.len_utf8());
        let same = |end: &usize| fold(&run[..*end]) == text;
        ends.rev().find(same).map(|end| canonical(&run[..end]))
    });
    found.unwrap_or_else(|| text.into())
}

// The words that may have mistakes in them, in the order they stand, and what
// each plain term is made of.
fn words_typed(typed: &[char], plain: &[Range<usize>]) -> (Vec<Word>, Vec<Vec<Piece>>) {
    let mut words = vec![];
    let is_word = |c: char| letter(c) || is_mark(c);
    let mut pieces = |term: &Range<usize>| {
        let mut end = term.start;
        let parts = typed[term.clone()].chunk_by(|a, b| is_word(*a) == is_word(*b));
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
    let terms = plain.iter().map(&mut pieces).collect();
    (words, terms)
}

// What there is in names for the words typed, in those that all else in the
// query fits.
fn near(
    query: &Query,
    words: &[Word],
    terms: &[Vec<Piece>],
    rest: &Rest,
    data: &Snapshot,
    cancel: &(dyn Fn() -> bool + Sync),
) -> Option<Seen> {
    let given_up = AtomicBool::new(false);
    let none = || Seen {
        known: vec![false; words.len()],
        ways: Ways::new(),
    };
    let look = |shelves: &Range<usize>| {
        let mut seen = none();
        for shelf in shelves.clone() {
            let block = &data.shelves[shelf].block;
            let live = data.live(shelf, None);
            let within = query.scope.as_deref().map(|s| data.live(shelf, Some(s)));
            for i in live {
                let within = within.as_ref().is_none_or(|w| w.binary_search(&i).is_ok());
                let f = Folder { block, index: i };
                let names = block.names.as_bytes();
                let first = block.range(i).start;
                let mut here = None;
                for (n, e) in f.entries().iter().enumerate() {
                    if n % 1024 == 0 && (given_up.load(Ordering::Relaxed) || cancel()) {
                        given_up.store(true, Ordering::Relaxed);
                        return seen;
                    }
                    // A word is known wherever it is, but what takes its
                    // place has to be where it is looked for.
                    let wanted = within && query.kind.is_none_or(|k| k == e.kind());
                    let name = f.folded(e);
                    let mut best: Vec<Option<Near>> = vec![];
                    let starts = |at| e.case() == MASK && starts_word(names, e, at);
                    runs(name, starts, |run| {
                        for (i, word) in words.iter().enumerate() {
                            if run.text.starts_with(&word.text) {
                                seen.known[i] = true;
                            } else if wanted && let Some(near) = word.near(&run) {
                                best.resize_with(words.len(), || None);
                                if best[i].as_ref().is_none_or(|b| near < *b) {
                                    best[i] = Some(near);
                                }
                            }
                        }
                    });
                    if !best.is_empty()
                        && has_all(name, words, terms, &mut best)
                        && rest.fits(
                            *here.get_or_insert_with(|| rest.at(block, i)),
                            block,
                            first + n,
                        )
                    {
                        let changed = || best.iter().flatten();
                        let way = Way {
                            mistakes: changed().map(|b| b.mistakes).sum(),
                            first: changed().filter(|b| b.first).count(),
                            ones: changed().filter(|b| b.one).count(),
                            times: 1,
                        };
                        let text = |b: &Option<Near>| Some(b.as_ref()?.text.to_owned());
                        add(&mut seen.ways, best.iter().map(text).collect(), way);
                    }
                }
            }
        }
        seen
    };
    let threads = system::cores();
    let count = data.shelves.len();
    let size = count / (threads * 4) + 1;
    let shares: Vec<_> = (0..count)
        .step_by(size)
        .map(|from| from..(from + size).min(count))
        .collect();
    let mut all = none();
    for part in system::spread(&shares, threads, look) {
        for (all, known) in all.known.iter_mut().zip(part.known) {
            *all |= known;
        }
        for (texts, way) in part.ways {
            add(&mut all.ways, texts, way);
        }
    }
    (!given_up.into_inner()).then_some(all)
}

// Whether a name has all the terms with these words in them. One it has as
// typed stays, inside another word as well, as `voice` is in invoice.
fn has_all(name: &str, words: &[Word], terms: &[Vec<Piece>], best: &mut [Option<Near>]) -> bool {
    for (word, best) in words.iter().zip(&mut *best) {
        if name.contains(&word.text) {
            *best = None;
        } else if best.is_none() {
            return false;
        }
    }
    best.iter().any(Option::is_some)
        && terms.iter().all(|term| {
            let pieces = term.iter().map(|piece| match piece {
                Piece::Text(text) => text,
                Piece::Word(i) => best[*i].as_ref().map_or(&*words[*i].text, |b| b.text),
            });
            name.contains(&pieces.collect::<String>())
        })
}
