//! Arrays read straight from a file the system maps into memory, for the
//! low-memory mode. The system keeps the pages it has room for and drops
//! the rest, reading them again from the file when they are next wanted, so
//! an index can be larger than the memory it is given.
//!
//! A map file belongs to the process that wrote it and to no one else: on
//! Linux and macOS it is unlinked as soon as it is mapped, and on Windows
//! it is deleted when its last handle closes. Nothing is left behind, even
//! after a crash.
use std::{
    fs, io,
    ops::Deref,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

/// A file mapped read-only into memory.
pub struct Map {
    at: *const u8,
    len: usize,
    // Read into memory instead, where the system would not map the file.
    held: Option<Vec<u64>>,
    #[cfg(windows)]
    handles: (isize, std::fs::File),
}

// The mapping is read-only and lives as long as the Map: any thread may read it.
unsafe impl Send for Map {}
unsafe impl Sync for Map {}

#[cfg(unix)]
mod system {
    use std::ffi::{c_int, c_void};
    unsafe extern "C" {
        pub fn mmap(
            at: *mut c_void,
            len: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            off: i64,
        ) -> *mut c_void;
        pub fn munmap(at: *mut c_void, len: usize) -> c_int;
    }
    pub const READ: c_int = 1;
    pub const SHARED: c_int = 1;
}

impl Map {
    /// Map all of `file`, which must not change while mapped.
    fn of(file: fs::File, len: usize) -> io::Result<Self> {
        if len == 0 {
            return Ok(Self {
                at: std::ptr::NonNull::<u64>::dangling().as_ptr() as *const u8,
                len: 0,
                held: None,
                #[cfg(windows)]
                handles: (0, file),
            });
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // A fresh read-only shared mapping of a whole file we hold open.
            let at = unsafe {
                system::mmap(
                    std::ptr::null_mut(),
                    len,
                    system::READ,
                    system::SHARED,
                    file.as_raw_fd(),
                    0,
                )
            };
            if at as isize == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                at: at as *const u8,
                len,
                held: None,
            })
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::Memory::{
                CreateFileMappingW, FILE_MAP_READ, MapViewOfFile, PAGE_READONLY,
            };
            // A read-only mapping of the whole file and a view of all of it.
            let mapping = unsafe {
                CreateFileMappingW(
                    file.as_raw_handle(),
                    std::ptr::null(),
                    PAGE_READONLY,
                    0,
                    0,
                    std::ptr::null(),
                )
            };
            if mapping.is_null() {
                return Err(io::Error::last_os_error());
            }
            let view = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0) };
            if view.Value.is_null() {
                let e = io::Error::last_os_error();
                unsafe { windows_sys::Win32::Foundation::CloseHandle(mapping) };
                return Err(e);
            }
            Ok(Self {
                at: view.Value as *const u8,
                len,
                held: None,
                handles: (mapping as isize, file),
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = file;
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    /// Map a file written earlier, which must not change while mapped.
    pub fn open(path: &Path) -> io::Result<Arc<Map>> {
        let file = fs::File::open(path)?;
        let len = usize::try_from(file.metadata()?.len()).map_err(io::Error::other)?;
        Ok(Arc::new(Map::of(file, len)?))
    }

    pub fn bytes(&self) -> &[u8] {
        // The mapping stays valid and unchanged for the life of `self`.
        unsafe { std::slice::from_raw_parts(self.at, self.len) }
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        if self.len == 0 || self.held.is_some() {
            return;
        }
        #[cfg(unix)]
        unsafe {
            system::munmap(self.at as *mut _, self.len);
        }
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Memory::{MEMORY_MAPPED_VIEW_ADDRESS, UnmapViewOfFile};
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.at as *mut _,
            });
            windows_sys::Win32::Foundation::CloseHandle(self.handles.0 as _);
        }
    }
}

