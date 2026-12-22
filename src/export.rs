//! Write every match of a search to a file, not only the part of them the
//! window has loaded.
use biteverything::{
    index::{Kind, Snapshot},
    search::{Query, Results},
};
use std::{
    fs,
    io::{self, BufWriter, Write},
    path::Path,
    sync::Arc,
};
use time::{OffsetDateTime, UtcOffset};

/// Search again without a page limit and write what is found to `file`:
/// paths alone, one a line, when it ends in .txt, and a table otherwise.
/// Returns how many were written.
pub fn export(
    file: &Path,
    query: Query,
    snapshot: Arc<Snapshot>,
    loose: bool,
) -> io::Result<usize> {
    let query = Query {
        limit: usize::MAX,
        ..query
    };
    // Close matches are what the window shows when nothing has the words.
    let found = if loose {
        query.loosely(snapshot, || false)
    } else {
        query.search(snapshot, || false)
    };
    let found = found.unwrap_or_default();
    let plain = file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("txt"));
    // A link is written through: the file it leads to gets the list, and the
    // link stays.
    let file = &*fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    // Beside the file first, so that a full disk leaves an older export as it
    // was. Where nothing can be made beside it, as in a folder a sandbox was
    // lent one file of, it is written in place.
    let mut beside = file.as_os_str().to_owned();
    beside.push(format!(".{}.part", std::process::id()));
    let beside = Path::new(&beside);
    let fill = |out: fs::File| -> io::Result<()> {
        let mut out = BufWriter::new(out);
        if plain {
            list(&found, &mut out)?;
        } else {
            table(&found, &mut out)?;
        }
        out.into_inner()?.sync_all()
    };
    let mut open = fs::OpenOptions::new();
    open.write(true).create_new(true);
    // Whoever may not read the file it replaces may not read this one.
    #[cfg(unix)]
    let rights = fs::metadata(file).ok().map(|m| m.permissions());
    #[cfg(unix)]
    if rights.is_some() {
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    }
    match open.open(beside) {
        Ok(out) => {
            let done = fill(out);
            #[cfg(unix)]
            if let (Ok(()), Some(rights)) = (&done, rights) {
                // Some disks keep no rights and refuse. What is there then is
                // no more open than it was.
                let _ = fs::set_permissions(beside, rights);
            }
            if let Err(e) = done.and_then(|()| fs::rename(beside, file)) {
                let _ = fs::remove_file(beside);
                return Err(e);
            }
        }
        Err(_) => fill(fs::File::create(file)?)?,
    }
    Ok(found.hits.len())
}

fn list(found: &Results, out: &mut impl Write) -> io::Result<()> {
    for i in 0..found.hits.len() {
        writeln!(out, "{}", found.path(i).display())?;
    }
    Ok(())
}

fn table(found: &Results, out: &mut impl Write) -> io::Result<()> {
    // The mark Excel needs to read the file as UTF-8.
    out.write_all("\u{feff}Name,Folder,Type,Size in bytes,Modified\r\n".as_bytes())?;
    let totals = found.snapshot.sizes.latest();
    for i in 0..found.hits.len() {
        let (folder, e) = found.row(i);
        let kind = e.kind();
        // Of a folder what it takes in all, where that is known.
        let size = match kind {
            Kind::Folder => totals.as_ref().and_then(|t| t.folder(&found.path(i))),
            _ => Some(e.size()),
        };
        let size = size.map_or_else(String::new, |bytes| bytes.to_string());
        writeln!(
            out,
            "{},{},{},{size},{}\r",
            cell(&folder.name(e)),
            cell(&folder.path().to_string_lossy()),
            match kind {
                Kind::Folder => "Folder",
                Kind::Document => "Document",
                Kind::Image => "Image",
                Kind::Video => "Video",
                Kind::Audio => "Audio",
                Kind::Archive => "Archive",
                Kind::Code => "Code",
                Kind::Other => "Other",
            },
            date(e.modified())
        )?;
    }
    Ok(())
}

/// Why nothing was written, in plain words where there are any.
pub fn reason(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::PermissionDenied => "You do not have permission to write there.".into(),
        _ => crate::rename::reason(e),
    }
}

/// Text as a cell of its own. A spreadsheet takes a cell that begins with one
/// of these signs for a formula and runs it, and anyone can name a file so.
/// An apostrophe before it makes it text.
fn cell(text: &str) -> String {
    let formula = text
        .trim_start_matches([' ', '\u{a0}'])
        .starts_with(['=', '+', '-', '@', '\t', '\r', '\n', '＝', '＋', '－', '＠']);
    format!(
        "\"{}{}\"",
        if formula { "'" } else { "" },
        text.replace('"', "\"\"")
    )
}

