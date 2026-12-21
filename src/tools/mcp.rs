//! Client for MCP servers over HTTP: the current stateless protocol, and the older one with sessions.

use super::plain;
use crate::{client::{err, Call, Error, Response, Result, Url}, llm::escape, scan::{Found, Scan}, store::{Tool, ToolServer}, App};
use serde::{de::IgnoredAny, Deserialize};
use serde_json::Value;
use std::time::Duration;
use tokio::time::timeout;

const MODERN: &str = "2026-07-28";
const LEGACY: &str = "2025-11-25";
/// Most tools taken from one server, and the longest description.
const MAX_TOOLS: usize = 100;
const MAX_TEXT: usize = 6000;

pub fn valid(url: &str, key: &str) -> bool { Url::parse(url).is_some() && key.len() <= 1024 && key.bytes().all(|b| b.is_ascii_graphic()) }

/// How to talk to a server. `id` is only there with the older protocol, and belongs
/// to one reply, so people never share what a server remembers.
#[derive(Debug, Clone)]
pub struct Session { version: String, id: Option<String> }

impl Session {
    fn modern(&self) -> bool { self.version == MODERN }
    /// The part of the parameters that every request of the current protocol has.
    fn meta(&self) -> String {
        if !self.modern() { return "\"_meta\":{}".into() }
        format!("\"_meta\":{{\"io.modelcontextprotocol/protocolVersion\":\"{MODERN}\",\"io.modelcontextprotocol/clientInfo\":{CLIENT},\"io.modelcontextprotocol/clientCapabilities\":{{}}}}")
    }

    /// Lets the server forget the session.
    pub async fn close(&self, app: &App, s: &ToolServer) {
        if self.id.is_some() { let _ = timeout(Duration::from_secs(2), async { send(app, s, self, "DELETE", "", None, &[]).await?.response().await }).await; }
    }
}
const CLIENT: &str = concat!("{\"name\":\"ChatTower\",\"version\":\"", env!("CARGO_PKG_VERSION"), "\"}");

async fn send(app: &App, s: &ToolServer, with: &Session, method: &str, what: &str, name: Option<&str>, body: &[&str]) -> Result<Call> {
    let Some(mut u) = Url::parse(&s.url) else { return err("server_address", "the address is not valid") };
    // Where most servers listen.
    if u.path.is_empty() { u.path = "/mcp".into() }
    let mut h = String::from("accept: application/json, text/event-stream\r\n");
    if !s.api_key.is_empty() { h += &format!("authorization: Bearer {}\r\n", s.api_key) }
    if !with.version.is_empty() { h += &format!("mcp-protocol-version: {}\r\n", with.version) }
    if let Some(i) = &with.id { h += &format!("mcp-session-id: {i}\r\n") }
    if with.modern() {
        h += &format!("mcp-method: {what}\r\n");
        if let Some(n) = name { h += &format!("mcp-name: {n}\r\n") }
    }
    let mut c = Call::open(app, &u, method, &h, body.iter().map(|b| b.len()).sum()).await?;
    for b in body { c.write(b.as_bytes()).await? }
    Ok(c)
}

