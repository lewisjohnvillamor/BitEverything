//! What a folder holds, summed from the index alone, without reading the
//! disk: an outline of its folders with totals for each subtree, and a
//! survey of its files (types, the largest, the newest, likely duplicates,
//! empty folders, paths too long for some systems and names other systems
//! refuse). Both read only the part of the index beneath the folder.
use crate::index::{Kind, Snapshot};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    hash::{BuildHasher, Hash, Hasher},
    path::{Path, PathBuf},
};

/// A folder with at most this many files of its own names them in an outline.
pub const FEW: usize = 5;
/// Extensions kept for each folder of an outline, most common first.
pub const EXTENSIONS: usize = 3;
/// Paths longer than this, in characters, are reported as long: Windows
/// programs that do not opt in to long paths stop at 260.
pub const LONG: usize = 240;

/// A folder of an outline and what lies beneath it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Node {
    /// The folder's name, or for the outline's top folder its full path.
    pub name: String,
    /// Files beneath it at any depth, and their bytes.
    pub files: u64,
    pub bytes: u64,
    /// Folders beneath it at any depth, not counting itself.
    pub folders: u64,
    /// The latest modification of a file beneath it, in Unix seconds, or 0
    /// when it holds no file.
    pub newest: i64,
    /// The most common extensions of files beneath it, in lower case, with
    /// how many files have each, most first.
    pub extensions: Vec<(String, u64)>,
    /// Files directly inside it.
    pub own: u64,
    /// Their names, when there are at most `FEW`.
    pub names: Vec<String>,
    /// Subfolders shown, in path order.
    pub children: Vec<Node>,
    /// Subfolders left out of `children`.
    pub more: u64,
}

impl Node {
    /// Folders shown, itself included.
    pub fn shown(&self) -> usize {
        1 + self.children.iter().map(Node::shown).sum::<usize>()
    }

    /// Levels of folders shown beneath it.
    pub fn levels(&self) -> usize {
        self.children
            .iter()
            .map(|c| 1 + c.levels())
            .max()
            .unwrap_or(0)
    }

    /// Show only `levels` levels of folders beneath it. Those left out are
    /// counted in `more` of the folder above them.
    pub fn keep_levels(&mut self, levels: usize) {
        if levels == 0 {
            self.more += self.children.len() as u64;
            self.children.clear();
        } else {
            for c in &mut self.children {
                c.keep_levels(levels - 1);
            }
        }
    }

    /// Show at most `most` folders beneath it. Shallower levels come
    /// first: a level is shown whole while it fits, and of the first level
    /// that does not, the folders holding the most files. Those left out
    /// are counted in `more` of the folder above them.
    pub fn limit(&mut self, most: usize) {
        // The folders kept, by their indexes from here down.
        let mut keep: HashSet<Vec<usize>> = HashSet::new();
        let mut frontier: Vec<Vec<usize>> = vec![vec![]];
        let mut left = most;
        loop {
            let mut next: Vec<(Vec<usize>, u64)> = vec![];
            for at in &frontier {
                for (i, c) in self.at(at).children.iter().enumerate() {
                    let mut path = at.clone();
                    path.push(i);
                    next.push((path, c.files));
                }
            }
            if next.is_empty() {
                break;
            }
            if next.len() <= left {
                left -= next.len();
                frontier = next.into_iter().map(|(p, _)| p).collect();
                keep.extend(frontier.iter().cloned());
                continue;
            }
            next.sort_by_key(|(_, files)| std::cmp::Reverse(*files));
            keep.extend(next.into_iter().take(left).map(|(p, _)| p));
            break;
        }
        self.prune(&mut vec![], &keep);
    }

    fn at(&self, path: &[usize]) -> &Node {
        path.iter().fold(self, |n, &i| &n.children[i])
    }

    fn prune(&mut self, at: &mut Vec<usize>, keep: &HashSet<Vec<usize>>) {
        let all = std::mem::take(&mut self.children);
        let total = all.len();
        for (i, mut c) in all.into_iter().enumerate() {
            at.push(i);
            if keep.contains(at) {
                c.prune(at, keep);
                self.children.push(c);
            }
            at.pop();
        }
        self.more += (total - self.children.len()) as u64;
    }
}

fn separators(path: &Path) -> usize {
    path.as_os_str()
        .as_encoded_bytes()
        .iter()
        .filter(|&&b| b == b'/' || (cfg!(windows) && b == b'\\'))
        .count()
}

