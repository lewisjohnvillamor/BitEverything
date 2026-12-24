//! Find files by name from the command line, as BitEverything does.
//!
//!   bite [options] <words>...
//!
//! Asks the running BitEverything for its live index. When it is not
//! running, searches the index it saved; with none saved, builds one first.
use biteverything::{
    index::{self, Settings, Snapshot},
    rules,
    search::Query,
    share::{self, Reply, Request},
    store,
};
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::SystemTime,
};

const HELP: &str = "\
bite: find files by name, instantly

Usage: bite [options] <words>...

Every word must appear in the name, in any case. A word with a slash in it is
looked for in the whole path. Filters work as in the app:
ext:pdf  size:1mb..5mb  date:2026-01  path:projects  file:  folder:
regex:^img_\\d+  content:text (reads inside text, PDF, Office and mail files,
slower)  -word or !word to leave out. a|b finds either, <a b>|c groups, and
inv* is a whole name. Put a query with | < > ( ) * ? or ! in single quotes, so
the shell leaves it alone.

Options:
  -n, --limit N     show at most N results (default 50, 0 to count only)
  -l, --long        show size and modification date
  -d, --folder DIR  only inside DIR (. for the current folder)
  -k, --kind KIND   folder, document, image, video, audio, archive or code
      --json        one JSON object with every field
  -h, --help        show this help

When nothing matched it lists close matches, such as those with a word in the
folder instead, and says so on stderr. In JSON they have \"close\": true.

Exit status is 0 when something matched, 1 when nothing did, close matches or
not, and 2 when the search could not be understood.";

struct Options {
    request: Request,
    long: bool,
    json: bool,
}

fn options() -> Result<Options, String> {
    let mut request = Request {
        limit: 50,
        // Run by the person in their own terminal: they may read their files.
        contents: true,
        ..Request::default()
    };
    let (mut long, mut json, mut words) = (false, false, vec![]);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "-h" | "--help" => return Err(String::new()),
            "-l" | "--long" => long = true,
            "--json" => json = true,
            "-n" | "--limit" => {
                request.limit = value(&arg)?.parse().map_err(|_| "the limit is a number")?
            }
            "-d" | "--folder" => {
                // As written, made absolute, without following links: the
                // index holds folders by the paths its locations lead to.
                let folder = PathBuf::from(value(&arg)?);
                let folder = std::path::absolute(&folder)
                    .ok()
                    .filter(|f| f.is_dir())
                    .ok_or(format!("no folder {}", folder.display()))?;
                // `.` and `..` parts are resolved by their text alone.
                let mut clean = PathBuf::new();
                for part in folder.components() {
                    match part {
                        std::path::Component::CurDir => {}
                        std::path::Component::ParentDir => {
                            clean.pop();
                        }
                        other => clean.push(other),
                    }
                }
                request.folder = Some(clean);
            }
            "-k" | "--kind" => {
                let kind = value(&arg)?;
                share::kind(&kind).ok_or(format!("unknown kind {kind}"))?;
                request.kind = Some(kind);
            }
            // A word that looks like an option but is meant as a word.
            "--" => words.extend(args.by_ref()),
            _ => words.push(arg),
        }
    }
    if words.is_empty() {
        return Err(String::new());
    }
    request.text = words.join(" ");
    // A count is of what matches.
    request.close = request.limit > 0;
    Ok(Options {
        request,
        long,
        json,
    })
}

fn first(file: &str, config: bool) -> Option<PathBuf> {
    share::places(file, config).into_iter().find(|p| p.exists())
}

// Other locations than were chosen are never searched, nor saved an index of.
fn settings() -> Result<Settings, String> {
    let Some(file) = first("settings.json", true) else {
        let settings = Settings {
            roots: directories::UserDirs::new()
                .map(|u| vec![u.home_dir().to_owned()])
                .unwrap_or_default(),
            hidden: false,
            excluded: vec![],
        };
        return Ok(settings.spelled());
    };
    let bytes = biteverything::patient(&file)
        .map_err(|e| format!("your locations could not be opened. {e}"))?;
    match Settings::lenient(&bytes) {
        Some((settings, lost)) if !lost || !settings.roots.is_empty() => Ok(settings.spelled()),
        _ => Err("your locations could not be read. Add them again in BitEverything".into()),
    }
}

// The saved index, and when it was last written.
fn saved(settings: &Settings) -> Option<(Arc<Snapshot>, SystemTime)> {
    let file = first("index.bin", false)?;
    let time = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let when = time(&file).max(time(&store::log_path(&file)))?;
    let saved = store::load(&file, settings.hidden)?;
    let mut runs = saved.runs();
    // Settings changed since it was saved, as by a hand in their file.
    if !saved.covered(settings) {
        let mut judge = rules::Judge::new(settings);
        for run in &mut runs {
            *run = rules::fit(&run.filter(|p| judge.allows(p)), settings, false);
        }
    }
    Some((Arc::new(Snapshot::of_runs(runs)), when))
}

