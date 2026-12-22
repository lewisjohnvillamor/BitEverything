//! What is left out of the index by its name. A pattern stands among the
//! excluded folders of the settings, which are whole paths: `node_modules`
//! or `*.tmp` is left out wherever it is, `target/debug` wherever a debug
//! lies right inside a target, and a slash at the end makes it for folders
//! alone. `*` is any run of characters, `?` any one, and `**` between two
//! slashes any number of folders. The case of letters does not matter.
//!
//! The walk through the folders, the file table of an NTFS volume, its
//! journal and the watchers all ask here.
use crate::{
    folders::{Folder, Run},
    index::{Directory, Entry, Kind, ORIGINAL, Settings, canonical},
    wild::{self, TYPED},
};
use std::{
    borrow::Cow,
    ffi::OsStr,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

/// What developers' tools write and nobody looks for. Names that people use
/// for folders of their own, such as build or dist, are not among them.
pub const CLUTTER: &[&str] = &[
    "node_modules",
    "bower_components",
    ".git",
    ".svn",
    ".hg",
    "__pycache__",
    "*.pyc",
    ".venv",
    ".tox",
    ".cache",
    ".gradle",
    ".next",
    ".nuxt",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    "target/debug",
    "target/release",
    "DerivedData",
];

/// Whether an exclusion is a pattern, and not a folder by its path.
pub fn is_pattern(path: &Path) -> bool {
    !path.has_root()
}

/// A pattern as typed, as the settings keep it, or what is wrong with it.
pub fn pattern(text: &str) -> Result<PathBuf, String> {
    let text = text.trim();
    let text = match cfg!(windows) {
        true => text.replace('\\', "/"),
        false => text.to_owned(),
    };
    let mut text = &*text;
    // Anywhere is where a pattern holds already.
    while let Some(rest) = text.strip_prefix("**/").or(text.strip_prefix("./")) {
        text = rest;
    }
    if text.starts_with('/') || cfg!(windows) && text.contains(':') {
        return Err("Add a folder by its path under Excluded folders.".into());
    }
    let mut parts = text.strip_suffix('/').unwrap_or(text).split('/');
    if parts.any(|p| matches!(p, "" | "." | "..")) {
        return Err("Type a name or a pattern, such as node_modules or *.tmp.".into());
    }
    if text.bytes().all(|b| b"*?/".contains(&b)) {
        return Err("That would leave out everything.".into());
    }
    Ok(text.into())
}

// Whether a name is what one part of a pattern says.
fn named(pattern: &str, name: &str) -> bool {
    if pattern.is_ascii() && name.is_ascii() {
        let same = |a: u8, b: u8| a.eq_ignore_ascii_case(&b);
        return wild::matches(pattern.as_bytes(), name.as_bytes(), TYPED, same);
    }
    let (pattern, name) = (canonical(pattern), canonical(name));
    wild::matches(pattern.as_bytes(), name.as_bytes(), TYPED, |a, b| a == b)
}

fn separates(c: char) -> bool {
    c == '/' || cfg!(windows) && c == '\\'
}

// Whether folders one inside the other, of which these are the names, end as
// a pattern says.
fn end_as(pattern: &str, folders: &[Cow<'_, str>]) -> bool {
    let (before, last) = match pattern.rsplit_once(separates) {
        Some((before, last)) => (Some(before), last),
        None => (None, pattern),
    };
    let rest = |folders: &[Cow<'_, str>]| before.is_none_or(|b| end_as(b, folders));
    if last == "**" {
        return (0..=folders.len()).any(|n| rest(&folders[..n]));
    }
    folders
        .split_last()
        .is_some_and(|(name, above)| named(last, name) && rest(above))
}

fn parts(path: &Path) -> Vec<Cow<'_, str>> {
    path.components()
        .filter(|c| !matches!(c, Component::RootDir | Component::CurDir))
        .map(|c| c.as_os_str().to_string_lossy())
        .collect()
}

/// What to leave out of one folder.
pub(crate) struct Leaves<'a> {
    names: Vec<&'a OsStr>,
    // The part of a pattern that is for the name, and whether it is for
    // folders alone.
    patterns: Vec<(&'a str, bool)>,
}

impl Leaves<'_> {
    /// Whether to leave out what has this name there. With `folder` false it
    /// is a file or not known to be a folder yet.
    pub fn out(&self, name: &str, folder: bool) -> bool {
        self.names.contains(&OsStr::new(name))
            || self
                .patterns
                .iter()
                .any(|&(p, only)| (folder || !only) && named(p, name))
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty() && self.patterns.is_empty()
    }
}

impl Settings {
    /// The excluded names and patterns. The other exclusions are folders.
    pub fn patterns(&self) -> impl Iterator<Item = &str> {
        let patterns = self.excluded.iter().filter(|p| is_pattern(p));
        patterns.filter_map(|p| p.to_str())
    }

    // The names to leave out of a folder within which others lie as listed.
    fn leaves_in<'a>(&'a self, above: &dyn Fn() -> Vec<Cow<'a, str>>) -> Vec<(&'a str, bool)> {
        let mut folders = None;
        self.patterns()
            .filter_map(|whole| {
                let pattern = whole.strip_suffix(separates).unwrap_or(whole);
                let only = pattern.len() < whole.len();
                match pattern.rsplit_once(separates) {
                    None => Some((pattern, only)),
                    Some((before, last)) => {
                        let folders = folders.get_or_insert_with(above);
                        end_as(before, folders).then_some((last, only))
                    }
                }
            })
            .collect()
    }

    /// What to leave out of the folder at `path`, worked out once for all
    /// the names in it.
    pub(crate) fn leaves<'a>(&'a self, path: &'a Path) -> Leaves<'a> {
        let folders = self.excluded.iter().filter(|p| !is_pattern(p));
        Leaves {
            names: folders
                .filter(|p| p.parent() == Some(path))
                .filter_map(|p| p.file_name())
                .collect(),
            patterns: self.leaves_in(&|| parts(path)),
        }
    }

    // Whether a pattern leaves out this item or a folder it lies in. What a
    // person chose as a location is never left out, nor for where it lies.
    pub(crate) fn matched(&self, path: &Path, folder: bool) -> bool {
        if self.patterns().next().is_none() {
            return false;
        }
        let roots = self.roots.iter().filter(|r| path.starts_with(r));
        let from = roots.map(|r| parts(r).len()).max().unwrap_or(0);
        let all = parts(path);
        (from..all.len()).any(|i| {
            let folder = folder || i + 1 < all.len();
            let mut leaves = self.leaves_in(&|| all[..i].to_vec()).into_iter();
            leaves.any(|(p, only)| (folder || !only) && named(p, &all[i]))
        })
    }
}

