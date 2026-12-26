//! What is typed in the search box, taken apart. Every word is a term and
//! all have to agree. `|` between two is enough with either, and holds
//! closer than a space does: `a b|c` is a, and b or c, as in Everything.
//! `<` and `>` group, and so do parentheses with a `|` inside. Any others are
//! part of a name, as in `report (1).pdf`. `-` or `!` before a term turns it
//! around. What stands in quotes is only text. A word with a slash in it is
//! about the whole path, as no name can hold one.
use crate::{
    content::Needle,
    filters,
    index::{fold, fold_apart},
    regex::Regex,
    wild::{self, APART},
};
use memchr::memmem::Finder;
use std::{borrow::Cow, ops::Range};

pub(crate) enum Field {
    Name(Finder<'static>),
    // The same where text inside the file does as well. Never negated, and
    // only `parse_inside` makes it.
    Word(Finder<'static>, Box<Needle>),
    // `*` or `?` in it, for a whole name.
    Glob(Glob),
    // Text in the path of the folder, and for one among alternatives which
    // bit of `Under` tells whether it is there.
    Path(Above, u8),
    // What a name begins or ends with, after a slash or before one.
    Called(Called),
    Extension(Vec<String>),
    // From, to and with the ends. The last says whether only folders can
    // agree with what stands around it, so that it is about what a folder
    // takes in all. Otherwise it is about files.
    Size(u64, u64, bool),
    Date(i64, i64),
    Regex(Regex),
    // Text inside the file.
    Content(Box<Needle>),
    Folder,
    // Either all of the first terms, or all of the second, and so on.
    Any(Vec<Vec<Term>>),
}

pub(crate) struct Term {
    pub field: Field,
    // Never of `Any`: what is around it has gone to the terms inside.
    pub negate: bool,
}

/// Which of the texts that alternatives ask of a folder's path it has.
pub(crate) type Under = u64;

/// Groups inside one another, more than which nobody means.
const DEEPEST: usize = 32;

/// What Everything has and this has not. Said, rather than searched for as
/// text and never found.
const ELSEWHERE: &[&str] = &[
    "album",
    "artist",
    "attrib",
    "attributes",
    "bitdepth",
    "case",
    "child",
    "childcount",
    "childfilecount",
    "childfoldercount",
    "da",
    "dateaccessed",
    "datecreated",
    "daterun",
    "dc",
    "depth",
    "dimensions",
    "dmdupe",
    "dupe",
    "empty",
    "endwith",
    "filelist",
    "genre",
    "height",
    "infolder",
    "len",
    "nocase",
    "nopath",
    "nosubfolders",
    "nowholefilename",
    "nowholeword",
    "nowildcards",
    "orientation",
    "parent",
    "rc",
    "root",
    "runcount",
    "sizedupe",
    "startwith",
    "wfn",
    "wholefilename",
    "wholeword",
    "width",
    "wildcards",
    "ww",
];

/// Text asked of the path of the folder an entry is in, which is folded and
/// ends with a slash.
pub(crate) struct Above {
    text: Finder<'static>,
    // Only at the end of it, and not anywhere.
    ends: bool,
}

impl Above {
    fn new(text: &str, ends: bool) -> Self {
        let text = Finder::new(text).into_owned();
        Self { text, ends }
    }

    pub fn is_in(&self, path: &[u8]) -> bool {
        self.find(path, 0).is_some()
    }

    /// Where it ends in `path`, of which it is not in the part before `from`.
    pub fn find(&self, path: &[u8], from: usize) -> Option<usize> {
        let len = self.text.needle().len();
        if self.ends {
            return path.ends_with(self.text.needle()).then_some(path.len());
        }
        // A match may begin in that part.
        let from = (from + 1).saturating_sub(len.max(1));
        self.text.find(&path[from..]).map(|at| from + at + len)
    }

    // Whether every path the other one is in has this too.
    fn covers(&self, other: &Self) -> bool {
        let (a, b) = (&self.text, other.text.needle());
        match self.ends {
            true => other.ends && b.ends_with(a.needle()),
            false => a.find(b).is_some(),
        }
    }
}

pub(crate) struct Called {
    text: String,
    // Whether the name begins with it, ends with it, or is it.
    first: bool,
    last: bool,
}

impl Called {
    pub fn is_match(&self, name: &[u8]) -> bool {
        let text = self.text.as_bytes();
        (!self.first || name.starts_with(text))
            && (!self.last || name.ends_with(text))
            && !(self.first && self.last && name.len() != text.len())
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    // Whether every name the other one matches is matched by this too.
    fn covers(&self, other: &Self) -> bool {
        let whole = other.first && other.last;
        match (self.first, self.last) {
            (true, true) => whole && self.text == other.text,
            (true, _) => other.first && other.text.starts_with(&self.text),
            _ => other.last && other.text.ends_with(&self.text),
        }
    }
}

/// What parts the steps of a path here.
pub(crate) const SLASH: char = std::path::MAIN_SEPARATOR;

// Text of a path as the index has it: on Windows both slashes are one.
fn path_text(text: &str) -> String {
    match cfg!(windows) {
        true => fold(&text.replace('/', "\\")),
        false => fold(text),
    }
}

pub(crate) struct Glob {
    pattern: Vec<u8>,
    // The longest text every match has in it.
    literal: String,
    // With a `?`, the same with ß one letter, as a `?` is, and not ss.
    apart: Option<Vec<u8>>,
}

impl Glob {
    pub fn is_match(&self, name: &[u8]) -> bool {
        wild::matches(&self.pattern, name, APART, |a, b| a == b)
    }

    /// Whether a name, as it is spelled, matches where letters that fold to
    /// two are one each: stra?e finds Straße.
    pub fn is_match_apart<'a>(&self, name: impl FnOnce() -> Cow<'a, str>) -> bool {
        self.apart.as_ref().is_some_and(|p| {
            let name = fold_apart(&name());
            wild::matches(p, name.as_bytes(), APART, |a, b| a == b)
        })
    }

    pub fn literal(&self) -> &str {
        &self.literal
    }

    // Whether every name it matches has this in it.
    fn holds(&self, f: &Finder<'_>) -> bool {
        self.pattern
            .split(|b| APART.contains(b))
            .any(|part| f.find(part).is_some())
    }
}

impl Field {
    /// What it costs to ask, least first.
    pub fn cost(&self) -> u8 {
        match self {
            Field::Folder | Field::Size(..) | Field::Date(..) => 0,
            Field::Extension(_) => 1,
            Field::Name(_) | Field::Path(..) | Field::Called(_) => 2,
            Field::Glob(_) => 3,
            Field::Regex(_) => 4,
            Field::Any(_) => 5,
            Field::Word(..) | Field::Content(_) => 6,
        }
    }
}

/// Whether some term is one of these, however deep.
pub(crate) fn any(terms: &[Term], is: &dyn Fn(&Field) -> bool) -> bool {
    terms.iter().any(|t| match &t.field {
        Field::Any(all) => all.iter().any(|terms| any(terms, is)),
        field => is(field),
    })
}

/// The texts alternatives ask of a folder's path, by the bit each has.
pub(crate) fn paths(terms: &[Term]) -> Vec<&Above> {
    fn collect<'a>(terms: &'a [Term], into: &mut Vec<&'a Above>) {
        for t in terms {
            match &t.field {
                Field::Path(f, _) => into.push(f),
                Field::Any(all) => all.iter().for_each(|terms| collect(terms, into)),
                _ => {}
            }
        }
    }
    let mut all = vec![];
    for t in terms {
        if let Field::Any(_) = t.field {
            collect(std::slice::from_ref(t), &mut all);
        }
    }
    all
}

/// Whether something in a folder can agree with the terms, by what `under`
/// tells of its path.
pub(crate) fn possible(terms: &[Term], under: Under) -> bool {
    terms.iter().all(|t| match &t.field {
        Field::Path(_, bit) => (under >> bit & 1 != 0) != t.negate,
        Field::Any(all) => all.iter().any(|terms| possible(terms, under)),
        _ => true,
    })
}

/// Whether whatever agrees with all of `now` agrees with `was` too. False
/// where it is not certain.
pub(crate) fn implies(now: &[Term], was: &Term) -> bool {
    now.iter().any(|n| pair(n, was))
        || matches!(&was.field, Field::Any(all) if all
            .iter()
            .any(|terms| terms.iter().all(|w| implies(now, w))))
        || now.iter().any(|n| {
            matches!(&n.field, Field::Any(all) if all
                .iter()
                .all(|terms| implies(terms, was)))
        })
}

fn pair(now: &Term, was: &Term) -> bool {
    if now.negate != was.negate {
        return false;
    }
    let holds = |a: &Finder, b: &Finder| a.find(b.needle()).is_some();
    // Leaving out names with `ab` leaves out those with `abc`.
    let (wide, narrow) = if now.negate { (now, was) } else { (was, now) };
    match (&wide.field, &narrow.field) {
        (Field::Name(a), Field::Name(b)) => holds(a, b),
        (Field::Word(a, was), Field::Word(b, now)) => holds(a, b) && now.narrows(was),
        (Field::Name(a), Field::Glob(b)) => b.holds(a),
        (Field::Glob(a), Field::Glob(b)) => a.pattern == b.pattern && a.apart == b.apart,
        (Field::Path(a, _), Field::Path(b, _)) => a.covers(b),
        (Field::Called(a), Field::Called(b)) => a.covers(b),
        (Field::Extension(a), Field::Extension(b)) => b.iter().all(|x| a.contains(x)),
        (Field::Size(a, b, of), Field::Size(x, y, now)) => of == now && a <= x && y <= b,
        (Field::Folder, Field::Folder) => true,
        (Field::Content(a), Field::Content(b)) => b.narrows(a),
        _ => false,
    }
}

enum Expr {
    Is(Box<Term>),
    Not(Box<Expr>),
    All(Vec<Expr>),
    Either(Vec<Expr>),
}

impl Expr {
    // Whether only folders can agree, or with `turned` only folders do not.
    fn folders(&self, turned: bool) -> bool {
        match self {
            Expr::Is(t) => matches!(t.field, Field::Folder) && t.negate == turned,
            Expr::Not(e) => e.folders(!turned),
            Expr::All(all) if !turned => all.iter().any(|e| e.folders(turned)),
            Expr::Either(all) if turned => all.iter().any(|e| e.folders(turned)),
            Expr::All(all) | Expr::Either(all) => all.iter().all(|e| e.folders(turned)),
        }
    }

