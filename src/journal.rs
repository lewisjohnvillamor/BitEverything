//! A conservative fast path for quiet NTFS volumes. No journal creation,
//! elevation or service. Any change or uncertainty requires normal reconciliation.
use biteverything::index::Settings;
#[cfg(not(windows))]
pub fn checkpoint(_: &Settings) -> Option<[u64; 2]> {
    None
}

#[cfg(windows)]
pub fn checkpoint(settings: &Settings) -> Option<[u64; 2]> {
    use std::{
        fs::OpenOptions,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
        path::{Component, Prefix},
        ptr::null_mut,
    };
    use windows_sys::Win32::System::{
        IO::DeviceIoControl,
        Ioctl::{FSCTL_QUERY_USN_JOURNAL, USN_JOURNAL_DATA_V0},
    };
    let [root] = settings.roots.as_slice() else {
        return None;
    };
    let Component::Prefix(p) = root.components().next()? else {
        return None;
    };
    let Prefix::Disk(letter) = p.kind() else {
        return None;
    };
    let volume = OpenOptions::new()
        .access_mode(0)
        .share_mode(7)
        .open(format!(r"\\.\{}:", letter as char))
        .ok()?;
    let mut data = USN_JOURNAL_DATA_V0::default();
    let mut bytes = 0;
    // The volume stays open and the aligned output buffer lives across this synchronous call.
    let ok = unsafe {
        DeviceIoControl(
            volume.as_raw_handle(),
            FSCTL_QUERY_USN_JOURNAL,
            std::ptr::null(),
            0,
            (&mut data as *mut USN_JOURNAL_DATA_V0).cast(),
            std::mem::size_of_val(&data) as u32,
            &mut bytes,
            null_mut(),
        )
    };
    if ok == 0 || bytes < 24 || data.UsnJournalID == 0 || data.NextUsn <= 0 {
        return None;
    }
    Some([data.UsnJournalID, data.NextUsn as u64])
}
