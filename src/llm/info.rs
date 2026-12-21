//! What servers tell about their models. Every server does it differently, and
//! what none of them says stays unknown.

use super::{err, percent, refuses_media, start, Embed, Error, Result};
use crate::{programs::{self, claude, codex, opencode}, scan::{Found, Scan}, store::{ModelSettings, Server}, App};
use serde_json::Value;
use std::{sync::Mutex, time::{Duration, Instant}};
use tokio::time::timeout;

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Info {
    /// Tokens that fit into the model, for question and answer together.
    pub context: Option<i64>,
    /// Longest answer in tokens.
    pub output: Option<i64>,
    pub vision: Option<bool>,
    pub audio: Option<bool>,
    pub video: Option<bool>,
    pub tools: Option<bool>,
    pub thinking: Option<bool>,
    /// Anthropic only: the model decides by itself how much it thinks.
    pub adaptive: bool,
    /// Whether it takes a wish for how much to think.
    pub effort: Option<bool>,
}

impl Info {
    /// What is the same for every model of a provider, as its list doesn't say it.
    fn of(kind: &str, name: &str) -> Info {
        match kind {
            "anthropic" => Info { audio: Some(false), video: Some(false), tools: Some(true), ..Info::default() },
            // They have tools of their own, but none of them are on.
            claude::KIND | codex::KIND | opencode::KIND => Info { audio: Some(false), video: Some(false), tools: Some(false), ..Info::default() },
            "google" => { let all = name.starts_with("gemini").then_some(true); Info { audio: all, video: all, tools: Some(true), ..Info::default() } }
            "openai" => Info { audio: Some(false), video: Some(false), ..Info::default() },
            _ => Info::default(),
        }
    }

    fn see(&mut self, path: &str, v: &Value) {
        let yes = v.as_bool();
        match path {
            // Some servers report both what the model could do and what it was started with. The smaller one counts.
            "/meta/n_ctx" | "/max_model_len" | "/context_length" | "/context_window" | "/max_input_tokens" | "/inputTokenLimit" | "/model_info/max_input_tokens" | "/default_generation_settings/n_ctx" =>
                if let Some(n) = v.as_i64().filter(|n| *n > 0) { self.context = Some(self.context.map_or(n, |c| c.min(n))) },
            "/max_tokens" | "/outputTokenLimit" | "/model_info/max_output_tokens" => self.output = v.as_i64().filter(|n| *n > 0).or(self.output),
            "/architecture/input_modalities" => for (to, kind) in [(&mut self.vision, "image"), (&mut self.audio, "audio"), (&mut self.video, "video")] { *to = Some(*to == Some(true) || v == kind) },
            "/capabilities" if v == "vision" => self.vision = Some(true),
            "/capabilities/image_input/supported" | "/modalities/vision" | "/has_image_understanding" | "/model_info/supports_vision" => self.vision = yes.or(self.vision),
            "/modalities/audio" | "/model_info/supports_audio_input" => self.audio = yes.or(self.audio),
            "/modalities/video" | "/model_info/supports_video_input" => self.video = yes.or(self.video),
            "/chat_template_caps/supports_tools" | "/model_info/supports_function_calling" => self.tools = yes.or(self.tools),
            // SGLang only finds tool calls in a reply if it was started with a parser for them.
            "/tool_call_parser" => self.tools = Some(!v.is_null()),
            "/reasoning_parser" => self.thinking = Some(!v.is_null()),
            "/thinking" | "/capabilities/thinking/supported" | "/model_info/supports_reasoning" => self.thinking = yes.or(self.thinking),
            "/capabilities/effort/supported" => self.effort = yes.or(self.effort),
            // One by one, the levels that the model knows.
            "/chat_template_caps/reasoning_effort_levels" => (self.effort, self.thinking) = (Some(true), Some(true)),
            "/capabilities/thinking/types/adaptive/supported" => self.adaptive = yes == Some(true),
            _ => {}
        }
    }

    /// Corrections by an admin win over what the server says.
    pub fn apply(&mut self, m: &ModelSettings) {
        self.context = m.context.or(self.context);
        self.vision = m.vision.or(self.vision);
        self.audio = m.audio.or(self.audio);
        self.video = m.video.or(self.video);
        self.tools = m.tools.or(self.tools);
    }

