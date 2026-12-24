//! The desktop's table of results, with what was found by the text in it.
use crate::texts::Found;
use biteverything::index::Kind;
use std::io::{self, Write};

#[path = "../../../src/export.rs"]
#[allow(dead_code)]
mod desktop;
pub(crate) use desktop::table;

/// Why nothing was written, in plain words where there are any.
pub fn reason(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::PermissionDenied => "You do not have permission to write there.".into(),
        _ => crate::rename::reason(e),
    }
}

/// More rows for a table, of these.
pub fn more(found: &[Found], out: &mut impl Write) -> io::Result<()> {
    for f in found {
        let part =
            |p: Option<&std::ffi::OsStr>| p.unwrap_or_default().to_string_lossy().into_owned();
        let kind = if f.kind == Kind::Image {
            "Image"
        } else {
            "Document"
        };
        write!(
            out,
            "{},{},{kind},{},{}\r\n",
            desktop::cell(&part(f.path.file_name())),
            desktop::cell(&part(f.path.parent().map(|p| p.as_os_str()))),
            f.size,
            desktop::date(f.modified)
        )?;
    }
    Ok(())
}
