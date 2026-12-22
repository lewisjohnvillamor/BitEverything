//! Whether the file a person means is near the top of the results.
//!
//! A made-up but lifelike computer (documents, photos, downloads, code with
//! node_modules, target and venv folders, Windows, Program Files and AppData)
//! and lookups a person could type, each with the one file they mean. The
//! lookups were written down before any ranking was tuned. TUNED ones were
//! looked at while tuning, HELD ones were not, only their totals.
//!
//! `cargo test --release --no-default-features --test ranking -- --nocapture`
//! prints the scores. `RANKING_NOISE=names.tsv`, a list of a real computer's
//! files (see `real`), takes the place of the made-up ones, and
//! `RANKING_LIST=1` prints each tuned lookup with its place.
use biteverything::{
    folders::RunBuilder,
    index::{Directory, Snapshot},
    opened::Opened,
    search::Query,
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

// Files are as old as they are said to be whenever this runs.
static NOW: LazyLock<i64> = LazyLock::new(|| {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.unwrap().as_secs() as i64
});
const DAY: i64 = 86_400;

// What the person keeps: where it is, and how many days ago it changed.
const MINE: &[(&str, i64)] = &[
    // Work.
    ("Documents/Work/Quarterly Report 2026.docx", 12),
    ("Documents/Work/Quarterly Report 2025.docx", 220),
    ("Documents/Work/Quarterly Report 2025 (old draft).docx", 260),
    ("Documents/Work/Budget 2026.xlsx", 9),
    ("Documents/Work/Budget 2025.xlsx", 340),
    ("Documents/Work/Marketing budget notes.docx", 3),
    ("Documents/Work/Meeting notes.docx", 2),
    ("Documents/Work/Project Atlas/Atlas kickoff deck.pptx", 60),
    ("Documents/Work/Project Atlas/Atlas timeline.xlsx", 45),
    ("Documents/Work/Project Atlas/README.md", 61),
    ("Documents/Work/Project Atlas/Risks.docx", 40),
    (
        "Documents/Work/Contracts/Contract Northwind signed.pdf",
        150,
    ),
    ("Documents/Work/Contracts/Contract Contoso draft.docx", 20),
    ("Documents/Work/Contracts/NDA_Fabrikam_2025.pdf", 200),
    ("Documents/Work/Org chart.pptx", 95),
    ("Documents/Work/Travel expenses March.xlsx", 280),
    ("Documents/Work/Travel expenses October.xlsx", 66),
    ("Documents/Work/OnboardingChecklist.docx", 310),
    ("Documents/Work/SalesForecastQ3.xlsx", 130),
    ("Documents/Work/Performance review Ana.docx", 33),
    ("Documents/Work/Job description designer.docx", 71),
    ("Documents/Work/Holiday schedule.pdf", 25),
    // Personal papers.
    ("Documents/Resume.docx", 190),
    ("Documents/Resume Ana Silva 2024.pdf", 420),
    ("Documents/Cover letter.docx", 188),
    ("Documents/Taxes/2024/Tax return 2024.pdf", 250),
    ("Documents/Taxes/2023/Tax return 2023.pdf", 610),
    ("Documents/Taxes/2024/W2 2024.pdf", 300),
    ("Documents/House/Lease agreement.pdf", 700),
    ("Documents/House/Home insurance policy.pdf", 160),
    ("Documents/House/Mortgage calculator.xlsx", 520),
    ("Documents/House/kitchen-renovation-quote.pdf", 85),
    ("Documents/Scans/Passport scan.pdf", 900),
    ("Documents/Scans/Birth certificate.jpg", 1100),
    ("Documents/Scans/Vaccination card.jpg", 800),
    ("Documents/Medical/Blood test results.pdf", 48),
    ("Documents/Recipes/Banana bread.txt", 400),
    ("Documents/Recipes/Grandma's lasagna.docx", 1300),
    ("Documents/Recipes/Pad thai.txt", 210),
    ("Documents/Passwords.kdbx", 5),
    ("Documents/Wedding/Guest list.xlsx", 480),
    ("Documents/Wedding/Seating chart.xlsx", 470),
    ("Documents/Letters/Letter to landlord.docx", 145),
    ("Documents/Notes/todo.txt", 1),
    ("Documents/Notes/Book list.txt", 77),
    ("Documents/Notes/Gift ideas.txt", 11),
    ("Documents/Notes/wifi password.txt", 620),
    ("Documents/Car/Car insurance 2025.pdf", 140),
    ("Documents/Car/Service history.pdf", 230),
    ("Documents/School/Thesis final.docx", 1500),
    ("Documents/School/Thesis final v2.docx", 1490),
    ("Documents/School/BioLabReport.docx", 1600),
    ("Documents/Workout plan.xlsx", 36),
    ("Documents/Resumé français.docx", 410),
    // Desktop and downloads.
    ("Desktop/Shopping list.txt", 4),
    ("Desktop/Presentation final.pptx", 14),
    ("Desktop/logo.png", 90),
    ("Downloads/boarding-pass-TP1364.pdf", 8),
    ("Downloads/bank_statement_2025-10.pdf", 40),
    ("Downloads/bank_statement_2025-09.pdf", 70),
    ("Downloads/VLC-3.0.21-win64.exe", 170),
    ("Downloads/ticket_concert_lisbon.pdf", 21),
    ("Downloads/dishwasher manual.pdf", 330),
    ("Downloads/invoice-88213.pdf", 16),
    ("Downloads/PhotoshopBrushes.zip", 260),
    // Photos, music, video.
    ("Pictures/2025/Lisbon trip/lisbon sunset.jpg", 118),
    ("Pictures/2024/Birthday/birthday cake.jpg", 440),
    ("Pictures/Family portrait.png", 760),
    ("Pictures/Wallpapers/mountain lake.jpg", 640),
    ("Pictures/headshot.jpg", 390),
    ("Music/Playlists/roadtrip.m3u", 350),
    ("Videos/graduation.mp4", 1480),
    ("Videos/Baby first steps.mov", 980),
    // Code.
    ("code/webshop/README.md", 6),
    ("code/webshop/package.json", 6),
    ("code/webshop/src/checkout.ts", 2),
    ("code/webshop/src/InvoiceTable.tsx", 7),
    ("code/webshop/src/userProfile.tsx", 10),
    ("code/webshop/docker-compose.yml", 55),
    ("code/webshop/src/config.ts", 19),
    ("code/engine/Cargo.toml", 15),
    ("code/engine/README.md", 31),
    ("code/engine/src/main.rs", 13),
    ("code/engine/src/parser.rs", 13),
    ("code/engine/src/lexer.rs", 29),
    ("code/scripts/backup.sh", 180),
    ("code/scripts/rename_photos.py", 270),
    ("code/analysis/sales_model.ipynb", 52),
    ("code/analysis/clean_data.py", 53),
    // Settings a person really edits, inside folders full of noise.
    ("AppData/Roaming/Code/User/settings.json", 30),
    ("AppData/Roaming/Code/User/keybindings.json", 75),
    (
        "AppData/Roaming/Microsoft/Windows/Start Menu/Programs/Spotify.lnk",
        200,
    ),
    (".ssh/config", 365),
    (".gitconfig", 500),
];

// And what stands elsewhere on the drive that a person looks for.
const SHARED: &[(&str, i64)] = &[
    ("C:/Windows/System32/drivers/etc/hosts", 1000),
    (
        "C:/ProgramData/Microsoft/Windows/Start Menu/Programs/Word.lnk",
        300,
    ),
    (
        "C:/ProgramData/Microsoft/Windows/Start Menu/Programs/Excel.lnk",
        300,
    ),
    (
        "C:/ProgramData/Microsoft/Windows/Start Menu/Programs/Google Chrome.lnk",
        90,
    ),
    (
        "C:/ProgramData/Microsoft/Windows/Start Menu/Programs/Calculator.lnk",
        900,
    ),
    ("D:/Backup/Old laptop/Thesis notes.docx", 1550),
    ("D:/Games/Saves/StardewValley/farm_save.xml", 28),
];

// Typed, meant. Paths not on a drive are in the person's own folder.
const TUNED: &[(&str, &str)] = &[
    ("report", "Documents/Work/Quarterly Report 2026.docx"),
    ("budget", "Documents/Work/Budget 2026.xlsx"),
    ("resume", "Documents/Resume.docx"),
    ("tax", "Documents/Taxes/2024/Tax return 2024.pdf"),
    ("tax 2023", "Documents/Taxes/2023/Tax return 2023.pdf"),
    ("passport", "Documents/Scans/Passport scan.pdf"),
    ("lease", "Documents/House/Lease agreement.pdf"),
    ("notes", "Documents/Work/Meeting notes.docx"),
    (
        "contract",
        "Documents/Work/Contracts/Contract Contoso draft.docx",
    ),
    (
        "northwind",
        "Documents/Work/Contracts/Contract Northwind signed.pdf",
    ),
    ("nda", "Documents/Work/Contracts/NDA_Fabrikam_2025.pdf"),
    ("forecast", "Documents/Work/SalesForecastQ3.xlsx"),
    ("checklist", "Documents/Work/OnboardingChecklist.docx"),
    ("insurance", "Documents/Car/Car insurance 2025.pdf"),
    ("boarding", "Downloads/boarding-pass-TP1364.pdf"),
    ("statement", "Downloads/bank_statement_2025-10.pdf"),
    ("readme", "code/webshop/README.md"),
    ("package.json", "code/webshop/package.json"),
    ("invoice", "Downloads/invoice-88213.pdf"),
    ("invoicetable", "code/webshop/src/InvoiceTable.tsx"),
    ("main.rs", "code/engine/src/main.rs"),
    ("parser", "code/engine/src/parser.rs"),
    ("settings.json", "AppData/Roaming/Code/User/settings.json"),
    ("hosts", "C:/Windows/System32/drivers/etc/hosts"),
    (
        "excel",
        "C:/ProgramData/Microsoft/Windows/Start Menu/Programs/Excel.lnk",
    ),
    (
        "chrome",
        "C:/ProgramData/Microsoft/Windows/Start Menu/Programs/Google Chrome.lnk",
    ),
    ("cake", "Pictures/2024/Birthday/birthday cake.jpg"),
    ("list", "Desktop/Shopping list.txt"),
    ("todo", "Documents/Notes/todo.txt"),
    ("thesis", "Documents/School/Thesis final v2.docx"),
    ("logo", "Desktop/logo.png"),
    ("final presentation", "Desktop/Presentation final.pptx"),
    ("letter", "Documents/Letters/Letter to landlord.docx"),
    ("backup", "code/scripts/backup.sh"),
    ("atlas", "Documents/Work/Project Atlas"),
];

const HELD: &[(&str, &str)] = &[
    ("quarterly", "Documents/Work/Quarterly Report 2026.docx"),
    ("meeting", "Documents/Work/Meeting notes.docx"),
    ("cover", "Documents/Cover letter.docx"),
    ("mortgage", "Documents/House/Mortgage calculator.xlsx"),
    ("certificate", "Documents/Scans/Birth certificate.jpg"),
    ("lasagna", "Documents/Recipes/Grandma's lasagna.docx"),
    ("bread", "Documents/Recipes/Banana bread.txt"),
    ("schedule", "Documents/Work/Holiday schedule.pdf"),
    ("chart", "Documents/Work/Org chart.pptx"),
    ("review", "Documents/Work/Performance review Ana.docx"),
    ("expenses", "Documents/Work/Travel expenses October.xlsx"),
    (
        "timeline",
        "Documents/Work/Project Atlas/Atlas timeline.xlsx",
    ),
    ("manual", "Downloads/dishwasher manual.pdf"),
    ("ticket", "Downloads/ticket_concert_lisbon.pdf"),
    ("lisbon", "Pictures/2025/Lisbon trip/lisbon sunset.jpg"),
    ("portrait", "Pictures/Family portrait.png"),
    ("profile", "code/webshop/src/userProfile.tsx"),
    ("checkout", "code/webshop/src/checkout.ts"),
    ("cargo", "code/engine/Cargo.toml"),
    ("lexer", "code/engine/src/lexer.rs"),
    ("docker", "code/webshop/docker-compose.yml"),
    ("config.ts", "code/webshop/src/config.ts"),
    ("model", "code/analysis/sales_model.ipynb"),
    ("photos", "code/scripts/rename_photos.py"),
    ("keybindings", "AppData/Roaming/Code/User/keybindings.json"),
    (
        "calculator",
        "C:/ProgramData/Microsoft/Windows/Start Menu/Programs/Calculator.lnk",
    ),
    (
        "word",
        "C:/ProgramData/Microsoft/Windows/Start Menu/Programs/Word.lnk",
    ),
    (
        "spotify",
        "AppData/Roaming/Microsoft/Windows/Start Menu/Programs/Spotify.lnk",
    ),
    ("password", "Documents/Passwords.kdbx"),
    ("wifi", "Documents/Notes/wifi password.txt"),
    ("plan", "Documents/Workout plan.xlsx"),
    ("guest", "Documents/Wedding/Guest list.xlsx"),
    ("farm", "D:/Games/Saves/StardewValley/farm_save.xml"),
    ("graduation", "Videos/graduation.mp4"),
    ("blood", "Documents/Medical/Blood test results.pdf"),
];

// Typed as people shorten, or naming the folder a file is in. No name has
// all of what is typed, so these find nothing without a looser look.
const LOOSE: &[(&str, &str)] = &[
    ("qr26", "Documents/Work/Quarterly Report 2026.docx"),
    ("qr2025", "Documents/Work/Quarterly Report 2025.docx"),
    ("taxreturn", "Documents/Taxes/2024/Tax return 2024.pdf"),
    ("tr23", "Documents/Taxes/2023/Tax return 2023.pdf"),
    ("bankst", "Downloads/bank_statement_2025-10.pdf"),
    ("homeins", "Documents/House/Home insurance policy.pdf"),
    ("sfq3", "Documents/Work/SalesForecastQ3.xlsx"),
    ("seatch", "Documents/Wedding/Seating chart.xlsx"),
    ("screen1207", "Pictures/Screenshots/Screenshot 1207.png"),
    (
        "akd",
        "Documents/Work/Project Atlas/Atlas kickoff deck.pptx",
    ),
    ("coverletter", "Documents/Cover letter.docx"),
    ("wifipass", "Documents/Notes/wifi password.txt"),
    ("atlas risks", "Documents/Work/Project Atlas/Risks.docx"),
    ("atlas readme", "Documents/Work/Project Atlas/README.md"),
    ("webshop readme", "code/webshop/README.md"),
    ("webshop config", "code/webshop/src/config.ts"),
    ("engine main", "code/engine/src/main.rs"),
    ("engine cargo", "code/engine/Cargo.toml"),
    ("recipes banana", "Documents/Recipes/Banana bread.txt"),
    ("wedding list", "Documents/Wedding/Guest list.xlsx"),
    (
        "contracts northwind",
        "Documents/Work/Contracts/Contract Northwind signed.pdf",
    ),
    (
        "house quote",
        "Documents/House/kitchen-renovation-quote.pdf",
    ),
    ("school report", "Documents/School/BioLabReport.docx"),
    ("code settings", "AppData/Roaming/Code/User/settings.json"),
];

// Words that name icons, modules, templates and system parts, as real
// packages do. Many are also what a person calls a document.
const THINGS: &[&str] = &[
    "account",
    "activity",
    "address",
    "alarm",
    "album",
    "archive",
    "atlas",
    "audio",
    "backup",
    "badge",
    "bank",
    "banner",
    "battery",
    "blood",
    "boarding",
    "book",
    "bread",
    "briefcase",
    "budget",
    "cake",
    "calculator",
    "calendar",
    "camera",
    "card",
    "cargo",
    "cart",
    "certificate",
    "chart",
    "chat",
    "checklist",
    "checkout",
    "chrome",
    "client",
    "clock",
    "cloud",
    "color",
    "concert",
    "config",
    "contact",
    "contract",
    "cookie",
    "cover",
    "credit-card",
    "cursor",
    "customer",
    "dashboard",
    "database",
    "date",
    "description",
    "design",
    "device",
    "docker",
    "document",
    "download",
    "draft",
    "editor",
    "email",
    "error",
    "event",
    "excel",
    "expenses",
    "export",
    "family",
    "farm",
    "file",
    "filter",
    "final",
    "folder",
    "font",
    "forecast",
    "form",
    "function",
    "gallery",
    "gift",
    "graduation",
    "graph",
    "group",
    "guest",
    "health",
    "history",
    "holiday",
    "home",
    "hosts",
    "image",
    "import",
    "index",
    "insurance",
    "invoice",
    "item",
    "keybindings",
    "key",
    "label",
    "layout",
    "lease",
    "letter",
    "lexer",
    "license",
    "list",
    "location",
    "logger",
    "logo",
    "mail",
    "manual",
    "map",
    "markdown",
    "medical",
    "meeting",
    "menu",
    "message",
    "model",
    "module",
    "mortgage",
    "music",
    "network",
    "node",
    "note",
    "notes",
    "number",
    "office",
    "options",
    "order",
    "package",
    "page",
    "parser",
    "passport",
    "password",
    "payment",
    "performance",
    "photo",
    "photos",
    "plan",
    "player",
    "portrait",
    "presentation",
    "printer",
    "product",
    "profile",
    "project",
    "query",
    "queue",
    "receipt",
    "recipe",
    "record",
    "render",
    "report",
    "request",
    "response",
    "result",
    "resume",
    "review",
    "router",
    "sales",
    "schedule",
    "schema",
    "score",
    "search",
    "security",
    "service",
    "session",
    "settings",
    "shopping",
    "signature",
    "sort",
    "spotify",
    "statement",
    "status",
    "storage",
    "style",
    "summary",
    "table",
    "task",
    "tax",
    "team",
    "template",
    "test",
    "theme",
    "ticket",
    "timeline",
    "timer",
    "todo",
    "token",
    "tool",
    "travel",
    "tree",
    "type",
    "update",
    "upload",
    "user",
    "util",
    "validate",
    "vector",
    "video",
    "view",
    "wallet",
    "wifi",
    "window",
    "word",
    "worker",
    "zoom",
];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn of<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len())]
    }
    fn title(&mut self) -> String {
        let word = self.of(THINGS);
        word[..1].to_uppercase() + &word[1..]
    }
    // A time between `from` and `to` days ago, to the second.
    fn ago(&mut self, from: i64, to: i64) -> i64 {
        *NOW - from * DAY - (self.next() % ((to - from) * DAY) as u64) as i64
    }
}