/// The folders of a saved index without what the patterns leave out, which
/// the folders that held it still list. With `again`, for when a pattern has
/// gone and there may be more to them than was kept, none of them passes for
/// unchanged any longer, so each is read again.
pub fn fit(run: &Run, settings: &Settings, again: bool) -> Run {
    if !again && settings.patterns().next().is_none() {
        return run.clone();
    }
    run.rewrite(|f, path| {
        let leaves = settings.leaves(path);
        let out = |f: &Folder<'_>, e: &Entry| {
            // Case does not matter, so most need no spelling out.
            let folder = e.kind() == Kind::Folder;
            match e.case() {
                ORIGINAL => leaves.out(&f.name(e), folder),
                _ => leaves.out(f.folded(e), folder),
            }
        };
        let less = !leaves.is_empty() && f.entries().iter().any(|e| out(&f, e));
        if !less && !again {
            return None;
        }
        let mut dir = Directory::new(Arc::from(path));
        dir.id = f.block.id(f.index);
        dir.stamp = if again { 0 } else { f.block.stamp(f.index) };
        dir.fresh = f.block.fresh(f.index).into();
        for e in f.entries().iter().filter(|e| !less || !out(&f, e)) {
            let folder = e.kind() == Kind::Folder;
            dir.push(&f.name(e), folder, e.size(), e.modified());
        }
        Some(dir)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(excluded: &[&str]) -> Settings {
        Settings {
            roots: vec!["/data".into(), "/data/a/node_modules/kept".into()],
            hidden: true,
            excluded: excluded.iter().map(PathBuf::from).collect(),
        }
    }

    #[test]
    fn a_pattern_leaves_out_what_it_names_and_all_in_it() {
        for (pattern, path, out) in [
            ("node_modules", "/data/a/node_modules", true),
            ("node_modules", "/data/a/node_modules/b/c", true),
            ("node_modules", "/data/a/node_modules2", false),
            ("node_modules", "/data/a/Node_Modules", true),
            // A location chosen inside one is still wanted.
            ("node_modules", "/data/a/node_modules/kept", false),
            ("node_modules", "/data/a/node_modules/kept/x", false),
            (
                "node_modules",
                "/data/a/node_modules/kept/node_modules",
                true,
            ),
            // Nor does it matter where the location itself lies.
            ("data", "/data/x", false),
            ("*.tmp", "/data/x.tmp", true),
            ("*.tmp", "/data/x.tmp.txt", false),
            ("~$*", "/data/~$letter.docx", true),
            ("v?", "/data/v1/x", true),
            ("v?", "/data/v10/x", false),
            ("target/debug", "/data/p/target/debug/x", true),
            ("target/debug", "/data/p/debug", false),
            ("target/*", "/data/p/target", false),
            ("target/*", "/data/p/target/x", true),
            ("src/**/gen", "/data/src/gen", true),
            ("src/**/gen", "/data/src/a/b/gen/x", true),
            ("src/**/gen", "/data/lib/a/gen", false),
            ("**/cache", "/data/a/Cache/x", true),
            ("cache/**", "/data/cache", false),
            ("cache/**", "/data/cache/x", true),
            ("ÉTÉ*", "/data/e\u{301}te\u{301} 2020/x", true),
            ("/data/a", "/data/a/x", true),
            ("/data/a", "/data/ab", false),
        ] {
            let settings = settings(&[pattern]);
            assert_eq!(!settings.allows(Path::new(path)), out, "{pattern} {path}");
            // The folder it lies in says the same of its name.
            let path = Path::new(path);
            let name = path.file_name().unwrap().to_str().unwrap();
            let above = path.parent().unwrap();
            if settings.allows(above) && !settings.roots.iter().any(|r| r == path) {
                assert_eq!(
                    settings.leaves(above).out(name, true),
                    out,
                    "{pattern} {path:?}"
                );
            }
        }
    }

    #[test]
    fn a_slash_at_the_end_is_for_folders_alone() {
        let settings = settings(&["build/"]);
        let leaves = settings.leaves(Path::new("/data"));
        assert!(leaves.out("build", true));
        assert!(!leaves.out("build", false));
        assert!(!settings.allows(Path::new("/data/build")));
        assert!(!settings.allows_item(Path::new("/data/build/x")));
        // What it is has yet to be seen.
        assert!(settings.allows_item(Path::new("/data/build")));
    }

    #[test]
    fn typed_patterns_are_checked() {
        for (text, want) in [
            (" node_modules ", "node_modules"),
            ("**/cache", "cache"),
            ("./a/b/", "a/b/"),
            ("*.tmp", "*.tmp"),
        ] {
            assert_eq!(pattern(text), Ok(want.into()));
        }
        for text in ["", "/home/x", "*", "**", "**/*", "a//b", "../a", ".", "?"] {
            assert!(pattern(text).is_err(), "{text}");
        }
        for text in CLUTTER {
            assert_eq!(pattern(text), Ok(text.into()));
        }
    }

    #[test]
    fn a_saved_index_loses_what_a_new_pattern_names() {
        let dir = |path: &str, names: &[(&str, bool)]| {
            let mut d = Directory::new(Arc::from(Path::new(path)));
            (d.id, d.stamp) = (path.len() as u64, 7);
            for (name, folder) in names {
                d.push(name, *folder, 3, 4);
            }
            d
        };
        let run = crate::folders::build(vec![
            dir(
                "/data",
                &[("a", true), ("b.TMP", false), ("Été.txt", false)],
            ),
            dir("/data/a", &[("x.txt", false)]),
        ]);
        let shown = |run: &Run| {
            let mut all = vec![];
            run.each(|f, _| {
                let names: Vec<_> = f.entries().iter().map(|e| f.name(e).into_owned()).collect();
                all.push((names, f.block.stamp(f.index), f.block.id(f.index)));
            });
            all
        };
        let names = |n: &[&str]| n.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let less = fit(&run, &settings(&["*.tmp"]), false);
        let want = [(names(&["a", "Été.txt"]), 7, 5), (names(&["x.txt"]), 7, 7)];
        assert_eq!(shown(&less), want);
        let less = fit(&run, &settings(&["été*"]), false);
        assert_eq!(shown(&less)[0].0, names(&["a", "b.TMP"]));
        let again = fit(&run, &settings(&[]), true);
        assert_eq!(shown(&again)[0], (names(&["a", "b.TMP", "Été.txt"]), 0, 5));
        assert_eq!(shown(&again)[1].1, 0);
    }
}
