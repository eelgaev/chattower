//! The git repositories of projects: only the newest version of one branch or tag, as git packs it. Git itself runs in the
//! sandbox, without a network. What it wants to load goes through a gate of ours, which leads to this one repository,
//! only lets it read, adds the key on the way, and counts the bytes. So git never sees the key, and nobody can push.

use crate::{auth, client::{self, err, Call, Error, Url}, sandbox::{self, Caged, Doors, Plan}, store::{self, Repo}, App};
use crate::os::OpenOptionsExt;
use std::{fs, io::{BufRead, BufReader, Read}, path::{Path, PathBuf}, sync::{atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, Arc, Mutex}, time::Duration};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}, sync::Notify, time::timeout};

/// The permission.
pub const GIT: &str = "git";
/// Repositories in one project.
pub const MOST: usize = 20;
/// Longest time for loading one.
const LONGEST: Duration = Duration::from_secs(30 * 60);
/// A server that says nothing for so long is gone. At first it only has to say what it has, which is quick.
const SILENCE: Duration = Duration::from_secs(120);
const FIRST: Duration = Duration::from_secs(30);
/// How many may wait to be loaded: of one user, and of all. Others stay marked as new, and come when there is place.
const WAITING: (usize, usize) = (2 * MOST, 120);
/// Longest name of a branch or tag, in bytes. Servers can send any, and nobody calls a branch like that.
const NAME: usize = 250;
/// Longest time for reading something.
const READING: Duration = Duration::from_secs(20);

pub struct Storage { dir: PathBuf, max: u64, limit: u64, /// Repositories may be in the network of this computer.
    local: bool }

/// `None` while an admin hasn't switched this on.
pub async fn storage(app: &App) -> store::Result<Option<Storage>> { Ok(if app.store.setting("git").await?.as_deref() == Some("1") { Some(place(app).await?) } else { None }) }

async fn place(app: &App) -> store::Result<Storage> {
    let mb = async |k, or: u64| Ok::<u64, store::Error>(app.store.setting(k).await?.and_then(|v| v.parse().ok()).unwrap_or(or) << 20);
    Ok(Storage { dir: app.store.setting("git_path").await?.unwrap_or_default().into(), max: mb("git_mb", MAX_MB).await?, limit: mb("git_user_mb", USER_MB).await?, local: app.store.setting("git_local").await?.as_deref() == Some("1") })
}
pub const MAX_MB: u64 = 500;
pub const USER_MB: u64 = 2000;

impl Storage {
    /// Ids come from the database, where only `add` puts them, so they are safe as names.
    fn folder(&self, id: &str) -> PathBuf { self.dir.join(id) }
}

/// What is being loaded, one after the other, and what waits for it.
#[derive(Default)]
pub struct State(Mutex<Line>);
#[derive(Default)]
struct Line { all: Vec<Arc<Work>>, /// Somebody is working on it.
    runs: bool, /// Who had a turn, the latest at the end.
    served: Vec<i64> }
struct Work { id: String, user: i64, to: To, bytes: AtomicU64, stop: Notify, busy: AtomicBool }

impl Line {
    fn add(&mut self, id: &str, user: i64, to: To) -> bool {
        if self.all.iter().any(|w| w.id == id) || self.all.len() >= WAITING.1 || self.all.iter().filter(|w| w.user == user).count() >= WAITING.0 { return false }
        self.all.push(Arc::new(Work { id: id.into(), user, to, bytes: AtomicU64::new(0), stop: Notify::new(), busy: AtomicBool::new(false) }));
        true
    }
    /// Users take turns, so that many slow ones of one user don't keep the others waiting.
    fn next(&mut self) -> Option<Arc<Work>> {
        let w = self.all.iter().min_by_key(|w| self.served.iter().position(|u| *u == w.user).map_or(0, |i| i + 1))?.clone();
        self.served.retain(|u| *u != w.user);
        if self.served.len() >= WAITING.1 { self.served.remove(0); }
        self.served.push(w.user);
        w.busy.store(true, Relaxed);
        Some(w)
    }
}

impl State {
    /// How many bytes have arrived, if this one is being loaded.
    pub fn loading(&self, id: &str) -> Option<u64> { self.0.lock().unwrap().all.iter().find(|w| w.id == id).map(|w| w.bytes.load(Relaxed)) }
    pub fn stop(&self, id: &str) { self.0.lock().unwrap().all.retain(|w| w.id != id || { let busy = w.busy.load(Relaxed); if busy { w.stop.notify_one() } busy }) }
    /// Whether somebody else is waiting.
    fn others(&self, user: i64) -> bool { self.0.lock().unwrap().all.iter().any(|w| w.user != user) }
    /// Waits until nothing in the list is being loaded any more.
    pub async fn idle(&self, ids: &[String]) { while ids.iter().any(|i| self.loading(i).is_some()) { tokio::time::sleep(Duration::from_millis(100)).await } }
}

#[derive(Clone, Debug, PartialEq)]
pub enum To {
    /// The newest version of where it is, or of its main branch if it is new.
    Newest,
    /// Another branch or tag, by its full name. Other chats see it too.
    Switch(String),
    /// Also this one, but it stays where it is.
    Also(String),
    /// Only the names of its branches and tags.
    Names,
}

/// Reads the address that a user entered. Returns it without what doesn't matter, and how to call the repository.
pub fn address(s: &str) -> Option<(String, String)> {
    let s = s.trim().trim_end_matches('/');
    let u = Url::parse(s)?;
    if s.len() > 500 || s.contains('?') { return None }
    let name = u.path.rsplit('/').next()?.trim_end_matches(".git");
    let name: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '-' }).take(60).collect();
    let name = name.trim_start_matches(['.', '-']);
    (!name.is_empty()).then(|| (s.into(), name.into()))
}

