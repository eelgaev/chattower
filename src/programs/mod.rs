//! Programs that are used like models: Claude Code, Codex and opencode, for chats only. Each answer gets its own one
//! in the sandbox, without tools and without a network. All it can reach is a port of ours, and through it one address
//! of one API. The user's key is added on the way there, so the program never sees it.
//!
//! The rest of the app sees a normal server: `start` returns a call like any other. Its body is a line with the
//! model, the effort and the system prompt, and then the messages in the form that the program reads.

pub mod claude;
pub mod codex;
pub mod opencode;

use crate::{client::{self, err, Call, Error, Url}, llm, sandbox::{self, Caged, Plan}, store::Server, App, Turn};
use serde::Deserialize;
use serde_json::json;
use std::{io::Read, path::PathBuf, sync::Arc, time::Duration};
use tokio::{io::{AsyncReadExt, AsyncWriteExt, DuplexStream}, net::{TcpListener, TcpSocket, TcpStream}, task::JoinSet, time::timeout};

pub fn is(kind: &str) -> bool { [claude::KIND, codex::KIND, opencode::KIND].contains(&kind) }

/// The status of an answer that comes from here and not from the API. Its text begins with one of these.
const OWN: u16 = 599;
const CODES: [&str; 10] = ["sandbox_missing", "sandbox_unsupported", "sandbox_failed", "sandbox_blocked", "program_missing", "program_failed", "server_unreachable", "server_tls", "server_protocol", "server_connection"];

struct Broke { status: u16, text: String }
impl From<Error> for Broke { fn from(e: Error) -> Self { broke(if CODES.contains(&e.code) { e.code } else { "server_connection" }, e.detail) } }
impl From<std::io::Error> for Broke { fn from(e: std::io::Error) -> Self { broke("program_failed", e) } }
fn broke(code: &str, detail: impl ToString) -> Broke { Broke { status: OWN, text: format!("{code}: {}", detail.to_string()) } }

/// These are about the user's own account, so they get to see what the API said.
pub const OWN_ACCOUNT: [&str; 2] = ["own_key_refused", "program_refused"];

/// What an error from here means.
pub fn explain(e: Error) -> Error {
    if let Some(t) = e.detail.strip_prefix("599: ") { return Error { code: CODES.into_iter().find(|c| t.starts_with(c)).unwrap_or("program_failed"), detail: t.split_once(": ").map_or(t, |t| t.1).into() } }
    Error { code: match e.code { "server_key" => "own_key_refused", "server_status" => "program_refused", c => c }, ..e }
}

/// Where the program is. If nobody said, where its installer and package managers put it.
fn find(kind: &str, path: &str) -> Result<String, Broke> {
    let name = if kind == claude::KIND { "claude" } else { kind };
    let home = std::env::home_dir().into_iter().flat_map(|h| [h.join(".local/bin").join(name), h.join(format!(".{name}/bin")).join(name)]);
    let usual = ["/usr/local/bin", "/usr/bin"].into_iter().map(|d| PathBuf::from(d).join(name)).chain(home);
    // Updates put the new version next to the old one and change a link.
    let real = |p: PathBuf| std::fs::canonicalize(p).ok().filter(|p| p.is_file());
    let file = if path.is_empty() { usual.into_iter().find_map(real) } else { real(PathBuf::from(path)) };
    let file = file.and_then(|p| p.to_str().map(str::to_owned)).ok_or_else(|| broke("program_missing", path))?;
    let mut begin = [0; 2];
    let _ = std::fs::File::open(&file).and_then(|mut f| f.read(&mut begin));
    if &begin == b"#!" { return Err(broke("program_failed", format!("{file} is only a script that starts the program. Enter the path of the program itself"))) }
    Ok(file)
}

/// Starts a question whose body has `len` bytes.
pub fn start(app: &'static App, s: &Server, turn: Turn, len: usize) -> Call {
    let (ours, theirs) = tokio::io::duplex(4 * 1024);
    let s = s.clone();
    // It ends by itself when nobody listens any more.
    tokio::spawn(async move { Box::pin(serve(app, s, theirs, len)).await; drop(turn) });
    Call::over(ours)
}

async fn serve(app: &'static App, s: Server, io: DuplexStream, len: usize) {
    let mut q = Question { io, left: len, begun: false };
    let Err(e) = answer(app, &s, &mut q).await else { return };
    // Nothing can be done if the other side is gone too.
    if q.begun { q.event(&json!({ "type": "error", "error": { "type": if matches!(e.status, 429 | 529) { "overloaded_error" } else { "" }, "message": format!("{}: {}", e.status, e.text) } }).to_string()).await; return }
    let mut b = [0; 4096];
    while q.left > 0 { match q.io.read(&mut b).await { Ok(n) if n > 0 => q.left = q.left.saturating_sub(n), _ => return } }
    let _ = q.io.write_all(format!("HTTP/1.1 {} -\r\ncontent-length: {}\r\n\r\n{}", e.status, e.text.len(), e.text).as_bytes()).await;
}

