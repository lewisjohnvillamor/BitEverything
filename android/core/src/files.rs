//! What a person does with files: rename, move, copy, and move to the trash
//! and back. Nothing is ever written over, and nothing is gone for good
//! until it is deleted from the trash.
use crate::rename::{self, move_new};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// This app's own folder at the top of each storage, so that nothing has to
/// be copied to get into the trash. Hidden, and marked so that no gallery
/// shows what is in it.
pub const OWN: &str = ".BitEverything";

/// Something in the trash.
#[derive(Clone, Debug, PartialEq)]
pub struct Thrown {
    /// Where it lies now.
    pub path: PathBuf,
    /// Where it was.
    pub from: PathBuf,
    /// Seconds since 1970.
    pub time: i64,
    pub size: u64,
    pub folder: bool,
}

/// The folder of the trash on the storage at `root`.
pub fn trash_of(root: &Path) -> PathBuf {
    root.join(OWN).join("trash")
}

fn root_of<'a>(path: &Path, roots: &'a [PathBuf]) -> Option<&'a PathBuf> {
    let over = roots.iter().filter(|r| path.starts_with(r));
    over.max_by_key(|r| r.as_os_str().len())
}

// Why this is not to be moved or deleted, whoever asks.
fn guarded(path: &Path, roots: &[PathBuf]) -> Result<PathBuf, String> {
    let plain = |c| {
        matches!(
            c,
            std::path::Component::Normal(_) | std::path::Component::RootDir
        )
    };
    let root = root_of(path, roots).filter(|_| path.components().all(plain));
    let Some(root) = root else {
        return Err("It is not in this phone's shared storage.".into());
    };
    let rest = path.strip_prefix(root).unwrap_or(path);
    let first = rest.components().next();
    let own = first.is_some_and(|c| c.as_os_str() == OWN);
    let system = [
        "",
        "Android",
        "Android/data",
        "Android/obb",
        "Android/media",
    ];
    if own || system.iter().any(|s| rest == Path::new(s)) {
        return Err("Android or this app needs that folder.".into());
    }
    if path.symlink_metadata().is_err() {
        return Err("It has moved or been deleted.".into());
    }
    Ok(root.clone())
}

fn told(e: io::Error) -> String {
    match e.kind() {
        io::ErrorKind::StorageFull => "There is not enough room.".into(),
        _ => rename::reason(&e),
    }
}

/// Give `path` another name where it lies. See `rename::rename`.
pub fn rename(path: &Path, name: &str, roots: &[PathBuf]) -> Result<PathBuf, String> {
    guarded(path, roots)?;
    rename::rename(path, name)
}

// A new folder in `all`, on the storage at `root`.
fn new_own(root: &Path, all: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(all).map_err(told)?;
    let _ = fs::write(root.join(OWN).join(".nomedia"), "");
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |d| d.as_millis());
    // Two things may come in the same moment.
    (0..1000)
        .map(|n| all.join(format!("{now}-{n}")))
        .find(|own| fs::create_dir(own).is_ok())
        .ok_or("This storage cannot be written to.".into())
}

/// Clear away what copies left that the system ended half way.
pub fn tidy(roots: &[PathBuf]) {
    for root in roots {
        let _ = fs::remove_dir_all(root.join(OWN).join("copying"));
    }
}

/// Move `path` to the trash, and return where it is then.
pub fn trash(path: &Path, roots: &[PathBuf]) -> Result<PathBuf, String> {
    let root = guarded(path, roots)?;
    let name = path.file_name().ok_or("It has no name.")?;
    // A folder for each, as two may have the same name.
    let own = new_own(&root, &trash_of(&root))?;
    let note = own.with_extension("json");
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |d| d.as_secs());
    // Where it was is known before it moves, so it can always go back.
    let done = (|| {
        let mut file = fs::File::create(&note)?;
        serde_json::to_writer(&mut file, &(path.to_string_lossy(), now))?;
        file.flush()?;
        let to = own.join(name);
        move_new(path, &to)?;
        Ok(to)
    })();
    done.map_err(|e| {
        let _ = fs::remove_dir(&own);
        let _ = fs::remove_file(&note);
        told(e)
    })
}

/// Everything in the trash of every storage, the latest first.
pub fn thrown(roots: &[PathBuf]) -> Vec<Thrown> {
    let mut found = vec![];
    for root in roots {
        for own in fs::read_dir(trash_of(root)).into_iter().flatten().flatten() {
            let own = own.path();
            if !own.is_dir() {
                continue;
            }
            let id = own.file_name().unwrap_or_default().to_string_lossy();
            let note: Option<(PathBuf, i64)> = fs::read(own.with_extension("json"))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok());
            for one in fs::read_dir(&own).into_iter().flatten().flatten() {
                let path = one.path();
                let Ok(about) = path.symlink_metadata() else {
                    continue;
                };
                // Without its note it goes back to the top folder.
                let millis = id.split('-').next().and_then(|n| n.parse::<i64>().ok());
                let lost = || (root.join(one.file_name()), millis.unwrap_or(0) / 1000);
                let (from, time) = note.clone().unwrap_or_else(lost);
                found.push(Thrown {
                    size: weight(&path),
                    folder: about.is_dir(),
                    path,
                    from,
                    time,
                });
            }
        }
    }
    found.sort_by(|a, b| (b.time, &a.from).cmp(&(a.time, &b.from)));
    found
}

