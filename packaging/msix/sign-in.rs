//! What Windows starts at sign-in in the Microsoft Store package, when the
//! person has turned that on. A startup task cannot pass arguments on Windows
//! 10, so this passes the one that keeps the app in the tray, and ends.
//! msix.ps1 builds it; nothing outside the package has it.
#![windows_subsystem = "windows"]

fn main() {
    let app = std::env::current_exe().map(|own| own.with_file_name("BitEverything.exe"));
    let started = app.and_then(|app| std::process::Command::new(app).arg("--tray").spawn());
    if started.is_err() {
        std::process::exit(1);
    }
}