/// The side of the app.
struct Question { io: DuplexStream, /// Bytes of the body that haven't arrived yet.
    left: usize, /// The answer has begun.
    begun: bool }

impl Question {
    /// More of the body.
    async fn fill(&mut self, b: &mut Vec<u8>) -> Result<(), Broke> {
        let mut piece = [0; 4096];
        let most = self.left.min(piece.len());
        match self.io.read(&mut piece[..most]).await { Ok(n) if n > 0 => { self.left -= n; b.extend_from_slice(&piece[..n]); Ok(()) } _ => Err(broke("program_failed", "the question is not complete")) }
    }

    /// Passes an event of the answer on. `false` if nobody wants it any more.
    async fn event(&mut self, json: &str) -> bool {
        let head = if std::mem::replace(&mut self.begun, true) { "" } else { "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n" };
        self.io.write_all(format!("{head}data: {json}\n\n").as_bytes()).await.is_ok()
    }
    /// The same in the form of OpenAI's API, for programs that have their own.
    async fn text(&mut self, t: &str) -> bool { self.event(&json!({ "choices": [{ "delta": { "content": t } }] }).to_string()).await }
    async fn think(&mut self, t: &str) -> bool { self.event(&json!({ "choices": [{ "delta": { "reasoning_content": t } }] }).to_string()).await }
    async fn tokens(&mut self, input: i64, output: i64) -> bool { self.event(&json!({ "usage": { "prompt_tokens": input, "completion_tokens": output } }).to_string()).await }
    async fn done(&mut self) { self.event("[DONE]").await; }

    /// Waits until nobody wants the answer any more.
    async fn gone(&mut self) { let _ = self.io.read(&mut [0]).await; }
}

#[derive(Deserialize, Default)]
struct Head { model: String, effort: String, system: String, /// Longest answer in tokens, if it is known.
    #[serde(default)] output: Option<i64> }

impl Head {
    /// Without any, the programs would use the one for working on code.
    fn system(&self) -> &str { if self.system.is_empty() { "You are a helpful assistant." } else { &self.system } }
    /// How OpenAI calls it.
    fn effort(&self) -> Option<&str> { match self.effort.as_str() { "" => None, "off" => Some("none"), "max" => Some("xhigh"), e => Some(e) } }
}

async fn answer(app: &'static App, s: &Server, q: &mut Question) -> Result<(), Broke> {
    let mut b = Vec::new();
    let end = loop { match b.iter().position(|c| *c == b'\n') { Some(n) => break n, None => q.fill(&mut b).await? } };
    let head: Head = serde_json::from_slice(&b[..end]).map_err(|e| broke("program_failed", e))?;
    b.drain(..=end);
    let paths = match s.kind.as_str() { claude::KIND => claude::PATHS, codex::KIND => codex::PATHS, _ => opencode::PATHS };
    let api = Arc::new(Api { app, url: llm::address(&s.base_url, &s.kind).ok_or_else(|| broke("program_failed", "the address is not valid"))?, kind: s.kind.clone(), key: s.api_key.clone(), paths });
    let (mut run, door) = Run::new(&s.kind, &s.program, &head).await?;
    let work = async { match s.kind.as_str() { claude::KIND => claude::ask(&mut run, q, b).await, codex::KIND => codex::ask(&mut run, &head, q, b).await, _ => opencode::ask(&mut run, &head, q, b).await } };
    tokio::select! { r = work => r, e = api.open(&door) => Err(e) }
}

/// Runs the program as for a question, but asks nothing. Returns its version.
pub async fn test(kind: &str, program: &str) -> client::Result<String> {
    let head = Head { model: if kind == claude::KIND { "opus" } else { "test" }.into(), ..Head::default() };
    let work = async {
        let (mut run, _door) = Run::new(kind, program, &head).await?;
        match kind { claude::KIND => claude::version(&mut run).await, codex::KIND => codex::version(&mut run, &head).await, _ => opencode::version(&mut run).await }
    };
    match timeout(Duration::from_secs(60), work).await { Ok(Ok(v)) => Ok(v), Ok(Err(e)) => Err(explain(Error { code: "", detail: format!("{}: {}", e.status, e.text) })), Err(_) => err("program_failed", "it did not answer in time") }
}

/// What a program has to do before the answer begins.
async fn soon<T>(work: impl std::future::Future<Output = Result<T, Broke>>) -> Result<T, Broke> { timeout(Duration::from_secs(120), work).await.unwrap_or_else(|_| Err(broke("program_failed", "it did not answer in time"))) }

/// Longest line that matters. Longer ones repeat the whole question or answer or are signatures of thoughts, and all we need is what they are about.
const LONGEST: usize = 16 * 1024;
/// How much is left of those, at their beginning and at their end.
const HEAD: usize = 512;
const TAIL: usize = 2048;

/// Finds the lines in what arrives in pieces.
#[derive(Default)]
struct Lines { buf: Vec<u8>, /// The beginning of the current line, if it is too long. Then `buf` only has its end.
    head: Option<Vec<u8>> }
impl Lines {
    /// The next one, or `None` if `buf` needs more. If its middle is missing, see `whole`.
    fn next(&mut self) -> Option<Vec<u8>> {
        let end = self.buf.iter().position(|b| *b == b'\n');
        if let Some(n) = end {
            let Some(mut cut) = self.head.take() else { return Some(self.buf.drain(..=n).collect()) };
            cut.extend_from_slice(&self.buf[n.saturating_sub(TAIL)..n]);
            self.buf.drain(..=n);
            return Some(cut);
        }
        if self.head.is_none() && self.buf.len() > LONGEST { self.head = Some(self.buf[..HEAD].to_vec()) }
        if self.head.is_some() { self.buf = self.buf[self.buf.len().saturating_sub(TAIL)..].to_vec() }
        None
    }
}
fn whole(line: &[u8]) -> bool { line.last() == Some(&b'\n') }
/// For lines that aren't whole. Quotes in a text have a backslash, so nobody can write something into an answer that looks like this.
fn has(line: &[u8], what: &str) -> bool { line.windows(what.len()).any(|w| w == what.as_bytes()) }
fn too_long() -> Broke { broke("program_failed", "too much of the answer came at once") }

/// A program in the sandbox.
struct Run { cage: Caged, lines: Lines, calls: Vec<TcpSocket> }

impl Run {
    async fn new(kind: &str, path: &str, head: &Head) -> Result<(Run, TcpListener), Broke> {
        let file = find(kind, path)?;
        let cage = match kind { claude::KIND => claude::start(&file, head), codex::KIND => codex::start(&file, head), _ => opencode::start(&file, head) }?;
        let mut run = Run { cage, lines: Lines::default(), calls: Vec::new() };
        let Some((door, calls)) = run.cage.doors().await else { return Err(run.ended().await) };
        run.calls = calls;
        Ok((run, door))
    }