type Tree = BTreeMap<String, BTreeMap<String, (bool, i64)>>;

fn put(tree: &mut Tree, path: &str, folder: bool, time: i64) {
    let (dir, name) = path.rsplit_once('/').unwrap();
    // A folder counts as changed when something in it last did.
    let old = tree
        .entry(dir.to_owned())
        .or_default()
        .insert(name.to_owned(), (folder, time));
    if let Some(old) = old.filter(|&(_, was)| was >= time) {
        tree.get_mut(dir).unwrap().insert(name.to_owned(), old);
        return;
    }
    if dir.contains('/') {
        put(tree, dir, true, time);
    }
}

const ME: &str = "C:/Users/ana";

fn full(path: &str) -> String {
    if path.as_bytes()[1] == b':' {
        path.to_owned()
    } else {
        format!("{ME}/{path}")
    }
}

fn noise(tree: &mut Tree) {
    let r = &mut Rng(7);
    // Packages of a web project: small modules named after what they do.
    for project in ["webshop", "blog", "tracker", "old-site"] {
        let modules = format!("{ME}/code/{project}/node_modules");
        let time = r.ago(1, 200);
        for p in 0..260 {
            let name = match p % 4 {
                0 => format!("{}-{}", r.of(THINGS), r.of(THINGS)),
                1 => format!("{}js", r.of(THINGS)),
                2 => format!("react-{}", r.of(THINGS)),
                _ => format!("@{}/{}", r.of(THINGS), r.of(THINGS)),
            };
            for file in [
                "package.json",
                "README.md",
                "LICENSE",
                "index.js",
                "index.d.ts",
            ] {
                put(tree, &format!("{modules}/{name}/{file}"), false, time);
            }
            for i in 0..r.below(36) {
                let (a, b) = (r.of(THINGS), r.title());
                let file = match i % 5 {
                    0 => format!("lib/{a}.js"),
                    1 => format!("lib/{a}{b}.js"),
                    2 => format!("dist/{b}.js.map"),
                    3 => format!("types/{a}.d.ts"),
                    _ => format!("src/{a}-{}.ts", b.to_lowercase()),
                };
                put(tree, &format!("{modules}/{name}/{file}"), false, time);
            }
        }
        for icon in THINGS {
            for style in ["outline", "solid"] {
                let path = format!("{modules}/@icons/svg/{style}/{icon}.svg");
                put(tree, &path, false, time);
            }
        }
    }
    // What a compiler leaves, new after every build.
    for _ in 0..6000 {
        let hash = r.next();
        let (name, end) = (r.of(THINGS), r.of(&["rlib", "rmeta", "d", "o"]));
        let part = r.of(&["deps", "incremental", "build"]);
        let path = format!("{ME}/code/engine/target/debug/{part}/{name}-{hash:016x}.{end}");
        let time = r.ago(0, 13);
        put(tree, &path, false, time);
    }
    // Objects git keeps.
    for _ in 0..3000 {
        let hash = r.next();
        let path = format!(
            "{ME}/code/engine/.git/objects/{:02x}/{hash:016x}",
            hash % 256
        );
        let time = r.ago(0, 400);
        put(tree, &path, false, time);
    }
    // A Python environment and an installed Python.
    for base in [
        format!("{ME}/code/analysis/.venv/Lib/site-packages"),
        "C:/Program Files/Python312/Lib/site-packages".into(),
    ] {
        for _ in 0..3500 {
            let (a, b, c) = (r.of(THINGS), r.of(THINGS), r.of(THINGS));
            let file = match r.below(4) {
                0 => format!("{c}.py"),
                1 => format!("test_{c}.py"),
                2 => format!("_{c}_{b}.py"),
                _ => format!("__pycache__/{c}.cpython-312.pyc"),
            };
            let time = r.ago(50, 300);
            put(tree, &format!("{base}/{a}/{b}/{file}"), false, time);
        }
    }
    // Windows and its store of components.
    for _ in 0..9000 {
        let (a, b) = (r.of(THINGS), r.of(THINGS));
        let file = match r.below(5) {
            0 => format!("System32/{a}{b}.dll"),
            1 => format!("System32/en-US/{a}{b}.dll.mui"),
            2 => format!("System32/{}{}.exe", r.title(), r.title()),
            3 => format!("INF/{a}{}.inf", r.below(90)),
            _ => format!(
                "WinSxS/amd64_microsoft-windows-{a}-{b}_31bf3856ad364e35_{:x}/{b}.dll",
                r.next()
            ),
        };
        let time = r.ago(10, 900);
        put(tree, &format!("C:/Windows/{file}"), false, time);
    }
    // Programs, with templates and help named as documents are.
    for app in [
        "Microsoft Office",
        "Adobe",
        "LibreOffice",
        "Inkscape",
        "Blender",
        "Google/Chrome",
    ] {
        for _ in 0..1100 {
            let (a, b) = (r.of(THINGS), r.title());
            let file = match r.below(6) {
                0 => format!("Templates/{b}.dotx"),
                1 => format!("Templates/{} {a}.xltx", r.title()),
                2 => format!("icons/{a}.png"),
                3 => format!("resources/{a}_{}.dat", b.to_lowercase()),
                4 => format!("help/en/{a}.html"),
                _ => format!("{b}{}.dll", r.title()),
            };
            let time = r.ago(20, 700);
            put(tree, &format!("C:/Program Files/{app}/{file}"), false, time);
        }
    }
    for exe in [
        "C:/Program Files/Google/Chrome/Application/chrome.exe",
        "C:/Program Files/Microsoft Office/root/Office16/EXCEL.EXE",
        "C:/Program Files/Microsoft Office/root/Office16/WINWORD.EXE",
    ] {
        put(tree, exe, false, *NOW - 9 * DAY);
    }
    // What programs write all day.
    for app in [
        "Google/Chrome/User Data/Default",
        "Spotify",
        "Slack",
        "Packages/Mail",
    ] {
        for i in 0..1800 {
            let (a, b) = (r.of(THINGS), r.of(THINGS));
            let file = match r.below(6) {
                0 => format!("Cache/f_{i:06x}"),
                1 => format!("Code Cache/js/{:016x}_0", r.next()),
                2 => format!("Logs/{a}-{b}.log"),
                3 => format!("Storage/{a}.json"),
                4 => format!("Extensions/{a}/{b}.js"),
                _ => format!("Temp/{a}{}.tmp", r.below(9999)),
            };
            let time = r.ago(0, 30);
            put(
                tree,
                &format!("{ME}/AppData/Local/{app}/{file}"),
                false,
                time,
            );
        }
    }
    for _ in 0..1500 {
        let (a, b, c) = (r.of(THINGS), r.of(THINGS), r.of(THINGS));
        let time = r.ago(0, 300);
        let file = r.of(&["json", "ini", "dat", "xml"]);
        put(
            tree,
            &format!("{ME}/AppData/Roaming/{a}/{b}/{c}.{file}"),
            false,
            time,
        );
    }
    // The rest of what is the person's own.
    for i in 0..5000 {
        let year = 2017 + i / 580;
        let time = r.ago(0, 300) - (2026 - year as i64) * 365 * DAY;
        let place = r.of(&["Phone", "Camera", "Holiday", "Home"]);
        let path = format!("{ME}/Pictures/{year}/{place}/IMG_{:04}.jpg", 1000 + i);
        put(tree, &path, false, time);
    }
    for i in 0..300 {
        let time = r.ago(0, 700);
        let path = format!("{ME}/Pictures/Screenshots/Screenshot {}.png", 1000 + i);
        put(tree, &path, false, time);
    }
    for _ in 0..700 {
        // Things downloaded once and forgotten.
        let (a, b, n) = (r.of(THINGS), r.of(THINGS), r.below(99_999));
        let end = r.of(&["pdf", "zip", "jpg", "exe", "docx", "csv"]);
        let time = r.ago(20, 1500);
        put(
            tree,
            &format!("{ME}/Downloads/{a}{b}{n}.{end}"),
            false,
            time,
        );
    }
    for i in 0..900 {
        let (a, b) = (
            r.title(),
            r.of(&["Silva", "Costa", "Rocha", "Lima", "Reis"]),
        );
        let time = r.ago(400, 2500);
        let path = format!("D:/Archive/Clients/{b}/{} {b} {}.pdf", a, 100 + i);
        put(tree, &path, false, time);
    }
    for i in 0..1500 {
        let (a, b) = (r.title(), r.title());
        let time = r.ago(300, 3000);
        let path = format!("{ME}/Music/{a} {b}/{:02} {}.mp3", i % 14 + 1, r.title());
        put(tree, &path, false, time);
    }
}

