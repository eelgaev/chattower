//! A small DNS client. The system's own lookup needs extra threads, and in a
//! static build it depends on the exact glibc version of the machine.

#![cfg_attr(windows, allow(dead_code))]

use std::{io::{BufRead, BufReader}, net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr}, time::Duration};
use tokio::{net::UdpSocket, time::timeout};

const A: u16 = 1;
const AAAA: u16 = 28;

pub async fn lookup(host: &str) -> Vec<IpAddr> {
    if let Ok(ip) = host.parse() { return vec![ip] }
    // Windows keeps its name servers in the registry, not in a file: there, the system looks names up.
    #[cfg(windows)]
    return tokio::net::lookup_host((host, 0)).await.map(|a| a.map(|a| a.ip()).collect()).unwrap_or_default();
    #[cfg(not(windows))]
    unix(host).await
}

#[cfg(not(windows))]
async fn unix(host: &str) -> Vec<IpAddr> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let found = from_hosts(&host);
    if !found.is_empty() { return found }
    if host == "localhost" || host.ends_with(".localhost") { return vec![Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()] }
    let (servers, search) = resolv_conf(&std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default());
    let mut names: Vec<String> = search.iter().map(|d| format!("{host}.{d}")).collect();
    names.insert(if host.contains('.') { 0 } else { names.len() }, host);
    for name in names {
        for kind in [A, AAAA] {
            let ips = ask(&servers, &name, kind).await;
            if !ips.is_empty() { return ips }
        }
    }
    Vec::new()
}

// Read line by line: ad-blocking hosts files can be several MB.
fn from_hosts(host: &str) -> Vec<IpAddr> {
    let mut out = Vec::new();
    let Ok(f) = std::fs::File::open("/etc/hosts") else { return out };
    let (mut r, mut line) = (BufReader::with_capacity(4096, f), Vec::new());
    while { line.clear(); matches!(r.read_until(b'\n', &mut line), Ok(n) if n > 0) } {
        let Ok(l) = std::str::from_utf8(&line) else { continue };
        let mut w = l.split('#').next().unwrap_or("").split_whitespace();
        if let Some(Ok(ip)) = w.next().map(str::parse) { if w.any(|n| n.eq_ignore_ascii_case(host)) { out.push(ip) } }
    }
    out
}

fn resolv_conf(text: &str) -> (Vec<SocketAddr>, Vec<String>) {
    let (mut servers, mut search) = (Vec::new(), Vec::new());
    for l in text.lines() {
        let mut w = l.split_whitespace();
        match w.next() {
            Some("nameserver") => if let Some(Ok(ip)) = w.next().map(|s| s.split('%').next().unwrap_or(s).parse::<IpAddr>()) { servers.push(SocketAddr::new(ip, 53)) },
            Some("search" | "domain") => search = w.filter(|d| *d != ".").take(6).map(|d| d.trim_end_matches('.').to_owned()).collect(),
            _ => {}
        }
    }
    servers.truncate(3);
    if servers.is_empty() { servers.push(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 53)) }
    (servers, search)
}

async fn ask(servers: &[SocketAddr], name: &str, kind: u16) -> Vec<IpAddr> {
    let Some(q) = question(name, kind) else { return Vec::new() };
    for _ in 0..2 {
        for s in servers {
            if let Ok(Ok(Some(ips))) = timeout(Duration::from_secs(3), exchange(*s, &q, kind)).await { return ips }
        }
    }
    Vec::new()
}

async fn exchange(server: SocketAddr, q: &[u8], kind: u16) -> std::io::Result<Option<Vec<IpAddr>>> {
    let local: SocketAddr = if server.is_ipv4() { (Ipv4Addr::UNSPECIFIED, 0).into() } else { (Ipv6Addr::UNSPECIFIED, 0).into() };
    let s = UdpSocket::bind(local).await?;
    s.connect(server).await?;
    s.send(q).await?;
    let mut b = vec![0u8; 1500];
    loop {
        let n = s.recv(&mut b).await?;
        // Anything that is not the answer to our question is ignored, not trusted.
        if n >= q.len() && b[..2] == q[..2] && b[2] & 0x80 != 0 && b[12..q.len()].eq_ignore_ascii_case(&q[12..]) {
            return Ok(match b[3] & 15 { 0 => Some(answers(&b[..n], q.len(), kind).unwrap_or_default()), 3 => Some(Vec::new()), _ => None });
        }
    }
}

fn question(name: &str, kind: u16) -> Option<Vec<u8>> {
    if name.len() > 253 { return None }
    let id: [u8; 2] = crate::auth::random();
    let mut q = vec![id[0], id[1], 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name.split('.') {
        if label.is_empty() || label.len() > 63 { return None }
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.extend_from_slice(&[0, 0, kind as u8, 0, 1]);
    Some(q)
}

fn answers(b: &[u8], mut at: usize, kind: u16) -> Option<Vec<IpAddr>> {
    let u16_at = |i: usize| Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]));
    let mut out = Vec::new();
    for _ in 0..u16_at(6)? {
        loop {
            let n = *b.get(at)? as usize;
            if n & 0xc0 == 0xc0 { at += 2; break }
            at += 1 + n;
            if n == 0 { break }
        }
        let (t, len) = (u16_at(at)?, u16_at(at + 8)? as usize);
        let Some(data) = b.get(at + 10..at + 10 + len) else { break };
        at += 10 + len;
        if t == kind {
            if let Ok(v4) = <[u8; 4]>::try_from(data) { out.push(IpAddr::from(v4)) }
            if let Ok(v6) = <[u8; 16]>::try_from(data) { out.push(IpAddr::from(v6)) }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_answers_behind_an_alias() {
        let q = question("a.example", A).unwrap();
        let mut b = q.clone();
        b[7] = 2;
        b.extend_from_slice(&[0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 9, 0, 2, 0xc0, 12]);
        b.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 9, 0, 4, 10, 0, 0, 7]);
        assert_eq!(answers(&b, q.len(), A).unwrap(), vec![IpAddr::from([10, 0, 0, 7])]);
        for n in 0..b.len() { answers(&b[..n], q.len(), A); } // cut-off answers must not panic
    }
    #[test]
    fn reads_resolv_conf() {
        let (s, d) = resolv_conf("# x\nnameserver 10.0.0.1\nnameserver fe80::1%eth0\nsearch home.lan .\n");
        assert_eq!((s.len(), d), (2, vec!["home.lan".to_owned()]));
    }
}
