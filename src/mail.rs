//! Sends plain-text emails over SMTP, such as password reset and address check links.
//!
//! The caller finds the server's addresses and passes them in, with the TLS settings it uses everywhere,
//! so the server's own DNS client, root certificates and extra CA apply here too:
//! `mail::send(&smtp, &dns::lookup(&smtp.host).await, &app.tls, to, subject, text).await`.
//! Only admins set the mail server, so addresses on the local network are allowed.
//!
//! One email per connection, and the whole send takes at most 30 seconds. Error codes:
//! `mail_settings` (the admin's settings), `mail_invalid` (address, subject or text), `mail_connection`,
//! `mail_tls`, `mail_login`, `mail_refused` (the server said no), `mail_timeout` and `mail_protocol`.

use std::{net::{IpAddr, SocketAddr}, time::{Duration, SystemTime, UNIX_EPOCH}};
use tokio::{io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt}, net::{TcpSocket, TcpStream}, time::timeout};
use tokio_rustls::{client::TlsStream, rustls::pki_types::ServerName, TlsConnector};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    /// TLS from the start, usually on port 465.
    Tls,
    /// TLS after STARTTLS, usually on port 587. If the server doesn't offer it, nothing is sent.
    StartTls,
    /// No encryption at all: only for a mail server on this computer.
    Plain,
}

impl Security {
    pub fn parse(s: &str) -> Option<Security> { match s { "tls" => Some(Security::Tls), "starttls" => Some(Security::StartTls), "plain" => Some(Security::Plain), _ => None } }
}

/// The admin's mail settings. Not `Debug`, so the password can't end up in a log.
#[derive(Clone, PartialEq, Eq)]
pub struct Smtp {
    pub host: String,
    pub port: u16,
    pub security: Security,
    /// Empty means no sign-in.
    pub username: String,
    pub password: String,
    /// "Name <a@b.c>" or "a@b.c".
    pub from: String,
}