    // Tell each size whether it stands among terms only folders agree with.
    fn weigh(&mut self, folders: bool) {
        match self {
            Expr::Is(t) => {
                if let Field::Size(_, _, total) = &mut t.field {
                    *total = folders;
                }
            }
            Expr::Not(e) => e.weigh(folders),
            Expr::All(all) => {
                let folders = folders || all.iter().any(|e| e.folders(false));
                all.iter_mut().for_each(|e| e.weigh(folders));
            }
            Expr::Either(all) => all.iter_mut().for_each(|e| e.weigh(folders)),
        }
    }

    // As terms that all have to agree. A turn around goes to the terms.
    fn terms(self, turned: bool, into: &mut Vec<Term>) {
        match self {
            Expr::Is(mut t) => {
                t.negate ^= turned;
                into.push(*t);
            }
            Expr::Not(e) => e.terms(!turned, into),
            Expr::All(all) if !turned => all.into_iter().for_each(|e| e.terms(false, into)),
            Expr::Either(all) if turned => all.into_iter().for_each(|e| e.terms(true, into)),
            Expr::All(all) | Expr::Either(all) => {
                let mut ways = vec![];
                for e in all {
                    let mut way = vec![];
                    e.terms(turned, &mut way);
                    match way.pop() {
                        // Alternatives of an alternative are its own.
                        Some(Term {
                            field: Field::Any(more),
                            ..
                        }) if way.is_empty() => ways.extend(more),
                        Some(last) => {
                            way.push(last);
                            way.sort_by_key(|t| t.field.cost());
                            ways.push(way);
                        }
                        None => {}
                    }
                }
                // Those that read a file come last.
                ways.sort_by_key(|way| any(way, &|f| matches!(f, Field::Content(_))));
                match ways.len() {
                    1 => into.append(&mut ways[0]),
                    _ => into.push(Term {
                        field: Field::Any(ways),
                        negate: false,
                    }),
                }
            }
        }
    }
}

// A character, and whether it stood in quotes.
type Letter = (char, bool);

// What ends the group being read.
#[derive(Clone, Copy, PartialEq)]
enum End {
    // The text itself.
    Text,
    Angle,
    // The parenthesis there.
    At(usize),
}

// What plain words are to become.
#[derive(Clone, Copy, PartialEq)]
enum Words {
    // `Name`, or what a path with a slash in it asks.
    Names,
    // `Word`.
    Inside,
    // `Name`, those with a slash too.
    Loose,
}

struct Parser {
    text: Vec<char>,
    at: usize,
    // For each bracket that one closes, with a `|` in between.
    groups: std::collections::HashMap<usize, usize>,
    // The groups open around `at`.
    depth: usize,
    words: Words,
    // Whether there was a `|` between two terms.
    either: bool,
    // Where the plain words and the texts of paths are, outside of groups.
    typed: Vec<Typed>,
}

/// Text in a query that stands for itself, and where that is, in characters.
pub(crate) struct Typed {
    pub at: Range<usize>,
    pub place: Place,
}

/// What such text is looked for in.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Place {
    // Names, and close matches have it in the folder's path.
    Name,
    // The path of the folder only.
    Path,
    // That and the name after it, as of a word with a slash.
    Whole,
}

