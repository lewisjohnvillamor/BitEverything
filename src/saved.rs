//! Saved searches: the words with the kind, place and sort order they were
//! saved with.
//!
//! The words are in preferences.json as they always were, so versions before
//! 1.2 still show them, and they alone say which searches there are and in
//! what order. All else is in searches.json beside it, which those versions
//! leave as it is. That file is only there once a search has more than words.
use super::*;
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Component};

/// What a kind is called in the file.
const KINDS: [(&str, Kind); 7] = [
    ("folder", Kind::Folder),
    ("document", Kind::Document),
    ("image", Kind::Image),
    ("video", Kind::Video),
    ("audio", Kind::Audio),
    ("archive", Kind::Archive),
    ("code", Kind::Code),
];
const ORDERS: [(&str, Sort); 5] = [
    ("best", Sort::Best),
    ("name", Sort::Name),
    ("location", Sort::Location),
    ("modified", Sort::Modified),
    ("size", Sort::Size),
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct Saved {
    pub text: String,
    pub kind: Option<Kind>,
    pub place: Option<PathBuf>,
    pub sort: Sort,
    pub descending: bool,
}

impl From<String> for Saved {
    fn from(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
}

impl From<Saved> for String {
    fn from(saved: Saved) -> Self {
        saved.text
    }
}

/// One of them in searches.json.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Entry {
    text: String,
    kind: Option<String>,
    place: Option<PathBuf>,
    sort: Option<String>,
    descending: bool,
}

fn known<T: Copy>(names: &[(&str, T)], name: &Option<String>) -> Result<Option<T>, ()> {
    let Some(name) = name else { return Ok(None) };
    let found = names.iter().find(|n| n.0 == name);
    found.map(|n| Some(n.1)).ok_or(())
}

fn named<T: Copy + PartialEq>(names: &[(&str, T)], which: T) -> Option<String> {
    let found = names.iter().find(|n| n.1 == which);
    found.map(|n| n.0.to_owned())
}

/// Whether searches.json is there but could not be opened.
static UNREAD: AtomicBool = AtomicBool::new(false);

const LOST: &str = "The kind, place and sort order of saved searches could not be read.";

/// The searches in a file of them, and whether some of it could not be read.
/// None where all of it could not.
pub fn read_list(bytes: &[u8]) -> Option<(Vec<Saved>, bool)> {
    let list: Vec<serde_json::Value> = serde_json::from_slice(bytes).ok()?;
    let mut lost = false;
    let mut all = vec![];
    for entry in list {
        let Ok(entry) = serde_json::from_value::<Entry>(entry) else {
            lost = true;
            continue;
        };
        let (kind, sort) = (known(&KINDS, &entry.kind), known(&ORDERS, &entry.sort));
        lost |= kind.is_err() || sort.is_err();
        all.push(Saved {
            text: entry.text,
            kind: kind.unwrap_or_default(),
            place: entry.place,
            sort: sort.unwrap_or_default().unwrap_or_default(),
            descending: entry.descending,
        });
    }
    Some((all, lost))
}

/// What `read_list` reads.
pub fn write_list(all: &[Saved]) -> io::Result<Vec<u8>> {
    let entry = |s: &Saved| Entry {
        text: s.text.clone(),
        kind: s.kind.and_then(|k| named(&KINDS, k)),
        place: s.place.clone(),
        sort: named(&ORDERS, s.sort),
        descending: s.descending,
    };
    let list: Vec<_> = all.iter().map(entry).collect();
    Ok(serde_json::to_vec_pretty(&list)?)
}

/// Beside the preferences at `path`.
pub fn beside(path: &Path) -> PathBuf {
    path.with_file_name("searches.json")
}

/// Give the searches in `all` the rest of what they were saved with, from the
/// file at `path`. Returns a note when some of it could not be read.
pub fn complete(all: &mut [Saved], path: &Path) -> Option<String> {
    let bytes = match biteverything::patient(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => {
            UNREAD.store(true, Ordering::Relaxed);
            return Some(format!("{LOST} {e}"));
        }
    };
    let bad = || Some(format!("{LOST}{}", platform::keep_bad(path)));
    let Some((list, lost)) = read_list(&bytes) else {
        return bad();
    };
    let mut given = vec![false; all.len()];
    for one in list {
        // An older version may have added some since, or taken some away.
        let same = |i: &usize| !given[*i] && all[*i].text == one.text;
        let Some(i) = (0..all.len()).find(same) else {
            continue;
        };
        given[i] = true;
        all[i] = one;
    }
    if lost { bad() } else { None }
}

/// Write what `all` have beside their words to the file at `path`.
pub fn keep(all: &[Saved], path: &Path) -> io::Result<()> {
    platform::make_way(path, &UNREAD, "searches")?;
    if all.iter().all(|s| *s == Saved::from(s.text.clone())) {
        return match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    platform::put(path, &write_list(all)?)
}

impl Saved {
    pub fn of(query: &Query) -> Self {
        Self {
            text: query.text.clone(),
            kind: query.kind,
            place: query.scope.clone(),
            sort: query.sort,
            descending: query.descending,
        }
    }

    /// Whether both look for the same in the same place. They are one saved
    /// search then, in whatever order it lists.
    pub fn alike(&self, other: &Self) -> bool {
        self.text == other.text && self.kind == other.kind && self.place == other.place
    }

    pub fn query(&self) -> Query {
        Query {
            text: self.text.clone(),
            kind: self.kind,
            scope: self.place.clone(),
            sort: self.sort,
            descending: self.descending,
            ..Query::default()
        }
    }

    pub fn kind_name(&self) -> Option<&'static str> {
        let kind = LIBRARY
            .iter()
            .find(|l| self.kind.is_some() && l.2 == self.kind);
        kind.map(|l| l.0)
    }

    /// The name of the order it lists in, unless that is by best match.
    pub fn order(&self) -> Option<&'static str> {
        let same = |s: &&(Sort, bool, &str)| s.0 == self.sort && s.1 == self.descending;
        // The menu has no name for the locations the other way round.
        let name = || SORTS.iter().find(same).map_or("Location Z–A", |s| s.2);
        (self.sort != Sort::Best).then(name)
    }

    /// All of it, a line each.
    pub fn whole(&self) -> String {
        let mut lines = vec![self.text.clone()];
        lines.extend(self.kind_name().map(str::to_owned));
        lines.extend(self.place.iter().map(|p| format!("In {}", p.display())));
        lines.extend(self.order().map(|name| format!("Sorted by: {name}")));
        lines.join("\n")
    }

    /// Drawn before it at the side: what it is limited to, if it is.
    pub fn icon(&self) -> Icon {
        let kind = LIBRARY
            .iter()
            .find(|l| self.kind.is_some() && l.2 == self.kind);
        kind.map_or(Icon::Search, |l| l.1)
    }
}