    fn fill(&mut self, o: Info) {
        self.context = match (self.context, o.context) { (Some(a), Some(b)) => Some(a.min(b)), (a, b) => a.or(b) };
        self.output = self.output.or(o.output);
        self.vision = o.vision.or(self.vision);
        self.audio = o.audio.or(self.audio);
        self.video = o.video.or(self.video);
        self.tools = o.tools.or(self.tools);
        self.thinking = o.thinking.or(self.thinking);
        self.effort = o.effort.or(self.effort);
    }

    /// Notes what the server says the model can't take of these files. `false` if it didn't complain about them.
    pub fn refused(&mut self, files: &[Embed], e: &Error) -> bool {
        let mut any = false;
        for (what, kind) in [(&mut self.vision, "image"), (&mut self.audio, "audio"), (&mut self.video, "video")] {
            if what.is_none() && files.iter().any(|f| f.media == kind) && refuses_media(e, kind) { (*what, any) = (Some(false), true) }
        }
        any
    }

    /// Whether users may choose how much it thinks. Servers that say nothing about it just get asked.
    pub fn takes_effort(&self) -> bool { self.effort.or(self.thinking) != Some(false) }
}

/// What a model is needed for: chats, or turning texts into vectors.
#[derive(Clone, Copy, PartialEq)]
pub enum Use { Chat, Vectors }

/// OpenAI lists everything it has, also what can't chat.
fn fits(kind: &str, name: &str, to: Use) -> bool {
    if !["openai", codex::KIND].contains(&kind) { return true }
    if to == Use::Vectors { return name.contains("embedding") }
    !["embedding", "whisper", "tts", "dall-e", "image", "sora", "moderation", "realtime", "audio", "transcribe", "davinci", "babbage", "instruct"].iter().any(|w| name.contains(w))
}

async fn read(app: &App, s: &Server, root: bool, path: &str, each: &mut impl FnMut(Found)) -> Result<()> {
    let mut r = start(app, s, "GET", root, path, 0).await?.response().await?;
    r.check().await?;
    let (mut scan, mut b) = (Scan::default(), Vec::new());
    while r.read(&mut b).await? { scan.feed(&b, each); b.clear() }
    if scan.complete() { Ok(()) } else { err("server_protocol", "the answer is not complete JSON") }
}

/// Calls `each` with every model the server has right now.
pub async fn models(app: &App, s: &Server, to: Use, mut each: impl FnMut(String, Info)) -> Result<()> {
    let (path, list, id) = match s.kind.as_str() { "anthropic" | claude::KIND => ("/models?limit=1000", "/data", "/id"), "google" => ("/models?pageSize=1000", "/models", "/name"), _ => ("/models", "/data", "/id") };
    let (mut name, mut info, mut usable) = (None, Info::default(), s.kind != "google");
    let mut each = |f: Found| match f {
        Found::Value(p, v) => if let Some(p) = p.strip_prefix(list) {
            if p == id { name = v.as_str().map(|n| n.strip_prefix("models/").filter(|_| s.kind == "google").unwrap_or(n).to_owned()) }
            usable |= p == "/supportedGenerationMethods" && v == if to == Use::Chat { "generateContent" } else { "embedContent" };
            info.see(p, &v)
        },
        Found::End(p) if p == list => {
            let (n, mut i, ok) = (name.take(), std::mem::take(&mut info), std::mem::replace(&mut usable, s.kind != "google"));
            if let Some(n) = n.filter(|n| ok && !n.is_empty() && fits(&s.kind, n, to)) { let given = Info::of(&s.kind, &n); if given != Info::default() { i.fill(given) } each(n, i) }
        }
        _ => {}
    };
    timeout(Duration::from_secs(20), read(app, s, false, path, &mut each)).await.unwrap_or_else(|_| err("server_unreachable", "the server did not answer in time"))
}