/// `code` is for everyone and gets translated; `detail` may quote the mail server, so only admins see it.
#[derive(Debug)]
pub struct Error { pub code: &'static str, pub detail: String }
fn err<T>(code: &'static str, detail: impl ToString) -> Result<T, Error> { Err(Error { code, detail: detail.to_string() }) }

const TOTAL: Duration = Duration::from_secs(30);
const READ: Duration = Duration::from_secs(15);
const CONNECT: Duration = Duration::from_secs(10);
/// RFC 5321 allows 512 bytes per reply line; some servers send more.
const MAX_LINE: usize = 4096;
const MAX_REPLY: usize = 16 * 1024;
/// Links and a few sentences; the message is built in memory.
pub const MAX_TEXT: usize = 64 * 1024;
const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Checks the settings without connecting, e.g. before saving them.
pub fn check(s: &Smtp) -> Result<(), Error> {
    let host = s.host.trim_end_matches('.');
    if host.is_empty() || host.len() > 253 || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_:[]".contains(&b)) { return err("mail_settings", "the mail server's name is not valid") }
    if s.port == 0 { return err("mail_settings", "the port is missing") }
    if s.security == Security::Plain && !local(host) { return err("mail_settings", "without encryption, only a mail server on this computer may be used") }
    if [&s.username, &s.password].iter().any(|v| v.len() > 255 || v.chars().any(char::is_control)) { return err("mail_settings", "the user name or password is too long or has control characters") }
    if sender(&s.from).is_none() { return err("mail_settings", "the sender address is not valid") }
    Ok(())
}

/// Sends one email. `ips` are the addresses of `s.host`; the first four are tried in order.
pub async fn send(s: &Smtp, ips: &[IpAddr], tls: &TlsConnector, to: &str, subject: &str, text: &str) -> Result<(), Error> {
    send_within(s, ips, tls, to, subject, text, TOTAL, READ).await
}

#[allow(clippy::too_many_arguments)]
async fn send_within(s: &Smtp, ips: &[IpAddr], tls: &TlsConnector, to: &str, subject: &str, text: &str, total: Duration, read: Duration) -> Result<(), Error> {
    check(s)?;
    let Some((name, from)) = sender(&s.from) else { return err("mail_settings", "the sender address is not valid") };
    let Some(to) = address(to.trim()) else { return err("mail_invalid", "the address is not valid") };
    if subject.len() > 1000 || subject.chars().any(char::is_control) { return err("mail_invalid", "the subject is too long or has control characters") }
    if text.len() > MAX_TEXT { return err("mail_invalid", "the text is too long") }
    if s.security == Security::Plain && ips.iter().any(|ip| !ip.is_loopback()) { return err("mail_settings", "without encryption, only a mail server on this computer may be used") }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let id = format!("{:x}.{}", now.as_nanos(), crate::auth::hex(&crate::auth::random::<12>()));
    let msg = message(&name, from, to, subject, text, now.as_secs(), &id);
    match timeout(total, session(s, ips, tls, from, to, &msg, read)).await { Ok(r) => r, Err(_) => err("mail_timeout", "the mail server took too long") }
}

fn local(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Only what keeps an address from changing the commands or the headers: one @, nothing empty, no spaces, brackets or control characters.
fn address(a: &str) -> Option<&str> {
    let (user, domain) = a.split_once('@')?;
    let ok = |p: &str| !p.is_empty() && p.chars().all(|c| !c.is_control() && !c.is_whitespace() && !"<>()[],;:\"\\@".contains(c));
    (a.len() <= 254 && ok(user) && ok(domain) && !domain.starts_with('.') && !domain.ends_with('.')).then_some(a)
}

/// "Name <a@b.c>", "\"Name\" <a@b.c>" or "a@b.c", as name and address.
fn sender(from: &str) -> Option<(String, &str)> {
    let f = from.trim();
    let (name, addr) = match f.strip_suffix('>').and_then(|r| r.rsplit_once('<')) { Some((n, a)) => (n.trim(), a.trim()), None => ("", f) };
    let name = match name.strip_prefix('"').and_then(|n| n.strip_suffix('"')) {
        Some(q) => { let mut esc = false; q.chars().filter(|&c| { let keep = esc || c != '\\'; esc = !esc && c == '\\'; keep }).collect() }
        None => name.to_owned(),
    };
    if name.chars().count() > 100 || name.chars().any(|c| c.is_control() || c == '<' || c == '>') { return None }
    Some((name, address(addr)?))
}

/// The sender's domain, to greet with and for Message-ID: it tells the server nothing new.
fn domain(from: &str) -> &str {
    let d = from.rsplit('@').next().unwrap_or("");
    if d.contains('.') && d.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') { d } else { "localhost" }
}

fn base64(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, &x)| n | u32::from(x) << (16 - 8 * i));
        for i in 0..4 { s.push(if i <= c.len() { B64[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' }) }
    }
    s
}

/// Writes `s` as RFC 2047 encoded words from column `col` on, folding so no line passes 76 characters, and returns the last column.
fn words(out: &mut String, mut col: usize, s: &str) -> usize {
    let mut rest = s;
    while !rest.is_empty() {
        // 12 characters go to "=?UTF-8?B?" and "?=", and every 3 bytes take 4.
        let room = 76usize.saturating_sub(col + 12) / 4 * 3;
        let mut n = rest.chars().next().map_or(0, char::len_utf8);
        for (i, c) in rest.char_indices() { if i + c.len_utf8() > room { break } n = i + c.len_utf8() }
        let (head, tail) = rest.split_at_checked(n).unwrap_or((rest, ""));
        let w = format!("=?UTF-8?B?{}?=", base64(head.as_bytes()));
        out.push_str(&w);
        col += w.len();
        rest = tail;
        if !rest.is_empty() { out.push_str("\r\n "); col = 1 }
    }
    col
}

/// The date as RFC 5322 wants it, in UTC.
fn date(secs: u64) -> String {
    let (days, s) = (secs / 86400, secs % 86400);
    // Howard Hinnant's civil_from_days.
    let z = days as i64 + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{}, {d:02} {} {y} {:02}:{:02}:{:02} +0000", DAYS[(days % 7) as usize], MONTHS[((m + 11) % 12) as usize], s / 3600, s / 60 % 60, s % 60)
}

/// The whole message with CRLF line ends. Encoded headers and the base64 body keep under 76 characters a line, and nothing passes 998.
fn message(name: &str, from: &str, to: &str, subject: &str, text: &str, secs: u64, id: &str) -> String {
    let mut m = String::with_capacity(text.len() / 3 * 4 + text.len() / 38 + 1024);
    m.push_str("From: ");
    if name.is_empty() { m.push_str(from) }
    else if name.bytes().all(|b| b.is_ascii_graphic() || b == b' ') { m += &format!("\"{}\" <{from}>", name.replace('\\', "\\\\").replace('"', "\\\"")) }
    else { let col = words(&mut m, 6, name); m.push_str(if col + from.len() + 3 > 76 { "\r\n <" } else { " <" }); m.push_str(from); m.push('>') }
    m += &format!("\r\nTo: {to}\r\nSubject: ");
    if subject.len() <= 60 && subject.bytes().all(|b| b.is_ascii_graphic() || b == b' ') && !subject.contains("=?") { m.push_str(subject) } else { words(&mut m, 9, subject); }
    m += &format!("\r\nDate: {}\r\nMessage-ID: <{id}@{}>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\nAuto-Submitted: auto-generated\r\n\r\n", date(secs), domain(from));
    let text = text.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n");
    for c in text.as_bytes().chunks(57) { m.push_str(&base64(c)); m.push_str("\r\n") }
    m
}

/// A message as DATA sends it: lines that start with a dot get another one, and a lone dot ends it.
fn stuffed(m: &str) -> String {
    let mut out = String::with_capacity(m.len() + 8);
    if m.starts_with('.') { out.push('.') }
    out.push_str(&m.replace("\r\n.", "\r\n.."));
    if !out.is_empty() && !out.ends_with("\r\n") { out.push_str("\r\n") }
    out.push_str(".\r\n");
    out
}

trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

struct Reply { code: u16, lines: Vec<String> }

impl Reply {
    /// For error details: the server's own words, cut short.
    fn text(&self) -> String { format!("{} {}", self.code, self.lines.join(" ")).chars().filter(|c| !c.is_control()).take(300).collect() }
}

/// What the server offers after EHLO.
#[derive(Default)]
struct Caps { starttls: bool, plain: bool, login: bool, utf8: bool }

fn caps(r: &Reply) -> Caps {
    let mut c = Caps::default();
    for l in r.lines.iter().skip(1) {
        let l = l.to_ascii_uppercase();
        let mut w = l.split([' ', '=']);
        match w.next() {
            Some("STARTTLS") => c.starttls = true,
            Some("SMTPUTF8") => c.utf8 = true,
            Some("AUTH") => for m in w { match m { "PLAIN" => c.plain = true, "LOGIN" => c.login = true, _ => {} } },
            _ => {}
        }
    }
    c
}

/// A reply of the expected class (2 for 2xx), or an error with `code`.
fn want(r: Reply, class: u16, code: &'static str, what: &str) -> Result<Reply, Error> {
    if r.code / 100 == class { Ok(r) } else { err(code, format!("{what}: {}", r.text())) }
}

struct Conn<S> { io: S, buf: Vec<u8>, read: Duration }

impl<S: AsyncRead + AsyncWrite + Unpin> Conn<S> {
    fn new(io: S, read: Duration) -> Conn<S> { Conn { io, buf: Vec::new(), read } }

    async fn line(&mut self) -> Result<Vec<u8>, Error> {
        loop {
            if let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
                let mut l: Vec<u8> = self.buf.drain(..=i).collect();
                l.pop();
                if l.last() == Some(&b'\r') { l.pop(); }
                return Ok(l);
            }
            if self.buf.len() > MAX_LINE { return err("mail_protocol", "the mail server sent a line that is too long") }
            let mut b = [0u8; 512];
            match timeout(self.read, self.io.read(&mut b)).await {
                Err(_) => return err("mail_timeout", "the mail server stopped answering"),
                Ok(Err(e)) => return err("mail_connection", e),
                Ok(Ok(0)) => return err("mail_connection", "the mail server closed the connection"),
                Ok(Ok(n)) => self.buf.extend_from_slice(b.get(..n).unwrap_or_default()),
            }
        }
    }

    /// One reply, of one line or several ("250-..." up to "250 ...").
    async fn reply(&mut self) -> Result<Reply, Error> {
        let (mut r, mut size) = (Reply { code: 0, lines: Vec::new() }, 0);
        loop {
            let l = self.line().await?;
            size += l.len();
            if size > MAX_REPLY || r.lines.len() >= 100 { return err("mail_protocol", "the mail server's answer is too long") }
            let code = match l.get(..3) { Some(d) if d.iter().all(u8::is_ascii_digit) => d.iter().fold(0, |n, d| n * 10 + u16::from(d - b'0')), _ => 0 };
            if !(200..600).contains(&code) || (r.code != 0 && code != r.code) { return err("mail_protocol", format!("the mail server's answer is not SMTP: {}", String::from_utf8_lossy(&l).chars().filter(|c| !c.is_control()).take(100).collect::<String>())) }
            r.code = code;
            r.lines.push(String::from_utf8_lossy(l.get(4..).unwrap_or_default()).into_owned());
            if l.get(3) != Some(&b'-') { return Ok(r) }
        }
    }

    async fn write(&mut self, b: &[u8]) -> Result<(), Error> {
        match async { self.io.write_all(b).await?; self.io.flush().await }.await { Ok(()) => Ok(()), Err(e) => err("mail_connection", e) }
    }

    async fn command(&mut self, line: &str) -> Result<Reply, Error> {
        self.write(format!("{line}\r\n").as_bytes()).await?;
        self.reply().await
    }
}

/// With small buffers, because Linux counts them as our memory.
async fn open(to: SocketAddr) -> std::io::Result<TcpStream> {
    let s = if to.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
    s.set_recv_buffer_size(16 * 1024)?;
    s.set_send_buffer_size(16 * 1024)?;
    s.connect(to).await
}

async fn connect(s: &Smtp, ips: &[IpAddr]) -> Result<TcpStream, Error> {
    if ips.is_empty() { return err("mail_connection", format!("no address found for {}", s.host)) }
    let mut last = String::new();
    for &ip in ips.iter().take(4) {
        match timeout(CONNECT, open(SocketAddr::new(ip, s.port))).await {
            Ok(Ok(t)) => { let _ = t.set_nodelay(true); return Ok(t) }
            Ok(Err(e)) => last = format!("{}:{}: {e}", s.host, s.port),
            Err(_) => last = format!("{}:{}: no answer", s.host, s.port),
        }
    }
    err("mail_connection", last)
}

/// The certificate must be valid for the host name the admin gave.
async fn secure(tls: &TlsConnector, host: &str, tcp: TcpStream) -> Result<TlsStream<TcpStream>, Error> {
    let host = host.trim_end_matches('.').trim_start_matches('[').trim_end_matches(']');
    let Ok(name) = ServerName::try_from(host.to_owned()) else { return err("mail_settings", "the mail server's name is not valid for TLS") };
    tls.connect_with(name, tcp, |c| c.set_buffer_limit(Some(16 * 1024))).await.or_else(|e| err("mail_tls", e))
}

async fn session(s: &Smtp, ips: &[IpAddr], tls: &TlsConnector, from: &str, to: &str, msg: &str, read: Duration) -> Result<(), Error> {
    let tcp = connect(s, ips).await?;
    let ehlo = format!("EHLO {}", domain(from));
    let mut c: Conn<Box<dyn Io>> = match s.security {
        Security::Plain => Conn::new(Box::new(tcp), read),
        Security::Tls => Conn::new(Box::new(secure(tls, &s.host, tcp).await?), read),
        Security::StartTls => {
            let mut p = Conn::new(tcp, read);
            want(p.reply().await?, 2, "mail_refused", "greeting")?;
            let r = want(p.command(&ehlo).await?, 2, "mail_refused", "EHLO")?;
            if !caps(&r).starttls { return err("mail_tls", "the mail server does not offer STARTTLS, and mail is never sent unencrypted") }
            want(p.command("STARTTLS").await?, 2, "mail_tls", "STARTTLS")?;
            // Whatever came before the handshake could be somebody else's (RFC 3207 says to ignore it); stop instead.
            if !p.buf.is_empty() { return err("mail_tls", "the mail server sent more than it should before encryption started") }
            Conn::new(Box::new(secure(tls, &s.host, p.io).await?), read)
        }
    };
    if s.security != Security::StartTls { want(c.reply().await?, 2, "mail_refused", "greeting")?; }
    let cap = caps(&want(c.command(&ehlo).await?, 2, "mail_refused", "EHLO")?);
    // Here the connection is encrypted, or stays on this computer.
    if !s.username.is_empty() {
        if cap.plain {
            want(c.command(&format!("AUTH PLAIN {}", base64(format!("\0{}\0{}", s.username, s.password).as_bytes()))).await?, 2, "mail_login", "sign-in")?;
        } else if cap.login {
            want(c.command("AUTH LOGIN").await?, 3, "mail_login", "sign-in")?;
            want(c.command(&base64(s.username.as_bytes())).await?, 3, "mail_login", "sign-in")?;
            want(c.command(&base64(s.password.as_bytes())).await?, 2, "mail_login", "sign-in")?;
        } else {
            return err("mail_login", "the mail server offers no sign-in method we know (PLAIN or LOGIN)");
        }
    }
    let utf8 = if from.is_ascii() && to.is_ascii() { "" } else if cap.utf8 { " SMTPUTF8" } else { return err("mail_invalid", "the mail server does not take addresses with letters outside English") };
    want(c.command(&format!("MAIL FROM:<{from}>{utf8}")).await?, 2, "mail_refused", "MAIL FROM")?;
    want(c.command(&format!("RCPT TO:<{to}>")).await?, 2, "mail_refused", "RCPT TO")?;
    want(c.command("DATA").await?, 3, "mail_refused", "DATA")?;
    c.write(stuffed(msg).as_bytes()).await?;
    want(c.reply().await?, 2, "mail_refused", "the message")?;
    let _ = timeout(Duration::from_secs(2), c.command("QUIT")).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::{io::{AsyncBufReadExt, BufReader}, net::TcpListener, task::JoinHandle};
    use tokio_rustls::{rustls::{self, pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer}}, TlsAcceptor};

    // A test CA and a certificate for "localhost" it signed, both valid until 2126.
    const CA: &str = "-----BEGIN CERTIFICATE-----
MIIBfjCCASSgAwIBAgIUMN9DxS/noEtVy4fstxMXoHNAFQkwCgYIKoZIzj0EAwIw
HDEaMBgGA1UEAwwRQ2hhdFRvd2VyIFRlc3QgQ0EwIBcNMjYxMjIwMjMwNjU1WhgP
MjEyNjExMjYyMzA2NTVaMBwxGjAYBgNVBAMMEUNoYXRUb3dlciBUZXN0IENBMFkw
EwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAECxxsvnlxe/qbj+bXzK5A3ECcsYazegm0
stpYa+SLI9SQZyf/BdpfUt7wwzGGlF7aqXuu09vuAStPaB6km4pqlaNCMEAwHQYD
VR0OBBYEFJqxCZcHfGy8Tx7TGMn2Pvw+LJyiMA8GA1UdEwEB/wQFMAMBAf8wDgYD
VR0PAQH/BAQDAgIEMAoGCCqGSM49BAMCA0gAMEUCIQCt818hKG2yoP1T4TC+npSK
/4Fo/9BI6hW/fy5nRD+rVQIgGP8KWPmOL/NDKD53qmr7kU3AJCfLwZJOdYTibKQ+
PxI=
-----END CERTIFICATE-----";
    const CERT: &str = "-----BEGIN CERTIFICATE-----
MIIBfzCCASWgAwIBAgIUd4VFmOAxdpOInAx8wASxD9S7+xswCgYIKoZIzj0EAwIw
HDEaMBgGA1UEAwwRQ2hhdFRvd2VyIFRlc3QgQ0EwIBcNMjYxMjIwMjMwNjU1WhgP
MjEyNjExMjYyMzA2NTVaMBQxEjAQBgNVBAMMCWxvY2FsaG9zdDBZMBMGByqGSM49
AgEGCCqGSM49AwEHA0IABASFO/P3oh7xJOZz36lb4rZTzSrzsgZ2GX0UoOrMnpcr
Q+dftiRkCTAENFB9bQqLqimLI/j3UjSqkeBGq+BxU0ijSzBJMAwGA1UdEwEB/wQC
MAAwDgYDVR0PAQH/BAQDAgeAMBMGA1UdJQQMMAoGCCsGAQUFBwMBMBQGA1UdEQQN
MAuCCWxvY2FsaG9zdDAKBggqhkjOPQQDAgNIADBFAiBx0MpuC/+R1L1Qp8WSm7Xe
V015gjhmMvcuqM3lgMl9hwIhAIX29iriByhlWOTd4tAmek6ftzYhtkqg9wmjMLom
PdD+
-----END CERTIFICATE-----";
    const KEY: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgTUPcU/JEit2TDOuW
9coslTY9iIJS4xIDRSlxZz0ztY6hRANCAAQEhTvz96Ie8STmc9+pW+K2U80q87IG
dhl9FKDqzJ6XK0PnX7YkZAkwBDRQfW0Ki6opiyP491I0qpHgRqvgcVNI
-----END PRIVATE KEY-----";

    /// Like the server's own connector; `test_ca` adds the CA above to the usual roots.
    #[allow(deprecated)]
    fn connector(test_ca: bool) -> TlsConnector {
        let mut roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        if test_ca { roots.add(CertificateDer::from_pem_slice(CA.as_bytes()).unwrap()).unwrap() }
        let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider())).with_safe_default_protocol_versions().unwrap().with_root_certificates(roots).with_no_client_auth();
        TlsConnector::from(Arc::new(cfg))
    }

