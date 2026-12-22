//! Which results a person has picked. What is kept is their paths and not
//! their rows, so results that change while the disk does never turn one
//! picked file into another.
use biteverything::{index::Kind, search::Results};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

/// How many of the picked are looked up one by one when the results change.
/// With more it is quicker to go through the results once.
const FEW: usize = 8;

/// The rows on show, as the selection needs to know them.
pub trait Rows {
    fn len(&self) -> usize;
    fn path(&self, row: usize) -> PathBuf;
    /// None for a folder, which has no size of its own.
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

#[derive(Default)]
pub struct Selection {
    // Whether anything was picked by hand since the last new search. Until
    // then the row the arrow keys start from stands in for a selection.
    chosen: bool,
    items: HashMap<PathBuf, Option<u64>>,
    // Where Shift reaches from.
    anchor: Option<PathBuf>,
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
    /// The size of the files picked, and how many of the picked are folders.
    pub fn size(&self) -> (u64, usize) {
        let sizes = self.items.values().flatten();
        let files = sizes.clone().count();
        (
            sizes.fold(0, |sum: u64, n| sum.saturating_add(*n)),
            self.items.len() - files,
        )
    }

    /// Pick this row and nothing else.
    pub fn only(&mut self, rows: &impl Rows, row: usize) {
        let path = rows.path(row);
        self.chosen = true;
        self.items.clear();
        self.items.insert(path.clone(), rows.size(row));
        self.anchor = Some(path);
    }

    /// Add this row, or take it away again.
    pub fn toggle(&mut self, rows: &impl Rows, row: usize) {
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
        self.items = (0..rows.len().min(most))
            .map(|i| (rows.path(i), rows.size(i)))
            .collect();
        self.chosen = true;
    }

    /// Keep to what the new rows still hold. A file that left the list is no
    /// longer picked, since nobody could see that it was.
    pub fn follow(&mut self, rows: &impl Rows) {
        if self.items.is_empty() {
            return;
        }
        if self.items.len() <= FEW {
            self.items.retain(|path, size| {
                let row = rows.position(path);
                if let Some(row) = row {
                    *size = rows.size(row);
                }
                row.is_some()
            });
            return;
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
        self.items = kept;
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
        assert_eq!(s.size(), (10, 1));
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
            s.follow(&now);
            assert!(!s.contains(Path::new("b")) && !s.contains(Path::new("x")));
            let left = if few { "c" } else { "l k j i h g f e d c" };
            assert_eq!(picked(&s, &now), left);
        }
        // Everything picked is gone: nothing stands in for it.
        s.follow(&rows("x y z"));
        assert!(s.chosen() && s.is_empty());
        assert_eq!(picked(&s, &rows("x y z")), "");
    }
}
