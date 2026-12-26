//! One live index for every program on this computer that wants it. The
//! program holding the index answers searches on a loopback port; others,
//! such as the command line and BitEverything Pro, ask it instead of
//! reading the disk again. The port and a secret are kept in a file only
//! this user can read, and every request must carry the secret.
use crate::{
    index::{Kind, Snapshot},
    report,
    search::Query,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// Where BitEverything keeps its index, its settings and this endpoint,
/// with the copies a Microsoft Store install writes to its own folder.
pub fn places(file: &str, config: bool) -> Vec<PathBuf> {
    let Some(dirs) = directories::ProjectDirs::from("com", "BitEverything", "BitEverything") else {
        return vec![];
    };
    let base = if config {
        dirs.config_dir()
    } else {
        dirs.cache_dir()
    };
    #[allow(unused_mut)]
    let mut all = vec![base.join(file)];
    // The Flathub copy keeps its folders in its own corner of home, where
    // programs outside its sandbox, such as bite and Pro, can find them.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if flatpak().is_none()
        && let Some(home) = directories::BaseDirs::new()
    {
        all.push(sandbox_copy(home.home_dir(), config, file));
    }
    // A packaged app's writes to AppData land in its package folder.
    #[cfg(windows)]
    if let Some((local, package)) = std::env::var_os("LOCALAPPDATA").zip(package()) {
        let local = PathBuf::from(local);
        for (kind, root) in [("Local", local.clone()), ("Roaming", dirs::roaming())] {
            if let Ok(rest) = base.strip_prefix(&root) {
                all.push(package.join(kind).join(rest).join(file));
            }
        }
    }
    all
}

/// Where what the Store version of the app writes to AppData lands.
#[cfg(windows)]
pub(crate) fn package() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
    let name = "LewisSoftwareSolutions.BitEverything_nbhgq1k6a8ygp";
    Some(local.join("Packages").join(name).join("LocalCache"))
}

/// The app's folder in `$XDG_RUNTIME_DIR`, the per-user place on Linux for
/// sockets and other files that last one session. `None` where it is not
/// set, as on Windows and macOS, whose cache folder is already per user.
/// Inside Flatpak it is the app's own folder there, which every copy of the
/// app and the computer outside the sandbox share.
pub fn runtime() -> Option<PathBuf> {
    if cfg!(any(windows, target_os = "macos")) {
        return None;
    }
    runtime_in(
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from),
        flatpak().as_deref(),
    )
}

fn runtime_in(dir: Option<PathBuf>, sandbox: Option<&str>) -> Option<PathBuf> {
    let dir = dir.filter(|d| d.is_absolute() && d.is_dir())?;
    Some(match sandbox {
        Some(id) => dir.join("app").join(id),
        None => dir.join("biteverything"),
    })
}

/// The app's id on Flathub.
pub const FLATPAK_ID: &str = "io.github.lewisjohnvillamor.BitEverything";

/// The app id when this program runs inside a Flatpak sandbox. Flatpak
/// sets `FLATPAK_ID` and writes `/.flatpak-info` in every sandbox.
pub fn flatpak() -> Option<String> {
    if !cfg!(any(target_os = "linux", target_os = "android")) {
        return None;
    }
    static ID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        sandbox_id(std::env::var("FLATPAK_ID").ok(), || {
            fs::read_to_string("/.flatpak-info").ok()
        })
    })
    .clone()
}

fn sandbox_id(variable: Option<String>, info: impl FnOnce() -> Option<String>) -> Option<String> {
    // Only the characters an app id may hold, as it becomes part of a path.
    let valid = |id: &str| {
        !id.is_empty()
            && !id.starts_with('.')
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    if let Some(id) = variable.filter(|id| valid(id)) {
        return Some(id);
    }
    let info = info()?;
    let mut section = "";
    for line in info.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line;
        } else if section == "[Application]"
            && let Some(id) = line.strip_prefix("name=")
        {
            return Some(id.trim().to_owned()).filter(|id| valid(id));
        }
    }
    None
}

/// Where the Flathub copy keeps `file`: Flatpak points each app's cache and
/// settings folders at `~/.var/app/<id>`.
#[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
fn sandbox_copy(home: &Path, config: bool, file: &str) -> PathBuf {
    home.join(".var/app")
        .join(FLATPAK_ID)
        .join(if config { "config" } else { "cache" })
        .join("biteverything")
        .join(file)
}

