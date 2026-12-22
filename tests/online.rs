//! Files that are only online, as OneDrive keeps them, are not downloaded.
#![cfg(windows)]
use biteverything::{
    index::{Directory, Snapshot},
    search::Query,
};
use std::{
    fs,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
    ptr::null,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::{CloudFilters::*, FileSystem::*};

static ASKED: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn fetch(_: *const CF_CALLBACK_INFO, _: *const CF_CALLBACK_PARAMETERS) {
    ASKED.fetch_add(1, Ordering::SeqCst);
}

fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// Makes `root` a cloud folder holding one file that is not here, and
/// answers for it. Everything it asks for is counted, nothing is given.
fn cloud(root: &Path, name: &str) -> CF_CONNECTION_KEY {
    let (path, name) = (wide(root), wide(name));
    let (maker, version) = (wide("BitEverything test"), wide("1"));
    let about = CF_SYNC_REGISTRATION {
        StructSize: size_of::<CF_SYNC_REGISTRATION>() as u32,
        ProviderName: maker.as_ptr(),
        ProviderVersion: version.as_ptr(),
        ..Default::default()
    };
    let mut rules = CF_SYNC_POLICIES {
        StructSize: size_of::<CF_SYNC_POLICIES>() as u32,
        ..Default::default()
    };
    rules.Hydration.Primary = CF_HYDRATION_POLICY_FULL;
    rules.Population.Primary = CF_POPULATION_POLICY_ALWAYS_FULL;
    let table = [
        CF_CALLBACK_REGISTRATION {
            Type: CF_CALLBACK_TYPE_FETCH_DATA,
            Callback: Some(fetch),
        },
        CF_CALLBACK_REGISTRATION {
            Type: CF_CALLBACK_TYPE_NONE,
            Callback: None,
        },
    ];
    let mut file = CF_PLACEHOLDER_CREATE_INFO {
        RelativeFileName: name.as_ptr(),
        FileIdentity: name.as_ptr().cast(),
        FileIdentityLength: 2,
        Flags: CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC,
        ..Default::default()
    };
    file.FsMetadata.FileSize = 5000;
    file.FsMetadata.BasicInfo.FileAttributes = FILE_ATTRIBUTE_NORMAL;
    let (mut made, mut key) = (0, 0);
    // The strings and tables outlive the calls that read them.
    unsafe {
        let r = CfRegisterSyncRoot(path.as_ptr(), &about, &rules, CF_REGISTER_FLAG_NONE);
        assert_eq!(r, 0, "register {r:#x}");
        let r = CfConnectSyncRoot(
            path.as_ptr(),
            table.as_ptr(),
            null(),
            CF_CONNECT_FLAG_NONE,
            &mut key,
        );
        assert_eq!(r, 0, "connect {r:#x}");
        let r = CfCreatePlaceholders(path.as_ptr(), &mut file, 1, CF_CREATE_FLAG_NONE, &mut made);
        assert_eq!((r, made), (0, 1), "placeholder {r:#x}");
    }
    key
}

fn found(data: &Arc<Snapshot>, text: &str) -> usize {
    Query {
        text: text.into(),
        ..Default::default()
    }
    .search(data.clone(), || false)
    .unwrap()
    .total
}

#[test]
fn a_search_does_not_download_a_file_that_is_only_online() {
    let root = std::env::temp_dir().join(format!("bit-online-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let root = biteverything::index::real(&root);
    fs::write(root.join("here.txt"), b"the budget").unwrap();
    let key = cloud(&root, "away.txt");
    let away = root.join("away.txt");
    println!(
        "attributes {:#x}",
        away.metadata().unwrap().file_attributes()
    );
    let mut dir = Directory::new(Arc::from(root.as_path()));
    dir.push("here.txt", false, 10, 1);
    dir.push("away.txt", false, 5000, 1);
    let data = Arc::new(Snapshot::from_dirs(vec![dir]));

    // Both are there by name, and only the one on this computer is read.
    assert_eq!(found(&data, "ext:txt"), 2);
    assert_eq!(found(&data, "content:budget"), 1);
    assert_eq!(ASKED.load(Ordering::SeqCst), 0, "the search asked for it");

    // Reading it plainly does ask, so the count above means something.
    let reading = std::thread::spawn(move || fs::read(away).is_ok());
    let began = Instant::now();
    while ASKED.load(Ordering::SeqCst) == 0 && began.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let asked = ASKED.load(Ordering::SeqCst);
    unsafe { CfDisconnectSyncRoot(key) };
    assert!(!reading.join().unwrap());
    unsafe { CfUnregisterSyncRoot(wide(&root).as_ptr()) };
    let _ = fs::remove_dir_all(&root);
    assert!(asked > 0, "a plain read did not ask");
}
