//! What was meant where nothing has what was typed: words with a mistake or
//! two in them are changed to the nearest ones that names have. Words left
//! out or in quotes, filters, patterns, paths and numbers stay as they are.
use crate::{
    folders::Folder,
    index::{Snapshot, fold, is_mark},
    search::{Corrected, Query, Results},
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
/// How many ways to put one word right are kept, best first, and how many
/// queries are tried in all.
const WAYS: usize = 8;
const TRIES: usize = 12;

// Whether it is in a word that is spelled letter by letter. In Chinese,
// Japanese and Korean one other sign is another word.
fn letter(c: char) -> bool {
    c.is_ascii_alphabetic()
        || c.is_alphabetic()
            && !matches!(c, '\u{1100}'..='\u{11ff}' | '\u{2e80}'..='\u{abff}' | '\u{ac00}'..='\u{d7ff}'
                | '\u{f900}'..='\u{faff}' | '\u{ff66}'..='\u{ffdc}' | '\u{20000}'..)
}

// A bit for each letter a word has, some of which share one. An edit changes
// two of them at most.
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

    // The mistakes that make `other` this word, if they are few enough.
    fn mistakes(&self, other: &Run) -> Option<usize> {
        if other.len.abs_diff(self.letters.len()) > self.most
            || (other.bits ^ self.bits).count_ones() as usize > 2 * self.most
        {
            return None;
        }
        let mut letters = ['\0'; LONGEST + 2];
        for (to, c) in letters.iter_mut().zip(other.text.chars()) {
            *to = c;
        }
        let other = &letters[..other.len];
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

// Letters in a row in a name, as many as a word has at least.
struct Run<'a> {
    text: &'a str,
    len: usize,
    bits: u32,
}

fn runs<'a>(name: &'a str, mut each: impl FnMut(Run<'a>)) {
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
        let (text, len) = (&name[from..at], at - from);
        at += 1;
        if len < SHORTEST {
            continue;
        }
        if plain {
            each(Run { text, len, bits });
            continue;
        }
        for text in text.split(|c| !letter(c)) {
            let (len, bits) = text
                .chars()
                .fold((0, 0), |(n, bits), c| (n + 1, bits | bit(c)));
            if len >= SHORTEST {
                each(Run { text, len, bits });
            }
        }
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

// What names say of one word: whether any has a word that begins with it, and
// those near it, each with its mistakes and how often it is there.
#[derive(Default)]
struct Seen {
    known: bool,
    near: HashMap<String, (usize, usize)>,
}

impl Seen {
    fn add(&mut self, text: &str, mistakes: usize, times: usize) {
        match self.near.get_mut(text) {
            Some((_, n)) => *n += times,
            None => drop(self.near.insert(text.to_owned(), (mistakes, times))),
        }
    }
}

// One way to have a word: as typed, or what is to stand for it.
#[derive(Clone)]
struct Way {
    text: Option<String>,
    mistakes: usize,
    // Whether the first letter is another.
    first: bool,
    times: usize,
}

// The best first, and always in the same order.
fn ways(word: &Word, seen: Seen) -> Vec<Way> {
    let mut all: Vec<_> = seen.near.into_iter().collect();
    all.sort_unstable_by(|(a, (n, times)), (b, (m, often))| {
        let other = |text: &str| !text.starts_with(word.letters[0]);
        (n, other(a), Reverse(times), a).cmp(&(m, other(b), Reverse(often), b))
    });
    all.truncate(WAYS);
    all.into_iter()
        .map(|(text, (mistakes, times))| Way {
            first: !text.starts_with(word.letters[0]),
            text: Some(text),
            mistakes,
            times,
        })
        .collect()
}

impl Query {
    /// What a query that found nothing may have meant: close matches, or
    /// else those of a query with the typing mistakes put right.
    pub fn meant(
        &self,
        snapshot: Arc<Snapshot>,
        cancel: impl Fn() -> bool + Sync,
    ) -> Option<Results> {
        self.loosely(snapshot.clone(), &cancel)
            .or_else(|| self.corrected(snapshot, cancel))
    }

    /// Search with the words changed that no name has to the nearest that
    /// some name has. All else in the query holds as it is. None where that
    /// finds nothing either.
    pub fn corrected(
        &self,
        snapshot: Arc<Snapshot>,
        cancel: impl Fn() -> bool + Sync,
    ) -> Option<Results> {
        let typed: Vec<char> = self.text.chars().collect();
        let words = self.words_typed(&typed)?;
        let seen = self.near(&words, &snapshot, &cancel)?;
        let mut wrong = vec![];
        for (word, seen) in words.into_iter().zip(seen) {
            if seen.known {
                continue;
            }
            let mut ways = ways(&word, seen);
            // Inside other words it may be as it is, as `voice` is in invoice.
            let alone = Query {
                text: word.text.clone(),
                ..self.names_only()
            };
            if alone.search(snapshot.clone(), &cancel)?.total > 0 {
                let way = Way {
                    text: None,
                    mistakes: 0,
                    first: false,
                    times: usize::MAX,
                };
                ways.insert(0, way);
            }
            wrong.push((word.at, ways));
        }
        if wrong.is_empty() || wrong.len() > WRONG {
            return None;
        }
        for picked in choices(&wrong) {
            let mut text = String::new();
            let mut from = 0;
            for ((at, _), way) in wrong.iter().zip(picked) {
                if let Some(right) = &way.text {
                    text.extend(&typed[from..at.start]);
                    text.push_str(right);
                    from = at.end;
                }
            }
            text.extend(&typed[from..]);
            if let Some(found) = self.search_as(&text, snapshot.clone(), &cancel) {
                return Some(found);
            }
            if cancel() {
                return None;
            }
        }
        None
    }

    /// Search for `text`, which `corrected` chose, instead. None where that
    /// finds nothing.
    pub fn search_as(
        &self,
        text: &str,
        snapshot: Arc<Snapshot>,
        cancel: impl Fn() -> bool + Sync,
    ) -> Option<Results> {
        let query = Query {
            text: text.into(),
            ..self.names_only()
        };
        let mut found = query.search(snapshot, cancel)?;
        found.loose = true;
        found.corrected = Some(Corrected {
            typed: self.text.trim().into(),
            shown: text.trim().into(),
        });
        (found.total > 0).then_some(found)
    }

    // The same, looking into no files or pictures.
    fn names_only(&self) -> Query {
        Query {
            inside: false,
            pictures: false,
            ..self.clone()
        }
    }

    // The words that may have mistakes in them, in the order they stand.
    fn words_typed(&self, typed: &[char]) -> Option<Vec<Word>> {
        // Another program is told of no word outside its folders.
        if !self.within.is_empty() {
            return None;
        }
        let folders = self.kind == Some(crate::index::Kind::Folder);
        let mut words = vec![];
        for all in syntax::plain_words(&self.text, folders)? {
            let mut from = all.start;
            for part in typed[all].split(|c| !letter(*c) && !is_mark(*c)) {
                let at = from..from + part.len();
                from = at.end + 1;
                words.extend(Word::new(typed, at));
            }
        }
        (!words.is_empty()).then_some(words)
    }

    // What the names say of each word.
    fn near(
        &self,
        words: &[Word],
        data: &Snapshot,
        cancel: &(impl Fn() -> bool + Sync),
    ) -> Option<Vec<Seen>> {
        let given_up = AtomicBool::new(false);
        let look = |shelves: &Range<usize>| {
            let mut seen: Vec<Seen> = words.iter().map(|_| Seen::default()).collect();
            for shelf in shelves.clone() {
                let block = &data.shelves[shelf].block;
                let live = data.live(shelf, None);
                let within = self.scope.as_deref().map(|s| data.live(shelf, Some(s)));
                for i in live {
                    let within = within.as_ref().is_none_or(|w| w.binary_search(&i).is_ok());
                    let f = Folder { block, index: i };
                    for (n, e) in f.entries().iter().enumerate() {
                        if n % 1024 == 0 && (given_up.load(Ordering::Relaxed) || cancel()) {
                            given_up.store(true, Ordering::Relaxed);
                            return seen;
                        }
                        // A word is known wherever it is, but what takes its
                        // place has to be where it is looked for.
                        let wanted = within && self.kind.is_none_or(|k| k == e.kind());
                        runs(f.folded(e), |run| {
                            for (word, seen) in words.iter().zip(&mut seen) {
                                if run.text.starts_with(&word.text) {
                                    seen.known = true;
                                } else if wanted && let Some(n) = word.mistakes(&run) {
                                    seen.add(run.text, n, 1);
                                }
                            }
                        });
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
        let mut all: Vec<Seen> = words.iter().map(|_| Seen::default()).collect();
        for part in system::spread(&shares, threads, look) {
            for (all, seen) in all.iter_mut().zip(part) {
                all.known |= seen.known;
                for (text, (mistakes, times)) in seen.near {
                    all.add(&text, mistakes, times);
                }
            }
        }
        (!given_up.into_inner()).then_some(all)
    }
}

// The ways to have all the words, one for each, best first. Not all as typed,
// which found nothing.
fn choices(wrong: &[(Range<usize>, Vec<Way>)]) -> Vec<Vec<&Way>> {
    let mut all: Vec<Vec<&Way>> = vec![vec![]];
    for (_, ways) in wrong {
        let longer = |picked: &Vec<_>| {
            let with = |way| picked.iter().copied().chain([way]).collect();
            ways.iter().map(with).collect::<Vec<_>>()
        };
        all = all.iter().flat_map(longer).collect();
    }
    all.retain(|picked| picked.iter().any(|w| w.text.is_some()));
    // One that is common does not make up for one that is not.
    all.sort_by_key(|picked| {
        let sum = |of: fn(&Way) -> usize| picked.iter().map(|w| of(w)).sum::<usize>();
        let rarest = picked.iter().map(|w| w.times).min();
        (
            sum(|w| w.mistakes),
            sum(|w| w.first.into()),
            Reverse(rarest),
        )
    });
    all.truncate(TRIES);
    all
}
