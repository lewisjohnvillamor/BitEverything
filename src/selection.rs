//! Which results a person has picked. What is kept is their paths and not
//! their rows, so results that change while the disk does never turn one
//! picked file into another.
use biteverything::{index::Kind, search::Results, sizes::Totals};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};

/// How many of the picked are looked up one by one when the results change.
/// With more it is quicker to go through the results once.
const FEW: usize = 8;

/// The rows on show, as the selection needs to know them.
pub trait Rows {
    fn len(&self) -> usize;
    fn path(&self, row: usize) -> PathBuf;
    /// None for a folder, whose size is that of all it holds.
    fn size(&self, row: usize) -> Option<u64>;
    fn position(&self, path: &Path) -> Option<usize>;
}

impl Rows for Results {
    fn len(&self) -> usize {
        self.hits.len()
    }
    fn path(&self, row: usize) -> PathBuf {
        Results::path(self, row)
    }
    fn size(&self, row: usize) -> Option<u64> {
        let (_, e) = self.row(row);
        (e.kind() != Kind::Folder).then(|| e.size())
    }
    fn position(&self, path: &Path) -> Option<usize> {
        Results::position(self, path)
    }
}

/// What is picked, added up.
#[derive(Clone, Copy)]
pub struct Sum {
    pub bytes: u64,
    pub folders: usize,
    /// Folders of which it is not known what they take.
    pub unknown: usize,
}

#[derive(Default)]
pub struct Selection {
    // Whether anything was picked by hand since the last new search. Until
    // then the row the arrow keys start from stands in for a selection.
    chosen: bool,
    items: HashMap<PathBuf, Option<u64>>,
    // Where Shift reaches from.
    anchor: Option<PathBuf>,
    // The sum, until something else is picked, and the folder totals it is by.
    sum: Option<Sum>,
    by: Weak<Totals>,
}