// `root` as the index holds it, and how many separators its own path has
// for a depth of 0 beneath it: a root such as `/` or `C:\` ends in one.
fn base(root: &Path) -> (PathBuf, usize) {
    let plain: PathBuf = root.components().collect();
    let mut seps = separators(&plain);
    if plain
        .as_os_str()
        .as_encoded_bytes()
        .last()
        .is_some_and(|&b| b == b'/' || (cfg!(windows) && b == b'\\'))
    {
        seps -= 1;
    }
    (plain, seps)
}

// The extension a name ends with, if it has a plain one.
fn extension(name: &str) -> Option<&str> {
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty()
        && !ext.is_empty()
        && ext.len() <= 10
        && ext.bytes().all(|b| b.is_ascii_alphanumeric()))
    .then_some(ext)
}

struct Open {
    node: Node,
    path: PathBuf,
    extensions: HashMap<String, u64>,
}

impl Open {
    fn new(name: String, path: &Path) -> Self {
        Open {
            node: Node {
                name,
                ..Node::default()
            },
            path: path.to_owned(),
            extensions: HashMap::new(),
        }
    }

    // Done: keep the leading extensions, and add everything to `parent`.
    fn close(mut self, parent: Option<&mut Open>) -> Node {
        let mut all: Vec<(String, u64)> = self.extensions.into_iter().collect();
        if let Some(parent) = parent {
            let p = &mut parent.node;
            p.files += self.node.files;
            p.bytes += self.node.bytes;
            p.folders += self.node.folders;
            p.newest = p.newest.max(self.node.newest);
            for (ext, n) in &all {
                match parent.extensions.get_mut(ext.as_str()) {
                    Some(count) => *count += n,
                    None => {
                        parent.extensions.insert(ext.clone(), *n);
                    }
                }
            }
        }
        all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        all.truncate(EXTENSIONS);
        self.node.extensions = all;
        self.node
    }
}

/// The folders at and beneath `root` to `depth` levels, each with totals
/// for everything beneath it however deep, from `snapshot` alone. None
/// when the index holds nothing at `root`.
pub fn outline(snapshot: &Snapshot, root: &Path, depth: usize) -> Option<Node> {
    let (root, start) = base(root);
    let mut stack = vec![Open::new(root.display().to_string(), &root)];
    let mut seen = false;
    snapshot.each_within(&root, |folder, path| {
        seen = true;
        let level = separators(path) - start;
        if level > 0 {
            while stack.len() > 1 && !path.starts_with(&stack.last().unwrap().path) {
                let done = stack.pop().unwrap();
                let parent = stack.last_mut();
                let node = done.close(parent);
                stack.last_mut().unwrap().node.children.push(node);
            }
            let top = stack.last_mut().unwrap();
            top.node.folders += 1;
            if level <= depth {
                let name = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |n| n.to_string_lossy().into(),
                );
                stack.push(Open::new(name, path));
            } else if level == depth + 1 {
                top.node.more += 1;
            }
        }
        // Its own node, unless it lies deeper than the outline goes.
        let own = level <= depth;
        let top = stack.last_mut().unwrap();
        let mut files = 0;
        for e in folder.entries() {
            if e.kind() == Kind::Folder {
                continue;
            }
            files += 1;
            top.node.files += 1;
            top.node.bytes += e.size();
            top.node.newest = top.node.newest.max(e.modified());
            if let Some(ext) = extension(folder.folded(e)) {
                match top.extensions.get_mut(ext) {
                    Some(n) => *n += 1,
                    None => {
                        top.extensions.insert(ext.to_owned(), 1);
                    }
                }
            }
        }
        if own {
            top.node.own = files;
            if files as usize <= FEW {
                top.node.names = folder
                    .entries()
                    .iter()
                    .filter(|e| e.kind() != Kind::Folder)
                    .map(|e| folder.name(e).into_owned())
                    .collect();
            }
        }
    });
    if !seen {
        return None;
    }
    while stack.len() > 1 {
        let done = stack.pop().unwrap();
        let node = done.close(stack.last_mut());
        stack.last_mut().unwrap().node.children.push(node);
    }
    Some(stack.pop().unwrap().close(None))
}

/// A file named in a survey.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Item {
    /// Relative to the surveyed folder.
    pub path: String,
    pub size: u64,
    /// Unix seconds.
    pub modified: i64,
}

/// Files of one kind.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Share {
    /// document, image, video, audio, archive, code or other.
    pub kind: String,
    pub files: u64,
    pub bytes: u64,
}

/// Files with the same name and size in different folders.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Copies {
    pub name: String,
    pub size: u64,
    /// How many there are, and where (relative), at most the survey's limit.
    pub count: u64,
    pub paths: Vec<String>,
}