// Names of a real computer, from `find / -printf '%T@\t%y\t%p\n'`.
fn real(tree: &mut Tree, list: &Path) {
    let bytes = std::fs::read(list).unwrap();
    let mut left: Vec<(String, bool, i64)> = vec![];
    for line in String::from_utf8_lossy(&bytes).lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(time), Some(kind), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let time = time.split('.').next().and_then(|t| t.parse().ok());
        // A machine set up within hours: spread what is new over some months.
        let late = *NOW - path.len() as i64 * DAY / 2;
        if path.len() > 1 {
            left.push((path.into(), kind == "d", late.min(time.unwrap_or(0))));
        }
    }
    for (path, folder, time) in left {
        let (dir, name) = path.rsplit_once('/').unwrap();
        tree.entry(dir.into())
            .or_default()
            .insert(name.into(), (folder, time));
    }
}

fn computer() -> Arc<Snapshot> {
    let mut tree = Tree::new();
    match std::env::var_os("RANKING_NOISE") {
        Some(list) => real(&mut tree, Path::new(&list)),
        None => noise(&mut tree),
    }
    // A minute apart, so no two of the person's files tie.
    for (i, (path, days)) in MINE.iter().chain(SHARED).enumerate() {
        put(
            &mut tree,
            &full(path),
            false,
            *NOW - days * DAY + i as i64 * 60,
        );
    }
    let mut dirs: Vec<Directory> = tree
        .iter()
        .map(|(path, items)| {
            let path = if path.is_empty() { "/" } else { path };
            let mut dir = Directory::new(Arc::from(Path::new(path)));
            for (name, (folder, time)) in items {
                dir.push(name, *folder, 1000, *time);
            }
            dir
        })
        .collect();
    dirs.sort_by(|a, b| a.path.cmp(&b.path));
    let mut run = RunBuilder::default();
    dirs.iter().for_each(|d| run.push(d));
    Arc::new(Snapshot::of_run(run.finish()))
}