fn weight(path: &Path) -> u64 {
    match path.symlink_metadata() {
        Ok(m) if m.is_dir() => fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| weight(&e.path()))
            .sum(),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

// The folder of one thing in the trash, and nothing but that.
fn own_of(path: &Path, roots: &[PathBuf]) -> Result<PathBuf, String> {
    let own = path.parent().filter(|own| {
        let trash = own.parent();
        path.file_name().is_some() && roots.iter().any(|r| Some(&*trash_of(r)) == trash)
    });
    let own = own.ok_or("It is not in the trash.")?;
    match own.file_name().and_then(|n| n.to_str()) {
        Some(id) if id.bytes().all(|b| b.is_ascii_digit() || b == b'-') => Ok(own.to_owned()),
        _ => Err("It is not in the trash.".into()),
    }
}

fn forget(own: &Path) {
    // Only once it is empty.
    if fs::remove_dir(own).is_ok() {
        let _ = fs::remove_file(own.with_extension("json"));
    }
}

/// Put something in the trash back where it was, and return where that is.
/// It gets another name if its own is taken by now.
pub fn restore(path: &Path, roots: &[PathBuf]) -> Result<PathBuf, String> {
    let own = own_of(path, roots)?;
    let from = thrown(roots).into_iter().find(|t| t.path == path);
    let from = from.ok_or("It is not in the trash any more.")?.from;
    // A note anyone could have written does not lead out of the storage.
    let plain = |c| !matches!(c, std::path::Component::ParentDir);
    if root_of(&from, roots).is_none() || !from.components().all(plain) {
        return Err("The storage it was on is not there.".into());
    }
    let folder = from.parent().ok_or("It has no folder.")?;
    fs::create_dir_all(folder).map_err(told)?;
    let to = settle(path, folder, from.file_name().unwrap_or_default()).map_err(told)?;
    forget(&own);
    Ok(to)
}

/// Delete something in the trash for good.
pub fn delete(path: &Path, roots: &[PathBuf]) -> Result<(), String> {
    let own = own_of(path, roots)?;
    let about = path.symlink_metadata().map_err(told)?;
    let done = match about.is_dir() {
        true => fs::remove_dir_all(path),
        false => fs::remove_file(path),
    };
    done.map_err(told)?;
    forget(&own);
    Ok(())
}

// `name`, or `name (2)` and so on.
fn numbered(name: &std::ffi::OsStr, n: usize, folder: bool) -> PathBuf {
    if n == 1 {
        return name.into();
    }
    let path = Path::new(name);
    let stem = path.file_stem().unwrap_or(name).to_string_lossy();
    match path.extension().filter(|_| !folder) {
        Some(end) => format!("{stem} ({n}).{}", end.to_string_lossy()).into(),
        None => format!("{} ({n})", name.to_string_lossy()).into(),
    }
}

// Move to a name in `folder` that is free.
fn settle(from: &Path, folder: &Path, name: &std::ffi::OsStr) -> io::Result<PathBuf> {
    let dir = from.symlink_metadata()?.is_dir();
    for n in 1..10_000 {
        let to = folder.join(numbered(name, n, dir));
        match move_new(from, &to) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            done => return done.map(|()| to),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Copy `path` into `folder`, or move it there when `cut`, and return where
/// it is then. It gets another name if there is one like it. `stop` ends a
/// copy under way, of which nothing is left then.
pub fn place(
    path: &Path,
    folder: &Path,
    cut: bool,
    roots: &[PathBuf],
    stop: &dyn Fn() -> bool,
) -> Result<PathBuf, String> {
    guarded(path, roots)?;
    let root = root_of(folder, roots).ok_or("It is not in this phone's shared storage.")?;
    if folder.starts_with(root.join(OWN)) || !folder.is_dir() {
        return Err("That folder is not there.".into());
    }
    if folder.starts_with(path) {
        return Err("A folder cannot go into itself.".into());
    }
    let name = path.file_name().ok_or("It has no name.")?;
    if cut {
        if path.parent() == Some(folder) {
            return Err("It is in that folder already.".into());
        }
        match settle(path, folder, name) {
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
            done => return done.map_err(told),
        }
    }
    // Out of sight until it is whole.
    let own = new_own(root, &root.join(OWN).join("copying"))?;
    let part = own.join(name);
    let done = duplicate(path, &part, stop).and_then(|()| settle(&part, folder, name));
    let _ = fs::remove_dir_all(&own);
    let to = done.map_err(|e| match e.kind() {
        io::ErrorKind::Interrupted => "Stopped.".into(),
        _ => told(e),
    })?;
    if cut {
        // The copy is whole. Now the first one goes, by way of the trash, so
        // that even this can be undone.
        trash(path, roots).map_err(|e| format!("It was copied, but is also still there. {e}"))?;
    }
    Ok(to)
}

fn duplicate(from: &Path, to: &Path, stop: &dyn Fn() -> bool) -> io::Result<()> {
    let about = from.symlink_metadata()?;
    if about.is_dir() {
        fs::create_dir(to)?;
        for one in fs::read_dir(from)? {
            let one = one?;
            duplicate(&one.path(), &to.join(one.file_name()), stop)?;
        }
        return Ok(());
    }
    if !about.is_file() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let mut source = fs::File::open(from)?;
    let mut target = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    let mut buffer = vec![0; 1 << 18];
    let mut size = 0;
    loop {
        if stop() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = source.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        target.write_all(&buffer[..n])?;
        size += n as u64;
    }
    target.sync_all()?;
    if size != about.len() || target.metadata()?.len() != size {
        return Err(io::Error::other("The file changed while it was copied."));
    }
    // Some storage does not let the date be set. The copy is good anyway.
    if let Ok(time) = about.modified() {
        let _ = target.set_modified(time);
    }
    Ok(())
}
