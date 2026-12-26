//! The one folder a search is limited to: how it is chosen, and what is said
//! when it is not there.
use super::*;

/// Why nothing in the folder can be found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Gone {
    /// The location it is in is not there, as when a drive is unplugged.
    Away,
    Missing,
    /// Its parent has it, but it was not read.
    Shut,
    Outside,
    Excluded,
}

impl Gone {
    /// A heading, and what there is to know about it.
    pub(super) fn says(self, name: &str) -> (&'static str, String) {
        match self {
            Gone::Away => (
                "This folder is not there now",
                format!(
                    "{name} was moved, or its drive is not connected. It is searched again once it is back."
                ),
            ),
            Gone::Missing => (
                "This folder is not there",
                format!("{name} was renamed, moved or deleted, or is left out of the index."),
            ),
            Gone::Shut => (
                "This folder cannot be searched",
                format!("{name} is a link, or could not be read."),
            ),
            Gone::Outside => (
                "This folder is not searched",
                format!("{name} is in none of your search locations."),
            ),
            Gone::Excluded => (
                "This folder is not searched",
                format!("{name} is excluded in Settings."),
            ),
        }
    }

    /// Whether Settings can change it.
    pub(super) fn settings(self) -> bool {
        matches!(self, Gone::Outside | Gone::Excluded)
    }
}

/// Where `path` is now that `from` is called `to`, if it is that or in it.
fn after(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(from).ok()?;
    // Joined with nothing it would end in a separator.
    Some(to.components().chain(rest.components()).collect())
}

impl App {
    /// Look for something else, in this folder and all beneath it only.
    pub(super) fn search_in(&mut self, ctx: &Context, folder: PathBuf) {
        // The full window has the room to look through a folder.
        if self.quick {
            self.switch_mode(ctx, false);
        }
        self.disk = None;
        self.query.text.clear();
        // The folder may have been found among folders only.
        self.query.kind = None;
        self.query.scope = Some(folder);
        self.focus = true;
        ctx.request_repaint();
    }

    /// Why the folder searched cannot be, if there is one and it cannot.
    pub(super) fn scope_gone(&self) -> Option<Gone> {
        self.place_gone(self.query.scope.as_ref()?)
    }

    /// The same of any place.
    pub(super) fn place_gone(&self, path: &Path) -> Option<Gone> {
        let snapshot = &self.results.snapshot;
        let roots = self.config.roots.iter().filter(|r| path.starts_with(r));
        // The nearest, as a drive can be a location inside another.
        let Some(root) = roots.max_by_key(|r| r.components().count()) else {
            return Some(Gone::Outside);
        };
        // The disk is not asked: one that is gone can take long to answer.
        if snapshot.find(path).is_some() {
            return None;
        }
        if snapshot.set_aside(path) {
            Some(Gone::Away)
        } else if !self.config.allows(path) {
            Some(Gone::Excluded)
        } else if self.loading || snapshot.scanning {
            None
        } else if snapshot.find(root).is_none_or(|f| f.entries().is_empty()) {
            // A mount point is an empty folder without its drive.
            Some(Gone::Away)
        } else if snapshot.lists(path) {
            Some(Gone::Shut)
        } else {
            Some(Gone::Missing)
        }
    }

    /// The same in words.
    pub(super) fn scope_says(&self) -> Option<(&'static str, String)> {
        let gone = self.scope_gone()?;
        Some(gone.says(&self.scope_name()?))
    }

    /// The folder searched, by its name in quotes.
    pub(super) fn scope_name(&self) -> Option<String> {
        let path = self.query.scope.as_ref()?;
        Some(actions::quoted(Path::new(&self.place_name(path))))
    }

    /// Search everywhere where the folder is in no location any more.
    pub(super) fn settle_scope(&mut self) {
        if self.scope_gone() == Some(Gone::Outside)
            && let Some(name) = self.scope_name()
        {
            self.query.scope = None;
            self.warn(format!(
                "{name} is in none of your search locations, so all of them are searched."
            ));
        }
    }

    /// A folder has another name now, given in this app: searches limited to
    /// it, or to one in it, go with it.
    pub(super) fn follow_name(&mut self, from: &Path, to: &Path) {
        self.move_places(|p| after(p, from, to));
    }

    /// Have the search on screen go where its folder is by now, unless Disk
    /// usage is in front of it.
    pub(super) fn follow_scope(&mut self) {
        if self.disk.is_none()
            && let Some((from, to)) = self.follow.later.take()
            && self.query.scope.as_ref() == Some(&from)
        {
            self.carry_recent(&from, &to);
            self.query.scope = Some(to);
        }
    }

    /// Have each place where `now` says it is. Returns whether that could be
    /// saved.
    pub(super) fn move_places(&mut self, now: impl Fn(&Path) -> Option<PathBuf>) -> bool {
        if let Some(from) = self.query.scope.clone() {
            // Another place would close Disk usage, so there it waits.
            let later = self.follow.later.take().filter(|l| l.0 == from);
            let to = now(later.as_ref().map_or(&from, |l| &l.1));
            self.follow.later = to.map(|to| (from, to)).or(later);
            self.follow_scope();
        }
        type Same = fn(&saved::Saved, &saved::Saved) -> bool;
        let follow = |all: &mut Vec<saved::Saved>, same: Same| {
            let mut any = false;
            for place in all.iter_mut().filter_map(|s| s.place.as_mut()) {
                if let Some(new) = now(place) {
                    (*place, any) = (new, true);
                }
            }
            // One in a folder that had this name before is the same search now.
            if any {
                let mut kept: Vec<saved::Saved> = vec![];
                for saved in all.drain(..) {
                    if !kept.iter().any(|s| same(s, &saved)) {
                        kept.push(saved);
                    }
                }
                *all = kept;
            }
            any
        };
        if let Some(place) = self.recent.rested.as_mut().and_then(|r| r.place.as_mut())
            && let Some(new) = now(place)
        {
            *place = new;
        }
        let mut recent = self.recent.all.clone();
        if follow(&mut recent, recent::same) {
            self.set_recent(recent);
        }
        let mut saved = self.prefs.saved.clone();
        if follow(&mut saved, saved::Saved::alike)
            && let Err(e) = self.save_searches(saved)
        {
            self.warn(format!(
                "Saved searches still have the old name of this folder. {e}"
            ));
            return false;
        }
        true
    }
}

#[test]
fn a_place_goes_with_the_folder_it_is_in() {
    let moved = |path: &str| after(Path::new(path), Path::new("/a/old"), Path::new("/a/new"));
    assert_eq!(moved("/a/old"), Some("/a/new".into()));
    assert_eq!(moved("/a/old/b/c"), Some("/a/new/b/c".into()));
    // Not a name that only begins the same.
    assert_eq!(moved("/a/older"), None);
    assert_eq!(moved("/a"), None);
    let bare = moved("/a/old").unwrap();
    assert!(!bare.to_string_lossy().ends_with(std::path::MAIN_SEPARATOR));
}
