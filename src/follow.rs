//! Folders that were renamed or moved outside the app: a search limited to
//! one, saved or on screen, goes with it. Each is known by its mark, never by
//! its name. See src/moves.rs.
//!
//! The marks of the places of saved searches are in places.json beside the
//! preferences, so that they are followed after a restart too.
use super::*;
use biteverything::{
    index::Snapshot,
    moves::{self, Mark},
};
use scope::Gone;
use std::{collections::HashMap, fs, io::Read as _, sync::Weak};

type Marks = HashMap<PathBuf, Mark>;

/// The file is never near this large.
const LARGEST: u64 = 1 << 20;
/// How long to wait before a folder that is gone is looked for again, while
/// the index changes. Twice as long each time, up to the second.
const REST: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(60)];

#[derive(Default)]
pub(super) struct Follow {
    // The number the index had for each place, and its mark if it has one. The
    // number is 0 where the disk is to be asked again once the place is there:
    // its drive may have another number by then, of which the mark would not
    // tell.
    known: HashMap<PathBuf, (u64, Option<Mark>)>,
    // The marks as they are in the file, once it was read.
    kept: Option<Marks>,
    // A look is under way.
    looking: bool,
    // What the last one was for.
    seen: Option<(Weak<Snapshot>, Option<PathBuf>)>,
    // The folders gone at the last look, when it was, and how long to wait.
    gone: Vec<PathBuf>,
    rest: Option<(Instant, Duration)>,
}

/// What came of a look.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Found {
    marks: Vec<(PathBuf, u64, Option<Mark>)>,
    // From, to and the mark of each folder that moved.
    moved: Vec<(PathBuf, PathBuf, Mark)>,
}

impl Follow {
    /// The places are others now.
    pub(super) fn stale(&mut self) {
        self.seen = None;
    }
}

fn file() -> Option<PathBuf> {
    // Only a test with a home of its own may write there.
    #[cfg(test)]
    std::env::var_os("BIT_DESK_HOME")?;
    Some(platform::config().ok()?.with_file_name("places.json"))
}

