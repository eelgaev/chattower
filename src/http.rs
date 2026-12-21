//! Our own small HTTP/1.1 server side: one request per connection, strict
//! limits, and no buffer held while a connection waits.

use crate::pool::{MAX_BODY, MAX_HEAD};
use serde::{de::DeserializeOwned, Serialize};
use crate::os::FileExt;
use std::{fs::File, io, mem::MaybeUninit, sync::Arc, time::Duration};
use tokio::{io::{AsyncReadExt, AsyncWriteExt, Interest}, net::TcpStream, sync::{oneshot, Semaphore, SemaphorePermit, TryAcquireError}, time::{sleep, timeout, timeout_at, Instant}};

#[derive(Debug)]
pub enum Fail {
    /// An answer for the user: status and a code the frontend translates.
    Status(u16, &'static str),
    /// The connection is gone, there is nobody to answer.
    Gone,
    /// Our own fault: logged, and the user only sees "internal".
    Internal(String),
}
impl From<io::Error> for Fail { fn from(_: io::Error) -> Self { Fail::Gone } }
impl From<crate::store::Error> for Fail { fn from(e: crate::store::Error) -> Self { match e { crate::store::Error::Duplicate => Fail::Status(409, "already_exists"), e => Fail::Internal(e.to_string()) } } }

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Method { Get, Post, Delete }

#[derive(Debug)]
pub struct Request {
    pub method: Method,
    pub path: String,
    query: String,
    pub session: Option<String>,
    /// The cookie of somebody who is signing in somewhere else right now.
    pub sso: Option<String>,
    pub https: bool,
    body_len: usize,
    json: bool,
    /// A file, and not something that a form on another website could send.
    raw: bool,
    pub file_name: Option<String>,
    /// An API key: `Authorization: Bearer <key>`.
    pub bearer: Option<String>,
    cross_site: bool,
    /// A form, as a browser posts it.
    form: bool,
    /// Where the page that sent this is, like `https://chat.example`, as the browser tells it.
    pub origin: Option<String>,
    /// The name of the server that the browser asked for, maybe with a port.
    pub host: Option<String>,
}

/// `Ok(None)` means the head is not complete yet.
fn parse(d: &[u8]) -> Result<Option<(Request, usize)>, Fail> {
    const BAD: Fail = Fail::Status(400, "bad_request");
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut r = httparse::Request::new(&mut headers);
    let end = match r.parse(d) {
        Ok(httparse::Status::Complete(n)) => n,
        Ok(_) => return Ok(None),
        Err(httparse::Error::TooManyHeaders) => return Err(Fail::Status(431, "headers_too_large")),
        Err(_) => return Err(BAD),
    };
    let method = match r.method { Some("GET") => Method::Get, Some("POST") => Method::Post, Some("DELETE") => Method::Delete, _ => return Err(Fail::Status(405, "bad_method")) };
    let (path, query) = { let p = r.path.ok_or(BAD)?; p.split_once('?').unwrap_or((p, "")) };
    let (path, query) = (path.to_owned(), query.to_owned());
    if !path.starts_with('/') { return Err(BAD) }
    let mut q = Request { method, path, query, session: None, sso: None, https: false, body_len: 0, json: false, raw: false, file_name: None, bearer: None, cross_site: false, form: false, origin: None, host: None };
    let mut seen_len = false;
    for h in r.headers.iter() {
        let is = |n: &str| h.name.eq_ignore_ascii_case(n);
        if is("content-length") {
            // Two lengths, or anything but digits, is how requests get smuggled past proxies.
            if seen_len || h.value.is_empty() || !h.value.iter().all(u8::is_ascii_digit) { return Err(BAD) }
            seen_len = true;
            q.body_len = std::str::from_utf8(h.value).unwrap().parse().map_err(|_| Fail::Status(413, "too_large"))?;
        } else if is("transfer-encoding") {
            return Err(Fail::Status(411, "length_required"));
        } else if is("content-type") {
            q.json = h.value.to_ascii_lowercase().starts_with(b"application/json");
            q.raw = h.value.eq_ignore_ascii_case(b"application/octet-stream");
            q.form = h.value.eq_ignore_ascii_case(b"application/x-www-form-urlencoded");
        } else if is("origin") {
            q.origin = std::str::from_utf8(h.value).ok().filter(|o| o.len() <= 300 && *o != "null").map(str::to_owned);
        } else if is("host") {
            q.host = std::str::from_utf8(h.value).ok().filter(|h| h.len() <= 260 && !h.is_empty() && h.bytes().all(|c| c.is_ascii_alphanumeric() || b".-:[]".contains(&c))).map(str::to_ascii_lowercase);
        } else if is("x-file-name") {
            // In a header and not in the address, because addresses end up in log files.
            q.file_name = std::str::from_utf8(h.value).ok().and_then(decode);
        } else if is("sec-fetch-site") {
            q.cross_site = !matches!(h.value, b"same-origin" | b"none");
        } else if is("x-forwarded-proto") {
            q.https = h.value.eq_ignore_ascii_case(b"https");
        } else if is("authorization") {
            let v = std::str::from_utf8(h.value).unwrap_or("").trim();
            if v.get(..7).is_some_and(|w| w.eq_ignore_ascii_case("bearer ")) { q.bearer = Some(v[7..].trim().to_owned()) }
        } else if is("cookie") {
            let v = std::str::from_utf8(h.value).unwrap_or("");
            if let Some(s) = v.split(';').find_map(|c| c.trim().strip_prefix("session=")) { q.session = Some(s.to_owned()) }
            if let Some(s) = v.split(';').find_map(|c| c.trim().strip_prefix("sso=")) { q.sso = Some(s.to_owned()) }
        }
    }
    Ok(Some((q, end)))
}

/// Limit for all bodies except chat messages.
pub const SMALL: usize = 4096;

/// Where the memory for a body comes from: KB of shared room, or one fixed place.
pub enum Room { Kb(&'static Semaphore), Place(&'static Semaphore) }

/// How long a small body waits for room before the answer is "busy, try again".
const ROOM_WAIT: Duration = Duration::from_secs(3);
/// The same for a large one. It may wait longer, because it waits outside of the line for room, where it would hold
/// up every small one behind it.
const LARGE_WAIT: Duration = Duration::from_secs(30);
/// Large bodies that wait for room take turns here, so they get it in the order they came.
static LARGE: Semaphore = Semaphore::const_new(1);
/// How long a connection may wait for more of its request while nearly all connections are taken.
const CROWDED_WAIT: Duration = Duration::from_secs(2);
/// The longest pause in a body that is being read, while its room is held.
const PAUSE: Duration = Duration::from_secs(5);
/// What a body of more than `SMALL` bytes must keep up at least, in bytes per second: about a slow phone network.
const SLOWEST: u64 = 16 * 1024;

/// Room in KB. Small amounts wait their turn. A large one doesn't stand in the line for room, where it would hold up
/// every small one behind it until there is enough free for it: it waits for its turn among the large ones, then
/// takes the room as soon as it is there.
async fn kb(s: &'static Semaphore, n: u32) -> Result<SemaphorePermit<'static>, Fail> {
    const BUSY: Fail = Fail::Status(503, "server_busy");
    if n as usize <= 2 * SMALL / 1024 { return timeout(ROOM_WAIT, s.acquire_many(n)).await.map_err(|_| BUSY)?.map_err(|_| Fail::Gone) }
    let end = Instant::now() + LARGE_WAIT;
    let _turn = timeout_at(end, LARGE.acquire()).await.map_err(|_| BUSY)?.map_err(|_| Fail::Gone)?;
    loop {
        match s.try_acquire_many(n) {
            Ok(p) => return Ok(p),
            Err(TryAcquireError::Closed) => return Err(Fail::Gone),
            Err(TryAcquireError::NoPermits) if Instant::now() >= end => return Err(BUSY),
            Err(TryAcquireError::NoPermits) => sleep(Duration::from_millis(20)).await,
        }
    }
}

enum Head { Done(Box<Request>), More, NeedsRoom }

pub struct Conn {
    s: TcpStream,
    unread: bool,
    head_sent: bool,
    /// Events are kept from the browser while a helper of the model works.
    pub quiet: Option<Quiet>,
    /// Ids of the files in the chat that this browser still has.
    pub has: Arc<[u64]>,
    /// The name of the folder on the user's computer that is open next to the chat.
    pub folder: Option<String>,
    /// All connections, to see whether they are nearly used up.
    conns: Option<&'static Semaphore>,
    /// How long a write may wait for the other end to take what it has.
    pub patience: Duration,
}

/// The body of one request, read by another one: files on their way from the browser to a model.
pub struct Feed { s: TcpStream, left: u64, done: oneshot::Sender<()> }
impl Feed {
    /// Fills `b`. The browser has to send at least that much.
    pub async fn fill(&mut self, b: &mut [u8]) -> Result<(), Fail> {
        timeout(Duration::from_secs(30), self.s.read_exact(b)).await.map_err(|_| Fail::Gone)?.map_err(|_| Fail::Gone)?;
        self.left = self.left.saturating_sub(b.len() as u64);
        Ok(())
    }
    /// Lets the request that brought the files have its answer.
    pub fn finish(self) { if self.left == 0 { let _ = self.done.send(()); } }
}

/// What a helper has to report: its last words, and the web pages it found.
#[derive(Default)]
pub struct Quiet { pub text: String, pub sources: Vec<serde_json::Value> }

impl Conn {
    pub fn new(s: TcpStream) -> Self { Conn { s, unread: false, head_sent: false, quiet: None, has: Arc::default(), folder: None, conns: None, patience: Duration::from_secs(60) } }

    /// Whether nearly all connections are taken. Then a connection that waits for more of a request gets
    /// only `CROWDED_WAIT`: otherwise a few that send their requests slowly could keep everybody else out.
    fn crowded(&self) -> bool { self.conns.is_some_and(|c| c.available_permits() < 4) }

    /// `partial` limits how many half-received heads are kept in memory. When
    /// `conns` is nearly used up, connections that stay silent are dropped early.
    pub async fn read_request(&mut self, partial: &'static Semaphore, conns: &'static Semaphore) -> Result<Request, Fail> {
        self.conns = Some(conns);
        let start = Instant::now();
        let (mut carry, mut slot) = (Vec::new(), None);
        loop {
            match timeout(CROWDED_WAIT, self.s.readable()).await {
                Ok(r) => r?,
                Err(_) if self.crowded() || start.elapsed().as_secs() >= 30 => return Err(Fail::Gone),
                Err(_) => continue,
            }
            if start.elapsed().as_secs() >= 30 { return Err(Fail::Status(408, "timeout")) }
            match self.take_head(&mut carry, slot.is_some())? {
                Head::Done(r) => return Ok(*r),
                Head::More => {}
                Head::NeedsRoom => slot = Some(timeout(Duration::from_secs(10), partial.acquire()).await.map_err(|_| Fail::Gone)?.map_err(|_| Fail::Gone)?),
            }
        }
    }

    /// Looks at the next bytes without taking them out of the kernel's buffer.
    fn peek(&self, b: &mut [u8]) -> io::Result<usize> {
        // SAFETY: the bytes are initialized, and `peek` only writes initialized bytes into them.
        let raw = unsafe { &mut *(b as *mut [u8] as *mut [MaybeUninit<u8>]) };
        self.s.try_io(Interest::READABLE, || socket2::SockRef::from(&self.s).peek(raw))
    }

    // Not async, so the buffer lives on the stack and never in a waiting task.
    // Only the head is taken; the body stays in the kernel until there is room for it.
    fn take_head(&mut self, carry: &mut Vec<u8>, room: bool) -> Result<Head, Fail> {
        let mut b = [0u8; MAX_HEAD];
        let old = carry.len();
        let n = match self.peek(&mut b[..MAX_HEAD - old]) {
            Ok(0) => return Err(Fail::Gone),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(Head::More),
            Err(e) => return Err(e.into()),
        };
        self.unread = true;
        let found = if old == 0 { parse(&b[..n])? } else { carry.extend_from_slice(&b[..n]); parse(carry)? };
        if let Some((r, end)) = found {
            self.s.try_read(&mut b[..end - old])?;
            self.unread = r.body_len > 0;
            return Ok(Head::Done(Box::new(r)));
        }
        if old + n == MAX_HEAD { return Err(Fail::Status(431, "headers_too_large")) }
        if !room { return Ok(Head::NeedsRoom) }
        if old == 0 { carry.extend_from_slice(&b[..n]) }
        self.s.try_read(&mut b[..n])?;
        Ok(Head::More)
    }

    /// Waits until a small body has arrived completely, while the kernel still holds it.
    /// Somebody who sends only half of it therefore holds no memory, only a connection, and that not for long
    /// when they are nearly all taken.
    async fn wait_for(&self, len: usize) -> Result<(), Fail> {
        let start = Instant::now();
        while !self.arrived(len)? {
            if start.elapsed().as_secs() >= 10 || start.elapsed() >= CROWDED_WAIT && self.crowded() { return Err(Fail::Status(408, "timeout")) }
            sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    }
    fn arrived(&self, len: usize) -> Result<bool, Fail> {
        if len == 0 { return Ok(true) }
        let mut b = [0u8; SMALL];
        match self.peek(&mut b[..len]) {
            Ok(0) => Err(Fail::Gone),
            Ok(n) => Ok(n == len),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Reads and parses a JSON body. Memory is reserved first, so bodies wait for room in the pool.
    pub async fn json<T: DeserializeOwned>(&mut self, r: &Request, max: usize, room: Room) -> Result<(T, SemaphorePermit<'static>), Fail> {
        if !r.json { return Err(Fail::Status(415, "json_only")) }
        let (b, permit) = self.whole(r, max, room).await?;
        let v = serde_json::from_slice(&b).map_err(|_| Fail::Status(400, "bad_json"))?;
        Ok((v, permit))
    }

    /// Reads the fields of a form that a browser posted. Memory is reserved like for `json`.
    pub async fn form(&mut self, r: &Request, max: usize, room: Room) -> Result<(Vec<(String, String)>, SemaphorePermit<'static>), Fail> {
        if !r.form { return Err(Fail::Status(415, "bad_request")) }
        let (b, permit) = self.whole(r, max, room).await?;
        let b = std::str::from_utf8(&b).map_err(|_| Fail::Status(400, "bad_request"))?;
        Ok((fields(b), permit))
    }

    async fn whole(&mut self, r: &Request, max: usize, room: Room) -> Result<(Vec<u8>, SemaphorePermit<'static>), Fail> {
        if r.body_len > max.min(MAX_BODY) { return Err(Fail::Status(413, "too_large")) }
        // A small body arrives whole, and a large one its first part, before there is any room for it:
        // whoever announces a body and doesn't send it holds no room meanwhile.
        self.wait_for(r.body_len.min(SMALL)).await?;
        let permit = match room { Room::Kb(s) => kb(s, (2 * r.body_len).div_ceil(1024) as u32).await?, Room::Place(s) => s.acquire().await.map_err(|_| Fail::Gone)? };
        let mut b = Vec::with_capacity(r.body_len);
        // The room is held while the rest comes, so it has to come at a pace that fits its size.
        let end = Instant::now() + PAUSE + Duration::from_millis(r.body_len as u64 * 1000 / SLOWEST);
        while b.len() < r.body_len {
            let left = (r.body_len - b.len()) as u64;
            match timeout_at(end.min(Instant::now() + PAUSE), (&mut self.s).take(left).read_buf(&mut b)).await {
                Err(_) => return Err(Fail::Status(408, "timeout")),
                Ok(Ok(0) | Err(_)) => return Err(Fail::Gone),
                Ok(Ok(_)) => {}
            }
        }
        self.unread = false;
        Ok((b, permit))
    }

    /// Gets ready for a large body and returns its size; `piece` then passes it on without keeping any of it.
    pub fn body(&self, r: &Request, fast: bool) -> Result<usize, Fail> {
        if !r.raw { return Err(Fail::Status(415, "bad_request")) }
        if fast { let _ = socket2::SockRef::from(&self.s).set_recv_buffer_size(64 * 1024); }
        Ok(r.body_len)
    }
    /// Lets somebody else read the body. The other end tells when all of it was read.
    pub fn lend(&self, r: &Request, fast: bool) -> Result<(Feed, oneshot::Receiver<()>), Fail> {
        let left = self.body(r, fast)? as u64;
        let (done, read) = oneshot::channel();
        // A second handle of the same connection.
        Ok((Feed { s: TcpStream::from_std(socket2::SockRef::from(&self.s).try_clone()?.into())?, left, done }, read))
    }
    pub fn was_read(&mut self) { self.unread = false }
    /// Hands over the next piece of the `left` bytes and returns how many are left after it.
    pub async fn piece(&mut self, left: usize, each: &mut impl FnMut(&[u8])) -> Result<usize, Fail> {
        timeout(Duration::from_secs(30), self.s.readable()).await.map_err(|_| Fail::Status(408, "timeout"))??;
        let left = left - self.take(left, each)?;
        if left == 0 { self.unread = false }
        tokio::task::yield_now().await;
        Ok(left)
    }
    // Like `take_head`: not async, so that the buffer is on the stack.
    fn take(&self, left: usize, each: &mut impl FnMut(&[u8])) -> Result<usize, Fail> {
        let mut b = [0u8; 16 * 1024];
        match self.s.try_read(&mut b[..left.min(16 * 1024)]) {
            Ok(0) => Err(Fail::Gone),
            Ok(n) => { each(&b[..n]); Ok(n) }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(0),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn send_file(&mut self, f: &File, size: u64, kind: &str, extra: &str) -> Result<(), Fail> {
        self.head(200, kind, Some(size as usize), extra).await?;
        let mut at = 0;
        while at < size {
            timeout(Duration::from_secs(60), self.s.writable()).await.map_err(|_| Fail::Gone)??;
            at += self.pass(f, at, size - at)?;
            tokio::task::yield_now().await;
        }
        Ok(())
    }
    fn pass(&self, f: &File, at: u64, left: u64) -> Result<u64, Fail> {
        let mut b = [0u8; 16 * 1024];
        let n = f.read_at(&mut b[..left.min(16 * 1024) as usize], at)?;
        if n == 0 { return Err(Fail::Gone) }
        match self.s.try_write(&b[..n]) {
            Ok(n) => Ok(n as u64),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(0),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn write(&mut self, b: &[u8]) -> Result<(), Fail> {
        crate::pool::trim();
        timeout(self.patience, self.s.write_all(b)).await.map_err(|_| Fail::Gone)??;
        Ok(())
    }

    async fn head(&mut self, status: u16, kind: &str, len: Option<usize>, extra: &str) -> Result<(), Fail> {
        self.head_sent = true;
        let len = len.map(|n| format!("content-length: {n}\r\n")).unwrap_or_default();
        let h = format!("HTTP/1.1 {status} {}\r\ncontent-type: {kind}\r\n{len}{extra}x-content-type-options: nosniff\r\nconnection: close\r\n\r\n", reason(status));
        self.write(h.as_bytes()).await
    }

    pub async fn send(&mut self, status: u16, kind: &str, extra: &str, body: &[u8]) -> Result<(), Fail> {
        self.head(status, kind, Some(body.len()), extra).await?;
        self.write(body).await
    }

    pub async fn reply<T: Serialize>(&mut self, v: &T) -> Result<(), Fail> { self.reply_with(200, "", v).await }

    pub async fn reply_with<T: Serialize>(&mut self, status: u16, extra: &str, v: &T) -> Result<(), Fail> {
        let b = serde_json::to_vec(v).map_err(|e| Fail::Internal(e.to_string()))?;
        self.send(status, "application/json", &format!("cache-control: no-store\r\n{extra}"), &b).await
    }

    /// Starts an answer of unknown length; it ends when the connection closes.
    pub async fn stream(&mut self, kind: &str) -> Result<(), Fail> {
        self.head(200, kind, None, "cache-control: no-store\r\nx-accel-buffering: no\r\n").await
    }

    pub async fn event<T: Serialize>(&mut self, v: &T) -> Result<(), Fail> {
        if self.quiet.is_some() { return Ok(()) }
        let mut b = b"data: ".to_vec();
        serde_json::to_writer(&mut b, v).map_err(|e| Fail::Internal(e.to_string()))?;
        b.extend_from_slice(b"\n\n");
        self.write(&b).await
    }

    /// Keeps proxies from closing a quiet stream.
    pub async fn ping(&mut self) -> Result<(), Fail> { self.write(b": ping\n\n").await }

    /// Finishes when the browser has closed the connection.
    pub async fn gone(&self) {
        loop {
            if self.s.readable().await.is_err() { return }
            let mut b = [0u8; 64];
            match self.s.try_read(&mut b) {
                Ok(0) => return,
                Err(e) if e.kind() != io::ErrorKind::WouldBlock => return,
                _ => {}
            }
        }
    }

    /// Whether the head of the answer is out, so another status can't be sent anymore.
    pub fn started(&self) -> bool { self.head_sent }

    pub async fn fail(&mut self, f: Fail) {
        let (status, code) = match f {
            Fail::Gone => return,
            Fail::Status(s, c) => (s, c),
            Fail::Internal(e) => { eprintln!("error: {e}"); (500, "internal") }
        };
        // Like the waiting line for replies: browsers and API clients may ask again after a few seconds.
        let again = if code == "server_busy" { "retry-after: 5\r\n" } else { "" };
        if !self.head_sent { let _ = self.reply_with(status, again, &serde_json::json!({ "error": code })).await; }
    }

    pub async fn finish(&mut self) {
        if self.s.shutdown().await.is_err() || !self.unread { return }
        // Closing with unread data resets the connection and can lose our answer.
        let _ = timeout(Duration::from_secs(1), self.gone()).await;
    }
}

impl Request {
    /// A decoded value from the part of the address after `?`.
    pub fn param(&self, name: &str) -> Option<String> {
        decode(self.query.split('&').find_map(|p| p.strip_prefix(name)?.strip_prefix('='))?)
    }
    pub fn body_len(&self) -> usize { self.body_len }
    /// Whether another website sent this, like a form that posts back after signing in there.
    pub fn cross_site(&self) -> bool { self.cross_site }

    /// Blocks other websites from making a signed-in browser change something.
    pub fn check_origin(&self) -> Result<(), Fail> {
        if self.method != Method::Get && self.cross_site { Err(Fail::Status(403, "cross_site")) } else { Ok(()) }
    }
}

/// The fields of `a=1&b=%D7%A9`, without those that can't be decoded.
pub fn fields(s: &str) -> Vec<(String, String)> {
    s.split('&').filter_map(|p| { let (k, v) = p.split_once('=').unwrap_or((p, "")); Some((decode(k)?, decode(v)?)) }).filter(|(k, _)| !k.is_empty()).collect()
}

/// Decodes `%D7%A9` and `+`.
fn decode(s: &str) -> Option<String> {
    let v = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(v.len()), 0);
    while i < v.len() {
        let hex = |i: usize| v.get(i).and_then(|c| (*c as char).to_digit(16)).map(|d| d as u8);
        out.push(match (v[i], hex(i + 1), hex(i + 2)) { (b'%', Some(a), Some(b)) => { i += 2; a * 16 + b } (b'+', ..) => b' ', (c, ..) => c });
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn reason(s: u16) -> &'static str {
    match s { 200 => "OK", 202 => "Accepted", 302 => "Found", 400 => "Bad Request", 401 => "Unauthorized", 403 => "Forbidden", 404 => "Not Found", 405 => "Method Not Allowed", 408 => "Request Timeout", 409 => "Conflict", 411 => "Length Required", 413 => "Content Too Large", 415 => "Unsupported Media Type", 429 => "Too Many Requests", 431 => "Request Header Fields Too Large", 502 => "Bad Gateway", 503 => "Service Unavailable", 507 => "Insufficient Storage", _ => "Internal Server Error" }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn status(d: &str) -> u16 { match parse(d.as_bytes()) { Err(Fail::Status(s, _)) => s, Ok(Some(_)) => 200, Ok(None) => 0, _ => 1 } }

    #[test]
    fn good_request() {
        let raw = b"POST /api/x?a=1 HTTP/1.1\r\nContent-Length: 3\r\nContent-Type: application/json\r\nCookie: a=b; session=tok\r\n\r\nabc";
        let (r, n) = parse(raw).unwrap().unwrap();
        assert_eq!((r.path.as_str(), r.body_len, r.json, r.session.as_deref()), ("/api/x", 3, true, Some("tok")));
        assert_eq!(&raw[n..], b"abc");
        let (r, _) = parse("GET /s?x=1&q=%D7%A9+a%2&z HTTP/1.1\r\n\r\n".as_bytes()).unwrap().unwrap();
        assert_eq!((r.param("q").as_deref(), r.param("x").as_deref(), r.param("z")), (Some("ש a%2"), Some("1"), None));
    }
    #[test]
    fn broken_requests() {
        assert_eq!(status("GET / HTTP/1.1\r\nhost: x"), 0);
        assert_eq!(status("\0\0\0\0"), 400);
        assert_eq!(status("PUT / HTTP/1.1\r\n\r\n"), 405);
        assert_eq!(status("GET http://x/ HTTP/1.1\r\n\r\n"), 400);
        assert_eq!(status("POST / HTTP/1.1\r\ncontent-length: 1\r\ncontent-length: 2\r\n\r\n"), 400);
        assert_eq!(status("POST / HTTP/1.1\r\ncontent-length: +1\r\n\r\n"), 400);
        assert_eq!(status("POST / HTTP/1.1\r\ncontent-length: 99999999999999999999999\r\n\r\n"), 413);
        assert_eq!(status("POST / HTTP/1.1\r\ntransfer-encoding: chunked\r\n\r\n"), 411);
    }
    #[test]
    fn origin_host_and_forms() {
        let (r, _) = parse(b"POST / HTTP/1.1\r\nHost: Chat.Example:8443\r\nOrigin: https://chat.example:8443\r\nContent-Type: application/x-www-form-urlencoded\r\n\r\n").unwrap().unwrap();
        assert_eq!((r.host.as_deref(), r.origin.as_deref(), r.form), (Some("chat.example:8443"), Some("https://chat.example:8443"), true));
        let (r, _) = parse(b"POST / HTTP/1.1\r\nHost: a/b\r\nOrigin: null\r\n\r\n").unwrap().unwrap();
        assert_eq!((r.host, r.origin), (None, None));
        let (r, _) = parse(b"POST / HTTP/1.1\r\nHost: x\r\nX-File-Name: a%20b.txt\r\n\r\n").unwrap().unwrap();
        assert_eq!((r.host.as_deref(), r.file_name.as_deref()), (Some("x"), Some("a b.txt")));
        assert_eq!(fields("a=1&b=%D7%A9+x&&c&=d&e=%ff"), vec![("a".into(), "1".into()), ("b".into(), "ש x".into()), ("c".into(), "".into())]);
    }
    #[test]
    fn api_keys() {
        let key = |h: &str| parse(format!("GET / HTTP/1.1\r\n{h}\r\n\r\n").as_bytes()).unwrap().unwrap().0.bearer;
        assert_eq!(key("Authorization: Bearer ct-1 ").as_deref(), Some("ct-1"));
        assert_eq!(key("authorization: bearer ct-2").as_deref(), Some("ct-2"));
        assert_eq!(key("Authorization: Basic eDp5"), None);
        assert_eq!(key("Authorization: Béarer x"), None);
        assert_eq!(key("x: y"), None);
    }

    /// A browser's end and the server's end of a new connection, with the head of a JSON request already sent.
    async fn sent(head_len: usize, body: &[u8]) -> (tokio::net::TcpStream, Conn) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut b = tokio::net::TcpStream::connect(l.local_addr().unwrap()).await.unwrap();
        let (s, _) = l.accept().await.unwrap();
        b.write_all(format!("POST / HTTP/1.1\r\nContent-Type: application/json\r\nContent-Length: {head_len}\r\n\r\n").as_bytes()).await.unwrap();
        b.write_all(body).await.unwrap();
        (b, Conn::new(s))
    }
    fn leak(n: usize) -> &'static Semaphore { Box::leak(Box::new(Semaphore::new(n))) }
    async fn read(mut c: Conn, conns: &'static Semaphore, room: &'static Semaphore) -> Result<(), Fail> {
        let r = c.read_request(leak(1), conns).await?;
        c.json::<serde_json::Value>(&r, MAX_BODY, Room::Kb(room)).await.map(|_| ())
    }
    fn code(r: Result<(), Fail>) -> Option<u16> { match r { Ok(()) => Some(200), Err(Fail::Status(s, _)) => Some(s), _ => None } }
    /// A JSON body as long as `n`.
    fn body(n: usize) -> Vec<u8> { let mut b = vec![b' '; n]; b[..2].copy_from_slice(b"{}"); b }

    #[tokio::test]
    async fn announced_bodies_hold_no_room() {
        let (room, conns) = (leak(256), leak(64));
        // The largest body, announced and never sent.
        let (_quiet, c) = sent(MAX_BODY, b"").await;
        let waits = tokio::spawn(read(c, conns, room));
        sleep(Duration::from_millis(300)).await;
        assert_eq!(room.available_permits(), 256);
        // Everybody else goes on at once.
        let (_b, c) = sent(2, b"{}").await;
        assert_eq!(code(timeout(Duration::from_secs(1), read(c, conns, room)).await.unwrap()), Some(200));
        let (_b, c) = sent(100 * 1024, &body(100 * 1024)).await;
        assert_eq!(code(timeout(Duration::from_secs(1), read(c, conns, room)).await.unwrap()), Some(200));
        waits.abort();
    }

    #[tokio::test]
    async fn large_bodies_dont_stand_in_line() {
        let (room, conns) = (leak(256), leak(64));
        let _taken = room.acquire_many(200).await.unwrap();
        let (_b, c) = sent(60 * 1024, &body(60 * 1024)).await;
        let start = Instant::now();
        let large = tokio::spawn(read(c, conns, room));
        sleep(Duration::from_millis(100)).await;
        // There is room for a small one, and it doesn't wait behind the large one.
        let (_b, c) = sent(2, b"{}").await;
        assert_eq!(code(timeout(Duration::from_secs(1), read(c, conns, room)).await.unwrap()), Some(200));
        assert!(!large.is_finished());
        // The large one gets the room once it is free.
        sleep(Duration::from_millis(400)).await;
        drop(_taken);
        assert_eq!(code(timeout(Duration::from_secs(1), large).await.unwrap().unwrap()), Some(200));
        assert!(start.elapsed() >= Duration::from_millis(500) && start.elapsed() < ROOM_WAIT);
        assert_eq!(room.available_permits(), 256);
    }

    #[tokio::test]
    async fn bodies_that_stop_give_their_room_back() {
        let (room, conns) = (leak(256), leak(64));
        let (_b, c) = sent(MAX_BODY, &body(8 * 1024)).await;
        let start = Instant::now();
        let stopped = tokio::spawn(read(c, conns, room));
        sleep(Duration::from_millis(300)).await;
        assert_eq!(room.available_permits(), 256 - 240);
        assert_eq!(code(stopped.await.unwrap()), Some(408));
        assert!(start.elapsed() < PAUSE + Duration::from_secs(2));
        assert_eq!(room.available_permits(), 256);
    }

    #[tokio::test]
    async fn slow_bodies_dont_keep_connections_when_they_are_few() {
        let room = leak(256);
        let full = leak(1);
        // As the server does, every connection holds one of them while it is open: this one is the last.
        let _mine = full.acquire().await.unwrap();
        let (_b, crowded) = sent(100, b"{").await;
        let (_b, roomy) = sent(100, b"{").await;
        let start = Instant::now();
        let roomy = tokio::spawn(read(roomy, leak(64), room));
        assert_eq!(code(read(crowded, full, room).await), Some(408));
        assert!(start.elapsed() >= CROWDED_WAIT && start.elapsed() < CROWDED_WAIT + Duration::from_secs(1));
        // With connections to spare, the same body may take longer to come.
        sleep(Duration::from_secs(1)).await;
        assert!(!roomy.is_finished());
        roomy.abort();
    }

    #[test]
    fn other_sites_cannot_post() {
        let (r, _) = parse(b"POST / HTTP/1.1\r\nsec-fetch-site: cross-site\r\n\r\n").unwrap().unwrap();
        assert!(r.check_origin().is_err());
    }
}
