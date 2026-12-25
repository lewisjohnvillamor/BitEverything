//! How often work that comes back is done again. A folder that programs
//! write to all the time, or changes that keep getting lost, must not keep
//! the index at work without end. What was just done rests for a multiple of
//! what it took, and what is told meanwhile waits and is never dropped.
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

/// The longest anything rests, whatever it took.
pub const MOST: Duration = Duration::from_secs(600);

/// How long to rest after work that took `cost`.
pub fn rest(cost: Duration, times: u32, least: Duration) -> Duration {
    cost.saturating_mul(times).clamp(least, MOST)
}

/// How long to wait before something that ended is tried again, after `last`
/// and then `worked` of doing what it should. Failures in a row wait ever
/// longer, up to a minute. One after a long time of working is a first one.
#[cfg(any(test, windows))]
pub fn retry(last: Duration, worked: Duration) -> Duration {
    const LEAST: Duration = Duration::from_secs(1);
    match worked > last {
        true => LEAST,
        false => (last * 2).clamp(LEAST, LEAST * 60),
    }
}

// A folder rests this many times what taking in a change took, the less of
// the last two times. Any rest shorter than a burst is waited for is none at
// all. A disk that stalls once makes a small folder look costly, and what
// changes next is not to wait for that.
const TIMES: u32 = 20;
// How long it is remembered that a folder was costly.
const LATELY: Duration = Duration::from_secs(60);
// A folder that is costly each time is held back by the share all changes
// have together too.
const LONGEST: Duration = Duration::from_secs(5);
const BURST: Duration = Duration::from_millis(100);
// With more names than this waiting, the folder is listed whole instead.
const NAMES: usize = 4096;

/// What is waiting to be taken in of one folder.
pub struct Waiting {
    /// The names that changed, or none to list the folder whole.
    pub names: Option<HashSet<String>>,
    // The journal position before the first of these changes.
    from: i64,
    // Lower for a folder that has waited longer.
    turn: u64,
}

/// Folders told to have changed, each waiting until its rest is over.
#[derive(Default)]
pub struct Changes {
    waiting: HashMap<PathBuf, Waiting>,
    resting: HashMap<PathBuf, Instant>,
    // What the last change took where that was much, and when.
    costly: HashMap<PathBuf, (Duration, Instant)>,
    turns: u64,
}

impl Changes {
    fn at(&mut self, folder: &Path, from: i64) -> &mut Waiting {
        if !self.waiting.contains_key(folder) {
            self.turns += 1;
            let new = Waiting {
                names: Some(HashSet::new()),
                from,
                turn: self.turns,
            };
            self.waiting.insert(folder.to_owned(), new);
        }
        self.waiting.get_mut(folder).unwrap()
    }

    /// `name` in `folder` changed, after journal position `from`.
    pub fn name(&mut self, folder: &Path, name: &str, from: i64) {
        let waiting = self.at(folder, from);
        if let Some(names) = &mut waiting.names
            && !names.contains(name)
        {
            names.insert(name.to_owned());
            if names.len() > NAMES {
                waiting.names = None;
            }
        }
    }

    /// Anything in `folder` may have changed after journal position `from`.
    pub fn whole(&mut self, folder: &Path, from: i64) {
        self.at(folder, from).names = None;
    }

    /// The folders whose rest is over: the one waiting longest, the newest,
    /// the next longest and so on. A single change then shows soon, however
    /// much came before it, and nothing waits for good.
    pub fn due(&mut self, now: Instant) -> Vec<PathBuf> {
        self.resting.retain(|_, until| *until > now);
        let mut due: Vec<_> = (self.waiting.iter())
            .filter(|(path, _)| !self.resting.contains_key(*path))
            .map(|(path, w)| (w.turn, path))
            .collect();
        due.sort_unstable();
        let mut due = due.into_iter().map(|(_, path)| path.clone());
        let mut all = Vec::with_capacity(due.len());
        while let Some(oldest) = due.next() {
            all.push(oldest);
            all.extend(due.next_back());
        }
        all
    }

    /// How long until a folder is due. None when nothing waits.
    pub fn next(&self, now: Instant) -> Option<Duration> {
        let left = |path| {
            let until: Option<&Instant> = self.resting.get(path);
            until.map_or(Duration::ZERO, |u| u.saturating_duration_since(now))
        };
        self.waiting.keys().map(left).min()
    }

    pub fn take(&mut self, folder: &Path) -> Option<Waiting> {
        self.waiting.remove(folder)
    }