/// Finds out how to talk to a server whose protocol is known from reading its tools.
pub async fn connect(app: &App, s: &ToolServer) -> Result<Session> {
    if s.protocol == MODERN { return Ok(Session { version: MODERN.into(), id: None }) }
    let none = Session { version: String::new(), id: None };
    let hello = format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{{\"protocolVersion\":\"{LEGACY}\",\"capabilities\":{{}},\"clientInfo\":{CLIENT}}}}}");
    let mut r = send(app, s, &none, "POST", "initialize", None, &[&hello]).await?.response().await?;
    r.check().await?;
    let (id, mut version, mut problem) = (r.session.take(), None, None);
    let mut a = Answer::new(r, "");
    while a.read(&mut |f| if let Found::Value(p, v) = f { match p { "/result/protocolVersion" => version = v.as_str().map(str::to_owned), "/error/message" => problem = Some(v), _ => {} } }).await? {}
    if let Some(p) = problem { return err("server_status", p) }
    let Some(version) = version.filter(|v| v.len() == 10 && v.bytes().all(|b| b.is_ascii_digit() || b == b'-')) else { return err("server_protocol", "this is not an MCP server") };
    let with = Session { version, id };
    send(app, s, &with, "POST", "", None, &["{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}"]).await?.response().await?.check().await?;
    Ok(with)
}

/// Reads the tools of a server and stores them. The stored list stays as it is if anything goes wrong.
pub async fn refresh(app: &App, s: &ToolServer) -> Result<usize> {
    let work = async {
        // Whoever doesn't know the current protocol answers with some error, or without `resultType`.
        let first = match list(app, s, &Session { version: MODERN.into(), id: None }).await {
            Err(e) if matches!(e.code, "server_status" | "server_protocol") => e,
            done => return done,
        };
        match connect(app, s).await {
            Ok(with) => { let done = list(app, s, &with).await; with.close(app, s).await; done }
            // These codes only exist in the current protocol, so its answer says more.
            Err(_) if first.detail.contains("-3202") => Err(first),
            Err(e) => Err(e),
        }
    };
    timeout(Duration::from_secs(15), work).await.unwrap_or_else(|_| err("server_timeout", "the server did not answer in time"))
}

#[derive(Default)]
struct Draft { name: String, text: String, input: Option<String>, reads: bool }

async fn list(app: &App, s: &ToolServer, with: &Session) -> Result<usize> {
    let broken = |e: crate::store::Error| Error { code: "internal", detail: e.to_string() };
    let next = s.generation + 1;
    app.store.start_tools(s.id, s.generation).await.map_err(broken)?;
    let (mut cursor, mut count): (Option<String>, usize) = (None, 0);
    for _ in 0..20 {
        let at = cursor.take().map_or(String::new(), |c| format!("\"cursor\":\"{}\",", escape(&c)));
        let body = format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{{{at}{}}}}}", with.meta());
        let mut r = send(app, s, with, "POST", "tools/list", None, &[&body]).await?.response().await?;
        r.check().await?;
        let (mut a, mut kind, mut problem) = (Answer::new(r, "/result/tools/inputSchema"), false, None);
        let (mut draft, mut ready) = (Draft::default(), Vec::new());
        loop {
            let more = a.read(&mut |f| match f {
                Found::Value("/result/tools/name", Value::String(n)) => draft.name = n,
                Found::Piece("/result/tools/description", t) | Found::Value("/result/tools/description", Value::String(t)) => if draft.text.len() < MAX_TEXT { draft.text += &t },
                Found::Value("/result/tools/annotations/readOnlyHint", v) => draft.reads = v == true,
                Found::Raw(b) => draft.input = std::str::from_utf8(b).ok().and_then(schema),
                Found::End("/result/tools") => ready.push(std::mem::take(&mut draft)),
                Found::Value("/result/nextCursor", Value::String(c)) => cursor = Some(c),
                Found::Value("/result/resultType", _) => kind = true,
                Found::Value("/error/message", v) => problem = Some(v),
                _ => {}
            }).await?;
            for t in ready.drain(..) {
                if count == MAX_TOOLS { break }
                let (Some(input), true) = (t.input, (1..=200).contains(&t.name.len()) && t.name.bytes().all(|b| b.is_ascii_graphic())) else { continue };
                let t = Tool { id: 0, server_id: s.id, alias: plain(&format!("{}__{}", s.prefix, t.name), 64), name: t.name, description: t.text, input, reads: t.reads };
                app.store.add_tool(&t, next).await.map_err(broken)?;
                count += 1;
            }
            if !more { break }
        }
        if let Some(p) = problem { return err("server_status", p) }
        if with.modern() && !kind { return err("server_protocol", "this server uses an older protocol") }
        if cursor.is_none() || count == MAX_TOOLS { break }
    }
    app.store.finish_tools(s.id, next, &with.version).await.map_err(broken)?;
    Ok(count)
}