/// A file being written to be mapped once done.
pub struct Spill {
    file: io::BufWriter<fs::File>,
    len: usize,
    // A write failed: nothing more goes in, so no array is ever recorded
    // at a place the file does not hold it.
    failed: bool,
    // How much is surely in the file, as of the last flush.
    good: usize,
    // A file kept for later launches: where it is written, and the name it
    // takes once whole.
    kept: Option<(std::path::PathBuf, std::path::PathBuf)>,
    // A kept file given up on, to lose its name once mapped.
    temporary: Option<std::path::PathBuf>,
}

impl Spill {
    /// A new file in `folder`, private to this process.
    pub fn create(folder: &Path) -> io::Result<Self> {
        static SERIAL: AtomicU32 = AtomicU32::new(0);
        let path = folder.join(format!(
            "blocks-{}-{}.map",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let mut open = fs::OpenOptions::new();
        open.read(true).write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Shared for deleting, and deleted once the last handle closes.
            open.share_mode(0x1 | 0x2 | 0x4).custom_flags(0x0400_0000);
        }
        fs::create_dir_all(folder)?;
        let file = open.open(&path)?;
        // Nameless from the start: open, it can still be written, read and
        // mapped, and nothing is left behind whatever happens next.
        #[cfg(unix)]
        let _ = fs::remove_file(&path);
        Ok(Self {
            file: io::BufWriter::with_capacity(1 << 20, file),
            len: 0,
            failed: false,
            good: 0,
            kept: None,
            temporary: None,
        })
    }

    /// A file kept beside the index for later launches, named `path` once
    /// it is whole. Until then it has a temporary name, which a later
    /// launch clears if this one never finishes.
    pub fn create_kept(path: &Path) -> io::Result<Self> {
        let tmp = path.with_extension(format!("map-{}.tmp", std::process::id()));
        let mut open = fs::OpenOptions::new();
        open.read(true).write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
        let file = open.open(&tmp)?;
        Ok(Self {
            file: io::BufWriter::with_capacity(1 << 20, file),
            len: 0,
            failed: false,
            good: 0,
            kept: Some((tmp, path.to_owned())),
            temporary: None,
        })
    }

    pub fn is_kept(&self) -> bool {
        self.kept.is_some() && !self.failed
    }

    /// Not to be kept after all: mapped as any other and its name dropped.
    pub fn unkeep(&mut self) {
        if let Some((tmp, _)) = self.kept.take() {
            self.temporary = Some(tmp);
        }
    }

    /// Write `items` aligned to eight bytes, and say where they start.
    pub fn put<T: Copy>(&mut self, items: &[T]) -> io::Result<usize> {
        if self.failed {
            return Err(io::Error::other("an earlier write failed"));
        }
        let at = self.write(items);
        self.failed |= at.is_err();
        at
    }

    fn write<T: Copy>(&mut self, items: &[T]) -> io::Result<usize> {
        use io::Write;
        let pad = self.len.next_multiple_of(8) - self.len;
        self.file.write_all(&[0; 8][..pad])?;
        self.len += pad;
        let at = self.len;
        // Plain data with no padding of its own, written as it lies in memory.
        let bytes = unsafe {
            std::slice::from_raw_parts(items.as_ptr() as *const u8, std::mem::size_of_val(items))
        };
        self.file.write_all(bytes)?;
        self.len += bytes.len();
        Ok(at)
    }

    /// Push what was written so far into the file. What a block put is
    /// relied on only once this has succeeded.
    pub fn flush(&mut self) -> io::Result<()> {
        use io::Write;
        if self.failed {
            return Err(io::Error::other("an earlier write failed"));
        }
        let done = self.file.flush();
        self.failed |= done.is_err();
        if done.is_ok() {
            self.good = self.len;
        }
        done
    }

    /// Map what was written. Where the system will not map it, it is read
    /// into memory instead: the index then just takes memory as usual.
    pub fn finish(mut self) -> io::Result<Arc<Map>> {
        use io::{Read, Seek};
        if !self.failed {
            let _ = self.flush();
        }
        // A kept file takes its name only once whole and on disk. One that
        // failed is mapped as any other.
        if self.failed {
            self.unkeep();
        }
        // Only what reached the file is mapped. Anything still buffered
        // belongs to a block that failed to go in, and is left out.
        let (mut file, _) = self.file.into_parts();
        // The kept name is taken while the file stays open, and it is mapped
        // from this handle whatever lies under that name by then. Where the
        // name cannot be had, as on Windows while an older map file is still
        // mapped, this one is used under its own name and given up after.
        if let Some((tmp, path)) = self.kept.take()
            && !(file.sync_all().is_ok() && fs::rename(&tmp, &path).is_ok())
        {
            self.temporary = Some(tmp);
        }
        let len = self.good;
        // Linux and macOS read a mapping from the same cache the writes
        // went to. Windows is asked to make sure.
        #[cfg(windows)]
        file.sync_data()?;
        let map = match file.try_clone().and_then(|f| Map::of(f, len)) {
            Ok(map) => map,
            Err(_) => {
                // Eight-byte words keep every array as aligned as written.
                let mut held = vec![0_u64; len.div_ceil(8)];
                file.rewind()?;
                let bytes =
                    unsafe { std::slice::from_raw_parts_mut(held.as_mut_ptr() as *mut u8, len) };
                file.read_exact(bytes)?;
                Map {
                    at: held.as_ptr() as *const u8,
                    len,
                    held: Some(held),
                    #[cfg(windows)]
                    handles: (0, file),
                }
            }
        };
        // Mapped, a file given up on needs no name. Windows keeps it until
        // the index's next launch clears what an interrupted save left.
        #[cfg(unix)]
        if let Some(tmp) = self.temporary.take() {
            let _ = fs::remove_file(tmp);
        }
        Ok(Arc::new(map))
    }
}

/// An array held in memory, or in a mapped file.
pub enum Slab<T: 'static> {
    Owned(Box<[T]>),
    Mapped(Arc<Map>, usize, usize),
}