impl Selection {
    pub fn chosen(&self) -> bool {
        self.chosen
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn contains(&self, path: &Path) -> bool {
        self.items.contains_key(path)
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    /// How many of the picked are folders.
    pub fn folders(&self) -> usize {
        self.items.values().filter(|size| size.is_none()).count()
    }
    /// What all of it takes, by what folders take. What lies in a picked
    /// folder is counted once.
    pub fn sum(&mut self, totals: Option<&Arc<Totals>>) -> Sum {
        let by = totals.map_or_else(Weak::new, Arc::downgrade);
        if let Some(sum) = self.sum
            && by.ptr_eq(&self.by)
        {
            return sum;
        }
        let takes = |path: &Path| totals?.folder(path);
        let folders = self.folders();
        let counted = |above: &Path| {
            self.items.get(above).is_some_and(Option::is_none) && takes(above).is_some()
        };
        let (mut bytes, mut unknown) = (0_u64, 0);
        for (path, size) in &self.items {
            if folders > 0 && path.ancestors().skip(1).any(counted) {
                continue;
            }
            match size.or_else(|| takes(path)) {
                Some(size) => bytes = bytes.saturating_add(size),
                None => unknown += 1,
            }
        }
        let sum = Sum {
            bytes,
            folders,
            unknown,
        };
        (self.sum, self.by) = (Some(sum), by);
        sum
    }

    /// Pick this row and nothing else.
    pub fn only(&mut self, rows: &impl Rows, row: usize) {
        self.sum = None;
        let path = rows.path(row);
        self.chosen = true;
        self.items.clear();
        self.items.insert(path.clone(), rows.size(row));
        self.anchor = Some(path);
    }

    /// Add this row, or take it away again.
    pub fn toggle(&mut self, rows: &impl Rows, row: usize) {
        self.sum = None;
        let path = rows.path(row);
        self.chosen = true;
        if self.items.remove(&path).is_none() {
            self.items.insert(path.clone(), rows.size(row));
        }
        self.anchor = Some(path);
    }

    /// Pick everything from where the last plain click was, or from `start`
    /// when there was none, to this row. `add` keeps what was picked before.
    pub fn reach(&mut self, rows: &impl Rows, start: usize, row: usize, add: bool) {
        self.sum = None;
        let from = self
            .anchor
            .as_ref()
            .and_then(|p| rows.position(p))
            .unwrap_or(start.min(rows.len().saturating_sub(1)));
        if !add {
            self.items.clear();
        }
        self.chosen = true;
        self.anchor = Some(rows.path(from));
        for i in from.min(row)..=from.max(row) {
            self.items.insert(rows.path(i), rows.size(i));
        }
    }

    /// Pick every row there is, up to `most`.
    pub fn all(&mut self, rows: &impl Rows, most: usize) {
        self.sum = None;
        self.items = (0..rows.len().min(most))
            .map(|i| (rows.path(i), rows.size(i)))
            .collect();
        self.chosen = true;
    }

    /// Keep to what the new rows still hold. A file that left the list is no
    /// longer picked, since nobody could see that it was. When that leaves
    /// none, the row is returned for the arrow keys to go on from: that of
    /// the first thing after what was picked.
    pub fn follow(&mut self, old: &impl Rows, rows: &impl Rows) -> Option<usize> {
        self.sum = None;
        if self.items.is_empty() {
            return None;
        }
        if self.items.len() <= FEW {
            let was = self.items.clone();
            self.items.retain(|path, size| {
                let row = rows.position(path);
                if let Some(row) = row {
                    *size = rows.size(row);
                }
                row.is_some()
            });
            return self
                .items
                .is_empty()
                .then(|| after(&was, old, rows))
                .flatten();
        }
        let mut kept = HashMap::with_capacity(self.items.len());
        for i in 0..rows.len() {
            if let Some((path, _)) = self.items.remove_entry(&rows.path(i)) {
                kept.insert(path, rows.size(i));
                if self.items.is_empty() {
                    break;
                }
            }
        }
        let gone = std::mem::replace(&mut self.items, kept);
        self.items
            .is_empty()
            .then(|| after(&gone, old, rows))
            .flatten()
    }

    /// The paths picked, in the order they are listed.
    pub fn paths(&self, rows: &impl Rows) -> Vec<PathBuf> {
        if self.items.len() == 1 {
            return self.items.keys().cloned().collect();
        }
        let mut found = Vec::with_capacity(self.items.len());
        for i in 0..rows.len() {
            if found.len() == self.items.len() {
                break;
            }
            let path = rows.path(i);
            if self.contains(&path) {
                found.push(path);
            }
        }
        found
    }
}

// Where in the `new` rows the first thing is that came after the first of the
// `gone` ones: right below what lay above it, whatever else came or went.
fn after(gone: &HashMap<PathBuf, Option<u64>>, old: &impl Rows, new: &impl Rows) -> Option<usize> {
    let first = (0..old.len()).find(|&i| gone.contains_key(&old.path(i)))?;
    let mut above = (0..first).rev().take(50);
    Some(
        above
            .find_map(|i| new.position(&old.path(i)))
            .map_or(0, |i| i + 1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Rows for Vec<(&str, Option<u64>)> {
        fn len(&self) -> usize {
            self.as_slice().len()
        }
        fn path(&self, row: usize) -> PathBuf {
            self[row].0.into()
        }
        fn size(&self, row: usize) -> Option<u64> {
            self[row].1
        }
        fn position(&self, path: &Path) -> Option<usize> {
            self.iter().position(|r| Path::new(r.0) == path)
        }
    }

    fn rows(names: &'static str) -> Vec<(&'static str, Option<u64>)> {
        names
            .split(' ')
            .map(|n| (n, (!n.ends_with('/')).then_some(10)))
            .collect()
    }
    fn picked(s: &Selection, rows: &impl Rows) -> String {
        let paths = s.paths(rows);
        let names: Vec<_> = paths.iter().map(|p| p.to_str().unwrap()).collect();
        names.join(" ")
    }

    #[test]
    fn clicks_pick_as_in_a_file_manager() {
        let list = rows("a b c d/ e f");
        let mut s = Selection::default();
        assert!(!s.chosen());
        s.only(&list, 1);
        s.toggle(&list, 3);
        assert_eq!(picked(&s, &list), "b d/");
        let sum = s.sum(None);
        assert_eq!((sum.bytes, sum.folders, sum.unknown), (10, 1, 1));
        // Shift reaches from the last row clicked, up or down.
        s.reach(&list, 0, 5, false);
        assert_eq!(picked(&s, &list), "d/ e f");
        s.reach(&list, 0, 2, false);
        assert_eq!(picked(&s, &list), "c d/");
        s.reach(&list, 0, 4, true);
        assert_eq!(picked(&s, &list), "c d/ e");
        // Taking the last one away leaves nothing picked, not the first row.
        s.only(&list, 4);
        s.toggle(&list, 4);
        assert!(s.chosen() && s.is_empty());
        s.all(&list, 4);
        assert_eq!(picked(&s, &list), "a b c d/");
        // With no click before it, Shift reaches from the row given.
        s.clear();
        s.reach(&list, 0, 2, false);
        assert_eq!(picked(&s, &list), "a b c");
    }

    #[test]
    fn folders_count_for_what_they_hold_and_nothing_counts_twice() {
        use biteverything::index::{Directory, Snapshot};
        let list = |path: &str, items: &[(&str, bool, u64)]| {
            let mut dir = Directory::new(Arc::from(Path::new(path)));
            for (name, folder, size) in items {
                dir.push(name, *folder, *size, 1);
            }
            dir
        };
        let data = Arc::new(Snapshot::from_dirs(vec![
            list("/a", &[("b", true, 0), ("shut", true, 0), ("x", false, 5)]),
            list("/a/b", &[("c", true, 0), ("y", false, 70)]),
            list("/a/b/c", &[("z", false, 900)]),
        ]));
        let totals = data.sizes.at(&data);
        let rows = vec![
            ("/a/b", None),
            ("/a/b/c", None),
            ("/a/b/c/z", Some(900)),
            ("/a/x", Some(5)),
            ("/a/shut", None),
        ];
        let mut s = Selection::default();
        s.reach(&rows, 0, 3, false);
        let sum = |s: &mut Selection, totals| {
            let sum = s.sum(totals);
            (sum.bytes, sum.folders, sum.unknown)
        };
        assert_eq!(sum(&mut s, None), (905, 2, 2));
        // As soon as they are added up, and after every change of the list.
        assert_eq!(sum(&mut s, totals.as_ref()), (975, 2, 0));
        s.toggle(&rows, 0);
        assert_eq!(sum(&mut s, totals.as_ref()), (905, 1, 0));
        s.toggle(&rows, 4);
        assert_eq!(sum(&mut s, totals.as_ref()), (905, 2, 1));
    }

    #[test]
    fn a_change_of_the_list_never_moves_the_selection_to_another_file() {
        let list = rows("a b c d e f g h i j k l");
        let mut s = Selection::default();
        for few in [true, false] {
            s.only(&list, 1);
            s.toggle(&list, 2);
            if !few {
                s.reach(&list, 0, 11, true);
            }
            // New files on top, a gone, b gone, the rest in another order.
            let now = rows("x y l k j i h g f e d c");
            assert_eq!(s.follow(&list, &now), None);
            assert!(!s.contains(Path::new("b")) && !s.contains(Path::new("x")));
            let left = if few { "c" } else { "l k j i h g f e d c" };
            assert_eq!(picked(&s, &now), left);
        }
        // The arrow keys go on right after what went.
        for (now, at) in [("a e f", 1), ("x a y e f", 2), ("e f", 0)] {
            s.only(&list, 1);
            s.reach(&list, 0, 3, false);
            assert_eq!(s.follow(&list, &rows(now)), Some(at), "{now}");
        }
        s.only(&list, 0);
        s.reach(&list, 0, 11, false);
        // Everything picked is gone: nothing stands in for it.
        assert_eq!(s.follow(&list, &rows("x y z")), Some(0));
        assert!(s.chosen() && s.is_empty());
        assert_eq!(picked(&s, &rows("x y z")), "");
    }
}
