//! Regular expressions for names, without a library. A pattern compiles to
//! a small automaton that is run over a name once, keeping every state it
//! could be in at the same time, so matching costs time in proportion to
//! the name and the pattern, whatever the pattern is. No input can make it
//! backtrack for long.
//!
//! The usual syntax: `.` `[abc]` `[^a-z]` `\d \w \s \D \W \S` and escapes,
//! `^` `$`, groups `( )`, alternatives `|`, and `* + ?` `{m}` `{m,}` `{m,n}`.
//! Names are matched in lower case and composed, so a pattern finds every
//! case of a letter, and é finds é whether a name spells it as one
//! character or as e and a combining accent. Accents still count: unlike a
//! plain search, a pattern's e does not find é.

#[derive(Debug, Clone, PartialEq)]
enum Node {
    // Any of these ranges of characters, or any not in them.
    Class(Vec<(char, char)>, bool),
    Start,
    End,
    Concat(Vec<Node>),
    Either(Vec<Node>),
    Repeat(Box<Node>, u32, Option<u32>),
}

// Patterns longer than this, or that expand past this many states, are
// refused: a search box is no place for a megabyte of automaton.
const MOST: usize = 4096;

struct Parser<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    // Groups open around the current place.
    depth: usize,
}

// Groups nested deeper than this are refused, so neither parsing nor
// compiling can run out of stack.
const DEEPEST: usize = 128;

// Ranges a class may hold once merged.
const RANGES: usize = 512;

// A character of a class as names are folded, where that is one character.
fn folded(c: char) -> char {
    let f: Vec<char> = crate::index::canonical(&c.to_string()).chars().collect();
    match f[..] {
        [one] => one,
        _ => c,
    }
}

