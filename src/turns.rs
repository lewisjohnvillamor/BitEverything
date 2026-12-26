//! How many threads wait for a drive at a time. One that does not answer can
//! hold them for minutes, or until it is unplugged. It is to hold up no other
//! drive then, and not to gather more and more of them.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

/// The most for all drives together.
const ALL: usize = 8;

type Taken = Arc<Mutex<HashMap<PathBuf, usize>>>;

pub(super) struct Turns {
    /// The most for one drive.
    most: usize,
    taken: Taken,
}

/// Kept for as long as the drive is asked.
#[derive(Debug)]
pub(super) struct Turn {
    drive: PathBuf,
    taken: Taken,
}

impl Turns {
    pub(super) fn new(most: usize) -> Self {
        Self {
            most,
            taken: Taken::default(),
        }
    }

    /// A turn to ask the drive that `path` is on, unless as many as may are
    /// waiting for it.
    pub(super) fn take(&self, path: &Path) -> Option<Turn> {
        let drive = biteverything::drive(path);
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        let here = taken.get(&drive).copied().unwrap_or(0);
        if here >= self.most || taken.values().sum::<usize>() >= ALL {
            return None;
        }
        taken.insert(drive.clone(), here + 1);
        Some(Turn {
            drive,
            taken: self.taken.clone(),
        })
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = taken.get_mut(&self.drive) {
            *n -= 1;
            if *n == 0 {
                taken.remove(&self.drive);
            }
        }
    }
}

#[test]
fn a_drive_that_does_not_answer_leaves_the_others_their_turns() {
    // Letters on Windows, volumes on a Mac, and what is always mounted on
    // Linux.
    let (one, other) = match std::env::consts::OS {
        "windows" => (r"C:\a", r"D:\a"),
        "macos" => ("/Volumes/One/a", "/Volumes/Other/a"),
        _ => ("/proc/a", "/a"),
    };
    let (one, other) = (Path::new(one), Path::new(other));
    assert_ne!(biteverything::drive(one), biteverything::drive(other));
    let turns = Turns::new(2);
    let held = [turns.take(one).unwrap(), turns.take(one).unwrap()];
    assert!(turns.take(one).is_none());
    drop(turns.take(other).unwrap());
    let [first, second] = held;
    drop(first);
    let third = turns.take(one).unwrap();
    assert!(turns.take(one).is_none());
    drop((second, third));
    assert!(turns.taken.lock().unwrap().is_empty());
    // However many drives there are.
    let turns = Turns::new(ALL + 1);
    let held: Vec<_> = (0..ALL).map(|_| turns.take(one).unwrap()).collect();
    assert!(turns.take(other).is_none());
    drop(held);
    assert!(turns.take(other).is_some());
}