impl<T> Deref for Slab<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        match self {
            Slab::Owned(items) => items,
            // Written by `Spill::put` as exactly `len` items at an aligned
            // place, in a mapping that lives as long as this slab.
            Slab::Mapped(map, at, len) => unsafe {
                std::slice::from_raw_parts(map.bytes().as_ptr().add(*at) as *const T, *len)
            },
        }
    }
}

impl<T> From<Vec<T>> for Slab<T> {
    fn from(items: Vec<T>) -> Self {
        Slab::Owned(items.into())
    }
}

/// Text held in memory, or in a mapped file.
pub struct Text(Slab<u8>);

impl Deref for Text {
    type Target = str;
    fn deref(&self) -> &str {
        // Only ever made from a String, in memory or written to a map.
        unsafe { std::str::from_utf8_unchecked(&self.0) }
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Text(text.into_bytes().into())
    }
}

impl Text {
    pub fn mapped(map: Arc<Map>, at: usize, len: usize) -> Self {
        Text(Slab::Mapped(map, at, len))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_arrays_read_back_from_the_map() {
        let folder = std::env::temp_dir().join(format!("bit-map-{}", std::process::id()));
        let mut spill = Spill::create(&folder).unwrap();
        let a = spill.put(&[1_u8, 2, 3]).unwrap();
        let b = spill.put(&[7_u64, 8, 9]).unwrap();
        let c = spill.put("héllo".as_bytes()).unwrap();
        let map = spill.finish().unwrap();
        let bytes: Slab<u8> = Slab::Mapped(map.clone(), a, 3);
        let words: Slab<u64> = Slab::Mapped(map.clone(), b, 3);
        let text = Text::mapped(map, c, "héllo".len());
        assert_eq!(&*bytes, &[1, 2, 3]);
        assert_eq!(&*words, &[7, 8, 9]);
        assert_eq!(&*text, "héllo");
        // Nothing is left on disk while it is mapped, on Linux and macOS.
        #[cfg(unix)]
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&folder);
    }
}