// Sorted, with overlapping and touching ranges joined.
fn merged(mut ranges: Vec<(char, char)>) -> Result<Vec<(char, char)>, String> {
    ranges.sort_unstable();
    let mut out: Vec<(char, char)> = Vec::with_capacity(ranges.len());
    for (a, b) in ranges {
        match out.last_mut() {
            Some(last) if a as u32 <= last.1 as u32 + 1 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    if out.len() > RANGES {
        return Err("a class is too large".into());
    }
    Ok(out)
}

impl Parser<'_> {
    fn either(&mut self) -> Result<Node, String> {
        let mut options = vec![self.concat()?];
        while self.chars.peek() == Some(&'|') {
            self.chars.next();
            options.push(self.concat()?);
        }
        Ok(if options.len() == 1 {
            options.pop().unwrap()
        } else {
            Node::Either(options)
        })
    }

    fn concat(&mut self) -> Result<Node, String> {
        let mut items = vec![];
        while let Some(&c) = self.chars.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let atom = self.atom()?;
            items.push(self.quantified(atom)?);
        }
        Ok(Node::Concat(items))
    }

    fn quantified(&mut self, atom: Node) -> Result<Node, String> {
        let (low, high) = match self.chars.peek() {
            Some('*') => (0, None),
            Some('+') => (1, None),
            Some('?') => (0, Some(1)),
            Some('{') => {
                self.chars.next();
                let number = |p: &mut Self| {
                    let mut n = String::new();
                    while let Some(c) = p.chars.peek().filter(|c| c.is_ascii_digit()) {
                        n.push(*c);
                        p.chars.next();
                    }
                    n.parse::<u32>().ok()
                };
                let low = number(self).ok_or("a count is a number")?;
                let high = if self.chars.peek() == Some(&',') {
                    self.chars.next();
                    number(self)
                } else {
                    Some(low)
                };
                if self.chars.next() != Some('}') {
                    return Err("a count ends with }".into());
                }
                if high.is_some_and(|h| h < low) || low > 1000 || high.is_some_and(|h| h > 1000) {
                    return Err("a count is too large or the wrong way round".into());
                }
                return Ok(Node::Repeat(Box::new(atom), low, high));
            }
            _ => return Ok(atom),
        };
        self.chars.next();
        if matches!(atom, Node::Start | Node::End) {
            return Err("nothing to repeat".into());
        }
        Ok(Node::Repeat(Box::new(atom), low, high))
    }

    fn atom(&mut self) -> Result<Node, String> {
        let c = self.chars.next().ok_or("the pattern ends too soon")?;
        Ok(match c {
            '(' => {
                self.depth += 1;
                if self.depth > DEEPEST {
                    return Err("groups are nested too deeply".into());
                }
                // A group that only groups.
                if self.chars.peek() == Some(&'?') {
                    self.chars.next();
                    if self.chars.next() != Some(':') {
                        return Err("only (?: ) groups are known".into());
                    }
                }
                let inner = self.either()?;
                if self.chars.next() != Some(')') {
                    return Err("a group is not closed".into());
                }
                self.depth -= 1;
                inner
            }
            '[' => self.class()?,
            '.' => Node::Class(vec![], true),
            '^' => Node::Start,
            '$' => Node::End,
            '\\' => self.escape(false)?,
            '*' | '+' | '?' | '{' => return Err("nothing to repeat".into()),
            c => literal(c),
        })
    }

    // A backslash and what follows. Inside a class, only single characters
    // and the shorthand classes make sense.
    fn escape(&mut self, _in_class: bool) -> Result<Node, String> {
        let c = self.chars.next().ok_or("a pattern cannot end with \\")?;
        let digits = vec![('0', '9')];
        let word = vec![('0', '9'), ('a', 'z'), ('A', 'Z'), ('_', '_')];
        let space = vec![(' ', ' '), ('\t', '\r')];
        Ok(match c {
            'd' => Node::Class(digits, false),
            'D' => Node::Class(digits, true),
            'w' => Node::Class(word, false),
            'W' => Node::Class(word, true),
            's' => Node::Class(space, false),
            'S' => Node::Class(space, true),
            't' => Node::Class(vec![('\t', '\t')], false),
            'n' => Node::Class(vec![('\n', '\n')], false),
            'r' => Node::Class(vec![('\r', '\r')], false),
            c if c.is_ascii_alphanumeric() => return Err(format!("\\{c} is not known")),
            c => literal(c),
        })
    }

    fn class(&mut self) -> Result<Node, String> {
        let negate = self.chars.peek() == Some(&'^');
        if negate {
            self.chars.next();
        }
        let mut ranges = vec![];
        let mut first = true;
        loop {
            let c = self.chars.next().ok_or("a class is not closed")?;
            if c == ']' && !first {
                break;
            }
            first = false;
            let low = if c == '\\' {
                match self.escape(true)? {
                    Node::Class(r, false) if r.len() == 1 && r[0].0 == r[0].1 => r[0].0,
                    Node::Class(r, false) => {
                        ranges.extend(r);
                        continue;
                    }
                    _ => return Err("that shorthand cannot be negated inside a class".into()),
                }
            } else {
                c
            };
            if self.chars.peek() == Some(&'-') {
                self.chars.next();
                match self.chars.peek() {
                    Some(']') | None => {
                        ranges.push((low, low));
                        ranges.push(('-', '-'));
                    }
                    Some(_) => {
                        let mut high = self.chars.next().unwrap();
                        if high == '\\' {
                            high = match self.escape(true)? {
                                Node::Class(r, false) if r.len() == 1 && r[0].0 == r[0].1 => r[0].0,
                                _ => return Err("a range ends in one character".into()),
                            };
                        }
                        if high < low {
                            return Err("a range goes the wrong way".into());
                        }
                        ranges.push((low, high));
                    }
                }
            } else {
                // A single character as names are folded: [ς] is σ.
                let low = folded(low);
                ranges.push((low, low));
            }
        }
        Ok(Node::Class(merged(ranges)?, negate))
    }
}

// A character as names are folded: one or, rarely, several.
fn literal(c: char) -> Node {
    let folded: Vec<char> = crate::index::canonical(&c.to_string()).chars().collect();
    match folded[..] {
        [one] => Node::Class(vec![(one, one)], false),
        _ => Node::Concat(
            folded
                .into_iter()
                .map(|c| Node::Class(vec![(c, c)], false))
                .collect(),
        ),
    }
}

// Whether a folded character is in a class, as given or in capitals, so
// [A-Z] finds the lower case letters names are folded to.
fn within(ranges: &[(char, char)], c: char) -> bool {
    let has = |c: char| ranges.iter().any(|&(a, b)| a <= c && c <= b);
    if has(c) {
        return true;
    }
    // Only where the capital is one letter: ß is not SS for a class.
    let mut upper = c.to_uppercase();
    upper.len() == 1 && upper.next().is_some_and(has)
}