/// Up to a limit of things found, and how many there are in all.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub total: u64,
    /// Relative to the surveyed folder.
    pub paths: Vec<String>,
}

impl Found {
    fn add(&mut self, limit: usize, path: impl FnOnce() -> String) {
        self.total += 1;
        if self.paths.len() < limit {
            self.paths.push(path());
        }
    }
}

/// A survey of everything beneath a folder.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Survey {
    pub files: u64,
    pub bytes: u64,
    /// Folders beneath it, not counting itself.
    pub folders: u64,
    /// The latest modification of a file, or 0.
    pub newest: i64,
    /// By kind, the most bytes first.
    pub kinds: Vec<Share>,
    /// The largest files, largest first.
    pub largest: Vec<Item>,
    /// The files changed last, newest first.
    pub recent: Vec<Item>,
    /// Likely duplicates, the most bytes repeated first. Empty files are
    /// left out.
    pub duplicates: Vec<Copies>,
    /// Folders that list nothing in the index. Names the index leaves
    /// out (hidden or excluded ones) are not seen, so such a folder may
    /// still hold files on disk.
    pub empty: Found,
    /// Files and folders whose full path is longer than `LONG` characters.
    pub long: Found,
    /// Names that Windows or other systems refuse or alter: ending in a
    /// space or a dot, holding \ : * ? " < > | or a control character, or
    /// a device name such as CON or NUL.
    pub unportable: Found,
}

