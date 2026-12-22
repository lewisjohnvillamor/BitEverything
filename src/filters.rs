use time::{Date, Duration, Month, OffsetDateTime, UtcOffset};

const SIZES: &str = "size: takes a size such as 10mb, >1gb or 1mb..5mb.";
const DATES: &str = "date: takes 2026-01-15, 2026-01, 2026, today, lastweek or 7d.";

// A comparison, and what is compared with.
fn compared(spec: &str) -> (&str, &str) {
    let signs = spec.bytes().take_while(|b| b"<>=".contains(b)).count();
    spec.split_at(signs)
}

// A number and the bytes in its unit, if it has one.
fn amount(text: &str) -> Option<(&str, Option<u64>)> {
    let end = text
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(text.len());
    let unit = match &text[end..] {
        "" => None,
        "b" => Some(1),
        "k" | "kb" => Some(1 << 10),
        "m" | "mb" => Some(1 << 20),
        "g" | "gb" => Some(1 << 30),
        "t" | "tb" => Some(1 << 40),
        _ => return None,
    };
    Some((&text[..end], unit))
}

fn bytes(number: &str, unit: u64) -> Option<u64> {
    if let Ok(whole) = number.parse::<u64>() {
        return whole.checked_mul(unit);
    }
    // 1.5gb, but neither 1.5.2gb nor a number too large.
    let bytes = number.parse::<f64>().ok()? * unit as f64;
    (number.contains('.') && bytes < u64::MAX as f64).then_some(bytes as u64)
}

/// The sizes meant, from and to with the ends. Nothing is between ends the
/// wrong way round.
pub(crate) fn size(spec: &str) -> Result<(u64, u64), String> {
    let read = |spec: &str| -> Option<(u64, u64)> {
        if let Some((from, to)) = spec.split_once("..") {
            let (from, to) = (from.trim(), to.trim());
            if from.is_empty() && to.is_empty() {
                return None;
            }
            // 1..5mb is from 1 MB.
            let last = amount(to)?;
            let one =
                |(number, unit): (&str, Option<u64>)| bytes(number, unit.or(last.1).unwrap_or(1));
            let from = if from.is_empty() {
                0
            } else {
                one(amount(from)?)?
            };
            let to = if to.is_empty() { u64::MAX } else { one(last)? };
            return Some((from.min(to), from.max(to)));
        }
        let (sign, rest) = compared(spec);
        let (number, unit) = amount(rest)?;
        let n = bytes(number, unit.unwrap_or(1))?;
        // More than all there is, or less than nothing.
        let none = (1, 0);
        Some(match sign {
            "" | "=" => (n, n),
            ">" => n.checked_add(1).map_or(none, |n| (n, u64::MAX)),
            ">=" => (n, u64::MAX),
            "<" => n.checked_sub(1).map_or(none, |n| (0, n)),
            "<=" => (0, n),
            _ => return None,
        })
    };
    read(&spec.to_ascii_lowercase()).ok_or_else(|| SIZES.into())
}

// The first day of what is meant, and the first after it. Weeks start on
// Monday.
fn period(spec: &str, today: Date) -> Option<(Date, Date)> {
    let day = |d: Date| Some((d, d.next_day()?));
    let week = |d: Date| {
        let from = d.checked_sub(Duration::days(d.weekday().number_days_from_monday().into()))?;
        Some((from, from.checked_add(Duration::WEEK)?))
    };
    let month = |year: i32, month: Month| {
        let from = Date::from_calendar_date(year, month, 1).ok()?;
        let to = from.checked_add(Duration::days(month.length(year).into()))?;
        Some((from, to))
    };
    let year = |year: i32| {
        let from = Date::from_calendar_date(year, Month::January, 1).ok()?;
        Some((from, from.replace_year(year + 1).ok()?))
    };
    match spec {
        "today" => return day(today),
        "yesterday" => return day(today.previous_day()?),
        "thisweek" => return week(today),
        "lastweek" => return week(today.checked_sub(Duration::WEEK)?),
        "thismonth" => return month(today.year(), today.month()),
        "lastmonth" => {
            let last = today.replace_day(1).ok()?.previous_day()?;
            return month(last.year(), last.month());
        }
        "thisyear" => return year(today.year()),
        "lastyear" => return year(today.year() - 1),
        _ => {}
    }
    // 2026, 2026-01 or 2026-01-15, also with slashes.
    let parts: Vec<&str> = spec.split(['-', '/']).collect();
    let plain = |s: &&str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !parts.iter().all(plain) || parts[0].len() != 4 || parts.len() > 3 {
        return None;
    }
    let y = parts[0].parse::<i32>().ok()?;
    let Some(m) = parts.get(1) else {
        return year(y);
    };
    let m = Month::try_from(m.parse::<u8>().ok()?).ok()?;
    match parts.get(2) {
        None => month(y, m),
        Some(d) => day(Date::from_calendar_date(y, m, d.parse().ok()?).ok()?),
    }
}

// When a day begins here, in seconds since 1970. The clocks may have been
// set otherwise then than now.
fn midnight(date: Date) -> i64 {
    let utc = date.midnight().assume_utc();
    let offset = |at: OffsetDateTime| UtcOffset::local_offset_at(at).unwrap_or(UtcOffset::UTC);
    let near = utc - Duration::seconds(offset(utc).whole_seconds().into());
    utc.unix_timestamp() - i64::from(offset(near).whole_seconds())
}