/// The folders above `place` to show before its name, so that it is told from
/// each of `twins`: for each the nearest where the two differ.
fn apart(place: &Path, twins: &[&Path]) -> String {
    // From the nearest up. A drive of Windows counts as one.
    let above = |path: &Path| -> Vec<String> {
        let parts = path.components().rev().skip(1);
        let named = parts.filter(|c| *c != Component::RootDir);
        named
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect()
    };
    let own = above(place);
    let differs = |twin: &&Path| {
        let twin = above(twin);
        (0..own.len()).find(|&i| twin.get(i) != Some(&own[i]))
    };
    let mut shown: Vec<_> = twins.iter().filter_map(differs).collect();
    shown.sort_unstable();
    shown.dedup();
    let (mut out, mut next) = (String::new(), 0);
    for i in shown {
        let gap = if i > next { "…/" } else { "" };
        out.insert_str(0, &format!("{}/{gap}", own[i]));
        next = i + 1;
    }
    out.replace('/', std::path::MAIN_SEPARATOR_STR)
}

/// What the button at the side does with the search on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Keep {
    Save,
    /// It is saved, but in another sort order.
    Order(usize),
    Remove(usize),
}

impl App {
    pub fn keeps(&self) -> Keep {
        let now = Saved::of(&self.query);
        match self.prefs.saved.iter().position(|s| s.alike(&now)) {
            None => Keep::Save,
            Some(i) if self.prefs.saved[i] == now => Keep::Remove(i),
            Some(i) => Keep::Order(i),
        }
    }