    #[allow(deprecated)]
    fn acceptor() -> TlsAcceptor {
        let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider())).with_safe_default_protocol_versions().unwrap().with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from_pem_slice(CERT.as_bytes()).unwrap()], PrivateKeyDer::from_pem_slice(KEY.as_bytes()).unwrap()).unwrap();
        TlsAcceptor::from(Arc::new(cfg))
    }

    #[derive(Clone, Copy)]
    struct Fake { tls: bool, silent: bool, ehlo: &'static str, ehlo_tls: &'static str, starttls: &'static str, rcpt: &'static str }
    const FAKE: Fake = Fake { tls: false, silent: false, ehlo: "250-fake.example hi\r\n250-SIZE 1000000\r\n250-AUTH LOGIN PLAIN\r\n250 8BITMIME\r\n", ehlo_tls: "", starttls: "", rcpt: "250 ok\r\n" };

    /// Answers like a mail server and writes down everything it hears. `Some` hands the stream back for STARTTLS.
    async fn serve<S: AsyncRead + AsyncWrite + Unpin>(io: S, f: &Fake, log: &mut String, greet: bool, after_tls: bool) -> Option<S> {
        let mut io = BufReader::new(io);
        if greet && io.write_all(b"220 fake.example ESMTP\r\n").await.is_err() { return None }
        let (mut data, mut login) = (false, 0);
        loop {
            let mut l = String::new();
            if io.read_line(&mut l).await.unwrap_or(0) == 0 { return None }
            log.push_str(&l);
            let u = l.to_ascii_uppercase();
            let r = if data { if l == ".\r\n" { data = false; "250 queued\r\n" } else { continue } }
                else if login == 1 { login = 2; "334 UGFzc3dvcmQ6\r\n" }
                else if login == 2 { login = 0; "235 ok\r\n" }
                else if u.starts_with("EHLO ") { if after_tls { f.ehlo_tls } else { f.ehlo } }
                else if u.starts_with("STARTTLS") { let _ = io.write_all(f.starttls.as_bytes()).await; if f.starttls.starts_with("220") { return Some(io.into_inner()) } continue }
                else if u.starts_with("AUTH PLAIN ") { "235 ok\r\n" }
                else if u.starts_with("AUTH LOGIN") { login = 1; "334 VXNlcm5hbWU6\r\n" }
                else if u.starts_with("MAIL FROM:") { "250 ok\r\n" }
                else if u.starts_with("RCPT TO:") { f.rcpt }
                else if u.starts_with("DATA") { data = true; "354 go on\r\n" }
                else if u.starts_with("QUIT") { let _ = io.write_all(b"221 bye\r\n").await; return None }
                else { "500 what\r\n" };
            if io.write_all(r.as_bytes()).await.is_err() { return None }
        }
    }

    async fn fake(f: Fake) -> (u16, JoinHandle<String>) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        (port, tokio::spawn(async move {
            let (tcp, _) = l.accept().await.unwrap();
            let mut log = String::new();
            if f.silent { tokio::time::sleep(Duration::from_secs(5)).await; drop(tcp); return log }
            if f.tls {
                match acceptor().accept(tcp).await { Ok(t) => { serve(t, &f, &mut log, true, true).await; } Err(e) => log += &format!("handshake failed: {e}\n") }
            } else if let Some(tcp) = serve(tcp, &f, &mut log, true, false).await {
                log.push_str("--tls--\r\n");
                match acceptor().accept(tcp).await { Ok(t) => { serve(t, &f, &mut log, false, true).await; } Err(e) => log += &format!("handshake failed: {e}\n") }
            }
            log
        }))
    }

    fn smtp(port: u16, security: Security) -> Smtp {
        Smtp { host: "localhost".into(), port, security, username: "me@x.example".into(), password: "pässword".into(), from: "מגדל הצ'אט <tower@x.example>".into() }
    }

    async fn run(f: Fake, s: impl FnOnce(&mut Smtp), ca: bool, to: &str, subject: &str, text: &str) -> (Result<(), Error>, String) {
        let (port, server) = fake(f).await;
        let mut sm = smtp(port, if f.tls { Security::Tls } else if f.starttls.is_empty() { Security::Plain } else { Security::StartTls });
        s(&mut sm);
        let r = send_within(&sm, &["127.0.0.1".parse().unwrap()], &connector(ca), to, subject, text, Duration::from_secs(5), Duration::from_millis(400)).await;
        let log = if f.silent { String::new() } else { tokio::time::timeout(Duration::from_secs(5), server).await.unwrap().unwrap() };
        (r, log)
    }

    fn unbase64(s: &str) -> Vec<u8> {
        let v = |c: u8| B64.iter().position(|&x| x == c).unwrap() as u32;
        let s: Vec<u8> = s.bytes().filter(|b| !b" \r\n=".contains(b)).collect();
        let mut out = Vec::new();
        for ch in s.chunks(4) {
            let n = ch.iter().enumerate().fold(0, |n, (i, &c)| n | v(c) << (18 - 6 * i));
            for i in 0..ch.len() - 1 { out.push((n >> (16 - 8 * i)) as u8) }
        }
        out
    }

    /// Decodes a header made of encoded words.
    fn unwords(h: &str) -> String {
        String::from_utf8(h.split_whitespace().flat_map(|w| unbase64(w.strip_prefix("=?UTF-8?B?").unwrap().strip_suffix("?=").unwrap())).collect()).unwrap()
    }

    /// The headers (unfolded) and decoded body of the message in a conversation.
    fn received(log: &str) -> (Vec<String>, String) {
        let data = log.split_once("DATA\r\n").unwrap().1.split_once("\r\n.\r\n").unwrap().0;
        for l in data.split("\r\n") { assert!(l.len() <= 76, "{l}") }
        let (head, body) = data.split_once("\r\n\r\n").unwrap();
        (head.replace("\r\n ", " ").split("\r\n").map(str::to_owned).collect(), String::from_utf8(unbase64(body)).unwrap())
    }

    const SUBJECT: &str = "איפוס הסיסמה שלך ב-ChatTower: לחצו על הקישור כדי לבחור סיסמה חדשה";
    const TEXT: &str = "שלום,\nכדי לבחור סיסמה חדשה, לחצו כאן:\nhttps://chat.example/reset?t=abc\n.\n.. נקודות\nתודה";

    #[tokio::test]
    async fn sends_hebrew_over_plain_localhost() {
        let (r, log) = run(FAKE, |_| {}, false, "dana@example.org", SUBJECT, TEXT).await;
        r.unwrap();
        let auth = base64("\0me@x.example\0pässword".as_bytes());
        assert!(log.starts_with(&format!("EHLO x.example\r\nAUTH PLAIN {auth}\r\nMAIL FROM:<tower@x.example>\r\nRCPT TO:<dana@example.org>\r\nDATA\r\nFrom: ")), "{log}");
        assert!(log.ends_with("\r\n.\r\nQUIT\r\n"), "{log}");
        let (head, body) = received(&log);
        assert_eq!(body, TEXT.replace('\n', "\r\n"));
        let get = |n: &str| head.iter().find_map(|h| h.strip_prefix(n)).unwrap().to_owned();
        assert_eq!(unwords(&get("Subject: ")), SUBJECT);
        let from = get("From: ");
        let (name, addr) = from.rsplit_once(' ').unwrap();
        assert_eq!((unwords(name).as_str(), addr), ("מגדל הצ'אט", "<tower@x.example>"));
        assert_eq!(get("To: "), "dana@example.org");
        assert!(get("Message-ID: <").ends_with("@x.example>"));
        assert!(head.contains(&"Content-Type: text/plain; charset=utf-8".to_owned()) && head.contains(&"MIME-Version: 1.0".to_owned()));
        // Dot lines in the text are safe inside base64, and the body has none.
        assert!(!log.contains("\r\n..\r\n"));
    }

    #[tokio::test]
    async fn signs_in_with_login_and_keeps_short_ascii_subjects() {
        let f = Fake { ehlo: "250-fake\r\n250 AUTH=LOGIN\r\n", ..FAKE };
        let (r, log) = run(f, |s| s.from = "\"Chat \\\"Tower\\\"\" <t@x.example>".into(), false, "a@b.example", "Reset your password", "hi").await;
        r.unwrap();
        assert!(log.contains(&format!("AUTH LOGIN\r\n{}\r\n{}\r\n", base64(b"me@x.example"), base64("pässword".as_bytes()))), "{log}");
        let (head, _) = received(&log);
        assert!(head.contains(&"Subject: Reset your password".to_owned()) && head.contains(&"From: \"Chat \\\"Tower\\\"\" <t@x.example>".to_owned()), "{head:?}");
    }

    #[tokio::test]
    async fn no_sign_in_without_user_name() {
        let (r, log) = run(FAKE, |s| s.username.clear(), false, "a@b.example", "x", "y").await;
        r.unwrap();
        assert!(!log.contains("AUTH"));
    }

    #[tokio::test]
    async fn refused_recipient_is_reported() {
        let (r, log) = run(Fake { rcpt: "550-5.1.1 no such\r\n550 5.1.1 user here\r\n", ..FAKE }, |_| {}, false, "nobody@b.example", "x", "y").await;
        let e = r.unwrap_err();
        assert_eq!(e.code, "mail_refused");
        assert!(e.detail.contains("550 5.1.1 no such 5.1.1 user here"), "{}", e.detail);
        assert!(!log.contains("DATA"));
    }

    #[tokio::test]
    async fn silent_server_times_out() {
        let (r, _) = run(Fake { silent: true, ..FAKE }, |_| {}, false, "a@b.example", "x", "y").await;
        assert_eq!(r.unwrap_err().code, "mail_timeout");
    }

    #[tokio::test]
    async fn header_injection_is_refused_before_connecting() {
        let s = smtp(1, Security::Plain);
        let ip = ["127.0.0.1".parse().unwrap()];
        for (to, subject) in [("a@b.example\r\nBcc: c@d.example", "x"), ("a@b.example", "x\r\nBcc: c@d.example"), ("a@b.example", "x\nBcc: y"), ("a@b.example", "a\u{0}b"), ("<a@b.example>", "x"), ("a b@c.example", "x"), ("a@b@c.example", "x"), ("ab.example", "x"), ("a@", "x")] {
            assert_eq!(send(&s, &ip, &connector(false), to, subject, "t").await.unwrap_err().code, "mail_invalid", "{to:?} {subject:?}");
        }
        for from in ["x@y.example\r\nBcc: z@w.example", "A\nB <x@y.example>", "x y@z.example", "A <x@y.example", ""] {
            let s = Smtp { from: from.into(), ..smtp(1, Security::Plain) };
            assert_eq!(send(&s, &ip, &connector(false), "a@b.example", "x", "t").await.unwrap_err().code, "mail_settings", "{from:?}");
        }
    }

    #[tokio::test]
    async fn plain_only_on_this_computer() {
        let s = Smtp { host: "mail.example".into(), ..smtp(25, Security::Plain) };
        assert_eq!(check(&s).unwrap_err().code, "mail_settings");
        // The name may say localhost, but the address must agree.
        let r = send(&smtp(25, Security::Plain), &["192.0.2.1".parse().unwrap()], &connector(false), "a@b.example", "x", "y").await;
        assert_eq!(r.unwrap_err().code, "mail_settings");
        for h in ["localhost", "127.0.0.1", "::1", "[::1]", "LOCALHOST."] { check(&Smtp { host: h.into(), ..smtp(25, Security::Plain) }).unwrap() }
    }

    #[tokio::test]
    async fn starttls_missing_means_nothing_is_sent() {
        let f = Fake { starttls: "220 go ahead\r\n", ..FAKE }; // offered nowhere in EHLO
        let (r, log) = run(f, |_| {}, true, "a@b.example", "x", "y").await;
        assert_eq!(r.unwrap_err().code, "mail_tls");
        assert!(!log.contains("AUTH") && !log.contains("MAIL") && !log.contains("STARTTLS"), "{log}");
    }

    #[tokio::test]
    async fn starttls_with_extra_data_is_refused() {
        let f = Fake { ehlo: "250-fake\r\n250 STARTTLS\r\n", starttls: "220 go ahead\r\n250 injected\r\n", ..FAKE };
        let (r, log) = run(f, |_| {}, true, "a@b.example", "x", "y").await;
        assert_eq!(r.unwrap_err().code, "mail_tls");
        assert!(!log.contains("AUTH"), "{log}");
    }

    #[tokio::test]
    async fn starttls_checks_the_certificate() {
        let f = Fake { ehlo: "250-fake\r\n250 STARTTLS\r\n", ehlo_tls: "250-fake\r\n250 AUTH PLAIN\r\n", starttls: "220 go ahead\r\n", ..FAKE };
        let (r, log) = run(f, |_| {}, true, "dana@example.org", SUBJECT, TEXT).await;
        r.unwrap();
        let (before, after) = log.split_once("--tls--\r\n").unwrap();
        assert_eq!(before, "EHLO x.example\r\nSTARTTLS\r\n");
        assert!(after.starts_with("EHLO x.example\r\nAUTH PLAIN ") && after.ends_with("QUIT\r\n"), "{after}");
        assert_eq!(received(&log).1, TEXT.replace('\n', "\r\n"));
        // Without the test CA, the certificate isn't trusted.
        let (r, _) = run(f, |_| {}, false, "a@b.example", "x", "y").await;
        let e = r.unwrap_err();
        assert_eq!(e.code, "mail_tls", "{}", e.detail);
    }

    #[tokio::test]
    async fn implicit_tls_checks_the_name() {
        let f = Fake { tls: true, ehlo_tls: "250-fake\r\n250 AUTH PLAIN\r\n", ..FAKE };
        let (r, log) = run(f, |_| {}, true, "a@b.example", "x", "y").await;
        r.unwrap();
        assert!(log.starts_with("EHLO x.example\r\nAUTH PLAIN ") && log.ends_with("QUIT\r\n"), "{log}");
        // The certificate is for "localhost", not for the address.
        let (r, _) = run(f, |s| s.host = "127.0.0.1".into(), true, "a@b.example", "x", "y").await;
        assert_eq!(r.unwrap_err().code, "mail_tls");
    }

    #[tokio::test]
    async fn sign_in_needs_a_known_method() {
        let (r, log) = run(Fake { ehlo: "250-fake\r\n250 AUTH CRAM-MD5\r\n", ..FAKE }, |_| {}, false, "a@b.example", "x", "y").await;
        assert_eq!(r.unwrap_err().code, "mail_login");
        assert!(!log.contains("MAIL"));
    }

    #[test]
    fn future_is_send() {
        fn send_ok<T: Send>(_: &T) {}
        let s = smtp(1, Security::Plain);
        let tls = connector(false);
        send_ok(&send(&s, &[], &tls, "a@b.c", "x", "y"));
    }

    #[test]
    fn encoded_words_fold_and_round_trip() {
        for s in ["", "a", "ש", SUBJECT, &"€".repeat(80), &"😀a".repeat(40)] {
            let mut out = "Subject: ".to_owned();
            words(&mut out, 9, s);
            for l in out.split("\r\n") { assert!(l.len() <= 76, "{l}") }
            assert_eq!(unwords(out.strip_prefix("Subject: ").unwrap()), s);
        }
    }

    #[test]
    fn replies_are_parsed_safely() {
        let parse = |wire: &'static [u8]| {
            let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
            rt.block_on(async { let mut c = Conn::new(tokio_test_io(wire), Duration::from_millis(50)); c.reply().await.map(|r| (r.code, r.lines)) })
        };
        assert_eq!(parse(b"250-a\r\n250-STARTTLS\r\n250 AUTH PLAIN\r\n").unwrap(), (250, vec!["a".into(), "STARTTLS".into(), "AUTH PLAIN".into()]));
        assert_eq!(parse(b"220\n").unwrap(), (220, vec![String::new()]));
        for bad in [&b"250-a\r\n251 b\r\n"[..], b"hello\r\n", b"+25 x\r\n", b"099 x\r\n", b"", b"250-a", &[b'x'; 5000]] {
            assert!(parse(bad).is_err(), "{:?}", String::from_utf8_lossy(bad));
        }
        let wire: &[u8] = b"250-a\r\n250-b\r\n250 c\r\n";
        for n in 0..wire.len() { let _ = parse(&wire[..n]); }
    }

    /// Something that reads from a fixed buffer, then ends.
    fn tokio_test_io(b: &'static [u8]) -> tokio::io::Join<&'static [u8], tokio::io::Sink> { tokio::io::join(b, tokio::io::sink()) }

    #[test]
    fn dates_and_dots() {
        assert_eq!(date(0), "Thu, 01 Jan 1970 00:00:00 +0000");
        assert_eq!(date(951_782_400 + 3661), "Tue, 29 Feb 2000 01:01:01 +0000");
        assert_eq!(date(1_798_675_200), "Thu, 31 Dec 2026 00:00:00 +0000");
        assert_eq!(stuffed(".a\r\nb\r\n.\r\n..c\r\n"), "..a\r\nb\r\n..\r\n...c\r\n.\r\n");
        assert_eq!(stuffed("x"), "x\r\n.\r\n");
    }
}