/// Asks about things that are missing in the server's list. Failing is fine: then they stay unknown.
pub async fn complete(app: &App, s: &Server, name: &str, info: &mut Info) {
    let mut more = Info::default();
    let props = format!("/props?model={}&autoload=false", percent(name));
    let work = async {
        match s.kind.as_str() {
            "anthropic" | claude::KIND | codex::KIND | opencode::KIND | "google" | "openai" | "vllm" => {}
            "sglang" => { let _ = read(app, s, true, "/model_info", &mut |f| if let Found::Value(p, v) = f { more.see(p, &v) }).await; }
            _ => {
                let _ = read(app, s, true, &props, &mut |f| if let Found::Value(p, v) = f { more.see(p, &v) }).await;
                if s.kind == "proxy" && more == Info::default() {
                    // LiteLLM: one list with the details of all models.
                    let (mut this, mut one) = (false, Info::default());
                    let _ = read(app, s, true, "/model/info", &mut |f| match f {
                        Found::Value("/data/model_name", v) => this = v == name,
                        Found::Value(p, v) => if let Some(p) = p.strip_prefix("/data") { one.see(p, &v) },
                        Found::End("/data") => { let i = std::mem::take(&mut one); if std::mem::take(&mut this) { more.fill(i) } }
                        _ => {}
                    }).await;
                }
            }
        }
    };
    let _ = timeout(Duration::from_secs(5), work).await;
    info.fill(more);
}

/// Details of recently used models, so not every message has to ask for them again.
pub type Cache = Mutex<Vec<(i64, String, Info, Instant)>>;
const KEEP: Duration = Duration::from_secs(60);

/// Remembers what a server refused for a model, so the next message doesn't try it again.
pub fn learn(app: &App, server: i64, model: &str, what: impl Fn(&mut Info)) { for e in app.infos.lock().unwrap().iter_mut().filter(|e| e.0 == server && e.1 == model) { what(&mut e.2) } }

pub fn forget(app: &App, server: i64) { app.infos.lock().unwrap().retain(|e| e.0 != server) }

/// Model names are only labels: a server with one model always uses that one,
/// and a vanished name falls back to the server's default.
struct Pick<'a> { chosen: Option<&'a str>, default: Option<&'a str>, count: usize, first: Option<(String, Info)>, has_chosen: Option<(String, Info)>, has_default: Option<(String, Info)> }

impl<'a> Pick<'a> {
    fn new(chosen: Option<&'a str>, default: Option<&'a str>) -> Self { Pick { chosen, default, count: 0, first: None, has_chosen: None, has_default: None } }
    fn see(&mut self, name: String, info: Info) {
        self.count += 1;
        if self.default == Some(&name) { self.has_default = Some((name.clone(), info.clone())) }
        if self.chosen == Some(&name) { self.has_chosen = Some((name.clone(), info.clone())) }
        if self.count == 1 { self.first = Some((name, info)) }
    }
    /// `None`: the user has to pick.
    fn result(self) -> Option<(String, Info)> { if self.count == 1 { self.first } else { self.has_chosen.or(self.has_default) } }
}

/// The best match for the chosen name in what the server has right now.
pub async fn choose(app: &App, s: &Server, to: Use, chosen: Option<&str>) -> Result<Option<(String, Info)>> {
    let mut pick = Pick::new(chosen, s.default_model.as_deref().filter(|_| to == Use::Chat));
    match (models(app, s, to, |n, i| pick.see(n, i)).await, chosen) {
        (Ok(()), _) => Ok(pick.result()),
        // Some services have no list; then the chosen name is all we have.
        (Err(e), Some(m)) if matches!(e.code, "server_status" | "server_protocol") => Ok(Some((m.to_owned(), Info::of(&s.kind, m)))),
        (Err(e), _) => Err(e),
    }
}

