//! Documents made to stop a search or to fill the memory. A test of its own,
//! for it counts every byte the program holds.
use biteverything::{
    index::{Directory, Snapshot, real},
    search::Query,
};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
        mpsc::channel,
    },
    time::Duration,
};

struct Counted;
static HELD: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        MOST.fetch_max(HELD.fetch_add(layout.size(), Relaxed), Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        HELD.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(at, layout) }
    }
}
#[global_allocator]
static COUNTED: Counted = Counted;

fn stream(dict: &str, data: &str) -> String {
    format!("<<{dict}/Length {}>>stream\n{data}\nendstream", data.len())
}

// A page that shows object 4, and what else there is, without a list of
// where it all is.
fn pdf(rest: &[(u32, String)]) -> Vec<u8> {
    let mut file = "%PDF-1.7\n1 0 obj<</Pages 2 0 R>>endobj\n2 0 obj<</Kids[3 0 R]>>endobj\n\
        3 0 obj<</Type/Page/Contents 4 0 R>>endobj\n"
        .to_owned();
    for (number, object) in rest {
        file += &format!("{number} 0 obj{object}endobj\n");
    }
    (file + "trailer<</Root 1 0 R>>").into_bytes()
}

#[test]
fn no_document_stops_a_search_or_fills_the_memory() {
    let large = "x".repeat(900_000);
    let files = [
        // One large object, named again and again as a part of the page.
        (
            "parts.pdf",
            pdf(&[
                (4, format!("[{}]", "5 0 R ".repeat(400))),
                (5, format!("<</X({large})>>")),
            ]),
        ),
        // Lists of pages within each other, each with its own large fonts.
        ("lists.pdf", {
            let kids: String = (10..1000).map(|n| format!("{n} 0 R ")).collect();
            let list: String = (10..1000).map(|n| format!("{n} 0 ")).collect();
            let object = format!("<</Kids[{kids}]/Resources<</X({large})>>>>");
            let head = format!("/Type/ObjStm/First {}", list.len());
            pdf(&[
                (2, "<</Kids[10 0 R]>>".into()),
                (5, stream(&head, &(list + &object))),
            ])
        }),
        // Many of an object that is not in the stream it should be in.
        ("lost.pdf", {
            let list = "9 0 ".repeat(1_000_000);
            let head = format!("/Type/ObjStm/First {}", list.len());
            let mut file = pdf(&[
                (4, format!("[{}]", "7 0 R ".repeat(170_000))),
                (5, stream(&head, &(list + "1"))),
            ]);
            // This is where a list of places says that 7 is in 5.
            let mut rows = vec![0; 5 * 8];
            rows[5 * 7..].copy_from_slice(&[2, 0, 0, 0, 5]);
            let mut at = 0;
            for number in 1..6 {
                let head = format!("\n{number} 0 obj");
                at += memchr::memmem::find(&file[at..], head.as_bytes()).unwrap() + 1;
                rows[5 * number] = 1;
                rows[5 * number + 1..][..4].copy_from_slice(&(at as u32).to_be_bytes());
            }
            let start = file.len() + 1;
            file.extend(b"\n8 0 obj<</Type/XRef/W[1 4 0]/Size 8/Root 1 0 R/Length 40>>stream\n");
            file.extend(rows);
            file.extend(format!("\nendstream endobj\nstartxref\n{start}\n%%EOF").bytes());
            file
        }),
        // A text without end, one byte to a row.
        ("rows.pdf", {
            let rows = "0028".to_owned() + &"005c".repeat(500_000);
            let head = "/Filter/ASCIIHexDecode/DecodeParms<</Predictor 12/Columns 1>>";
            pdf(&[(4, stream(head, &rows))])
        }),
        // Fonts that are not there.
        ("fonts.pdf", {
            let turn: String = (100..170).map(|n| format!("/F{n} 1 Tf ")).collect();
            pdf(&[(4, stream("", &turn.repeat(10_000)))])
        }),
        // Pages of a book that are not there, each another one.
        ("kids.pdf", {
            const LISTS: u32 = 52;
            let list = |n: u32| {
                let from = 10_000_000 + n * 75_000;
                let kids: String = (from..from + 75_000).map(|k| format!("{k} 0 R ")).collect();
                (n, format!("<</Kids[{kids}{} 0 R]>>", n + 1))
            };
            let mut lists: Vec<_> = (10..10 + LISTS).map(list).collect();
            lists.insert(0, (2, "<</Kids[10 0 R]>>".into()));
            pdf(&lists)
        }),
        // A word that may go on after each of many signs.
        ("signs.html", {
            let mut block = "n&".repeat(14_000) + &"&;".repeat(14_000) + "z";
            block += &" ".repeat((1 << 16) - block.len());
            block.repeat(128).into_bytes()
        }),
        ("good.pdf", pdf(&[(4, stream("", "BT (a needle) Tj ET"))])),
        ("good.txt", b"a needle".to_vec()),
    ];
    let root = std::env::temp_dir().join(format!("bit-hostile-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let root = real(&root);
    let mut dir = Directory::new(Arc::from(root.as_path()));
    for (name, data) in &files {
        fs::write(root.join(name), data).unwrap();
        dir.push(name, false, 1, 1);
    }
    drop((files, large));
    let data = Arc::new(Snapshot::from_dirs(vec![dir]));
    let before = HELD.load(Relaxed);
    MOST.store(before, Relaxed);
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let query = Query {
            text: "content:needle".into(),
            ..Query::default()
        };
        let r = query.search(data, || false).unwrap();
        let _ = tx.send((r.total, r.unfinished()));
    });
    let found = rx.recv_timeout(Duration::from_secs(90));
    let most = (MOST.load(Relaxed) - before) >> 20;
    let _ = fs::remove_dir_all(&root);
    let (total, unfinished) = found.expect("an answer in time");
    assert_eq!(total, 2);
    // The large ones were given up, and that is told.
    assert!((1..10).contains(&unfinished), "{unfinished} given up");
    assert!(most < 40, "{most} MiB held");
}
