//! Files in chats, which only pass through on their way to a model, and the files of projects and knowledge
//! bases. Those lie on disk under random names, in a folder that only this app may open, and only while an admin
//! has switched this on. Their bytes never enter the memory pool: they pass through small buffers on the stack.

use crate::{auth, live::{Live, Sink}, http::{Conn, Room, SMALL, Fail, Feed, Request}, llm::Embed, store::{self, Part, Place, User}, tools::meaning, App};
use serde_json::{json, Value};
use crate::os::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt};
use std::{fs::{self, DirBuilder, File, OpenOptions}, io::{self, Write}, path::{Component, Path, PathBuf}, sync::Arc, time::Duration};
use tokio::{sync::oneshot, time::timeout};

/// Files with one message.
pub const MAX_FILES: usize = 10;
/// An upload that never ended is deleted after this many seconds.
const UNUSED: i64 = 86400;

pub struct Storage { dir: PathBuf, pub max: u64, limit: i64 }

/// `None` while file storage is off.
pub async fn storage(app: &App) -> store::Result<Option<Storage>> {
    if app.store.setting("files").await?.as_deref() != Some("1") { return Ok(None) }
    let dir = app.store.setting("files_path").await?.unwrap_or_default().into();
    let mb = |v: Option<String>, or: i64| v.and_then(|v| v.parse().ok()).unwrap_or(or) << 20;
    let (max, limit) = (app.store.setting("files_max_mb").await?, app.store.setting("files_user_mb").await?);
    Ok(Some(Storage { dir, max: mb(max, 20) as u64, limit: mb(limit, 1000) }))
}

impl Storage {
    /// Ids come from the database, where only `upload` puts them, so they are safe as names.
    fn path(&self, id: &str) -> PathBuf { self.dir.join(id) }
    pub fn open(&self, id: &str) -> io::Result<File> { File::open(self.path(id)) }
    /// Replaces an old file with this name.
    pub fn create(&self, id: &str) -> io::Result<File> { self.delete(id)?; create(&self.path(id)) }
    pub fn delete(&self, id: &str) -> io::Result<()> { match fs::remove_file(self.path(id)) { Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e), _ => Ok(()) } }
}

/// Makes the folder if needed and checks that it is safe. Returns an error code and the path it is about.
pub fn check_folder(path: &str, known: Option<&str>) -> Result<(), (&'static str, String)> {
    let p = Path::new(path);
    if !p.is_absolute() || p.components().any(|c| c == Component::ParentDir) { return Err(("files_path", path.into())) }
    let broken = |e: io::Error| ("files_write", format!("{path}: {e}"));
    DirBuilder::new().recursive(true).mode(0o700).create(p).map_err(broken)?;
    let p = p.canonicalize().map_err(broken)?;
    if p.metadata().map_err(broken)?.mode() & 0o077 != 0 { return Err(("files_open", format!("chmod 700 {}", p.display()))) }
    // Whoever may write to a folder above could put another one in its place.
    for above in p.ancestors().skip(1) {
        let mode = above.metadata().map_err(broken)?.mode();
        if mode & 0o002 != 0 && mode & 0o1000 == 0 { return Err(("files_open", format!("chmod o-w {}", above.display()))) }
    }
    let test = p.join(auth::new_token());
    create(&test).and_then(|mut f| f.write_all(b"test")).and_then(|_| fs::remove_file(&test)).map_err(broken)?;
    if known.is_some_and(|id| !p.join(id).exists()) { return Err(("files_missing", path.into())) }
    Ok(())
}

fn create(p: &Path) -> io::Result<File> { OpenOptions::new().write(true).create_new(true).mode(0o600).open(p) }