/// The model to use right now, with everything known about it. `None`: the user has to pick.
pub async fn find(app: &App, s: &Server, chosen: Option<&str>) -> Result<Option<(String, Info)>> {
    let Some((name, mut info)) = choose(app, s, Use::Chat, chosen).await? else { return Ok(None) };
    let known = { let mut c = app.infos.lock().unwrap(); c.retain(|e| e.3.elapsed() < KEEP); c.iter().find(|e| e.0 == s.id && e.1 == name).map(|e| e.2.clone()) };
    match known {
        Some(i) => info = i,
        None => {
            complete(app, s, &name, &mut info).await;
            let mut c = app.infos.lock().unwrap();
            if c.len() >= 16 { c.remove(0); }
            c.push((s.id, name.clone(), info.clone(), Instant::now()));
        }
    }
    if let Ok(all) = app.store.model_settings(s.id).await { if let Some(m) = all.iter().find(|m| m.model == name) { info.apply(m) } }
    if programs::is(&s.kind) { info.tools = Some(false) }
    Ok(Some((name, info)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_names_are_only_labels() {
        let pick = |l: &[&str], chosen, default| { let mut p = Pick::new(chosen, default); for n in l { p.see(n.to_string(), Info::default()) } p.result().map(|r| r.0) };
        assert_eq!(pick(&["new"], Some("old"), None).as_deref(), Some("new"));
        assert_eq!(pick(&["a", "b"], Some("b"), Some("a")).as_deref(), Some("b"));
        assert_eq!(pick(&["a", "b"], Some("gone"), Some("a")).as_deref(), Some("a"));
        assert_eq!(pick(&["a", "b"], Some("gone"), None), None);
        assert_eq!(pick(&[], Some("gone"), None), None);
    }
    fn info(s: &str) -> Info {
        let (mut i, mut scan) = (Info::default(), Scan::default());
        scan.feed(s.as_bytes(), &mut |f| if let Found::Value(p, v) = f { i.see(p, &v) });
        assert!(scan.complete());
        i
    }
    #[test]
    fn refusals_are_learned() {
        let file = |media| Embed { id: 1, text: false, size: 1, len: 4, media };
        let says = |detail: &str, files: &[Embed]| { let mut i = Info::default(); let e = Error { code: "server_status", detail: detail.into() }; (i.refused(files, &e), i.vision, i.audio, i.video) };
        assert_eq!(says("400: At most 0 audio(s) may be provided in one prompt.", &[file("audio"), file("image")]), (true, None, Some(false), None));
        assert_eq!(says("500: audio input is not supported", &[file("video")]), (false, None, None, None));
        assert_eq!(says("400: m is not a multimodal model", &[file("audio"), file("video"), file("")]), (true, None, Some(false), Some(false)));
        assert_eq!(says("400: At most 1 image(s) may be provided", &[file("image")]), (false, None, None, None));
        assert_eq!(says("400: maximum context length is 4096 tokens", &[file("image")]), (false, None, None, None));
    }
    #[test]
    fn every_server_says_it_differently() {
        let i = info(r#"{"id":"m","max_model_len":32768,"context_length":131072,"meta":{"n_ctx":32768},"architecture":{"input_modalities":["image","text"]}}"#);
        assert_eq!((i.context, i.vision, i.tools), (Some(32768), Some(true), None));
        let i = info(r#"{"architecture":{"input_modalities":["text"]}}"#);
        assert_eq!((i.vision, i.audio, i.video), (Some(false), Some(false), Some(false)));
        let i = info(r#"{"architecture":{"input_modalities":["text","video","audio"]}}"#);
        assert_eq!((i.vision, i.audio, i.video), (Some(false), Some(true), Some(true)));
        let i = info(r#"{"modalities":{"vision":true,"video":false,"audio":true}}"#);
        assert_eq!((i.vision, i.audio, i.video), (Some(true), Some(true), Some(false)));
        assert_eq!((Info::of("google", "gemini-x").video, Info::of("google", "gemma-x").video, Info::of("vllm", "gemini-x").video), (Some(true), None, None));
        let i = info(r#"{"default_generation_settings":{"n_ctx":8192,"params":{"n_ctx":1}},"modalities":{"vision":false},"chat_template_caps":{"supports_tools":true}}"#);
        assert_eq!((i.context, i.vision, i.tools), (Some(8192), Some(false), Some(true)));
        let i = info(r#"{"has_image_understanding":true,"tool_call_parser":null,"reasoning_parser":"qwen3"}"#);
        assert_eq!((i.vision, i.tools, i.thinking), (Some(true), Some(false), Some(true)));
        let i = info(r#"{"capabilities":{"image_input":{"supported":true},"thinking":{"supported":true,"types":{"adaptive":{"supported":true}}},"effort":{"low":{"supported":false},"supported":true}},"max_input_tokens":200000,"max_tokens":64000}"#);
        assert_eq!(i, Info { context: Some(200000), output: Some(64000), vision: Some(true), tools: None, thinking: Some(true), adaptive: true, effort: Some(true), ..Info::default() });
        let i = info(r#"{"chat_template_caps":{"reasoning_effort_levels":["low","high"],"reasoning_effort_rejected":[]}}"#);
        assert_eq!((i.effort, i.thinking), (Some(true), Some(true)));
        assert!(Info::default().takes_effort() && !info(r#"{"thinking":false}"#).takes_effort());
        assert_eq!(info(r#"{"max_input_tokens":0,"max_model_len":null}"#).context, None);
    }
}
