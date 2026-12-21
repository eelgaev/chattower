//! Turns a stored chat into the JSON each API wants, piece by piece, and their
//! event streams into our own events.

use super::{err, Error, Info, Result};
use crate::{programs::{self, claude, codex, opencode}, files::base64_len, store::{Part, Tool, DRAFT}, tools::images::number};
use serde::Deserialize;
use serde_json::Value;
use std::borrow::Cow;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Api { OpenAi, Anthropic, Google, /// What Codex remembers of a chat: the items of OpenAI's newer API.
    Items, /// What opencode remembers of a chat.
    Memory }

impl Api { fn of(kind: &str) -> Api { match kind { "anthropic" | claude::KIND => Api::Anthropic, "google" => Api::Google, codex::KIND => Api::Items, opencode::KIND => Api::Memory, _ => Api::OpenAi } } }

/// Text for the inside of a JSON string.
pub fn escape(s: &str) -> String {
    let mut q = serde_json::to_string(s).unwrap_or_default();
    q.pop();
    if !q.is_empty() { q.remove(0); }
    q
}

pub const SELF_HOSTED: &[&str] = &["legion", "llamacpp", "vllm", "sglang"];

/// Everything of a request except its tools and messages. The tools go between `head`
/// and `middle`, the messages between `middle` and `tail`.
pub struct Request { api: Api, pub path: String, pub head: String, pub middle: String, pub tail: &'static str, tools: bool }

impl Request {
    pub fn new(kind: &str, model: &str, info: &Info, user: i64, system: &str, tools: bool, effort: &str) -> Request {
        let api = Api::of(kind);
        let (m, sys) = (escape(model), escape(system));
        let effort = if info.takes_effort() { effort } else { "" };
        if programs::is(kind) { return Request { api, path: String::new(), head: serde_json::json!({ "model": model, "effort": effort, "system": system, "output": info.output }).to_string() + "\n", middle: String::new(), tail: "", tools: false } }
        match api {
            Api::OpenAi | Api::Items | Api::Memory => {
                let mut head = format!("{{\"model\":\"{m}\",\"stream\":true,");
                // Servers we know nothing about may refuse fields they don't know.
                match kind {
                    "other" => {}
                    // These can count while they write, which shows how fast they are.
                    "vllm" | "sglang" => head += "\"stream_options\":{\"include_usage\":true,\"continuous_usage_stats\":true},",
                    "llamacpp" => head += "\"stream_options\":{\"include_usage\":true},\"timings_per_token\":true,",
                    _ => head += "\"stream_options\":{\"include_usage\":true},",
                }
                if kind == "legion" { head += &format!("\"user\":\"u{user}\",") }
                match effort {
                    "" => {}
                    // Programs that run open models leave this to the model's template, and templates use one of two names.
                    "off" if SELF_HOSTED.contains(&kind) => head += "\"chat_template_kwargs\":{\"enable_thinking\":false,\"thinking\":false},",
                    _ => head += &format!("\"reasoning_effort\":\"{}\",", match effort { "off" => "none", "max" if SELF_HOSTED.contains(&kind) => "high", "max" => "xhigh", e => e }),
                }
                let mut middle = String::from("\"messages\":[");
                if !system.is_empty() { middle += &format!("{{\"role\":\"system\",\"content\":\"{sys}\"}},") }
                Request { api, path: "/chat/completions".into(), head, middle, tail: "]}", tools }
            }
            Api::Anthropic => {
                let mut head = format!("{{\"model\":\"{m}\",\"stream\":true,\"max_tokens\":{},", info.output.unwrap_or(4096).min(32000));
                if effort == "off" { head += "\"thinking\":{\"type\":\"disabled\"}," } else if info.adaptive { head += "\"thinking\":{\"type\":\"adaptive\",\"display\":\"summarized\"}," }
                if !["", "off"].contains(&effort) { head += &format!("\"output_config\":{{\"effort\":\"{effort}\"}},") }
                if !system.is_empty() { head += &format!("\"system\":\"{sys}\",") }
                Request { api, path: "/messages".into(), head, middle: "\"messages\":[".into(), tail: "]}", tools }
            }
            Api::Google => {
                let mut head = String::from("{");
                let level = if effort.is_empty() { String::new() } else { format!(",\"thinkingLevel\":\"{}\"", match effort { "off" => "minimal", "max" => "high", e => e }) };
                if info.thinking == Some(true) || !effort.is_empty() { head += &format!("\"generationConfig\":{{\"thinkingConfig\":{{\"includeThoughts\":true{level}}}}},") }
                if !system.is_empty() { head += &format!("\"systemInstruction\":{{\"parts\":[{{\"text\":\"{sys}\"}}]}},") }
                Request { api, path: format!("/models/{}:streamGenerateContent?alt=sse", super::percent(model)), head, middle: "\"contents\":[".into(), tail: "]}", tools }
            }
        }
    }

    /// What goes around the list of tools. The list must not be empty.
    pub fn around_tools(&self) -> (&'static str, &'static str) { if self.api == Api::Google { ("\"tools\":[{\"functionDeclarations\":[", "]}],") } else { ("\"tools\":[", "],") } }

    /// One entry for the list of tools.
    pub fn tool(&self, t: &Tool) -> String {
        let (name, text) = (escape(&t.alias), escape(&t.description));
        match self.api {
            Api::OpenAi | Api::Items | Api::Memory => format!("{{\"type\":\"function\",\"function\":{{\"name\":\"{name}\",\"description\":\"{text}\",\"parameters\":{}}}}}", t.input),
            Api::Anthropic => format!("{{\"name\":\"{name}\",\"description\":\"{text}\",\"input_schema\":{}}}", t.input),
            Api::Google => format!("{{\"name\":\"{name}\",\"description\":\"{text}\",\"parametersJsonSchema\":{}}}", t.input),
        }
    }