/// Adds a repository to a project, and begins to load it.
pub async fn add(app: &'static App, user: i64, project: i64, url: String, name: String, secret: String) -> store::Result<Result<Repo, &'static str>> {
    let mut r = Repo { id: auth::new_token(), name, url, secret, ..Repo::default() };
    Ok(match app.store.add_repo(user, project, &r, MOST).await? {
        Ok(name) => { r.name = name; begin(app, user, &r.id, To::Newest); Ok(r) }
        Err(e) => Err(e),
    })
}

/// Loads in the background. `false` if this repository is being loaded already, or too many are waiting.
pub fn begin(app: &'static App, user: i64, id: &str, to: To) -> bool {
    let mut line = app.repos.0.lock().unwrap();
    if !line.add(id, user, to) { return false }
    if !std::mem::replace(&mut line.runs, true) { tokio::spawn(work_off(app)); }
    true
}

/// One after the other, until nothing is left.
async fn work_off(app: &'static App) {
    let mut before = None;
    loop {
        let next = app.repos.0.lock().unwrap().next();
        if let Some(w) = next {
            if let Err(e) = Box::pin(sync(app, &w)).await { eprintln!("error: git: {e}") }
            app.repos.0.lock().unwrap().all.retain(|o| o.id != w.id);
            continue;
        }
        // Those that had no place in the line. If it's the same as before, something is wrong with it.
        let first = resume(app, before.as_deref()).await;
        let mut line = app.repos.0.lock().unwrap();
        if line.all.is_empty() { (line.runs, line.served) = (false, Vec::new()); return }
        before = first;
    }
}

/// Goes on with what was interrupted when the app ended, or had to wait. Returns the first one, and does nothing if that is `before`.
pub async fn resume(app: &'static App, before: Option<&str>) -> Option<String> {
    if !matches!(storage(app).await, Ok(Some(_))) { return None }
    let new = app.store.new_repos().await.unwrap_or_default();
    let first = new.first()?.1.clone();
    if before != Some(&first) { for (user, id) in new { begin(app, user, &id, To::Newest); } }
    Some(first)
}

async fn sync(app: &'static App, work: &Work) -> store::Result<()> {
    let Some(st) = storage(app).await? else { return Ok(()) };
    let (folder, to) = (st.folder(&work.id), &work.to);
    let done = tokio::select! {
        d = async {
            // It needs as much memory as a list of models, and leaves room for one of those.
            let _memory = app.lists.acquire().await;
            // It may have moved while this one waited.
            let Some(r) = app.store.repo_now(&work.id).await? else { return Ok(None) };
            let used = app.store.repos_size(work.user).await?.max(0) as u64;
            let left = if st.limit == 0 { u64::MAX } else { st.limit.saturating_sub(used) };
            let done = tokio::select! { d = Box::pin(load(app, &st, &r, to, work, left)) => d, e = watch(app, &folder, &st, work) => Err(e) };
            Ok::<_, store::Error>(Some((r, done)))
        } => d?,
        () = work.stop.notified() => None,
    };
    let Some((mut r, done)) = done else {
        // It was deleted, maybe just before its folder was made.
        if app.store.repo_now(&work.id).await?.is_none() { let _ = fs::remove_dir_all(folder); }
        return Ok(());
    };
    r.size = size(&folder) as i64;
    match done {
        Ok(None) => {}
        Ok(Some((at, head, dated))) => { if !matches!(to, To::Also(_)) || at == r.at { (r.at, r.head, r.dated, r.synced) = (at, head, dated, crate::api::now()) } r.error.clear() }
        // The rest is still there, so this only matters to whoever asked.
        Err(_) if matches!(to, To::Also(_) | To::Names) => {}
        Err(Error { code, detail }) => r.error = format!("{code} {}", detail.chars().take(300).collect::<String>()),
    }
    // Somebody may have deleted it meanwhile.
    if !app.store.repo_synced(&r).await? { let _ = fs::remove_dir_all(folder); }
    Ok(())
}

/// Ends when it takes too long or too much: 5 minutes, or 2 if others wait, and more only for as long as enough arrives.
async fn watch(app: &App, folder: &Path, st: &Storage, work: &Work) -> Error {
    let start = tokio::time::Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let enough = Duration::from_secs(if app.repos.others(work.user) { 120 } else { 300 } + work.bytes.load(Relaxed) / (100 << 10));
        if start.elapsed() > enough.min(LONGEST) { return Error { code: "server_timeout", detail: "it took too long".into() } }
        // The gate counts what comes in. This is for whatever git makes of it.
        if size(folder) > 4 * st.max + (64 << 20) { return Error { code: "git_too_large", detail: format!("{} MB", st.max >> 20) } }
    }
}

