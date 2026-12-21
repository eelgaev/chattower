mod api;
mod assets;
mod auth;
mod client;
mod dns;
mod files;
mod hooks;
mod http;
mod ical;
mod calendar;
mod caldav;
mod live;
mod llm;
mod mail;
mod passkeys;
mod options;
mod pool;
mod programs;
mod repos;
mod saml;
mod os;
mod sandbox;
mod scan;
mod store;
mod tools;
mod totp;
mod xml;

use crate::os::{DirBuilderExt, PermissionsExt};
use std::{collections::HashSet, net::SocketAddr, sync::{Arc, Mutex}, time::Duration};
use tokio::{net::TcpSocket, sync::{Semaphore, SemaphorePermit}};
use tokio_rustls::{rustls::{self, pki_types::{pem::PemObject, CertificateDer}}, TlsConnector};

/// Everything the requests share. The semaphores are what keeps the pool from being overbooked.
pub struct App {
    store: store::Store,
    tls: TlsConnector,
    chats: Semaphore,
    line: Semaphore,
    room: Semaphore,
    lists: Semaphore,
    logins: Semaphore,
    /// People without an account who read a shared chat. They take turns, so that slow ones can't use up `room`.
    strangers: Semaphore,
    /// Forms that sign-in services send back, read one at a time: anybody can post them, and the room for a body is
    /// taken before it arrives, so slow ones could otherwise use up `room`.
    forms: Semaphore,
    partial: Semaphore,
    uploads: Semaphore,
    fast: Semaphore,
    /// Programs that models write, and programs that are used like models, which need a few hundred MB each time.
    code: Semaphore,
    programs: Semaphore,
    /// Who has a place in `code` or `programs`, or waits for one.
    coding: Mutex<HashSet<i64>>,
    running: Mutex<HashSet<i64>>,
    repos: repos::State,
    /// Complete path of the data folder.
    data: String,
    infos: llm::Cache,
    answering: Mutex<HashSet<i64>>,
    /// Replies that run, and the browsers that follow them.
    replies: live::Replies,
    /// Replies that wait for files from a browser, by a secret name.
    feeds: Mutex<std::collections::HashMap<String, files::Wanted>>,
    meaning: tools::meaning::State,
    /// When the image server was asked last what it can do.
    looked: Mutex<Option<tokio::time::Instant>>,
    hooks: hooks::State,
    calendars: calendar::State,
}

/// A place in `App::code` or `App::programs`. Each user has only one, so that nobody can take them all.
struct Turn { who: &'static Mutex<HashSet<i64>>, user: i64, permit: Option<SemaphorePermit<'static>> }
impl Drop for Turn { fn drop(&mut self) { self.permit = None; self.who.lock().unwrap().remove(&self.user); } }
impl Turn {
    async fn wait(who: &'static Mutex<HashSet<i64>>, places: &'static Semaphore, user: i64) -> Turn {
        while !who.lock().unwrap().insert(user) { tokio::time::sleep(Duration::from_millis(100)).await }
        let mut t = Turn { who, user, permit: None };
        t.permit = places.acquire().await.ok();
        t
    }
}

impl App {
    async fn turn(&'static self, user: i64) -> Turn { Turn::wait(&self.coding, &self.code, user).await }
    async fn program(&'static self, user: i64) -> Turn { Turn::wait(&self.running, &self.programs, user).await }

    fn new(store: store::Store, tls: TlsConnector, limits: &pool::Limits, data: &str) -> App { App {
        store,
        tls,
        chats: Semaphore::new(limits.chats),
        line: Semaphore::new(limits.line),
        room: Semaphore::new(limits.room_kb),
        lists: Semaphore::new(limits.lists),
        logins: Semaphore::new(pool::MAX_LOGINS),
        strangers: Semaphore::new(limits.room_kb / 256),
        forms: Semaphore::new(1),
        partial: Semaphore::new(limits.partial),
        uploads: Semaphore::new(limits.uploads),
        fast: Semaphore::new(limits.fast),
        code: Semaphore::new(limits.code),
        programs: Semaphore::new(limits.programs),
        coding: Mutex::default(),
        running: Mutex::default(),
        repos: repos::State::default(),
        // Absolute, but without following links: the folders suggested from it are saved, and must stay right when
        // the link changes, as when systemd's DynamicUser= is turned off and the data moves out of /var/lib/private.
        data: std::path::absolute(data).map_or(data.to_owned(), |p| p.display().to_string()),
        infos: Mutex::default(),
        answering: Mutex::default(),
        replies: live::Replies::default(),
        feeds: Mutex::default(),
        meaning: tools::meaning::State::default(),
        looked: Mutex::default(),
        hooks: hooks::State::default(),
        calendars: calendar::State::default(),
    } }
}

// `ring` is marked deprecated for lacking post-quantum algorithms; we use it because it is small.
#[allow(deprecated)]
fn tls(trust_cert: Option<&str>) -> Result<TlsConnector, String> {
    let mut roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    if let Some(path) = trust_cert {
        let certs = CertificateDer::pem_file_iter(path).map_err(|e| format!("{path}: {e}"))?;
        for c in certs { roots.add(c.map_err(|e| format!("{path}: {e}"))?).map_err(|e| format!("{path}: {e}"))? }
    }
    let mut cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions().map_err(|e| e.to_string())?
        .with_root_certificates(roots).with_no_client_auth();
    cfg.resumption = rustls::client::Resumption::in_memory_sessions(8);
    Ok(TlsConnector::from(Arc::new(cfg)))
}

fn main() {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--inside") { eprintln!("bwrap: inside: {}", sandbox::inside(args)); std::process::exit(1) }
    let o = match options::parse(std::env::args().skip(1)) {
        Ok(o) => o,
        Err((text, false)) => return print!("{text}"),
        Err((text, true)) => { eprintln!("error: {text}"); std::process::exit(2) }
    };
    if let Err(e) = start(o) { eprintln!("error: {e}"); std::process::exit(1) }
}

fn start(options::Options { listen, data, trust_cert, memory, database }: options::Options) -> Result<(), String> {
    pool::resize(memory, database.is_some())?;
    let limits = pool::Limits::new(memory, open_files());
    // The database holds API keys, so a new data folder is private to this user.
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&data).map_err(|e| format!("{data}: {e}"))?;
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().max_blocking_threads(1).build().map_err(|e| e.to_string())?;
    let store = match &database {
        Some(file) => rt.block_on(store::Store::mysql(&secret(file)?, limits.database)),
        None => rt.block_on(store::Store::sqlite(&format!("{data}/chattower.db"), memory)),
    }.map_err(|e| e.to_string())?;
    let app: &'static App = Box::leak(Box::new(App::new(store, tls(trust_cert.as_deref())?, &limits, &data)));
    rt.block_on(async {
        // Stops at once when asked to, also as the first process in a container, where nothing stops it by default.
        tokio::select! {
            r = serve(app, listen, limits.conns, memory) => r.map_err(|e| format!("{listen}: {e}")),
            why = stopped() => { eprintln!("stopping: {why}"); Ok(()) }
        }
    })
}

/// SIGTERM from systemd, Podman or Docker, or Ctrl+C.
#[cfg(unix)]
async fn stopped() -> &'static str {
    use tokio::signal::unix::{signal, SignalKind};
    let (Ok(mut term), Ok(mut int)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) else { return std::future::pending().await };
    tokio::select! { _ = term.recv() => "SIGTERM", _ = int.recv() => "SIGINT" }
}