// Mean reciprocal ranks not to fall below: tuned, held out, each whole and
// after three letters, loose, and both after some use.
const LEAST: [f64; 7] = [0.82, 0.65, 0.78, 0.55, 0.8, 0.8, 0.8];

#[derive(Default)]
struct Score {
    first: usize,
    three: usize,
    reciprocal: f64,
    count: usize,
}

impl Score {
    fn add(&mut self, place: Option<usize>) {
        self.count += 1;
        self.first += usize::from(place == Some(0));
        self.three += usize::from(place.is_some_and(|p| p < 3));
        self.reciprocal += place.map_or(0., |p| 1. / (p + 1) as f64);
    }
    fn mean(&self) -> f64 {
        self.reciprocal / self.count as f64
    }
}

impl std::fmt::Display for Score {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let (n, mean) = (self.count, self.mean());
        write!(
            f,
            "first {:>2}/{n}, top three {:>2}/{n}, ",
            self.first, self.three
        )?;
        write!(f, "mean reciprocal rank {mean:.3}")
    }
}

// What the person opened over two months: all that is looked up here, each
// a few times, and as many other files once.
fn habits(data: &Arc<Snapshot>) -> Arc<Opened> {
    let (r, mut all) = (&mut Rng(11), Opened::default());
    let mut times = vec![];
    for (_, meant) in TUNED.iter().chain(HELD) {
        for _ in 0..1 + r.below(5) {
            times.push((r.ago(0, 60), PathBuf::from(full(meant))));
        }
        let query = Query {
            text: r.of(THINGS).into(),
            ..Default::default()
        };
        let found = query.search(data.clone(), || false).unwrap();
        if !found.hits.is_empty() {
            let other = found.path(r.below(found.hits.len()));
            times.push((r.ago(0, 60), other));
        }
    }
    times.sort();
    times.iter().for_each(|(at, path)| all.add(path, *at));
    Arc::new(all)
}