    /// Taking in what changed in `folder` took `cost`.
    pub fn done(&mut self, folder: &Path, cost: Duration) {
        let long = |cost| rest(cost, TIMES, Duration::ZERO).min(LONGEST);
        if long(cost) < BURST {
            self.costly.remove(folder);
            return;
        }
        let now = Instant::now();
        self.costly
            .retain(|_, (_, at)| now.saturating_duration_since(*at) < LATELY);
        let Some((before, _)) = self.costly.insert(folder.to_owned(), (cost, now)) else {
            return;
        };
        let rest = long(cost.min(before));
        if rest >= Duration::from_secs(1) {
            crate::index::trace(|| {
                let folder = folder.display();
                format!("{folder} took {before:.1?} and {cost:.1?}, rests {rest:.1?}")
            });
        }
        self.resting.insert(folder.to_owned(), now + rest);
    }

    /// `folder` did not answer. What waits there is looked at in a while.
    pub fn later(&mut self, folder: &Path) {
        self.resting
            .insert(folder.to_owned(), Instant::now() + LONGEST);
    }

    /// The journal position nothing that waits here lies before.
    pub fn from(&self) -> Option<i64> {
        self.waiting.values().map(|w| w.from).min()
    }
}

/// The time all changes together may take: a few seconds at once, and a
/// share of all time after that. With none left, changes wait where they are
/// told. Should they overflow there, one pass over every folder finds them.
/// Each drive has its own, so that a slow one holds up no other, and those
/// that use theirs up have one share between them.
pub struct Allowance {
    left: f64,
    at: Instant,
    // How many drives are short of time, and whether this is one of them.
    short: Arc<AtomicUsize>,
    counted: bool,
}

const SHARE: f64 = 0.2;
const SAVED: f64 = 3.;
// However much was overdrawn at once, as by one huge folder that rests by
// itself, the others wait no longer than this over SHARE.
const OWED: f64 = -0.6;

impl Allowance {
    pub fn new(short: Arc<AtomicUsize>) -> Self {
        Self {
            left: SAVED,
            at: Instant::now(),
            short,
            counted: false,
        }
    }

    // Among how many drives the share is divided for this one.
    fn among(&self) -> f64 {
        let others = self.short.load(Ordering::Relaxed) - usize::from(self.counted);
        (others + 1) as f64
    }

    fn refill(&mut self, now: Instant) {
        let (past, among) = (now.saturating_duration_since(self.at), self.among());
        let left = self.left + past.as_secs_f64() * SHARE / among;
        self.left = left.min(SAVED / among);
        self.at = now;
        // It is short from when nothing is left until some is saved again.
        if self.counted && self.left >= SAVED / among / 2. {
            self.counted = false;
            self.short.fetch_sub(1, Ordering::Relaxed);
        }
    }

