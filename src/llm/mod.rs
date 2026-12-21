//! Talks to LLM servers: OpenAI-style ones, and Anthropic and Google through their own APIs.

mod info;
mod wire;
pub use info::{choose, complete, find, forget, models, learn, Cache, Info, Use};
pub use wire::{escape, Embed, Event, Events, Request, Why, SELF_HOSTED};

use crate::{programs::{claude, codex, opencode}, client::{err, percent, Call, Error, Result, Url}, store::Server, App};

/// The kinds of servers an admin can choose on the setup page.
const KINDS: &[&str] = &["legion", "llamacpp", "vllm", "sglang", "proxy", "openai", "anthropic", "google", "other", claude::KIND, codex::KIND, opencode::KIND];

/// Accepts what people paste: with or without the version or a slash at the end.
pub fn address(s: &str, kind: &str) -> Option<Url> {
    let mut u = Url::parse(s).filter(|u| !u.path.contains('?'))?;
    u.path.truncate(u.path.trim_end_matches('/').len());
    if u.path.is_empty() { u.path = if kind == "google" { "/v1beta".into() } else { "/v1".into() } }
    Some(u)
}

pub fn valid(kind: &str, base_url: &str, api_key: &str) -> bool { KINDS.contains(&kind) && address(base_url, kind).is_some() && api_key.len() <= 1024 && api_key.bytes().all(|b| b.is_ascii_graphic()) }

/// The header with the key.
pub fn sign(kind: &str, key: &str) -> String {
    match kind {
        "anthropic" | claude::KIND => format!("x-api-key: {key}\r\n"),
        _ if key.is_empty() => String::new(),
        "google" => format!("x-goog-api-key: {key}\r\n"),
        _ => format!("authorization: Bearer {key}\r\n"),
    }
}

/// `path` follows the version part of the address, like `/models`; with `root`, it replaces it.
pub async fn start(app: &App, s: &Server, method: &str, root: bool, path: &str, body_len: usize) -> Result<Call> {
    let Some(mut u) = address(&s.base_url, &s.kind) else { return err("server_address", "the address is not valid") };
    if root { u.path.truncate(u.path.strip_suffix("/v1").map_or(u.path.len(), str::len)) }
    u.path += path;
    let mut auth = sign(&s.kind, &s.api_key);
    // Programs do that themselves, and only need this for the list of models.
    if ["anthropic", claude::KIND].contains(&s.kind.as_str()) { auth += "anthropic-version: 2026-10-21\r\n" }
    Call::open(app, &u, method, &auth, body_len).await
}

/// Whether a server refused a request because of the wish for how much to think.
/// Whether a server says that its model can't take this kind of file: `image`, `audio` or `video`.
pub fn refuses_media(e: &Error, kind: &str) -> bool {
    let text = e.detail.to_ascii_lowercase();
    // "At most 1 image(s) may be provided" is about too many.
    let many = text.contains("at most") && !text.contains("at most 0");
    e.code == "server_status" && !many && [kind, "multimodal", "multi-modal", "modalit", "content[", "content type", "content part"].iter().any(|w| text.contains(w))
}

pub fn refuses_effort(e: &Error) -> bool { e.code == "server_status" && ["effort", "reasoning", "thinking", "output_config"].iter().any(|w| e.detail.to_ascii_lowercase().contains(w)) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions_are_optional() {
        let p = |s, kind| address(s, kind).map(|u| u.path);
        assert_eq!(p("http://10.0.0.2:8090", "other").as_deref(), Some("/v1"));
        assert_eq!(p("https://api.openai.com/v1/", "openai").as_deref(), Some("/v1"));
        assert_eq!(p("https://g.example/", "google").as_deref(), Some("/v1beta"));
        assert_eq!(p("http://x/v1?a", "other"), None);
    }
}