fn place(
    data: &Arc<Snapshot>,
    text: &str,
    meant: &str,
    opened: Option<&Arc<Opened>>,
) -> Option<usize> {
    let query = Query {
        text: text.into(),
        opened: opened.cloned(),
        ..Default::default()
    };
    let found = query.search(data.clone(), || false).unwrap();
    let found = match found.total {
        0 => query.loosely(data.clone(), || false).unwrap_or(found),
        _ => found,
    };
    found.position(&PathBuf::from(full(meant)))
}

#[test]
fn the_file_meant_is_near_the_top() {
    let data = computer();
    let list = std::env::var_os("RANKING_LIST").is_some();
    println!("{} entries", data.count);
    let mut scores = vec![];
    for (name, lookups) in [("tuned", TUNED), ("held out", HELD)] {
        // As typed in full, and after three letters.
        for letters in [usize::MAX, 3] {
            let mut score = Score::default();
            for (text, meant) in lookups {
                let at = place(&data, &text[..text.len().min(letters)], meant, None);
                if list && name == "tuned" {
                    let short = &text[..text.len().min(letters)];
                    println!(
                        "  {short:<20} {:>6}  {meant}",
                        at.map_or(-1, |p| p as i64 + 1)
                    );
                }
                score.add(at);
            }
            let typed = if letters == 3 {
                "three letters"
            } else {
                "whole"
            };
            println!("{name:<9} {typed:<14} {score}");
            scores.push(score);
        }
    }
    let mut score = Score::default();
    for (text, meant) in LOOSE {
        let at = place(&data, text, meant, None);
        if list {
            println!(
                "  {text:<20} {:>6}  {meant}",
                at.map_or(-1, |p| p as i64 + 1)
            );
        }
        score.add(at);
    }
    println!("{:<24} {score}", "shortened or by folder");
    scores.push(score);
    let habits = habits(&data);
    for letters in [usize::MAX, 3] {
        let mut score = Score::default();
        for (text, meant) in TUNED.iter().chain(HELD) {
            let text = &text[..text.len().min(letters)];
            score.add(place(&data, text, meant, Some(&habits)));
        }
        let typed = if letters == 3 {
            "three letters"
        } else {
            "whole"
        };
        println!("opened    {typed:<14} {score}");
        scores.push(score);
    }
    if std::env::var_os("RANKING_NOISE").is_none() {
        for (score, least) in scores.iter().zip(LEAST) {
            assert!(score.mean() >= least, "{score}, was {least}");
        }
    }
}