    /// The place of a saved search in short, where it has one. Where others of
    /// `among` that are alike otherwise have places of the same name, with the
    /// folders above that tell them apart.
    pub fn saved_place(&self, saved: &Saved, among: &[Saved]) -> String {
        let Some(place) = &saved.place else {
            return String::new();
        };
        let name = self.place_name(place);
        let twin = |s: &&Saved| {
            let same = s.text == saved.text && s.kind == saved.kind && s.place != saved.place;
            same && s.place.as_ref().is_some_and(|p| self.place_name(p) == name)
        };
        let twins = among.iter().filter(twin);
        let twins: Vec<_> = twins.filter_map(|s| s.place.as_deref()).collect();
        apart(place, &twins) + &name
    }

    pub fn bookmark(&mut self) {
        if self.query.text.trim().is_empty() {
            self.notify("Type a search to save it");
            return;
        }
        let mut saved = self.prefs.saved.clone();
        let keeps = self.keeps();
        match keeps {
            Keep::Save => saved.push(Saved::of(&self.query)),
            Keep::Order(i) => saved[i] = Saved::of(&self.query),
            Keep::Remove(i) => drop(saved.remove(i)),
        }
        match self.save_searches(saved) {
            Err(e) => self.warn(format!("Could not save searches. {e}")),
            Ok(()) if matches!(keeps, Keep::Order(_)) => self.notify("Sort order saved"),
            Ok(()) => {}
        }
    }