/// Checks a schema, and adds what some LLM APIs insist on. Arguments that have to be repeated
/// in headers (`x-mcp-header`) aren't supported, so tools with them are left out.
fn schema(s: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Top { r#type: Option<IgnoredAny>, properties: Option<IgnoredAny> }
    let top: Top = serde_json::from_str(s).ok()?;
    if s.contains("\"x-mcp-header\"") { return None }
    let mut add = String::new();
    if top.r#type.is_none() { add += "\"type\":\"object\"," }
    if top.properties.is_none() { add += "\"properties\":{}," }
    let rest = s.strip_prefix('{')?.trim_start();
    if rest == "}" { add.pop(); }
    Some(format!("{{{add}{rest}"))
}

/// Reads one JSON-RPC answer, which comes as plain JSON or as the last event of a stream.
struct Answer { r: Response, scan: Scan, raw: &'static str, answered: bool, line: Line }

#[derive(Clone, Copy)]
enum Line {
    /// This many letters of `data:` were there so far.
    Start(usize),
    Data,
    Other,
}

impl Answer {
    fn new(r: Response, raw: &'static str) -> Answer { Answer { r, scan: Scan::whole(raw), raw, answered: false, line: Line::Start(0) } }

    /// `false` when the answer is complete.
    async fn read(&mut self, each: &mut impl FnMut(Found)) -> Result<bool> {
        let mut b = Vec::new();
        let more = self.r.read(&mut b).await?;
        if self.r.events { self.events(&b, each) } else { self.feed(&b, each) }
        if self.answered && self.scan.complete() { return Ok(false) }
        if !more { return err("server_protocol", "this is not an MCP answer") }
        Ok(true)
    }

    fn feed(&mut self, b: &[u8], each: &mut impl FnMut(Found)) {
        let answered = &mut self.answered;
        self.scan.feed(b, &mut |f| {
            if let Found::Value(p, _) | Found::End(p) = &f { *answered |= p.starts_with("/result") || p.starts_with("/error") }
            each(f)
        });
    }

    fn events(&mut self, b: &[u8], each: &mut impl FnMut(Found)) {
        let mut from = 0;
        for (i, &c) in b.iter().enumerate() {
            self.line = match self.line {
                Line::Start(0) if c == b'\n' => {
                    // The end of an event. Until the answer comes, these are only notices about progress.
                    if !self.answered { self.scan = Scan::whole(self.raw) }
                    Line::Start(0)
                }
                Line::Start(0) if c == b'\r' => Line::Start(0),
                Line::Data if c == b'\n' => { self.feed(&b[from..i], each); Line::Start(0) }
                Line::Data => Line::Data,
                _ if c == b'\n' => Line::Start(0),
                Line::Start(4) if c == b':' => { from = i + 1; Line::Data }
                Line::Start(n) if n < 4 && c == b"data"[n] => Line::Start(n + 1),
                _ => Line::Other,
            };
        }
        if matches!(self.line, Line::Data) { self.feed(&b[from..], each) }
    }
}

/// A call whose result is arriving.
pub struct Running {
    a: Answer,
    done: bool,
    /// The result has some text already, and another part of it may follow.
    any: bool,
    gap: bool,
    /// The tool reports an error.
    pub failed: bool,
}

impl Running {
    /// Starts a call; `args` has to be a JSON object. Tools can take minutes before they answer.
    pub async fn start(app: &App, s: &ToolServer, with: &Session, tool: &str, args: &str) -> Result<Call> {
        let head = format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":\"{}\",{},\"arguments\":", escape(tool), with.meta());
        send(app, s, with, "POST", "tools/call", Some(tool), &[&head, args, "}}"]).await
    }

    pub async fn answered(mut r: Response) -> Result<Running> {
        r.check().await?;
        Ok(Running { a: Answer::new(r, ""), done: false, any: false, gap: false, failed: false })
    }

    /// The next piece of the result; `None` at its end.
    pub async fn next(&mut self) -> Result<Option<String>> {
        let mut out = String::new();
        while out.is_empty() {
            if self.done { return Ok(None) }
            let (any, gap, failed) = (&mut self.any, &mut self.gap, &mut self.failed);
            let more = self.a.read(&mut |f| {
                let text = match f {
                    Found::Piece("/result/content/text" | "/result/content/resource/text" | "/error/message", t) => t,
                    Found::Value("/result/content/text" | "/result/content/resource/text", Value::String(t)) => t,
                    Found::Value("/error/message", v) => { *failed = true; v.as_str().unwrap_or("the tool failed").to_owned() }
                    Found::Value("/result/content/uri", Value::String(t)) => t + " ",
                    Found::Value("/result/content/type", v) if v == "image" || v == "audio" => format!("[The tool returned {} data, which can't be shown here.]", v.as_str().unwrap_or("")),
                    Found::Value("/result/isError", v) => { *failed |= v == true; return }
                    Found::Value("/result/resultType", v) if v == "input_required" => { *failed = true; "This tool asks for more input, which this app can't give.".into() }
                    Found::End("/result/content") => { *gap = *any; return }
                    _ => return,
                };
                if text.is_empty() { return }
                if std::mem::take(gap) { out.push('\n') }
                *any = true;
                out += &text;
            }).await?;
            self.done = !more;
        }
        Ok(Some(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schemas() {
        let fix = |s| schema(s).map(|s| serde_json::from_str::<Value>(&s).unwrap().to_string());
        assert_eq!(fix("{}").as_deref(), Some(r#"{"properties":{},"type":"object"}"#));
        assert_eq!(fix(r#"{ "type":"object" }"#).as_deref(), Some(r#"{"properties":{},"type":"object"}"#));
        assert_eq!(fix(r#"{"type":"object","properties":{"a":{}}}"#).as_deref(), Some(r#"{"properties":{"a":{}},"type":"object"}"#));
        for bad in ["", "[]", "{", r#"{"properties":{"a":{"x-mcp-header":"A"}}}"#] { assert_eq!(schema(bad), None, "{bad}") }
    }
}