/// A date spreadsheets read, in local time. Empty when it is not known.
fn date(seconds: i64) -> String {
    let Some(date) = (seconds != 0)
        .then(|| OffsetDateTime::from_unix_timestamp(seconds).ok())
        .flatten()
    else {
        return String::new();
    };
    let date = date.to_offset(UtcOffset::local_offset_at(date).unwrap_or(UtcOffset::UTC));
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        date.year(),
        date.month() as u8,
        date.day(),
        date.hour(),
        date.minute(),
        date.second()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use biteverything::index::Directory;

    #[test]
    fn cells_are_text_and_never_formulas() {
        assert_eq!(cell("a, b.txt"), "\"a, b.txt\"");
        assert_eq!(cell("say \"hi\"\nnow"), "\"say \"\"hi\"\"\nnow\"");
        for name in [
            "=1+1",
            "+1",
            "-draft",
            "@sum",
            "\t=1",
            " =1",
            "＝1",
            "=cmd|' /C calc'!A0",
        ] {
            assert_eq!(cell(name), format!("\"'{name}\""));
        }
        assert_eq!(cell("a=1"), "\"a=1\"");
    }

    #[test]
    fn every_match_is_written_not_only_the_page() {
        let mut dir = Directory::new(Arc::from(Path::new("/data")));
        for i in 0..5000 {
            dir.push(&format!("report {i}.pdf"), false, i, 1_700_000_000);
        }
        dir.push("=report.csv", false, 7, 0);
        dir.push("other", true, 0, 0);
        let snapshot = Arc::new(Snapshot::from_dirs(vec![dir]));
        let query = Query {
            text: "report".into(),
            limit: 10,
            ..Query::default()
        };
        let folder = std::env::temp_dir().join(format!("bit-export-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        for name in ["a.csv", "a.TXT"] {
            let file = folder.join(name);
            fs::write(&file, "older").unwrap();
            let n = export(&file, query.clone(), snapshot.clone(), false).unwrap();
            assert_eq!(n, 5001);
            let text = fs::read_to_string(&file).unwrap();
            assert_eq!(
                text.lines().count(),
                if name == "a.csv" { 5002 } else { 5001 }
            );
            if name == "a.csv" {
                assert!(text.contains("\r\n\"'=report.csv\",\"/data\",Document,7,\r\n"));
                assert!(text.contains("\"report 42.pdf\",\"/data\",Document,42,2023-11-1"));
            } else {
                let path = Path::new("/data").join("report 42.pdf");
                assert!(text.lines().any(|l| l == path.to_str().unwrap()));
            }
        }
        // A folder has the size of all it holds once that is added up.
        let mut top = Directory::new(Arc::from(Path::new("/")));
        top.push("data", true, 0, 0);
        let mut data = Directory::new(Arc::from(Path::new("/data")));
        data.push("one", false, 40, 0);
        data.push("two", false, 2, 0);
        let sized = Arc::new(Snapshot::from_dirs(vec![top, data]));
        let file = folder.join("a.csv");
        let folders = Query {
            text: "folder:data".into(),
            ..Query::default()
        };
        for size in ["", "42"] {
            export(&file, folders.clone(), sized.clone(), false).unwrap();
            let text = fs::read_to_string(&file).unwrap();
            assert!(text.contains(&format!(",Folder,{size},\r\n")), "{text}");
            sized.sizes.at(&sized);
        }
        // A file written over keeps who may read it, and a link its file.
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            let link = folder.join("link.csv");
            symlink("a.csv", &link).unwrap();
            fs::write(&file, "old").unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            export(&link, folders, sized, false).unwrap();
            assert_eq!(fs::read_link(&link).unwrap(), Path::new("a.csv"));
            assert!(fs::read_to_string(&file).unwrap().contains(",Folder,"));
            let mode = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            fs::remove_file(link).unwrap();
        }
        let denied = io::ErrorKind::PermissionDenied.into();
        assert_eq!(
            reason(&denied),
            "You do not have permission to write there."
        );
        // Nothing else is left there.
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        assert!(export(&folder.join("no/a.csv"), query, snapshot, false).is_err());
        fs::remove_dir_all(&folder).unwrap();
    }
}
