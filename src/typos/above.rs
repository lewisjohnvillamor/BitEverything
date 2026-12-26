//! What the folders of a path have of the words typed.
use super::{Asks, Fit, Near, TEXTS, Term, Word, letters, nearest, runs};
use crate::{
    folders::{Block, Paths},
    index::fold,
    syntax::{Place, SLASH},
};
use std::{borrow::Cow, rc::Rc};

/// The paths of a block's folders in turn. Of a folder in it nothing is
/// compared again for those beneath it, and nothing at all before it is asked.
pub struct Trail<'a> {
    words: &'a [Word],
    // The ones that no name has.
    wrong: &'a [usize],
    terms: &'a [Term],
    asks: &'a Asks,
    // Whether close matches have plain words in the path.
    loose: bool,
    walk: Paths<'a>,
    // How many paths were taken in, and the last of them.
    taken: usize,
    path: Vec<u8>,
    before: Vec<u8>,
    steps: Vec<Step>,
    // What was compared, of the first steps.
    seen: Vec<Seen>,
    // Whether all that is asked of the last path was compared, the terms it
    // has then, those a name in it can have, and whether a word is changed
    // for some.
    ready: bool,
    has: u64,
    own: u64,
    changes: bool,
    // For each term, what it takes for the path to end with all of it but the
    // last part, which a name can have.
    heads: Vec<Option<Fit>>,
}

// One folder of the path.
struct Step {
    // Where its name ends.
    end: usize,
    // The letters of its name, as `bits` has them.
    bits: u32,
    // The words that begin one in it or in a folder above, a bit each.
    known: u32,
    // The terms that it or a folder above may have, going by the letters.
    may: u64,
}

// What the name of a folder was compared for.
struct Seen {
    // The terms and parts of them it has.
    parts: Vec<(usize, usize, Fit)>,
    // For each term, what it takes for the path up to here to have it.
    fits: Rc<[Option<Fit>]>,
}

impl<'a> Trail<'a> {
    pub fn new(
        block: &'a Block,
        words: &'a [Word],
        wrong: &'a [usize],
        terms: &'a [Term],
        asks: &'a Asks,
        loose: bool,
    ) -> Self {
        Self {
            words,
            wrong,
            terms,
            asks,
            loose,
            walk: block.paths(),
            taken: 0,
            path: vec![],
            before: vec![],
            steps: vec![],
            seen: vec![],
            ready: false,
            has: 0,
            own: 0,
            changes: false,
            heads: vec![],
        }
    }

    /// Go on to folder `i` of the block.
    pub fn go_to(&mut self, i: usize) {
        while self.taken <= i {
            self.next();
        }
    }

    /// Note the words that begin one in the path.
    pub fn tell(&self, known: &mut [bool]) {
        let bits = self.steps.last().map_or(0, |s| s.known);
        if bits != 0 {
            for (i, known) in known.iter_mut().enumerate() {
                *known |= bits >> i & 1 != 0;
            }
        }
    }

    /// The terms that the path may have, a bit each.
    pub fn may(&self) -> u64 {
        self.steps.last().map_or(0, |s| s.may)
    }

    /// The ones it has, and the ones that a name in it can have. From here on
    /// `fit`, `head` and `changes` tell of it.
    pub fn compare(&mut self) -> (u64, u64) {
        if self.ready {
            return (self.has, self.own);
        }
        for i in self.seen.len()..self.steps.len() {
            let seen = self.look(i);
            self.seen.push(seen);
        }
        let head = |(t, term): (usize, &Term)| {
            let whole = term.place == Place::Whole;
            whole.then(|| self.ends_with(self.seen.len(), t, term.parts.len() - 1))?
        };
        if self.asks.own != self.asks.plain {
            self.heads = self.terms.iter().enumerate().map(head).collect();
        }
        let fits = self.seen.last().map_or(&[][..], |s| &s.fits);
        let has = |fits: &[Option<Fit>]| {
            let bits = fits.iter().take(TEXTS).enumerate();
            bits.map(|(t, fit)| u64::from(fit.is_some()) << t)
                .sum::<u64>()
        };
        (self.has, self.own) = (has(fits), self.asks.plain | has(&self.heads));
        let mut all = fits.iter().chain(&self.heads).flatten();
        self.changes = all.any(|fit| !fit.changes.is_empty());
        self.ready = true;
        (self.has, self.own)
    }

    /// What it takes for the path to have term `t`.
    pub fn fit(&self, t: usize) -> Option<&Fit> {
        self.seen.last()?.fits[t].as_ref()
    }

    /// The same for all of it but its last part, right before a name.
    pub fn head(&self, t: usize) -> Option<&Fit> {
        self.heads.get(t)?.as_ref()
    }

    /// Whether the path has some term with a word of it changed.
    pub fn changes(&self) -> bool {
        self.changes
    }

