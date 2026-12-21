//! A small HTTP/1.1 client for LLM servers, tool servers and web search.

use crate::{dns, App};
use std::{net::{IpAddr, Ipv4Addr, SocketAddr}, time::Duration};
use tokio::{io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt}, net::{TcpSocket, TcpStream}, time::timeout};
use tokio_rustls::rustls::pki_types::ServerName;

/// `code` is for everyone and gets translated; `detail` may name addresses, so only admins see it.
#[derive(Debug)]
pub struct Error { pub code: &'static str, pub detail: String }
pub type Result<T> = std::result::Result<T, Error>;
pub fn err<T>(code: &'static str, detail: impl ToString) -> Result<T> { Err(Error { code, detail: detail.to_string() }) }
impl From<std::io::Error> for Error { fn from(e: std::io::Error) -> Self { Error { code: "server_connection", detail: e.to_string() } } }

#[derive(Debug, Clone, PartialEq)]
pub struct Url {
    tls: bool,
    host: String,
    port: u16,
    /// Empty, or everything from the first slash on.
    pub path: String,
    /// Users chose this address, so it must not lead into the network of this computer.
    pub outside: bool,
}

impl Url {
    pub fn parse(s: &str) -> Option<Url> {
        let s = s.trim();
        if !s.bytes().all(|b| b.is_ascii_graphic()) || s.contains(['#', '"', '\\']) { return None }
        let (tls, rest) = if let Some(r) = s.strip_prefix("https://") { (true, r) } else { (false, s.strip_prefix("http://")?) };
        let (addr, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
        // A name before @ would be taken for the server by some, and for a user by others. In the path, it is fine.
        if addr.contains('@') { return None }
        let (host, port) = if let Some(v6) = addr.strip_prefix('[') { let (h, p) = v6.split_once(']')?; (h, p.strip_prefix(':')) } else { match addr.split_once(':') { Some((h, p)) => (h, Some(p)), None => (addr, None) } };
        if host.is_empty() || path.starts_with('?') { return None }
        let port = match port { Some(p) => p.parse().ok()?, None if tls => 443, None => 80 };
        Some(Url { tls, host: host.into(), port, path: path.into(), outside: false })
    }

    /// Whether a key for this address may go to `to` as well.
    pub fn shares_key(&self, to: &Url) -> bool { self.host.eq_ignore_ascii_case(&to.host) && (to.tls, to.port) == if to.tls && !self.tls { (true, 443) } else { (self.tls, self.port) } }
    pub fn host(&self) -> &str { &self.host }
    /// Nobody on the way can read along.
    pub fn is_private(&self) -> bool { self.tls }

    /// Where a link in an answer from here leads to. Another server is only fine if nobody can listen on the way.
    pub fn join(&self, link: &str) -> Option<Url> {
        let link: String = link.trim().bytes().map(|b| if b.is_ascii_graphic() && !b"@#\"\\".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        if link.starts_with("//") { return Url::parse(&format!("https:{link}")) }
        if link.starts_with("http://") || link.starts_with("https://") { return Url::parse(&link).filter(|u| u.tls || (u.tls, &u.host, u.port) == (self.tls, &self.host, self.port)) }
        let dir = if link.starts_with('/') { "" } else { self.path.split('?').next().and_then(|p| p.rfind('/').map(|i| &p[..=i])).unwrap_or("/") };
        (!link.is_empty()).then(|| Url { path: format!("{dir}{link}"), ..self.clone() })
    }
}

impl std::fmt::Display for Url {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let (a, b) = if self.host.contains(':') { ("[", "]") } else { ("", "") };
        write!(f, "{}://{a}{}{b}", if self.tls { "https" } else { "http" }, self.host)?;
        if self.port != if self.tls { 443 } else { 80 } { write!(f, ":{}", self.port)? }
        f.write_str(&self.path)
    }
}

trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

/// A request whose head is sent; the caller writes the body, then calls `response`.
pub struct Call { io: Box<dyn Io> }

impl Call {
    /// For somebody on this computer who speaks HTTP. The head of the request isn't sent.
    pub fn over(io: impl AsyncRead + AsyncWrite + Send + Unpin + 'static) -> Call { Call { io: Box::new(io) } }

    /// `headers` are complete lines. Bodies are JSON unless these say something else.
    pub async fn open(app: &App, u: &Url, method: &str, headers: &str, body_len: usize) -> Result<Call> {
        let Ok(io) = timeout(Duration::from_secs(15), connect(app, u)).await else { return err("server_unreachable", format!("{} did not answer in time", u.host)) };
        let mut call = Call { io: io? };
        let host = if u.host.contains(':') { format!("[{}]", u.host) } else { u.host.clone() };
        let kind = if headers.starts_with("content-type:") { "" } else { "content-type: application/json\r\n" };
        let agent = if headers.contains("\r\nuser-agent:") { "" } else { "user-agent: ChatTower\r\n" };
        call.write(format!("{method} {} HTTP/1.1\r\nhost: {host}:{}\r\n{headers}{agent}{kind}content-length: {body_len}\r\nconnection: close\r\n\r\n", u.path, u.port).as_bytes()).await?;
        Ok(call)
    }

    pub async fn write(&mut self, b: &[u8]) -> Result<()> {
        match timeout(Duration::from_secs(60), self.io.write_all(b)).await { Ok(r) => Ok(r?), Err(_) => err("server_connection", "the server stopped reading") }
    }

    pub async fn response(mut self) -> Result<Response> {
        self.io.flush().await?;
        let (mut buf, mut have) = (vec![0u8; 4096], 0);
        loop {
            let n = self.io.read(&mut buf[have..]).await?;
            if n == 0 { return err("server_connection", "the server closed the connection without a full answer") }
            have += n;
            let mut h = [httparse::EMPTY_HEADER; 64];
            let mut r = httparse::Response::new(&mut h);
            let Ok(s) = r.parse(&buf[..have]) else { return err("server_protocol", "the answer is not HTTP") };
            if let httparse::Status::Complete(at) = s {
                let status = r.code.unwrap_or(0);
                if (100..200).contains(&status) { buf.copy_within(at..have, 0); have -= at; continue }
                let get = |n: &str| r.headers.iter().find(|h| h.name.eq_ignore_ascii_case(n)).and_then(|h| std::str::from_utf8(h.value).ok());
                let body = if get("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) { Body::Chunked(Chunked::Size(0, false)) }
                    else if let Some(n) = get("content-length").and_then(|v| v.trim().parse().ok()) { Body::Length(n) } else { Body::UntilClose };
                let text = |n: &str| get(n).map(str::to_owned);
                let (session, location, etag, events) = (text("mcp-session-id"), text("location"), text("etag"), get("content-type").is_some_and(|t| t.starts_with("text/event-stream")));
                return Ok(Response { io: self.io, buf, at, have, body, status, session, location, etag, events });
            }
            if have == buf.len() { if have >= 16384 { return err("server_protocol", "the headers are too long") } buf.resize(have * 2, 0) }
        }
    }
}

/// With small buffers, because Linux counts them as our memory. By default they can grow to megabytes.
async fn open(to: SocketAddr) -> std::io::Result<TcpStream> {
    let s = if to.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
    // What doesn't fit waits in our own pool, so `connect` limits that too.
    s.set_recv_buffer_size(16 * 1024)?;
    s.set_send_buffer_size(16 * 1024)?;
    s.connect(to).await
}

/// Whether an address is on the internet, and not on this computer or in the network around it.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(matches!(a, 0 | 10 | 127 | 224..) || (a, b) == (169, 254) || (a, b) == (192, 168) || (a, b, c) == (192, 0, 0) || a == 172 && b & 0xf0 == 16 || a == 100 && b & 0xc0 == 64 || a == 198 && b & 0xfe == 18)
        }
        IpAddr::V6(ip) => {
            let s = ip.segments();
            let inner = |a: u16, b: u16| public(Ipv4Addr::from((u32::from(a) << 16) | u32::from(b)).into());
            match s {
                // These carry an older address, which is what counts.
                [0, 0, 0, 0, 0, 0xffff, a, b] | [0x64, 0xff9b, 0, 0, 0, 0, a, b] | [0x2002, a, b, ..] => inner(a, b),
                // Everything that was given out so far.
                _ => s[0] & 0xe000 == 0x2000,
            }
        }
    }
}

/// Whether an address leads back to this computer, or to its neighbours: in a home, they all have addresses that look public.
/// Nothing is sent to find out.
fn near(to: SocketAddr) -> bool {
    let from = std::net::UdpSocket::bind(if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).and_then(|s| { s.connect(to)?; s.local_addr() });
    match (from.map(|a| a.ip()), to.ip()) { (Ok(IpAddr::V6(a)), IpAddr::V6(b)) => a.segments()[..4] == b.segments()[..4], (Ok(a), b) => a == b, _ => false }
}

async fn connect(app: &App, u: &Url) -> Result<Box<dyn Io>> {
    let mut ips = dns::lookup(&u.host).await;
    if ips.is_empty() { return err("server_unreachable", format!("no address found for {}", u.host)) }
    if u.outside { ips.retain(|ip| public(*ip) && !near((*ip, u.port).into())); if ips.is_empty() { return err("server_private", &u.host) } }
    let mut last = String::new();
    for ip in ips.into_iter().take(4) {
        match timeout(Duration::from_secs(5), open((ip, u.port).into())).await {
            Ok(Ok(s)) => {
                let _ = s.set_nodelay(true);
                if !u.tls { return Ok(Box::new(s)) }
                let Ok(name) = ServerName::try_from(u.host.clone()) else { return err("server_address", "the name is not valid for HTTPS") };
                return match app.tls.connect_with(name, s, |c| c.set_buffer_limit(Some(16 * 1024))).await { Ok(t) => Ok(Box::new(t)), Err(e) => err("server_tls", e) };
            }
            Ok(Err(e)) => last = format!("{}:{}: {e}", u.host, u.port),
            Err(_) => last = format!("{}:{}: no answer", u.host, u.port),
        }
    }
    err("server_unreachable", last)
}

enum Body { Length(u64), Chunked(Chunked), UntilClose, Done }

pub struct Response {
    io: Box<dyn Io>,
    buf: Vec<u8>,
    at: usize,
    have: usize,
    body: Body,
    pub status: u16,
    /// Only tool servers have sessions.
    pub session: Option<String>,
    /// Redirects are only reported: following them could hand the key to somebody else.
    pub location: Option<String>,
    /// Which version of something this is.
    pub etag: Option<String>,
    /// The answer is an event stream.
    pub events: bool,
}

impl Response {
    /// Adds the next decoded bytes to `out`; `false` means the answer is complete.
    /// Safe to drop while waiting: nothing is taken from the buffer before it is in `out`.
    pub async fn read(&mut self, out: &mut Vec<u8>) -> Result<bool> {
        if matches!(self.body, Body::Done | Body::Length(0)) { return Ok(false) }
        if self.at == self.have {
            (self.at, self.have) = (0, 0);
            self.have = self.io.read(&mut self.buf).await?;
            if self.have == 0 { return if matches!(self.body, Body::UntilClose) { Ok(false) } else { err("server_connection", "the server stopped in the middle of its answer") } }
        }
        let b = &self.buf[self.at..self.have];
        self.at = self.have;
        match &mut self.body {
            Body::Length(left) => { let n = (b.len() as u64).min(*left); *left -= n; out.extend_from_slice(&b[..n as usize]) }
            Body::Chunked(c) => match c.feed(b, out) { Some(true) => self.body = Body::Done, Some(false) => {}, None => return err("server_protocol", "the answer is badly encoded") },
            _ => out.extend_from_slice(b),
        }
        Ok(true)
    }

    /// Turns an error answer into an `Error`.
    pub async fn check(&mut self) -> Result<()> {
        if (200..300).contains(&self.status) { return Ok(()) }
        if let Some(l) = &self.location { return err("server_status", format!("{}: the address moved to {l}", self.status)) }
        let mut out = Vec::new();
        while out.len() < 1024 && matches!(timeout(Duration::from_secs(5), self.read(&mut out)).await, Ok(Ok(true))) {}
        out.truncate(1024);
        err(match self.status { 401 | 403 => "server_key", 429 | 529 => "server_busy", _ => "server_status" }, format!("{}: {}", self.status, String::from_utf8_lossy(&out)))
    }
}

/// Decoder for chunked answers.
enum Chunked { Size(u64, bool), Extension(u64), Data(u64), DataEnd, Trailer(bool) }

impl Chunked {
    /// `Some(true)` when the last chunk was read, `None` if the encoding is broken.
    fn feed(&mut self, mut b: &[u8], out: &mut Vec<u8>) -> Option<bool> {
        while let Some(&c) = b.first() {
            if let Chunked::Data(left) = self {
                let n = (b.len() as u64).min(*left);
                out.extend_from_slice(&b[..n as usize]);
                b = &b[n as usize..];
                *left -= n;
                if *left == 0 { *self = Chunked::DataEnd }
                continue;
            }
            b = &b[1..];
            let after_size = |n| if n == 0 { Chunked::Trailer(true) } else { Chunked::Data(n) };
            *self = match (&*self, c) {
                (Chunked::Size(n, any), b'\r') => Chunked::Size(*n, *any),
                (Chunked::Size(n, true), b'\n') => after_size(*n),
                (Chunked::Size(n, true), b';' | b' ') => Chunked::Extension(*n),
                (Chunked::Size(n, _), c) if *n < 1 << 40 => Chunked::Size(n * 16 + (c as char).to_digit(16)? as u64, true),
                (Chunked::Extension(n), b'\n') => after_size(*n),
                (Chunked::Extension(n), _) => Chunked::Extension(*n),
                (Chunked::DataEnd, b'\r') => Chunked::DataEnd,
                (Chunked::DataEnd, b'\n') => Chunked::Size(0, false),
                (Chunked::Trailer(true), b'\n') => return Some(true),
                (Chunked::Trailer(_), b'\n') => Chunked::Trailer(true),
                (Chunked::Trailer(empty), b'\r') => Chunked::Trailer(*empty),
                (Chunked::Trailer(_), _) => Chunked::Trailer(false),
                _ => return None,
            };
        }
        Some(false)
    }
}

/// Escapes one part of a path or query.
pub fn percent(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn addresses() {
        let u = |s| Url::parse(s).map(|u| (u.tls, u.host, u.port, u.path));
        assert_eq!(u("http://10.0.0.2:8090"), Some((false, "10.0.0.2".into(), 8090, "".into())));
        assert_eq!(u(" https://a.example/mcp/?k=1 "), Some((true, "a.example".into(), 443, "/mcp/?k=1".into())));
        assert_eq!(u("http://[::1]:9/x"), Some((false, "::1".into(), 9, "/x".into())));
        assert_eq!(u("https://discord.com/api/users/@me"), Some((true, "discord.com".into(), 443, "/api/users/@me".into())));
        for bad in ["ftp://x", "http://", "http://a b", "http://x\r\nh: y", "http://u@x", "http://u@x/@", "http://x:1@y/", "http://x:99999", "http://x?a"] { assert_eq!(u(bad), None, "{bad}") }
    }
    #[test]
    fn neighbours() {
        for (a, yes) in [("127.0.0.1:80", true), ("[::1]:80", true), ("127.0.0.2:80", false)] { assert_eq!(near(a.parse().unwrap()), yes, "{a}") }
    }
    #[test]
    fn links() {
        let u = Url::parse("http://a:81/dav/me").unwrap();
        for (link, to) in [("/x", "http://a:81/x"), ("y/z", "http://a:81/dav/y/z"), ("http://a:81/q", "http://a:81/q"), ("https://b/q", "https://b/q"), ("//b/q", "https://b/q"), ("/a b@c/\u{e9}", "http://a:81/a%20b%40c/%C3%A9")] { assert_eq!(u.join(link).unwrap().to_string(), to) }
        for bad in ["", "http://a/q", "http://b:81/q"] { assert_eq!(u.join(bad), None, "{bad}") }
        assert_eq!(Url::parse("https://[::1]:9").unwrap().to_string(), "https://[::1]:9");
    }
    #[test]
    fn chunks_split_anywhere() {
        let wire = b"5;x=1\r\nhello\r\n7\r\n, world\r\n0\r\nt: 1\r\n\r\n";
        for size in 1..wire.len() {
            let (mut c, mut out, mut done) = (Chunked::Size(0, false), Vec::new(), false);
            for p in wire.chunks(size) { done = c.feed(p, &mut out).unwrap() }
            assert_eq!((out.as_slice(), done), (&b"hello, world"[..], true));
        }
        assert!(Chunked::Size(0, false).feed(b"zz\r\n", &mut Vec::new()).is_none());
        assert!(Chunked::Size(0, false).feed(b"\r\n", &mut Vec::new()).is_none());
    }
}