// One step of the automaton.
#[derive(Debug, Clone)]
enum Step {
    // Take a character in (or, negated, not in) these ranges.
    Take(Vec<(char, char)>, bool),
    // Go on at either place.
    Split(usize, usize),
    Jump(usize),
    Start,
    End,
    Done,
}

/// A compiled pattern.
#[derive(Debug, Clone)]
pub struct Regex {
    steps: Vec<Step>,
    // Whether every match starts at the start of the name.
    anchored: bool,
    // Text every match must contain, to find candidates fast; empty when
    // there is none.
    literal: String,
}

fn compile(node: &Node, steps: &mut Vec<Step>, work: &mut usize) -> Result<(), String> {
    // Each call costs, even for a group that adds no step, so no pattern
    // can make compiling take long.
    *work += 1;
    if steps.len() > MOST || *work > MOST * 4 {
        return Err("the pattern is too large".into());
    }
    match node {
        Node::Class(ranges, negate) => steps.push(Step::Take(ranges.clone(), *negate)),
        Node::Start => steps.push(Step::Start),
        Node::End => steps.push(Step::End),
        Node::Concat(items) => {
            for item in items {
                compile(item, steps, work)?;
            }
        }
        Node::Either(options) => {
            // A chain of splits, each to one option, all joining after.
            let mut jumps = vec![];
            for (i, option) in options.iter().enumerate() {
                if i + 1 < options.len() {
                    let split = steps.len();
                    steps.push(Step::Split(split + 1, 0));
                    compile(option, steps, work)?;
                    jumps.push(steps.len());
                    steps.push(Step::Jump(0));
                    let next = steps.len();
                    steps[split] = Step::Split(split + 1, next);
                } else {
                    compile(option, steps, work)?;
                }
            }
            let end = steps.len();
            for j in jumps {
                steps[j] = Step::Jump(end);
            }
        }
        Node::Repeat(inner, low, high) => {
            for _ in 0..*low {
                compile(inner, steps, work)?;
            }
            match high {
                None => {
                    // As many more as there are.
                    let split = steps.len();
                    steps.push(Step::Split(split + 1, 0));
                    compile(inner, steps, work)?;
                    steps.push(Step::Jump(split));
                    let end = steps.len();
                    steps[split] = Step::Split(split + 1, end);
                }
                Some(high) => {
                    // Up to so many more, each one optional.
                    let mut splits = vec![];
                    for _ in *low..*high {
                        splits.push(steps.len());
                        steps.push(Step::Split(0, 0));
                        compile(inner, steps, work)?;
                    }
                    let end = steps.len();
                    for s in splits {
                        steps[s] = Step::Split(s + 1, end);
                    }
                }
            }
        }
    }
    Ok(())
}

// Text every match of `node` contains: the longest run of single characters
// in a sequence that is always taken.
fn required(node: &Node) -> String {
    let mut best = String::new();
    let mut run = String::new();
    if let Node::Concat(items) = node {
        for item in items {
            match item {
                // Only a character names can hold: they are folded. A
                // combining accent belongs to the letter before it.
                Node::Class(r, false)
                    if r.len() == 1
                        && r[0].0 == r[0].1
                        && folded(r[0].0) == r[0].0
                        && !('\u{300}'..='\u{36f}').contains(&r[0].0) =>
                {
                    run.push(r[0].0)
                }
                Node::Repeat(inner, low, _) if *low >= 1 => {
                    // At least once: its own literal counts, but the run breaks.
                    if run.len() > best.len() {
                        best = std::mem::take(&mut run);
                    }
                    run.clear();
                    let inside = required(&Node::Concat(vec![(**inner).clone()]));
                    if inside.len() > best.len() {
                        best = inside;
                    }
                }
                Node::Start | Node::End => {}
                other => {
                    if run.len() > best.len() {
                        best = std::mem::take(&mut run);
                    }
                    run.clear();
                    let inside = match other {
                        Node::Concat(_) => required(other),
                        _ => String::new(),
                    };
                    if inside.len() > best.len() {
                        best = inside;
                    }
                }
            }
        }
    }
    if run.len() > best.len() {
        best = run;
    }
    best
}

