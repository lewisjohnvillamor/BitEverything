//! The command line, with settings and folders of its own. Only Linux takes
//! all of its folders from the environment.
#![cfg(target_os = "linux")]
use std::{fs, path::Path, process::Command};

fn command(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_bite"));
    command
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_RUNTIME_DIR", home.join("run"));
    command
}

fn bite(home: &Path, word: &str) -> String {
    let out = command(home).arg(word).output().unwrap();
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn no_index_is_saved_where_none_is_to_be_kept() {
    let home = std::env::temp_dir().join(format!("bit-bite-{}", std::process::id()));
    let (config, files) = (home.join("config/biteverything"), home.join("files"));
    let index = home.join("cache/biteverything/index.bin");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&files).unwrap();
    fs::write(files.join("report.txt"), b"1").unwrap();
    let settings = serde_json::json!({"roots": [files], "hidden": false, "excluded": []});
    fs::write(config.join("settings.json"), settings.to_string()).unwrap();
    for keep in [false, true] {
        let preferences = serde_json::json!({ "keep_index": keep });
        fs::write(config.join("preferences.json"), preferences.to_string()).unwrap();
        assert!(bite(&home, "report").contains("report.txt"));
        assert_eq!(index.exists(), keep);
    }
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn close_matches_are_listed_and_said_to_be() {
    let home = std::env::temp_dir().join(format!("bit-bite-close-{}", std::process::id()));
    let (config, files) = (home.join("config/biteverything"), home.join("files"));
    let atlas = files.join("Atlas Plans");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&atlas).unwrap();
    fs::write(atlas.join("README.md"), b"1").unwrap();
    let settings = serde_json::json!({"roots": [files], "hidden": false, "excluded": []});
    fs::write(config.join("settings.json"), settings.to_string()).unwrap();
    let run = |args: &[&str]| {
        let out = command(&home).args(args).output().unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (text(out.stdout), text(out.stderr), out.status.code())
    };
    let readme = atlas.join("README.md");
    let line = format!("{}\n", readme.display());
    // A script gets nothing to take for a match, in any form.
    for args in [
        &["atlas", "readme"][..],
        &["atlas readme", "ext:md"],
        &["-l", "atlas readme"],
    ] {
        let (out, err, code) = run(args);
        assert_eq!((&*out, code), ("", Some(1)));
        assert!(err.contains("close matches"), "{err}");
    }
    // What reads JSON gets the object it gets when nothing is close either.
    let nothing = run(&["--json", "atlas budget"]);
    assert!(nothing.2 == Some(1) && !nothing.1.contains("close"));
    let (out, err, code) = run(&["--json", "atlas readme"]);
    assert_eq!((&out, code), (&nothing.0, Some(1)));
    assert!(err.contains("close matches"), "{err}");
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(json["total"], 0);
    assert_eq!(json["hits"], serde_json::json!([]));
    assert!(json.get("close").is_none() && json["roots"][0].is_string());
    // A person sees them.
    let (shown, code) = on_terminal(&home, &["atlas", "readme"]);
    assert!(shown.contains("These are close matches"), "{shown}");
    assert!(shown.contains(line.trim()) && code == Some(1), "{shown}");
    let (shown, code) = on_terminal(&home, &["--json", "atlas readme"]);
    assert!(
        shown.contains("\"total\":0,\"hits\":[]") && code == Some(1),
        "{shown}"
    );
    // Nothing of that where something matches, as this path does.
    for text in ["readme", "Atlas Plans/readme", readme.to_str().unwrap()] {
        let (out, err, code) = run(&[text]);
        assert_eq!((&*out, code), (&*line, Some(0)), "{text}");
        assert!(!err.contains("close"), "{err}");
    }
    // Nor is a script given what was meant where there is a typing mistake.
    let (shown, code) = on_terminal(&home, &["raedme ext:md"]);
    assert!(
        shown.contains("nothing matched. These match “readme ext:md” instead."),
        "{shown}"
    );
    assert!(shown.contains(line.trim()) && code == Some(1), "{shown}");
    let (out, err, code) = run(&["raedme"]);
    assert_eq!((&*out, code), ("", Some(1)));
    assert!(err.contains("only a terminal shows"), "{err}");
    assert_eq!(run(&["--json", "raedme"]).0, nothing.0);
    // A count is of matches.
    let (out, err, code) = run(&["-n", "0", "atlas readme"]);
    assert_eq!((&*out, code), ("0\n", Some(1)));
    assert!(!err.contains("close"), "{err}");
    let json: serde_json::Value = serde_json::from_str(&run(&["--json", "readme"]).0).unwrap();
    assert!(json["total"] == 1 && json.get("close").is_none());
    let (out, err, code) = run(&["atlas budget"]);
    assert_eq!((&*out, code), ("", Some(1)));
    assert!(!err.contains("close"), "{err}");
    fs::remove_dir_all(&home).unwrap();
}