// Whether the app is to keep its index on disk, as it is unless turned off.
fn keeps() -> bool {
    let Some(file) = first("preferences.json", true) else {
        return true;
    };
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
            .map_or(true, |p| p["keep_index"].as_bool().unwrap_or(true)),
        // Not known, so nothing is left on the disk.
        Err(_) => false,
    }
}

// Index the locations from nothing, and save the result for next time where
// the app would.
fn build(settings: Settings) -> Arc<Snapshot> {
    let keep = keeps();
    let cache = share::places("index.bin", false).into_iter().next();
    let cache = cache.filter(|_| keep);
    let first = if keep { " for the first time" } else { "" };
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let quit = stop.clone();
    let indexer = std::thread::spawn(move || {
        index::run(settings, cache, quit, move |s| {
            let _ = tx.send(s);
        })
    });
    let mut err = io::stderr();
    let mut last = Arc::new(Snapshot::default());
    for s in rx.iter() {
        let _ = write!(err, "\rIndexing{first}: {} files…", s.count);
        last = s;
        if !last.scanning {
            break;
        }
    }
    let _ = writeln!(err, "\r\x1b[K");
    stop.store(true, Ordering::Release);
    let _ = indexer.join();
    last
}

fn ago(when: SystemTime) -> String {
    let seconds = when.elapsed().map_or(0, |d| d.as_secs());
    match seconds {
        0..120 => format!("{seconds} seconds"),
        120..7200 => format!("{} minutes", seconds / 60),
        7200..172_800 => format!("{} hours", seconds / 3600),
        _ => format!("{} days", seconds / 86_400),
    }
}

// A path as a terminal may be given it. What controls the terminal is spelled
// out, as is a new line, which would pass for another result.
fn plain(path: &Path) -> String {
    let mut out = String::new();
    for c in path.to_string_lossy().chars() {
        if c.is_control() {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

#[test]
fn a_name_cannot_control_the_terminal() {
    let path = Path::new("/a/é b\u{1b}]0;x\u{7}\nc\u{9b}.txt");
    assert_eq!(plain(path), r"/a/é b\u{1b}]0;x\u{7}\nc\u{9b}.txt");
}

fn print(reply: &Reply, o: &Options) -> io::Result<()> {
    let mut out = io::stdout().lock();
    let terminal = io::IsTerminal::is_terminal(&out);
    let mut out = io::BufWriter::new(&mut out);
    if o.json {
        serde_json::to_writer(&mut out, reply)?;
        writeln!(out)?;
    } else if o.request.limit == 0 {
        writeln!(out, "{}", reply.total)?;
    } else {
        for hit in &reply.hits {
            // Programs get names as they are.
            let path = if terminal {
                plain(&hit.path)
            } else {
                hit.path.display().to_string()
            };
            if o.long {
                let size = if hit.folder {
                    "folder".into()
                } else {
                    hit.size.to_string()
                };
                writeln!(out, "{size:>12}  {}  {path}", date(hit.modified))?;
            } else {
                writeln!(out, "{path}")?;
            }
        }
    }
    out.flush()
}

/// A Unix time as a UTC date, by the inverse of Howard Hinnant's
/// days-from-civil.
fn date(seconds: i64) -> String {
    let z = seconds.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn main() -> ExitCode {
    let o = match options() {
        Ok(o) => o,
        Err(e) if e.is_empty() => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("bite: {e}");
            return ExitCode::from(2);
        }
    };
    // Said at once, rather than after an index has been built for it.
    let query = Query {
        text: o.request.text.clone(),
        ..Query::default()
    };
    if let Some(problem) = query.problem() {
        eprintln!("bite: {problem}");
        return ExitCode::from(2);
    }
    let reply = match share::ask(&o.request) {
        Some(reply) => {
            if reply.scanning {
                eprintln!("bite: BitEverything is still indexing; more may match.");
            }
            reply
        }
        None => {
            let settings = match settings() {
                Ok(settings) => settings,
                Err(e) => {
                    eprintln!("bite: {e}");
                    return ExitCode::from(2);
                }
            };
            let roots = settings.roots.clone();
            let snapshot = match saved(&settings) {
                Some((snapshot, when)) => {
                    if when.elapsed().is_ok_and(|d| d.as_secs() > 600) {
                        eprintln!(
                            "bite: from the index saved {} ago. Open BitEverything to keep it current.",
                            ago(when)
                        );
                    }
                    snapshot
                }
                None => build(settings),
            };
            share::answer(&snapshot, &roots, &o.request)
        }
    };
    if let Some(e) = &reply.error {
        eprintln!("bite: {e}");
        return ExitCode::from(2);
    }
    if let Some(folder) = &o.request.folder
        && !reply
            .roots
            .iter()
            .any(|r| folder.starts_with(r) || r.starts_with(folder))
    {
        eprintln!(
            "bite: {} is outside the indexed locations.",
            folder.display()
        );
    }
    if reply.close {
        eprintln!("bite: nothing matched. These are close matches.");
    }
    if print(&reply, &o).is_err() {
        // A closed pipe, as `bite x | head` makes, is not an error.
        return ExitCode::SUCCESS;
    }
    if reply.total > 0 && !reply.close {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