    /// Have these as the saved searches, in both files or in neither.
    pub fn save_searches(&mut self, saved: Vec<Saved>) -> io::Result<()> {
        let path = platform::config()?.with_file_name("preferences.json");
        let prefs = preferences::Preferences {
            saved,
            ..self.prefs.clone()
        };
        prefs.save()?;
        if let Err(e) = keep(&prefs.saved, &beside(&path)) {
            let _ = self.prefs.save();
            return Err(e);
        }
        // Settings may be open, and saves its own copy.
        self.options.saved = prefs.saved.clone();
        self.prefs = prefs;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> Vec<Saved> {
        let plain = Saved::from("tax".to_owned());
        let images = Saved {
            kind: Some(Kind::Image),
            sort: Sort::Size,
            descending: true,
            ..plain.clone()
        };
        let work = Saved {
            place: Some("/home/ana/Work".into()),
            sort: Sort::Location,
            descending: true,
            ..plain.clone()
        };
        vec![plain, images, work]
    }

    fn place(tag: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("bit-saved-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder.join("searches.json")
    }

    // What a version that knows only the words makes of them.
    fn words(all: &[Saved]) -> Vec<Saved> {
        let file = serde_json::to_string(all).unwrap();
        let old: Vec<String> = serde_json::from_str(&file).unwrap();
        old.into_iter().map(Saved::from).collect()
    }

    #[test]
    fn a_saved_search_keeps_all_it_was_saved_with() {
        let (file, all) = (place("all"), some());
        keep(&all, &file).unwrap();
        let mut back = words(&all);
        assert_eq!(
            serde_json::to_string(&back).unwrap(),
            r#"["tax","tax","tax"]"#
        );
        assert_eq!(complete(&mut back, &file), None);
        assert_eq!(back, all);
        // Every kind and order has a name of its own.
        for (n, kind) in LIBRARY.iter().filter_map(|l| l.2).enumerate() {
            for sort in SORTS {
                let one = Saved {
                    kind: Some(kind),
                    sort: sort.0,
                    descending: sort.1,
                    ..format!("{n}").into()
                };
                keep(std::slice::from_ref(&one), &file).unwrap();
                let mut back = words(std::slice::from_ref(&one));
                complete(&mut back, &file);
                assert_eq!(back, [one]);
            }
        }
        // Without anything but words there is no file.
        keep(&all[..1], &file).unwrap();
        assert!(!file.exists());
        assert_eq!(complete(&mut words(&all[..1]), &file), None);
        fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn what_an_older_version_changed_is_what_there_is() {
        let (file, all) = (place("old"), some());
        let mut all = all;
        all[1].text = "photo".into();
        all[2].text = "plan".into();
        keep(&all, &file).unwrap();
        // It took one away and added two.
        let list = ["plan", "new", "tax", "photo", "photo"];
        let mut now: Vec<_> = list.map(|t| Saved::from(t.to_owned())).into();
        assert_eq!(complete(&mut now, &file), None);
        assert_eq!((&now[0], &now[3]), (&all[2], &all[1]));
        for plain in [1, 2, 4] {
            assert_eq!(now[plain], Saved::from(list[plain].to_owned()));
        }
        fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_damaged_file_loses_only_itself() {
        let file = place("bad");
        let bad = file.with_extension("json.bad");
        for (text, right) in [
            ("[{", 0),
            (r#"{"text": "tax"}"#, 0),
            (r#"[1, {"text": "tax", "kind": "image"}]"#, 1),
            (r#"[{"text": "tax", "kind": "image", "sort": "colour"}]"#, 1),
            (r#"[{"text": "tax", "kind": "smell", "place": "/a"}]"#, 0),
        ] {
            fs::write(&file, text).unwrap();
            let mut all = words(&some()[..1]);
            let told = complete(&mut all, &file).expect(text);
            assert!(told.contains("searches.json.bad"), "{told}");
            assert_eq!(fs::read_to_string(&bad).unwrap(), text);
            assert_eq!(all[0].text, "tax");
            assert_eq!(all[0].kind.is_some(), right > 0, "{text}");
        }
        fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn places_of_one_name_are_told_apart_where_they_differ() {
        let shown = |place: &str, twins: &[&str]| {
            let twins: Vec<_> = twins.iter().map(Path::new).collect();
            apart(Path::new(place), &twins).replace(std::path::MAIN_SEPARATOR, "/")
        };
        assert_eq!(shown("/a/Work/Reports", &[]), "");
        assert_eq!(shown("/a/Work/Reports", &["/a/Old/Reports"]), "Work/");
        // The folder right above has the same name too.
        let (a, b) = ("/c/ClientA/2026/Reports", "/c/ClientB/2026/Reports");
        assert_eq!(shown(a, &[b]), "ClientA/…/");
        assert_eq!(shown(b, &[a]), "ClientB/…/");
        // One from another client, one from another year.
        let c = "/c/ClientA/2025/Reports";
        assert_eq!(shown(a, &[b, c]), "ClientA/2026/");
        assert_eq!(shown(b, &[a, c]), "ClientB/2026/");
        assert_eq!(shown("/2026/Reports", &[a]), "");
        assert_eq!(shown(a, &["/2026/Reports"]), "ClientA/…/");
        #[cfg(windows)]
        assert_eq!(shown(r"C:\Reports", &[r"D:\Reports"]), "C:/");
    }

    #[test]
    fn the_icon_is_that_of_the_kind() {
        let all = some();
        assert!(matches!(all[0].icon(), Icon::Search));
        assert!(matches!(all[1].icon(), Icon::Image));
        assert!(matches!(all[2].icon(), Icon::Search));
    }

    #[test]
    fn all_of_a_saved_search_is_told_on_hover() {
        let all = some();
        assert_eq!(all[0].whole(), "tax");
        assert_eq!(all[1].whole(), "tax\nImages\nSorted by: Largest first");
        let work = "tax\nIn /home/ana/Work\nSorted by: Location Z–A";
        assert_eq!(all[2].whole(), work);
    }
}
