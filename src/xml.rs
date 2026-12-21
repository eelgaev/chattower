//! Reads XML as it arrives, so an answer of any size needs almost no memory. Names lose their prefix,
//! because every server makes up its own.

pub enum Found<'a> {
    /// Something begins, with everything around it: `/multistatus/response/href`.
    Begin(&'a str),
    /// It ends, with the text that was directly in it. Nothing if that was too long.
    End(&'a str, Option<&'a str>),
    /// An attribute of what began last.
    Attribute(&'a str, &'a str, &'a str),
}

/// Longest text. Longer ones are left out.
const LONGEST: usize = crate::ical::MAX;
/// Longest path of names, like `/multistatus/response/propstat/prop/calendar-data`.
const PATH: usize = 1024;

#[derive(Default)]
pub struct Xml {
    path: String,
    /// Where each open name begins in the path.
    open: Vec<usize>,
    /// What is inside of < and >, or the text between them.
    tag: Vec<u8>,
    text: Vec<u8>,
    inside: bool,
    /// The quote that a value of an attribute began with.
    quote: u8,
    started: bool,
    broken: bool,
}

impl Xml {
    pub fn feed(&mut self, b: &[u8], each: &mut impl FnMut(Found)) {
        for &c in b {
            if self.broken { return }
            if !self.inside {
                if c == b'<' { self.inside = true; self.tag.clear() } else if self.text.len() <= LONGEST { self.text.push(c) }
                continue;
            }
            let (comment, cdata) = (self.tag.starts_with(b"!--"), self.tag.starts_with(b"![CDATA["));
            if cdata {
                if c == b'>' && self.tag.ends_with(b"]]") {
                    // It is text already, so nothing in it may be taken for an escaped letter.
                    for &b in &self.tag[8..self.tag.len() - 2] { if self.text.len() <= LONGEST { if b == b'&' { self.text.extend(b"&amp;") } else { self.text.push(b) } } }
                    self.inside = false;
                } else {
                    self.tag.push(c);
                    if self.tag.len() > LONGEST + 16 {
                        // Too long to keep. Only the beginning and the last two bytes stay, to see where it ends.
                        self.text.resize(LONGEST + 1, b' ');
                        let n = self.tag.len();
                        self.tag.copy_within(n - 2.., 8);
                        self.tag.truncate(10);
                    }
                }
                continue;
            }
            if comment {
                if c == b'>' && self.tag.len() >= 5 && self.tag.ends_with(b"--") { self.inside = false } else { if self.tag.len() > 64 { self.tag.drain(3..32); } self.tag.push(c) }
                continue;
            }
            if self.quote != 0 { if c == self.quote { self.quote = 0 } } else if matches!(c, b'"' | b'\'') && !self.tag.starts_with(b"!") { self.quote = c } else if c == b'>' { self.inside = false; self.element(each); continue }
            self.tag.push(c);
            self.broken = self.tag.len() > 4096;
        }
    }

    fn element(&mut self, each: &mut impl FnMut(Found)) {
        let Ok(tag) = std::str::from_utf8(&self.tag) else { self.broken = true; return };
        if tag.starts_with(['?', '!']) { return }
        let name = |s: &str| s.trim().rsplit(':').next().unwrap_or("").to_owned();
        if let Some(n) = tag.strip_prefix('/') {
            let Some(at) = self.open.pop().filter(|at| self.path[at + 1..] == name(n)) else { self.broken = true; return };
            let text = (self.text.len() <= LONGEST).then(|| plain(&String::from_utf8_lossy(&self.text)));
            each(Found::End(&self.path, text.as_deref()));
            self.path.truncate(at);
            self.text.clear();
            return;
        }
        let (tag, closed) = tag.strip_suffix('/').map_or((tag, false), |t| (t, true));
        let (first, mut rest) = tag.split_at(tag.find(|c: char| c.is_ascii_whitespace()).unwrap_or(tag.len()));
        let at = self.path.len();
        self.path.push('/');
        self.path += &name(first);
        // Real names are short; 64 levels of long ones would be a lot of memory.
        if self.path.len() > PATH { self.broken = true; return }
        self.started = true;
        self.text.clear();
        each(Found::Begin(&self.path));
        while let Some((n, more)) = rest.split_once('=') {
            let more = more.trim_start();
            let Some((v, after)) = more.chars().next().filter(|q| matches!(q, '"' | '\'')).and_then(|q| more[1..].split_once(q)) else { break };
            each(Found::Attribute(&self.path, &name(n), &plain(v)));
            rest = after;
        }
        if closed { each(Found::End(&self.path, Some(""))); self.path.truncate(at) } else { self.open.push(at); self.broken = self.open.len() > 64 }
    }

    /// Whether everything that was opened is closed again.
    pub fn complete(&self) -> bool { self.started && self.open.is_empty() && !self.inside && !self.broken }
}

/// Turns `&amp;` and the like into letters.
fn plain(s: &str) -> String {
    if !s.contains('&') { return s.into() }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out += &rest[..i];
        rest = &rest[i + 1..];
        let end = rest.find(';').filter(|e| *e <= 10);
        let letter = end.and_then(|e| match &rest[..e] {
            "amp" => Some('&'), "lt" => Some('<'), "gt" => Some('>'), "quot" => Some('"'), "apos" => Some('\''),
            n => n.strip_prefix("#x").map_or_else(|| n.strip_prefix('#').and_then(|d| d.parse().ok()), |h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32),
        });
        match (letter, end) { (Some(c), Some(e)) => { out.push(c); rest = &rest[e + 1..] } _ => out.push('&') }
    }
    out + rest
}