    /// The next line of its output, unless it is too long. `None` at the end. Nothing is lost when this is dropped while it waits.
    async fn line(&mut self) -> Result<Option<Vec<u8>>, Broke> { loop { match self.any().await? { Some(l) if !whole(&l) => {} l => return Ok(l) } } }
    /// Also those that are too long.
    async fn any(&mut self) -> Result<Option<Vec<u8>>, Broke> {
        loop {
            if let Some(l) = self.lines.next() { return Ok(Some(l)) }
            if !self.cage.read(&mut self.lines.buf).await? { return Ok(None) }
        }
    }

    /// It stops reading when it has ended, and then its last words say why.
    async fn send(&mut self, b: &[u8]) -> Result<(), Broke> { if self.cage.write(b).await.is_err() { while self.line().await?.is_some() {} return Err(self.ended().await) } Ok(()) }

    async fn ended(&mut self) -> Broke {
        match self.cage.problem().await { Some(e) => e.into(), None => broke("program_failed", format!("it ended with code {}. {}", self.cage.code().await, self.cage.complaints())) }
    }
}

/// What waits behind the door.
struct Api { app: &'static App, url: Url, kind: String, key: String, paths: &'static [&'static str] }

impl Api {
    /// Serves until something goes wrong with the API. The programs would try again for minutes, and nobody would know why.
    async fn open(self: &Arc<Self>, door: &TcpListener) -> Broke {
        // All of them end together with this.
        let mut all = JoinSet::new();
        loop {
            tokio::select! {
                s = door.accept(), if all.len() < 4 => { let (s, me) = (match s { Ok(s) => s.0, Err(e) => return e.into() }, self.clone()); all.spawn(async move { Box::pin(me.pass(s)).await }); }
                // It may hang up on us whenever it likes.
                Some(r) = all.join_next() => if let Ok(Ok(Some(e))) = r { return e }
            }
        }
    }

    /// Passes one question on, and the answer back. Anything else that the program might want isn't there.
    /// Returns what went wrong with the API.
    async fn pass(&self, mut s: TcpStream) -> std::io::Result<Option<Broke>> {
        let (mut b, mut have) = (vec![0; 2048], 0);
        let (head, len, at) = loop {
            let n = s.read(&mut b[have..]).await?;
            if n == 0 { return Ok(None) }
            have += n;
            let mut h = [httparse::EMPTY_HEADER; 64];
            let mut r = httparse::Request::new(&mut h);
            match r.parse(&b[..have]) {
                Ok(httparse::Status::Complete(at)) => {
                    let path = r.path.unwrap_or("");
                    if r.method != Some("POST") || !self.paths.contains(&path) { return refuse(&mut s, 404).await }
                    let Some(len) = r.headers.iter().find(|h| h.name.eq_ignore_ascii_case("content-length")).and_then(|h| std::str::from_utf8(h.value).ok()?.parse::<usize>().ok()) else { return refuse(&mut s, 411).await };
                    let mut head = llm::sign(&self.kind, &self.key);
                    for h in r.headers.iter().filter(|h| wanted(h.name)) { if let Ok(v) = std::str::from_utf8(h.value) { head += &format!("{}: {v}\r\n", h.name.to_ascii_lowercase()) } }
                    let mut url = self.url.clone();
                    url.path += &path["/v1".len()..];
                    break ((url, head), len, at);
                }
                Ok(_) if have < 16 * 1024 => if have == b.len() { b.resize(2 * have, 0) },
                _ => return refuse(&mut s, 400).await,
            }
        };
        b.truncate(have);
        b.drain(..at);
        let work = async {
            let mut call = Call::open(self.app, &head.0, "POST", &head.1, len).await?;
            let mut left = len;
            while left > 0 {
                if b.is_empty() { b.resize(8 * 1024, 0); let n = s.read(&mut b).await?; if n == 0 { return err("server_connection", "the program stopped in the middle of its question") } b.truncate(n) }
                b.truncate(left);
                call.write(&b).await?;
                left -= b.len();
                b.clear();
            }
            b = Vec::new();
            call.response().await
        };
        let mut r = match work.await { Ok(r) => r, Err(e) => return Ok(Some(e.into())) };
        let mut b = Vec::new();
        if r.status != 200 {
            while b.len() < 2048 && matches!(timeout(Duration::from_secs(5), r.read(&mut b)).await, Ok(Ok(true))) {}
            return Ok(Some(Broke { status: r.status, text: String::from_utf8_lossy(&b).into_owned() }));
        }
        s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: {}\r\nconnection: close\r\n\r\n", if r.events { "text/event-stream" } else { "application/json" }).as_bytes()).await?;
        loop {
            match r.read(&mut b).await { Ok(true) => {} Ok(false) => return Ok(None), Err(e) => return Ok(Some(e.into())) }
            s.write_all(&b).await?;
            b.clear();
        }
    }
}

/// The rest is about the connection to us, and we have our own for the other one.
fn wanted(header: &str) -> bool { !["host", "connection", "content-length", "content-type", "transfer-encoding", "accept-encoding", "expect", "x-api-key", "authorization", "cookie"].iter().any(|h| header.eq_ignore_ascii_case(h)) }

async fn refuse(s: &mut TcpStream, status: u16) -> std::io::Result<Option<Broke>> { s.write_all(format!("HTTP/1.1 {status} -\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").as_bytes()).await.map(|_| None) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn errors() {
        let e = |code, detail: &str| { let e = explain(Error { code, detail: detail.into() }); (e.code, e.detail) };
        assert_eq!(e("server_status", "599: sandbox_failed: bwrap: no"), ("sandbox_failed", "bwrap: no".into()));
        assert_eq!(e("server_status", "400: too long"), ("program_refused", "400: too long".into()));
        assert_eq!(e("server_key", "401: no").0, "own_key_refused");
        assert_eq!(e("server_busy", "429: wait").0, "server_busy");
        assert!(wanted("anthropic-beta") && wanted("User-Agent") && !wanted("X-Api-Key") && !wanted("Authorization"));
        assert!(find("codex", "/nowhere").err().unwrap().text.starts_with("program_missing"));
    }
    #[test]
    fn long_lines_lose_their_middle() {
        let (mut l, mut found) = (Lines::default(), Vec::new());
        for piece in [&b"a\nb"[..], b"c\n", b"<", &[b'x'; 9000], &[b'x'; 9000], b"xx", b">\nd\n", &[b'y'; 17000], b"\ne\n"] {
            l.buf.extend_from_slice(piece);
            while let Some(n) = l.next() { found.push(String::from_utf8(n).unwrap()) }
        }
        let (x, y) = (format!("<{}{}>", "x".repeat(HEAD - 1), "x".repeat(TAIL - 1)), "y".repeat(HEAD + TAIL));
        assert_eq!(found, ["a\n", "bc\n", &x, "d\n", &y, "e\n"]);
        assert!(whole(b"a\n") && !whole(x.as_bytes()) && has(x.as_bytes(), "x>") && !has(b"", "a"));
    }
}
