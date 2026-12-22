//! A running index answers other programs on this computer, and only those
//! holding the secret it wrote for its own user.
use biteverything::{
    index::{self, Settings},
    share::{self, Request},
};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpStream,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[test]
fn another_program_searches_the_live_index_with_its_secret_only() {
    let root = std::env::temp_dir().join(format!("bit-share-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("reports/2026")).unwrap();
    fs::create_dir_all(root.join("private")).unwrap();
    fs::write(root.join("reports/2026/invoice-march.pdf"), b"x").unwrap();
    let root = biteverything::index::real(&root);
    fs::write(root.join("private/invoice-secret.pdf"), b"x").unwrap();
    let root = root.canonicalize().unwrap();
    let file = root.join("share.json");
    let stop = Arc::new(AtomicBool::new(false));
    let live = Arc::new(Mutex::new(None));
    share::serve(file.clone(), vec![root.clone()], live.clone(), stop.clone()).unwrap();
    let settings = Settings {
        roots: vec![root.clone()],
        hidden: false,
        excluded: vec![],
    };
    let quit = stop.clone();
    let indexer = std::thread::spawn(move || {
        index::run(settings, None, quit, move |s| {
            *live.lock().unwrap() = Some(s)
        })
    });
    let ask = |request: &Request| share::ask_at(&file, request).expect("an answer");
    let until = Instant::now() + Duration::from_secs(30);
    let request = Request {
        text: "invoice".into(),
        limit: 10,
        ..Request::default()
    };
    while ask(&request).scanning {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
    let all = ask(&request);
    assert_eq!(all.total, 2);
    assert_eq!(all.roots, std::slice::from_ref(&root));
    // Held to some folders, as Pro holds an assistant.
    let within = ask(&Request {
        within: vec![root.join("reports")],
        ..request.clone()
    });
    assert_eq!(within.total, 1);
    // Only the entries inside are counted: the folder 2026 and its file.
    assert_eq!(within.count, 2);
    assert!(
        within.hits[0]
            .path
            .ends_with("reports/2026/invoice-march.pdf")
    );
    assert!(!within.hits[0].folder);
    // A filter that makes no sense is answered with why.
    let wrong = ask(&Request {
        text: "invoice size:big".into(),
        ..request.clone()
    });
    assert_eq!((wrong.total, wrong.hits.len()), (0, 0));
    assert!(wrong.error.is_some_and(|e| e.contains("size:")));
    // The endpoint file is for this user alone.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // Without the secret the connection is closed with nothing said.
    let endpoint: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let port = endpoint["port"].as_u64().unwrap() as u16;
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    writeln!(stream, r#"{{"token":"guess","text":"invoice"}}"#).unwrap();
    let mut line = String::new();
    assert_eq!(BufReader::new(stream).read_line(&mut line).unwrap(), 0);
    // An endpoint left by a program that was killed is cleared by the
    // first program that finds nobody answering there.
    let stale = root.join("stale.json");
    let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = gone.local_addr().unwrap().port();
    drop(gone);
    // A process that has ended: one this test started and waited for.
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--list")
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    child.wait().unwrap();
    fs::write(
        &stale,
        format!(r#"{{"port":{port},"token":"x","pid":{pid}}}"#),
    )
    .unwrap();
    assert!(share::ask_at(&stale, &request).is_none());
    assert!(!stale.exists());
    // Stopped, it takes its endpoint away.
    stop.store(true, Ordering::Release);
    indexer.join().unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while file.exists() {
        assert!(Instant::now() < until, "the endpoint stayed");
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_server_stopping_leaves_its_successor_s_endpoint_alone() {
    let root = std::env::temp_dir().join(format!("bit-share-two-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let file = root.join("share.json");
    let roots = vec![root.join("a"), root.join("b")];
    // As a change of settings does: the old server is told to stop just as
    // the new one, in the same program, writes its endpoint.
    let old = Arc::new(AtomicBool::new(false));
    share::serve(
        file.clone(),
        roots.clone(),
        Arc::new(Mutex::new(None)),
        old.clone(),
    )
    .unwrap();
    let new = Arc::new(AtomicBool::new(false));
    share::serve(
        file.clone(),
        roots.clone(),
        Arc::new(Mutex::new(None)),
        new.clone(),
    )
    .unwrap();
    old.store(true, Ordering::Release);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        file.exists(),
        "the old server took its successor's endpoint"
    );
    // Before any index exists, an asker held to one folder learns of no other.
    let reply = share::ask_at(
        &file,
        &Request {
            text: "x".into(),
            within: vec![root.join("a/inner")],
            ..Request::default()
        },
    )
    .expect("the new server answers");
    assert!(reply.scanning);
    assert_eq!(reply.roots, [root.join("a")]);
    new.store(true, Ordering::Release);
    let until = Instant::now() + Duration::from_secs(5);
    while file.exists() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = fs::remove_dir_all(&root);
}