/// The names of all branches and tags, then one of them without its history. An old copy with many packs makes place for a new one,
/// which always has the branch where the repository is.
const SCRIPT: &str = r#"set -e
cd /repo
rm -rf new old git/objects/pack/tmp_*
(ulimit -f 16384; git ls-remote --symref "$1" HEAD 'refs/heads/*' 'refs/tags/*' > names.new)
mv names.new names
[ "$3" != names ] || exit 0
at=$2
[ -n "$at" ] || at=$(sed -n 's/^ref: \(.*\)	HEAD$/\1/p' names)
case "$at" in refs/*) ;; *) exit 3;; esac
to=git keep= show=$at
if [ ! -d git ] || [ "$(ls git/objects/pack | grep -c 'pack$')" -ge 10 ]; then to=new; git init -q --bare --template= new; [ "$3" != also ] || { keep="+$4:$4" show=$4; }; fi
git --git-dir=$to fetch -q --depth 1 --no-tags --no-write-fetch-head "$1" "+$at:$at" ${keep:+"$keep"}
printf '%s ' "$show"
git --git-dir=$to log -1 --format='%H %ct' "$show"
[ "$3" = also ] || git --git-dir=$to for-each-ref --format='delete %(refname)' | grep -vxF "delete $at" | git --git-dir=$to update-ref --stdin
if [ $to = new ]; then [ ! -d git ] || mv git old; mv new git; rm -rf old; fi
"#;

/// The same for everything that git does here: nothing from outside of the repository changes it, and it gets along with little memory.
const SETTINGS: &[(&str, &str)] = &[
    ("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_CONFIG_GLOBAL", "/dev/null"), ("GIT_TERMINAL_PROMPT", "0"), ("GIT_ALLOW_PROTOCOL", "http"), ("GIT_NO_LAZY_FETCH", "1"), ("GIT_OPTIONAL_LOCKS", "0"), ("GIT_LITERAL_PATHSPECS", "1"), ("GIT_PAGER", "cat"), ("GIT_CONFIG_COUNT", "11"),
    ("GIT_CONFIG_KEY_0", "protocol.version"), ("GIT_CONFIG_VALUE_0", "2"), ("GIT_CONFIG_KEY_1", "pack.threads"), ("GIT_CONFIG_VALUE_1", "2"), ("GIT_CONFIG_KEY_2", "core.deltaBaseCacheLimit"), ("GIT_CONFIG_VALUE_2", "16m"),
    ("GIT_CONFIG_KEY_3", "core.bigFileThreshold"), ("GIT_CONFIG_VALUE_3", "16m"), ("GIT_CONFIG_KEY_4", "fetch.unpackLimit"), ("GIT_CONFIG_VALUE_4", "1"), ("GIT_CONFIG_KEY_5", "gc.auto"), ("GIT_CONFIG_VALUE_5", "0"),
    ("GIT_CONFIG_KEY_6", "maintenance.auto"), ("GIT_CONFIG_VALUE_6", "false"), ("GIT_CONFIG_KEY_7", "core.packedGitWindowSize"), ("GIT_CONFIG_VALUE_7", "16m"), ("GIT_CONFIG_KEY_8", "core.packedGitLimit"), ("GIT_CONFIG_VALUE_8", "128m"),
    ("GIT_CONFIG_KEY_9", "core.quotePath"), ("GIT_CONFIG_VALUE_9", "false"), ("GIT_CONFIG_KEY_10", "grep.threads"), ("GIT_CONFIG_VALUE_10", "2"),
];

/// Returns the full name of the branch or tag, its commit, and when that was made.
async fn load(app: &'static App, st: &Storage, r: &Repo, to: &To, work: &Work, left: u64) -> client::Result<Option<(String, String, i64)>> {
    let folder = st.folder(&r.id);
    fs::create_dir_all(&folder).map_err(failed)?;
    let here = format!("http://127.0.0.1:{}/repo", sandbox::PORT);
    let (at, what) = match to { To::Newest => (r.at.as_str(), "only"), To::Switch(a) => (a.as_str(), "only"), To::Also(a) => (a.as_str(), "also"), To::Names => ("", "names") };
    let mut run = sandbox::start(&Plan { folder: Some((text(&folder)?, "/repo")), env: SETTINGS, tmp_mb: 16, memory_mb: Some(1024), most: Some((2 * st.max.max(64 << 20), 900)), calls: Some(0), run: &["/bin/sh", "-c", SCRIPT, "sh", &here, at, what, &r.at], ..Plan::default() })?;
    let door: Option<Doors> = run.doors().await;
    let Some((door, _)) = door else { return Err(match run.problem().await { Some(e) => e, None => Error { code: "git_failed", detail: run.complaints() } }) };
    let mut url = Url::parse(&r.url).ok_or(Error { code: "git_address", detail: r.url.clone() })?;
    url.outside = !st.local;
    if !r.secret.is_empty() && !url.is_private() && !st.local { return err("git_plain", url.host()) }
    // What is there already counts as well. The first copy is never larger than what came.
    let mut gate = Gate { app, url, key: if r.secret.is_empty() { String::new() } else { format!("authorization: Basic {}\r\n", crate::files::base64(r.secret.as_bytes())) }, work, most: if *to == To::Names { 16 << 20 } else { left.min(st.max.saturating_sub(if r.at.is_empty() { 0 } else { r.size as u64 / 2 })) }, full: left < st.max };
    let mut said = Vec::new();
    let code = async {
        while run.read(&mut said).await? { if said.len() > 4096 { return err("git_failed", "it said too much") } }
        if let Some(e) = run.problem().await { return Err(e) }
        Ok(run.code().await)
    };
    let code = tokio::select! { c = code => c?, e = gate.open(&door) => return Err(e) };
    if code != 0 {
        // What the server said to git is in there too, so only the beginning of a line counts.
        let why = run.complaints();
        return err(match code { 3 => "git_empty", 127 => "git_missing", _ if why.contains("couldn't find remote ref") => "git_no_ref", _ if !folder.join("names").exists() => "git_not_found", _ => "git_failed" }, why);
    }
    if *to == To::Names { return Ok(None) }
    let said = String::from_utf8_lossy(&said).into_owned();
    let mut w = said.split_whitespace();
    match (w.next(), w.next(), w.next().and_then(|n| n.parse().ok())) { (Some(a), Some(h), Some(d)) if a.starts_with("refs/") && a.len() <= NAME && h.bytes().all(|b| b.is_ascii_hexdigit()) => Ok(Some((a.into(), h.into(), d))), _ => err("git_failed", said) }
}

fn failed(e: impl ToString) -> Error { Error { code: "git_failed", detail: e.to_string() } }
fn text(p: &Path) -> client::Result<&str> { p.to_str().ok_or_else(|| failed("the folder has a name that is not text")) }

/// What a folder takes on disk.
fn size(p: &Path) -> u64 { fs::read_dir(p).into_iter().flatten().flatten().map(|e| match e.metadata() { Ok(m) if m.is_dir() => size(&e.path()), Ok(m) => m.len(), Err(_) => 0 }).sum() }

/// The only way out for git: to one repository, for reading.
struct Gate<'a> { app: &'static App, url: Url, key: String, work: &'a Work, /// Bytes that may still come.
    most: u64, /// What the user may have in all is nearly used up.
    full: bool }

impl Gate<'_> {
    /// Serves until something goes wrong on the other side. Git would only say that there was an error.
    async fn open(&mut self, door: &TcpListener) -> Error {
        loop { match door.accept().await { Ok((mut s, _)) => if let Err(e) = Box::pin(self.pass(&mut s)).await { return e }, Err(e) => return e.into() } }
    }

    async fn pass(&mut self, s: &mut TcpStream) -> client::Result<()> {
        let (mut b, mut have) = (vec![0; 2048], 0);
        let (post, head, len, at) = loop {
            match s.read(&mut b[have..]).await { Ok(n) if n > 0 => have += n, _ => return Ok(()) }
            let mut h = [httparse::EMPTY_HEADER; 32];
            let mut r = httparse::Request::new(&mut h);
            match r.parse(&b[..have]) {
                Ok(httparse::Status::Complete(at)) => {
                    let post = match (r.method, r.path) { (Some("GET"), Some("/repo/info/refs?service=git-upload-pack")) => false, (Some("POST"), Some("/repo/git-upload-pack")) => true, _ => { let _ = s.write_all(b"HTTP/1.1 404 -\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await; return Ok(()) } };
                    let get = |n: &str| r.headers.iter().find(|h| h.name.eq_ignore_ascii_case(n)).and_then(|h| std::str::from_utf8(h.value).ok());
                    let len = match get("content-length").map(str::parse::<usize>) { Some(Ok(n)) => n, None if !post => 0, _ => return err("git_failed", "the question has no length") };
                    let line = |n: &str| get(n).map_or(String::new(), |v| format!("{n}: {v}\r\n"));
                    let kind = if post { "content-type: application/x-git-upload-pack-request\r\naccept: application/x-git-upload-pack-result\r\n" } else { "accept: */*\r\n" };
                    break (post, format!("{kind}{}{}", line("git-protocol"), line("content-encoding")), len, at);
                }
                Ok(_) if have < 16 * 1024 => if have == b.len() { b.resize(2 * have, 0) },
                _ => return Ok(()),
            }
        };
        b.truncate(have);
        b.drain(..at);
        let tail = if post { "/git-upload-pack" } else { "/info/refs?service=git-upload-pack" };
        let mut hops = 0;
        let mut r = loop {
            let mut url = self.url.clone();
            url.path += tail;
            // Some servers only talk to what looks like git.
            let mut call = Call::open(self.app, &url, if post { "POST" } else { "GET" }, &format!("{head}{}user-agent: git/2.40 ChatTower\r\n", self.key), len).await?;
            let mut left = len;
            while left > 0 {
                if b.is_empty() { b.resize(4096, 0); let n = s.read(&mut b).await.unwrap_or(0); if n == 0 { return Ok(()) } b.truncate(n) }
                b.truncate(left);
                call.write(&b).await?;
                left -= b.len();
                b.clear();
            }
            let r = match timeout(if post { SILENCE } else { FIRST }, call.response()).await { Ok(r) => r?, Err(_) => return err("server_timeout", "the server did not answer") };
            if !(300..400).contains(&r.status) { break r }
            // A repository that has moved. All further questions go there directly.
            let to = r.location.as_deref().and_then(|l| url.join(l)).and_then(|mut u| { u.path = u.path.strip_suffix(tail)?.into(); Some(u) });
            let Some(mut to) = to.filter(|_| !post && hops < 4) else { return err("git_not_found", format!("{}: it moved to {}", r.status, r.location.unwrap_or_default())) };
            hops += 1;
            if !self.url.shares_key(&to) { self.key.clear() }
            to.outside = self.url.outside;
            self.url = to;
        };
        match r.status { 200 => {} 401 | 403 => return err("git_key", r.status), 404 | 410 => return err("git_not_found", r.status), _ => return err("server_status", r.status) }
        let kind = if post { "result" } else { "advertisement" };
        if s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/x-git-upload-pack-{kind}\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n").as_bytes()).await.is_err() { return Ok(()) }
        loop {
            b.clear();
            match timeout(SILENCE, r.read(&mut b)).await { Ok(Ok(true)) => {} Ok(Ok(false)) => return Ok(()), Ok(Err(e)) => return Err(e), Err(_) => return err("server_timeout", "the server stopped in the middle") }
            if self.work.bytes.fetch_add(b.len() as u64, Relaxed) + b.len() as u64 > self.most { return err(if self.full { "git_full" } else { "git_too_large" }, format!("{} MB", self.most >> 20)) }
            // Git has had enough, or has ended.
            if s.write_all(&b).await.is_err() { return Ok(()) }
        }
    }
}

