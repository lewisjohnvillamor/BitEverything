//! A synthetic Windows-like index of N entries, measured for memory, saving,
//! loading and search. Folders are generated straight into an index file,
//! then loaded in a process of their own, as a launch has them.
//!
//! `cargo run --release --no-default-features --example large -- 10000000 /tmp/large`
//! `... -- 10000000 /tmp/large --load` to load and search it.
//! `--folder-heavy` makes about 2.65 files per folder, as one real index of
//! 130M files in 49M folders had.
//!
//! Memory figures come from /proc and are Linux only.
use biteverything::{
    index::{Directory, Settings, Snapshot},
    search::{Query, Sort},
    store,
};
use std::{path::PathBuf, sync::Arc, time::Instant};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn normal(&mut self) -> f64 {
        let u = self.unit().max(1e-12);
        let v = self.unit();
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }
    fn chance(&mut self, p: f64) -> bool {
        self.unit() < p
    }
}

const WORDS: &[&str] = &[
    "config",
    "lib",
    "System",
    "Microsoft",
    "Windows",
    "module",
    "assets",
    "icon",
    "main",
    "index",
    "util",
    "Program",
    "Data",
    "cache",
    "temp",
    "Resources",
    "Update",
    "report",
    "image",
    "photo",
    "setup",
    "Debug",
    "Release",
    "core",
    "runtime",
    "service",
    "client",
    "server",
    "test",
    "spec",
    "helper",
    "manager",
    "handler",
    "provider",
    "Settings",
    "user",
    "profile",
    "backup",
    "Document",
    "invoice",
    "Screenshot",
    "IMG",
    "DSC",
    "thumb",
    "font",
    "locale",
    "en-US",
    "x64",
    "amd64",
    "native",
    "interop",
    "common",
    "shared",
    "plugin",
    "extension",
    "theme",
    "style",
    "layout",
    "view",
    "model",
    "controller",
    "router",
    "store",
    "action",
    "reducer",
    "package",
    "manifest",
    "license",
    "readme",
    "changelog",
    "build",
    "dist",
    "vendor",
    "node",
    "python",
    "java",
    "dotnet",
    "Steam",
    "Game",
    "texture",
    "shader",
    "audio",
    "music",
    "video",
    "Download",
    "Desktop",
    "AppData",
    "Local",
    "Roaming",
    "Temp",
    "Logs",
    "crash",
    "dump",
    "telemetry",
    "Policy",
    "Security",
    "Network",
    "driver",
    "kernel",
];
const EXTS: &[(&str, u32)] = &[
    ("dll", 14),
    ("png", 12),
    ("js", 12),
    ("txt", 5),
    ("json", 7),
    ("pdf", 3),
    ("jpg", 7),
    ("cs", 3),
    ("h", 4),
    ("cpp", 3),
    ("xml", 5),
    ("exe", 2),
    ("mui", 3),
    ("html", 2),
    ("css", 2),
    ("ts", 4),
    ("py", 2),
    ("svg", 3),
    ("ini", 1),
    ("log", 2),
    ("md", 2),
    ("mp3", 1),
    ("zip", 1),
    ("dat", 2),
    ("manifest", 1),
    ("cat", 1),
    ("gif", 1),
    ("ttf", 1),
];
const ODD: &[&str] = &["é", "ü", "ß", "日本", "Ж", "ñ", "Ω", "中文", "ø", "ç"];

struct Gen {
    rng: Rng,
    // Folder-heavy: about 2.65 files per folder, as one large real index
    // of 130M files in 49M folders had. Otherwise about 9.5.
    heavy: bool,
    ext_table: Vec<&'static str>,
    entries: usize,
    folders: usize,
    rare: usize,
    biggest: usize,
}

impl Gen {
    fn name(&mut self, folder: bool) -> String {
        let r = &mut self.rng;
        let mut s = String::new();
        let parts = 1 + r.below(3);
        let target = 8 + r.below(33) as usize; // 8..=40 bytes
        for i in 0..parts {
            if i > 0 {
                s.push(['_', '-', '.', ' '][r.below(4) as usize]);
            }
            s.push_str(WORDS[r.below(WORDS.len() as u64) as usize]);
        }
        if r.chance(0.03) {
            s.push_str(ODD[r.below(ODD.len() as u64) as usize]);
        }
        if r.chance(0.000_002) {
            s.push_str("quokka");
            self.rare += 1;
        }
        let ext = if folder {
            ""
        } else {
            self.ext_table[r.below(self.ext_table.len() as u64) as usize]
        };
        let room = target.saturating_sub(ext.len() + 1);
        while s.len() < room {
            let c = b"0123456789abcdef"[r.below(16) as usize] as char;
            s.push(c);
        }
        while s.len() > room.max(4) {
            s.pop();
            while !s.is_char_boundary(s.len()) {
                s.pop();
            }
        }
        // ~60% mixed case: words carry capitals; otherwise lower everything.
        let mixed = r.chance(0.6);
        if mixed {
            if !s.bytes().any(|b| b.is_ascii_uppercase()) {
                s[..1].make_ascii_uppercase();
            }
        } else {
            s.make_ascii_lowercase();
        }
        if !folder {
            s.push('.');
            s.push_str(ext);
        }
        s
    }