/// What a terminal shows of both outputs, and the exit code.
fn on_terminal(home: &Path, args: &[&str]) -> (String, Option<i32>) {
    use std::{
        ffi::{CStr, c_char, c_int},
        fs::File,
        io::Read,
        os::fd::{AsRawFd, FromRawFd},
    };
    unsafe extern "C" {
        fn posix_openpt(flags: c_int) -> c_int;
        fn grantpt(fd: c_int) -> c_int;
        fn unlockpt(fd: c_int) -> c_int;
        fn ptsname(fd: c_int) -> *const c_char;
    }
    // Read and write, and no terminal of this process's own.
    let fd = unsafe { posix_openpt(0o2 | 0o400) };
    assert!(fd >= 0);
    let mut screen = unsafe { File::from_raw_fd(fd) };
    let name = unsafe {
        assert!(grantpt(screen.as_raw_fd()) == 0 && unlockpt(screen.as_raw_fd()) == 0);
        CStr::from_ptr(ptsname(screen.as_raw_fd()))
            .to_str()
            .unwrap()
    };
    let end = File::options().read(true).write(true).open(name).unwrap();
    let mut command = command(home);
    command.args(args).stdout(end.try_clone().unwrap());
    let mut child = command.stderr(end).spawn().unwrap();
    // This holds the other end open.
    drop(command);
    // It ends with an error once nobody has the other end.
    let mut shown = vec![];
    let _ = screen.read_to_end(&mut shown);
    (
        String::from_utf8(shown).unwrap(),
        child.wait().unwrap().code(),
    )
}

#[test]
fn options_and_dates_mean_what_they_say() {
    let home = std::env::temp_dir().join(format!("bit-bite-options-{}", std::process::id()));
    let (config, files) = (home.join("config/biteverything"), home.join("files"));
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(files.join("inner")).unwrap();
    for name in ["note 1.txt", "note 2.txt", "inner/note 3.txt"] {
        fs::write(files.join(name), b"1").unwrap();
    }
    // 2025-12-25 04:00 in UTC, and the evening before in Los Angeles.
    let evening = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_766_635_200);
    let file = fs::File::create(files.join("evening.dat")).unwrap();
    file.set_modified(evening).unwrap();
    let settings = serde_json::json!({"roots": [files], "hidden": false, "excluded": []});
    fs::write(config.join("settings.json"), settings.to_string()).unwrap();
    let run = |args: &[&str]| {
        let mut command = command(&home);
        let command = command.args(args).env("TZ", "PST8PDT,M3.2.0,M11.1.0");
        let out = command.output().unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (text(out.stdout), text(out.stderr), out.status.code())
    };
    let (out, _, code) = run(&["-l", "date:2025-12-24", "evening"]);
    assert!(out.contains("  2025-12-24  ") && code == Some(0), "{out}");
    assert_eq!(run(&["--limit=2", "note"]).0.lines().count(), 2);
    assert_eq!(run(&["--limit", "0", "--kind=document", "note"]).0, "3\n");
    let inner = format!("--folder={}", files.join("inner").display());
    assert_eq!(run(&[&inner, "note"]).0.lines().count(), 1);
    let version = format!("bite {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(run(&["--version"]).0, version);
    for (option, why) in [
        ("--limt=5", "unknown option --limt"),
        ("--colour", "unknown option --colour"),
        ("--json=yes", "takes no value"),
        ("--limit=", "number"),
        ("--=note", "unknown option"),
    ] {
        let (out, err, code) = run(&[option, "note"]);
        assert_eq!((&*out, code), ("", Some(2)), "{option}");
        assert!(err.contains(why), "{err}");
    }
    // Leaving out a word, and a word that looks like an option.
    assert_eq!(run(&["note", "-inner", "-2"]).0.lines().count(), 2);
    assert_ne!(run(&["--", "--limt"]).2, Some(2));
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn locations_that_cannot_be_read_are_not_replaced_by_others() {
    let home = std::env::temp_dir().join(format!("bit-bite-damaged-{}", std::process::id()));
    let config = home.join("config/biteverything");
    fs::create_dir_all(&config).unwrap();
    fs::write(home.join("report.txt"), b"1").unwrap();
    fs::write(config.join("settings.json"), [0; 80]).unwrap();
    let out = command(&home).arg("report").output().unwrap();
    assert!(out.stdout.is_empty() && out.status.code() == Some(2));
    assert!(!home.join("cache/biteverything/index.bin").exists());
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn what_the_running_app_leaves_out_is_told() {
    use biteverything::share::{Hit, Reply};
    use std::io::{BufRead, BufReader, Write};
    let home = std::env::temp_dir().join(format!("bit-bite-app-{}", std::process::id()));
    let cache = home.join("cache/biteverything");
    fs::create_dir_all(&cache).unwrap();
    let app = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = app.local_addr().unwrap().port();
    let endpoint = serde_json::json!({"port": port, "token": "x", "pid": std::process::id()});
    fs::write(cache.join("share.json"), endpoint.to_string()).unwrap();
    let hit = Hit {
        path: "/a/note.txt".into(),
        folder: false,
        size: 1,
        modified: 0,
    };
    let part = Reply {
        total: 3,
        hits: vec![hit; 2],
        ..Reply::default()
    };
    let late = Reply {
        error: Some("the search took too long".into()),
        ..Reply::default()
    };
    let replies = [part.clone(), part, late];
    let answers = std::thread::spawn(move || {
        for reply in replies {
            let mut asker = app.accept().unwrap().0;
            let mut line = String::new();
            BufReader::new(&asker).read_line(&mut line).unwrap();
            writeln!(asker, "{}", serde_json::to_string(&reply).unwrap()).unwrap();
        }
    });
    let run = |args: &[&str]| {
        let out = command(&home).args(args).output().unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (text(out.stdout), text(out.stderr), out.status.code())
    };
    let (out, err, code) = run(&["-n", "20000", "note"]);
    assert_eq!((out.lines().count(), code), (2, Some(0)));
    assert!(err.contains("only 2 of 3"), "{err}");
    // No more were asked for.
    assert!(!run(&["-n", "2", "note"]).1.contains("only"));
    let (out, err, code) = run(&["content:note"]);
    assert_eq!((&*out, code), ("", Some(2)));
    assert!(err.contains("too long"), "{err}");
    answers.join().unwrap();
    fs::remove_dir_all(&home).unwrap();
}