// The pattern with each letter and the combining accent after it made one
// character, as names are composed, so e and U+0301 typed is é. A letter
// after a backslash is an escape and is left as it is.
fn composed(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    // The last character, unless it was escaped.
    let mut last: Option<char> = None;
    let mut escaped = false;
    for c in pattern.chars() {
        if let Some(joined) = last
            .and_then(|l| l.to_lowercase().next())
            .and_then(|l| crate::index::compose(l, c))
        {
            out.pop();
            out.push(joined);
            last = Some(joined);
            continue;
        }
        out.push(c);
        last = (!escaped).then_some(c);
        escaped = !escaped && c == '\\';
    }
    out
}

impl Regex {
    /// Compile `pattern`. Its letters match names in any case.
    pub fn new(pattern: &str) -> Result<Self, String> {
        if pattern.len() > MOST {
            return Err("the pattern is too long".into());
        }
        let pattern = composed(pattern);
        let mut parser = Parser {
            chars: pattern.chars().peekable(),
            depth: 0,
        };
        let node = parser.either()?;
        if parser.chars.next().is_some() {
            return Err("a ) has no (".into());
        }
        let mut steps = vec![];
        compile(&node, &mut steps, &mut 0)?;
        steps.push(Step::Done);
        // A pattern every part of which begins with ^ starts at the start.
        let anchored = match &node {
            Node::Concat(items) => matches!(items.first(), Some(Node::Start)),
            Node::Either(options) => options.iter().all(
                |o| matches!(o, Node::Concat(items) if matches!(items.first(), Some(Node::Start))),
            ),
            _ => false,
        };
        Ok(Self {
            steps,
            anchored,
            literal: required(&node),
        })
    }

    /// Text every match contains.
    pub fn literal(&self) -> &str {
        &self.literal
    }

    // Every step reachable from `at` without taking a character, into `set`.
    fn close(&self, at: usize, edges: (bool, bool), work: &mut Work) {
        let Work {
            seen,
            mark,
            stack,
            next,
            ..
        } = work;
        stack.push(at);
        while let Some(at) = stack.pop() {
            if seen[at] == *mark {
                continue;
            }
            seen[at] = *mark;
            match self.steps[at] {
                Step::Split(a, b) => {
                    stack.push(b);
                    stack.push(a);
                }
                Step::Jump(a) => stack.push(a),
                Step::Start if edges.0 => stack.push(at + 1),
                Step::End if edges.1 => stack.push(at + 1),
                Step::Start | Step::End => {}
                _ => next.push(at),
            }
        }
    }

    /// Whether some part of `text` matches.
    pub fn is_match(&self, text: &str) -> bool {
        // The working sets are kept from one name to the next, so a search
        // over millions of names does not allocate for each.
        WORK.with(|work| {
            let mut work = work.borrow_mut();
            work.ready(self.steps.len());
            self.run(text, &mut work)
        })
    }

    fn run(&self, text: &str, work: &mut Work) -> bool {
        let mut chars = text.chars().peekable();
        let mut first = true;
        loop {
            // The states this character led to are in `now`. A new match
            // may start here too, unless the pattern says where.
            let last = chars.peek().is_none();
            if first || !self.anchored {
                self.close(0, (first, last), work);
            }
            let started = std::mem::take(&mut work.next);
            work.now.extend_from_slice(&started);
            work.next = started;
            work.next.clear();
            if work
                .now
                .iter()
                .any(|&s| matches!(self.steps[s], Step::Done))
            {
                return true;
            }
            let Some(c) = chars.next() else {
                return false;
            };
            if work.now.is_empty() && self.anchored {
                return false;
            }
            work.step();
            let last = chars.peek().is_none();
            let now = std::mem::take(&mut work.now);
            for &s in &now {
                if let Step::Take(ranges, negate) = &self.steps[s]
                    && within(ranges, c) != *negate
                {
                    self.close(s + 1, (false, last), work);
                }
            }
            // What this character reached becomes the current set.
            work.now = std::mem::replace(&mut work.next, now);
            work.next.clear();
            first = false;
        }
    }
}

