//! Which programs have a file open, to say so when Windows refuses to rename
//! it, move it or write over it. Asked of the Restart Manager, which installers
//! use for the same, and only after such a refusal.
#[cfg(windows)]
use std::path::Path;

/// Who has a file open, in words that can be shown.
#[derive(Debug, Default, PartialEq)]
struct Holders {
    /// What a person can close, if need be as whoever started it.
    programs: Vec<String>,
    /// Services and other parts of Windows, which nobody can.
    services: Vec<String>,
    /// Some that have no name to give.
    unnamed: bool,
    /// This program.
    own: bool,
}

/// Why the file at `path` cannot be changed, given that it is in use. None
/// where nothing is known of who uses it, which goes for every folder. May
/// take a few seconds, so not for the window's own thread.
#[cfg(windows)]
pub fn of(path: &Path) -> Option<String> {
    said(&ask(path)?)
}

/// The same where Windows only said that access was denied. It says so of a
/// file that is open and of one this user may not change, so both are named.
#[cfg(windows)]
pub fn or_denied(path: &Path) -> Option<String> {
    said_or_denied(&ask(path)?)
}

#[cfg(windows)]
fn ask(path: &Path) -> Option<Holders> {
    // Windows would look at the file beside it.
    if !crate::rename::reachable(path) || !path.is_file() {
        return None;
    }
    let (tell, told) = std::sync::mpsc::channel();
    let path = path.to_owned();
    // It ends by itself, and what it started with it, also if that is late.
    std::thread::spawn(move || tell.send(system::ask(&path)));
    let wait = std::time::Duration::from_secs(2);
    told.recv_timeout(wait).ok()?
}

fn list(all: &[String], more: bool) -> String {
    match all {
        [one] if !more => one.clone(),
        [one] => format!("{one} and others"),
        [one, two] if !more => format!("{one} and {two}"),
        [one, two, ..] => format!("{one}, {two} and others"),
        [] => String::new(),
    }
}

// The programs a person can close, if there are any.
fn open_in(who: &Holders) -> Option<String> {
    let more = who.programs.len() > 2 || !who.services.is_empty() || who.unnamed;
    (!who.programs.is_empty()).then(|| format!("It is open in {}.", list(&who.programs, more)))
}

fn said_or_denied(who: &Holders) -> Option<String> {
    let open = open_in(who)?;
    Some(format!(
        "{open} If closing it there does not help, you may not have permission to write there."
    ))
}

fn said(who: &Holders) -> Option<String> {
    if let Some(open) = open_in(who) {
        return Some(format!("{open} Close it there and try again."));
    }
    let services = &who.services[..];
    if who.unnamed {
        return None;
    }
    if !services.is_empty() {
        let names = list(services, services.len() > 2);
        let are = if services.len() > 1 { "are" } else { "is" };
        return Some(format!(
            "{names} {are} using it in the background. Try again in a moment."
        ));
    }
    who.own
        .then(|| "BitEverything is still using it. Try again in a moment.".into())
}

/// A name another program gives itself, on one line of moderate length and
/// without the signs that turn the text around them.
fn plain(name: &str) -> String {
    const MOST: usize = 60;
    let unseen = |c: char| {
        matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
    };
    let name: String = (name.chars().filter(|&c| !unseen(c)))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    match name.char_indices().nth(MOST) {
        Some((end, _)) => format!("{}…", name[..end].trim_end()),
        None => name,
    }
}

impl Holders {
    fn add(&mut self, name: &str, service: bool) {
        let name = plain(name);
        let all = match service {
            true => &mut self.services,
            false => &mut self.programs,
        };
        if name.is_empty() {
            self.unnamed = true;
        } else if !all.contains(&name) {
            all.push(name);
        }
    }
}

