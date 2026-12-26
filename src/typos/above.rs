//! What the folders of a path have of the words typed.
use super::{Fit, Near, Term, Word, bits, nearest, runs};
use crate::{
    folders::{Block, Paths},
    index::fold,
    syntax::{Place, SLASH},
};
use std::{borrow::Cow, rc::Rc};

/// The paths of a block's folders in turn. Of a folder in it nothing is
/// compared again for those beneath it.
pub struct Trail<'a> {
    words: &'a [Word],
    // The ones that no name has.
    wrong: &'a [usize],
    terms: &'a [Term],
    // Whether close matches have plain words in the path.
    loose: bool,
    walk: Paths<'a>,
    // How many paths were taken in, and the last of them.
    taken: usize,
    path: Vec<u8>,
    before: Vec<u8>,
    steps: Vec<Step>,
    // For each term, what it takes for the path to end with all of it but the
    // last part, which a name can have.
    heads: Vec<Option<Fit>>,
}

// One folder of the path.
struct Step {
    // Where its name ends.
    end: usize,
    // The words that begin one in it or in a folder above, a bit each.
    known: u32,
    // The terms and parts of them its name has.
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
        loose: bool,
    ) -> Self {
        Self {
            words,
            wrong,
            terms,
            loose,
            walk: block.paths(),
            taken: 0,
            path: vec![],
            before: vec![],
            steps: vec![],
            heads: vec![],
        }
    }

    /// Go on to folder `i` of the block.
    pub fn go_to(&mut self, i: usize) {
        while self.taken <= i {
            self.next();
        }
        if self.terms.iter().all(|t| t.place != Place::Whole) {
            return;
        }
        let head = |(t, term): (usize, &Term)| {
            let whole = term.place == Place::Whole;
            whole.then(|| self.ends_with(t, term.parts.len() - 1))?
        };
        self.heads = self.terms.iter().enumerate().map(head).collect();
    }

    /// Note the words that begin one in the path.
    pub fn tell(&self, known: &mut [bool]) {
        let bits = self.steps.last().map_or(0, |s| s.known);
        for (i, known) in known.iter_mut().enumerate() {
            *known |= bits >> i & 1 != 0;
        }
    }

    /// What it takes for the path to have term `t`.
    pub fn fit(&self, t: usize) -> Option<&Fit> {
        self.steps.last()?.fits[t].as_ref()
    }

    /// The same for all of it but its last part, right before a name.
    pub fn head(&self, t: usize) -> Option<&Fit> {
        self.heads.get(t)?.as_ref()
    }

    /// Whether the path has some term with a word of it changed.
    pub fn changes(&self) -> bool {
        let fits = self.steps.last().into_iter().flat_map(|s| s.fits.iter());
        let mut all = fits.chain(&self.heads).flatten();
        all.any(|fit| !fit.changes.is_empty())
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
        // A folder both paths go through ends within what they share.
        let slash = |at: usize| self.path.get(at).is_none_or(|b| *b == SLASH as u8);
        while (self.steps.last())
            .is_some_and(|s| s.end > shared || s.end == shared && !slash(shared))
        {
            self.steps.pop();
        }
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

    // What the folder named there has.
    fn step(&self, from: usize, end: usize) -> Step {
        let (words, terms) = (self.words, self.terms);
        let spelled = &self.path[from..end];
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
        let starts =
            |at: usize| plain.is_some() && capital(at) && (!capital(at - 1) || small(at + 1));
        let mut known = self.steps.last().map_or(0, |s| s.known);
        let mut best: Vec<Option<Near>> = vec![];
        let has = bits(&name);
        if self.wrong.iter().any(|i| words[*i].may_be_in(has)) {
            runs(&name, starts, |run| {
                for i in self.wrong {
                    known |= u32::from(run.text.starts_with(&words[*i].text)) << i;
                }
                nearest(&mut best, words, self.wrong, &run);
            });
        }
        let mut parts = vec![];
        for (t, term) in terms.iter().enumerate() {
            if term.place == Place::Name && !self.loose {
                continue;
            }
            for (p, part) in term.parts.iter().enumerate() {
                if let Some(fit) = part.fit(&name, has, words, &best) {
                    parts.push((t, p, fit));
                }
            }
        }
        let above = self.steps.last();
        let mut step = Step {
            end,
            known,
            fits: above.map_or_else(|| vec![None; terms.len()].into(), |s| s.fits.clone()),
            parts,
        };
        for (t, term) in terms.iter().enumerate() {
            if step.parts.is_empty() {
                break;
            }
            // The last part is in this folder, and those before it above.
            let last = term.parts.len() - 1;
            let Some((.., own)) = step.parts.iter().find(|(i, p, _)| (*i, *p) == (t, last)) else {
                continue;
            };
            let Some(mut fit) = self.ends_with(t, last) else {
                continue;
            };
            fit.add(own);
            if step.fits[t].as_ref().is_none_or(|before| fit < *before) {
                // Copied for the first change, and then its own.
                let mut fits = step.fits.to_vec();
                fits[t] = Some(fit);
                step.fits = fits.into();
            }
        }
        step
    }

    // What it takes for the path so far to end with the first `count` parts of
    // term `t`, one a folder.
    fn ends_with(&self, t: usize, count: usize) -> Option<Fit> {
        let from = self.steps.len().checked_sub(count)?;
        let mut all = Fit::default();
        for (p, step) in self.steps[from..].iter().enumerate() {
            // Before the slash that a path begins with there is nothing.
            if p == 0 && self.terms[t].parts[0].text.needle().is_empty() {
                continue;
            }
            let (.., fit) = step.parts.iter().find(|(i, q, _)| (*i, *q) == (t, p))?;
            all.add(fit);
        }
        Some(all)
    }
}
