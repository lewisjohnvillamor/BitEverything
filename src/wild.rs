//! Names against patterns with `*`, for any run of characters, and `?`, for
//! any one. Used by searches and by the patterns that leave things out.

/// The signs a pattern has: for any run of characters, and for any one.
pub(crate) type Signs = [u8; 2];

/// The signs as people type them.
pub(crate) const TYPED: Signs = *b"*?";
/// The same in a search, where a quoted `*` is only a star: two bytes that no
/// UTF-8 text has.
pub(crate) const APART: Signs = [0xff, 0xfe];

/// Whether `pattern` matches all of `name`. `same` compares the bytes that
/// are no sign. The time is at worst the product of the two lengths.
pub(crate) fn matches(
    pattern: &[u8],
    name: &[u8],
    [many, one]: Signs,
    same: impl Fn(u8, u8) -> bool,
) -> bool {
    // Where the character after the one at `n` starts.
    let after = |n: usize| {
        let rest = name[n + 1..].iter();
        n + 1 + rest.take_while(|b| **b & 0xc0 == 0x80).count()
    };
    let (mut p, mut n) = (0, 0);
    // After the last star seen, and where what follows it was last tried.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some(&c) if c == many => {
                p += 1;
                star = Some((p, n));
            }
            Some(&c) if c == one => {
                p += 1;
                n = after(n);
            }
            Some(&c) if same(c, name[n]) => {
                p += 1;
                n += 1;
            }
            _ => {
                // The star takes one character more.
                let Some((from, at)) = star else {
                    return false;
                };
                (p, n) = (from, after(at));
                star = Some((p, n));
            }
        }
    }
    pattern[p..].iter().all(|c| *c == many)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stars_and_question_marks_match_whole_names() {
        let m = |p: &str, n: &str| matches(p.as_bytes(), n.as_bytes(), TYPED, |a, b| a == b);
        for (pattern, name, want) in [
            ("inv*", "invoice", true),
            ("inv*", "an invoice", false),
            ("*ice", "invoice", true),
            ("*ice", "ice cream", false),
            ("i*o*e", "invoice", true),
            ("*a*b", "aab", true),
            ("*aab", "aaaab", true),
            ("caf?", "café", true),
            ("caf??", "café", false),
            ("*??", "é", false),
            ("*?", "é", true),
            ("*", "", true),
            ("?", "", false),
            ("", "", true),
            ("", "a", false),
            ("a**", "a", true),
        ] {
            assert_eq!(m(pattern, name), want, "{pattern} {name}");
        }
        // No pattern makes it try for long.
        let long = "a".repeat(20_000);
        assert!(!m(&"a*".repeat(40), &format!("b{long}")));
        assert!(!m(&format!("{}b", "a*".repeat(40)), &long));
    }
}