fn read(file: &Path) -> Marks {
    // Nothing is lost with it but what the folders tell again. Never a pipe,
    // nor a file of any size, in its place.
    let mut bytes = vec![];
    if fs::metadata(file).is_ok_and(|m| m.is_file())
        && let Ok(file) = fs::File::open(file)
    {
        let _ = file.take(LARGEST).read_to_end(&mut bytes);
    }
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn write(file: &Path, marks: &Marks) {
    if marks.is_empty() {
        let _ = fs::remove_file(file);
    } else if let Ok(bytes) = serde_json::to_vec_pretty(marks) {
        let _ = platform::put(file, &bytes);
    }
}

fn says(moved: &[(PathBuf, PathBuf)]) -> Option<String> {
    let (from, to) = match moved {
        [] => return None,
        [one] => one,
        _ => {
            let n = moved.len();
            return Some(format!(
                "{n} folders were renamed or moved. The searches in them follow."
            ));
        }
    };
    let (old, new) = (actions::quoted(from), actions::quoted(to));
    Some(if from.file_name() == to.file_name() {
        format!("{old} was moved. Searches in it follow.")
    } else {
        format!("{old} is called {new} now. Searches in it follow.")
    })
}

impl App {
    /// See whether a place searched is another folder by now, or somewhere
    /// else. Called with every frame, and does nothing where the index is the
    /// one seen last. The disk is asked away from the window.
    pub(super) fn follow_moves(&mut self) {
        let (scope, follow) = (&self.query.scope, &mut self.follow);
        if follow.looking || self.loading || self.results.snapshot.scanning {
            return;
        }
        // Another place would close it.
        if self.disk.is_some() {
            return;
        }
        let snapshot = &self.results.snapshot;
        let same = |seen: &(Weak<Snapshot>, _)| {
            seen.0.as_ptr() == Arc::as_ptr(snapshot) && seen.1 == *scope
        };
        if follow.seen.as_ref().is_some_and(same) {
            return;
        }
        let saved: Vec<_> = self
            .prefs
            .saved
            .iter()
            .filter_map(|s| s.place.as_ref())
            .collect();
        if follow.kept.is_none() {
            let kept = file().map(|f| read(&f)).unwrap_or_default();
            for (path, mark) in &kept {
                follow.known.insert(path.clone(), (0, Some(*mark)));
            }
            follow.kept = Some(kept);
        }
        let mut places: Vec<PathBuf> = saved.iter().copied().chain(scope).cloned().collect();
        places.sort();
        places.dedup();
        follow.known.retain(|p, _| places.binary_search(p).is_ok());
        // Known by now, and not written yet.
        let marks = saved.iter().filter_map(|p| {
            let mark = follow.known.get(*p)?.1?;
            Some(((*p).clone(), mark))
        });
        let marks: Marks = marks.collect();
        let kept = follow.kept.as_ref();
        // Preferences that could not be opened may have other searches.
        let keep = (kept.is_some_and(|k| *k != marks) && !preferences::unread()).then_some(marks);

        let (mut new, mut gone) = (vec![], vec![]);
        for path in places {
            if let Some(folder) = snapshot.find(&path) {
                let id = folder.id();
                if self.follow.known.get(&path).is_none_or(|k| k.0 != id) {
                    new.push((path, id));
                }
                continue;
            }
            let missing = self.place_gone(&path) == Some(Gone::Missing);
            if let Some((id, mark)) = self.follow.known.get_mut(&path) {
                *id = 0;
                gone.extend(mark.filter(|_| missing).map(|mark| (path, mark)));
            }
        }
        let snapshot = snapshot.clone();
        let follow = &mut self.follow;
        // One that stays gone is not looked for with every change on the disk.
        if gone.iter().map(|g| &g.0).ne(&follow.gone) {
            follow.gone = gone.iter().map(|g| g.0.clone()).collect();
            follow.rest = None;
        }
        let left = (follow.rest).map_or(Duration::ZERO, |(at, rest)| {
            rest.saturating_sub(at.elapsed())
        });
        let wait = !gone.is_empty() && !left.is_zero();
        if wait {
            gone.clear();
            if let Some(ctx) = self.window.get() {
                ctx.request_repaint_after(left);
            }
        } else {
            follow.seen = Some((Arc::downgrade(&snapshot), self.query.scope.clone()));
        }
        if !gone.is_empty() {
            let rest = follow.rest.map_or(REST[0], |(_, r)| (r * 2).min(REST[1]));
            follow.rest = Some((Instant::now(), rest));
        }
        if new.is_empty() && gone.is_empty() && keep.is_none() {
            return;
        }
        if keep.is_some() {
            follow.kept.clone_from(&keep);
        }
        follow.looking = true;
        let (send, window) = (self.news.0.clone(), self.window.clone());
        std::thread::spawn(move || {
            if let (Some(marks), Some(file)) = (keep, file()) {
                write(&file, &marks);
            }
            let mark = |(path, id): (PathBuf, u64)| {
                let mark = moves::mark(&path);
                (path, id, mark)
            };
            let find = |(from, mark): (PathBuf, Mark)| {
                let to = moves::moved(&snapshot, &from, &mark)?;
                Some((from, to, mark))
            };
            let found = Found {
                marks: new.into_iter().map(mark).collect(),
                moved: gone.into_iter().filter_map(find).collect(),
            };
            // Before the window hears of it, which may let go of its own.
            drop(snapshot);
            let _ = send.send(News::Followed(found));
            if let Some(ctx) = window.get() {
                ctx.request_repaint();
            }
        });
    }

    /// Take in what came of a look.
    pub(super) fn followed(&mut self, found: Found) {
        self.follow.looking = false;
        let some = !found.marks.is_empty() || !found.moved.is_empty();
        for (path, id, mark) in found.marks {
            // One that is not there by now, which the index has yet to see, is
            // still the folder it was.
            let was = self.follow.known.get(&path).and_then(|k| k.1);
            let mark = mark.or(was.filter(|m| m.id == id));
            self.follow.known.insert(path, (id, mark));
        }
        // Not one that was renamed in the app or taken off meanwhile.
        let mut moved = found.moved;
        let saved = &self.prefs.saved;
        moved.retain(|(from, ..)| {
            self.query.scope.as_ref() == Some(from)
                || saved.iter().any(|s| s.place.as_ref() == Some(from))
        });
        let to = |path: &Path| moved.iter().find(|m| m.0 == path).map(|m| m.1.clone());
        let done = moved.is_empty() || self.move_places(to);
        for (from, to, mark) in &moved {
            self.follow.known.insert(to.clone(), (mark.id, Some(*mark)));
            if !done {
                // It was told why. Not again with every look.
                self.follow.known.insert(from.clone(), (mark.id, None));
            }
        }
        if some {
            self.follow.stale();
        }
        let moved: Vec<_> = moved.into_iter().map(|m| (m.0, m.1)).collect();
        if done && let Some(text) = says(&moved) {
            self.notify(text);
        }
    }
}
