//! The list there is before anything is typed: the newest files, without those
//! that programs write all day.
use super::*;
use crate::folders::of_programs;
use std::ops::Range;

/// Where programs keep files in a snapshot.
pub(super) struct Programs<'a> {
    snapshot: &'a Snapshot,
    // For each run, the locations the person chose in such a place. What is
    // below them is judged by itself.
    chosen: Vec<Vec<(Range<usize>, PathBuf)>>,
}

impl<'a> Programs<'a> {
    /// None unless the query is one that leaves them out.
    pub fn of(query: &'a Query, snapshot: &'a Snapshot) -> Option<Self> {
        let own = query.own.as_ref().filter(|_| query.starts())?;
        let mut places = vec![];
        for place in own.iter() {
            if of_programs(place) {
                places.push(place.clone());
            }
            // Not AppData itself is judged so, but the three folders in it.
            let name = place.file_name();
            if name.is_some_and(|n| n.eq_ignore_ascii_case("AppData")) {
                places.extend(["Local", "LocalLow", "Roaming"].map(|n| place.join(n)));
            }
        }
        let chosen = snapshot.runs.iter().map(|run| {
            let ranges = places.iter().map(|p| (run.subtree_of(p), p.clone()));
            ranges.filter(|(r, _)| !r.is_empty()).collect()
        });
        Some(Self {
            chosen: chosen.collect(),
            snapshot,
        })
    }

    /// Puts the entries of block `si` that are not of programs into `spans`,
    /// for its folders that are `live`. Returns whether any were left out.
    pub fn others(
        &self,
        si: usize,
        live: impl Fn(usize) -> bool,
        spans: &mut Vec<Range<usize>>,
    ) -> bool {
        let shelf = &self.snapshot.shelves[si];
        let block = &*shelf.block;
        let chosen = &self.chosen[shelf.run as usize];
        let mut vendors = Vendors::default();
        let mut doors = block.doors().iter().map(|&e| e as usize).peekable();
        let mut left_out = false;
        let mut add = |r: Range<usize>| match spans.last_mut() {
            _ if r.is_empty() => {}
            Some(last) if last.end == r.start => last.end = r.end,
            _ => spans.push(r),
        };
        for fi in 0..block.len() {
            let entries = block.range(fi);
            if entries.is_empty() || !live(fi) {
                continue;
            }
            let noisy =
                block.noisy(fi) || block.vendored(fi) && vendors.hold(self.snapshot, block, fi);
            if noisy {
                let ordinal = shelf.start + fi;
                let mut around = chosen
                    .iter()
                    .filter(|(r, _)| r.contains(&ordinal))
                    .peekable();
                let path = around.peek().map(|_| block.path(fi));
                let folder = Folder { block, index: fi };
                if around.all(|(_, top)| {
                    let path = path.as_deref().unwrap_or(top);
                    vendors.noisy_below(self.snapshot, folder, path, top)
                }) {
                    left_out = true;
                    continue;
                }
            }
            // The folders of programs among what it lists.
            let mut from = entries.start;
            while let Some(door) = doors.next_if(|&e| e < entries.end) {
                if door >= from {
                    add(from..door);
                    from = door + 1;
                    left_out = true;
                }
            }
            add(from..entries.end);
        }
        left_out
    }

    /// Whether any are left out of the whole list.
    pub fn leave_out(&self) -> bool {
        let mut spans = vec![];
        (0..self.snapshot.shelves.len()).any(|si| {
            let shelf = &self.snapshot.shelves[si];
            let run = &self.snapshot.runs[shelf.run as usize];
            spans.clear();
            self.others(si, |fi| !run.dead(shelf.start + fi), &mut spans)
        })
    }
}

impl Query {
    /// Whether this is the list there is before anything is typed, and files
    /// of programs are to be left out of it.
    pub(super) fn starts(&self) -> bool {
        let newest = match self.sort {
            Sort::Best => !self.descending,
            Sort::Modified => self.descending,
            _ => false,
        };
        self.own.is_some()
            && newest
            && self.text.trim().is_empty()
            && self.scope.is_none()
            && self.within.is_empty()
    }

    /// That list. Where only files of programs are there, it is those: an
    /// empty one would say that there is nothing.
    pub(super) fn start_list(
        &self,
        before: Option<(&Query, &Results)>,
        snapshot: Arc<Snapshot>,
        cancel: &(dyn Fn() -> bool + Sync),
    ) -> Option<Results> {
        let same = before.filter(|(_, earlier)| !earlier.all_the_same);
        let listed = self.follow_live(same, snapshot.clone(), cancel, None)?;
        if listed.total > 0 || !listed.left_out {
            return Some(listed);
        }
        let all = |q: &Query| Query {
            own: None,
            ..q.clone()
        };
        let was = before.filter(|(_, earlier)| earlier.all_the_same);
        let was = was.map(|(q, earlier)| (all(q), earlier));
        let was = was.as_ref().map(|(q, earlier)| (q, *earlier));
        Some(Results {
            all_the_same: true,
            ..all(self).follow_live(was, snapshot, cancel, None)?
        })
    }
}

impl Results {
    /// Whether a window that shows `other` would show just the same of these,
    /// but for how many files are indexed.
    pub fn looks_like(&self, other: &Results) -> bool {
        let told = |r: &Results| {
            let s = &r.snapshot;
            (
                (r.total, r.hits.len(), r.unread, r.short),
                (r.left_out, r.partial, r.loose, s.count == 0),
                (s.scanning, s.restored, s.missing, s.watch_failed),
                (s.skipped, s.unwatched),
            )
        };
        // While it is still being filled the window counts along.
        !self.snapshot.scanning
            && told(self) == told(other)
            && self.snapshot.checking == other.snapshot.checking
            && self.problem == other.problem
            && self.corrected == other.corrected
            && self.hits.iter().zip(&other.hits).all(|(a, b)| {
                let ((folder, e), (at, was)) =
                    (self.snapshot.resolve(*a), other.snapshot.resolve(*b));
                let same = std::ptr::eq(folder.block, at.block) && a.entry == b.entry;
                same || (e.kind(), e.size(), e.modified())
                    == (was.kind(), was.size(), was.modified())
                    && folder.name(e) == at.name(was)
                    && folder.path() == at.path()
            })
    }

    /// Whether every folder listed takes as much in `now` as it did in
    /// `before`.
    pub fn weighs_alike(&self, before: Option<&Totals>, now: Option<&Totals>) -> bool {
        let (Some(before), Some(now)) = (before, now) else {
            return before.is_none() && now.is_none();
        };
        self.hits.iter().all(|hit| {
            let block = &*self.snapshot.shelves[hit.dir as usize].block;
            let e = hit.entry as usize;
            let of = |totals| Listed::new(totals, block).of(e);
            block.entries[e].kind() != Kind::Folder || of(before) == of(now)
        })
    }
}