#[cfg(windows)]
mod dirs {
    pub fn roaming() -> std::path::PathBuf {
        std::env::var_os("APPDATA")
            .map(Into::into)
            .unwrap_or_default()
    }
}

#[derive(Serialize, Deserialize)]
struct Endpoint {
    port: u16,
    token: String,
    pid: u32,
    /// A local socket to ask instead of the port, as the Flatpak copy
    /// writes: its sandbox has a loopback of its own and its own process
    /// numbers, but shares this folder with the computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    socket: Option<PathBuf>,
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Request {
    #[serde(default)]
    pub token: String,
    pub text: String,
    #[serde(default = "fifty")]
    pub limit: usize,
    /// Only inside these folders, when any are given.
    #[serde(default)]
    pub within: Vec<PathBuf>,
    #[serde(default)]
    pub folder: Option<PathBuf>,
    #[serde(default)]
    pub kind: Option<String>,
    /// Whether the asker may search inside files. Matches reveal what a
    /// file holds, so this is asked for, never assumed.
    #[serde(default)]
    pub contents: bool,
    /// A report on a folder in place of a search. A program from before
    /// reports ignores this and answers without one.
    #[serde(default)]
    pub report: Option<Report>,
    /// Whether to answer with close matches, as the window shows them, when
    /// nothing matches. A program from before this ignores it.
    #[serde(default)]
    pub close: bool,
}

/// What a folder holds, from the index alone. See `crate::report`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Report {
    /// Its folders to `depth` levels with totals for each, at most `most`
    /// of them.
    Outline {
        folder: PathBuf,
        depth: usize,
        most: usize,
    },
    /// A survey of its files, naming at most `limit` of each finding.
    Survey { folder: PathBuf, limit: usize },
}

