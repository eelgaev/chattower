//! opencode. It is a web server itself, so it gets called inside of the sandbox.

use super::{broke, has, sandbox, too_long, whole, soon, Broke, Call, Caged, Head, Lines, Plan, Question, Run};
use crate::client::Response;
use serde::Deserialize;
use serde_json::{json, value::RawValue};
use std::borrow::Cow;

pub const KIND: &str = "opencode";
pub const PATHS: &[&str] = &["/v1/chat/completions"];
const ITS_PORT: u16 = 4001;

pub(super) fn start(file: &str, head: &Head) -> Result<Caged, Broke> {
    let body = head.effort().map_or(json!({}), |e| json!({ "reasoning_effort": e }));
    let settings = json!({
        "permissions": [{ "action": "*", "resource": "*", "effect": "deny" }],
        "agents": { "chat": { "system": head.system(), "mode": "primary" } },
        "update": "disable", "snapshots": false,
        "providers": { "own": {
            "name": "own", "package": "@opencode/ai/providers/openai-compatible",
            // The key is added outside of the sandbox.
            "settings": { "baseURL": format!("http://127.0.0.1:{}/v1", sandbox::PORT), "apiKey": "none" },
            "models": { &head.model: {
                "name": head.model, "body": body,
                // This app makes sure that a chat fits into the model.
                "limit": { "context": 100_000_000, "output": head.output.unwrap_or(32_000).min(32_000) },
                "capabilities": { "reasoning": { "supported": true }, "tools": false, "input": ["text", "image"], "output": ["text"] },
            } },
        } },
    }).to_string();
    let port = ITS_PORT.to_string();
    Ok(sandbox::start(&Plan {
        folder: None, files: &[(file, "/program")], texts: &[("/settings.json", &settings)],
        // Nobody but us can call it, but it insists on a password.
        env: &[("OPENCODE_CONFIG", "/settings.json"), ("OPENCODE_PASSWORD", "x"), ("OPENCODE_SERVER_PASSWORD", "x"), ("OPENCODE_DISABLE_MODELS_FETCH", "1"), ("OPENCODE_DISABLE_AUTOUPDATE", "1"),
            ("OPENCODE_DISABLE_CLAUDE_CODE", "1"), ("OPENCODE_DISABLE_FILEWATCHER", "1"), ("OPENCODE_CONFIG_PROJECT_DISABLE", "1"), ("OPENCODE_DISABLE_FREE_MODELS", "1")],
        // It keeps the chat in a database in there, with all pictures.
        tmp_mb: 512, memory_mb: None, alone: false, tasks: None, most: None, calls: Some(3), run: &["/program", "serve", "--hostname", "127.0.0.1", "--port", &port],
    })?)
}

async fn ready(run: &mut Run) -> Result<(), Broke> {
    loop { let Some(l) = run.line().await? else { return Err(run.ended().await) }; if l.windows(9).any(|w| w == b"listening") { return Ok(()) } }
}

/// The head of a request. `auth` is the password from above.
async fn open(run: &mut Run, method: &str, path: &str, len: usize) -> Result<Call, Broke> {
    let to = run.calls.pop().ok_or_else(|| broke("program_failed", "no connection is left"))?;
    let mut call = Call::over(to.connect(([127, 0, 0, 1], ITS_PORT).into()).await?);
    call.write(format!("{method} {path} HTTP/1.1\r\nhost: 127.0.0.1\r\nauthorization: Basic b3BlbmNvZGU6eA==\r\ncontent-type: application/json\r\ncontent-length: {len}\r\nconnection: close\r\n\r\n").as_bytes()).await?;
    Ok(call)
}

async fn fine(call: Call) -> Result<Response, Broke> {
    let mut r = call.response().await?;
    r.check().await.map_err(|e| broke("program_failed", e.detail))?;
    Ok(r)
}

pub(super) async fn version(run: &mut Run) -> Result<String, Broke> {
    #[derive(Deserialize)]
    struct Info { version: String }
    ready(run).await?;
    let (mut r, mut b) = (fine(open(run, "GET", "/api/info", 0).await?).await?, Vec::new());
    while b.len() < super::LONGEST && r.read(&mut b).await? {}
    serde_json::from_slice::<Info>(&b).map(|i| i.version).map_err(|e| broke("server_protocol", e))
}