    // A folder, then each of its subfolders in name order: path order, as
    // the index file lists them, so nothing needs holding.
    fn dir(
        &mut self,
        path: PathBuf,
        depth: usize,
        budget: &mut i64,
        out: &mut dyn FnMut(&Directory),
    ) {
        let mut block = Directory::new(Arc::from(path.as_path()));
        if *budget <= 0 {
            self.folders += 1;
            out(&block);
            return;
        }
        let r = &mut self.rng;
        let subs = match depth {
            // A top folder holds about 300,000 entries' worth beneath it.
            0 => (*budget / 300_000).max(60) as usize,
            1 | 2 => 40,
            3..=6 => {
                // geometric-ish, mean ~1.3
                let mut k = 0;
                while k < 30 && r.chance(if self.heavy { 0.62 } else { 0.565 }) {
                    k += 1;
                }
                k
            }
            7..=11 => {
                let mut k = 0;
                while k < 30 && r.chance(if self.heavy { 0.5 } else { 0.44 }) {
                    k += 1;
                }
                k
            }
            _ => 0,
        };
        let files = if self.heavy {
            if depth < 3 || r.chance(0.3) {
                r.below(3) as usize
            } else {
                ((0.9 + 1.0 * r.normal()).exp() as usize).min(5000)
            }
        } else if depth < 3 {
            r.below(8) as usize
        } else if r.chance(0.25) {
            0
        } else if r.chance(0.00002) {
            2000 + r.below(30000) as usize // WinSxS / node_modules-like giants
        } else {
            ((1.6 + 1.3 * r.normal()).exp() as usize).min(20000)
        };
        let mut children = vec![];
        for i in 0..subs {
            let mut n = self.name(true);
            n.push_str(&i.to_string());
            let m = self.rng.next() as i64 % 400_000_000;
            block.push(&n, true, 0, 1_400_000_000 + m.abs());
            children.push(n);
        }
        for _ in 0..files {
            let n = self.name(false);
            let size = (8.0 + 2.5 * self.rng.normal()).exp() as u64;
            let m = (self.rng.next() % 400_000_000) as i64;
            block.push(&n, false, size, 1_400_000_000 + m);
        }
        *budget -= block.entries.len() as i64;
        self.entries += block.entries.len();
        self.folders += 1;
        self.biggest = self.biggest.max(block.entries.len());
        out(&block);
        drop(block);
        children.sort();
        for n in children {
            self.dir(path.join(&n), depth + 1, budget, out);
        }
    }
}

// Resident and peak bytes, where the system says.
fn status() -> Option<(u64, u64)> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let get = |k: &str| {
        s.lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .map(|v| v * 1024)
    };
    Some((get("VmRSS:")?, get("VmHWM:")?))
}

fn available() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = s.lines().find(|l| l.starts_with("MemAvailable:"))?;
    Some(line.split_whitespace().nth(1)?.parse::<u64>().ok()? * 1024)
}

