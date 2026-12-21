//! Codex. Its app server reads and writes JSON-RPC, one message in each line.

use super::{broke, has, sandbox, soon, too_long, whole, Broke, Caged, Head, Plan, Question, Run};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, value::RawValue};
use std::borrow::Cow;

pub const KIND: &str = "codex";
pub const PATHS: &[&str] = &["/v1/responses"];

/// Everything that would give the model tools, or tell it about a computer that it can't see.
const OFF: &[&str] = &["shell_tool", "unified_exec", "apps", "browser_use", "browser_use_external", "browser_use_full_cdp_access", "computer_use", "image_generation", "in_app_browser", "hooks", "goals", "multi_agent",
    "multi_agent_v2", "view_image", "plugins", "memories", "tool_suggest", "tool_search", "collaboration_modes", "enable_request_compression", "js_repl", "remote_plugin", "standalone_web_search", "code_mode_host",
    "incremental_tools", "workspace_dependencies", "shell_snapshot", "enable_mcp_apps", "remote_models"];

const SETTINGS: &str = r#"model_catalog_json = "/models.json"
model_provider = "chat"
model_reasoning_summary = "auto"
web_search = "disabled"
check_for_update_on_startup = false
project_doc_max_bytes = 0
include_permissions_instructions = false
include_environment_context = false
include_apps_instructions = false
analytics.enabled = false
skills.bundled.enabled = false
skills.include_instructions = false
tools.experimental_request_user_input.enabled = false
"#;

pub(super) fn start(file: &str, head: &Head) -> Result<Caged, Broke> {
    // It has instructions and tools of its own for every model that it knows, so it only gets to know this one.
    let models = json!({ "models": [{
        "slug": head.model, "display_name": head.model, "description": null, "supported_reasoning_levels": [], "shell_type": "disabled", "visibility": "list", "supported_in_api": true, "priority": 1,
        "base_instructions": "", "supports_reasoning_summaries": true, "support_verbosity": false, "truncation_policy": { "mode": "tokens", "limit": 10000 }, "supports_parallel_tool_calls": false,
        // This app makes sure that a chat fits into the model.
        "experimental_supported_tools": [], "input_modalities": ["text", "image"], "supports_search_tool": false, "context_window": 100_000_000, "apply_patch_tool_type": null,
    }] }).to_string();
    // Errors of the API end everything outside of the sandbox. The key is added there too.
    let mut settings = format!("{SETTINGS}[model_providers.chat]\nname = \"OpenAI\"\nbase_url = \"http://127.0.0.1:{}/v1\"\nenv_key = \"KEY\"\nwire_api = \"responses\"\nrequest_max_retries = 0\nstream_max_retries = 0\nrequires_openai_auth = false\n[features]\n", sandbox::PORT);
    for f in OFF { settings += &format!("{f} = false\n") }
    Ok(sandbox::start(&Plan {
        folder: None, files: &[(file, "/program")], texts: &[("/models.json", &models), ("/etc/codex/config.toml", &settings)], env: &[("CODEX_HOME", "/tmp"), ("KEY", "none")],
        tmp_mb: 64, memory_mb: None, alone: false, tasks: None, most: None, calls: Some(0), run: &["/program", "app-server"],
    })?)
}

/// Both answers to what we ask for and news have this form.
#[derive(Deserialize)]
struct Message<'a> {
    id: Option<serde_json::Value>,
    #[serde(borrow)] method: Option<Cow<'a, str>>,
    #[serde(borrow)] params: Option<&'a RawValue>,
    #[serde(borrow)] result: Option<&'a RawValue>,
    error: Option<Problem>,
}
#[derive(Deserialize)]
struct Problem { message: String }

#[derive(Deserialize)]
struct Delta { delta: String }
#[derive(Deserialize)]
struct Completed { item: Item }
#[derive(Deserialize)]
struct Item { #[serde(rename = "type")] kind: String, #[serde(default)] summary: Vec<String> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Usage { token_usage: Last }
#[derive(Deserialize)]
struct Last { last: Tokens }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tokens { input_tokens: i64, output_tokens: i64 }
#[derive(Deserialize)]
struct Ended { turn: Turn }
#[derive(Deserialize)]
struct Turn { status: String, error: Option<Problem> }

fn read<T: DeserializeOwned>(json: Option<&RawValue>) -> Result<T, Broke> { serde_json::from_str(json.map_or("null", RawValue::get)).map_err(|e| broke("server_protocol", e)) }

/// Reads a message. `None` if it was a question to us: nobody is there to answer those.
async fn message<'a>(run: &mut Run, line: &'a [u8]) -> Result<Option<Message<'a>>, Broke> {
    let m: Message = serde_json::from_slice(line).map_err(|e| broke("server_protocol", e))?;
    let (Some(id), Some(_)) = (&m.id, &m.method) else { return Ok(Some(m)) };
    run.send(format!("{}\n", json!({ "id": id, "error": { "code": -32601, "message": "not available" } })).as_bytes()).await?;
    Ok(None)
}

