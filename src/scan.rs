//! Reads JSON as it arrives and reports every simple value with its path, so
//! an answer of any size needs almost no memory.

use serde_json::Value;

pub enum Found<'a> {
    /// A text, number, true, false or null. Lists add nothing to the path: both
    /// values of `{"a":{"b":[1,2]}}` are at `/a/b`.
    Value(&'a str, Value),
    /// The beginning of a long text; more pieces or the final `Value` follow.
    Piece(&'a str, String),
    /// The whole object at the `raw` path as it was sent, or nothing if it is too long.
    Raw(&'a [u8]),
    /// The object at this path is complete.
    End(&'a str),
}

#[derive(Default)]
pub struct Scan {
    /// Report long texts in pieces. Otherwise they are cut, for when nothing that matters is long.
    pieces: bool,
    /// Where to take an object as it is, without looking into it.
    raw: &'static str,
    stack: Vec<(bool, usize)>,
    path: String,
    token: Vec<u8>,
    in_text: bool,
    escaped: bool,
    /// Digits left of a `\u1234`.
    hex: u8,
    /// How deep we are inside the raw object.
    deep: usize,
    started: bool,
    broken: bool,
}

const LONGEST: usize = 1024;
const PIECE: usize = 4096;
const LONGEST_RAW: usize = 16 * 1024;

impl Scan {
    /// Reports long texts in pieces; see `raw` above.
    pub fn whole(raw: &'static str) -> Scan { Scan { pieces: true, raw, ..Scan::default() } }

    pub fn feed(&mut self, b: &[u8], each: &mut impl FnMut(Found)) {
        for &c in b {
            if self.broken { return }
            if self.deep > 0 { self.raw(c, each); continue }
            if self.in_text {
                if !self.escaped && c == b'"' { self.in_text = false; self.token.push(c); continue }
                if self.pieces && self.token.len() >= PIECE && self.may_split(c) {
                    self.token.push(b'"');
                    if let Some(Value::String(s)) = self.take() { each(Found::Piece(&self.path, s)) }
                    self.token.push(b'"');
                }
                self.hex = if self.escaped && c == b'u' { 4 } else { self.hex.saturating_sub(1) };
                self.escaped = !self.escaped && c == b'\\';
                if self.pieces || self.token.len() < LONGEST { self.token.push(c) }
                continue;
            }
            match c {
                b'"' => { self.in_text = true; self.token.clear(); self.token.push(c) }
                b':' => {
                    let Some((false, base)) = self.stack.last().copied() else { self.broken = true; return };
                    self.path.truncate(base);
                    self.path.push('/');
                    if let Some(Value::String(k)) = self.take() { self.path += &k }
                }
                b'{' if self.started && self.path == self.raw => { self.token.clear(); self.token.push(c); self.deep = 1 }
                b'[' | b'{' => {
                    self.started = true;
                    self.token.clear();
                    self.stack.push((c == b'[', self.path.len()));
                    self.broken = self.stack.len() > 64;
                }
                b',' | b']' | b'}' => {
                    if let Some(v) = self.take() { each(Found::Value(&self.path, v)) }
                    if c == b',' { continue }
                    match self.stack.pop() {
                        Some((list, base)) if list == (c == b']') => { self.path.truncate(base); if !list { each(Found::End(&self.path)) } }
                        _ => self.broken = true,
                    }
                }
                _ if c.is_ascii_whitespace() => {}
                _ => if self.token.len() < LONGEST { self.token.push(c) },
            }
        }
    }

    fn raw(&mut self, c: u8, each: &mut impl FnMut(Found)) {
        if self.token.len() <= LONGEST_RAW { self.token.push(c) }
        if self.in_text {
            if !self.escaped && c == b'"' { self.in_text = false }
            self.escaped = !self.escaped && c == b'\\';
            return;
        }
        match c { b'"' => self.in_text = true, b'{' | b'[' => self.deep += 1, b'}' | b']' => self.deep -= 1, _ => {} }
        if self.deep == 0 {
            each(Found::Raw(if self.token.len() <= LONGEST_RAW { &self.token } else { &[] }));
            self.token = Vec::new();
        }
    }

    /// Whether a text may be split before `c`: not inside of a letter, however it is written.
    fn may_split(&self, c: u8) -> bool {
        let half = |t: &[u8]| matches!(t, [.., b'\\', b'u', b'd' | b'D', b'8' | b'9' | b'a' | b'b' | b'A' | b'B', _, _]);
        !self.escaped && self.hex == 0 && c & 0xC0 != 0x80 && !(c == b'\\' && half(&self.token))
    }

    /// Whether everything that was opened is closed again.
    pub fn complete(&self) -> bool { self.started && self.stack.is_empty() && !self.broken }

    fn take(&mut self) -> Option<Value> {
        if self.token.is_empty() { return None }
        let v = serde_json::from_slice(&self.token).ok();
        self.token.clear();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_anywhere() {
        let s = r#" {"a" : [1, {"b":"x\"},{","c":null}, true ], "ש":{"d":-1.5},"e":{},"f":[]} "#;
        for size in 1..s.len() {
            let (mut n, mut out) = (Scan::default(), Vec::new());
            for p in s.as_bytes().chunks(size) { n.feed(p, &mut |f| out.push(match f { Found::Value(p, v) => format!("{p}={v}"), Found::End(p) => format!("end {p}"), _ => unreachable!() })) }
            assert!(n.complete());
            assert_eq!(out, ["/a=1", r#"/a/b="x\"},{""#, "/a/c=null", "end /a", "/a=true", "/ש/d=-1.5", "end /ש", "end /e", "end "]);
        }
        for bad in ["", "<html>hi</html>", r#"{"a":1"#, "{]", "[1}", "1", &"[".repeat(100)] { let mut n = Scan::default(); n.feed(bad.as_bytes(), &mut |_| {}); assert!(!n.complete(), "{bad}") }
    }
    #[test]
    fn long_texts_come_in_whole_letters() {
        let text = "aש👋\n\"".repeat(3000);
        // Once as it is, and once with every letter written as \u1234.
        let plain = serde_json::to_string(&text).unwrap();
        let mut coded = String::from("\"");
        for u in text.encode_utf16() { coded += &format!("\\u{u:04x}") }
        coded.push('"');
        for t in [plain, coded] {
            let (mut n, mut out, mut pieces) = (Scan { pieces: true, ..Scan::default() }, String::new(), 0);
            for p in format!("{{\"a\":{t}}}").as_bytes().chunks(999) {
                n.feed(p, &mut |f| match f { Found::Piece("/a", s) => { assert!(s.len() <= PIECE + 16); pieces += 1; out += &s } Found::Value("/a", v) => out += v.as_str().unwrap(), _ => {} })
            }
            assert!(n.complete() && out == text && pieces > 3);
        }
    }
    #[test]
    fn raw_objects_stay_as_they_are() {
        let raw = r#"{"type": "object","x":["}\"",{}]}"#;
        let s = format!(r#"{{"t":[{{"s":{raw},"n":1}},{{"n":2,"s":{{}}}},{{"s":{{"l":"{}"}}}}]}}"#, "x".repeat(LONGEST_RAW));
        for size in [1, 7, 4096] {
            let (mut n, mut out) = (Scan { raw: "/t/s", ..Scan::default() }, Vec::new());
            for p in s.as_bytes().chunks(size) { n.feed(p, &mut |f| out.push(match f { Found::Raw(r) => String::from_utf8(r.to_vec()).unwrap(), Found::Value(p, v) => format!("{p}={v}"), Found::End(p) => p.to_owned(), _ => unreachable!() })) }
            assert!(n.complete());
            assert_eq!(out, [raw, "/t/n=1", "/t", "/t/n=2", "{}", "/t", "", "/t", ""]);
        }
    }
}