// What a match keeps between characters, reused from one name to the next.
#[derive(Default)]
struct Work {
    seen: Vec<u32>,
    mark: u32,
    stack: Vec<usize>,
    now: Vec<usize>,
    next: Vec<usize>,
}

impl Work {
    fn ready(&mut self, steps: usize) {
        if self.seen.len() < steps || self.mark > u32::MAX - 1_000_000 {
            self.seen = vec![0; steps.max(self.seen.len())];
            self.mark = 0;
        }
        self.step();
        self.now.clear();
        self.next.clear();
    }

    // A new character: nothing is marked yet.
    fn step(&mut self) {
        self.mark += 1;
    }
}

thread_local! {
    static WORK: std::cell::RefCell<Work> = std::cell::RefCell::default();
}

#[cfg(test)]
mod tests {
    use super::Regex;

    fn m(pattern: &str, text: &str) -> bool {
        Regex::new(pattern)
            .unwrap()
            .is_match(&crate::index::canonical(text))
    }

    #[test]
    fn the_usual_syntax_matches_as_expected() {
        assert!(m("rep.rt", "Annual Report.pdf"));
        assert!(m(r"^img_\d{4}\.jpe?g$", "IMG_2041.JPG"));
        assert!(!m(r"^img_\d{4}\.jpe?g$", "IMG_204.JPG"));
        assert!(m(r"\.(docx?|pdf)$", "notes.DOC"));
        assert!(!m(r"\.(docx?|pdf)$", "notes.docs"));
        assert!(m("[^a-z0-9]", "a b"));
        assert!(!m("^[a-z]+$", "ab1"));
        assert!(m("a{2,3}b", "caaab"));
        assert!(!m("^a{2,3}b", "aaaab"));
        assert!(m("^$", ""));
        assert!(m("colou?r", "Color.txt"));
        assert!(m(r"[\d-]+", "2024-01"));
        assert!(m("(?:ab)+c", "ababc"));
        assert!(m("ß", "STRAßE"));
        assert!(m(r"^\D+$", "Readme"));
        assert!(!m(r"^\D+$", "Read1"));
        assert!(m("[A-Z]{3}", "abc"));
        assert!(m("REPORT", "report.pdf"));
        // Found by the review of this engine.
        assert!(m("[R]eport", "Report.pdf"));
        assert!(!m("^stra[A-Z]e$", "Straße"));
        assert!(m("[ς]", "λόγος"));
        assert!(!m(r"[\t-\r]", "abc"));
        assert!(Regex::new(r"[a-\d]").is_err());
    }

    #[test]
    fn bad_patterns_are_refused_not_run() {
        for bad in ["(", "a)", "[a", "*a", "a{3,2}", r"\q", "x{9999}", "a**"] {
            assert!(Regex::new(bad).is_err(), "{bad}");
        }
    }

    // Patterns that make a backtracking matcher take exponential time finish
    // here at once.
    #[test]
    fn no_pattern_is_slow() {
        let started = std::time::Instant::now();
        let r = Regex::new("(a|a)*(a|a)*(a|a)*b").unwrap();
        assert!(!r.is_match(&"a".repeat(2000)));
        let r = Regex::new("(a*)*$x").unwrap();
        assert!(!r.is_match(&"a".repeat(2000)));
        // Groups that compile to nothing, repeated, and huge classes.
        assert!(Regex::new("((((){1000}){1000}){1000}){1000}").is_err());
        let wide = format!("(?:[{}]{{1000}}){{4}}", r"\w".repeat(2015));
        let _ = Regex::new(&wide);
        let deep = format!("{}a{}", "(".repeat(2000), ")".repeat(2000));
        assert!(Regex::new(&deep).is_err());
        assert!(started.elapsed().as_secs() < 2);
    }

    #[test]
    fn a_required_literal_is_found() {
        assert_eq!(Regex::new(r"^img_\d+\.jpg$").unwrap().literal(), "img_");
        assert_eq!(
            Regex::new("annual report").unwrap().literal(),
            "annual report"
        );
        assert_eq!(Regex::new("a|b").unwrap().literal(), "");
        assert_eq!(Regex::new(r"\d+invoice").unwrap().literal(), "invoice");
    }
}