/// The terms of a query, all of which have to agree, or what is wrong with
/// it in words for the person who typed it. `folders` says whether only
/// folders are looked for.
pub(crate) fn parse(text: &str, folders: bool) -> Result<Vec<Term>, String> {
    Ok(read(text, folders, Words::Names)?.0)
}

/// The same with each plain word that text inside a file does for as well.
/// None where there is no such word, or a pattern or `content:` beside it.
pub(crate) fn parse_inside(text: &str, folders: bool) -> Option<Vec<Term>> {
    let mut terms = read(text, folders, Words::Inside).ok()?.0;
    // A name can only come from `*word*` here.
    let other = |f: &Field| {
        matches!(
            f,
            Field::Name(_) | Field::Glob(_) | Field::Regex(_) | Field::Content(_)
        )
    };
    if any(&terms, &other) {
        return None;
    }
    settle(&mut terms, false);
    any(&terms, &|f| matches!(f, Field::Word(..))).then_some(terms)
}

/// The plain words of a query, which may be in the name or in the path of the
/// folder, and the other terms. None where some term reads files, is a
/// pattern or has alternatives.
pub(crate) fn parse_loose(text: &str, folders: bool) -> Option<(Vec<Finder<'static>>, Vec<Term>)> {
    let (terms, parser) = read(text, folders, Words::Loose).ok()?;
    let (mut words, mut rest) = (vec![], vec![]);
    for t in terms {
        match t.field {
            Field::Name(f) if !t.negate => words.push(f),
            _ => rest.push(t),
        }
    }
    let other = |f: &Field| match f {
        Field::Regex(_) | Field::Content(_) => true,
        // A path left out with a group is not told apart here.
        Field::Name(f) => f.needle().contains(&(SLASH as u8)),
        _ => false,
    };
    (!parser.either && !any(&rest, &other)).then_some((words, rest))
}

/// The plain words of a query and its texts of paths, in the order they stand.
/// None where it has alternatives or some term reads files.
pub(crate) fn typed(text: &str, folders: bool) -> Option<Vec<Typed>> {
    let (terms, parser) = read(text, folders, Words::Names).ok()?;
    let reads = any(&terms, &|f| matches!(f, Field::Content(_)));
    (!parser.either && !reads).then_some(parser.typed)
}

// Words left out are of names alone. So is one too short to tell a file by,
// unless a longer one has to be there too: `long` says one does already.
fn settle(terms: &mut [Term], long: bool) {
    let tells = |t: &Term| matches!(&t.field, Field::Word(_, n) if !t.negate && n.tells());
    let long = long || terms.iter().any(tells);
    for t in terms {
        match &mut t.field {
            Field::Word(name, _) if t.negate || !long => t.field = Field::Name(name.clone()),
            Field::Any(ways) => ways.iter_mut().for_each(|way| settle(way, long)),
            _ => {}
        }
    }
}

// The terms, and what else the parser saw.
fn read(text: &str, folders: bool, words: Words) -> Result<(Vec<Term>, Parser), String> {
    let text: Vec<char> = text.chars().collect();
    let mut parser = Parser {
        groups: brackets(&text),
        text,
        at: 0,
        depth: 0,
        words,
        either: false,
        typed: vec![],
    };
    let mut all = Expr::All(parser.all(End::Text)?);
    all.weigh(folders);
    let mut terms = vec![];
    all.terms(false, &mut terms);
    let mut next = 0;
    number(&mut terms, false, &mut next)?;
    Ok((terms, parser))
}