fn fifty() -> usize {
    50
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Hit {
    pub path: PathBuf,
    pub folder: bool,
    pub size: u64,
    /// Unix seconds.
    pub modified: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Reply {
    pub total: usize,
    pub hits: Vec<Hit>,
    /// Files and folders indexed, and whether indexing is still running.
    pub count: usize,
    pub scanning: bool,
    /// The locations the index covers.
    pub roots: Vec<PathBuf>,
    #[serde(default)]
    pub error: Option<String>,
    /// Whether the answering program knows reports: false from one made
    /// before them, which ignores `Request::report`.
    #[serde(default)]
    pub reports: bool,
    /// The report asked for, when one was and the folder is indexed.
    #[serde(default)]
    pub outline: Option<report::Node>,
    #[serde(default)]
    pub survey: Option<report::Survey>,
    /// Nothing matched. These are close matches, which were asked for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub close: bool,
    /// What was searched for to find them, where words had typing mistakes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corrected: Option<String>,
}

pub fn kind(name: &str) -> Option<Kind> {
    Some(match name {
        "folder" => Kind::Folder,
        "document" => Kind::Document,
        "image" => Kind::Image,
        "video" => Kind::Video,
        "audio" => Kind::Audio,
        "archive" => Kind::Archive,
        "code" => Kind::Code,
        _ => return None,
    })
}

/// Search `snapshot` as `request` asks, for another program: at most
/// `ANSWERED` results, and an error when it takes longer than that program
/// waits.
pub fn answer(snapshot: &Arc<Snapshot>, roots: &[PathBuf], request: &Request) -> Reply {
    // A search inside files can meet one that never answers, such as a
    // network file on a server that went away. Give it so long, no more.
    let most = Some(Duration::from_secs(15));
    answer_within(snapshot, roots, request, most, ANSWERED)
}

/// The most results `answer` gives.
pub const ANSWERED: usize = 10_000;

/// The same for a program that searches for itself, with all the time and all
/// the results it asks for.
pub fn answer_whole(snapshot: &Arc<Snapshot>, roots: &[PathBuf], request: &Request) -> Reply {
    answer_within(snapshot, roots, request, None, usize::MAX)
}

fn answer_within(
    snapshot: &Arc<Snapshot>,
    roots: &[PathBuf],
    request: &Request,
    time: Option<Duration>,
    most: usize,
) -> Reply {
    let mut reply = Reply {
        // Only what the asker may see is counted.
        count: if request.within.is_empty() {
            snapshot.count
        } else {
            snapshot.count_within(&request.within)
        },
        scanning: snapshot.scanning,
        roots: roots.to_vec(),
        reports: true,
        ..Reply::default()
    };
    if !request.within.is_empty() {
        // Nor which other locations there are.
        reply
            .roots
            .retain(|r| request.within.iter().any(|w| w.starts_with(r)));
    }
    if let Some(asked) = &request.report {
        let folder = match asked {
            Report::Outline { folder, .. } | Report::Survey { folder, .. } => folder,
        };
        // `..` would compare as inside an allowed folder while naming one
        // outside it.
        let climbs = folder
            .components()
            .any(|c| c == std::path::Component::ParentDir);
        if climbs
            || (!request.within.is_empty() && !request.within.iter().any(|w| folder.starts_with(w)))
        {
            reply.error = Some("that folder is outside the allowed folders".into());
            return reply;
        }
        match asked {
            Report::Outline {
                folder,
                depth,
                most,
            } => {
                reply.outline = report::outline(snapshot, folder, (*depth).min(64)).map(|mut n| {
                    n.limit((*most).min(1_000_000));
                    n
                });
            }
            Report::Survey { folder, limit } => {
                reply.survey = report::survey(snapshot, folder, (*limit).min(10_000));
            }
        }
        return reply;
    }
    let kind = match request.kind.as_deref().map(|k| (k, kind(k))) {
        Some((_, None)) => {
            reply.error = Some("unknown kind".into());
            return reply;
        }
        Some((_, k)) => k,
        None => None,
    };
    let query = Query {
        text: request.text.clone(),
        limit: request.limit.min(most),
        within: request.within.clone(),
        scope: request.folder.clone(),
        kind,
        ..Query::default()
    };
    if let Some(problem) = query.problem() {
        reply.error = Some(problem);
        return reply;
    }
    if query.reads_contents() && !request.contents {
        reply.error = Some("searching inside files was not allowed".into());
        return reply;
    }
    let begun = std::time::Instant::now();
    let late = || time.is_some_and(|t| begun.elapsed() >= t);
    let mut found = query.search(snapshot.clone(), late);
    // While names are still coming, one that matches may yet be among them.
    if request.close && !snapshot.scanning && found.as_ref().is_some_and(|f| f.total == 0) {
        found = query.meant(snapshot.clone(), late).or(found);
    }
    if found.is_none() {
        // What it had is let go of: a part would pass for all there is.
        reply.error = Some("the search took too long. Name a folder or add a filter".into());
    }
    if let Some(found) = found {
        reply.close = found.loose;
        reply.corrected = found.corrected.as_ref().map(|c| c.shown.clone());
        reply.total = found.total;
        for i in 0..found.hits.len() {
            let (_, e) = found.row(i);
            reply.hits.push(Hit {
                path: found.path(i),
                folder: e.kind() == Kind::Folder,
                size: e.size(),
                modified: e.modified(),
            });
        }
    }
    reply
}

// Compare secrets in time that does not depend on where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

fn secret() -> String {
    // Each RandomState is keyed from the system's random source.
    let word = || std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), 0_u8);
    format!(
        "{:016x}{:016x}{:016x}{:016x}",
        word(),
        word(),
        word(),
        word()
    )
}

fn private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut open = fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    open.open(&tmp)?.write_all(bytes)?;
    fs::rename(tmp, path)
}

/// A connection to answer, over the loopback port or a local socket.
trait Line: Read + Write + Send + Sized + 'static {
    fn twin(&self) -> std::io::Result<Self>;
    fn blocking(&self) -> std::io::Result<()>;
    fn wait(&self, limit: Duration) -> std::io::Result<()>;
}

impl Line for TcpStream {
    fn twin(&self) -> std::io::Result<Self> {
        self.try_clone()
    }
    fn blocking(&self) -> std::io::Result<()> {
        self.set_nonblocking(false)
    }
    fn wait(&self, limit: Duration) -> std::io::Result<()> {
        self.set_read_timeout(Some(limit))
    }
}

#[cfg(unix)]
impl Line for std::os::unix::net::UnixStream {
    fn twin(&self) -> std::io::Result<Self> {
        self.try_clone()
    }
    fn blocking(&self) -> std::io::Result<()> {
        self.set_nonblocking(false)
    }
    fn wait(&self, limit: Duration) -> std::io::Result<()> {
        self.set_read_timeout(Some(limit))
    }
}

/// The answering that `serve` began.
pub struct Serving {
    knock: Arc<dyn Fn() + Send + Sync>,
    thread: std::thread::JoinHandle<()>,
}