/// Waits for the answer to one of our messages.
async fn reply<T: DeserializeOwned>(run: &mut Run, id: i64) -> Result<T, Broke> {
    loop {
        let Some(l) = run.line().await? else { return Err(run.ended().await) };
        let Some(m) = message(run, &l).await? else { continue };
        if m.id.is_none_or(|i| i != id) { continue }
        return match m.error { Some(e) => Err(broke("program_failed", e.message)), None => read(m.result) };
    }
}

async fn call<T: DeserializeOwned>(run: &mut Run, id: i64, method: &str, params: serde_json::Value) -> Result<T, Broke> {
    run.send(format!("{}\n", json!({ "id": id, "method": method, "params": params })).as_bytes()).await?;
    reply(run, id).await
}

/// Opens a chat that only exists in memory. Returns its id, and what Codex says about itself.
async fn open(run: &mut Run, head: &Head) -> Result<(String, String), Broke> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Hello { user_agent: String }
    #[derive(Deserialize)]
    struct New { thread: Thread }
    #[derive(Deserialize)]
    struct Thread { id: String }
    let hello: Hello = call(run, 1, "initialize", json!({ "clientInfo": { "name": "chat", "title": null, "version": "1" }, "capabilities": { "experimentalApi": true } })).await?;
    run.send(b"{\"method\":\"initialized\"}\n").await?;
    let new: New = call(run, 2, "thread/start", json!({ "model": head.model, "ephemeral": true, "approvalPolicy": "never", "sandbox": "read-only", "baseInstructions": head.system(), "environments": [] })).await?;
    Ok((new.thread.id, hello.user_agent))
}

/// It calls itself `chat/0.177.4 (…)`, after the name we give it.
pub(super) async fn version(run: &mut Run, head: &Head) -> Result<String, Broke> {
    let (_, name) = open(run, head).await?;
    Ok(name.split_once('/').and_then(|(_, v)| v.split(' ').next()).unwrap_or_default().into())
}

pub(super) async fn ask(run: &mut Run, head: &Head, q: &mut Question, mut b: Vec<u8>) -> Result<(), Broke> {
    let (thread, _) = soon(open(run, head)).await?;
    run.send(format!("{{\"id\":3,\"method\":\"thread/inject_items\",\"params\":{{\"threadId\":{},\"items\":[", json!(thread)).as_bytes()).await?;
    loop {
        run.send(&b).await?;
        b.clear();
        if q.left == 0 { break }
        q.fill(&mut b).await?;
    }
    drop(b);
    run.send(b"]}}\n").await?;
    soon(reply::<serde_json::Value>(run, 3)).await?;
    // The question is already in there.
    run.send(format!("{}\n", json!({ "id": 4, "method": "turn/start", "params": { "threadId": thread, "input": [], "effort": head.effort(), "summary": "auto" } })).as_bytes()).await?;
    // Thoughts come in pieces or all at once, and there may be several.
    let (mut any, mut pieces) = (false, false);
    loop {
        let line = tokio::select! { l = run.any() => l?, () = q.gone() => return Ok(()) };
        let Some(line) = line else { return Err(run.ended().await) };
        if !whole(&line) {
            if has(&line, "\"item/agentMessage/delta\"") { return Err(too_long()) }
            // This one repeats the answer.
            if !has(&line, "\"turn/completed\"") { continue }
            let s = String::from_utf8_lossy(&line);
            let status = s.rsplit_once("\"status\":\"").and_then(|(_, s)| s.split_once('"')).map_or("completed", |s| s.0);
            if status != "completed" { return Err(broke("program_failed", status)) }
            q.done().await;
            return Ok(());
        }
        let Some(m) = message(run, &line).await? else { continue };
        if let Some(e) = m.error { return Err(broke("program_failed", e.message)) }
        let on = match m.method.as_deref().unwrap_or_default() {
            "item/agentMessage/delta" => q.text(&read::<Delta>(m.params)?.delta).await,
            "item/reasoning/summaryTextDelta" => {
                let t = read::<Delta>(m.params)?.delta;
                pieces = true;
                let gap = std::mem::take(&mut any);
                q.think(&if gap { format!("\n\n{t}") } else { t }).await
            }
            "item/reasoning/summaryPartAdded" => { any |= pieces; true }
            "item/completed" => {
                let item = read::<Completed>(m.params)?.item;
                if item.kind != "reasoning" { continue }
                if std::mem::take(&mut pieces) { any = true; continue }
                if item.summary.is_empty() { continue }
                let t = item.summary.join("\n\n");
                q.think(&if std::mem::replace(&mut any, true) { format!("\n\n{t}") } else { t }).await
            }
            "thread/tokenUsage/updated" => { let t = read::<Usage>(m.params)?.token_usage.last; q.tokens(t.input_tokens, t.output_tokens).await }
            "turn/completed" => {
                let t = read::<Ended>(m.params)?.turn;
                if t.status != "completed" { return Err(broke("program_failed", t.error.map_or(t.status, |e| e.message))) }
                q.done().await;
                false
            }
            _ => true,
        };
        if !on { return Ok(()) }
    }
}