/// Takes a file for a project or a knowledge base as the raw body of a request; its name is in a header. After a PDF come
/// the words in it, which the browser reads: `text` says how many bytes they have.
pub async fn upload(app: &'static App, c: &mut Conn, r: &Request, user: &User, place: Place) -> Result<(), Fail> {
    let st = storage(app).await?.ok_or(Fail::Status(403, "files_off"))?;
    if !user.admin && !app.store.may(user.id, "files").await? { return Err(Fail::Status(403, "files_off")) }
    let all = r.body_len() as u64;
    let text = r.param("text").and_then(|t| t.parse::<u64>().ok()).unwrap_or(0);
    let size = all.checked_sub(text).ok_or(Fail::Status(400, "bad_request"))?;
    if size == 0 { return Err(Fail::Status(400, "file_empty")) }
    if size.max(text) > st.max { return Err(Fail::Status(413, "file_too_large")) }
    let _turn = app.uploads.acquire().await.map_err(|_| Fail::Gone)?;
    // Only admins add to knowledge bases, and they know their disk.
    // What others add to a project counts for its owner.
    if let Place::Project { user, .. } = place { if st.limit > 0 && app.store.files_size(user).await? + all as i64 > st.limit { return Err(Fail::Status(409, "files_full")) } }
    let mut f = store::File { id: auth::new_token(), name: clean(r.file_name.as_deref().unwrap_or("")), mime: String::new(), size: size as i64, text: text as i64, indexed: String::new() };
    // Known before it is complete, so that a crash leaves nothing behind for ever.
    f.name = match app.store.add_file(place, &f).await? { Ok(n) => n, Err("not_found") => return Err(Fail::Status(404, "not_found")), Err(e) => return Err(Fail::Status(409, e)) };
    let fast = app.fast.try_acquire().ok();
    let done = match receive(c, r, fast.is_some(), &st.path(&f.id), size, text).await {
        Ok(mime) => if app.store.file_ready(&f.id, mime).await? { f.mime = mime.into(); Ok(()) } else { Err(Fail::Status(404, "not_found")) },
        e => e.map(drop),
    };
    if done.is_err() { remove(app, &st, &f.id).await; }
    done?;
    app.meaning.changed(false);
    c.reply(&f).await
}

async fn receive(c: &mut Conn, r: &Request, fast: bool, path: &Path, size: u64, text: u64) -> Result<&'static str, Fail> {
    let (f, mut words, mut broken, mut start) = (Arc::new(create(path).map_err(failed)?), Utf8::default(), None, [0; 5]);
    let (mut left, mut waiting, mut at) = (c.body(r, fast)?, 0, 0);
    // After an error the rest is still read, because browsers only look at the answer then.
    while left > 0 {
        let after = c.piece(left, &mut |b| if broken.is_none() {
            for (to, from) in start.iter_mut().skip(at).zip(b) { *to = *from }
            let skip = if text > 0 { (size as usize).saturating_sub(at).min(b.len()) } else { 0 };
            words.feed(&b[skip..]);
            at += b.len();
            broken = (&*f).write_all(b).err();
        }).await?;
        waiting += left - after;
        left = after;
        if waiting >= DISK || left == 0 { waiting = 0; settle(&f).await }
    }
    if let Some(e) = broken { return Err(failed(e)) }
    match (words.done(), text > 0, &start == b"%PDF-") { (true, false, _) => Ok("text/plain"), (true, true, true) => Ok("application/pdf"), _ => Err(Fail::Status(415, "project_kind")) }
}

/// Bytes of one upload that may wait for the disk.
pub const DISK: usize = 32 * 1024;

/// Waits until everything written to `f` is on its way out of memory. Linux counts what still waits
/// for the disk as our memory, and slow disks, like SD cards, are slower than most networks.
pub async fn settle(f: &Arc<File>) {
    #[cfg(target_os = "linux")] {
    use std::os::fd::AsRawFd;
    let f = f.clone();
    let _ = tokio::task::spawn_blocking(move || {
        // SAFETY: plain calls with a file that stays open until they return. They only give advice, so errors don't matter.
        unsafe {
            libc::sync_file_range(f.as_raw_fd(), 0, 0, libc::SYNC_FILE_RANGE_WAIT_BEFORE | libc::SYNC_FILE_RANGE_WRITE | libc::SYNC_FILE_RANGE_WAIT_AFTER);
            libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED);
        }
    }).await;
    }
    #[cfg(not(target_os = "linux"))] let _ = f;
}