    fn next(&mut self) {
        self.before.clone_from(&self.path);
        let mut shared = self.walk.next_into(&mut self.path);
        if shared == 0 {
            // One written out whole still begins as the last one did.
            let both = self.before.iter().zip(&self.path);
            shared = both.take_while(|(a, b)| a == b).count();
        }
        self.taken += 1;
        self.ready = false;
        // A folder both paths go through ends within what they share.
        let slash = |at: usize| self.path.get(at).is_none_or(|b| *b == SLASH as u8);
        while (self.steps.last())
            .is_some_and(|s| s.end > shared || s.end == shared && !slash(shared))
        {
            self.steps.pop();
        }
        self.seen.truncate(self.steps.len());
        let mut from = self.steps.last().map_or(0, |s| s.end + 1);
        while from < self.path.len() {
            let rest = &self.path[from..];
            let len = rest.iter().position(|b| *b == SLASH as u8);
            let end = from + len.unwrap_or(rest.len());
            let step = self.step(from, end);
            self.steps.push(step);
            from = end + 1;
        }
    }

    // The folder named there.
    fn step(&self, from: usize, end: usize) -> Step {
        // Small and capital letters have the same bits.
        let mut has = letters(&self.path[from..end]);
        if has == !0 {
            named(&self.path[from..end], |name, _| {
                has = letters(name.as_bytes())
            });
        }
        let (mut known, may) = self.steps.last().map_or((0, 0), |s| (s.known, s.may));
        let words = self.words;
        let any = |has: u32| self.wrong.iter().any(|i| words[*i].bits & !has == 0);
        if any(has) {
            named(&self.path[from..end], |name, starts| {
                runs(name, any, starts, |run| {
                    for i in self.wrong {
                        known |= u32::from(run.text.starts_with(&words[*i].text)) << i;
                    }
                });
            });
        }
        let may = may | self.asks.above & self.asks.may(has);
        Step {
            end,
            bits: has,
            known,
            may,
        }
    }

    // What folder `i` of the path has, once those above it were looked at.
    fn look(&self, i: usize) -> Seen {
        let (words, terms, has) = (self.words, self.terms, self.steps[i].bits);
        let from = i
            .checked_sub(1)
            .map_or(0, |above| self.steps[above].end + 1);
        let mut parts = vec![];
        named(&self.path[from..self.steps[i].end], |name, starts| {
            let mut best: Vec<Option<Near>> = vec![];
            let any = |has: u32| self.wrong.iter().any(|i| words[*i].may_be_in(has));
            if any(has) {
                runs(name, any, starts, |run| {
                    nearest(&mut best, words, self.wrong, &run);
                });
            }
            for (t, term) in terms.iter().enumerate() {
                if term.place == Place::Name && !self.loose {
                    continue;
                }
                for (p, part) in term.parts.iter().enumerate() {
                    if let Some(fit) = part.fit(name, has, words, &best) {
                        parts.push((t, p, fit));
                    }
                }
            }
        });
        let above = self.seen.last();
        let above = above.map_or_else(|| vec![None; terms.len()].into(), |s| s.fits.clone());
        // Copied for the first change, and then its own.
        let mut own: Option<Vec<Option<Fit>>> = None;
        for (t, p, fit) in &parts {
            // The last part is in this folder, and those before it above.
            let last = terms[*t].parts.len() - 1;
            if *p != last || above[*t].as_ref().is_some_and(|before| before <= fit) {
                continue;
            }
            let Some(mut all) = self.ends_with(i, *t, last) else {
                continue;
            };
            all.add(fit);
            if above[*t].as_ref().is_none_or(|before| all < *before) {
                own.get_or_insert_with(|| above.to_vec())[*t] = Some(all);
            }
        }
        Seen {
            parts,
            fits: own.map_or(above, Rc::from),
        }
    }

    // What it takes for the first `upto` folders of the path to end with the
    // first `count` parts of term `t`, one a folder.
    fn ends_with(&self, upto: usize, t: usize, count: usize) -> Option<Fit> {
        let from = upto.checked_sub(count)?;
        let mut all = Fit::default();
        for (p, seen) in self.seen[from..upto].iter().enumerate() {
            // Before the slash that a path begins with there is nothing.
            if p == 0 && self.terms[t].parts[0].text.needle().is_empty() {
                continue;
            }
            let (.., fit) = seen.parts.iter().find(|(i, q, _)| (*i, *q) == (t, p))?;
            all.add(fit);
        }
        Some(all)
    }
}

// Calls `then` with the name of a folder as the index folds it, and with what
// tells whether a word starts at a place in it.
fn named(spelled: &[u8], then: impl FnOnce(&str, &dyn Fn(usize) -> bool)) {
    let mut folded = [0; 256];
    let folded = folded.get_mut(..spelled.len());
    let plain = folded.filter(|_| spelled.is_ascii()).and_then(|to| {
        to.copy_from_slice(spelled);
        to.make_ascii_lowercase();
        std::str::from_utf8(to).ok()
    });
    let name = match plain {
        Some(name) => Cow::Borrowed(name),
        None => Cow::Owned(fold(&String::from_utf8_lossy(spelled))),
    };
    // As in InvoiceList. Only asked between two letters, and names with
    // others than ASCII are not told apart so.
    let capital = |at: usize| spelled.get(at).is_some_and(u8::is_ascii_uppercase);
    let small = |at: usize| spelled.get(at).is_some_and(u8::is_ascii_lowercase);
    let plain = plain.is_some();
    let starts = |at: usize| plain && capital(at) && (!capital(at - 1) || small(at + 1));
    then(&name, &starts);
}
