//! What can be chosen on the command line. Everything else is a setting for admins in the browser.

use crate::pool::MIN_MB;
use std::net::SocketAddr;

pub struct Options { pub listen: SocketAddr, pub data: String, pub trust_cert: Option<String>, /// In MB; `None` is unlimited.
    pub memory: Option<u64>, /// File with the address of a MySQL database; without it we use SQLite.
    pub database: Option<String> }

pub const HELP: &str = "\
ChatTower, a small chat platform for your own and other LLMs

Usage: chattower [options]

  --listen ADDRESS   address and port (default: 127.0.0.1:8181)
  --data FOLDER      folder for the built-in database, which contains your API keys (default: data)
  --database FILE    use MySQL or MariaDB instead of the built-in SQLite. The file contains
                     only the address, like mysql://user:password@host/database
  --trust-cert FILE  also trust the certificates in this PEM file, for LLM servers with a
                     self-signed or company certificate. The usual public ones stay trusted
  --memory SIZE      the app never uses more than this, for example 32M or 1G, or unlimited
                     (default: 8M). More memory lets more people get replies at the same time
  --help             show this text
  --version          show the version
";

/// `Err` is what to print and whether it is a mistake.
pub fn parse(args: impl Iterator<Item = String>) -> Result<Options, (String, bool)> {
    let mut o = Options { listen: SocketAddr::from(([127, 0, 0, 1], 8181)), data: "data".into(), trust_cert: None, memory: Some(MIN_MB), database: None };
    let mut args = args.peekable();
    while let Some(a) = args.next() {
        let wrong = |why: &str| Err((format!("{why}\nSee: chattower --help"), true));
        let (name, joined) = match a.split_once('=') { Some((n, v)) => (n, Some(v.to_owned())), None => (a.as_str(), None) };
        match name {
            "--help" | "-h" => return Err((HELP.into(), false)),
            "--version" | "-V" => return Err((concat!("chattower ", env!("CARGO_PKG_VERSION"), "\n").into(), false)),
            "--listen" | "--data" | "--trust-cert" | "--memory" | "--database" => {}
            _ => return wrong(&format!("unknown option {name}")),
        }
        // "--data --listen x" is a forgotten value and not a folder named "--listen".
        let Some(v) = joined.or_else(|| args.next_if(|v| !v.starts_with("--"))).filter(|v| !v.is_empty()) else { return wrong(&format!("{name} needs a value")) };
        match name {
            "--listen" => match v.parse() { Ok(l) => o.listen = l, Err(_) => return wrong("--listen must look like 127.0.0.1:8181") },
            "--data" => o.data = v,
            "--database" => o.database = Some(v),
            "--memory" => match size(&v) {
                Some(Some(mb)) if mb < MIN_MB => return wrong(&format!("--memory can't be less than {MIN_MB}M")),
                Some(m) => o.memory = m,
                None => return wrong("--memory must look like 32M or 1G, or be unlimited"),
            },
            _ => o.trust_cert = Some(v),
        }
    }
    Ok(o)
}

/// `32M`, `32MB` or `1G` in MB, and `Some(None)` for no limit.
fn size(v: &str) -> Option<Option<u64>> {
    let v = v.to_ascii_lowercase();
    if v == "unlimited" { return Some(None) }
    let v = v.strip_suffix('b').unwrap_or(&v);
    let (n, unit) = if let Some(n) = v.strip_suffix('m') { (n, 1) } else { (v.strip_suffix('g')?, 1024) };
    n.parse::<u64>().ok().and_then(|n| n.checked_mul(unit)).filter(|n| *n <= 1 << 20).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(s: &str) -> Result<Options, (String, bool)> { parse(s.split_whitespace().map(str::to_owned)) }
    #[test]
    fn options() {
        let o = p("").ok().unwrap();
        assert_eq!((o.listen.to_string().as_str(), o.data.as_str(), o.trust_cert), ("127.0.0.1:8181", "data", None));
        let o = p("--listen=[::]:80 --data /x --trust-cert c.pem").ok().unwrap();
        assert_eq!((o.listen.to_string().as_str(), o.data.as_str(), o.trust_cert.as_deref()), ("[::]:80", "/x", Some("c.pem")));
        for bad in ["--lisen x", "x", "--data", "--data=", "--data --listen 1.1.1.1:1", "--listen 80", "--memory 4M", "--memory 32", "--memory 8K", "--memory M", "--memory -1M", "--memory 9999999G"] { assert!(p(bad).err().unwrap().1, "{bad}") }
        for (v, mb) in [("8M", Some(8)), ("32mb", Some(32)), ("1G", Some(1024)), ("unlimited", None)] { assert_eq!(p(&format!("--memory {v}")).ok().unwrap().memory, mb) }
        assert!(!p("--help").err().unwrap().1);
    }
}