fn failed(e: io::Error) -> Fail { if e.kind() == io::ErrorKind::StorageFull { Fail::Status(507, "disk_full") } else { Fail::Internal(format!("file storage: {e}")) } }

/// Checks text that arrives in pieces, which can end in the middle of a character.
#[derive(Default)]
struct Utf8 { rest: [u8; 4], len: usize, bad: bool }
impl Utf8 {
    fn feed(&mut self, mut b: &[u8]) {
        while self.len > 0 && !b.is_empty() && !self.bad {
            self.rest[self.len] = b[0];
            self.len += 1;
            b = &b[1..];
            match std::str::from_utf8(&self.rest[..self.len]) { Ok(_) => self.len = 0, Err(e) => self.bad = e.error_len().is_some() }
        }
        if self.bad || b.contains(&0) { self.bad = true; return }
        if let Err(e) = std::str::from_utf8(b) {
            let rest = &b[e.valid_up_to()..];
            if e.error_len().is_some() { self.bad = true } else { self.rest[..rest.len()].copy_from_slice(rest); self.len = rest.len() }
        }
    }
    fn done(&self) -> bool { !self.bad && self.len == 0 }
}

/// A name that is safe to show, to save under, and to tell a model.
pub fn clean(name: &str) -> String {
    let name = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut s: String = name.chars().filter(|c| !c.is_control() && !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).collect();
    while s.len() > 200 { s.pop(); }
    let s = s.trim();
    if s.is_empty() { "file".into() } else { s.into() }
}

/// The same for what is attached from an open folder: the model has to know where in it the file is.
fn clean_path(name: &str) -> String {
    let parts: Vec<String> = name.split('/').map(clean).collect();
    if name.len() <= 200 && !name.contains('\\') && name.split('/').all(|p| !matches!(p.trim(), "" | "." | "..")) { parts.join("/") } else { clean(name) }
}

/// Sends a file to someone who may work in its project or use its knowledge base. Nothing in it can run as part of the app.
pub async fn download(app: &'static App, c: &mut Conn, user: &User, id: &str) -> Result<(), Fail> {
    const GONE: Fail = Fail::Status(404, "not_found");
    let st = storage(app).await?.ok_or(GONE)?;
    let e = match app.store.file(user.id, id).await? {
        Some(f) => f,
        None => {
            let (base, f) = app.store.base_file(id).await?.ok_or(GONE)?;
            if !user.admin && !app.store.may(user.id, &format!("base:{base}")).await? { return Err(GONE) }
            f
        }
    };
    let f = st.open(&e.id).map_err(|_| GONE)?;
    let extra = format!("content-disposition: attachment; filename*=UTF-8''{}\r\ncontent-security-policy: sandbox; default-src 'none'\r\ncache-control: private, no-cache\r\n", crate::client::percent(&e.name));
    c.send_file(&f, e.size as u64, "application/octet-stream", &extra).await
}

/// Reads the words of a project file from byte `from` on into `b`, and returns how many bytes it got.
/// Both ends are never inside of a letter.
pub fn read(f: &File, (start, len): (u64, u64), from: u64, b: &mut [u8]) -> io::Result<(u64, usize)> {
    let room = (len.saturating_sub(from)).min(b.len() as u64) as usize;
    let mut n = 0;
    while n < room { match f.read_at(&mut b[n..room], start + from + n as u64)? { 0 => break, r => n += r } }
    let skip = b[..n].iter().take(3).take_while(|x| **x & 0xc0 == 0x80).count();
    b.copy_within(skip..n, 0);
    n -= skip;
    if let Err(e) = std::str::from_utf8(&b[..n]) { n = e.valid_up_to() }
    Ok((from + skip as u64, n))
}

/// The text in a file: its bytes, and how many it has when it is written inside of JSON.
#[derive(serde::Deserialize, serde::Serialize)]
pub struct Text { size: u64, json: u64 }