    /// Thinking goes back to the model only for messages after `since`: the reply being
    /// written. With `numbered`, it gets to know the numbers of pictures. Older thinking may be left out, and has to be when a chat gets shortened.
    pub fn encoder(&self, kind: &str, info: &Info, since: i64, numbered: bool) -> Encoder {
        Encoder { api: self.api, numbered, images: info.vision != Some(false), audio: info.audio != Some(false), video: info.video != Some(false), llamacpp: kind == "llamacpp", commands: kind == claude::KIND, pdf: matches!(kind, "openai" | "anthropic" | "google" | claude::KIND), since, message: None, turn: Turn::None, started: false, items: false, list: false, rank: 0, close: "", raw: false, twice: false, skip: false, calls: self.tools, unread: false, gone: false, ids: 0, waiting: Vec::new() }
    }
}

/// A file the caller has to write next: its text inside of JSON, or all of it as base64.
#[derive(Debug, PartialEq)]
pub struct Embed { pub id: u64, pub text: bool, pub size: u64, /// Bytes it takes in the request.
    pub len: u64, /// `image`, `audio` or `video`, which not every model can read.
    pub media: &'static str }

#[derive(Clone, Copy, PartialEq, Debug)]
enum Turn { None, User, Assistant, Results }

/// Encodes message parts one after another, remembering only what is open.
/// One stored reply can become many messages: text and calls, results, more text.
pub struct Encoder {
    api: Api,
    /// The model has tools that take the numbers of pictures.
    numbered: bool,
    images: bool,
    audio: bool,
    video: bool,
    /// It has its own word for videos.
    llamacpp: bool,
    /// It takes "/help" for a command and not for a question.
    commands: bool,
    pdf: bool,
    since: i64,
    message: Option<i64>,
    turn: Turn,
    started: bool,
    /// The open message already has an item in its list.
    items: bool,
    /// OpenAI: this user message is a list, because it has files.
    list: bool,
    /// OpenAI: how far the open message is. 1 thinking, 2 text, 3 calls; each comes once, in this order.
    rank: u8,
    /// Ends the open block.
    close: &'static str,
    /// The open block is JSON itself, not text inside of JSON.
    raw: bool,
    /// The open block is text inside of JSON inside of text.
    twice: bool,
    skip: bool,
    /// Without tools in the request, earlier calls are left out: many servers and models
    /// can't read them then. What the model made of the results is still in its text.
    calls: bool,
    /// The newest question has a file that the model can't read.
    pub unread: bool,
    /// The newest question has a file that the browser doesn't have any more.
    pub gone: bool,
    ids: usize,
    /// Tool calls that have no result so far: stored id, name, and the id we sent.
    waiting: Vec<(String, String, String)>,
}

/// Ids we made up, because the server didn't give any.
pub const OWN_ID: &str = "ct_";

impl Encoder {
    pub fn part(&mut self, p: &Part, out: &mut String) -> Option<Embed> {
        if self.message != Some(p.message_id) { self.finish(out); self.message = Some(p.message_id) }
        let Some(meta) = &p.meta else {
            self.body(&p.body, out);
            return None;
        };
        let meta: Value = serde_json::from_str(meta).unwrap_or_default();
        let get = |k: &str| meta[k].as_str().unwrap_or("");
        let current = p.message_id > self.since;
        let was_skipped = std::mem::take(&mut self.skip);
        match p.kind.as_str() {
            "text" if p.role == "user" => { if self.turn != Turn::User { self.start(Turn::User, false, out) } self.text(out); if self.commands && p.body.starts_with('/') { out.push(' ') } }
            // Mixed mode: the model goes on with its own words, not with what another one made of them.
            "text" if meta["by"].is_string() => self.skip = true,
            // Left-out calls must not leave two replies in a row: many models refuse that.
            "text" | DRAFT if !self.calls && self.api == Api::OpenAi && self.turn == Turn::Assistant && self.rank == 2 => *out += "\\n\\n",
            "text" | DRAFT => if !self.assistant(2, out) { self.skip = true } else { self.text(out) },
            "file" => return self.file(&meta, p.message_id >= self.since, out),
            "think" if current && matches!(self.api, Api::OpenAi | Api::Anthropic) => {
                if !self.assistant(1, out) { self.skip = true }
                else if self.api == Api::OpenAi { *out += ",\"reasoning_content\":\""; self.close = "\"" }
                else { self.item("{\"type\":\"thinking\",\"thinking\":\"", "\"}", out) }
            }
            // Proof of earlier thinking. Anthropic and Google want it back unchanged, right where it was.
            "sign" if current && self.api == Api::Anthropic && meta["redacted"] == true => { self.assistant(1, out); self.item("{\"type\":\"redacted_thinking\",\"data\":\"", "\"}", out) }
            "sign" if current && self.api == Api::Anthropic && !was_skipped => *out += "\",\"signature\":\"",
            "sign" if current && self.api == Api::Google && !was_skipped && self.turn == Turn::Assistant && !self.close.is_empty() => {
                *out += if self.raw { "},\"thoughtSignature\":\"" } else { "\",\"thoughtSignature\":\"" };
                (self.raw, self.close) = (false, "\"}");
            }
            "call" if self.calls => {
                self.assistant(3, out);
                let (id, name) = (self.id(get("id")), get("name"));
                self.waiting.push((get("id").into(), name.into(), id.clone()));
                let (i, n) = (escape(&id), escape(name));
                match self.api {
                    Api::OpenAi | Api::Items | Api::Memory => self.item(&format!("{{\"id\":\"{i}\",\"type\":\"function\",\"function\":{{\"name\":\"{n}\",\"arguments\":\""), "\"}}", out),
                    Api::Anthropic => self.item(&format!("{{\"type\":\"tool_use\",\"id\":\"{i}\",\"name\":\"{n}\",\"input\":"), "}", out),
                    Api::Google => self.item(&format!("{{\"functionCall\":{{{}\"name\":\"{n}\",\"args\":", google_id(&id)), "}}", out),
                }
                self.raw = self.api != Api::OpenAi;
                // The model wrote arguments that aren't JSON. It gets to see them, but as valid JSON.
                if meta["bad"] == true {
                    (self.raw, self.twice) = (false, !self.raw);
                    *out += if self.twice { "{\\\"invalid\\\":\\\"" } else { "{\"invalid\":\"" };
                    self.close = match self.api { Api::OpenAi | Api::Items | Api::Memory => "\\\"}\"}}", Api::Anthropic => "\"}}", Api::Google => "\"}}}" };
                }
            }
            // Every API refuses a result nobody asked for.
            "result" => match self.waiting.iter().position(|w| w.0 == get("id")) {
                Some(i) => {
                    let (_, name, id) = self.waiting.remove(i);
                    self.result(&id, &name, meta["error"] == true, out);
                    // Read in a folder on the user's computer. Only the browser has the text.
                    let held = &meta["held"];
                    if held["gone"] == true { self.body("[This result is not here any more. Call the tool again if you need it.]", out); return None }
                    if let (Some(id), Some(size), Some(len)) = (held["id"].as_u64(), held["size"].as_u64(), held["json"].as_u64()) { return Some(Embed { id, text: true, size, len, media: "" }) }
                }
                None => self.skip = true,
            },
            _ => self.skip = true,
        }
        self.body(&p.body, out);
        None
    }

    fn body(&self, b: &str, out: &mut String) {
        if self.skip { return }
        if self.raw { *out += b } else if self.twice { *out += &escape(&escape(b)) } else { *out += &escape(b) }
    }

    /// Ends the last message.
    pub fn finish(&mut self, out: &mut String) { if self.turn != Turn::None { self.start(Turn::None, false, out) } }

    fn block(&mut self, out: &mut String) { *out += std::mem::take(&mut self.close); (self.raw, self.twice) = (false, false) }

    /// Servers choose ids as they like, and some use the same ones again and again. Only Anthropic's
    /// own ids are sure to be accepted by Anthropic, and OpenAI takes no more than 40 characters.
    fn id(&mut self, id: &str) -> String {
        let fine = match self.api { Api::Anthropic => id.starts_with("toolu_"), _ => (1..=40).contains(&id.len()) };
        self.ids += 1;
        if fine { id.into() } else { format!("{OWN_ID}x{}", self.ids) }
    }

    fn item(&mut self, open: &str, close: &'static str, out: &mut String) {
        self.block(out);
        // Each of these is a message of its own.
        if self.api == Api::Memory && self.turn == Turn::User { self.separate(out); self.remember("user", out); *out += open; self.close = close; return }
        if std::mem::replace(&mut self.items, true) { out.push(',') }
        *out += open;
        self.close = close;
    }

