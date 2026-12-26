//! The `tesseract` command, where it is installed.
use super::{
    Refused, Until,
    header::{Kind, Picture},
};
use std::{
    ffi::OsStr,
    io::{self, Read, Write},
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{RecvTimeoutError, channel},
    time::{Duration, Instant},
};

const MISSING: Refused =
    Refused::Engine("Reading pictures needs the tesseract command, which is not installed.");
const FAILED: Refused = Refused::Picture("The words in the picture could not be read.");

pub struct Reader {
    command: PathBuf,
    languages: Vec<String>,
    // The ones to read with, as the command takes them.
    chosen: String,
    // Whether it can find which way up a picture is.
    turns: bool,
}

impl Reader {
    pub fn new() -> Result<Self, Refused> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        Self::with(find(&path).ok_or(MISSING)?)
    }

    fn with(command: PathBuf) -> Result<Self, Refused> {
        let until = Until {
            end: Instant::now() + Duration::from_secs(10),
            stop: &|| false,
        };
        let listed = run(&command, &["--list-langs"], None, &until).map_err(|_| MISSING)?;
        let languages: Vec<_> = listed
            .lines()
            .skip(1)
            .filter(|l| !l.is_empty() && *l != "osd")
            .map(str::to_owned)
            .collect();
        let turns = listed.lines().any(|l| l == "osd");
        // The first of these that is set is the one in force.
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .into_iter()
            .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
            .unwrap_or_default();
        let chosen = choose(&locale, &languages).ok_or(Refused::NoLanguage)?;
        Ok(Self {
            command,
            languages,
            chosen,
            turns,
        })
    }

    pub fn languages(&self) -> Vec<String> {
        self.languages.clone()
    }

    /// The picture goes in as standard input, so its name is never something
    /// the command could take for an option, an address or a list of files.
    pub fn read(
        &mut self,
        bytes: Vec<u8>,
        picture: Picture,
        until: &Until,
    ) -> Result<String, Refused> {
        if picture.kind == Kind::Heif {
            return Err(Refused::Picture(
                "The tesseract command cannot read this kind of picture.",
            ));
        }
        // As words wherever they are: looking for the paragraphs of a page, as
        // it otherwise does, loses the prices of a receipt. It does not heed
        // which way up the camera was, so then it has to find out, which takes
        // twice as long.
        let layout = if picture.turned && self.turns {
            "12"
        } else {
            "11"
        };
        let args = ["stdin", "stdout", "-l", &self.chosen, "--psm", layout];
        run(&self.command, &args, Some(&bytes), until)
    }
}