/// Whether `name` cannot be used as it is on every common system:
/// Windows refuses a trailing space or dot, the characters
/// \ : * ? " < > | and control characters, and the device names CON,
/// PRN, AUX, NUL, COM1 to COM9 and LPT1 to LPT9 in any case, also with an
/// extension (`aux.txt`).
pub fn unportable(name: &str) -> bool {
    reserved(name)
        || name.ends_with(' ')
        || (name.ends_with('.') && name != "." && name != "..")
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

/// Whether `name` is a device name Windows keeps for itself.
fn reserved(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let b = base.as_bytes();
    match b.len() {
        3 => ["con", "prn", "aux", "nul"]
            .iter()
            .any(|r| base.eq_ignore_ascii_case(r)),
        4 => {
            (b[..3].eq_ignore_ascii_case(b"com") || b[..3].eq_ignore_ascii_case(b"lpt"))
                && (b'1'..=b'9').contains(&b[3])
        }
        _ => false,
    }
}

const KINDS: [(Kind, &str); 7] = [
    (Kind::Document, "document"),
    (Kind::Image, "image"),
    (Kind::Video, "video"),
    (Kind::Audio, "audio"),
    (Kind::Archive, "archive"),
    (Kind::Code, "code"),
    (Kind::Other, "other"),
];

// Keep the `limit` items with the highest keys, highest first.
fn keep(list: &mut Vec<(i64, Item)>, limit: usize, key: i64, item: impl FnOnce() -> Item) {
    if limit == 0 || (list.len() == limit && key <= list[limit - 1].0) {
        return;
    }
    let at = list.partition_point(|(k, _)| *k >= key);
    list.insert(at, (key, item()));
    list.truncate(limit);
}

/// A survey of the files and folders at and beneath `root`, from
/// `snapshot` alone, naming at most `limit` of each kind of finding. None
/// when the index holds nothing at `root`.
pub fn survey(snapshot: &Snapshot, root: &Path, limit: usize) -> Option<Survey> {
    let (root, _) = base(root);
    let relative = |path: &Path, name: Option<&str>| {
        let inner = path.strip_prefix(&root).unwrap_or(path);
        match name {
            Some(name) => inner.join(name).display().to_string(),
            None => inner.display().to_string(),
        }
    };
    let mut s = Survey::default();
    let mut kinds = [(0_u64, 0_u64); 7];
    let mut largest = vec![];
    let mut recent = vec![];
    // Likely duplicates are found in two passes: first each name and size
    // is counted by a hash, then the paths of the most repeated are taken.
    let hasher = std::hash::RandomState::new();
    let key = |name: &str, size: u64| {
        let mut h = hasher.build_hasher();
        name.hash(&mut h);
        size.hash(&mut h);
        h.finish()
    };
    let mut counts: HashMap<u64, (u32, u64)> = HashMap::new();
    let mut seen = false;
    snapshot.each_within(&root, |folder, path| {
        seen = true;
        if path != root.as_path() {
            s.folders += 1;
        }
        let entries = folder.entries();
        if entries.is_empty() && path != root.as_path() {
            s.empty.add(limit, || relative(path, None));
        }
        let length = path.as_os_str().len();
        let mut chars = None;
        for e in entries {
            let folded = folder.folded(e);
            // A folded name drops accents, so may be shorter than the name
            // in characters, but never by more than a factor of four.
            if length + 1 + 4 * e.len() > LONG {
                let before = *chars.get_or_insert_with(|| path.to_string_lossy().chars().count());
                if before + 1 + folder.name(e).chars().count() > LONG {
                    s.long.add(limit, || relative(path, Some(&folder.name(e))));
                }
            }
            let name = folder.name(e);
            if unportable(&name) {
                s.unportable.add(limit, || relative(path, Some(&name)));
            }
            if e.kind() == Kind::Folder {
                continue;
            }
            let (size, modified) = (e.size(), e.modified());
            s.files += 1;
            s.bytes += size;
            s.newest = s.newest.max(modified);
            let k = KINDS.iter().position(|(k, _)| *k == e.kind()).unwrap_or(6);
            kinds[k].0 += 1;
            kinds[k].1 += size;
            let item = || Item {
                path: relative(path, Some(&folder.name(e))),
                size,
                modified,
            };
            keep(&mut largest, limit, size.min(i64::MAX as u64) as i64, item);
            keep(&mut recent, limit, modified, item);
            if size > 0 {
                let c = counts.entry(key(folded, size)).or_insert((0, size));
                c.0 += 1;
            }
        }
    });
    if !seen {
        return None;
    }
    s.kinds = KINDS
        .iter()
        .zip(kinds)
        .filter(|(_, (files, _))| *files > 0)
        .map(|((_, name), (files, bytes))| Share {
            kind: (*name).into(),
            files,
            bytes,
        })
        .collect();
    s.kinds.sort_by_key(|k| std::cmp::Reverse(k.bytes));
    s.largest = largest.into_iter().map(|(_, i)| i).collect();
    s.recent = recent.into_iter().map(|(_, i)| i).collect();
    // The most bytes repeated first. Hashes can collide and folded names
    // join spellings, so a few more than needed are checked exactly.
    let mut repeated: Vec<(u64, u64)> = counts
        .into_iter()
        .filter(|(_, (n, _))| *n > 1)
        .map(|(k, (n, size))| (k, size.saturating_mul(u64::from(n) - 1)))
        .collect();
    repeated.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    repeated.truncate(limit.saturating_mul(4));
    if !repeated.is_empty() {
        let wanted: HashSet<u64> = repeated.iter().map(|r| r.0).collect();
        let mut groups: HashMap<(String, u64), Copies> = HashMap::new();
        snapshot.each_within(&root, |folder, path| {
            for e in folder.entries() {
                if e.kind() == Kind::Folder || e.size() == 0 {
                    continue;
                }
                if !wanted.contains(&key(folder.folded(e), e.size())) {
                    continue;
                }
                // Grouped by the folded name, as in the first pass, so
                // `Report.PDF` and `report.pdf` are copies of each other on
                // systems that ignore letter case. The first spelling seen
                // names the group.
                let name = folder.name(e).into_owned();
                let group = groups
                    .entry((folder.folded(e).to_owned(), e.size()))
                    .or_insert_with(|| Copies {
                        name: name.clone(),
                        size: e.size(),
                        count: 0,
                        paths: vec![],
                    });
                group.count += 1;
                if group.paths.len() < limit {
                    group.paths.push(relative(path, Some(&name)));
                }
            }
        });
        let mut all: Vec<Copies> = groups.into_values().filter(|g| g.count > 1).collect();
        all.sort_by(|a, b| {
            (b.size.saturating_mul(b.count - 1))
                .cmp(&a.size.saturating_mul(a.count - 1))
                .then_with(|| a.name.cmp(&b.name))
        });
        all.truncate(limit);
        s.duplicates = all;
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_other_systems_refuse() {
        for bad in [
            "a ",
            "a.",
            "a:b",
            "a?",
            "a\u{1}",
            "x|y",
            "q\"",
            "<",
            "a\\b",
            "CON",
            "con",
            "Nul.txt",
            "aux.tar.gz",
            "com1",
            "LPT9.log",
            "prn .txt",
        ] {
            assert!(unportable(bad), "{bad:?}");
        }
        for good in [
            "a", "a.txt", ".hidden", "résumé", "a b", "console", "com0", "com10", "lpt", "nul2",
            "my.con",
        ] {
            assert!(!unportable(good), "{good:?}");
        }
    }

    #[test]
    fn extensions_are_plain() {
        assert_eq!(extension("a.pdf"), Some("pdf"));
        assert_eq!(extension(".bashrc"), None);
        assert_eq!(extension("noext"), None);
        assert_eq!(extension("a.b c"), None);
    }
}