// Give each text that alternatives ask of a path the bit `paths` has it at.
fn number(terms: &mut [Term], inside: bool, next: &mut u8) -> Result<(), String> {
    for t in terms {
        match &mut t.field {
            Field::Path(_, bit) if inside => {
                if u32::from(*next) == Under::BITS {
                    return Err("That is too many paths for one search.".into());
                }
                *bit = *next;
                *next += 1;
            }
            Field::Any(all) => {
                for terms in all {
                    number(terms, true, next)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

// Whether the bracket at `at` belongs to a comparison, as in `size:>1mb`.
fn compares(text: &[char], at: usize) -> bool {
    let Some((':', before)) = text[..at].split_last() else {
        return false;
    };
    let word = before.rsplit(|c| !c.is_ascii_alphabetic()).next();
    let word: String = word.into_iter().flatten().take(16).collect();
    matches!(
        word.to_ascii_lowercase().as_str(),
        "size" | "date" | "datemodified" | "dm"
    )
}

fn brackets(text: &[char]) -> std::collections::HashMap<usize, usize> {
    let mut groups = std::collections::HashMap::new();
    let (mut round, mut angle) = (vec![], vec![]);
    let (mut quoted, mut bars) = (false, 0);
    for (i, c) in text.iter().enumerate() {
        match c {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '|' => bars += 1,
            '(' => round.push((i, bars)),
            '<' if !compares(text, i) => angle.push((i, bars)),
            ')' | '>' if *c == ')' || !compares(text, i) => {
                let open = if *c == ')' { &mut round } else { &mut angle };
                if let Some((from, before)) = open.pop()
                    && bars > before
                {
                    groups.insert(from, i);
                }
            }
            _ => {}
        }
    }
    groups
}

impl Parser {
    fn space(&mut self) {
        while self.text.get(self.at).is_some_and(|c| c.is_whitespace()) {
            self.at += 1;
        }
    }

    fn ends(&self, end: End) -> bool {
        match self.text.get(self.at) {
            None => true,
            Some('>') => end == End::Angle,
            Some(_) => end == End::At(self.at),
        }
    }

    // Everything up to `end`, and past it.
    fn all(&mut self, end: End) -> Result<Vec<Expr>, String> {
        let mut all = vec![];
        // Where the plain words last read begin, in `all` and in the text,
        // and where they end.
        let mut run: Option<(usize, usize, usize)> = None;
        loop {
            // Terms with `|` between them, one of which may be missing while
            // it is still being typed.
            let mut either = vec![];
            let (mut began, mut ended) = (self.at, self.at);
            loop {
                self.space();
                while self.text.get(self.at) == Some(&'|') {
                    self.at += 1;
                    self.space();
                }
                if self.ends(end) {
                    break;
                }
                began = self.at;
                either.extend(self.one(end)?);
                // The end of a group that nothing closes is past the text.
                ended = self.at.min(self.text.len());
                self.space();
                if self.text.get(self.at) != Some(&'|') {
                    break;
                }
            }
            let text = self.text.get(began..ended).unwrap_or_default();
            let is_plain = matches!(&either[..], [e] if plain(e))
                && !self.opens(began)
                && !text.contains(&'"');
            if is_plain {
                let (first, from, _) = run.unwrap_or((all.len(), began, ended));
                run = Some((first, from, ended));
            } else if let Some(run) = run.take() {
                self.spaced(&mut all, run);
            }
            self.either |= either.len() > 1;
            match either.len() {
                0 | 1 => all.append(&mut either),
                _ => all.push(Expr::Either(either)),
            }
            if self.ends(end) {
                if let Some(run) = run {
                    self.spaced(&mut all, run);
                }
                self.at += 1;
                return Ok(all);
            }
        }
    }

    // Plain words in a row, a slash among them, may be one path with spaces
    // in it that nobody put in quotes.
    fn spaced(&self, all: &mut Vec<Expr>, (first, from, to): (usize, usize, usize)) {
        let text = &self.text[from..to];
        if self.words == Words::Loose || all.len() - first < 2 || !text.iter().any(slash) {
            return;
        }
        let text: Vec<Letter> = text.iter().map(|c| (*c, false)).collect();
        if let Ok(Some(whole)) = term(&text, Words::Names) {
            let apart = Expr::All(all.split_off(first));
            all.push(Expr::Either(vec![apart, whole]));
        }
    }

    // Whether a group opens at `at`, where a term begins.
    fn opens(&self, at: usize) -> bool {
        self.text.get(at) == Some(&'<') || self.groups.contains_key(&at)
    }

    // One term or group.
    fn one(&mut self, end: End) -> Result<Option<Expr>, String> {
        let turned = matches!(self.text[self.at], '-' | '!') && self.opens(self.at + 1);
        let at = self.at + usize::from(turned);
        if !self.opens(at) {
            return self.word(end);
        }
        let end = match self.text[at] {
            '<' => End::Angle,
            _ => End::At(self.groups[&at]),
        };
        if self.depth == DEEPEST {
            return Err("That is too many groups inside one another.".into());
        }
        (self.at, self.depth) = (at + 1, self.depth + 1);
        let mut all = self.all(end)?;
        self.depth -= 1;
        let inside = match all.len() {
            0 => return Ok(None),
            1 => all.remove(0),
            _ => Expr::All(all),
        };
        Ok(Some(match turned {
            true => Expr::Not(Box::new(inside)),
            false => inside,
        }))
    }

    fn word(&mut self, end: End) -> Result<Option<Expr>, String> {
        let from = self.at;
        let mut word: Vec<Letter> = vec![];
        let (mut quoted, mut raw) = (false, false);
        while let Some(&c) = self.text.get(self.at) {
            if c == '"' {
                quoted = !quoted;
                self.at += 1;
                continue;
            }
            if !quoted {
                let compares = compares(&self.text, self.at);
                // A pattern goes on up to the space or the end of the group.
                if c.is_whitespace()
                    || end == End::At(self.at)
                    || c == '>' && end == End::Angle && !compares
                    || !raw && c == '|'
                    // A group right after a word is a term of its own.
                    || !raw && !word.is_empty() && self.groups.contains_key(&self.at)
                {
                    break;
                }
            }
            word.push((c, quoted));
            self.at += 1;
            raw |= c == ':' && !quoted && reads_on(&word);
        }
        let (turned, word) = turned(&word);
        if let Some((name, [])) = filter(word).as_ref()
            && name == "path"
            && self.groups.contains_key(&self.at)
        {
            return Err("Put path: before each, as in <path:a|path:b>.".into());
        }
        // What is left out is left out by its whole path.
        let words = match self.words {
            Words::Loose if turned => Words::Names,
            words => words,
        };
        let found = term(word, words)?;
        // In quotes it has more characters in the text than letters.
        if !turned && self.depth == 0 && word.len() == self.at - from {
            self.typed.extend(text_in(word).map(|(at, place)| Typed {
                at: from + at.start..from + at.end,
                place,
            }));
        }
        Ok(found.map(|e| match turned {
            true => Expr::Not(Box::new(e)),
            false => e,
        }))
    }
}

// Whether a word is to be left out, and what is left of it. Several `!` are
// how some names begin.
fn turned(word: &[Letter]) -> (bool, &[Letter]) {
    match word {
        [('!', false), ('!', false), ..] => (false, word),
        [('-' | '!', false), rest @ ..] if !rest.is_empty() => (true, rest),
        _ => (false, word),
    }
}

// The filter a word begins with, and what comes after it.
fn filter(word: &[Letter]) -> Option<(String, &[Letter])> {
    let end = word.iter().position(|l| l.0 == ':')?;
    word[..=end].iter().all(|l| !l.1).then_some(())?;
    let name: String = word[..end].iter().map(|l| l.0).collect();
    Some((name.to_ascii_lowercase(), &word[end + 1..]))
}

// Where in a word its text is, after file:, folder: or path:, if that is only
// text, and what it is looked for in.
fn text_in(word: &[Letter]) -> Option<(Range<usize>, Place)> {
    let text = match filter(word) {
        Some((name, rest)) if kind(&name) => rest,
        _ => word,
    };
    let from = word.len() - text.len();
    if let Some((name, rest)) = filter(text)
        && name == "path"
    {
        let from = word.len() - rest.len();
        return (!rest.is_empty()).then_some((from..word.len(), Place::Path));
    }
    let sign = |l: &Letter| matches!(l.0, '*' | '?');
    // A letter and a colon is a drive, where a slash comes after them.
    let colon = text.iter().rposition(|l| l.0 == ':');
    let Some(last) = text.iter().rposition(|l| slash(&l.0)) else {
        let plain = !text.is_empty() && colon.is_none() && !text.iter().any(sign);
        return plain.then_some((from..word.len(), Place::Name));
    };
    if colon.is_some_and(|at| at != 1) || text[..last].iter().any(sign) {
        return None;
    }
    // A pattern is for a name, and what stands before it for the folder.
    Some(match text[last..].iter().any(sign) {
        true => (from..from + last + 1, Place::Path),
        false => (from..word.len(), Place::Whole),
    })
}

// Whether what follows is a pattern, in which `|` and brackets have a
// meaning of their own.
fn reads_on(word: &[Letter]) -> bool {
    filter(turned(word).1).is_some_and(|(name, rest)| {
        name == "regex" || kind(&name) && filter(rest).is_some_and(|(name, _)| name == "regex")
    })
}

// Whether a filter tells files and folders apart.
fn kind(name: &str) -> bool {
    matches!(name, "file" | "files" | "folder" | "folders")
}

fn just(field: Field) -> Expr {
    Expr::Is(Box::new(Term {
        field,
        negate: false,
    }))
}

fn is(field: Field) -> Result<Option<Expr>, String> {
    Ok(Some(just(field)))
}

// Whether a word came to be only text or a path, which has alternatives, or
// a pattern after one. One left out is not: it is left out whatever is
// beside it.
fn plain(e: &Expr) -> bool {
    match e {
        Expr::Is(t) => matches!(t.field, Field::Name(_) | Field::Word(..)),
        Expr::Not(_) => false,
        Expr::Either(_) => true,
        Expr::All(all) => {
            matches!(&all[..], [Expr::Is(t), ..] if matches!(t.field, Field::Path(..)))
        }
    }
}

fn slash(c: &char) -> bool {
    std::path::is_separator(*c)
}

// The ways a text with a slash in it is part of an entry's whole path: in
// that of its folder, or up to its own name. A folder's ends with a slash.
fn place(typed: &str) -> Vec<Expr> {
    let text = path_text(typed);
    let open = text.strip_suffix(SLASH).unwrap_or(&text);
    let closed = open.len() < text.len();
    let (head, tail) = open.split_at(open.rfind(SLASH).map_or(0, |at| at + 1));
    let mut ways = vec![just(Field::Path(Above::new(&text, false), 0))];
    if !tail.is_empty() {
        let mut all = vec![];
        if closed {
            all.push(just(Field::Folder));
        }
        if !head.is_empty() {
            all.push(just(Field::Path(Above::new(head, true), 0)));
        }
        all.push(just(Field::Called(Called {
            text: tail.into(),
            first: !head.is_empty(),
            last: closed,
        })));
        ways.push(Expr::All(all));
    }
    ways
}

fn term(word: &[Letter], words: Words) -> Result<Option<Expr>, String> {
    let sign = |l: &Letter| !l.1 && matches!(l.0, '*' | '?');
    if let Some((name, value)) = filter(word) {
        let text: String = value.iter().map(|l| l.0).collect();
        match name.as_str() {
            "size" => {
                let (from, to) = filters::size(&text)?;
                return is(Field::Size(from, to, false));
            }
            "date" | "datemodified" | "dm" => {
                let (from, to) = filters::date(&text)?;
                return is(Field::Date(from, to));
            }
            "ext" => return extensions(&text),
            "path" if value.iter().any(sign) => {
                return Err("path: takes plain text, without * or ?.".into());
            }
            "path" => return is(Field::Path(Above::new(&path_text(&text), false), 0)),
            "regex" if text.contains("|regex:") => {
                return Err("Put a space before the | between two regex: patterns.".into());
            }
            // It keeps its case: \D is not \d.
            "regex" => {
                let regex = Regex::new(&text);
                return is(Field::Regex(
                    regex.map_err(|e| format!("This regex: cannot be read: {e}."))?,
                ));
            }
            "content" if text.is_empty() => {
                return Err("Type the text to find after content:.".into());
            }
            "content" => return is(Field::Content(Box::new(Needle::new(&text)))),
            _ if kind(&name) => {
                if filter(value).is_some_and(|(name, _)| kind(&name)) {
                    return Err("Type file: or folder: once.".into());
                }
                let folder = Expr::Is(Box::new(Term {
                    field: Field::Folder,
                    negate: name.starts_with("file"),
                }));
                return Ok(Some(match term(value, words)? {
                    Some(e) => Expr::All(vec![folder, e]),
                    None => folder,
                }));
            }
            other if ELSEWHERE.binary_search(&other).is_ok() => {
                return Err(format!(
                    "There is no {other}: filter. Quote it to find it in a name."
                ));
            }
            _ => {}
        }
    }
    // A pattern is for a name, and what stands before it for the folder.
    if word.iter().any(sign)
        && let Some(at) = word.iter().rposition(|l| slash(&l.0))
        && !word[..at].iter().any(sign)
        && at + 1 < word.len()
    {
        let head: String = word[..=at].iter().map(|l| l.0).collect();
        let head = just(Field::Path(Above::new(&path_text(&head), false), 0));
        let name = term(&word[at + 1..], words)?;
        return Ok(Some(Expr::All(
            [Some(head), name].into_iter().flatten().collect(),
        )));
    }
    if let [('*', false), ('.', false), rest @ ..] = word
        && !rest.is_empty()
        && !rest.iter().any(sign)
    {
        return extensions(&rest.iter().map(|l| l.0).collect::<String>());
    }
    if word.iter().any(sign) {
        return is(glob(word, sign));
    }
    let typed: String = word.iter().map(|l| l.0).collect();
    let path = typed.chars().any(|c| slash(&c));
    let text = if path {
        path_text(&typed)
    } else {
        fold(&typed)
    };
    if text.is_empty() {
        return Ok(None);
    }
    let name = Finder::new(&text).into_owned();
    let field = match words {
        Words::Inside => Field::Word(name, Box::new(Needle::new(&typed))),
        Words::Names | Words::Loose => Field::Name(name),
    };
    if !path || words == Words::Loose {
        return is(field);
    }
    // No name has a slash in it, but the text in a file may.
    let mut ways = place(&typed);
    if words == Words::Inside {
        ways.push(just(field));
    }
    Ok(Some(Expr::Either(ways)))
}

fn extensions(text: &str) -> Result<Option<Expr>, String> {
    let all: Vec<String> = fold(text)
        .split([',', ';'])
        .map(|s| s.trim_start_matches(['*', '.']).to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    if all.is_empty() || all.iter().any(|s| s.contains(['*', '?'])) {
        return Err("ext: takes the ends of names, such as ext:pdf,docx.".into());
    }
    is(Field::Extension(all))
}

fn glob(word: &[Letter], sign: impl Fn(&Letter) -> bool) -> Field {
    let (mut pattern, mut apart): (Vec<u8>, Vec<u8>) = (vec![], vec![]);
    let mut literal = String::new();
    for part in word.chunk_by(|a, b| sign(a) == sign(b)) {
        if !sign(&part[0]) {
            let typed: String = part.iter().map(|l| l.0).collect();
            let text = fold(&typed);
            pattern.extend(text.as_bytes());
            apart.extend(fold_apart(&typed).as_bytes());
            if text.len() > literal.len() {
                literal = text;
            }
            continue;
        }
        for (c, _) in part {
            let sign = APART[usize::from(*c == '?')];
            if sign != APART[0] || pattern.last() != Some(&sign) {
                pattern.push(sign);
                apart.push(sign);
            }
        }
    }
    // With a star at each end and no other it is anywhere in a name.
    if let [first, inside @ .., last] = &*pattern
        && [*first, *last] == [APART[0]; 2]
        && !inside.is_empty()
        && !inside.iter().any(|b| APART.contains(b))
    {
        return Field::Name(Finder::new(inside).into_owned());
    }
    let apart = pattern.contains(&APART[1]).then_some(apart);
    Field::Glob(Glob {
        pattern,
        literal,
        apart,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // A query as its terms, for comparing.
    fn show(terms: &[Term]) -> String {
        let all: Vec<String> = terms
            .iter()
            .map(|t| {
                let text = |b: &[u8]| {
                    let mut out = b.to_vec();
                    for b in &mut out {
                        *b = match *b {
                            0xff => b'*',
                            0xfe => b'?',
                            b => b,
                        }
                    }
                    String::from_utf8(out).unwrap()
                };
                let field = match &t.field {
                    Field::Name(f) => format!("[{}]", text(f.needle())),
                    Field::Word(f, _) => format!("in[{}]", text(f.needle())),
                    Field::Glob(g) => format!("glob[{}]", text(&g.pattern)),
                    Field::Path(f, _) => {
                        let end = if f.ends { "$" } else { "" };
                        format!("path[{}{end}]", text(f.text.needle()))
                    }
                    Field::Called(c) => {
                        let (a, b) = (
                            if c.first { "^" } else { "" },
                            if c.last { "$" } else { "" },
                        );
                        format!("called[{a}{}{b}]", c.text)
                    }
                    Field::Extension(all) => format!("ext[{}]", all.join(",")),
                    Field::Size(a, b, total) => {
                        format!("size{}[{a},{b}]", if *total { " in all" } else { "" })
                    }
                    Field::Date(..) => "date".into(),
                    Field::Regex(_) => "regex".into(),
                    Field::Content(_) => "content".into(),
                    Field::Folder => "folder".into(),
                    Field::Any(all) => {
                        let all: Vec<String> = all.iter().map(|t| show(t)).collect();
                        format!("<{}>", all.join(" | "))
                    }
                };
                format!("{}{field}", if t.negate { "!" } else { "" })
            })
            .collect();
        all.join(" ")
    }

    fn shown(text: &str) -> String {
        parse(text, false).map_or_else(|e| format!("error: {e}"), |t| show(&t))
    }

    #[test]
    fn queries_are_taken_apart_as_written() {
        for (text, want) in [
            // What was there before.
            ("", ""),
            ("  annual  Report ", "[annual] [report]"),
            ("\"annual report\"", "[annual report]"),
            ("report -draft", "[report] ![draft]"),
            ("-\"annual report\"", "![annual report]"),
            ("a\"b c\"d", "[ab cd]"),
            ("\"open", "[open]"),
            ("-", "[-]"),
            ("--x", "![-x]"),
            ("*.png", "ext[png]"),
            ("*.png,jpg", "ext[png,jpg]"),
            ("ext:.pdf;docx", "ext[pdf,docx]"),
            ("EXT:pdf", "ext[pdf]"),
            ("path:\"Design Team\" logo", "path[design team] [logo]"),
            ("size:>1kb", "size[1025,18446744073709551615]"),
            ("-regex:(a|b)c x", "!regex [x]"),
            ("content:\"a|b\"", "content"),
            ("content:a|content:b", "<content | content>"),
            // One or the other holds closer than a space.
            ("a b|c d", "[a] <[b] | [c]> [d]"),
            ("a | b", "<[a] | [b]>"),
            ("a||b", "<[a] | [b]>"),
            ("a|", "[a]"),
            ("|a", "[a]"),
            ("a | | b |", "<[a] | [b]>"),
            ("<a b>|c", "<[a] [b] | [c]>"),
            ("<a|b>|c", "<[a] | [b] | [c]>"),
            ("<a|b", "<[a] | [b]>"),
            ("<a b> c", "[a] [b] [c]"),
            ("<>", ""),
            ("!<> a", "[a]"),
            ("x<a|b>y", "[x] <[a] | [b]> [y]"),
            ("img(1|2)", "[img] <[1] | [2]>"),
            ("(a|b) c", "<[a] | [b]> [c]"),
            ("(a (1)|b)", "[a] <[(1)] | [b]>"),
            // A turn around goes to the terms themselves.
            ("!a", "![a]"),
            ("!<a|b>", "![a] ![b]"),
            ("-(a|b)", "![a] ![b]"),
            ("!<a !b>", "<![a] | [b]>"),
            ("!!<a|b>", "[!!] <[a] | [b]>"),
            // Signs that are part of a name.
            ("report (1)", "[report] [(1)]"),
            ("report(1).pdf", "[report(1).pdf]"),
            ("(old copy)", "[(old] [copy)]"),
            ("(1)|(2)", "<[(1)] | [(2)]>"),
            ("help!", "[help!]"),
            ("a!b", "[a!b]"),
            ("!!!readme", "[!!!readme]"),
            ("! x", "[!] [x]"),
            ("a>b a<b", "[a>b] [a<b]"),
            ("\"!important\"", "[!important]"),
            ("\"-draft\"", "[-draft]"),
            ("\"a|b\"", "[a|b]"),
            ("\"size:>1mb\"", "[size:>1mb]"),
            ("\"what?\" \"*\"", "[what?] [*]"),
            ("12:30", "[12:30]"),
            ("re: hello", "[re:] [hello]"),
            // Whole names.
            ("inv*", "glob[inv*]"),
            ("I?v**e", "glob[i?v*e]"),
            ("*report*", "[report]"),
            ("*", "glob[*]"),
            ("*.*", "[.]"),
            ("*.tar.gz", "ext[tar.gz]"),
            ("*.p*x", "glob[*.p*x]"),
            ("\"a b\"*", "glob[a b*]"),
            ("!*.tmp", "!ext[tmp]"),
            // Files and folders.
            ("file:", "!folder"),
            ("folder:", "folder"),
            ("!folder:", "!folder"),
            ("folder:src", "folder [src]"),
            ("folder:\"my docs\"|b", "<folder [my docs] | [b]>"),
            ("file:regex:a|b", "!folder regex"),
            ("!file:src", "<folder | ![src]>"),
            // Filters among alternatives.
            (
                "<size:<1kb|size:>=2kb>",
                "<size[0,1023] | size[2048,18446744073709551615]>",
            ),
            ("<regex:a | regex:b>", "<regex | regex>"),
            ("<<content:a>|b>", "<[b] | content>"),
            ("<a|folder:>b", "<[a] | folder> [b]"),
            ("folder:<a|b>", "folder <[a] | [b]>"),
            ("<size:>1kb>", "size[1025,18446744073709551615]"),
            // Among folders alone a size is of all they hold.
            ("folder: size:1..5", "folder size in all[1,5]"),
            ("!size:1..5 folder:a", "!size in all[1,5] folder [a]"),
            ("!file: <a|size:7>", "folder <[a] | size in all[7,7]>"),
            (
                "folder:a|folder:b size:7",
                "<folder [a] | folder [b]> size in all[7,7]",
            ),
            (
                "<folder: size:7>|size:9",
                "<folder size in all[7,7] | size[9,9]>",
            ),
            ("!<folder: size:7>", "<!folder | !size in all[7,7]>"),
            ("folder:a|b size:7", "<folder [a] | [b]> size[7,7]"),
            ("file: size:7", "!folder size[7,7]"),
        ] {
            assert_eq!(shown(text), want, "{text}");
        }
    }

    #[test]
    fn plain_words_are_looked_for_inside_files() {
        for (text, want) in [
            ("budget", "in[budget]"),
            ("budget -draft ext:pdf", "in[budget] ![draft] ext[pdf]"),
            ("\"annual report\"", "in[annual report]"),
            // As long as one word tells a file, a short one may be in it too.
            ("tax 20", "in[tax] in[20]"),
            ("tax a|b", "in[tax] <in[a] | in[b]>"),
            ("tax|a", "<in[tax] | [a]>"),
            ("<tax a>|b", "<in[tax] in[a] | [b]>"),
            ("file:tax", "!folder in[tax]"),
            ("!<tax|b> note", "![tax] ![b] in[note]"),
            ("tax *.pdf", "in[tax] ext[pdf]"),
            // Three characters, or two that are Chinese, Japanese or Korean.
            ("\u{e9}t\u{e9}", "in[\u{e9}t\u{e9}]"),
            ("\u{9810}\u{7b97}", "in[\u{9810}\u{7b97}]"),
        ] {
            let terms = parse_inside(text, false).expect(text);
            assert_eq!(
                show(&terms).replace(&fold("\u{e9}t\u{e9}"), "\u{e9}t\u{e9}"),
                want,
                "{text}"
            );
        }
        for text in [
            "",
            "ab",
            "a b",
            "\u{9810}",
            "\u{44f}\u{437}",
            "-budget",
            "ext:pdf",
            "path:budget",
            "budget*",
            "*budget*",
            "budget regex:x",
            "budget|b?",
            "budget content:x",
            "budget size:x",
        ] {
            assert!(parse_inside(text, false).is_none(), "{text}");
        }
    }

    #[test]
    fn a_word_with_a_slash_is_about_the_path() {
        let slashes = |text: &str| text.replace('/', &SLASH.to_string());
        for (text, want) in [
            (
                "Docs/brief",
                "<path[docs/brief] | path[docs/$] called[^brief]>",
            ),
            ("docs/", "<path[docs/] | folder called[docs$]>"),
            (
                "\"a b/docs/\"",
                "<path[a b/docs/] | folder path[a b/$] called[^docs$]>",
            ),
            ("/", "path[/]"),
            ("/a", "<path[/a] | path[/$] called[^a]>"),
            ("!docs/a", "!path[docs/a] <!path[docs/$] | !called[^a]>"),
            ("docs/*.pdf", "path[docs/] ext[pdf]"),
            ("path:docs/ x", "path[docs/] [x]"),
            // Words in a row may be one path with spaces in it.
            (
                "a b/c ext:txt",
                "<[a] <path[b/c] | path[b/$] called[^c]> | path[a b/c] | path[a b/$] called[^c]> ext[txt]",
            ),
            ("\"a\" b/", "[a] <path[b/] | folder called[b$]>"),
            // What is left out stays so, closed or not yet.
            ("a/ -b", "<path[a/] | folder called[a$]> ![b]"),
            ("a/ -<b", "<path[a/] | folder called[a$]> ![b]"),
            ("-<b", "![b]"),
            ("a -<b|c", "[a] ![b] ![c]"),
            // These are as they were.
            ("a b", "[a] [b]"),
            ("regex:a/b", "regex"),
            ("content:a/b", "content"),
        ] {
            assert_eq!(shown(text), slashes(want), "{text}");
        }
        // The text in a file can have a slash.
        let terms = parse_inside("km/h", false).unwrap();
        assert!(any(&terms, &|f| matches!(f, Field::Word(..))));
    }

    #[test]
    fn a_longer_path_narrows_a_shorter_one() {
        let narrows = |now: &str, was: &str| {
            let (now, was) = (parse(now, false).unwrap(), parse(was, false).unwrap());
            was.iter().all(|w| implies(&now, w))
        };
        for text in ["/me/docs/brief.txt", "/me/a b/c"] {
            for end in 2..text.len() {
                let (was, now) = (&text[..end], &text[..=end]);
                // Up to a slash it can be a file, which has none after it.
                if !now.ends_with(['/', ' ']) {
                    let quoted = |t: &str| format!("\"{t}\"");
                    assert!(narrows(&quoted(now), &quoted(was)), "{now}");
                }
            }
        }
        assert!(!narrows("docs/", "docs/a"));
        assert!(!narrows("docs/b", "a/docs/b"));
    }

    #[test]
    fn what_cannot_be_understood_is_said() {
        for text in [
            "size:",
            "size:big",
            "size:1mb..x",
            "size:..",
            "date:",
            "date:soon",
            "date:2026-13",
            "date:>7d",
            "ext:",
            "ext:p*",
            "content:",
            "regex:(a",
            "regex:a|regex:b",
            "path:a*b",
            "path:<a|b>",
            "dupe:",
            "a|parent:b",
            "-size:x",
            "file:size:x",
            "file:folder:x",
        ] {
            assert!(parse(text, false).is_err(), "{text}");
        }
        let deep = "<".repeat(100_000);
        assert!(parse(&deep, false).is_err());
        let paths = vec!["path:a"; 65].join("|");
        assert!(parse(&paths, false).is_err());
        assert!(ELSEWHERE.is_sorted());
    }

    #[test]
    fn no_text_takes_long_or_breaks() {
        let began = std::time::Instant::now();
        for piece in [
            "(", "(a|", "a|", "!", "<>", "a(b|c)", "\"", ":", "file:", ")", ">",
        ] {
            let _ = parse(&piece.repeat(20_000), false);
            let _ = parse(&format!("<{}", piece.repeat(20_000)), false);
        }
        assert!(began.elapsed().as_secs() < 20);
    }
}
