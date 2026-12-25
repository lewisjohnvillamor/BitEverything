//! Files with the same contents, on a real disk, and what may go of them.
use biteverything::{
    index::{Directory, Snapshot},
    twins::{self, Ask, Group, Left, Progress, Twin},
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn temp(name: &str) -> Temp {
    let folder = std::env::temp_dir().join(format!("bit-twins-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir(&folder).unwrap();
    Temp(folder)
}

// A file written `days` ago.
fn put(path: &Path, holds: &[u8], days: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, holds).unwrap();
    let then = SystemTime::now() - Duration::from_secs(days * 86_400);
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(then).unwrap();
}

fn list(at: &Path, into: &mut Vec<Directory>) {
    let mut dir = Directory::new(Arc::from(at));
    let mut inner = vec![];
    for e in fs::read_dir(at).unwrap().flatten() {
        let folder = e.file_type().unwrap().is_dir();
        let size = if folder {
            0
        } else {
            e.metadata().unwrap().len()
        };
        dir.push(e.file_name().to_str().unwrap(), folder, size, 1);
        if folder {
            inner.push(e.path());
        }
    }
    into.push(dir);
    inner.iter().for_each(|p| list(p, into));
}

fn find(at: &[&Path], ask: Ask) -> (Vec<Group>, Left) {
    let mut dirs = vec![];
    at.iter().for_each(|p| list(p, &mut dirs));
    let (index, mut groups) = (Snapshot::from_dirs(dirs), vec![]);
    let each = &mut |g| groups.push(g);
    // Where Windows keeps such files is a place of programs.
    let ask = Ask {
        programs: true,
        ..ask
    };
    let left = twins::find(&index, &ask, &Progress::default(), &|| false, each);
    (groups, left)
}

fn names(group: &Group) -> Vec<String> {
    let name = |t: &Twin| t.path.file_name().unwrap().to_str().unwrap().to_owned();
    group.files.iter().map(name).collect()
}

#[test]
fn the_groups_that_give_back_most_come_first_and_the_oldest_file_of_each() {
    let tmp = temp("order");
    let at = |name: &str| tmp.0.join(name);
    for (name, days) in [("small new", 1), ("small old", 9), ("in/small mid", 5)] {
        put(&at(name), &[1; 3_000], days);
    }
    for (name, days) in [("z same day", 3), ("a same day", 3)] {
        put(&at(name), &[2; 90_000], days);
    }
    put(&at("size alone"), &[3; 90_000], 3);
    for name in ["empty", "empty too"] {
        put(&at(name), &[], 1);
    }
    // Two of a day are told apart by their paths, as their times may differ
    // by less than a second.
    let day = SystemTime::now() - Duration::from_secs(300_000);
    for name in ["z same day", "a same day"] {
        let file = fs::File::options().write(true).open(at(name)).unwrap();
        file.set_modified(day).unwrap();
    }
    let (groups, left) = find(&[&tmp.0], Ask::default());
    let found: Vec<_> = groups.iter().map(|g| (names(g), g.regain())).collect();
    let text = |all: &[&str]| all.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    assert_eq!(
        found,
        [
            (text(&["a same day", "z same day"]), 90_000),
            (text(&["small old", "small mid", "small new"]), 6_000),
        ]
    );
    assert_eq!(left, Left::default());

    let least = Ask {
        least: 90_000,
        ..Ask::default()
    };
    assert_eq!(find(&[&tmp.0], least).0.len(), 1);
    let inner = Ask {
        scope: Some(at("in")),
        ..Ask::default()
    };
    assert!(find(&[&tmp.0], inner).0.is_empty());
}

#[test]
fn another_name_of_a_file_is_no_copy_of_it() {
    let tmp = temp("names");
    let at = |name: &str| tmp.0.join(name);
    put(&at("a"), &[1; 50_000], 2);
    fs::hard_link(at("a"), at("b")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(at("a"), at("c")).unwrap();
    let (groups, left) = find(&[&tmp.0], Ask::default());
    assert!(groups.is_empty() && left.paths == 1, "{groups:?} {left:?}");
    // With a real copy only that one gives back space.
    put(&at("d"), &[1; 50_000], 1);
    let (groups, _) = find(&[&tmp.0], Ask::default());
    assert_eq!((groups[0].files.len(), groups[0].regain()), (2, 50_000));
    assert!(groups[0].files[0].linked() && !groups[0].files[1].linked());
}

fn pair(tmp: &Temp) -> (Twin, Twin) {
    for (name, days) in [("a", 2), ("b", 1)] {
        put(&tmp.0.join(name), &[1; 200_000], days);
    }
    let (mut groups, _) = find(&[&tmp.0], Ask::default());
    let b = groups[0].files.pop().unwrap();
    (groups[0].files.pop().unwrap(), b)
}

fn refused(file: &Twin, stays: &Twin, part: &str) {
    let said = twins::spare(file, std::slice::from_ref(stays)).unwrap_err();
    assert!(said.contains(part), "{said}");
}

#[test]
fn a_file_goes_only_while_its_copy_is_as_it_was() {
    let tmp = temp("spare");
    let (a, b) = pair(&tmp);
    let ok = |a: &Twin, b: &Twin| twins::spare(a, std::slice::from_ref(b)).map(|s| s.path.clone());
    assert_eq!(ok(&a, &b).unwrap(), b.path);
    assert!(twins::spare(&a, &[]).is_err());
    refused(&a, &a, "same file");

    // Another time alone does no harm. Other contents do, though the size and
    // the time programs may set are what they were.
    let time = fs::metadata(&b.path).unwrap().modified().unwrap();
    let date = |path: &Path, time| {
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(time).unwrap();
    };
    date(&b.path, SystemTime::now());
    assert!(ok(&a, &b).is_ok() && ok(&b, &a).is_ok());
    let mut other = vec![1; 200_000];
    other[170_000] = 2;
    fs::write(&b.path, &other).unwrap();
    date(&b.path, time);
    refused(&a, &b, "no longer the same");
    refused(&b, &a, "no longer the same");
    fs::write(&b.path, [1; 199_999]).unwrap();
    refused(&a, &b, "no longer the same");

    // Gone, or something else in its place.
    fs::remove_file(&b.path).unwrap();
    refused(&a, &b, "gone");
    refused(&b, &a, "moved or been deleted");
    fs::create_dir(&b.path).unwrap();
    refused(&a, &b, "gone");
    fs::remove_dir(&b.path).unwrap();
    fs::hard_link(&a.path, &b.path).unwrap();
    refused(&a, &b, "same file");
    refused(&b, &a, "same file");
    #[cfg(unix)]
    {
        fs::remove_file(&b.path).unwrap();
        std::os::unix::fs::symlink(&a.path, &b.path).unwrap();
        refused(&a, &b, "gone");
        refused(&b, &a, "moved or been deleted");
    }
}

#[test]
fn the_folder_of_a_copy_may_lead_elsewhere_by_now() {
    let tmp = temp("folder");
    for (name, days) in [("one/x", 2), ("two/x", 1)] {
        put(&tmp.0.join(name), &[1; 200_000], days);
    }
    let (groups, _) = find(&[&tmp.0], Ask::default());
    let [a, b] = &groups[0].files[..] else {
        panic!("{groups:?}")
    };
    // The folder of the second is a link to that of the first now, and all
    // paths still work.
    fs::rename(tmp.0.join("two"), tmp.0.join("three")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(tmp.0.join("one"), tmp.0.join("two")).unwrap();
        assert_eq!(fs::read(&b.path).unwrap().len(), 200_000);
        refused(a, b, "same file");
        refused(b, a, "same file");
    }
    #[cfg(not(unix))]
    refused(a, b, "gone");
}

/// Everything at once: many threads that each want to move any copy away,
/// with all others named as staying, some of them other names of one file.
#[test]
fn the_last_copy_stays_whoever_wants_it_gone() {
    let tmp = temp("last");
    let bin = temp("last-bin");
    let moved = AtomicUsize::new(0);
    for round in 0..40 {
        let folder = tmp.0.join(round.to_string());
        for n in 0..5 {
            put(&folder.join(n.to_string()), &[9; 20_000], n);
        }
        let (groups, _) = find(&[&folder], Ask::default());
        let files = &groups[0].files;
        assert_eq!(files.len(), 5);
        // Two of them become names of one file behind the back of the list.
        fs::remove_file(folder.join("1")).unwrap();
        fs::hard_link(folder.join("0"), folder.join("1")).unwrap();
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for thread in 0..8 {
                let (folder, bin, moved, start) = (&folder, &bin, &moved, &start);
                scope.spawn(move || {
                    start.wait();
                    for step in 0..10 {
                        let at = (thread * 3 + step) % files.len();
                        let mut stays = files.clone();
                        let file = stays.remove(at);
                        let Ok(kept) = twins::spare(&file, &stays) else {
                            continue;
                        };
                        let name = format!("{round}-{thread}-{step}");
                        fs::rename(&file.path, bin.0.join(name)).unwrap();
                        assert!(kept.there());
                        moved.fetch_add(1, Ordering::Relaxed);
                        let left = fs::read_dir(folder).unwrap().count();
                        assert!(left > 0, "nothing is left");
                    }
                });
            }
        });
        // One file is left, though it may have two names.
        let left = fs::read_dir(&folder).unwrap().flatten();
        let left: Vec<_> = left.map(|e| fs::read(e.path()).unwrap()).collect();
        assert!(matches!(left.len(), 1 | 2), "{}", left.len());
        assert!(left.iter().all(|l| *l == [9; 20_000]));
    }
    assert!(moved.load(Ordering::Relaxed) >= 40 * 3);
}

/// A folder reached by two paths, as when a location holds a mount of another.
/// Mounts are made where only this test sees them.
#[cfg(target_os = "linux")]
mod mounted {
    use super::*;
    use std::process::Command;

    const APART: &[&str] = &["--mount", "--map-root-user"];

    fn apart(test: &str, scene: fn()) {
        if std::env::var_os("BIT_MOUNTS").is_some() {
            return scene();
        }
        let able = Command::new("unshare").args(APART).arg("true").output();
        if !able.is_ok_and(|o| o.status.success()) {
            println!("skipped: nothing can be mounted here");
            return;
        }
        let again = Command::new("unshare")
            .args(APART)
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", &format!("mounted::{test}")])
            .arg("--nocapture")
            .env("BIT_MOUNTS", "1")
            .status();
        assert!(again.unwrap().success());
    }

    fn mount(arguments: &[&str]) -> bool {
        let done = Command::new("mount").args(arguments).output().unwrap();
        done.status.success()
    }

    #[test]
    fn a_folder_mounted_twice_holds_one_file_and_not_two() {
        apart("a_folder_mounted_twice_holds_one_file_and_not_two", || {
            let tmp = temp("bind");
            let [real, again] = ["real", "again"].map(|n| tmp.0.join(n));
            put(&real.join("in/x"), &[1; 100_000], 2);
            fs::create_dir(&again).unwrap();
            assert!(mount(&[
                "--bind",
                real.to_str().unwrap(),
                again.to_str().unwrap()
            ]));
            let (groups, left) = find(&[&real, &again], Ask::default());
            assert!(groups.is_empty() && left.paths == 1, "{groups:?} {left:?}");

            // Two real copies, and one of them hidden by the mount since.
            assert!(
                Command::new("umount")
                    .arg(&again)
                    .status()
                    .unwrap()
                    .success()
            );
            put(&again.join("in/x"), &[1; 100_000], 1);
            let (groups, _) = find(&[&real, &again], Ask::default());
            let [a, b] = &groups[0].files[..] else {
                panic!("{groups:?}")
            };
            assert!(twins::spare(a, std::slice::from_ref(b)).is_ok());
            assert!(mount(&[
                "--bind",
                real.to_str().unwrap(),
                again.to_str().unwrap()
            ]));
            refused(a, b, "same file");
            refused(b, a, "same file");
        });
    }

    #[test]
    fn a_folder_that_shows_another_disk_is_not_trusted() {
        apart("a_folder_that_shows_another_disk_is_not_trusted", || {
            let tmp = temp("over");
            // On a disk of its own, as one overlay does not go on another.
            assert!(mount(&["-t", "tmpfs", "none", tmp.0.to_str().unwrap()]));
            let [low, up, work, shown] = ["low", "up", "work", "shown"].map(|n| tmp.0.join(n));
            put(&up.join("x"), &[1; 100_000], 2);
            for folder in [&low, &work, &shown] {
                fs::create_dir(folder).unwrap();
            }
            let options = format!(
                "lowerdir={},upperdir={},workdir={}",
                low.display(),
                up.display(),
                work.display()
            );
            let shown_at = shown.to_str().unwrap();
            if !mount(&["-t", "overlay", "overlay", "-o", &options, shown_at]) {
                println!("skipped: no overlay here");
                return;
            }
            // One file, with another disk number by each path.
            use std::os::unix::fs::MetadataExt;
            let disk = |p: &Path| fs::metadata(p.join("x")).unwrap().dev();
            println!("disks {} and {}", disk(&up), disk(&shown));
            let (groups, left) = find(&[&up, &shown], Ask::default());
            assert!(groups.is_empty() && left.unsure == 1, "{groups:?} {left:?}");
        });
    }

    /// Where ids cannot be trusted, two files of one date may be one.
    #[test]
    fn copies_that_may_be_one_file_are_counted() {
        apart("copies_that_may_be_one_file_are_counted", || {
            let tmp = temp("unsure");
            assert!(mount(&["-t", "ramfs", "none", tmp.0.to_str().unwrap()]));
            let day = SystemTime::now() - Duration::from_secs(300_000);
            for name in ["a", "b"] {
                put(&tmp.0.join(name), &[1; 100_000], 1);
                let file = fs::File::options().write(true).open(tmp.0.join(name));
                file.unwrap().set_modified(day).unwrap();
            }
            let (groups, left) = find(&[&tmp.0], Ask::default());
            let want = Left {
                unsure: 1,
                ..Left::default()
            };
            assert!(groups.is_empty() && left == want, "{groups:?} {left:?}");
        });
    }

    #[test]
    fn copies_on_two_disks_are_copies() {
        apart("copies_on_two_disks_are_copies", || {
            let tmp = temp("disks");
            let folders = ["one", "two"].map(|n| tmp.0.join(n));
            let day = SystemTime::now() - Duration::from_secs(300_000);
            for folder in &folders {
                fs::create_dir(folder).unwrap();
                assert!(mount(&["-t", "tmpfs", "none", folder.to_str().unwrap()]));
                put(&folder.join("x"), &[1; 100_000], 1);
                // To the last digit, as a backup keeps it.
                let file = fs::File::options().write(true).open(folder.join("x"));
                file.unwrap().set_modified(day).unwrap();
            }
            let (groups, _) = find(&[&folders[0], &folders[1]], Ask::default());
            let [a, b] = &groups[0].files[..] else {
                panic!("{groups:?}")
            };
            assert!(twins::spare(a, std::slice::from_ref(b)).is_ok());
        });
    }
}

/// A drive letter for a folder, a junction to it, and its network path.
#[cfg(windows)]
#[test]
fn a_folder_by_another_path_holds_no_copies() {
    use std::process::Command;
    let tmp = temp("paths");
    let real = tmp.0.join("real");
    put(&real.join("x"), &[1; 100_000], 2);
    let run = |program: &str, arguments: &[&str]| {
        let done = Command::new(program).args(arguments).output();
        done.is_ok_and(|o| o.status.success())
    };
    let text = real.to_str().unwrap();
    let mut others = vec![];
    let free = ('G'..'Z').find(|l| !Path::new(&format!("{l}:\\")).exists());
    let drive = format!("{}:", free.unwrap());
    let given = run("subst", &[&drive, text]);
    others.push(PathBuf::from(format!("{drive}\\")));
    let junction = tmp.0.join("junction");
    run(
        "cmd",
        &["/C", "mklink", "/J", junction.to_str().unwrap(), text],
    );
    others.push(junction);
    others.push(format!("\\\\localhost\\{}", text.replacen(':', "$", 1)).into());
    let mut seen = 0;
    for other in others {
        if !other.join("x").exists() {
            println!("skipped: {}", other.display());
            continue;
        }
        seen += 1;
        let (groups, left) = find(&[&real, &other], Ask::default());
        println!("{}: {left:?}", other.display());
        assert!(groups.is_empty(), "{groups:?}");
        assert_eq!(left.paths + left.unsure, 1);
    }
    if given {
        run("subst", &[&drive, "/D"]);
    }
    println!("{seen} other paths");
}