fn mb(b: u64) -> f64 {
    b as f64 / 1_048_576.0
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn time(data: &Arc<Snapshot>, q: &Query) -> (f64, usize) {
    let mut t = vec![];
    let mut total = 0;
    for _ in 0..5 {
        let r = q.search(data.clone(), || false).unwrap();
        total = r.total;
        t.push(r.elapsed.as_secs_f64() * 1000.);
    }
    (median(t), total)
}

fn searches(data: &Arc<Snapshot>) {
    println!("search, median of 5 runs:");
    // One of the four drives.
    let scope = Some(PathBuf::from("/d"));
    for (text, sort, scoped) in [
        ("lib", Sort::Best, false),
        ("config", Sort::Best, false),
        ("quokka", Sort::Best, false),
        ("zzqx", Sort::Best, false),
        ("ext:png", Sort::Best, false),
        ("c", Sort::Best, false),
        ("", Sort::Name, false),
        ("lib", Sort::Location, false),
        ("e", Sort::Best, true),
    ] {
        let q = Query {
            text: text.into(),
            sort,
            scope: if scoped { scope.clone() } else { None },
            ..Default::default()
        };
        let (ms, hits) = time(data, &q);
        let label = format!(
            "{text:?} {sort:?}{}",
            if scoped { " in one drive" } else { "" }
        );
        println!("  {label:<28} {ms:>9.1} ms {hits:>12} hits");
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(n), Some(work)) = (args.get(1).and_then(|a| a.parse::<i64>().ok()), args.get(2))
    else {
        eprintln!(
            "usage: large <entries> <folder> [--folder-heavy] | large <entries> <folder> --load [--trim]"
        );
        std::process::exit(2);
    };
    let heavy = args.iter().any(|a| a == "--folder-heavy");
    let work = PathBuf::from(work);
    std::fs::create_dir_all(&work).unwrap();
    // Load what an earlier run saved, in a process of its own, so its memory
    // is measured alone.
    if args.iter().any(|a| a == "--load") {
        let file = work.join("index.bin");
        // Refuse what cannot fit rather than push the machine out of memory.
        let need = n as u64 * if heavy { 80 } else { 60 };
        if let Some(free) = available()
            && need > free
            && !args.iter().any(|a| a == "--force")
        {
            eprintln!(
                "about {:.1} GB needed, {:.1} GB available; pass --force to try anyway",
                need as f64 / 1e9,
                free as f64 / 1e9
            );
            std::process::exit(3);
        }
        // The low-memory mode: large runs go to files the system maps.
        if args.iter().any(|a| a == "--low-memory") {
            biteverything::folders::spill_to(Some(work.clone()));
        }
        let before = status();
        let t = Instant::now();
        let loaded = store::load(&file, true).expect("an index saved by an earlier run");
        let data = Arc::new(Snapshot::of_runs(loaded.runs()));
        let load = t.elapsed().as_secs_f64();
        if args.iter().any(|a| a == "--trim") {
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            {
                unsafe extern "C" {
                    fn malloc_trim(pad: usize) -> i32;
                }
                // Hand back what loading freed, to see what is held.
                unsafe { malloc_trim(0) };
            }
        }
        let entries = data.count;
        if let (Some((rss0, _)), Some((rss, peak))) = (before, status()) {
            println!(
                "load {load:.2} s: {entries} entries in {} folders, index {:.0} MB ({:.1} B/entry), peak {:.0} MB",
                data.folders(),
                mb(rss - rss0),
                (rss - rss0) as f64 / entries as f64,
                mb(peak - rss0)
            );
        }
        // Memory the process holds itself, and pages of mapped files the
        // system can take back whenever it needs them.
        if let Ok(text) = std::fs::read_to_string("/proc/self/status") {
            let field = |k: &str| {
                text.lines()
                    .find(|l| l.starts_with(k))
                    .and_then(|l| l.split_whitespace().nth(1))
                    .and_then(|v| v.parse::<u64>().ok())
                    .map_or(0.0, |v| v as f64 / 1024.0)
            };
            println!(
                "own memory {:.0} MB, mapped file pages resident {:.0} MB",
                field("RssAnon:"),
                field("RssFile:")
            );
        }
        searches(&data);
        if let Ok(text) = std::fs::read_to_string("/proc/self/status") {
            let anon = text
                .lines()
                .find(|l| l.starts_with("RssAnon:"))
                .unwrap_or_default();
            let file = text
                .lines()
                .find(|l| l.starts_with("RssFile:"))
                .unwrap_or_default();
            println!("after searching: {anon}, {file}");
        }
        return;
    }
    let mut ext_table = vec![];
    for (e, w) in EXTS {
        for _ in 0..*w {
            ext_table.push(*e);
        }
    }
    let mut g = Gen {
        rng: Rng(0x5eed),
        heavy,
        ext_table,
        entries: 0,
        folders: 0,
        rare: 0,
        biggest: 0,
    };
    let roots: Vec<PathBuf> = ["/c", "/d", "/e", "/f"].iter().map(PathBuf::from).collect();
    let settings = Settings {
        roots: roots.clone(),
        hidden: true,
        excluded: vec![],
    };
    let file = work.join("index.bin");
    // Folders are written as they are made, in path order, never all held.
    let t = Instant::now();
    store::write_sorted(&file, &settings, |out| {
        for root in &roots {
            let mut budget = n / 4;
            g.dir(root.clone(), 0, &mut budget, out);
        }
    })
    .unwrap();
    let (entries, folders) = (g.entries, g.folders);
    let size = std::fs::metadata(&file).unwrap().len();
    println!(
        "generated and saved {entries} entries in {folders} folders ({:.2} per folder, biggest {}) in {:.1} s, file {:.0} MB ({:.1} B/entry)",
        entries as f64 / folders as f64,
        g.biggest,
        t.elapsed().as_secs_f64(),
        mb(size),
        size as f64 / entries as f64
    );
    println!("rare name found {} times", g.rare);
    println!("measure with: large {n} {} --load", work.display());
}