/// Deletes what belongs to no project any more.
pub async fn sweep(app: &App) -> store::Result<()> {
    let ids = app.store.loose_repos().await?;
    // Also when an admin has switched this off meanwhile.
    let st = place(app).await?;
    if ids.is_empty() || !st.dir.is_absolute() { return Ok(()) }
    for id in ids {
        app.repos.stop(&id);
        match fs::remove_dir_all(st.folder(&id)) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => eprintln!("error: git: {id}: {e}"), _ => app.store.delete_repo(&id).await? }
    }
    Ok(())
}

/// Goes through the full names of all branches and tags, until `f` returns `false`. There can be 100,000, so others get a turn in between.
pub async fn names(st: &Storage, r: &Repo, mut f: impl FnMut(&str) -> bool) {
    // Git wrote this in the sandbox. If somebody got it to do other things, this may be a link to anywhere, or a pipe that never ends.
    #[cfg(unix)] let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK;
    #[cfg(not(unix))] let flags = 0;
    let d = fs::OpenOptions::new().read(true).custom_flags(flags).open(st.folder(&r.id).join("names"));
    let Some(d) = d.ok().filter(|d| d.metadata().is_ok_and(|m| m.is_file())) else { return };
    let (mut d, mut line, mut count) = (BufReader::with_capacity(4096, d.take(16 << 20)), Vec::new(), 0);
    // Names are never longer than this. Without an end, the next part isn't one.
    while { line.clear(); matches!((&mut d).take(4096).read_until(b'\n', &mut line), Ok(n) if n > 0) } {
        count += 1;
        if count % 1000 == 0 { tokio::task::yield_now().await }
        let Some(n) = std::str::from_utf8(&line).ok().and_then(|l| l.trim_end().split_once('\t')).map(|l| l.1) else { continue };
        // The others say where a tag leads.
        if n.starts_with("refs/") && !n.ends_with("^{}") && n.len() <= NAME && !n.contains(char::is_control) && !f(n) { return }
    }
}