/// One file of a new message. Files in chats are never saved: they stay in the browser, which sends
/// them along whenever the model needs them. The chat only remembers what they were.
#[derive(serde::Deserialize, serde::Serialize)]
pub struct Attached {
    id: u64,
    name: String,
    mime: String,
    size: u64,
    text: Option<Text>,
    /// Sides of a picture or video.
    #[serde(skip_serializing_if = "Option::is_none")]
    width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    height: Option<u32>,
    /// How long a recording or video is.
    #[serde(skip_serializing_if = "Option::is_none")]
    seconds: Option<u32>,
}

/// Largest file in a chat.
const LARGEST: u64 = 20 << 20;
/// Largest recording or video. As base64, it still fits into the 100 MB that Google takes.
const LARGEST_MEDIA: u64 = 60 << 20;

/// Describes files for `Store::post`: the `meta` of the block, the name, and about how many bytes of text it is worth.
pub fn describe(list: Vec<Attached>) -> Result<Vec<(String, String, i64)>, Fail> {
    list.into_iter().map(|mut a| {
        let text = a.text.as_ref().map_or(0, |t| t.size);
        if a.size == 0 { return Err(Fail::Status(400, "file_empty")) }
        let media = a.mime.starts_with("audio/") || a.mime.starts_with("video/");
        if a.size.max(text) > if media { LARGEST_MEDIA } else { LARGEST } { return Err(Fail::Status(413, "file_too_large")) }
        // Text inside of JSON takes one to six times as much.
        if a.text.as_ref().is_some_and(|t| !(t.size..=6 * t.size).contains(&t.json)) { return Err(Fail::Status(400, "bad_request")) }
        a.name = clean_path(&a.name);
        let weight = match (a.mime.as_str(), &a.text) {
            ("text/plain", Some(_)) => text,
            // Servers that read PDFs themselves look at the text and at a picture of each page.
            ("application/pdf", _) => text * 2 + 4500,
            // About 1,500 tokens.
            ("image/png" | "image/jpeg", None) => 4500,
            // About 32 tokens a second. An MP3 that doesn't tell its length has about 16 KB a second.
            ("audio/wav" | "audio/mpeg", None) => a.seconds.map_or(a.size / 16_000, u64::from) * 100,
            // Google looks at every second, with about 100 tokens each. Others look at some pictures of it, however long it is.
            ("video/mp4" | "video/webm" | "video/quicktime", None) => a.seconds.map_or(30_000, |s| (u64::from(s) * 300).min(30_000)),
            _ => return Err(Fail::Status(400, "file_kind")),
        };
        Ok((serde_json::to_string(&a).map_err(|e| Fail::Internal(e.to_string()))?, a.name, weight as i64))
    }).collect()
}

/// Marks a file, or what a tool has read in a folder, if the browser doesn't have it any more.
pub fn mark_gone(has: &[u64], p: &mut Part) {
    let file = p.kind == "file";
    if !file && !(p.kind == "result" && p.meta.as_ref().is_some_and(|m| m.contains("\"held\""))) { return }
    let mut meta: Value = p.meta.as_deref().and_then(|m| serde_json::from_str(m).ok()).unwrap_or(json!({}));
    let at = if file { &mut meta } else { &mut meta["held"] };
    if at["id"].as_u64().is_some_and(|id| has.contains(&id)) { return }
    if let Some(o) = at.as_object_mut() { o.insert("gone".into(), true.into()); p.meta = Some(meta.to_string()) }
}

/// What a reply waits for.
pub enum Wanted { Files { user: i64, size: u64, to: oneshot::Sender<Feed> }, Folder { user: i64, room: u64, to: oneshot::Sender<Said> } }

/// What came of a tool call in the folder on the user's computer. Its words stay in the browser, like the files of a
/// chat: this is their number there, how many bytes they have, and how many that is inside of JSON.
#[derive(serde::Deserialize)]
pub struct Said { pub id: u64, pub size: u64, pub json: u64, /** It didn't work. */ #[serde(default)] pub bad: bool }

/// Removes the name again, whatever happens.
struct Named<'a>(&'a App, String);
impl Drop for Named<'_> { fn drop(&mut self) { self.0.feeds.lock().unwrap().remove(&self.1); } }

