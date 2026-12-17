use time::OffsetDateTime;

pub(crate) fn size(spec: &str) -> Option<(std::cmp::Ordering, u64)> {
    let (op, s) = match spec.as_bytes().first()? {
        b'>' => (std::cmp::Ordering::Greater, &spec[1..]),
        b'<' => (std::cmp::Ordering::Less, &spec[1..]),
        _ => (std::cmp::Ordering::Equal, spec),
    };
    let i = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let unit = match &s[i..] {
        "" | "b" => 1,
        "kb" => 1024,
        "mb" => 1 << 20,
        "gb" => 1 << 30,
        "tb" => 1 << 40,
        _ => return None,
    };
    Some((op, s[..i].parse::<u64>().ok()?.checked_mul(unit)?))
}

pub(crate) fn date(spec: &str) -> Option<(i64, i64)> {
    let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    if spec == "today" {
        let midnight = now.date().midnight().assume_offset(now.offset());
        let start = midnight.unix_timestamp();
        return Some((start, now.unix_timestamp()));
    }
    let days = spec.strip_suffix('d')?.parse::<i64>().ok()?;
    (1..=36500)
        .contains(&days)
        .then(|| (now.unix_timestamp() - days * 86400, now.unix_timestamp()))
}

// At most one insertion, deletion, substitution or adjacent transposition.
fn near(a: &[u8], b: &[u8]) -> bool {
    if a.len() > b.len() {
        return near(b, a);
    }
    if b.len() - a.len() > 1 {
        return false;
    }
    let Some(i) = a.iter().zip(b).position(|(x, y)| x != y) else {
        return a.len() != b.len();
    };
    if a.len() != b.len() {
        return a[i..] == b[i + 1..];
    }
    a[i + 1..] == b[i + 1..]
        || (i + 1 < a.len() && a[i] == b[i + 1] && a[i + 1] == b[i] && a[i + 2..] == b[i + 2..])
}

use crate::{index::Snapshot, search::Query};
/// A name close to a query that found nothing. Shares of the folders are
/// read at once, and the first share's find wins, so the answer is the one
/// a single pass in folder order would give.
pub fn suggest(data: &Snapshot, q: &Query, cancel: impl Fn() -> bool + Sync) -> Option<String> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let word = q.text.trim().to_ascii_lowercase();
    if !(5..=48).contains(&word.len()) || !word.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let threads = crate::system::cores();
    let blocks: Vec<usize> = (0..data.shelves.len()).collect();
    let shares: Vec<_> = blocks
        .chunks(blocks.len() / (threads * 4) + 1)
        .enumerate()
        .collect();
    // The earliest share that has found one. Later shares need not go on.
    let found = AtomicUsize::new(usize::MAX);
    let answers = crate::system::spread(&shares, threads, |(at, blocks)| {
        for &shelf in *blocks {
            let block = &data.shelves[shelf].block;
            for i in data.live(shelf, q.scope.as_deref()) {
                let f = crate::folders::Folder { block, index: i };
                for (n, e) in f.entries().iter().enumerate() {
                    if n % 1024 == 0 && (cancel() || found.load(Ordering::Relaxed) < *at) {
                        return None;
                    }
                    if q.kind.is_some_and(|k| k != e.kind()) {
                        continue;
                    }
                    for token in f.folded(e).split(|c: char| !c.is_ascii_alphanumeric()) {
                        if near(word.as_bytes(), token.as_bytes()) {
                            found.fetch_min(*at, Ordering::Relaxed);
                            return Some(token.to_owned());
                        }
                    }
                }
            }
        }
        None
    });
    if cancel() {
        return None;
    }
    answers.into_iter().flatten().next()
}
