//! The command line, with settings and folders of its own. Only Linux takes
//! all of its folders from the environment.
#![cfg(target_os = "linux")]
use std::{fs, path::Path, process::Command};

fn bite(home: &Path, word: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_bite"))
        .arg(word)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .output()
        .unwrap();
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