/// The times meant, in seconds since 1970, from and to with the ends.
pub(crate) fn date(spec: &str) -> Result<(i64, i64), String> {
    let spec = spec.to_ascii_lowercase();
    let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    let days = |spec: &str| {
        let days = spec.strip_suffix('d')?.parse::<i64>().ok()?;
        (1..=36500)
            .contains(&days)
            .then(|| now.unix_timestamp() - days * 86400)
    };
    let span = |spec: &str| {
        let (from, to) = period(spec, now.date())?;
        Some((midnight(from), midnight(to) - 1))
    };
    let unknown = || DATES.to_owned();
    if spec == "today" {
        return Ok((midnight(now.date()), now.unix_timestamp()));
    }
    if let Some(from) = days(&spec) {
        return Ok((from, now.unix_timestamp()));
    }
    if let Some((from, to)) = spec.split_once("..") {
        if from.is_empty() && to.is_empty() {
            return Err(unknown());
        }
        let end = |spec: &str| {
            let whole = || days(spec).map(|at| (at, at)).or_else(|| span(spec));
            whole().ok_or_else(unknown)
        };
        // Whichever way round they are.
        return Ok(match (from, to) {
            ("", to) => (i64::MIN, end(to)?.1),
            (from, "") => (end(from)?.0, i64::MAX),
            (a, b) => {
                let (a, b) = (end(a)?, end(b)?);
                (a.0.min(b.0), a.1.max(b.1))
            }
        });
    }
    let (sign, rest) = compared(&spec);
    if !sign.is_empty() && days(rest).is_some() {
        return Err(format!(
            "date:{rest} already is the last {} days. Type -date:{rest} for what is older.",
            &rest[..rest.len() - 1]
        ));
    }
    let (from, to) = span(rest).ok_or_else(unknown)?;
    Ok(match sign {
        "" | "=" => (from, to),
        ">" => (to + 1, i64::MAX),
        ">=" => (from, i64::MAX),
        "<" => (i64::MIN, from - 1),
        "<=" => (i64::MIN, to),
        _ => return Err(unknown()),
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_read_with_ranges_and_comparisons() {
        let (kb, mb) = (1024, 1 << 20);
        for (spec, want) in [
            ("2mb", (2 * mb, 2 * mb)),
            ("=2MB", (2 * mb, 2 * mb)),
            (">1mb", (mb + 1, u64::MAX)),
            (">=1m", (mb, u64::MAX)),
            ("<100kb", (0, 100 * kb - 1)),
            ("<=100k", (0, 100 * kb)),
            ("1mb..5mb", (mb, 5 * mb)),
            ("5mb..1mb", (mb, 5 * mb)),
            ("1..5mb", (mb, 5 * mb)),
            ("..5mb", (0, 5 * mb)),
            ("5mb..", (5 * mb, u64::MAX)),
            ("1.5kb", (1536, 1536)),
            ("0", (0, 0)),
            ("<0", (1, 0)),
        ] {
            assert_eq!(size(spec), Ok(want), "{spec}");
        }
        for spec in [
            "", ">", "mb", "1x", "..", "1mb..x", "1.2.3kb", "=>1", "1..2..3", ".", "-1",
        ] {
            assert!(size(spec).is_err(), "{spec}");
        }
        assert!(size("99999999999999999999gb").is_err());
    }

    #[test]
    fn periods_are_whole_days_weeks_months_and_years() {
        let day = |y, m: u8, d| Date::from_calendar_date(y, m.try_into().unwrap(), d).unwrap();
        // A Thursday, in a week that has the turn of the year in it.
        let today = day(2026, 1, 1);
        for (spec, from, to) in [
            ("today", day(2026, 1, 1), day(2026, 1, 2)),
            ("yesterday", day(2025, 12, 31), day(2026, 1, 1)),
            ("thisweek", day(2025, 12, 29), day(2026, 1, 5)),
            ("lastweek", day(2025, 12, 22), day(2025, 12, 29)),
            ("thismonth", day(2026, 1, 1), day(2026, 2, 1)),
            ("lastmonth", day(2025, 12, 1), day(2026, 1, 1)),
            ("thisyear", day(2026, 1, 1), day(2027, 1, 1)),
            ("lastyear", day(2025, 1, 1), day(2026, 1, 1)),
            ("2024", day(2024, 1, 1), day(2025, 1, 1)),
            ("2024-02", day(2024, 2, 1), day(2024, 3, 1)),
            ("2024/2/29", day(2024, 2, 29), day(2024, 3, 1)),
        ] {
            assert_eq!(period(spec, today), Some((from, to)), "{spec}");
        }
        for spec in [
            "",
            "2026-13",
            "2026-02-30",
            "26-01",
            "2026-",
            "1-2-2026",
            "9999",
            "2026-1-1-1",
        ] {
            assert_eq!(period(spec, today), None, "{spec}");
        }
    }

    #[test]
    fn dates_are_compared_by_their_whole_period() {
        let (from, to) = date("2024-02").unwrap();
        assert_eq!(date(">2024-02"), Ok((to + 1, i64::MAX)));
        assert_eq!(date(">=2024-02"), Ok((from, i64::MAX)));
        assert_eq!(date("<2024-02"), Ok((i64::MIN, from - 1)));
        assert_eq!(date("<=2024-02"), Ok((i64::MIN, to)));
        assert_eq!(date("2024-02..2024-02"), Ok((from, to)));
        assert_eq!(date("2024-02.."), Ok((from, i64::MAX)));
        let spring = (date("2024-02").unwrap().0, date("2024-05").unwrap().1);
        assert_eq!(date("2024-05..2024-02"), Ok(spring));
        let (old, new) = date("30d..7d").unwrap();
        assert!((23 * 86400 - 2..=23 * 86400 + 2).contains(&(new - old)));
        assert!(date(">7d").unwrap_err().contains("-date:7d"));
        for spec in ["", "..", ">", "soon", "0d", "2026-01..x"] {
            assert!(date(spec).is_err(), "{spec}");
        }
    }
}