/// Asks the browser for files of the chat. They come in one request after another, straight from the
/// user's device, and go on to the model in small pieces, without ever being on this server as a whole.
pub async fn fetch(app: &App, c: &mut impl Sink, user: i64, files: &[Embed]) -> Result<Feed, Fail> {
    let (to, from) = oneshot::channel();
    let name = Named(app, auth::new_token());
    app.feeds.lock().unwrap().insert(name.1.clone(), Wanted::Files { user, size: files.iter().map(|f| f.size).sum(), to });
    let ids: Vec<u64> = files.iter().map(|f| f.id).collect();
    let need = json!({ "need": { "name": name.1, "files": files.iter().map(|f| json!([f.id, f.text])).collect::<Vec<_>>() } });
    // Only a browser that has them can send them.
    if !c.ask_for(&need, &ids).await? { return Err(Fail::Status(400, "file_gone")) }
    tokio::select! { f = timeout(Duration::from_secs(60), from) => f.ok().and_then(Result::ok).ok_or(Fail::Status(400, "file_gone")), _ = c.gone() => Err(Fail::Gone) }
}

/// Takes the files that a reply asked for, and hands them to it.
pub async fn feed(app: &'static App, c: &mut Conn, r: &Request, user: &User, name: &str) -> Result<(), Fail> {
    const GONE: Fail = Fail::Status(404, "not_found");
    let Some(Wanted::Files { to, .. }) = take(app, name, |w| matches!(w, Wanted::Files { user: u, size, .. } if *u == user.id && *size == r.body_len() as u64)) else { return Err(GONE) };
    let fast = app.fast.try_acquire().ok();
    let (feed, read) = c.lend(r, fast.is_some())?;
    to.send(feed).map_err(|_| GONE)?;
    read.await.map_err(|_| Fail::Gone)?;
    c.was_read();
    c.reply(&json!({})).await
}

/// Finds who waits under this name, once, and only if it fits.
fn take(app: &App, name: &str, fits: impl Fn(&Wanted) -> bool) -> Option<Wanted> {
    let mut all = app.feeds.lock().unwrap();
    if all.get(name).is_some_and(fits) { all.remove(name) } else { None }
}

/// Lets the browser do a call of the model in the folder that the user has opened there. It knows the arguments
/// already, as it shows them. `None` if it doesn't answer.
pub async fn act(app: &App, c: &mut Live, user: i64, call: &Value, room: u64) -> Result<Option<Said>, Fail> {
    let (to, from) = oneshot::channel();
    let name = Named(app, auth::new_token());
    app.feeds.lock().unwrap().insert(name.1.clone(), Wanted::Folder { user, room, to });
    if !c.ask_folder(&json!({ "do": { "name": name.1, "call": call, "room": room } })) { return Ok(None) }
    tokio::select! { s = timeout(Duration::from_secs(60), from) => Ok(s.ok().and_then(Result::ok)), _ = c.gone() => Err(Fail::Gone) }
}

/// Takes the browser's answer to a call.
pub async fn said(app: &'static App, c: &mut Conn, r: &Request, user: &User, name: &str) -> Result<(), Fail> {
    let (s, _room) = c.json::<Said>(r, SMALL, Room::Kb(&app.room)).await?;
    let fits = |w: &Wanted| matches!(w, Wanted::Folder { user: u, room, .. } if *u == user.id && s.id > 0 && (1..=*room).contains(&s.size) && (s.size..=6 * s.size).contains(&s.json));
    let Some(Wanted::Folder { to, .. }) = take(app, name, fits) else { return Err(Fail::Status(404, "not_found")) };
    to.send(s).map_err(|_| Fail::Status(404, "not_found"))?;
    c.reply(&json!({})).await
}

/// Deletes files that no message has used for a day, or right away after their chat was deleted.
pub async fn sweep(app: &App) -> Result<(), Fail> {
    let Some(st) = storage(app).await? else { return Ok(()) };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    loop {
        let ids = app.store.loose_files(now - UNUSED).await?;
        if ids.is_empty() { return Ok(()) }
        for id in ids { if !remove(app, &st, &id).await { return Ok(()) } }
        tokio::task::yield_now().await;
    }
}

