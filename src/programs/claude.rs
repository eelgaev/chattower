//! Claude Code. It reads and writes Anthropic's messages, one JSON object in each line.

use super::{broke, has, sandbox, soon, too_long, whole, Broke, Caged, Head, Plan, Question, Run};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::borrow::Cow;

pub const KIND: &str = "claude_code";
pub const PATHS: &[&str] = &["/v1/messages", "/v1/messages?beta=true"];

pub(super) fn start(file: &str, head: &Head) -> Result<Caged, Broke> {
    let api = format!("http://127.0.0.1:{}", sandbox::PORT);
    let model = format!("--model={}", head.model);
    let effort = format!("--effort={}", head.effort);
    let mut args = vec!["/program", "-p", "--bare", "--restricted", "--tools", "", "--strict-mcp-config", "--disable-slash-commands", "--no-session-persistence", "--input-format", "stream-json",
        "--output-format", "stream-json", "--include-partial-messages", "--verbose", "--thinking-display", "summarized", "--system-prompt-file", "/system", &model];
    // The key is added outside of the sandbox.
    let mut env = vec![("ANTHROPIC_BASE_URL", api.as_str()), ("ANTHROPIC_API_KEY", "none"), ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"), ("DISABLE_AUTOUPDATER", "1"),
        ("DISABLE_COMPACT", "1"), ("CLAUDE_CODE_DISABLE_NONSTREAMING_FALLBACK", "1"), ("CLAUDE_CODE_MAX_RETRIES", "1")];
    match head.effort.as_str() { "" => {} "off" => env.push(("CLAUDE_CODE_DISABLE_THINKING", "1")), _ => args.push(&effort) }
    Ok(sandbox::start(&Plan { folder: None, files: &[(file, "/program")], texts: &[("/system", head.system())], env: &env, tmp_mb: 64, memory_mb: None, alone: false, tasks: None, most: None, calls: Some(0), run: &args })?)
}

/// A line of its output. The order of its fields is not always the same.
#[derive(Deserialize)]
struct Line<'a> {
    #[serde(rename = "type", borrow)] kind: Cow<'a, str>,
    #[serde(default, borrow)] event: Option<&'a RawValue>,
    #[serde(default)] is_error: bool,
    #[serde(default, borrow)] result: Option<Cow<'a, str>>,
    #[serde(default, borrow)] claude_code_version: Option<Cow<'a, str>>,
}
fn read(line: &[u8]) -> Result<Line<'_>, Broke> { serde_json::from_slice(line).map_err(|e| broke("server_protocol", e)) }
impl Line<'_> {
    /// Whether it ends a turn, and well.
    fn ends(&self) -> Result<bool, Broke> {
        if self.kind != "result" { return Ok(false) }
        if self.is_error { Err(broke("program_failed", self.result.as_deref().unwrap_or_default())) } else { Ok(true) }
    }
}

/// Waits until it has taken in a message.
async fn settled(run: &mut Run) -> Result<(), Broke> {
    loop { let Some(l) = run.line().await? else { return Err(run.ended().await) }; if read(&l)?.ends()? { return Ok(()) } }
}

pub(super) async fn version(run: &mut Run) -> Result<String, Broke> {
    run.send(b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"Hi\"},\"shouldQuery\":false}\n").await?;
    let mut version = String::new();
    loop {
        let Some(l) = run.line().await? else { return Err(run.ended().await) };
        let l = read(&l)?;
        if let Some(v) = &l.claude_code_version { version = v.to_string() }
        if l.ends()? { return Ok(version) }
    }
}

pub(super) async fn ask(run: &mut Run, q: &mut Question, mut b: Vec<u8>) -> Result<(), Broke> {
    // Earlier messages go in one by one. When they arrive together, Claude Code mixes them up.
    loop {
        if b.is_empty() { q.fill(&mut b).await? }
        if b.first() == Some(&b',') { b.remove(0); }
        while b.len() < 10 { q.fill(&mut b).await? }
        let user = b.starts_with(b"{\"role\":\"u");
        run.send(if user { b"{\"type\":\"user\",\"message\":" } else { b"{\"type\":\"assistant\",\"message\":" }).await?;
        let mut part = Part::default();
        loop {
            let (n, whole) = part.feed(&b);
            run.send(&b[..n]).await?;
            b.drain(..n);
            if whole { break }
            q.fill(&mut b).await?;
        }
        let last = q.left == 0 && b.is_empty();
        run.send(if user && !last { b",\"shouldQuery\":false}\n" } else { b"}\n" }).await?;
        if last { break }
        if user { soon(settled(run)).await? }
    }
    drop(b);
    loop {
        let line = tokio::select! { l = run.any() => l?, () = q.gone() => return Ok(()) };
        let Some(line) = line else { return Err(run.ended().await) };
        if !whole(&line) { if has(&line, "\"text_delta\"") { return Err(too_long()) } continue }
        let line = read(&line)?;
        if let ("stream_event", Some(event)) = (&*line.kind, line.event.map(RawValue::get)) {
            #[derive(Deserialize)]
            struct Kind<'a> { #[serde(rename = "type")] kind: &'a str }
            let kind = serde_json::from_str::<Kind>(event).map_or("", |k| k.kind);
            // It tries again after a connection broke, but the first half is already in the chat.
            if kind == "message_start" && q.begun { return Err(broke("server_connection", "the connection broke in the middle of the answer")) }
            if !q.event(event).await || kind == "message_stop" { return Ok(()) }
        } else if line.ends()? { return Err(broke("program_failed", "there was no answer")) }
    }
}

/// Finds the end of a JSON object that arrives in pieces.
#[derive(Default)]
struct Part { depth: u32, text: bool, escaped: bool }
impl Part {
    /// How many of these bytes belong to it, and whether it ends with them.
    fn feed(&mut self, b: &[u8]) -> (usize, bool) {
        for (i, c) in b.iter().enumerate() {
            if std::mem::take(&mut self.escaped) { continue }
            match c {
                b'\\' => self.escaped = self.text,
                b'"' => self.text = !self.text,
                b'{' | b'[' if !self.text => self.depth += 1,
                b'}' | b']' if !self.text => { self.depth = self.depth.saturating_sub(1); if self.depth == 0 { return (i + 1, true) } }
                _ => {}
            }
        }
        (b.len(), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn messages_end_where_they_should() {
        let one = r#"{"role":"user","content":[{"type":"text","text":"a } \" \\"},{"x":[1,{"y":"]"}]}]}"#;
        let all = format!("{one},{one}");
        for cut in 0..one.len() {
            let mut p = Part::default();
            assert_eq!(p.feed(&all.as_bytes()[..cut]), (cut, false), "{cut}");
            assert_eq!(p.feed(&all.as_bytes()[cut..]), (one.len() - cut, true), "{cut}");
        }
    }
    #[test]
    fn ends() {
        let ends = |l: &str| read(l.as_bytes()).ok().unwrap().ends().map_err(|e| e.text);
        assert_eq!((ends(r#"{"is_error":true,"result":"no \"x\"","type":"result"}"#), ends(r#"{"is_error":false,"type":"result"}"#), ends(r#"{"type":"user"}"#)), (Err("program_failed: no \"x\"".into()), Ok(true), Ok(false)));
    }
}
