//! A disposable startup snapshot. The watcher always reconciles it with disk.
use biteverything::index::{Directory, Kind, Settings, Snapshot};
use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;
use std::{
    fs,
    io::{self, BufWriter, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
const MAGIC: &[u8] = b"BITIDX02";
pub fn location() -> Option<PathBuf> {
    directories::ProjectDirs::from("com", "BitEverything", "BitEverything")
        .map(|p| p.cache_dir().join("names.idx"))
}

struct Input<'a>(&'a [u8]);
impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn number(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn string(&mut self) -> Option<&'a str> {
        let n = u16::from_le_bytes(self.take(2)?.try_into().ok()?);
        std::str::from_utf8(self.take(n.into())?).ok()
    }
}
fn key(s: &Settings) -> Option<Vec<u8>> {
    let mut v = MAGIC.to_vec();
    v.extend(serde_json::to_vec(s).ok()?);
    Some(v)
}
fn decode(raw: &[u8], settings: &Settings) -> Option<(Snapshot, [u64; 2])> {
    let (data, hash) = raw.split_at_checked(raw.len().checked_sub(8)?)?;
    let mut hasher = DefaultHasher::new();
    hasher.write(data);
    if hasher.finish().to_le_bytes() != hash {
        return None;
    }
    let mut src = Input(data.strip_prefix(key(settings)?.as_slice())?);
    let stamp = [src.number()?, src.number()?];
    let mut snapshot = Snapshot {
        scanning: true,
        ..Default::default()
    };
    while !src.0.is_empty() {
        let path = Path::new(src.string()?);
        if !path.is_absolute()
            || !settings.allows(path)
            || path.components().any(|c| c == Component::ParentDir)
        {
            return None;
        }
        let mut dir = Directory::new(Arc::from(path));
        let count = src.number()?;
        for _ in 0..count {
            let name = src.string()?;
            if Path::new(name).file_name()?.to_str()? != name || name.contains('\0') {
                return None;
            }
            let folder = src.take(1)?[0] == 1;
            dir.push(name, folder, src.number()?, src.number()? as i64);
        }
        snapshot.count += dir.entries.len();
        snapshot.dirs.push(Arc::new(dir));
    }
    Some((snapshot, stamp))
}
pub fn load(path: &Path, s: &Settings) -> Option<(Snapshot, [u64; 2])> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > 512 * 1024 * 1024 {
        return None;
    }
    // The private cache is immutable once published. Writers use a new
    // inode and atomic rename, never truncating a mapped file.
    let map = unsafe { memmap2::Mmap::map(&file).ok()? };
    decode(&map, s)
}
fn string(out: &mut impl Write, s: &str) -> io::Result<()> {
    let n = u16::try_from(s.len()).map_err(io::Error::other)?;
    out.write_all(&n.to_le_bytes())?;
    out.write_all(s.as_bytes())
}
struct Checked<W>(W, DefaultHasher);
impl<W: Write> Write for Checked<W> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let n = self.0.write(b)?;
        self.1.write(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
pub fn save(
    path: &Path,
    s: &Settings,
    data: &Snapshot,
    stamp: [u64; 2],
    stop: &AtomicBool,
) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        options.mode(0o600);
        builder.mode(0o700);
    }
    builder.create(path.parent().unwrap())?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut out = Checked(BufWriter::new(options.open(&tmp)?), DefaultHasher::new());
    let res = (|| {
        out.write_all(&key(s).ok_or(io::ErrorKind::InvalidData)?)?;
        for n in stamp {
            out.write_all(&n.to_le_bytes())?;
        }
        for dir in &data.dirs {
            if stop.load(Ordering::Acquire) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            string(
                &mut out,
                dir.path.to_str().ok_or(io::ErrorKind::InvalidData)?,
            )?;
            out.write_all(&(dir.entries.len() as u64).to_le_bytes())?;
            for e in &dir.entries {
                string(&mut out, dir.name(e))?;
                out.write_all(&[u8::from(e.kind == Kind::Folder)])?;
                out.write_all(&e.size.to_le_bytes())?;
                out.write_all(&e.modified.to_le_bytes())?;
            }
        }
        out.0.write_all(&out.1.finish().to_le_bytes())?;
        out.flush()?;
        drop(out);
        if stop.load(Ordering::Acquire) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(tmp);
    }
    res
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip() {
        let root = std::env::temp_dir();
        let file = root.join(format!("bit-{}.idx", std::process::id()));
        let mut d = Directory::new(Arc::from(root.clone()));
        d.push("Résumé.pdf", false, 53, 99);
        let mut s = Settings {
            roots: vec![root],
            hidden: false,
            excluded: vec![],
        };
        let snap = Snapshot {
            dirs: vec![Arc::new(d)],
            count: 1,
            ..Default::default()
        };
        save(&file, &s, &snap, [4, 5], &AtomicBool::new(false)).unwrap();
        let (data, stamp) = load(&file, &s).unwrap();
        assert_eq!(stamp, [4, 5]);
        assert_eq!(data.count, 1);
        assert_eq!(data.dirs[0].name(&data.dirs[0].entries[0]), "Résumé.pdf");
        s.hidden = true;
        assert!(load(&file, &s).is_none());
        s.hidden = false;
        let mut bytes = fs::read(&file).unwrap();
        bytes[15] ^= 1;
        assert!(decode(&bytes, &s).is_none());
        assert!(decode(&bytes[..3], &s).is_none());
        fs::remove_file(file).unwrap()
    }
}