    fn start(&mut self, to: Turn, list: bool, out: &mut String) {
        if to != Turn::Results {
            // The app stopped before these tools were done.
            for (_, name, id) in std::mem::take(&mut self.waiting) { self.result(&id, &name, true, out); *out += "This call was interrupted." }
        }
        self.block(out);
        *out += match (self.api, self.turn) {
            (_, Turn::None) | (Api::OpenAi, Turn::Results) | (Api::Memory, Turn::User) => "",
            (Api::Memory, _) => "],\"finish\":\"stop\"}",
            (Api::OpenAi, Turn::User) => if self.list { "]}" } else { "}" },
            (Api::OpenAi, _) => match self.rank { 3 => "]}", 2 => "}", _ => ",\"content\":\"\"}" },
            _ => "]}",
        };
        (self.turn, self.items, self.list, self.rank) = (to, false, list, 0);
        if to == Turn::None || (self.api == Api::OpenAi && to == Turn::Results) || (self.api == Api::Memory && to == Turn::User) { return }
        self.separate(out);
        if self.api == Api::Memory { self.remember("assistant", out) }
        *out += match (self.api, to) {
            (Api::OpenAi, Turn::User) if list => "{\"role\":\"user\",\"content\":[",
            (Api::OpenAi, Turn::User) => "{\"role\":\"user\"",
            (Api::OpenAi, _) => "{\"role\":\"assistant\"",
            (Api::Anthropic, Turn::Assistant) => "{\"role\":\"assistant\",\"content\":[",
            (Api::Anthropic, _) => "{\"role\":\"user\",\"content\":[",
            (Api::Google, Turn::Assistant) => "{\"role\":\"model\",\"parts\":[",
            (Api::Google, _) => "{\"role\":\"user\",\"parts\":[",
            (Api::Items, Turn::Assistant) => "{\"type\":\"message\",\"role\":\"assistant\",\"content\":[",
            (Api::Items, _) => "{\"type\":\"message\",\"role\":\"user\",\"content\":[",
            // The model may have had another name then, or come from somewhere else. That doesn't matter here.
            (Api::Memory, _) => ",\"agent\":\"chat\",\"model\":{\"id\":\"m\",\"providerID\":\"own\"},\"content\":[",
        };
    }
    /// The beginning of a message for opencode. It sorts them by their ids.
    fn remember(&mut self, kind: &str, out: &mut String) {
        self.ids += 1;
        let (n, end) = (self.ids, if kind == "user" { String::new() } else { format!(",\"completed\":{}", self.ids) });
        *out += &format!("{{\"id\":\"msg_{n:08}\",\"type\":\"{kind}\",\"time\":{{\"created\":{n}{end}}}");
    }
    fn separate(&mut self, out: &mut String) { if std::mem::replace(&mut self.started, true) { out.push(',') } }

    /// Gets an assistant message ready for thinking (1), text (2) or a call (3).
    /// `false` if OpenAI's format has no place for it here.
    fn assistant(&mut self, rank: u8, out: &mut String) -> bool {
        if self.turn != Turn::Assistant { self.start(Turn::Assistant, false, out) }
        if self.api != Api::OpenAi { return true }
        if rank < self.rank || (rank == self.rank && rank != 3) {
            if !self.waiting.is_empty() { return false }
            self.start(Turn::Assistant, false, out);
        }
        self.block(out);
        if rank == 3 && self.rank < 3 { *out += if self.rank < 2 { ",\"content\":\"\",\"tool_calls\":[" } else { ",\"tool_calls\":[" } }
        self.rank = rank;
        true
    }

    fn text(&mut self, out: &mut String) {
        match self.api {
            Api::OpenAi if !self.list => { self.block(out); *out += ",\"content\":\""; self.close = "\"" }
            Api::Google => self.item("{\"text\":\"", "\"}", out),
            Api::Items if self.turn == Turn::User => self.item("{\"type\":\"input_text\",\"text\":\"", "\"}", out),
            Api::Items => self.item("{\"type\":\"output_text\",\"text\":\"", "\"}", out),
            Api::Memory if self.turn == Turn::User => self.item(",\"text\":\"", "\"}", out),
            _ => self.item("{\"type\":\"text\",\"text\":\"", "\"}", out),
        }
    }

    fn result(&mut self, id: &str, name: &str, failed: bool, out: &mut String) {
        if self.turn != Turn::Results { self.start(Turn::Results, false, out) }
        let (i, n) = (escape(id), escape(name));
        match self.api {
            Api::OpenAi | Api::Items | Api::Memory => { self.block(out); self.separate(out); *out += &format!("{{\"role\":\"tool\",\"tool_call_id\":\"{i}\",\"content\":\""); self.close = "\"}" }
            Api::Anthropic => self.item(&format!("{{\"type\":\"tool_result\",\"tool_use_id\":\"{i}\",{}\"content\":\"", if failed { "\"is_error\":true," } else { "" }), "\"}", out),
            Api::Google => self.item(&format!("{{\"functionResponse\":{{{}\"name\":\"{n}\",\"response\":{{\"{}\":\"", google_id(id), if failed { "error" } else { "result" }), "\"}}}", out),
        }
    }

