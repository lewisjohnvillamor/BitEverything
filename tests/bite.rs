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
    for args in [&["atlas", "readme"][..], &["atlas readme", "ext:md"]] {
        let (out, err, code) = run(args);
        assert_eq!((&*out, code), (&*line, Some(1)));
        assert!(err.contains("close matches"), "{err}");
    }
    // Nothing of that where something matches, as this path does.
    for text in ["readme", "Atlas Plans/readme", readme.to_str().unwrap()] {
        let (out, err, code) = run(&[text]);
        assert_eq!((&*out, code), (&*line, Some(0)), "{text}");
        assert!(!err.contains("close"), "{err}");
    }
    // A count is of matches.
    let (out, err, code) = run(&["-n", "0", "atlas readme"]);
    assert_eq!((&*out, code), ("0\n", Some(1)));
    assert!(!err.contains("close"), "{err}");
    let json = |text| serde_json::from_str::<serde_json::Value>(&run(&["--json", text]).0).unwrap();
    assert_eq!(json("atlas readme")["close"], true);
    assert!(json("readme").get("close").is_none());
    let (out, _, code) = run(&["atlas budget"]);
    assert_eq!((&*out, code), ("", Some(1)));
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