/// Ctrl+C, or the service manager stopping it.
#[cfg(windows)]
async fn stopped() -> &'static str { match tokio::signal::ctrl_c().await { Ok(()) => "Ctrl+C", Err(_) => std::future::pending().await } }

/// Reads a file that contains a password.
fn secret(file: &str) -> Result<String, String> {
    let wrong = |e: std::io::Error| format!("{file}: {e}");
    let others = std::fs::metadata(file).map_err(wrong)?.permissions().mode() & 0o077;
    if others != 0 { return Err(format!("{file} contains a password, but other accounts on this computer can open it. Run: chmod 600 {file}")) }
    Ok(std::fs::read_to_string(file).map_err(wrong)?.trim().to_owned())
}

/// Windows has no such limit for connections.
#[cfg(windows)]
fn open_files() -> u64 { 16384 }

/// Raises the number of files and connections we may open as far as Linux lets us.
#[cfg(unix)]
fn open_files() -> u64 {
    let mut l = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: both calls only use the struct they are given.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) != 0 { return 1024 }
        let before = l.rlim_cur;
        // macOS says there is no limit, but refuses more than this.
        #[cfg(target_vendor = "apple")]
        {
            let (mut most, mut len): (libc::c_int, usize) = (0, std::mem::size_of::<libc::c_int>());
            if libc::sysctlbyname(c"kern.maxfilesperproc".as_ptr(), (&raw mut most).cast(), &mut len, std::ptr::null_mut(), 0) == 0 && most > 0 { l.rlim_max = l.rlim_max.min(most as libc::rlim_t) }
        }
        l.rlim_cur = l.rlim_max;
        if libc::setrlimit(libc::RLIMIT_NOFILE, &l) != 0 { l.rlim_cur = before }
    }
    #[allow(clippy::unnecessary_cast)] // 32 bits on some computers
    { l.rlim_cur as u64 }
}

async fn serve(app: &'static App, listen: SocketAddr, conns: usize, memory: Option<u64>) -> std::io::Result<()> {
    let sock = if listen.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
    sock.set_reuseaddr(true)?;
    // Connections inherit these; the kernel's default buffers are far larger than we need.
    sock.set_recv_buffer_size(8 * 1024)?;
    sock.set_send_buffer_size(16 * 1024)?;
    sock.bind(listen)?;
    let l = sock.listen(4096)?;
    println!("listening on http://{listen}, {}", memory.map_or("without a memory limit".into(), |mb| format!("using at most {mb} MB of memory")));
    tokio::spawn(async move {
        loop {
            if let Err(e) = api::tidy(app).await { eprintln!("error: cleaning up: {e:?}") }
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
    });
    tokio::spawn(async { loop { tokio::time::sleep(Duration::from_secs(5)).await; pool::trim_idle() } });
    tokio::spawn(tools::meaning::run(app));
    tokio::spawn(hooks::run(app));
    tokio::spawn(repos::resume(app, None));
    let conns: &'static Semaphore = Box::leak(Box::new(Semaphore::new(conns)));
    loop {
        let Ok(slot) = conns.acquire().await else { return Ok(()) };
        let s = match l.accept().await {
            Ok((s, _)) => s,
            Err(e) => { eprintln!("error: accept: {e}"); tokio::time::sleep(Duration::from_millis(50)).await; continue }
        };
        pool::trim();
        tokio::spawn(async move {
            let _ = s.set_nodelay(true);
            let mut c = http::Conn::new(s);
            // Each step has its own memory and gives it back, because up to 128 of these wait for something at the same time.
            let r = Box::pin(c.read_request(&app.partial, conns)).await;
            let done = match r { Ok(r) => Box::pin(api::handle(app, &mut c, r)).await, Err(e) => Err(e) };
            if let Err(e) = done { Box::pin(c.fail(e)).await }
            Box::pin(c.finish()).await;
            drop(slot);
        });
    }
}