    fn file(&mut self, meta: &Value, newest: bool, out: &mut String) -> Option<Embed> {
        let get = |k: &str| escape(meta[k].as_str().unwrap_or(""));
        let (id, size, name, mime) = (meta["id"].as_u64().unwrap_or(0), meta["size"].as_u64().unwrap_or(0), get("name"), get("mime"));
        if self.turn != Turn::User || (self.api == Api::OpenAi && !self.list) { self.start(Turn::User, true, out) }
        if meta["gone"] == true {
            self.gone |= newest;
            self.text(out);
            *out += &format!("[The file {name} was attached here, but it isn't available any more. If you need it, ask the user to attach it again.]");
            return None;
        }
        let pdf = mime == "application/pdf" && self.pdf;
        let number = if self.numbered && mime.starts_with("image/") { format!("Picture number {}", number(id)) } else { String::new() };
        let media = match mime.split('/').next() { Some("image") if self.images => "image", Some("audio") if self.audio => "audio", Some("video") if self.video => "video", _ => "" };
        if pdf || !media.is_empty() {
            let open = match (self.api, media) {
                (Api::OpenAi, "image") => format!("{{\"type\":\"image_url\",\"image_url\":{{\"url\":\"data:{mime};base64,"),
                (Api::OpenAi, "audio") => format!("{{\"type\":\"input_audio\",\"input_audio\":{{\"format\":\"{}\",\"data\":\"", if mime == "audio/wav" { "wav" } else { "mp3" }),
                (Api::OpenAi, "video") if self.llamacpp => "{\"type\":\"input_video\",\"input_video\":{\"data\":\"".into(),
                (Api::OpenAi, "video") => format!("{{\"type\":\"video_url\",\"video_url\":{{\"url\":\"data:{mime};base64,"),
                (Api::OpenAi, _) => format!("{{\"type\":\"file\",\"file\":{{\"filename\":\"{name}\",\"file_data\":\"data:{mime};base64,"),
                (Api::Anthropic, _) => format!("{{\"type\":\"{}\",\"source\":{{\"type\":\"base64\",\"media_type\":\"{mime}\",\"data\":\"", if pdf { "document" } else { "image" }),
                (Api::Items, _) => format!("{{\"type\":\"input_image\",\"image_url\":\"data:{mime};base64,"),
                (Api::Memory, _) => format!(",\"text\":\"\",\"files\":[{{\"mime\":\"{mime}\",\"source\":{{\"type\":\"inline\"}},\"name\":\"{name}\",\"data\":\""),
                (Api::Google, _) => format!("{{\"inlineData\":{{\"mimeType\":\"{}\",\"data\":\"", if mime == "video/quicktime" { "video/mov" } else { &mime }),
            };
            if !number.is_empty() { self.text(out); *out += &number; out.push(':') }
            self.item(&open, match self.api { Api::Items => "\"}", Api::Memory => "\"}]}", _ => "\"}}" }, out);
            return Some(Embed { id, text: false, size, len: base64_len(size), media });
        }
        self.text(out);
        if let (Some(size), Some(len)) = (meta["text"]["size"].as_u64(), meta["text"]["json"].as_u64()) { *out += &format!("File {name}:\\n\\n"); return Some(Embed { id, text: true, size, len, media: "" }) }
        self.unread |= newest;
        *out += &format!("[The file {name} is attached, but this model can't read it.]");
        if !number.is_empty() { *out += &format!(" [{number}]") }
        None
    }
}

fn google_id(id: &str) -> String { if id.starts_with(OWN_ID) { String::new() } else { format!("\"id\":\"{}\",", escape(id)) } }

/// Why a reply ended early.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Why { Length, Refused }

#[derive(Debug, PartialEq)]
pub enum Event {
    Text(String),
    Think(String),
    Sign(String),
    /// A complete block of hidden thinking.
    Redacted(String),
    Call { id: String, name: String },
    Args(String),
    /// Totals for this request so far, as the server counts them.
    Tokens { input: Option<i64>, output: Option<i64> },
    Stop(Why),
    Done,
}

/// Longest line of an event stream. Only proofs of thinking get anywhere near it.
pub const MAX_LINE: usize = 48 * 1024;

/// Reads the event stream of a reply.
pub struct Events { pub buf: Vec<u8>, api: Api, call: Option<(String, i64)>, calls: usize, /// The model has begun, even if there is nothing to show yet.
    pub begun: bool }

#[derive(Deserialize)]
struct Chunk<'a> {
    #[serde(borrow, default)] choices: Vec<Choice<'a>>,
    usage: Option<Usage>,
    /// llama.cpp: how many tokens it has written so far.
    timings: Option<Timings>,
    error: Option<Value>,
}
#[derive(Deserialize)]
struct Timings { predicted_n: Option<i64> }
#[derive(Deserialize)]
struct Choice<'a> { #[serde(borrow)] delta: Option<Delta<'a>>, finish_reason: Option<String> }
#[derive(Deserialize)]
struct Delta<'a> {
    #[serde(borrow)] content: Option<Cow<'a, str>>,
    #[serde(borrow)] reasoning_content: Option<Cow<'a, str>>,
    #[serde(borrow)] reasoning: Option<Cow<'a, str>>,
    #[serde(borrow)] tool_calls: Option<Vec<ToolCall<'a>>>,
}
#[derive(Deserialize)]
struct ToolCall<'a> { index: Option<i64>, id: Option<String>, #[serde(borrow)] function: Option<Function<'a>> }
#[derive(Deserialize)]
struct Function<'a> { name: Option<String>, #[serde(borrow)] arguments: Option<Cow<'a, str>> }
#[derive(Deserialize)]
struct Usage { prompt_tokens: Option<i64>, completion_tokens: Option<i64>, input_tokens: Option<i64>, output_tokens: Option<i64>, cache_creation_input_tokens: Option<i64>, cache_read_input_tokens: Option<i64> }
impl Usage {
    fn event(self) -> Event {
        let cached = self.cache_creation_input_tokens.unwrap_or(0) + self.cache_read_input_tokens.unwrap_or(0);
        Event::Tokens { input: self.prompt_tokens.or(self.input_tokens.map(|n| n + cached)), output: self.completion_tokens.or(self.output_tokens) }
    }
}

#[derive(Deserialize)]
struct Named<'a> {
    #[serde(borrow, rename = "type")] kind: Cow<'a, str>,
    #[serde(borrow)] delta: Option<Piece<'a>>,
    #[serde(borrow)] content_block: Option<Block<'a>>,
    message: Option<Message>,
    usage: Option<Usage>,
    error: Option<Value>,
}
#[derive(Deserialize)]
struct Piece<'a> {
    #[serde(borrow)] text: Option<Cow<'a, str>>,
    #[serde(borrow)] thinking: Option<Cow<'a, str>>,
    #[serde(borrow)] signature: Option<Cow<'a, str>>,
    #[serde(borrow)] partial_json: Option<Cow<'a, str>>,
    stop_reason: Option<String>,
}
#[derive(Deserialize)]
struct Block<'a> { #[serde(rename = "type")] kind: String, id: Option<String>, name: Option<String>, #[serde(borrow)] data: Option<Cow<'a, str>> }
#[derive(Deserialize)]
struct Message { usage: Option<Usage> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answer<'a> { #[serde(borrow, default)] candidates: Vec<Candidate<'a>>, usage_metadata: Option<Counts>, prompt_feedback: Option<Value>, error: Option<Value> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Candidate<'a> { #[serde(borrow)] content: Option<Content<'a>>, finish_reason: Option<String> }
#[derive(Deserialize)]
struct Content<'a> { #[serde(borrow, default)] parts: Vec<GPart<'a>> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GPart<'a> { #[serde(borrow)] text: Option<Cow<'a, str>>, #[serde(default)] thought: bool, function_call: Option<GCall>, #[serde(borrow)] thought_signature: Option<Cow<'a, str>> }
#[derive(Deserialize)]
struct GCall { name: String, args: Option<Value>, id: Option<String> }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Counts { prompt_token_count: Option<i64>, candidates_token_count: Option<i64>, thoughts_token_count: Option<i64> }

fn reported<T>(e: Value) -> Result<T> {
    let code = if e["type"] == "overloaded_error" || e["code"] == 429 || e["code"] == 503 { "server_busy" } else { "server_status" };
    err(code, e["message"].as_str().map_or_else(|| e.to_string(), str::to_owned))
}

impl Events {
    pub fn new(kind: &str) -> Events { Events { buf: Vec::new(), api: Api::of(kind), call: None, calls: 0, begun: false } }

    /// Takes all complete lines out of `buf`.
    pub fn take(&mut self, out: &mut Vec<Event>) -> Result<()> {
        let buf = std::mem::take(&mut self.buf);
        let (mut used, mut done) = (0, Ok(()));
        while let Some(n) = buf[used..].iter().position(|b| *b == b'\n') {
            let line = buf[used..used + n].trim_ascii();
            used += n + 1;
            let Some(data) = line.strip_prefix(b"data:").map(|l| l.trim_ascii()).filter(|d| !d.is_empty()) else { continue };
            if data == b"[DONE]" { out.push(Event::Done); continue }
            self.begun = true;
            let bad = |e: serde_json::Error| Error { code: "server_protocol", detail: format!("the reply is not valid: {e}") };
            done = match self.api {
                Api::OpenAi | Api::Items | Api::Memory => serde_json::from_slice(data).map_err(bad).and_then(|c| self.openai(c, out)),
                Api::Anthropic => serde_json::from_slice(data).map_err(bad).and_then(|c| self.anthropic(c, out)),
                Api::Google => serde_json::from_slice(data).map_err(bad).and_then(|c| self.google(c, out)),
            };
            if done.is_err() { break }
        }
        self.buf = buf;
        self.buf.drain(..used);
        if self.buf.len() > MAX_LINE { return err("server_too_large", "one piece of the reply is too long") }
        done
    }