async fn remove(app: &App, st: &Storage, id: &str) -> bool {
    if let Err(e) = st.delete(id).and_then(|_| st.delete(&meaning::vectors(id))) { eprintln!("error: file storage: {}: {e}", st.path(id).display()); return false }
    app.store.delete_file(id).await.map_err(|e| eprintln!("error: {e}")).is_ok()
}

/// How long `size` bytes are as base64.
pub fn base64_len(size: u64) -> u64 { size.div_ceil(3) * 4 }

pub fn base64(b: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 { s.push(if i > c.len() { '=' } else { ABC[(n >> (18 - 6 * i)) as usize & 63] as char }) }
    }
    s
}

/// Reads the variant of base64 for addresses. `None` if it is something else.
pub fn unbase64(s: &str) -> Option<Vec<u8>> {
    let (mut out, mut n) = (Vec::with_capacity(s.len() / 4 * 3 + 2), 0u32);
    let s = s.trim_end_matches('=').as_bytes();
    for (i, c) in s.iter().enumerate() {
        let six = match c { b'A'..=b'Z' => c - b'A', b'a'..=b'z' => c - b'a' + 26, b'0'..=b'9' => c - b'0' + 52, b'-' => 62, b'_' => 63, _ => return None };
        n = (n << 6) | u32::from(six);
        if i % 4 > 0 { out.push((n >> (6 - 2 * (i % 4))) as u8) }
    }
    (s.len() % 4 != 1).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn base64_there_and_back() {
        for n in 0..40usize {
            let b: Vec<u8> = (0..n).map(|i| (i * 91 + n * 37) as u8).collect();
            assert_eq!(unbase64(&base64(&b).replace('+', "-").replace('/', "_")).unwrap(), b);
        }
        assert_eq!((unbase64("a"), unbase64("a+b"), unbase64("é")), (None, None, None));
        // From RFC 7636.
        assert_eq!(crate::auth::challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }
    #[test]
    fn base64_matches_the_standard() {
        for (a, b) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")] { assert_eq!(base64(a.as_bytes()), b) }
        assert_eq!(base64(&[0xfb, 0xff, 0xbf]), "+/+/");
    }
    #[test]
    fn text_is_recognized_in_any_pieces() {
        let check = |b: &[u8], n: usize| { let mut u = Utf8::default(); for p in b.chunks(n) { u.feed(p) } u.done() };
        let good = "a שלום € 😀 end".as_bytes();
        for n in 1..=good.len() {
            assert!(check(good, n), "{n}");
            for bad in [&b"a\xffb"[..], b"a\0b", b"ab\xd7", b"\xd7a\xd7\x90", b"\xf0\x9f\x98"] { assert!(!check(bad, n), "{bad:?} {n}") }
        }
    }
    #[test]
    fn parts_of_files_never_cut_a_letter() {
        let path = std::env::temp_dir().join(auth::new_token());
        let text = "a שלום € 😀 end";
        fs::write(&path, format!("%PDF-{text}")).unwrap();
        let (f, words) = (File::open(&path).unwrap(), (5, text.len() as u64));
        for n in 4..=40 {
            let (mut b, mut all, mut at) = (vec![0; n], String::new(), 0);
            while at < words.1 { let (from, got) = read(&f, words, at, &mut b).unwrap(); assert!(from == at && got > 0); all += std::str::from_utf8(&b[..got]).unwrap(); at += got as u64 }
            assert_eq!(all, text, "{n}");
        }
        let mut b = [0; 40];
        assert_eq!(read(&f, words, 3, &mut b).unwrap(), (4, text.len() - 4), "begins after the letter it would cut");
        assert_eq!(read(&f, words, 1000, &mut b).unwrap().1, 0);
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn files_of_chats_are_checked() {
        let file = |mime: &str, size: u64, text: Option<(u64, u64)>| describe(vec![Attached { id: 1, name: "../a".into(), mime: mime.into(), size, text: text.map(|(size, json)| Text { size, json }), width: None, height: None, seconds: None }]).map(|v| v[0].clone()).map_err(|e| match e { Fail::Status(_, c) => c, _ => "" });
        assert_eq!(file("text/plain", 5, Some((5, 6))).unwrap(), (r#"{"id":1,"name":"a","mime":"text/plain","size":5,"text":{"size":5,"json":6}}"#.into(), "a".into(), 5));
        assert_eq!(file("application/pdf", 9000, Some((100, 120))).unwrap().2, 4700);
        assert_eq!((file("audio/wav", LARGEST_MEDIA, None).unwrap().2, file("video/mp4", 9000, None).unwrap().2), (393_200, 30_000));
        for (mime, size, text, want) in [("video/mp4", LARGEST_MEDIA + 1, None, "file_too_large"), ("audio/ogg", 5, None, "file_kind"), ("text/plain", 5, None, "file_kind"), ("image/gif", 5, None, "file_kind"), ("image/png", 0, None, "file_empty"), ("image/png", LARGEST + 1, None, "file_too_large"), ("text/plain", 5, Some((5, 4)), "bad_request"), ("text/plain", 5, Some((5, 31)), "bad_request")] {
            assert_eq!(file(mime, size, text).unwrap_err(), want);
        }
        let mut p = Part { message_id: 1, seq: 0, role: "user".into(), server_id: None, model: None, kind: "file".into(), meta: Some(r#"{"id":1}"#.into()), body: "a".into() };
        mark_gone(&[2, 1], &mut p);
        assert!(!p.meta.as_ref().unwrap().contains("gone"));
        mark_gone(&[2], &mut p);
        assert!(p.meta.take().unwrap().contains("gone"));
        // What a tool has read in a folder is in the browser too. Other results are here.
        let mut mark = |meta: &str, has: &[u64]| { (p.kind, p.meta) = ("result".into(), Some(meta.into())); mark_gone(has, &mut p); p.meta.take().unwrap() };
        assert_eq!(mark(r#"{"held":{"id":1},"id":"a"}"#, &[2]), r#"{"held":{"gone":true,"id":1},"id":"a"}"#);
        for meta in [r#"{"held":{"id":2},"id":"a"}"#, r#"{"id":"a"}"#] { assert_eq!(mark(meta, &[2]), meta) }
    }
    #[test]
    fn names() {
        for (a, b) in [("C:\\x\\a b.txt", "a b.txt"), ("../../etc/passwd", "passwd"), ("", "file"), ("a\r\nb\u{202e}txt", "abtxt"), ("שלום.pdf", "שלום.pdf")] { assert_eq!(clean(a), b) }
        assert_eq!(clean(&"ש".repeat(300)).len(), 200);
        for (a, b) in [("src/cart.ts:3-5", "src/cart.ts:3-5"), ("a.png", "a.png"), ("a/../../b", "b"), ("/etc/passwd", "passwd"), ("a//b", "b"), ("a\\b/c", "c"), ("a\nb/c\u{202e}", "ab/c"), ("", "file")] { assert_eq!(clean_path(a), b) }
        assert_eq!(clean_path(&"d/".repeat(150)), "file");
    }
    #[test]
    fn folders_have_to_be_private() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(auth::new_token());
        let p = |s: &str| base.join(s).to_str().unwrap().to_owned();
        assert_eq!(check_folder("files", None).unwrap_err().0, "files_path");
        assert_eq!(check_folder("/tmp/../x", None).unwrap_err().0, "files_path");
        check_folder(&p("a/b"), None).unwrap();
        assert_eq!(fs::metadata(p("a/b")).unwrap().mode() & 0o777, 0o700);
        assert_eq!(check_folder(&p("a/b"), Some("x")).unwrap_err().0, "files_missing");
        fs::set_permissions(p("a/b"), fs::Permissions::from_mode(0o750)).unwrap();
        assert_eq!(check_folder(&p("a/b"), None).unwrap_err().0, "files_open");
        fs::set_permissions(p("a/b"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(p("a"), fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(check_folder(&p("a/b"), None).unwrap_err().0, "files_open");
        fs::remove_dir_all(base).unwrap();
    }
}
