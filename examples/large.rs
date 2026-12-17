//! A synthetic Windows-like index of N entries, measured for memory, saving,
//! loading and search. Generated folders are saved, dropped and loaded back,
//! so what is measured is the index as a launch has it.
//!
//! `cargo run --release --no-default-features --example large -- 10000000 /tmp/large`
//! `... -- 179000000 /tmp/large --folder-heavy` for 2.65 files per folder.
//!
//! Memory figures come from /proc and are Linux only.
use biteverything::{
    index::{Directory, Settings, Snapshot},
    search::{Query, Sort},
    store,
};
use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
    time::Instant,
};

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
    dirs: Vec<Directory>,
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

    fn dir(&mut self, path: PathBuf, depth: usize, budget: &mut i64) {
        let r = &mut self.rng;
        let subs = match depth {
            0 => 60,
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
        let mut block = Directory::new(Arc::from(path.as_path()));
        for i in 0..subs {
            if *budget <= 0 {
                break;
            }
            let mut n = self.name(true);
            n.push_str(&i.to_string());
            self.dir(path.join(&n), depth + 1, budget);
            let m = self.rng.next() as i64 % 400_000_000;
            block.push(&n, true, 0, 1_400_000_000 + m.abs());
        }
        for _ in 0..files {
            let n = self.name(false);
            let size = (8.0 + 2.5 * self.rng.normal()).exp() as u64;
            let m = (self.rng.next() % 400_000_000) as i64;
            block.push(&n, false, size, 1_400_000_000 + m);
        }
        block.entries.shrink_to_fit();
        *budget -= block.entries.len() as i64;
        self.entries += block.entries.len();
        self.biggest = self.biggest.max(block.entries.len());
        self.dirs.push(block);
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

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(n), Some(work)) = (args.get(1).and_then(|a| a.parse::<i64>().ok()), args.get(2))
    else {
        eprintln!("usage: large <entries> <folder> [--folder-heavy] [--force]");
        std::process::exit(2);
    };
    let heavy = args.iter().any(|a| a == "--folder-heavy");
    let work = PathBuf::from(work);
    std::fs::create_dir_all(&work).unwrap();
    // Generation holds every folder at once before the first save. Refuse
    // what cannot fit rather than push the machine out of memory.
    let need = n as u64 * if heavy { 140 } else { 100 };
    if let Some(free) = available()
        && need > free
        && !args.iter().any(|a| a == "--force")
    {
        eprintln!(
            "about {:.1} GB needed to generate, {:.1} GB available; pass --force to try anyway",
            need as f64 / 1e9,
            free as f64 / 1e9
        );
        std::process::exit(3);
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
        dirs: Vec::new(),
        rare: 0,
        biggest: 0,
    };
    let t = Instant::now();
    let roots: Vec<PathBuf> = ["/c", "/d", "/e", "/f"].iter().map(PathBuf::from).collect();
    for root in &roots {
        let mut budget = n / 4;
        g.dir(root.clone(), 0, &mut budget);
    }
    let folders = g.dirs.len();
    let entries = g.entries;
    println!(
        "generated {entries} entries in {folders} folders ({:.2} per folder, biggest {}) in {:.1} s",
        entries as f64 / folders as f64,
        g.biggest,
        t.elapsed().as_secs_f64()
    );
    let settings = Settings {
        roots,
        hidden: true,
        excluded: vec![],
    };
    let file = work.join("index.bin");
    let stop = AtomicBool::new(false);
    let t = Instant::now();
    store::save(&file, &settings, g.dirs.iter(), &[], &stop).unwrap();
    let saved = t.elapsed().as_secs_f64();
    drop(std::mem::take(&mut g.dirs));
    let size = std::fs::metadata(&file).unwrap().len();
    println!(
        "save {saved:.2} s, file {:.0} MB ({:.1} B/entry)",
        mb(size),
        size as f64 / entries as f64
    );
    let before = status();
    let t = Instant::now();
    let loaded = store::load(&file, true).unwrap();
    let load = t.elapsed().as_secs_f64();
    let data = Arc::new(Snapshot {
        count: loaded.dirs.iter().map(|d| d.entries.len()).sum(),
        dirs: loaded.dirs.into_iter().map(Arc::new).collect(),
        ..Default::default()
    });
    match (before, status()) {
        (Some((rss0, _)), Some((rss, peak))) => println!(
            "load {load:.2} s, index {:.0} MB ({:.1} B/entry), process peak {:.0} MB",
            mb(rss - rss0),
            (rss - rss0) as f64 / entries as f64,
            mb(peak)
        ),
        _ => println!("load {load:.2} s"),
    }
    println!("search, median of 5 runs:");
    let scope = data.dirs[data.dirs.len() / 2]
        .path
        .parent()
        .map(|p| p.to_path_buf());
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
        let (ms, hits) = time(&data, &q);
        let label = format!(
            "{text:?} {sort:?}{}",
            if scoped { " in one folder" } else { "" }
        );
        println!("  {label:<28} {ms:>9.1} ms {hits:>12} hits");
    }
    println!("rare name found {} times", g.rare);
}