#[derive(Deserialize)]
struct Event<'a> { #[serde(rename = "type", borrow)] kind: Cow<'a, str>, #[serde(borrow)] data: Option<&'a RawValue> }
#[derive(Deserialize)]
struct Delta { delta: String }
#[derive(Deserialize)]
struct Step { finish: Option<String>, tokens: Option<Tokens> }
#[derive(Deserialize)]
struct Tokens { input: i64, output: i64, reasoning: i64, cache: Cached }
#[derive(Deserialize)]
struct Cached { read: i64, write: i64 }
#[derive(Deserialize)]
struct Failed { error: Problem }
#[derive(Deserialize)]
struct Problem { message: Option<String> }

fn read<'a, T: Deserialize<'a>>(json: Option<&'a RawValue>) -> Result<T, Broke> { serde_json::from_str(json.map_or("null", RawValue::get)).map_err(|e| broke("server_protocol", e)) }

/// The next line of an event stream. Nothing is lost when this is dropped while it waits.
async fn line(r: &mut Response, lines: &mut Lines) -> Result<Option<Vec<u8>>, Broke> {
    loop {
        if let Some(l) = lines.next() { return Ok(Some(l)) }
        if !r.read(&mut lines.buf).await? { return Ok(None) }
    }
}

pub(super) async fn ask(run: &mut Run, head: &Head, q: &mut Question, mut b: Vec<u8>) -> Result<(), Broke> {
    soon(ready(run)).await?;
    let mut events = soon(async { fine(open(run, "GET", "/api/event", 0).await?).await }).await?;
    // The whole chat with the question. It belongs to a session that has just ended.
    let before = json!({
        "id": "ses_1", "projectID": "global", "agent": "chat", "model": { "id": head.model, "providerID": "own" }, "title": "chat", "cost": 0,
        "tokens": { "input": 0, "output": 0, "reasoning": 0, "cache": { "read": 0, "write": 0 } }, "time": { "created": 1, "updated": 1 }, "location": { "directory": "/tmp" },
    });
    let before = format!("{{\"info\":{before},\"messages\":[");
    let after = "]}";
    let mut call = open(run, "POST", "/api/experimental/session/import", before.len() + b.len() + q.left + after.len()).await?;
    call.write(before.as_bytes()).await?;
    loop {
        call.write(&b).await?;
        b.clear();
        if q.left == 0 { break }
        q.fill(&mut b).await?;
    }
    drop(b);
    call.write(after.as_bytes()).await?;
    soon(fine(call)).await?;
    // An empty question isn't sent, but makes it answer the last one.
    const GO: &str = "{\"text\":\"\"}";
    let mut call = open(run, "POST", "/api/session/ses_1/prompt", GO.len()).await?;
    call.write(GO.as_bytes()).await?;
    soon(fine(call)).await?;
    let mut lines = Lines::default();
    loop {
        let line = tokio::select! {
            l = line(&mut events, &mut lines) => l?,
            l = run.line() => { if l?.is_none() { return Err(run.ended().await) } continue }
            () = q.gone() => return Ok(()),
        };
        let Some(line) = line else { return Err(run.ended().await) };
        if !whole(&line) { if has(&line, "\"session.text.delta\"") { return Err(too_long()) } continue }
        let Some(e) = line.strip_prefix(b"data:") else { continue };
        let e: Event = serde_json::from_slice(e).map_err(|e| broke("server_protocol", e))?;
        let on = match &*e.kind {
            "session.text.delta" => q.text(&read::<Delta>(e.data)?.delta).await,
            "session.reasoning.delta" => q.think(&read::<Delta>(e.data)?.delta).await,
            "session.step.ended" => {
                let s: Step = read(e.data)?;
                if matches!(s.finish.as_deref(), Some("length" | "content-filter")) { q.event(&json!({ "choices": [{ "finish_reason": if s.finish.as_deref() == Some("length") { "length" } else { "content_filter" } }] }).to_string()).await; }
                match s.tokens { Some(t) => q.tokens(t.input + t.cache.read + t.cache.write, t.output + t.reasoning).await, None => true }
            }
            "session.step.failed" | "session.execution.failed" => return Err(broke("program_failed", read::<Failed>(e.data)?.error.message.unwrap_or_default())),
            // The first half is already in the chat.
            "session.retry.scheduled" => return Err(broke("server_connection", "the connection broke in the middle of the answer")),
            "session.execution.succeeded" => { q.done().await; false }
            _ => true,
        };
        if !on { return Ok(()) }
    }
}