/// The command in the folders of `path`, leaving out any not given in full,
/// as those change with the folder the app was started in.
fn find(path: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join("tesseract"))
        .find(|file| {
            file.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

/// The language of the desktop and English, those of them that are there, or
/// else the first there is. Each one more takes about as long again.
fn choose(locale: &str, there: &[String]) -> Option<String> {
    let own = match locale.get(..2).unwrap_or_default() {
        "ar" => "ara",
        "bg" => "bul",
        "ca" => "cat",
        "cs" => "ces",
        "da" => "dan",
        "de" => "deu",
        "el" => "ell",
        "es" => "spa",
        "fi" => "fin",
        "fr" => "fra",
        "he" => "heb",
        "hi" => "hin",
        "hr" => "hrv",
        "hu" => "hun",
        "id" => "ind",
        "it" => "ita",
        "ja" => "jpn",
        "ko" => "kor",
        "nb" | "nn" | "no" => "nor",
        "nl" => "nld",
        "pl" => "pol",
        "pt" => "por",
        "ro" => "ron",
        "ru" => "rus",
        "sk" => "slk",
        "sv" => "swe",
        "th" => "tha",
        "tr" => "tur",
        "uk" => "ukr",
        "vi" => "vie",
        "zh" if locale.starts_with("zh_TW") || locale.starts_with("zh_HK") => "chi_tra",
        "zh" => "chi_sim",
        _ => "eng",
    };
    let mut chosen = vec![own];
    if own != "eng" {
        chosen.push("eng");
    }
    chosen.retain(|l| there.iter().any(|t| t == l));
    if chosen.is_empty() {
        chosen.push(there.first()?);
    }
    Some(chosen.join("+"))
}

const SIGKILL: i32 = 9;
unsafe extern "C" {
    fn kill(process: i32, signal: i32) -> i32;
}

/// Runs the command, without a shell, last in line for the processor and
/// with an end to the memory and time it may take. Gives what it printed.
fn run(
    command: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    until: &Until,
) -> Result<String, Refused> {
    // At most this much is read of it, a little over what is kept.
    const MOST_OUTPUT: u64 = 4 * super::MOST_TEXT as u64;
    let mut child = Command::new(command);
    child
        .args(args)
        .current_dir("/")
        // A group of its own, so what it starts ends with it.
        .process_group(0)
        // One picture on one processor, which is also the quicker way.
        .env("OMP_THREAD_LIMIT", "1")
        .stdin(input.map_or_else(Stdio::null, |_| Stdio::piped()))
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Only plain system calls are made between the fork and the start.
    unsafe {
        child.pre_exec(|| {
            // A little more time than the app gives it, which tells late from
            // crashed.
            last_in_line();
            bounds(super::LONGEST + Duration::from_secs(5), 1536 << 20);
            Ok(())
        });
    }
    let mut child = child.spawn().map_err(|e| match e.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied => MISSING,
        _ => Refused::Engine("The tesseract command could not be started."),
    })?;
    let (into, output) = (child.stdin.take(), child.stdout.take());
    let (tx, rx) = channel();
    let ended = std::thread::scope(|scope| {
        if let (Some(mut into), Some(bytes)) = (into, input) {
            // Ends at the latest with the command, which may not take it all.
            scope.spawn(move || {
                let _ = into.write_all(bytes);
            });
        }
        scope.spawn(move || {
            let mut held = vec![];
            if let Some(output) = output {
                let _ = output.take(MOST_OUTPUT).read_to_end(&mut held);
            }
            let _ = tx.send(held);
        });
        let mut ended = loop {
            match rx.recv_timeout(Until::STEP) {
                Ok(held) => break Ok(held),
                Err(RecvTimeoutError::Disconnected) => break Err(FAILED),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if let Err(why) = until.check() {
                break Err(why);
            }
        };
        // Having closed its output it is about to end, and is given a moment
        // to. In any other case it is ended here, which ends the thread too.
        let soon = Instant::now() + Duration::from_secs(1);
        while ended.is_ok() && Instant::now() < soon {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return ended,
                // A picture it cannot read ends it in order, a crash does not.
                Ok(Some(status)) if status.code().is_none() => ended = Err(Refused::Crashed),
                Ok(None) => std::thread::sleep(Duration::from_millis(2)),
                _ => break,
            }
        }
        // SAFETY: a plain system call. The child is not waited for yet, so its
        // number is still its own.
        unsafe { kill(-(child.id() as i32), SIGKILL) };
        let _ = child.wait();
        ended.and(Err(FAILED))
    })?;
    Ok(String::from_utf8_lossy(&ended).into_owned())
}

fn last_in_line() {
    unsafe extern "C" {
        fn nice(by: i32) -> i32;
    }
    // SAFETY: a plain system call.
    unsafe { nice(19) };
}

/// Bounds what the process about to start takes, in time of the processor and
/// bytes of memory. The time ends it even where the app is no longer there to.
pub(crate) fn bounds(longest: Duration, memory: u64) {
    unsafe extern "C" {
        // The two numbers are the limit and the most it may be raised to.
        fn setrlimit(what: i32, limit: *const [std::ffi::c_ulong; 2]) -> i32;
    }
    #[cfg(target_os = "linux")]
    unsafe extern "C" {
        fn prctl(what: i32, ...) -> i32;
    }
    #[cfg(target_os = "linux")]
    const PR_SET_PDEATHSIG: i32 = 1;
    const RLIMIT_CPU: i32 = 0;
    const RLIMIT_CORE: i32 = 4;
    #[cfg(target_os = "linux")]
    const RLIMIT_AS: i32 = 9;
    #[cfg(not(target_os = "linux"))]
    let _ = memory;
    let seconds = longest.as_secs() as std::ffi::c_ulong;
    // SAFETY: plain system calls, with a limit that lives through the call.
    unsafe {
        // Ends with the thread that waits for it, and so with the app.
        #[cfg(target_os = "linux")]
        prctl(PR_SET_PDEATHSIG, SIGKILL as std::ffi::c_ulong);
        setrlimit(RLIMIT_CPU, &[seconds; 2]);
        setrlimit(RLIMIT_CORE, &[0; 2]);
        #[cfg(target_os = "linux")]
        setrlimit(RLIMIT_AS, &[memory as std::ffi::c_ulong; 2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_chosen_from_those_there() {
        let there = |l: &[&str]| l.iter().map(|&s| s.to_owned()).collect::<Vec<_>>();
        let choose = |locale, l| choose(locale, &there(l));
        assert_eq!(choose("de_DE.UTF-8", &["deu", "eng"]).unwrap(), "deu+eng");
        assert_eq!(choose("de_DE.UTF-8", &["eng", "fra"]).unwrap(), "eng");
        assert_eq!(choose("zh_TW", &["chi_sim", "chi_tra"]).unwrap(), "chi_tra");
        assert_eq!(choose("C", &["fra"]).unwrap(), "fra");
        assert_eq!(choose("\u{e9}\u{e9}", &["eng"]).unwrap(), "eng");
        assert_eq!(choose("", &[]), None);
    }

    /// A stand-in for the command, to see what it is given and that it ends.
    fn stand_in(name: &str, script: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("bit-ocr-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("tesseract");
        std::fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o755)).unwrap();
        file
    }

    // One test, as starting a script fails while another thread, starting its
    // own, still has it open for writing.
    #[test]
    fn the_command_is_found_and_always_ends() {
        let file = stand_in("find", "");
        let folder = file.parent().unwrap();
        let path = std::env::join_paths([Path::new("."), Path::new(""), folder]).unwrap();
        assert_eq!(find(&path), Some(file.clone()));
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o644)).unwrap();
        assert_eq!(find(&path), None);
        std::fs::remove_dir_all(folder).unwrap();

        // One that hangs, and has started another that holds its output.
        let file = stand_in("hang", "sleep 60 & echo word; sleep 60");
        let begun = Instant::now();
        let until = |ms| Until {
            end: Instant::now() + Duration::from_millis(ms),
            stop: &|| false,
        };
        assert_eq!(run(&file, &[], None, &until(300)), Err(Refused::Late));
        let stopped = Until {
            stop: &|| true,
            ..until(60_000)
        };
        assert_eq!(run(&file, &[], None, &stopped), Err(Refused::Stopped));
        assert!(begun.elapsed() < Duration::from_secs(10));
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();

        // One that never stops printing, and one that fails.
        for (script, why) in [
            ("exec yes word", Refused::Crashed),
            ("echo word; exit 1", FAILED),
        ] {
            let file = stand_in("flood", script);
            assert_eq!(run(&file, &[], None, &until(20_000)), Err(why));
            std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
        }

        // The app is the first to give it up, or late would look like a crash.
        let file = stand_in("limit", "ulimit -t");
        let seconds = run(&file, &[], None, &until(20_000)).unwrap();
        let seconds: u64 = seconds.trim().parse().unwrap();
        assert!(seconds > super::super::LONGEST.as_secs());
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();

        // One that leaves most of the picture where it is, and one that
        // crashes, which is not taken for a picture it cannot read.
        let picture = vec![0; 4 << 20];
        let file = stand_in("some", "echo word");
        let read = run(&file, &[], Some(&picture), &until(20_000));
        assert_eq!(read, Ok("word\n".into()));
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
        let file = stand_in("crash", "kill -SEGV $$");
        let read = run(&file, &[], Some(&picture), &until(20_000));
        assert_eq!(read, Err(Refused::Crashed));
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }
}