#[test]
fn a_short_page_is_the_start_of_the_whole_order() {
    let data = computer();
    for text in [
        "", "r", "re", "report", "con", "tax 2024", "a js", "ext:pdf", "-a e",
    ] {
        for descending in [false, true] {
            let paths = |limit: usize| -> Vec<PathBuf> {
                let query = Query {
                    text: text.into(),
                    limit,
                    descending,
                    ..Default::default()
                };
                let found = query.search(data.clone(), || false).unwrap();
                let shown = found.hits.len().min(3000);
                (0..shown).map(|i| found.path(i)).collect()
            };
            let whole = paths(usize::MAX);
            for limit in [1, 60, 3000] {
                let page = paths(limit);
                assert!(
                    whole.starts_with(&page) && page.len() == limit.min(whole.len()),
                    "{text:?} {limit} {descending}"
                );
            }
        }
    }
}

/// What a search finds in `names`, each older than the one before it.
fn order(names: &[(&str, &str)], text: &str) -> Vec<String> {
    let mut dirs: BTreeMap<&str, Directory> = BTreeMap::new();
    for (i, (dir, name)) in names.iter().enumerate() {
        dirs.entry(dir)
            .or_insert_with(|| Directory::new(Arc::from(Path::new(dir))))
            .push(name, false, 1, 1_000_000 - i as i64);
    }
    let data = Arc::new(Snapshot::from_dirs(dirs.into_values().collect()));
    let query = Query {
        text: text.into(),
        ..Default::default()
    };
    let found = query.search(data, || false).unwrap();
    (0..found.hits.len())
        .map(|i| found.path(i).display().to_string().replace('\\', "/"))
        .collect()
}

