//! Searching inside files.
use biteverything::{
    index::{Directory, Snapshot},
    search::Query,
};
use std::{fs, path::PathBuf, sync::Arc};

fn found(data: &Arc<Snapshot>, text: &str) -> Vec<String> {
    let r = Query {
        text: text.into(),
        ..Default::default()
    }
    .search(data.clone(), || false)
    .unwrap();
    let mut names: Vec<String> = (0..r.hits.len())
        .map(|i| {
            r.path(i)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

#[test]
fn text_inside_files_is_found_in_any_case_and_encoding() {
    let root = std::env::temp_dir().join(format!("bit-content-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("Sub")).unwrap();
    let root = biteverything::index::real(&root);
    fs::write(
        root.join("Notes.txt"),
        b"Meeting about the Quarterly BUDGET\n",
    )
    .unwrap();
    fs::write(root.join("other.txt"), b"nothing to see here").unwrap();
    // UTF-16 with its mark, as Windows Notepad once saved by default.
    let wide: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain("Budget for 2027".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    fs::write(root.join("wide.txt"), wide).unwrap();
    // The word straddles two of the pieces a file is read in.
    let mut long = vec![b'x'; (1 << 16) - 3];
    long.extend_from_slice(b"budget");
    fs::write(root.join("long.log"), long).unwrap();
    fs::write(
        root.join("bin.dat"),
        [0, 1, 2, b'b', b'u', b'd', b'g', b'e', b't', 0],
    )
    .unwrap();
    let mut dir = Directory::new(Arc::from(root.as_path()));
    for (name, folder) in [
        ("Notes.txt", false),
        ("other.txt", false),
        ("wide.txt", false),
        ("long.log", false),
        ("bin.dat", false),
        ("Sub", true),
        ("missing.txt", false),
    ] {
        dir.push(name, folder, 1, 1);
    }
    let data = Arc::new(Snapshot::from_dirs(vec![dir]));
    let mut want = vec!["Notes.txt", "bin.dat", "long.log", "wide.txt"];
    want.sort();
    assert_eq!(found(&data, "content:budget"), want);
    assert_eq!(
        found(&data, "content:BUDGET ext:txt"),
        ["Notes.txt", "wide.txt"]
    );
    assert_eq!(found(&data, r#"content:"quarterly budget""#), ["Notes.txt"]);
    assert_eq!(
        found(&data, "-content:budget"),
        ["Sub", "missing.txt", "other.txt"]
    );
    assert!(found(&data, "content:absent").is_empty());
    let _ = fs::remove_dir_all(PathBuf::from(&root));
}