    fn own_id(&mut self) -> String { self.calls += 1; format!("{OWN_ID}{}", self.calls) }

    fn openai(&mut self, c: Chunk, out: &mut Vec<Event>) -> Result<()> {
        if let Some(e) = c.error { return reported(e) }
        if let Some(Choice { delta, finish_reason }) = c.choices.into_iter().next() {
            if let Some(d) = delta {
                if let Some(t) = d.reasoning_content.or(d.reasoning).filter(|t| !t.is_empty()) { out.push(Event::Think(t.into())) }
                if let Some(t) = d.content.filter(|t| !t.is_empty()) { out.push(Event::Text(t.into())) }
                for t in d.tool_calls.unwrap_or_default() {
                    let (id, index) = (t.id.unwrap_or_default(), t.index.unwrap_or(0));
                    let f = t.function.unwrap_or(Function { name: None, arguments: None });
                    // Servers differ: some repeat the id in every piece, some always say index 0.
                    let new = self.call.as_ref().is_none_or(|(i, n)| *n != index || (!id.is_empty() && *i != id));
                    if new {
                        self.call = Some((id.clone(), index));
                        let id = if id.is_empty() { self.own_id() } else { id };
                        out.push(Event::Call { id, name: f.name.unwrap_or_default() });
                    }
                    if let Some(a) = f.arguments.filter(|a| !a.is_empty()) { out.push(Event::Args(a.into())) }
                }
            }
            match finish_reason.as_deref() { Some("length") => out.push(Event::Stop(Why::Length)), Some("content_filter") => out.push(Event::Stop(Why::Refused)), _ => {} }
        }
        if let Some(n) = c.timings.and_then(|t| t.predicted_n) { out.push(Event::Tokens { input: None, output: Some(n) }) }
        if let Some(u) = c.usage { out.push(u.event()) }
        Ok(())
    }

    fn anthropic(&mut self, c: Named, out: &mut Vec<Event>) -> Result<()> {
        if c.kind == "error" { return reported(c.error.unwrap_or_default()) }
        if c.kind == "message_stop" { out.push(Event::Done) }
        if let Some(u) = c.message.and_then(|m| m.usage).or(c.usage) { out.push(u.event()) }
        if let Some(b) = c.content_block {
            match b.kind.as_str() {
                "tool_use" => out.push(Event::Call { id: b.id.unwrap_or_default(), name: b.name.unwrap_or_default() }),
                "redacted_thinking" => out.push(Event::Redacted(b.data.unwrap_or_default().into())),
                _ => {}
            }
        }
        if let Some(d) = c.delta {
            if let Some(t) = d.thinking { out.push(Event::Think(t.into())) }
            if let Some(t) = d.signature { out.push(Event::Sign(t.into())) }
            if let Some(t) = d.text { out.push(Event::Text(t.into())) }
            if let Some(t) = d.partial_json { out.push(Event::Args(t.into())) }
            match d.stop_reason.as_deref() { Some("max_tokens" | "model_context_window_exceeded") => out.push(Event::Stop(Why::Length)), Some("refusal") => out.push(Event::Stop(Why::Refused)), _ => {} }
        }
        Ok(())
    }