/// For texts that go into XML.
pub fn escape(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

#[cfg(test)]
mod tests {
    use super::*;
    fn read(s: &str, size: usize) -> (Vec<String>, bool) {
        let (mut x, mut out) = (Xml::default(), vec![]);
        for p in s.as_bytes().chunks(size) { x.feed(p, &mut |f| out.push(match f { Found::Begin(p) => p.to_owned(), Found::End(p, t) => format!("{p}={}", t.map_or("too long", str::trim)), Found::Attribute(p, n, v) => format!("{p}@{n}={v}") })) }
        (out, x.complete())
    }
    #[test]
    fn split_anywhere() {
        let s = "<?xml version=\"1.0\"?>\n<!DOCTYPE x>\n<D:a xmlns:D=\"DAV:\">\n <D:b/><!-- <no> -- > --><c:d n='1>2' x:m = \"&quot;\" >a&amp;&#x5e9;&lt;<![CDATA[<&amp;]]]>\u{5e9}&no; </c:d >\n</D:a>\n";
        for size in 1..s.len() {
            assert_eq!(read(s, size), (["/a", "/a@D=DAV:", "/a/b", "/a/b=", "/a/d", "/a/d@n=1>2", "/a/d@m=\"", "/a/d=a&ש<<&amp;]ש&no;", "/a="].map(str::to_owned).to_vec(), true), "{size}");
        }
    }
    #[test]
    fn long_and_broken() {
        let long = "x".repeat(LONGEST + 1);
        for s in [format!("<a><b>{long}</b><c>1</c></a>"), format!("<a><b><![CDATA[{long}]]></b><c>1</c></a>"), format!("<a><b><![CDATA[{long}{long}]]></b><c>1</c></a>")] {
            for size in [1000, s.len()] { assert_eq!(read(&s, size), (["/a", "/a/b", "/a/b=too long", "/a/c", "/a/c=1", "/a="].map(str::to_owned).to_vec(), true)) }
        }
        for bad in ["", "text", "<a>", "<a></b>", "</a>", "<a", &"<a>".repeat(99), "<a><b></a></b>"] { assert!(!read(bad, 3).1, "{bad}") }
        assert_eq!(read(&format!("<a><!--{}--></a>", "-x".repeat(500)), 7), (vec!["/a".into(), "/a=".into()], true));
        // A server that sends no end keeps nothing growing.
        let mut x = Xml::default();
        x.feed(b"<a><b><![CDATA[", &mut |_| {});
        for _ in 0..1000 { x.feed(&[b']'; 1024], &mut |_| {}) }
        assert!(x.tag.len() <= LONGEST + 16 && x.text.len() <= LONGEST + 1);
        let mut out = vec![];
        x.feed(b"]]></b></a>", &mut |f| if let Found::End(p, t) = f { out.push((p.to_owned(), t.is_none())) });
        assert!(x.complete() && out == [("/a/b".to_owned(), true), ("/a".to_owned(), false)]);
        // Paths of long names end it: 64 levels of them would be 256 KB.
        assert!(!read(&format!("<{0}>", "n".repeat(600)).repeat(2), 100).1);
        assert!(read(&format!("<{0}></{0}>", "n".repeat(600)), 100).1);
    }
}