/// Whether the names are older than a minute, so that new branches may be missing.
pub fn old_names(st: &Storage, r: &Repo) -> bool { fs::symlink_metadata(st.folder(&r.id).join("names")).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_none_or(|t| t > Duration::from_secs(60)) }

/// How people call a branch or tag.
pub fn short(name: &str) -> &str { name.strip_prefix("refs/heads/").or_else(|| name.strip_prefix("refs/tags/")).unwrap_or(name) }

/// The full name of a branch or tag, if the repository has it. A branch comes before a tag with the same name.
pub async fn find(st: &Storage, r: &Repo, name: &str) -> Option<String> {
    let name = name.trim();
    let (mut branch, mut tag) = (false, false);
    names(st, r, |n| { branch |= n == name || n.strip_prefix("refs/heads/") == Some(name); tag |= n.strip_prefix("refs/tags/") == Some(name); !branch }).await;
    if branch { Some(if name.starts_with("refs/") { name.into() } else { format!("refs/heads/{name}") }) } else { tag.then(|| format!("refs/tags/{name}")) }
}

/// Asks git about a repository that is here. Its output has to be read.
pub fn ask(st: &Storage, r: &Repo, args: &[&str]) -> client::Result<Caged> {
    let folder = st.folder(&r.id);
    let mut run = vec!["git", "--git-dir=/repo/git"];
    run.extend(args);
    let mut c = sandbox::start(&Plan { files: &[(text(&folder)?, "/repo")], env: SETTINGS, tmp_mb: 1, memory_mb: Some(1024), alone: true, run: &run, ..Plan::default() })?;
    c.close();
    Ok(c)
}

/// What git answered.
#[derive(Default)]
pub struct Said { pub text: String, /// There was more.
    pub more: bool, pub code: i32, pub why: String }

/// Passes the output to `f` in pieces, until it returns `false`.
pub async fn each(mut c: Caged, mut f: impl FnMut(&[u8]) -> bool) -> client::Result<Said> {
    let work = async {
        let mut b = Vec::new();
        while c.read(&mut b).await? { if !f(&b) { return Ok(Said { more: true, ..Said::default() }) } b.clear() }
        if let Some(e) = c.problem().await { return Err(e) }
        Ok(Said { code: c.code().await, why: c.complaints(), ..Said::default() })
    };
    timeout(READING, work).await.unwrap_or_else(|_| err("server_timeout", "git took too long"))
}

/// Up to `most` bytes of the output, in whole lines if there is more.
pub async fn tell(st: &Storage, r: &Repo, args: &[&str], most: usize) -> client::Result<Said> {
    let mut all = Vec::new();
    let mut said = each(ask(st, r, args)?, |b| { let n = b.len().min(most - all.len()); all.extend_from_slice(&b[..n]); n == b.len() }).await?;
    if said.more { if let Some(n) = all.iter().rposition(|b| *b == b'\n') { all.truncate(n + 1) } }
    said.text = String::from_utf8_lossy(&all).into_owned();
    Ok(said)
}