    fn google(&mut self, c: Answer, out: &mut Vec<Event>) -> Result<()> {
        if let Some(e) = c.error { return reported(e) }
        if c.prompt_feedback.is_some_and(|f| !f["blockReason"].is_null()) { out.push(Event::Stop(Why::Refused)) }
        if let Some(Candidate { content, finish_reason }) = c.candidates.into_iter().next() {
            for p in content.map(|c| c.parts).unwrap_or_default() {
                if let Some(t) = p.text.filter(|t| !t.is_empty()) { out.push(if p.thought { Event::Think(t.into()) } else { Event::Text(t.into()) }) }
                if let Some(f) = p.function_call {
                    let id = f.id.filter(|i| !i.is_empty()).unwrap_or_else(|| self.own_id());
                    out.push(Event::Call { id, name: f.name });
                    out.push(Event::Args(f.args.map_or("{}".into(), |a| a.to_string())));
                }
                if let Some(s) = p.thought_signature { out.push(Event::Sign(s.into())) }
            }
            match finish_reason.as_deref() { None | Some("STOP") => {} Some("MAX_TOKENS") => out.push(Event::Stop(Why::Length)), Some(r) if r.contains("SAFETY") || matches!(r, "RECITATION" | "PROHIBITED_CONTENT" | "BLOCKLIST" | "SPII") => out.push(Event::Stop(Why::Refused)), Some(r) => return err("server_status", r) }
        }
        if let Some(u) = c.usage_metadata { out.push(Event::Tokens { input: u.prompt_token_count, output: Some(u.candidates_token_count.unwrap_or(0) + u.thoughts_token_count.unwrap_or(0)) }) }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn part(message_id: i64, role: &str, kind: &str, meta: Option<Value>, body: &str) -> Part { Part { message_id, seq: 0, role: role.into(), server_id: None, model: None, kind: kind.into(), meta: meta.map(|m| m.to_string()), body: body.into() } }
    fn encode(kind: &str, info: Info, since: i64, parts: &[Part]) -> Value { encode_with(kind, info, since, parts, false) }
    fn encode_with(kind: &str, info: Info, since: i64, parts: &[Part], numbered: bool) -> Value {
        let r = Request::new(kind, "m\"1", &info, 7, "be \"nice\"", info.tools != Some(false), "");
        let (mut e, mut s) = (r.encoder(kind, &info, since, numbered), r.head.clone() + &r.middle);
        for p in parts { if let Some(f) = e.part(p, &mut s) { s += &format!("<F{}{}>", f.id, if f.text { "" } else { " b64" }) } }
        e.finish(&mut s);
        s += r.tail;
        serde_json::from_str(&s).unwrap_or_else(|e| panic!("{e}: {s}"))
    }
    /// A chat with everything in it: files, a finished tool call, and a reply that is being written.
    fn chat() -> Vec<Part> {
        let t = Some(json!({}));
        vec![
            part(1, "user", "file", Some(json!({"id":1,"size":4,"name":"a.png","mime":"image/png"})), ""),
            part(1, "user", "file", Some(json!({"id":2,"name":"b.txt","mime":"text/plain","text":{"size":3,"json":4}})), ""),
            part(1, "user", "text", t.clone(), "look \"here\""),
            part(1, "user", "text", None, "\nplease"),
            part(2, "assistant", "think", t.clone(), "old"),
            part(2, "assistant", "sign", t.clone(), "OLD"),
            part(2, "assistant", "text", t.clone(), "hello"),
            part(3, "user", "text", t.clone(), "more"),
            part(4, "assistant", "think", t.clone(), "hm"),
            part(4, "assistant", "sign", t.clone(), "S1"),
            part(4, "assistant", "sign", None, "S2"),
            part(4, "assistant", "call", Some(json!({"id":"c1","name":"find"})), "{\"q\":"),
            part(4, "assistant", "call", None, "\"x\"}"),
            part(4, "assistant", "sign", t.clone(), "GS"),
            part(4, "assistant", "call", Some(json!({"id":"c2","name":"read"})), "{}"),
            part(4, "assistant", "result", Some(json!({"id":"c1"})), "found"),
            part(4, "assistant", "result", None, " it"),
            part(4, "assistant", "result", Some(json!({"id":"nobody"})), "lost"),
            part(4, "assistant", "result", Some(json!({"id":"c2","error":true})), "no"),
            part(4, "assistant", "text", t, "so"),
        ]
    }
    /// What a tool has read in a folder on the user's computer comes from the browser, if it still has it.
    #[test]
    fn results_from_a_folder_are_asked_for() {
        for kind in ["legion", "anthropic", "google", "openai"] {
            let said = |held: Value| encode(kind, Info::default(), 1, &[part(1, "user", "text", Some(json!({})), "look"), part(2, "assistant", "call", Some(json!({"id":"c1","name":"read_folder_file"})), "{}"), part(2, "assistant", "result", Some(json!({"id":"c1","held":held})), "")]).to_string();
            let here = said(json!({"id":7_000_012_345_u64,"size":4,"json":6}));
            assert!(here.contains("<F7000012345>") && !here.contains("not here any more"), "{kind}: {here}");
            let gone = said(json!({"id":7_000_012_345_u64,"size":4,"json":6,"gone":true}));
            assert!(gone.contains("not here any more") && !gone.contains("<F7"), "{kind}: {gone}");
        }
    }
    #[test]
    fn pictures_have_numbers() {
        let file = [part(1, "user", "file", Some(json!({"id":7_000_012_345_u64,"size":4,"name":"a.png","mime":"image/png"})), ""), part(1, "user", "text", Some(json!({})), "hi")];
        assert_eq!(encode_with("legion", Info::default(), 1, &file, true)["messages"][1]["content"], json!([{"type":"text","text":"Picture number 12345:"},{"type":"image_url","image_url":{"url":"data:image/png;base64,<F7000012345 b64>"}},{"type":"text","text":"hi"}]));
        for kind in ["anthropic", "google", "openai"] { assert!(encode_with(kind, Info::default(), 1, &file, true).to_string().contains("Picture number 12345:"), "{kind}") }
        let blind = encode_with("legion", Info { vision: Some(false), ..Info::default() }, 1, &file, true).to_string();
        assert!(blind.contains("[Picture number 12345]") && !blind.contains("b64"), "{blind}");
        assert!(!encode("legion", Info::default(), 1, &file).to_string().contains("12345:"));
    }
    #[test]
    fn openai_messages() {
        assert_eq!(encode("legion", Info::default(), 3, &chat()), json!({"model":"m\"1","stream":true,"stream_options":{"include_usage":true},"user":"u7","messages":[
            {"role":"system","content":"be \"nice\""},
            {"role":"user","content":[{"type":"image_url","image_url":{"url":"data:image/png;base64,<F1 b64>"}},{"type":"text","text":"File b.txt:\n\n<F2>"},{"type":"text","text":"look \"here\"\nplease"}]},
            {"role":"assistant","content":"hello"},
            {"role":"user","content":"more"},
            {"role":"assistant","reasoning_content":"hm","content":"","tool_calls":[{"id":"c1","type":"function","function":{"name":"find","arguments":"{\"q\":\"x\"}"}},{"id":"c2","type":"function","function":{"name":"read","arguments":"{}"}}]},
            {"role":"tool","tool_call_id":"c1","content":"found it"},
            {"role":"tool","tool_call_id":"c2","content":"no"},
            {"role":"assistant","content":"so"}]}));
    }
    #[test]
    fn anthropic_messages() {
        let info = Info { adaptive: true, output: Some(64000), vision: Some(false), ..Info::default() };
        let mut c = chat();
        // Its signatures only follow thinking.
        c.retain(|p| p.body != "GS");
        assert_eq!(encode("anthropic", info, 3, &c), json!({"model":"m\"1","stream":true,"max_tokens":32000,"thinking":{"type":"adaptive","display":"summarized"},"system":"be \"nice\"","messages":[
            {"role":"user","content":[{"type":"text","text":"[The file a.png is attached, but this model can't read it.]"},{"type":"text","text":"File b.txt:\n\n<F2>"},{"type":"text","text":"look \"here\"\nplease"}]},
            {"role":"assistant","content":[{"type":"text","text":"hello"}]},
            {"role":"user","content":[{"type":"text","text":"more"}]},
            {"role":"assistant","content":[{"type":"thinking","thinking":"hm","signature":"S1S2"},{"type":"tool_use","id":"ct_x1","name":"find","input":{"q":"x"}},{"type":"tool_use","id":"ct_x2","name":"read","input":{}}]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":"ct_x1","content":"found it"},{"type":"tool_result","tool_use_id":"ct_x2","is_error":true,"content":"no"}]},
            {"role":"assistant","content":[{"type":"text","text":"so"}]}]}));
    }
    #[test]
    fn google_messages() {
        let info = Info { thinking: Some(true), ..Info::default() };
        assert_eq!(encode("google", info, 3, &chat()), json!({"generationConfig":{"thinkingConfig":{"includeThoughts":true}},"systemInstruction":{"parts":[{"text":"be \"nice\""}]},"contents":[
            {"role":"user","parts":[{"inlineData":{"mimeType":"image/png","data":"<F1 b64>"}},{"text":"File b.txt:\n\n<F2>"},{"text":"look \"here\"\nplease"}]},
            {"role":"model","parts":[{"text":"hello"}]},
            {"role":"user","parts":[{"text":"more"}]},
            {"role":"model","parts":[{"functionCall":{"id":"c1","name":"find","args":{"q":"x"}},"thoughtSignature":"GS"},{"functionCall":{"id":"c2","name":"read","args":{}}}]},
            {"role":"user","parts":[{"functionResponse":{"id":"c1","name":"find","response":{"result":"found it"}}},{"functionResponse":{"id":"c2","name":"read","response":{"error":"no"}}}]},
            {"role":"model","parts":[{"text":"so"}]}]}));
    }
    #[test]
    fn messages_for_programs() {
        let t = || Some(json!({}));
        let parts = [part(1, "user", "file", Some(json!({"id":1,"size":4,"name":"a \"b.png","mime":"image/png"})), ""), part(1, "user", "text", t(), "look \"here\""),
            part(2, "assistant", "think", t(), "hm"), part(2, "assistant", "text", t(), "let me see"), part(2, "assistant", "call", Some(json!({"id":"c","name":"f"})), "{}"),
            part(2, "assistant", "result", Some(json!({"id":"c"})), "found"), part(2, "assistant", "text", t(), "so"), part(3, "user", "text", t(), "b"), part(3, "user", "text", None, "c")];
        let messages = |kind| {
            let req = Request::new(kind, "m", &Info::default(), 7, "be \"nice\"", false, "max");
            assert_eq!(serde_json::from_str::<Value>(&req.head).unwrap(), json!({"model":"m","effort":"max","system":"be \"nice\"","output":null}));
            assert!(req.head.ends_with('\n') && req.middle.is_empty() && req.tail.is_empty());
            let (mut e, mut out) = (req.encoder(kind, &Info::default(), 3, false), String::new());
            for p in &parts { if let Some(f) = e.part(p, &mut out) { out += &format!("<F{}>", f.id) } }
            e.finish(&mut out);
            serde_json::from_str::<Value>(&format!("[{out}]")).unwrap_or_else(|e| panic!("{e}: {out}"))
        };
        assert_eq!(messages("codex"), json!([
            {"type":"message","role":"user","content":[{"type":"input_image","image_url":"data:image/png;base64,<F1>"},{"type":"input_text","text":"look \"here\""}]},
            {"type":"message","role":"assistant","content":[{"type":"output_text","text":"let me see"},{"type":"output_text","text":"so"}]},
            {"type":"message","role":"user","content":[{"type":"input_text","text":"bc"}]}]));
        assert_eq!(messages("opencode"), json!([
            {"id":"msg_00000001","type":"user","time":{"created":1},"text":"","files":[{"mime":"image/png","source":{"type":"inline"},"name":"a \"b.png","data":"<F1>"}]},
            {"id":"msg_00000002","type":"user","time":{"created":2},"text":"look \"here\""},
            {"id":"msg_00000003","type":"assistant","time":{"created":3,"completed":3},"agent":"chat","model":{"id":"m","providerID":"own"},"content":[{"type":"text","text":"let me see"},{"type":"text","text":"so"}],"finish":"stop"},
            {"id":"msg_00000004","type":"user","time":{"created":4},"text":"bc"}]));
    }
    #[test]
    fn a_call_that_never_finished_still_gets_a_result() {
        let parts = [part(1, "user", "text", Some(json!({})), "a"), part(2, "assistant", "call", Some(json!({"id":"c","name":"f"})), "{}"), part(3, "user", "text", Some(json!({})), "b")];
        for (kind, list, role) in [("other", "messages", "tool"), ("anthropic", "messages", "user"), ("google", "contents", "user")] {
            let v = encode(kind, Info::default(), 9, &parts);
            let m: Vec<_> = v[list].as_array().unwrap().iter().filter(|m| m["role"] != "system").collect();
            assert_eq!(m.len(), 4, "{v}");
            assert_eq!(m[2]["role"], role);
            assert!(m[2].to_string().contains("interrupted"));
        }
    }

    #[test]
    fn broken_arguments_are_sent_as_valid_json() {
        let parts = [part(1, "user", "text", Some(json!({})), "a"), part(2, "assistant", "call", Some(json!({"id":"c","name":"f","bad":true})), "{\"q\": \"x\\"), part(2, "assistant", "call", None, "\n"),
            part(2, "assistant", "result", Some(json!({"id":"c","error":true})), "no"), part(2, "assistant", "text", Some(json!({})), "b")];
        let want = json!({"invalid": "{\"q\": \"x\\\n"});
        let v = encode("other", Info::default(), 9, &parts);
        assert_eq!(serde_json::from_str::<Value>(v["messages"][2]["tool_calls"][0]["function"]["arguments"].as_str().unwrap()).unwrap(), want);
        assert_eq!(encode("anthropic", Info::default(), 9, &parts)["messages"][1]["content"][0]["input"], want);
        assert_eq!(encode("google", Info::default(), 9, &parts)["contents"][1]["parts"][0]["functionCall"]["args"], want);
    }
    #[test]
    fn a_model_without_tools_gets_only_the_text() {
        let t = || Some(json!({}));
        let parts = [part(1, "user", "text", t(), "a"), part(2, "assistant", "text", t(), "let me see"), part(2, "assistant", "call", Some(json!({"id":"c","name":"f"})), "{}"),
            part(2, "assistant", "result", Some(json!({"id":"c"})), "found"), part(2, "assistant", "result", None, "more"), part(2, "assistant", "text", t(), "so"), part(3, "user", "text", t(), "b")];
        let info = Info { tools: Some(false), ..Info::default() };
        assert_eq!(encode("other", info.clone(), 9, &parts)["messages"], json!([{"role":"system","content":"be \"nice\""},{"role":"user","content":"a"},{"role":"assistant","content":"let me see\n\nso"},{"role":"user","content":"b"}]));
        assert_eq!(encode("anthropic", info, 9, &parts)["messages"][1], json!({"role":"assistant","content":[{"type":"text","text":"let me see"},{"type":"text","text":"so"}]}));
    }
    #[test]
    fn a_model_goes_on_with_its_own_draft() {
        let t = || Some(json!({}));
        let parts = [part(1, "user", "text", t(), "a"), part(2, "assistant", DRAFT, t(), "I'll look"), part(2, "assistant", "call", Some(json!({"id":"c","name":"f"})), "{}"), part(2, "assistant", "result", Some(json!({"id":"c"})), "found"),
            part(2, "assistant", DRAFT, t(), "dr"), part(2, "assistant", DRAFT, None, "aft"), part(2, "assistant", "text", Some(json!({"by":"w"})), "ni"), part(2, "assistant", "text", None, "ce"), part(3, "user", "text", t(), "b")];
        let m = encode("other", Info::default(), 9, &parts)["messages"].clone();
        assert_eq!((&m[2]["content"], &m[4]["content"], &m[5]["content"]), (&json!("I'll look"), &json!("draft"), &json!("b")));
        assert_eq!(encode("anthropic", Info { tools: Some(false), ..Info::default() }, 9, &parts)["messages"][1], json!({"role":"assistant","content":[{"type":"text","text":"I'll look"},{"type":"text","text":"draft"}]}));
    }
    #[test]
    fn pdfs_are_sent_as_text_where_needed() {
        let pdf = |more: Value| { let mut m = json!({"id":5,"name":"a.pdf","mime":"application/pdf"}); m.as_object_mut().unwrap().extend(more.as_object().unwrap().clone()); [part(1, "user", "file", Some(m), "a.pdf")] };
        let text = |kind: &str, more: Value| encode(kind, Info::default(), 1, &pdf(more))["messages"][if kind == "anthropic" { 0 } else { 1 }]["content"][0].clone();
        assert_eq!(text("anthropic", json!({"text":{"size":1,"json":1}})), json!({"type":"document","source":{"type":"base64","media_type":"application/pdf","data":"<F5 b64>"}}));
        assert_eq!(text("llamacpp", json!({"text":{"size":1,"json":1}})), json!({"type":"text","text":"File a.pdf:\n\n<F5>"}));
        assert_eq!(text("llamacpp", json!({})), json!({"type":"text","text":"[The file a.pdf is attached, but this model can't read it.]"}));
        assert_eq!(text("anthropic", json!({"gone":true})), json!({"type":"text","text":"[The file a.pdf was attached here, but it isn't available any more. If you need it, ask the user to attach it again.]"}));
    }
    #[test]
    fn every_api_has_its_own_word_for_sounds_and_videos() {
        let file = |id: u64, mime: &str| part(1, "user", "file", Some(json!({"id":id,"size":4,"name":"a","mime":mime})), "");
        let files = [file(1, "audio/wav"), file(2, "audio/mpeg"), file(3, "video/mp4"), file(4, "video/quicktime")];
        let ask = |kind: &str, info: Info| encode(kind, info, 1, &files);
        let url = |m: &str, n: u8| json!({"type":"video_url","video_url":{"url":format!("data:{m};base64,<F{n} b64>")}});
        let sounds = [json!({"type":"input_audio","input_audio":{"format":"wav","data":"<F1 b64>"}}), json!({"type":"input_audio","input_audio":{"format":"mp3","data":"<F2 b64>"}})];
        assert_eq!(ask("vllm", Info::default())["messages"][1]["content"], json!([sounds[0], sounds[1], url("video/mp4", 3), url("video/quicktime", 4)]));
        let own = |n: u8| json!({"type":"input_video","input_video":{"data":format!("<F{n} b64>")}});
        assert_eq!(ask("llamacpp", Info::default())["messages"][1]["content"], json!([sounds[0], sounds[1], own(3), own(4)]));
        let data = |m: &str, n: u8| json!({"inlineData":{"mimeType":m,"data":format!("<F{n} b64>")}});
        assert_eq!(ask("google", Info::default())["contents"][0]["parts"], json!([data("audio/wav", 1), data("audio/mpeg", 2), data("video/mp4", 3), data("video/mov", 4)]));
        for kind in ["anthropic", "openai"] { assert!(!ask(kind, Info { audio: Some(false), video: Some(false), ..Info::default() }).to_string().contains("b64"), "{kind}") }
    }
    #[test]
    fn every_api_has_its_own_word_for_effort() {
        let ask = |kind: &str, info: Info| { let r = Request::new(kind, "m", &info, 1, "", false, "low"); serde_json::from_str::<Value>(&(r.head + &r.middle + r.tail)).unwrap() };
        let (yes, no) = (Info { thinking: Some(true), ..Info::default() }, Info { effort: Some(false), ..Info::default() });
        assert_eq!(ask("llamacpp", yes.clone())["reasoning_effort"], "low");
        assert_eq!(ask("anthropic", yes.clone())["output_config"], json!({"effort":"low"}));
        assert_eq!(ask("google", yes)["generationConfig"], json!({"thinkingConfig":{"includeThoughts":true,"thinkingLevel":"low"}}));
        for kind in ["openai", "anthropic", "google"] { assert!(!ask(kind, no.clone()).to_string().contains("low"), "{kind}") }
        let ask = |kind: &str, effort: &str| { let r = Request::new(kind, "m", &Info { adaptive: true, ..Info::default() }, 1, "", false, effort); serde_json::from_str::<Value>(&(r.head + &r.middle + r.tail)).unwrap() };
        assert_eq!(ask("vllm", "off")["chat_template_kwargs"], json!({"enable_thinking":false,"thinking":false}));
        assert_eq!((&ask("openai", "off")["reasoning_effort"], &ask("openai", "max")["reasoning_effort"], &ask("sglang", "max")["reasoning_effort"]), (&json!("none"), &json!("xhigh"), &json!("high")));
        assert_eq!((&ask("anthropic", "off")["thinking"], &ask("anthropic", "off")["output_config"], &ask("anthropic", "max")["output_config"]), (&json!({"type":"disabled"}), &Value::Null, &json!({"effort":"max"})));
        assert_eq!(ask("google", "off")["generationConfig"]["thinkingConfig"]["thinkingLevel"], "minimal");
    }
    #[test]
    fn tool_lists() {
        let t = Tool { id: 1, server_id: 1, name: "f".into(), alias: "x__f".into(), description: "Says \"hi\"".into(), input: r#"{"type":"object"}"#.into(), reads: true };
        for (kind, at, want) in [
            ("other", "/tools/1", json!({"type":"function","function":{"name":"x__f","description":"Says \"hi\"","parameters":{"type":"object"}}})),
            ("anthropic", "/tools/1", json!({"name":"x__f","description":"Says \"hi\"","input_schema":{"type":"object"}})),
            ("google", "/tools/0/functionDeclarations/1", json!({"name":"x__f","description":"Says \"hi\"","parametersJsonSchema":{"type":"object"}})),
        ] {
            let r = Request::new(kind, "m", &Info::default(), 1, "", true, "");
            let (open, close) = r.around_tools();
            let v: Value = serde_json::from_str(&format!("{}{open}{},{}{close}{}{}", r.head, r.tool(&t), r.tool(&t), r.middle, r.tail)).unwrap();
            assert_eq!(v.pointer(at), Some(&want), "{v}");
        }
    }

    fn decode(kind: &str, s: &str) -> Vec<Event> {
        let (mut e, mut out) = (Events::new(kind), Vec::new());
        for b in s.as_bytes().chunks(7) { e.buf.extend_from_slice(b); e.take(&mut out).unwrap() }
        out
    }
    #[test]
    fn openai_events() {
        let got = decode("other", concat!(
            "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":null,\"reasoning_content\":\"hm\"}}]}\r\n\r\n: x\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"הי\\n\"}}],\"usage\":null}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"a\",\"function\":{\"name\":\"f\",\"arguments\":\"\"}}]}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{}\"}}]}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"b\",\"function\":{\"name\":\"g\",\"arguments\":\"{}\"}},{\"index\":1,\"function\":{\"name\":\"h\"}}]},\"finish_reason\":\"length\"}]}\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":2}}\ndata: [DONE]\n"));
        let call = |id: &str, name: &str| Event::Call { id: id.into(), name: name.into() };
        assert_eq!(got, [Event::Think("hm".into()), Event::Text("הי\n".into()), call("a", "f"), Event::Args("{}".into()), call("b", "g"), Event::Args("{}".into()), call("ct_1", "h"), Event::Stop(Why::Length), Event::Tokens { input: Some(5), output: Some(2) }, Event::Done]);
    }
    #[test]
    fn anthropic_events() {
        let got = decode("anthropic", concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"x\",\"usage\":{\"input_tokens\":3,\"cache_read_input_tokens\":4,\"output_tokens\":1}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"\"}}\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"Eq\"}}\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"redacted_thinking\",\"data\":\"zz\"}}\n",
            "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t\",\"name\":\"f\",\"input\":{}}}\n",
            "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{}\"}}\n",
            "data: {\"type\":\"something_new\",\"x\":[1]}\ndata: {\"type\":\"ping\"}\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":9}}\ndata: {\"type\":\"message_stop\"}\n"));
        assert_eq!(got, [Event::Tokens { input: Some(7), output: Some(1) }, Event::Think("".into()), Event::Sign("Eq".into()), Event::Redacted("zz".into()), Event::Call { id: "t".into(), name: "f".into() }, Event::Args("{}".into()), Event::Tokens { input: None, output: Some(9) }, Event::Done]);
        let mut e = Events::new("anthropic");
        e.buf = b"data: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n".to_vec();
        assert_eq!(e.take(&mut Vec::new()).unwrap_err().code, "server_busy");
    }
    #[test]
    fn google_events() {
        let got = decode("google", concat!(
            "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"hm\",\"thought\":true},{\"text\":\"hi\"}]}}],\"usageMetadata\":{\"promptTokenCount\":2,\"thoughtsTokenCount\":3}}\n",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"name\":\"f\",\"args\":{\"a\":1}},\"thoughtSignature\":\"GS\"}]},\"finishReason\":\"STOP\"}]}\n"));
        assert_eq!(got, [Event::Think("hm".into()), Event::Text("hi".into()), Event::Tokens { input: Some(2), output: Some(3) }, Event::Call { id: "ct_1".into(), name: "f".into() }, Event::Args("{\"a\":1}".into()), Event::Sign("GS".into())]);
    }
}