#[cfg(windows)]
mod system {
    use super::Holders;
    use std::{
        os::windows::{
            ffi::{OsStrExt, OsStringExt},
            io::{AsRawHandle, FromRawHandle, OwnedHandle},
        },
        path::{Path, PathBuf},
        ptr::null,
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS},
        System::{RestartManager::*, Threading::*},
    };

    struct Session(u32);
    impl Drop for Session {
        fn drop(&mut self) {
            unsafe { RmEndSession(self.0) };
        }
    }

    pub fn ask(path: &Path) -> Option<Holders> {
        let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let (mut session, mut key) = (0, [0_u16; CCH_RM_SESSION_KEY as usize + 1]);
        // The key has the room the call asks for.
        if unsafe { RmStartSession(&mut session, 0, key.as_mut_ptr()) } != ERROR_SUCCESS {
            return None;
        }
        let session = Session(session);
        // One path that ends in NUL, no programs and no services.
        let files = [name.as_ptr()];
        let ok = unsafe {
            RmRegisterResources(session.0, 1, files.as_ptr(), 0, null(), 0, null()) == ERROR_SUCCESS
        };
        let mut all = vec![RM_PROCESS_INFO::default(); 8];
        // More may open it between two calls, but not for ever.
        for _ in 0..if ok { 4 } else { 0 } {
            let (mut there, mut got, mut why) = (0, all.len() as u32, 0);
            // `got` says how many there is room for, and then how many there are.
            let status =
                unsafe { RmGetList(session.0, &mut there, &mut got, all.as_mut_ptr(), &mut why) };
            match status {
                ERROR_SUCCESS => {
                    all.truncate(got as usize);
                    return Some(sorted(&all));
                }
                ERROR_MORE_DATA => all.resize(there as usize + 4, RM_PROCESS_INFO::default()),
                _ => break,
            }
        }
        None
    }

    fn sorted(all: &[RM_PROCESS_INFO]) -> Holders {
        let mut who = Holders::default();
        for one in all {
            let process = one.Process.dwProcessId;
            if process == std::process::id() {
                who.own = true;
                continue;
            }
            let end = one.strAppName.iter().position(|&c| c == 0);
            let name = &one.strAppName[..end.unwrap_or(one.strAppName.len())];
            let name = String::from_utf16_lossy(name);
            let name = match name.trim() {
                "" => program(process).unwrap_or_default(),
                _ => name,
            };
            // What this user may not end is called critical, be it part of
            // Windows or only a program that runs as an administrator. No
            // program a person started is in session 0.
            let kind = one.ApplicationType;
            let service = kind == RmService || kind == RmCritical && one.TSSessionId == 0;
            who.add(&name, service);
        }
        who
    }

    /// The name of a program's file, without its ending.
    fn program(process: u32) -> Option<String> {
        let mut path = [0_u16; 1024];
        let mut len = path.len() as u32;
        // The handle is ours alone, and the buffer is as long as stated.
        let ok = unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
            if process.is_null() {
                return None;
            }
            let process = OwnedHandle::from_raw_handle(process.cast());
            let process = process.as_raw_handle().cast();
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut len)
        };
        let path = PathBuf::from(std::ffi::OsString::from_wide(path.get(..len as usize)?));
        (ok != 0).then(|| Some(path.file_stem()?.to_string_lossy().into_owned()))?
    }

    #[test]
    fn a_program_run_as_administrator_is_no_service() {
        let one = |name: &str, kind, session| {
            let mut one = RM_PROCESS_INFO {
                ApplicationType: kind,
                TSSessionId: session,
                ..Default::default()
            };
            for (to, c) in one.strAppName.iter_mut().zip(name.encode_utf16()) {
                *to = c;
            }
            one
        };
        let who = sorted(&[
            one("Notepad++", RmCritical, 1),
            one("Local Security Authority Process", RmCritical, 0),
            one("Windows Search", RmService, 0),
        ]);
        assert_eq!(who.programs, ["Notepad++"]);
        let services = ["Local Security Authority Process", "Windows Search"];
        assert_eq!(who.services, services);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn who(programs: &[&str], services: &[&str]) -> Holders {
        let mut who = Holders::default();
        programs.iter().for_each(|name| who.add(name, false));
        services.iter().for_each(|name| who.add(name, true));
        who
    }
    fn says(who: &Holders) -> String {
        said(who).unwrap_or_default()
    }

    #[test]
    fn at_most_two_programs_are_named() {
        let excel = "Microsoft Excel";
        assert_eq!(
            says(&who(&[excel], &[])),
            "It is open in Microsoft Excel. Close it there and try again."
        );
        assert_eq!(
            says(&who(&[excel, "Word"], &[])),
            "It is open in Microsoft Excel and Word. Close it there and try again."
        );
        // One program can be several processes.
        assert_eq!(says(&who(&[excel, excel], &[])), says(&who(&[excel], &[])));
        let many = "It is open in Microsoft Excel, Word and others. Close it there and try again.";
        assert_eq!(says(&who(&[excel, "Word", "Paint"], &[])), many);
        let mixed = "It is open in Microsoft Excel and others. Close it there and try again.";
        assert_eq!(says(&who(&[excel], &["Backup"])), mixed);
        assert_eq!(says(&who(&[excel, ""], &[])), mixed);
    }

    #[test]
    fn nobody_is_told_to_close_a_service() {
        assert_eq!(
            says(&who(&[], &["Windows Search"])),
            "Windows Search is using it in the background. Try again in a moment."
        );
        assert_eq!(
            says(&who(&[], &["Windows Search", "Backup"])),
            "Windows Search and Backup are using it in the background. Try again in a moment."
        );
        assert_eq!(
            says(&who(&[], &["a", "b", "c"])),
            "a, b and others are using it in the background. Try again in a moment."
        );
    }

    #[test]
    fn nothing_is_said_of_who_is_not_known() {
        assert_eq!(said(&Holders::default()), None);
        assert_eq!(said(&who(&["\u{202e}\n"], &[])), None);
        assert_eq!(said(&who(&[""], &["Backup"])), None);
        // Not that another program has it when this one does.
        let own = Holders {
            own: true,
            ..Holders::default()
        };
        assert_eq!(
            says(&own),
            "BitEverything is still using it. Try again in a moment."
        );
        let both = Holders {
            own: true,
            ..who(&["Word"], &[])
        };
        assert_eq!(says(&both), says(&who(&["Word"], &[])));
    }

    #[test]
    fn a_program_is_not_blamed_for_a_lack_of_permission() {
        let word = "It is open in Word. If closing it there does not help, you may not have \
            permission to write there.";
        assert_eq!(said_or_denied(&who(&["Word"], &[])).unwrap(), word);
        // Nothing here would help to close these.
        let own = Holders {
            own: true,
            ..who(&[], &["Backup"])
        };
        assert_eq!(said_or_denied(&own), None);
    }

    #[test]
    fn a_name_cannot_turn_or_break_the_text_around_it() {
        assert_eq!(plain("\u{202e}lecxE\u{202c} \u{2066}x\u{2069}"), "lecxE x");
        assert_eq!(plain("  a\r\nb\t\0c "), "a b c");
        assert_eq!(plain("Büro für Köln"), "Büro für Köln");
        let long = plain(&"é".repeat(300));
        assert_eq!(long.chars().count(), 61);
        assert!(long.ends_with('…'));
    }

    /// Another program that has a file open, and lets others read it but no
    /// more, as Excel does. It ends when this is dropped.
    #[cfg(windows)]
    pub struct Held(std::process::Child);

    #[cfg(windows)]
    impl Held {
        pub fn new(file: &Path) -> Self {
            use std::{
                io::{BufRead, BufReader},
                process::{Command, Stdio},
            };
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "holders::tests::holds_a_file_for_another_test"])
                .arg("--nocapture")
                .env("BIT_HOLD", file)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let lines = BufReader::new(child.stdout.as_mut().unwrap()).lines();
            let held = lines
                .map_while(Result::ok)
                .any(|line| line.contains("HELD"));
            let held = held.then_some(Self(child));
            held.expect("another program opens the file")
        }
    }

    #[cfg(windows)]
    impl Drop for Held {
        fn drop(&mut self) {
            // It waits for the end of what it is told.
            drop(self.0.stdin.take());
            let _ = self.0.wait();
        }
    }

    // Does nothing unless started by the one above.
    #[cfg(windows)]
    #[test]
    fn holds_a_file_for_another_test() {
        use std::os::windows::fs::OpenOptionsExt;
        let Some(file) = std::env::var_os("BIT_HOLD") else {
            return;
        };
        let open = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(file);
        println!("\nHELD");
        let _ = std::io::stdin().read_line(&mut String::new());
        drop(open.unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn the_program_that_has_a_file_open_is_named() {
        let file = std::env::temp_dir().join(format!("bit-holders-{}.txt", std::process::id()));
        std::fs::write(&file, "one").unwrap();
        assert_eq!(of(&file), None, "nobody has it open");
        // A folder is not something Windows can tell of.
        assert_eq!(of(&std::env::temp_dir()), None);
        let held = Held::new(&file);
        let said = of(&file).unwrap_or_default();
        println!("A file in use: {said}");
        // The test itself is what holds it, under the name of its file.
        let this = std::env::current_exe().unwrap();
        let this = this.file_stem().unwrap().to_string_lossy().to_lowercase();
        let name = said.strip_prefix("It is open in ").unwrap_or_default();
        let name = name.strip_suffix(". Close it there and try again.");
        let name = name.unwrap_or_default().to_lowercase();
        let short = name.trim_end_matches('…').trim_end_matches(".exe");
        assert!(
            !short.is_empty() && this.starts_with(short),
            "held by {this}, said: {said:?}"
        );
        drop(held);
        // This program has it open itself.
        let own = std::fs::File::open(&file).unwrap();
        let said = of(&file).unwrap_or_default();
        assert!(said.starts_with("BitEverything is"), "{said:?}");
        drop(own);
        std::fs::remove_file(&file).unwrap();
    }
}