impl Serving {
    /// Once `stop` is set, wait a moment for the file that says where to ask
    /// to be taken away. A program that ends sooner leaves it and its secret
    /// behind, for whoever has the port next.
    pub fn end(self) {
        let until = std::time::Instant::now() + Duration::from_secs(1);
        (self.knock)();
        while !self.thread.is_finished() && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// Answer searches of `latest` until `stop` is set, and say where in
/// `file`. Returns at once; the answering goes on in the background.
pub fn serve(
    file: PathBuf,
    roots: Vec<PathBuf>,
    latest: Arc<Mutex<Option<Arc<Snapshot>>>>,
    stop: Arc<AtomicBool>,
) -> std::io::Result<Serving> {
    // A Flatpak sandbox without network access has a loopback of its own,
    // which nothing outside it reaches.
    let local = flatpak().and_then(|_| runtime());
    serve_at(file, roots, latest, stop, local)
}

/// As `serve`, answering on a socket in `local` when it is given.
fn serve_at(
    file: PathBuf,
    roots: Vec<PathBuf>,
    latest: Arc<Mutex<Option<Arc<Snapshot>>>>,
    stop: Arc<AtomicBool>,
    local: Option<PathBuf>,
) -> std::io::Result<Serving> {
    let token = secret();
    #[cfg(unix)]
    if let Some(folder) = local {
        use std::os::unix::net::UnixListener;
        fs::create_dir_all(&folder)?;
        // Named after the secret, so that a server started while another
        // stops never takes over or removes the other's socket.
        let socket = folder.join(format!("share-{}.sock", &token[..16]));
        let _ = fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket)?;
        let endpoint = Endpoint {
            port: 0,
            token: token.clone(),
            pid: std::process::id(),
            socket: Some(socket.clone()),
        };
        private(&file, &serde_json::to_vec(&endpoint)?)?;
        let accept = move || listener.accept().map(|(s, _)| s);
        let knock = {
            let socket = socket.clone();
            move || drop(std::os::unix::net::UnixStream::connect(&socket))
        };
        return Ok(listen(
            accept,
            knock,
            file,
            roots,
            latest,
            stop,
            token,
            Some(socket),
        ));
    }
    #[cfg(not(unix))]
    let _ = local;
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
    let endpoint = Endpoint {
        port: listener.local_addr()?.port(),
        token: token.clone(),
        pid: std::process::id(),
        socket: None,
    };
    private(&file, &serde_json::to_vec(&endpoint)?)?;
    let address = listener.local_addr()?;
    let accept = move || listener.accept().map(|(s, _)| s);
    let knock = move || {
        drop(TcpStream::connect_timeout(
            &address,
            Duration::from_millis(500),
        ))
    };
    Ok(listen(
        accept, knock, file, roots, latest, stop, token, None,
    ))
}

// `accept` waits for the next asker however long that takes, so an idle app
// sleeps and a question is heard at once. `knock` ends the wait by asking.
#[allow(clippy::too_many_arguments)]
fn listen<S: Line>(
    mut accept: impl FnMut() -> std::io::Result<S> + Send + 'static,
    knock: impl Fn() + Send + Sync + 'static,
    file: PathBuf,
    roots: Vec<PathBuf>,
    latest: Arc<Mutex<Option<Arc<Snapshot>>>>,
    stop: Arc<AtomicBool>,
    token: String,
    socket: Option<PathBuf>,
) -> Serving {
    let knock: Arc<dyn Fn() + Send + Sync> = Arc::new(knock);
    let again = knock.clone();
    let mine = token.clone();
    let roots = Arc::new(roots);
    let open = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (ended, end) = std::sync::mpsc::channel::<()>();
    let halt = stop.clone();
    std::thread::spawn(move || {
        // Until the thread below is gone, and `ended` with it.
        while end.recv_timeout(Duration::from_millis(500))
            == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        {
            if halt.load(Ordering::Relaxed) {
                again();
            }
        }
    });
    let thread = std::thread::spawn(move || {
        let _ended = ended;
        while !stop.load(Ordering::Relaxed) {
            let Ok(stream) = accept() else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            if stop.load(Ordering::Relaxed) {
                break;
            }
            // A few askers at a time is plenty. More, as someone holding
            // connections open without a word would make, are turned away.
            if open.load(Ordering::Relaxed) >= 32 {
                continue;
            }
            let (latest, roots, token, count) =
                (latest.clone(), roots.clone(), token.clone(), open.clone());
            count.fetch_add(1, Ordering::Relaxed);
            let spawned = std::thread::Builder::new().spawn(move || {
                struct Leave(Arc<std::sync::atomic::AtomicUsize>);
                impl Drop for Leave {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::Relaxed);
                    }
                }
                let _leave = Leave(count);
                let _ = stream.blocking();
                // The secret must come at once; after it, an asker may pause.
                let _ = stream.wait(Duration::from_secs(5));
                let Ok(mut out) = stream.twin() else {
                    return;
                };
                // One request per line, until the asker hangs up.
                for line in BufReader::new(stream.take(1 << 20)).lines() {
                    let Ok(line) = line else { return };
                    let reply = match serde_json::from_str::<Request>(&line) {
                        Ok(r) if same(&r.token, &token) => {
                            let _ = out.wait(Duration::from_secs(30));
                            match latest.lock().unwrap().clone() {
                                Some(s) => answer(&s, &roots, &r),
                                None => answer(
                                    &Arc::new(Snapshot {
                                        scanning: true,
                                        ..Snapshot::default()
                                    }),
                                    &roots,
                                    &r,
                                ),
                            }
                        }
                        // A wrong secret ends the conversation.
                        _ => return,
                    };
                    let Ok(mut bytes) = serde_json::to_vec(&reply) else {
                        return;
                    };
                    bytes.push(b'\n');
                    if out.write_all(&bytes).is_err() {
                        return;
                    }
                }
            });
            if spawned.is_err() {
                open.fetch_sub(1, Ordering::Relaxed);
            }
        }
        if let Some(socket) = socket {
            let _ = fs::remove_file(socket);
        }
        // Leave the endpoint to whoever wrote it last. Another server of the
        // same program, as a change of settings starts, has its own secret.
        if fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice::<Endpoint>(&b).ok())
            .is_some_and(|e| e.token == mine)
        {
            let _ = fs::remove_file(&file);
        }
    });
    Serving { knock, thread }
}