/// The version of git, if it runs here.
pub async fn test() -> client::Result<String> {
    let mut c = sandbox::start(&Plan { env: SETTINGS, tmp_mb: 1, run: &["git", "--version"], ..Plan::default() })?;
    c.close();
    let mut all = Vec::new();
    let said = each(c, |b| { all.extend_from_slice(b); all.len() < 1000 }).await?;
    // Bubblewrap says itself that it didn't find a program.
    if said.code != 0 { return err("git_missing", said.why) }
    Ok(String::from_utf8_lossy(&all).trim().trim_start_matches("git version ").into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{pool::Limits, store::{Store, User, Who}, tools::{own::Own, repos as tools}};
    use std::process::{Command, Stdio};

    #[test]
    fn users_take_turns() {
        let mut l = Line::default();
        for i in 0..50 { assert_eq!(l.add(&format!("a{i}"), 1, To::Newest), i < WAITING.0) }
        assert!(!l.add("a1", 2, To::Names) && l.add("b0", 2, To::Newest) && l.add("b1", 2, To::Newest) && l.add("c0", 3, To::Newest));
        let order: Vec<String> = (0..6).map(|_| { let w = l.next().unwrap(); l.all.retain(|o| o.id != w.id); w.id.clone() }).collect();
        assert_eq!(order, ["a0", "b0", "c0", "a1", "b1", "a2"]);
        for u in 4..200 { for i in 0..9 { l.add(&format!("{u}-{i}"), u, To::Newest); } }
        assert_eq!(l.all.len(), WAITING.1);
    }

    #[test]
    fn addresses() {
        for (s, name) in [("https://github.com/a/b.git", "b"), (" https://x.example/a/b/ ", "b"), ("http://x:81/.git-c", "git-c"), ("https://x/a/%C3%BCb", "C3-BCb")] { assert_eq!(address(s).unwrap().1, name, "{s}") }
        for bad in ["", "git@github.com:a/b.git", "ssh://x/a", "file:///etc", "https://x", "https://u:p@x/a", "https://x/a?b", "/etc/passwd", "-x"] { assert_eq!(address(bad), None, "{bad}") }
    }

    fn git(dir: &Path, args: &[&str]) { assert!(Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "init.defaultBranch=main"]).args(args).current_dir(dir).env("GIT_CONFIG_GLOBAL", "/dev/null").stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap().success(), "{args:?}") }

    /// Serves all repositories in a folder like a git server. Those that begin with `secret` need the key `u:k`, and `moved` is at `one` now.
    async fn serve(dir: PathBuf) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { loop {
            let (mut s, _) = l.accept().await.unwrap();
            let dir = dir.clone();
            tokio::spawn(async move {
                let mut b = Vec::new();
                let at = loop { if s.read_buf(&mut b).await.unwrap_or(0) == 0 { return }
                    if let Some(n) = b.windows(4).position(|w| w == b"\r\n\r\n") { break n + 4 } };
                let head = String::from_utf8_lossy(&b[..at]).to_lowercase();
                let of = |n: &str| head.lines().find_map(|l| l.strip_prefix(n)).map(|v| v.trim_start_matches(':').trim().to_owned());
                let len: usize = of("content-length").map_or(0, |n| n.parse().unwrap());
                while b.len() < at + len { if s.read_buf(&mut b).await.unwrap() == 0 { return } }
                let path = head.split(' ').nth(1).unwrap().trim_start_matches('/').to_owned();
                let (name, rest) = path.split_once('/').unwrap();
                let say = |t: &str| format!("HTTP/1.1 {t}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
                let no = if name == "moved" { Some(say(&format!("301 -\r\nlocation: /one/{rest}"))) } else if name == "slow" { std::future::pending().await } else if name.starts_with("secret") && of("authorization").as_deref() != Some("basic dtpr") { Some(say("401 -")) } else if !dir.join(name).exists() { Some(say("404 -")) } else { None };
                if let Some(n) = no { let _ = s.write_all(n.as_bytes()).await; return }
                assert!(head.contains("user-agent: git/"));
                let info = rest.starts_with("info/refs");
                let mut c = tokio::process::Command::new("git");
                c.args(["upload-pack", "--stateless-rpc"]).args(info.then_some("--advertise-refs")).arg(dir.join(name)).env("GIT_PROTOCOL", of("git-protocol").unwrap_or_default()).stdin(Stdio::piped()).stdout(Stdio::piped());
                let mut c = c.spawn().unwrap();
                let mut body = b[at..].to_vec();
                if of("content-encoding").is_some() { let mut z = Command::new("gzip").arg("-d").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap(); std::io::Write::write_all(&mut z.stdin.take().unwrap(), &body).unwrap(); body = z.wait_with_output().unwrap().stdout }
                c.stdin.take().unwrap().write_all(&body).await.unwrap();
                let out = c.wait_with_output().await.unwrap().stdout;
                let first: &[u8] = if info && of("git-protocol").is_none() { b"001e# service=git-upload-pack\n0000" } else { b"" };
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", first.len() + out.len()).as_bytes()).await;
                let _ = s.write_all(&[first, &out].concat()).await;
            });
        } });
        port
    }

    #[tokio::test]
    async fn projects_have_repositories() {
        if !["/usr/bin/bwrap", "/usr/bin/git"].iter().all(|p| Path::new(p).exists()) { eprintln!("skipped: bwrap or git is not installed"); return }
        // The sandbox needs this app as a file that knows `--inside`, which a test is not.
        if !sandbox::can_test() { eprintln!("skipped: build the app first"); return }
        let dir = std::env::temp_dir().join(format!("chattower-git-{}", auth::new_token()));
        let (away, home) = (dir.join("away"), dir.join("home"));
        for d in [&away, &home] { fs::create_dir_all(d).unwrap() }
        for (name, word) in [("one", "lighthouse"), ("two", "harbour"), ("secret", "vault")] {
            let d = away.join(name);
            fs::create_dir_all(d.join("src")).unwrap();
            fs::write(d.join("src/main.txt"), format!("first\n{word} one\nlast\n")).unwrap();
            fs::write(d.join("blob.bin"), b"a\0b").unwrap();
            git(&d, &["init", "-q"]);
            git(&d, &["add", "-A"]);
            git(&d, &["commit", "-qm", "a"]);
            git(&d, &["tag", "v1"]);
        }
        let one = away.join("one");
        git(&one, &["checkout", "-qb", "release/2"]);
        fs::write(one.join("src/main.txt"), "first\nlighthouse two\nlast\n").unwrap();
        fs::write(one.join("-c"), "odd name\n").unwrap();
        git(&one, &["add", "-A"]);
        git(&one, &["commit", "-qam", "b"]);
        git(&one, &["checkout", "-q", "main"]);
        let port = serve(away.clone()).await;

        let store = Store::sqlite(dir.join("db").to_str().unwrap(), None).await.unwrap();
        for (k, v) in [("git", "1"), ("git_path", home.to_str().unwrap()), ("git_local", "1")] { store.set_setting(k, v).await.unwrap() }
        let me = store.create_user("me", "x", true).await.unwrap();
        let p = store.create_project(me, "p", "").await.unwrap();
        let app: &'static App = Box::leak(Box::new(App::new(store, crate::tls(None).unwrap(), &Limits::new(None, 1024), "/tmp")));
        let add = async |name: &str, secret: &str| { let (url, n) = address(&format!("http://127.0.0.1:{port}/{name}")).unwrap(); let r = add(app, me, p, url, n, secret.into()).await.unwrap().unwrap(); app.repos.idle(std::slice::from_ref(&r.id)).await; app.store.repo_now(&r.id).await.unwrap().unwrap() };
        let st = storage(app).await.unwrap().unwrap();

        let r = add("one", "").await;
        assert_eq!((r.error.as_str(), r.at.as_str(), r.head.len(), r.name.as_str()), ("", "refs/heads/main", 40, "one"));
        assert!(r.size > 0 && r.dated > 0);
        assert_eq!((find(&st, &r, "release/2").await.as_deref(), find(&st, &r, "v1").await.as_deref(), find(&st, &r, "refs/tags/v1").await.as_deref(), find(&st, &r, "v").await), (Some("refs/heads/release/2"), Some("refs/tags/v1"), Some("refs/tags/v1"), None));
        assert_eq!(add("moved", "").await.error, "");
        let two = add("two", "").await;
        assert_eq!(add("one", "").await.name, "one-2");

        // Keys stay here: git neither gets them nor leaves them on disk.
        assert!(add("secret", "").await.error.starts_with("git_key"));
        assert!(add("secret", "u:wrong").await.error.starts_with("git_key"));
        let s = add("secret", "u:k").await;
        assert_eq!(s.error, "");
        let found = Command::new("grep").args(["-rlE", "dTpr|dtpr|u:k"]).arg(st.folder(&s.id)).output().unwrap().stdout;
        assert!(found.is_empty(), "{}", String::from_utf8_lossy(&found));
        assert!(add("nowhere", "").await.error.starts_with("git_not_found"));

        // The tools of models.
        let user = User { id: me, email: "me".into(), admin: true };
        let chat = app.store.create_chat(me, None, None, Some(p), false).await.unwrap();
        let chat = app.store.chat(me, chat).await.unwrap().unwrap();
        let ask = async |what, args: &str| match tools::run(app, &user, &chat, what, args, 16_000).await.unwrap() { Ok((t, _)) => t, Err(e) => format!("error: {e}") };
        let said = ask(Own::SearchRepos, r#"{"query":"LIGHT(house)"}"#).await;
        assert!(said.contains("one/src/main.txt\n1-first\n2:lighthouse one\n3-last") && !said.contains("two/"), "{said}");
        let said = ask(Own::SearchRepos, r#"{"query":"lighthouse","repo":"one","branch":"release/2"}"#).await;
        assert!(said.contains("2:lighthouse two"), "{said}");
        for q in ["--help", "-O/usr/bin/id", "(", "--open-files-in-pager=id"] { let said = ask(Own::SearchRepos, &serde_json::json!({ "query": q, "repo": "one" }).to_string()).await; assert!(said.starts_with("Nothing was found"), "{q}: {said}") }
        let said = ask(Own::ReadRepoFile, r#"{"repo":"one","file":"one/src/main.txt","from_line":2}"#).await;
        assert!(said.contains("lines 2 to 3\nlighthouse one\nlast"), "{said}");
        for f in ["../../names", "/etc/passwd", "--help", "src", "nothing"] { let said = ask(Own::ReadRepoFile, &serde_json::json!({ "repo": "one", "file": f }).to_string()).await; assert!(said.starts_with("error: There is no such file"), "{f}: {said}") }
        assert!(ask(Own::ReadRepoFile, r#"{"repo":"one","file":"blob.bin"}"#).await.contains("not text"));
        assert!(ask(Own::ReadRepoFile, r#"{"repo":"one","file":"-c","branch":"release/2"}"#).await.contains("odd name"));
        let said = ask(Own::RepoFiles, r#"{"repo":"one"}"#).await;
        assert!(said.contains("blob.bin (3 bytes)\nsrc/\n"), "{said}");
        let said = ask(Own::RepoFiles, r#"{"repo":"one","path":"src"}"#).await;
        assert!(said.contains("src/main.txt (") && !said.contains("blob"), "{said}");
        assert!(ask(Own::RepoFiles, r#"{"name":"MAIN"}"#).await.contains("two (main):\nsrc/main.txt"));
        let said = ask(Own::CompareBranches, r#"{"from":"main","to":"release/2"}"#).await;
        assert!(said.contains("one, from main to release/2:") && said.contains("src/main.txt") && said.contains("2 files changed") && !said.contains("two,"), "{said}");
        let said = ask(Own::CompareBranches, r#"{"from":"main","to":"release/2","path":"src"}"#).await;
        assert!(said.contains("-lighthouse one\n+lighthouse two"), "{said}");
        let said = ask(Own::Branches, r#"{"query":"REL"}"#).await;
        assert!(said.contains("one, now at branch main:\n- release/2\n") && !said.contains("v1"), "{said}");

        // Those that have the branch move, the others stay.
        let said = ask(Own::SwitchBranch, r#"{"to":"release/2"}"#).await;
        assert!(said.contains("one is now at branch release/2.") && said.contains("two has no release/2, and stays at branch main."), "{said}");
        let moved = app.store.repo_now(&r.id).await.unwrap().unwrap();
        assert_eq!(moved.at, "refs/heads/release/2");
        assert_eq!(app.store.repo_now(&two.id).await.unwrap().unwrap().at, "refs/heads/main");
        assert!(ask(Own::SwitchBranch, r#"{"to":"v1","repo":"one"}"#).await.contains("one is now at tag v1."));
        assert!(ask(Own::SwitchBranch, r#"{"to":"--upload-pack=id"}"#).await.contains("has no --upload-pack=id"));

        // What somebody else has committed meanwhile, and a copy that has collected many packs.
        for i in 0..12 {
            fs::write(away.join("two/src/new.txt"), format!("version {i}\n")).unwrap();
            git(&away.join("two"), &["add", "-A"]);
            git(&away.join("two"), &["commit", "-qam", "c"]);
            begin(app, me, &two.id, To::Newest);
            app.repos.idle(std::slice::from_ref(&two.id)).await;
            assert!(ask(Own::SearchRepos, r#"{"query":"version","repo":"two"}"#).await.contains(&format!("version {i}")));
        }
        assert!(fs::read_dir(st.folder(&two.id).join("git/objects/pack")).unwrap().count() < 30 && !st.folder(&two.id).join("old").exists());

        // Reading many other branches leaves the current one here.
        for i in 0..12 { git(&one, &["branch", &format!("b{i}"), "main"]); git(&one, &["checkout", "-q", &format!("b{i}")]); fs::write(one.join("b.txt"), format!("branch {i}\n")).unwrap(); git(&one, &["add", "-A"]); git(&one, &["commit", "-qam", "b"]) }
        git(&one, &["checkout", "-q", "main"]);
        begin(app, me, &r.id, To::Switch("refs/heads/main".into()));
        app.repos.idle(std::slice::from_ref(&r.id)).await;
        for i in 0..12 {
            assert!(ask(Own::ReadRepoFile, &format!(r#"{{"repo":"one","file":"b.txt","branch":"b{i}"}}"#)).await.contains(&format!("branch {i}")), "{i}");
            assert!(ask(Own::ReadRepoFile, r#"{"repo":"one","file":"src/main.txt"}"#).await.contains("lighthouse one"), "{i}");
        }
        assert!(fs::read_dir(st.folder(&r.id).join("git/objects/pack")).unwrap().count() < 30);

        // Servers can make up any names.
        let mut all = Vec::new();
        fs::write(st.folder(&two.id).join("names"), format!("0\trefs/heads/{}\n0\trefs/heads/a\u{7}b\n0\trefs/heads/{}\n0\trefs/heads/fine\n", "\"".repeat(4000), "x".repeat(9000))).unwrap();
        names(&st, &two, |n| { all.push(n.to_owned()); true }).await;
        assert_eq!(all, ["refs/heads/fine"]);
        assert!(ask(Own::SearchRepos, r#"{"query":"(l)ighthouse\\1"}"#).await.starts_with("Nothing was found"));

        // Nobody else may look, unless the project is shared with them. Changing it is something else.
        let other = User { id: app.store.create_user("other@x", "h", true).await.unwrap(), email: "other@x".into(), admin: true };
        let (read, switch) = ((Own::ReadRepoFile, r#"{"repo":"one","file":"src/main.txt"}"#), (Own::SwitchBranch, r#"{"to":"fine"}"#));
        let theirs = async |id: i64, (what, args): (Own, &str)| { let c = app.store.chat(other.id, id).await.unwrap().unwrap(); tools::run(app, &other, &c, what, args, 9000).await.unwrap() };
        let outside = app.store.create_chat(other.id, None, None, Some(p), false).await.unwrap();
        assert!(theirs(outside, read).await.is_err());
        app.store.share_project(p, Who::User(other.id), false).await.unwrap();
        let inside = app.store.create_chat(other.id, None, None, Some(p), false).await.unwrap();
        assert!(theirs(inside, read).await.is_ok() && theirs(inside, switch).await.is_err() && theirs(outside, read).await.is_err());
        app.store.unshare_project(p, Who::User(other.id)).await.unwrap();
        assert!(theirs(inside, read).await.is_err());

        // Limits, and addresses around this computer.
        fs::write(one.join("large"), (0..400_000u32).flat_map(|n| n.wrapping_mul(2_654_435_761).rotate_left(n % 31).to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        git(&one, &["add", "-A"]);
        git(&one, &["commit", "-qam", "d"]);
        app.store.set_setting("git_mb", "1").await.unwrap();
        assert!(add("one", "").await.error.starts_with("git_too_large"));
        app.store.set_setting("git_local", "0").await.unwrap();
        assert!(add("two", "").await.error.starts_with("server_private"));
        assert!(add("two", "u:k").await.error.starts_with("git_plain"));

        // With the project, its copies go.
        app.store.set_setting("git_local", "1").await.unwrap();
        let (url, n) = address(&format!("http://127.0.0.1:{port}/slow")).unwrap();
        super::add(app, me, p, url, n, String::new()).await.unwrap().unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(app.store.delete_project(me, p).await.unwrap());
        sweep(app).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        sweep(app).await.unwrap();
        assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
        fs::remove_dir_all(dir).unwrap();
    }
}