    pub fn spend(&mut self, cost: Duration, now: Instant) {
        self.refill(now);
        self.left = (self.left - cost.as_secs_f64()).max(OWED / self.among());
        if self.left < 0. && !self.counted {
            self.counted = true;
            self.short.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// How long until there is some left again.
    pub fn wait(&mut self, now: Instant) -> Duration {
        self.refill(now);
        if self.left >= 0. {
            return Duration::ZERO;
        }
        Duration::from_secs_f64(-self.left * self.among() / SHARE).max(Duration::from_millis(1))
    }
}

impl Drop for Allowance {
    fn drop(&mut self) {
        self.short
            .fetch_sub(usize::from(self.counted), Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_folder_rests_by_what_it_costs_and_its_last_change_is_kept() {
        let (busy, quiet) = (Path::new("busy"), Path::new("quiet"));
        let mut changes = Changes::default();
        let now = Instant::now();
        changes.whole(busy, 7);
        assert_eq!(changes.next(now), Some(Duration::ZERO));
        assert_eq!(changes.due(now), [busy]);
        assert!(changes.take(busy).unwrap().names.is_none());
        changes.done(busy, SECOND / 10);
        changes.done(busy, SECOND / 10);
        assert!(changes.next(now).is_none());

        // Changed again while it rests, it waits. Another folder does not.
        changes.name(busy, "a", 9);
        changes.name(quiet, "b", 12);
        changes.name(quiet, "c", 15);
        assert_eq!(changes.from(), Some(9));
        assert_eq!(changes.due(now), [quiet]);
        assert_eq!(changes.take(quiet).unwrap().names.unwrap().len(), 2);
        changes.done(quiet, Duration::from_micros(50));
        changes.name(quiet, "d", 16);
        assert_eq!(changes.next(now), Some(Duration::ZERO));
        changes.take(quiet);
        let left = changes.next(now).unwrap();
        assert!(left > SECOND && left < SECOND * 3, "{left:?}");
        assert_eq!(changes.due(now + SECOND * 3), [busy]);
    }

    #[test]
    fn a_folder_slow_to_list_once_does_not_hide_its_next_change() {
        let mut changes = Changes::default();
        let folder = Path::new("small");
        let mut left = |took: &[Duration]| {
            for &cost in took {
                changes.done(folder, cost);
            }
            changes.whole(folder, 0);
            changes.next(Instant::now()).unwrap()
        };
        // As when the disk stalls while a small folder is listed.
        let quick = Duration::from_micros(50);
        assert_eq!(left(&[SECOND * 2]), Duration::ZERO);
        assert_eq!(left(&[quick, SECOND * 2, quick]), Duration::ZERO);
        // Costly twice in a row it rests, by the less of the two.
        let once = left(&[SECOND / 10, SECOND * 2]);
        assert!(once > SECOND && once <= SECOND * 2, "{once:?}");
        let long = left(&[SECOND * 2]);
        assert!(long > SECOND * 4 && long <= SECOND * 5, "{long:?}");
    }

    #[test]
    fn a_folder_that_does_not_answer_is_asked_later() {
        let mut changes = Changes::default();
        let folder = Path::new("away");
        changes.whole(folder, 0);
        changes.done(folder, Duration::from_micros(50));
        changes.later(folder);
        let left = changes.next(Instant::now()).unwrap();
        assert!(left > SECOND * 4 && left <= SECOND * 5, "{left:?}");
    }

    #[test]
    fn too_many_names_are_listed_whole() {
        let mut changes = Changes::default();
        for i in 0..=NAMES {
            changes.name(Path::new("a"), &i.to_string(), 0);
        }
        assert!(changes.take(Path::new("a")).unwrap().names.is_none());
    }

    #[test]
    fn work_without_end_gets_its_share_and_no_more() {
        let mut now = Instant::now();
        let mut allowance = Allowance::new(Arc::default());
        let start = now;
        let mut worked = Duration::ZERO;
        while now - start < SECOND * 100 {
            let wait = allowance.wait(now);
            now += wait;
            if wait.is_zero() {
                let cost = Duration::from_millis(50);
                now += cost;
                allowance.spend(cost, now);
                worked += cost;
            }
        }
        let share = worked.as_secs_f64() / 100.;
        assert!((0.15..0.26).contains(&share), "{share}");
        // One huge piece of work does not hold up the rest for long.
        allowance.spend(SECOND * 60, now);
        assert!(allowance.wait(now) <= SECOND * 3);
        assert!(allowance.wait(now + SECOND * 4).is_zero());
    }

    #[test]
    fn drives_that_always_change_have_one_share_between_them() {
        let start = Instant::now();
        let short = Arc::<AtomicUsize>::default();
        let mut all: Vec<_> = (0..6).map(|_| Allowance::new(short.clone())).collect();
        let quiet = all.pop().unwrap();
        let mut worked = Duration::ZERO;
        for step in 0..20_000 {
            let now = start + Duration::from_millis(5) * step;
            for allowance in &mut all {
                if allowance.wait(now).is_zero() {
                    let cost = Duration::from_millis(50);
                    allowance.spend(cost, now);
                    worked += cost;
                }
            }
        }
        // Their first few seconds come on top.
        let share = worked.as_secs_f64() / 100.;
        assert!((0.15..0.45).contains(&share), "{share}");
        assert_eq!(short.load(Ordering::Relaxed), 5);
        // Once quiet again, or closed, a drive takes nothing from the others.
        all[0].wait(start + SECOND * 200);
        assert_eq!(short.load(Ordering::Relaxed), 4);
        drop((all, quiet));
        assert_eq!(short.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_new_change_does_not_wait_for_all_before_it() {
        let mut changes = Changes::default();
        let all = ["1", "2", "3", "4", "5"].map(Path::new);
        for path in all {
            changes.whole(path, 0);
        }
        let due = changes.due(Instant::now());
        assert_eq!(due, ["1", "5", "2", "4", "3"].map(Path::new));
    }

    #[test]
    fn failures_in_a_row_wait_longer_and_later_ones_begin_anew() {
        let mut wait = Duration::ZERO;
        let mut all = vec![];
        for _ in 0..8 {
            wait = retry(wait, Duration::ZERO);
            all.push(wait.as_secs());
        }
        assert_eq!(all, [1, 2, 4, 8, 16, 32, 60, 60]);
        assert_eq!(retry(wait, SECOND * 30), SECOND * 60);
        assert_eq!(retry(wait, SECOND * 61), SECOND);
    }

    #[test]
    fn a_rest_stays_between_its_limits() {
        assert_eq!(rest(SECOND, 10, SECOND), SECOND * 10);
        assert_eq!(rest(Duration::ZERO, 10, SECOND), SECOND);
        assert_eq!(rest(SECOND * 3600, 10, SECOND), MOST);
    }
}