/// Ask whichever program holds the live index, if one does.
pub fn ask(request: &Request) -> Option<Reply> {
    places("share.json", false)
        .into_iter()
        .find_map(|file| ask_at(&file, request))
}

// Whether the process `pid` is still running. A port whose program has
// gone could be taken by anyone on this computer, who would then be sent
// the question; so a dead program's endpoint is not even tried.
fn alive(pid: u32) -> bool {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    return Path::new("/proc").join(pid.to_string()).exists();
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn kill(pid: i32, signal: i32) -> i32;
        }
        let Ok(pid) = i32::try_from(pid) else {
            return false;
        };
        // Signal 0 only asks. Permission denied still means it exists.
        return unsafe { kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(1);
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::Threading::{
                GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        };
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            // Access denied means it exists; anything else, that it does not.
            return std::io::Error::last_os_error().raw_os_error() == Some(5);
        }
        let mut code = 0;
        let ok = unsafe { GetExitCodeProcess(handle, &mut code) } != 0;
        unsafe { CloseHandle(handle) };
        // STILL_ACTIVE
        return ok && code == 259;
    }
    #[allow(unreachable_code)]
    true
}

/// Ask the program whose endpoint `file` names.
pub fn ask_at(file: &Path, request: &Request) -> Option<Reply> {
    let endpoint: Endpoint = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
    // Whether `file` still names the endpoint that was read, rather than
    // one another program has written meanwhile.
    let unchanged = || {
        fs::read(file)
            .ok()
            .and_then(|b| serde_json::from_slice::<Endpoint>(&b).ok())
            .is_some_and(|now| now.token == endpoint.token)
    };
    // A socket in a folder of this user's own. Its process number may be
    // one of another sandbox, so it is not looked up.
    #[cfg(unix)]
    if let Some(socket) = &endpoint.socket {
        let stream = match std::os::unix::net::UnixStream::connect(socket) {
            Ok(stream) => stream,
            Err(e) => {
                use std::io::ErrorKind::{ConnectionRefused, NotFound};
                if matches!(e.kind(), ConnectionRefused | NotFound) && unchanged() {
                    let _ = fs::remove_file(file);
                }
                return None;
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .ok()?;
        return talk(stream, request, &endpoint.token);
    }
    if !alive(endpoint.pid) {
        let _ = fs::remove_file(file);
        return None;
    }
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, endpoint.port));
    let connect = |wait| TcpStream::connect_timeout(&address, Duration::from_millis(wait));
    // Windows retries a refused connection for about a second before it
    // says so, so a quick attempt that runs out of time asks once more.
    let attempt = match connect(300) {
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => connect(3000),
        other => other,
    };
    let stream = match attempt {
        Ok(stream) => stream,
        Err(e) => {
            // Nothing listens there: the program that wrote the file was
            // stopped without the chance to take it away. Do it for it,
            // unless another has written its own meanwhile.
            if e.kind() == std::io::ErrorKind::ConnectionRefused && unchanged() {
                let _ = fs::remove_file(file);
            }
            return None;
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .ok()?;
    talk(stream, request, &endpoint.token)
}

/// Send `request` with the secret, and read the reply.
fn talk(mut stream: impl Read + Write, request: &Request, token: &str) -> Option<Reply> {
    let mut request = request.clone();
    request.token = token.to_owned();
    let mut bytes = serde_json::to_vec(&request).ok()?;
    bytes.push(b'\n');
    stream.write_all(&bytes).ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    serde_json::from_str(&line).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Directory;

    #[test]
    fn the_sandbox_is_known_by_its_variable_or_its_info_file() {
        let none = || None;
        assert_eq!(sandbox_id(None, none), None);
        assert_eq!(
            sandbox_id(Some("org.example.App".into()), none).as_deref(),
            Some("org.example.App")
        );
        let info =
            "[Application]\nname=org.example.App\nruntime=runtime/x\n\n[Instance]\nname=other\n";
        assert_eq!(
            sandbox_id(None, || Some(info.into())).as_deref(),
            Some("org.example.App")
        );
        assert_eq!(
            sandbox_id(Some(String::new()), || Some(info.into())).as_deref(),
            Some("org.example.App")
        );
        // Nothing that could step out of the folder it names.
        assert_eq!(sandbox_id(Some("../../etc".into()), none), None);
        assert_eq!(
            sandbox_id(None, || Some("[Application]\nname=a/b\n".into())),
            None
        );
        assert_eq!(
            sandbox_id(None, || Some("[Instance]\nname=a\n".into())),
            None
        );
    }

    #[test]
    fn sockets_go_to_the_folder_the_sandbox_shares() {
        let dir = std::env::temp_dir();
        assert_eq!(
            runtime_in(Some(dir.clone()), None),
            Some(dir.join("biteverything"))
        );
        assert_eq!(
            runtime_in(Some(dir.clone()), Some("org.example.App")),
            Some(dir.join("app/org.example.App"))
        );
        assert_eq!(runtime_in(None, Some("org.example.App")), None);
        assert_eq!(runtime_in(Some("relative".into()), None), None);
    }

    #[test]
    fn the_flathub_copy_is_found_in_its_own_folder() {
        let home = Path::new("/home/a");
        assert_eq!(
            sandbox_copy(home, false, "share.json"),
            Path::new(
                "/home/a/.var/app/io.github.lewisjohnvillamor.BitEverything/cache/biteverything/share.json"
            )
        );
        assert_eq!(
            sandbox_copy(home, true, "settings.json"),
            Path::new(
                "/home/a/.var/app/io.github.lewisjohnvillamor.BitEverything/config/biteverything/settings.json"
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_sandboxed_index_answers_on_a_local_socket() {
        let folder = std::env::temp_dir().join(format!("bit-local-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let file = folder.join("share.json");
        let stop = Arc::new(AtomicBool::new(false));
        let latest = Arc::new(Mutex::new(Some(Arc::new(Snapshot::default()))));
        let roots = vec![PathBuf::from("/home/a")];
        let local = folder.join("run");
        serve_at(
            file.clone(),
            roots.clone(),
            latest,
            stop.clone(),
            Some(local.clone()),
        )
        .unwrap();
        let endpoint: Endpoint = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        let socket = endpoint.socket.clone().expect("a socket");
        assert!(socket.starts_with(&local));
        assert_eq!(endpoint.port, 0);
        let reply = ask_at(&file, &Request::default()).expect("an answer");
        assert_eq!(reply.roots, roots);
        assert!(!reply.scanning);
        // A wrong secret is not answered.
        let mut bad = std::os::unix::net::UnixStream::connect(&socket).unwrap();
        bad.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        bad.write_all(b"{\"token\":\"x\",\"text\":\"a\"}\n")
            .unwrap();
        let mut line = String::new();
        let _ = BufReader::new(bad).read_line(&mut line);
        assert!(line.is_empty());
        // Once the server stops, its socket and endpoint go.
        stop.store(true, Ordering::Relaxed);
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while (file.exists() || socket.exists()) && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!file.exists() && !socket.exists());
        assert!(ask_at(&file, &Request::default()).is_none());
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn what_ends_leaves_no_endpoint_behind() {
        let folder = std::env::temp_dir().join(format!("bit-ends-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let file = folder.join("share.json");
        // More than once, since it was a matter of timing.
        for _ in 0..10 {
            let stop = Arc::new(AtomicBool::new(false));
            let serving = serve_at(file.clone(), vec![], Arc::default(), stop.clone(), None);
            assert!(file.exists());
            stop.store(true, Ordering::Relaxed);
            serving.unwrap().end();
            assert!(!file.exists());
        }
        let _ = fs::remove_dir_all(&folder);
    }

    #[cfg(unix)]
    #[test]
    fn a_socket_nobody_answers_is_forgotten() {
        let folder = std::env::temp_dir().join(format!("bit-gone-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("share.json");
        let endpoint = Endpoint {
            port: 0,
            token: "t".into(),
            // A process number of another sandbox, never looked up.
            pid: u32::MAX,
            socket: Some(folder.join("share-gone.sock")),
        };
        fs::write(&file, serde_json::to_vec(&endpoint).unwrap()).unwrap();
        assert!(ask_at(&file, &Request::default()).is_none());
        assert!(!file.exists());
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_search_that_ran_out_of_time_says_so() {
        let mut dir = Directory::new(Arc::from(Path::new("/home/me")));
        for i in 0..ANSWERED + 5 {
            dir.push(&format!("note {i}.txt"), false, 1, 1);
        }
        let data = Arc::new(Snapshot::from_dirs(vec![dir]));
        let request = Request {
            text: "note".into(),
            limit: 50_000,
            ..Request::default()
        };
        let late = answer_within(&data, &[], &request, Some(Duration::ZERO), ANSWERED);
        assert!(late.error.is_some_and(|e| e.contains("too long")));
        assert!(late.total == 0 && late.hits.is_empty());
        // Nor is there an end to what a program finds for itself.
        for (reply, listed) in [
            (answer(&data, &[], &request), ANSWERED),
            (answer_whole(&data, &[], &request), ANSWERED + 5),
        ] {
            assert!(reply.error.is_none());
            assert_eq!((reply.total, reply.hits.len()), (ANSWERED + 5, listed));
        }
    }

    #[test]
    fn close_matches_come_only_when_asked_for() {
        let mut dir = Directory::new(Arc::from(Path::new("/home/me/Atlas")));
        dir.push("README.md", false, 1, 1);
        dir.push("atlas.txt", false, 1, 1);
        let data = Arc::new(Snapshot::from_dirs(vec![dir]));
        let ask = |text: &str, close| {
            let request = Request {
                text: text.into(),
                limit: 10,
                close,
                ..Request::default()
            };
            answer(&data, &[], &request)
        };
        let close = ask("atlas readme", true);
        assert_eq!((close.total, close.hits.len(), close.close), (1, 1, true));
        let none = ask("atlas readme", false);
        assert_eq!((none.total, none.close), (0, false));
        assert_eq!(close.corrected, None);
        let near = ask("raedme", true);
        assert_eq!((near.total, near.close), (1, true));
        assert_eq!(near.corrected.as_deref(), Some("readme"));
        assert_eq!(ask("raedme", false).total, 0);
        // The folder it is in counts as well.
        let folder = ask("atals readme", true);
        assert_eq!((folder.total, folder.close), (1, true));
        assert_eq!(folder.corrected.as_deref(), Some("atlas readme"));
        let found = ask("readme", true);
        assert_eq!((found.total, found.close), (1, false));
        let none = ask("atlas budget", true);
        assert_eq!((none.total, none.close), (0, false));
        // Another program sees nothing new unless there is something to say,
        // and what one from before says or asks is understood.
        let text = serde_json::to_string(&found).unwrap();
        assert!(!text.contains("close") && !text.contains("corrected"));
        assert!(!serde_json::from_str::<Reply>(&text).unwrap().close);
        let old = serde_json::from_str::<Request>(r#"{"text":"x"}"#).unwrap();
        assert!(!old.close);
    }
}