#[test]
fn whole_names_then_words_then_starts_of_words_then_anywhere() {
    let found = order(
        &[
            ("/home/me", "unreported.txt"),
            ("/home/me/app/node_modules/x", "report"),
            ("/home/me", "SalesReporting.xlsx"),
            ("/home/me", "Q3 report-final.docx"),
            ("/home/me", "BigReport2.docx"),
            ("/home/me", "Report.pdf"),
            ("/home/me", "report"),
            ("/home/me/.cache/y", "unreported"),
        ],
        "report",
    );
    let expected = [
        "/home/me/report",
        "/home/me/Report.pdf",
        "/home/me/Q3 report-final.docx",
        "/home/me/BigReport2.docx",
        "/home/me/SalesReporting.xlsx",
        "/home/me/unreported.txt",
        "/home/me/app/node_modules/x/report",
        "/home/me/.cache/y/unreported",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_projects_vendor_folder_goes_last_and_anyone_elses_does_not() {
    let found = order(
        &[
            ("/home/me/app", "Cargo.toml"),
            ("/home/me/app/vendor/chart/src", "report.rs"),
            ("/home/me/app/vendor/report", "lib.rs"),
            ("/home/me/shop/vendor/2026", "report.pdf"),
            ("/home/me/Vendor", "report.docx"),
            ("/home/me/app/src", "report.rs"),
            ("/home/me", "unreported.txt"),
        ],
        "report",
    );
    let expected = [
        "/home/me/shop/vendor/2026/report.pdf",
        "/home/me/Vendor/report.docx",
        "/home/me/app/src/report.rs",
        "/home/me/unreported.txt",
        "/home/me/app/vendor/chart/src/report.rs",
    ];
    assert_eq!(found, expected);
}

#[test]
fn every_term_counts_in_any_order() {
    let found = order(
        &[
            ("/home/me", "syntax 2023.pdf"),
            ("/home/me", "2023 my tax return.pdf"),
            ("/home/me", "tax 2023.pdf"),
        ],
        "tax 2023",
    );
    let expected = [
        "/home/me/tax 2023.pdf",
        "/home/me/2023 my tax return.pdf",
        "/home/me/syntax 2023.pdf",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_looser_look_reads_starts_of_words_and_folders() {
    let names = [
        ("/home/me/Work", "Quarterly Report 2026.docx"),
        ("/home/me/Work", "Quarterly Sales Report 2026.docx"),
        ("/home/me/Work", "My Quarterly Report 2026.docx"),
        ("/home/me/Work", "QualityRating2026.xlsx"),
        ("/home/me/Atlas", "README.md"),
        ("/home/me/Borealis", "README.md"),
    ];
    let mut dirs: BTreeMap<&str, Directory> = BTreeMap::new();
    for (i, (dir, name)) in names.iter().enumerate() {
        dirs.entry(dir)
            .or_insert_with(|| Directory::new(Arc::from(Path::new(dir))))
            .push(name, false, 1, 1_000_000 - i as i64);
    }
    let data = Arc::new(Snapshot::from_dirs(dirs.into_values().collect()));
    let find = |text: &str| -> Vec<String> {
        let query = Query {
            text: text.into(),
            ..Default::default()
        };
        let found = query.loosely(data.clone(), || false);
        let found = found.unwrap_or_default();
        assert_eq!(found.total, found.hits.len());
        (0..found.total)
            .map(|i| found.path(i).file_name().unwrap().to_str().unwrap().into())
            .collect()
    };
    let exact = ["Quarterly Report 2026.docx", "QualityRating2026.xlsx"];
    let looser = "Quarterly Sales Report 2026.docx";
    assert_eq!(find("qr26"), [exact[0], exact[1], looser]);
    assert_eq!(find("quarep20"), [exact[0], looser]);
    assert_eq!(find("atlas readme"), ["README.md"]);
    assert!(find("rq26").is_empty());
    assert!(find("qr25").is_empty());
    assert!(find("atlas -readme").is_empty());
    assert!(find("atlas budget").is_empty());
}

#[test]
fn what_was_opened_comes_first_until_long_ago() {
    let file = |name: &str| PathBuf::from("/home/me/.config/app").join(name);
    let mut dir = Directory::new(Arc::from(Path::new("/home/me/.config/app")));
    for (i, name) in ["Report.txt", "report b.txt", "unreported.txt", "REPORT.txt"]
        .iter()
        .enumerate()
    {
        dir.push(name, false, 1, 1_000_000 - i as i64);
    }
    let mut own = Directory::new(Arc::from(Path::new("/home/me")));
    own.push("report", false, 1, 5);
    let data = Arc::new(Snapshot::from_dirs(vec![own, dir]));
    let first = |all: &Opened, limit: usize| {
        let query = Query {
            text: "report".into(),
            opened: Some(Arc::new(all.clone())),
            limit,
            ..Default::default()
        };
        let found = query.search(data.clone(), || false).unwrap();
        assert_eq!(found.total, 5);
        (0..found.hits.len())
            .map(|i| found.path(i))
            .collect::<Vec<_>>()
    };
    let own = PathBuf::from("/home/me").join("report");
    let mut all = Opened::default();
    assert_eq!(first(&all, 1), std::slice::from_ref(&own));
    // Spelled apart from another name that folds alike.
    all.add(&file("REPORT.txt"), *NOW);
    // Only a name that is nothing but what was typed goes before it.
    assert_eq!(first(&all, 2), [own.clone(), file("REPORT.txt")]);
    all.add(&file("report b.txt"), *NOW);
    all.add(&file("report b.txt"), *NOW);
    all.add(&file("gone report.txt"), *NOW);
    let expected = [own.clone(), file("report b.txt"), file("REPORT.txt")];
    assert_eq!(first(&all, 3), expected);
    // A piece of a word, or opened long ago, is only lifted out of the noise.
    let mut all = Opened::default();
    all.add(&file("unreported.txt"), *NOW);
    all.add(&file("report b.txt"), *NOW - 100 * DAY);
    let expected = [own, file("report b.txt"), file("unreported.txt")];
    assert_eq!(first(&all, 3), expected);
}
