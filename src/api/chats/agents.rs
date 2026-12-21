//! The API for other programs, in the format of OpenAI's chat completions: they talk to ChatTower like to a model,
//! and the reply comes from the same place as in the web chat, with tools, knowledge, memory and token limits.
//!
//! Models are `<server>/<model>`, `<server>` for its default model, a model name alone, or `project:<id>` for a
//! project's instructions, files and model. A request is a chat that is deleted when it is answered, unless it has
//! `"store": true`: then it stays in the user's list.

use super::*;
use crate::api::keys;
use crate::store::REWRITTEN;
use tokio::sync::oneshot;

/// Answers a request to `/v1/`. Errors come as OpenAI's error objects.
pub(in crate::api) async fn serve(app: &'static App, c: &mut Conn, r: Request) -> Done {
    let done = Box::pin(route(app, c, r)).await;
    let (status, code) = match done {
        Err(Fail::Status(s, code)) => (s, code),
        Err(Fail::Internal(e)) => { eprintln!("error: {e}"); (500, "internal") }
        other => return other,
    };
    if c.started() { return Ok(()) }
    // No room for the request right now: OpenAI's libraries wait and try again by themselves.
    c.reply_with(status, if code == "server_busy" { "retry-after: 5\r\n" } else { "" }, &error(code, None)).await
}

async fn route(app: &'static App, c: &mut Conn, r: Request) -> Done {
    let user = keys::bearer(app, &r).await?;
    match (r.method, &r.path[4..]) {
        (Get, "models") => { drop(r); Box::pin(models(app, c, &user)).await }
        (Post, "chat/completions") => Box::pin(complete(app, c, r, user)).await,
        _ => Err(NOT_FOUND),
    }
}

/// What OpenAI's libraries expect when something went wrong.
fn error(code: &str, detail: Option<&str>) -> Value {
    let (kind, message) = match code {
        "no_key" => ("authentication_error", "Send an API key from your settings in ChatTower, as Authorization: Bearer <key>."),
        "wrong_key" => ("authentication_error", "This API key is wrong or was revoked."),
        "api_off" => ("permission_error", "The admin has turned the API off."),
        "model_not_found" => ("invalid_request_error", "There is no such model, or you may not use it. GET /v1/models lists yours."),
        "token_limit" => ("insufficient_quota", "You have used all of your tokens for this month."),
        "busy" | "server_busy" => ("rate_limit_error", "The server is busy. Try again in a few seconds."),
        "too_large" => ("invalid_request_error", "The request is too large: at most 120 KB."),
        "only_text" => ("invalid_request_error", "Messages can only have text."),
        "bad_role" => ("invalid_request_error", "Only system, developer, user and assistant messages work here."),
        "no_question" => ("invalid_request_error", "The last message has to be from the user and have text."),
        "bad_json" | "json_only" => ("invalid_request_error", "The body has to be JSON in the format of chat completions."),
        "not_found" => ("invalid_request_error", "There is nothing at this address."),
        "own_key_missing" => ("invalid_request_error", "This model needs your own key for its provider. Enter it in ChatTower first."),
        "pick_model" => ("invalid_request_error", "Name a model: GET /v1/models lists them."),
        "dropped" => ("server_error", "The reply went on faster than it could be sent."),
        "stopped" => ("server_error", "The reply was stopped."),
        "internal" => ("server_error", "Something went wrong in ChatTower."),
        _ => ("server_error", "The model could not answer."),
    };
    let message = match detail { Some(d) if !d.is_empty() => format!("{message} {d}"), _ => message.into() };
    json!({ "error": { "message": message, "type": kind, "code": code } })
}

/// The status for an error that comes before anything was sent.
fn status(code: &str) -> u16 {
    match code {
        "token_limit" | "busy" => 429,
        "own_key_missing" | "pick_model" => 400,
        "internal" => 500,
        _ => 502,
    }
}

/// The models of the servers that the user may use, and the user's projects.
async fn models(app: &'static App, c: &mut Conn, user: &User) -> Done {
    let _turn = app.lists.acquire().await.map_err(|_| Fail::Gone)?;
    c.stream("application/json").await?;
    let mut out = String::from("{\"object\":\"list\",\"data\":[");
    let mut first = true;
    let mut add = |out: &mut String, id: &str, by: &str| {
        if !std::mem::take(&mut first) { out.push(',') }
        *out += &format!("{{\"id\":\"{}\",\"object\":\"model\",\"created\":0,\"owned_by\":\"{}\"}}", llm::escape(id), llm::escape(by));
    };
    for mut s in app.store.servers().await? {
        if !may(app, user, &format!("server:{}", s.id)).await? || !own_key(app, user, &mut s).await? { continue }
        let mut size = 0;
        let listed = llm::models(app, &s, llm::Use::Chat, |name, _| {
            size += name.len() + 100;
            if size <= 24 * 1024 { add(&mut out, &format!("{}/{name}", s.id), &s.name) }
        }).await;
        // A server that doesn't answer now still has its default model.
        if listed.is_err() { if let Some(m) = &s.default_model { add(&mut out, &format!("{}/{m}", s.id), &s.name) } }
        c.write(out.as_bytes()).await?;
        out.clear();
    }
    for p in app.store.projects(user.id).await? { add(&mut out, &project_id(p.id, &p.name), "project") }
    out += "]}";
    c.write(out.as_bytes()).await
}

/// `project:12-trip-to-rome`: the number counts, the name is only there for people.
fn project_id(id: i64, name: &str) -> String {
    let mut slug = String::new();
    for ch in name.chars().flat_map(char::to_lowercase) {
        if slug.len() >= 40 { break }
        if ch.is_alphanumeric() { slug.push(ch) } else if !slug.is_empty() && !slug.ends_with('-') { slug.push('-') }
    }
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() { format!("project:{id}") } else { format!("project:{id}-{slug}") }
}

/// What a model id names.
#[derive(Debug, PartialEq)]
enum Target<'a> { Project(i64), Server(i64, Option<&'a str>), Model(&'a str) }

fn target(model: &str) -> Option<Target<'_>> {
    if let Some(p) = model.strip_prefix("project:") { return p.split('-').next()?.parse().ok().map(Target::Project) }
    let (server, name) = model.split_once('/').map_or((model, None), |(s, n)| (s, Some(n)));
    match server.parse() { Ok(id) => Some(Target::Server(id, name.filter(|n| !n.is_empty()))), Err(_) if !model.is_empty() => Some(Target::Model(model)), _ => None }
}

/// The server, model and project for a model id that the user may use.
async fn choose(app: &App, user: &User, model: &str) -> Result<(i64, Option<String>, Option<i64>), Fail> {
    const NONE: Fail = Fail::Status(404, "model_not_found");
    let usable = async |id: i64| -> Result<bool, Fail> { Ok(app.store.server(id).await?.is_some() && may(app, user, &format!("server:{id}")).await?) };
    match target(model).ok_or(NONE)? {
        Target::Project(id) => {
            let p = app.store.projects(user.id).await?.into_iter().find(|p| p.id == id).ok_or(NONE)?;
            // Without a model of its own, the project uses the one server the user has, if there is only one.
            let server = match p.server_id { Some(s) if usable(s).await? => s, Some(_) => return Err(NONE), None => only(app, user, None).await?.ok_or(Fail::Status(400, "pick_model"))? };
            Ok((server, p.model.filter(|_| p.server_id.is_some()), Some(id)))
        }
        Target::Server(id, name) => if usable(id).await? { Ok((id, name.map(Into::into), None)) } else { Err(NONE) },
        Target::Model(name) => Ok((only(app, user, Some(name)).await?.ok_or(NONE)?, Some(name.into()), None)),
    }
}

/// The server whose default model this is, or else the only server the user may use.
async fn only(app: &App, user: &User, name: Option<&str>) -> Result<Option<i64>, Fail> {
    let mut usable = Vec::new();
    for s in app.store.servers().await? {
        if !may(app, user, &format!("server:{}", s.id)).await? { continue }
        if name.is_some() && s.default_model.as_deref() == name { return Ok(Some(s.id)) }
        usable.push(s.id);
    }
    Ok(if usable.len() == 1 { usable.pop() } else { None })
}

#[derive(Deserialize)]
struct Body {
    model: String,
    messages: Vec<Said>,
    #[serde(default)] stream: bool,
    stream_options: Option<StreamOptions>,
    /// Keep the chat in the user's list.
    #[serde(default)] store: bool,
    reasoning_effort: Option<String>,
}
#[derive(Deserialize)]
struct StreamOptions { #[serde(default)] include_usage: bool }
#[derive(Deserialize)]
struct Said { role: String, content: Option<Content> }
#[derive(Deserialize)]
#[serde(untagged)]
enum Content { Text(String), Parts(Vec<Piece>) }
#[derive(Deserialize)]
struct Piece { #[serde(rename = "type")] kind: String, text: Option<String> }

impl Content {
    fn text(self) -> Result<String, Fail> {
        match self {
            Content::Text(t) => Ok(t),
            Content::Parts(p) => p.into_iter().try_fold(String::new(), |mut all, p| match (p.kind.as_str(), p.text) {
                ("text" | "input_text", Some(t)) => { if !all.is_empty() { all += "\n\n" } all += &t; Ok(all) }
                _ => Err(Fail::Status(400, "only_text")),
            }),
        }
    }
}

/// The instructions from system messages, and the turns of the conversation, with the turns of one side joined.
fn turns(said: Vec<Said>) -> Result<(String, Vec<(bool, String)>), Fail> {
    let (mut caller, mut turns) = (String::new(), Vec::<(bool, String)>::new());
    for s in said {
        let text = match s.content { Some(c) => c.text()?, None => String::new() };
        if text.trim().is_empty() { continue }
        let user = match s.role.as_str() {
            "system" | "developer" => { if !caller.is_empty() { caller += "\n\n" } caller += text.trim(); continue }
            "user" => true,
            "assistant" => false,
            _ => return Err(Fail::Status(400, "bad_role")),
        };
        match turns.last_mut() { Some((u, t)) if *u == user => { *t += "\n\n"; *t += &text } _ => turns.push((user, text)) }
    }
    if !turns.last().is_some_and(|t| t.0) { return Err(Fail::Status(400, "no_question")) }
    Ok((caller, turns))
}

/// OpenAI's names for how much a model thinks, as ChatTower's.
fn effort(e: &str) -> Option<&'static str> {
    Some(match e { "none" => "off", "minimal" | "low" => "low", "medium" => "medium", "high" => "high", "xhigh" | "max" => "max", _ => return None })
}

async fn complete(app: &'static App, c: &mut Conn, r: Request, user: User) -> Done {
    let (b, room) = c.json::<Body>(&r, pool::MAX_BODY, Room::Kb(&app.room)).await?;
    drop(r);
    let (caller, said) = turns(b.messages)?;
    let (server, model, project) = choose(app, &user, &b.model).await?;
    if used_up(app, &user).await? { return Err(Fail::Status(429, "token_limit")) }
    // Even the line is full: OpenAI's libraries try again by themselves after a while.
    let Ok(place) = app.line.try_acquire() else { return c.reply_with(429, "retry-after: 5\r\n", &error("busy", None)).await };
    let id = app.store.create_chat(user.id, Some(server), model.as_deref(), project, !b.store).await?;
    let made = async {
        if let Some(e) = b.reasoning_effort.as_deref().and_then(effort) { app.store.set_effort(user.id, id, e).await?; }
        let mut question = 0;
        for (asks, text) in &said {
            if *asks { question = app.store.post(id, &[], text).await? } else {
                let m = app.store.add_message(id, "assistant", None).await?;
                app.store.add_block(m, "text", "{}", text).await?;
            }
        }
        let chat = app.store.chat(user.id, id).await?.ok_or(NOT_FOUND)?;
        Ok::<_, Fail>((question, chat))
    };
    let (question, chat) = match made.await { Ok(m) => m, Err(e) => { app.store.delete_chat(user.id, id).await?; return Err(e) } };
    drop((said, room));
    // The chat is hidden, but memory works as in any other chat.
    let chat = Chat { temporary: false, caller, ..chat };
    let claim = Answering::claim(app, id).ok_or(Fail::Status(409, "already_answering"))?;
    let hub = app.replies.start(id, user.id, question).ok_or(Fail::Status(409, "already_answering"))?;
    let from = hub.follow(Arc::default(), None);
    let (read, done_reading) = oneshot::channel();
    tokio::spawn(run(app, Live::new(hub.clone(), Arc::default(), None), Box::new((user.clone(), chat.clone())), question, (claim, place), (b.store, done_reading)));
    let mut out = Out { stream: b.stream, usage: b.stream_options.is_some_and(|o| o.include_usage), question, id: format!("chatcmpl-{question}"), created: now(), model: llm::escape(&b.model), said: false, gap: false, used: [0, 0] };
    let ended = Box::pin(pass(c, &mut out, from)).await;
    let ended = match ended { Ok(e) => e, Err(e) => { if !b.store { hub.stop() } return Err(e) } };
    match ended {
        Ok(why) if out.stream => {
            out.start(c).await?;
            c.write(out.chunk("{}", Some(why)).as_bytes()).await?;
            if out.usage { c.write(format!("data: {{\"id\":\"{}\",\"object\":\"chat.completion.chunk\",\"created\":{},\"model\":\"{}\",\"choices\":[],\"usage\":{}}}\n\n", out.id, out.created, out.model, out.used()).as_bytes()).await? }
            c.write(b"data: [DONE]\n\n").await
        }
        Ok(why) => Box::pin(whole(app, c, &mut out, &chat, why)).await,
        Err((code, detail)) => {
            let e = error(code, detail.as_deref());
            if !c.started() { return c.reply_with(status(code), "", &e).await }
            if out.stream { c.write(format!("data: {e}\n\ndata: [DONE]\n\n").as_bytes()).await } else { c.write(e.to_string().as_bytes()).await }
        }
    }?;
    // Only now may the chat go.
    drop(read);
    Ok(())
}

/// What is sent back, and what is known about it so far.
struct Out { stream: bool, usage: bool, question: i64, id: String, created: i64, model: String, /// Something was written.
    said: bool, /// Tools ran since the last words.
    gap: bool, used: [i64; 2] }

impl Out {
    /// Sends the head of the answer, if it isn't out yet.
    async fn start(&self, c: &mut Conn) -> Done { if c.started() { Ok(()) } else { c.stream(if self.stream { "text/event-stream" } else { "application/json" }).await } }
    fn chunk(&self, delta: &str, why: Option<&str>) -> String {
        format!("data: {{\"id\":\"{}\",\"object\":\"chat.completion.chunk\",\"created\":{},\"model\":\"{}\",\"choices\":[{{\"index\":0,\"delta\":{delta},\"finish_reason\":{}}}]}}\n\n", self.id, self.created, self.model, why.map_or("null".into(), |w| format!("\"{w}\"")))
    }
    fn used(&self) -> String { format!("{{\"prompt_tokens\":{},\"completion_tokens\":{},\"total_tokens\":{}}}", self.used[0], self.used[1], self.used[0] + self.used[1]) }
}

/// The events of the reply that matter here.
#[derive(Deserialize, Default)]
struct Ev { text: Option<String>, think: Option<String>, call: Option<IgnoredAny>, cut: Option<bool>, used: Option<[i64; 2]>, done: Option<bool>, error: Option<String>, detail: Option<String>, stopped: Option<bool> }

/// How a reply ended: why the model stopped, or an error with its details.
type Ended = Result<&'static str, (&'static str, Option<String>)>;

/// Follows the reply until it ends. While streaming, words go out as they come; otherwise only spaces now and then,
/// once it takes long, so that proxies don't give up.
async fn pass(c: &mut Conn, out: &mut Out, mut from: crate::live::Lines) -> Result<Ended, Fail> {
    let mut why = "stop";
    let began = Instant::now();
    loop {
        let line = tokio::select! {
            l = from.recv() => l,
            _ = c.gone() => return Err(Fail::Gone),
            _ = sleep(Duration::from_secs(15)) => {
                out.start(c).await?;
                if out.stream { c.ping().await? } else { c.write(b" ").await? }
                continue;
            }
        };
        let Some(line) = line else { return Ok(Err(("dropped", None))) };
        let e: Ev = serde_json::from_str(line.trim().strip_prefix("data: ").unwrap_or("{}")).unwrap_or_default();
        if let Some([i, o]) = e.used { out.used[0] += i; out.used[1] += o }
        if e.call.is_some() { out.gap = true }
        if e.cut == Some(true) { why = "length" }
        if e.stopped == Some(true) { return Ok(Err(("stopped", None))) }
        if e.done == Some(true) { return Ok(Ok(why)) }
        if let Some(code) = e.error { return Ok(Err((known(&code), e.detail))) }
        if !out.stream {
            if !c.started() && began.elapsed() > Duration::from_secs(15) { out.start(c).await?; c.write(b" ").await? }
            continue;
        }
        let delta = match (e.text, e.think) {
            (Some(t), _) if !t.is_empty() => {
                let gap = if std::mem::take(&mut out.gap) && out.said { "\\n\\n" } else { "" };
                let role = if std::mem::replace(&mut out.said, true) { "" } else { "\"role\":\"assistant\"," };
                format!("{{{role}\"content\":\"{gap}{}\"}}", llm::escape(&t))
            }
            (_, Some(t)) if !t.is_empty() => format!("{{\"reasoning_content\":\"{}\"}}", llm::escape(&t)),
            _ => continue,
        };
        out.start(c).await?;
        c.write(out.chunk(&delta, None).as_bytes()).await?;
    }
}

/// Error codes come as text in the events; these are the ones with a meaning here, the rest are the model's.
fn known(code: &str) -> &'static str {
    ["token_limit", "own_key_missing", "own_key_refused", "pick_model", "internal", "llm_empty", "llm_refused", "tool_rounds", "server_unreachable", "server_connection", "server_tls",
        "server_key", "server_timeout", "server_status", "server_protocol", "server_too_large", "program_missing", "program_failed", "program_refused"]
        .into_iter().find(|k| *k == code).unwrap_or("llm_failed")
}

/// The whole answer at once, read from the chat a few KB at a time.
async fn whole(app: &'static App, c: &mut Conn, out: &mut Out, chat: &Chat, why: &str) -> Done {
    out.start(c).await?;
    c.write(format!("{{\"id\":\"{}\",\"object\":\"chat.completion\",\"created\":{},\"model\":\"{}\",\"choices\":[{{\"index\":0,\"message\":{{\"role\":\"assistant\",\"content\":\"", out.id, out.created, out.model).as_bytes()).await?;
    let (mut w, mut said, mut text) = (Walk::new(chat.log(), out.question + 1, i64::MAX), false, String::new());
    loop {
        let (parts, _room) = w.next(app).await?;
        if parts.is_empty() { break }
        for p in parts.iter().filter(|p| p.role == "assistant" && (p.kind == "text" || p.kind == REWRITTEN)) {
            if p.meta.is_some() && std::mem::replace(&mut said, true) { text += "\\n\\n" }
            text += &llm::escape(&p.body);
        }
        c.write(text.as_bytes()).await?;
        text.clear();
    }
    c.write(format!("\"}},\"finish_reason\":\"{why}\"}}],\"usage\":{}}}", out.used()).as_bytes()).await
}

/// The reply, which runs by itself like in the web chat. Nobody can allow a tool call here, so the model hears that
/// it may not run it, and goes on. Unless the chat is kept, it goes when the answer was read.
async fn run(app: &'static App, mut c: Live, who: Box<(User, Chat)>, question: i64, (_claim, place): (Answering, SemaphorePermit<'static>), (keep, read): (bool, oneshot::Receiver<()>)) {
    let (user, chat) = (&who.0, &who.1);
    let done = async {
        let _slot = queue(app, &mut c).await?;
        drop(place);
        let mut resume = None;
        for _ in 0..ROUNDS {
            if Box::pin(generate(app, &mut c, user, chat, question, resume.take())).await? { return Ok(()) }
            let Some(w) = app.store.waiting(chat.log()).await? else { return Ok(()) };
            resume = Some(Resume { message: w.message, seq: w.seq, answer: super::Answer::No });
        }
        stop("tool_rounds")
    };
    let done = done.await;
    let done = if c.stopped() { c.event(&json!({ "stopped": true, "done": true })).await } else { Box::pin(end(&mut c, user, done)).await };
    if let Err(Fail::Internal(e)) = done { eprintln!("error: {e}") }
    app.replies.end(&c.hub);
    if keep { return }
    let _ = read.await;
    if let Err(e) = app.store.delete_chat(user.id, chat.id).await { eprintln!("error: {e}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{pool::Limits, store::Store};
    use std::sync::Mutex;
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}, sync::Semaphore};

    /// A model that always says "Hello" in two pieces, and keeps what it was asked.
    async fn stand_in(asked: Arc<Mutex<Vec<String>>>) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { loop {
            let (mut s, _) = l.accept().await.unwrap();
            let asked = asked.clone();
            tokio::spawn(async move {
                let mut b = Vec::new();
                let at = loop { if s.read_buf(&mut b).await.unwrap_or(0) == 0 { return }
                    if let Some(n) = b.windows(4).position(|w| w == b"\r\n\r\n") { break n + 4 } };
                let head = String::from_utf8_lossy(&b[..at]).to_lowercase();
                let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length:")).map_or(0, |n| n.trim().parse().unwrap());
                while b.len() < at + len { if s.read_buf(&mut b).await.unwrap() == 0 { return } }
                let answer = if head.starts_with("get /v1/models") { "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n{\"data\":[{\"id\":\"m1\"}]}".to_owned() } else {
                    asked.lock().unwrap().push(String::from_utf8_lossy(&b[at..]).into_owned());
                    ["HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n", "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":2}}\n\n", "data: [DONE]\n\n"].concat()
                };
                let _ = s.write_all(answer.as_bytes()).await;
            });
        } });
        port
    }

    /// Sends one request to the app, like `main` does, and returns all of the answer.
    async fn send(app: &'static App, method: &str, path: &str, key: Option<&str>, body: Value) -> String {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let serve = tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            let conns: &'static Semaphore = Box::leak(Box::new(Semaphore::new(4)));
            let mut c = Conn::new(s);
            let done = match c.read_request(&app.partial, conns).await { Ok(r) => crate::api::handle(app, &mut c, r).await, Err(e) => Err(e) };
            if let Err(e) = done { c.fail(e).await }
            c.finish().await;
        });
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let body = if body.is_null() { String::new() } else { body.to_string() };
        let auth = key.map(|k| format!("authorization: Bearer {k}\r\n")).unwrap_or_default();
        s.write_all(format!("{method} {path} HTTP/1.1\r\nhost: x\r\n{auth}content-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        serve.await.unwrap();
        out
    }

    /// The JSON after the head of an answer.
    fn body(answer: &str) -> Value { serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1.trim()).unwrap() }

    #[tokio::test]
    async fn programs_use_models_like_openai() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let port = stand_in(asked.clone()).await;
        let store = Store::sqlite(":memory:", None).await.unwrap();
        let me = store.create_first_admin("a@x", "h").await.unwrap().unwrap();
        let server = store.add_server(&Server { id: 0, name: "Here".into(), kind: "openai".into(), base_url: format!("http://127.0.0.1:{port}/v1"), api_key: String::new(), default_model: None, program: String::new() }).await.unwrap();
        let project = store.create_project(me, "Trip to Rome", "Answer like a guide.").await.unwrap();
        let key = "ct-test";
        store.add_api_key(me, "test", &auth::token_hash(key), "ct-t…test").await.unwrap().unwrap();
        let app: &'static App = Box::leak(Box::new(App::new(store, crate::tls(None).unwrap(), &Limits::new(None, 1024), "/tmp")));

        // Off until the admin turns it on.
        let off = send(app, "GET", "/v1/models", Some(key), Value::Null).await;
        assert!(off.starts_with("HTTP/1.1 403") && body(&off)["error"]["code"] == "api_off", "{off}");
        app.store.set_setting("api", "1").await.unwrap();
        let wrong = send(app, "GET", "/v1/models", Some("ct-wrong"), Value::Null).await;
        assert!(wrong.starts_with("HTTP/1.1 401") && body(&wrong)["error"]["type"] == "authentication_error", "{wrong}");

        let models = body(&send(app, "GET", "/v1/models", Some(key), Value::Null).await);
        let ids: Vec<&str> = models["data"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
        assert_eq!(ids, [format!("{server}/m1"), format!("project:{project}-trip-to-rome")]);

        // The whole answer at once. The chat is gone afterwards.
        let ask = |model: String, more: Value| { let mut b = json!({ "model": model, "messages": [{ "role": "system", "content": "Be brief." }, { "role": "user", "content": "Hi" }, { "role": "assistant", "content": "Yes?" }, { "role": "user", "content": "Greet me" }] }); b.as_object_mut().unwrap().extend(more.as_object().unwrap().clone()); b };
        let whole = send(app, "POST", "/v1/chat/completions", Some(key), ask(format!("{server}/m1"), json!({}))).await;
        assert!(whole.starts_with("HTTP/1.1 200"), "{whole}");
        let whole = body(&whole);
        assert_eq!((whole["object"].as_str(), whole["choices"][0]["message"]["content"].as_str(), whole["choices"][0]["finish_reason"].as_str()), (Some("chat.completion"), Some("Hello"), Some("stop")));
        assert_eq!(whole["usage"], json!({ "prompt_tokens": 5, "completion_tokens": 2, "total_tokens": 7 }));
        let sent = asked.lock().unwrap().pop().unwrap();
        assert!(sent.contains("Be brief.") && sent.contains("\"Hi\"") && sent.contains("\"Yes?\"") && sent.contains("Greet me"), "{sent}");
        for _ in 0..100 { if app.store.old_temporary(i64::MAX).await.unwrap().is_empty() { break } sleep(Duration::from_millis(10)).await }
        assert!(app.store.old_temporary(i64::MAX).await.unwrap().is_empty(), "nothing stays");

        // Word by word, as a project, and kept.
        let streamed = send(app, "POST", "/v1/chat/completions", Some(key), ask(format!("project:{project}"), json!({ "stream": true, "stream_options": { "include_usage": true }, "store": true }))).await;
        assert!(streamed.starts_with("HTTP/1.1 200") && streamed.contains("text/event-stream"), "{streamed}");
        let events: Vec<&str> = streamed.split("\n\n").filter_map(|e| e.trim().rsplit("\r\n").next()?.strip_prefix("data: ")).collect();
        assert_eq!(events.last(), Some(&"[DONE]"));
        let chunks: Vec<Value> = events[..events.len() - 1].iter().map(|e| serde_json::from_str(e).unwrap()).collect();
        let words: String = chunks.iter().filter_map(|c| c["choices"][0]["delta"]["content"].as_str()).collect();
        assert_eq!(words, "Hello");
        assert_eq!(chunks[0]["choices"][0]["delta"]["role"], "assistant");
        assert_eq!(chunks[chunks.len() - 2]["choices"][0]["finish_reason"], "stop");
        assert_eq!(chunks[chunks.len() - 1]["usage"]["total_tokens"], 7);
        assert!(asked.lock().unwrap().pop().unwrap().contains("Answer like a guide."));
        let kept = app.store.chats(me, 0).await.unwrap();
        assert_eq!((kept.len(), kept[0].project_id, kept[0].title.as_str()), (1, Some(project), "Hi"));

        // Mistakes.
        let none = send(app, "POST", "/v1/chat/completions", Some(key), ask("9/m1".into(), json!({}))).await;
        assert!(none.starts_with("HTTP/1.1 404") && body(&none)["error"]["code"] == "model_not_found", "{none}");
        let last = send(app, "POST", "/v1/chat/completions", Some(key), json!({ "model": "m1", "messages": [{ "role": "assistant", "content": "Hi" }] })).await;
        assert!(last.starts_with("HTTP/1.1 400") && body(&last)["error"]["code"] == "no_question", "{last}");
    }

    #[test]
    fn model_ids() {
        assert_eq!(target("3/gpt-4o"), Some(Target::Server(3, Some("gpt-4o"))));
        assert_eq!(target("3/meta/llama-3"), Some(Target::Server(3, Some("meta/llama-3"))));
        assert_eq!(target("3"), Some(Target::Server(3, None)));
        assert_eq!(target("3/"), Some(Target::Server(3, None)));
        assert_eq!(target("gpt-4o"), Some(Target::Model("gpt-4o")));
        assert_eq!(target("project:12-trip-to-rome"), Some(Target::Project(12)));
        assert_eq!(target("project:12"), Some(Target::Project(12)));
        assert_eq!(target("project:x"), None);
        assert_eq!(target(""), None);
        assert_eq!(project_id(12, "Trip to Rome!"), "project:12-trip-to-rome");
        assert_eq!(project_id(5, "טיול לרומא"), "project:5-טיול-לרומא");
        assert_eq!(project_id(7, "?!"), "project:7");
    }

    #[test]
    fn conversations() {
        let said: Vec<Said> = serde_json::from_value(json!([
            { "role": "system", "content": "Be brief." },
            { "role": "user", "content": "Hi" },
            { "role": "user", "content": [{ "type": "text", "text": "there" }] },
            { "role": "assistant", "content": null },
            { "role": "assistant", "content": "Hello" },
            { "role": "developer", "content": "In French." },
            { "role": "user", "content": "How are you?" },
        ])).unwrap();
        let (caller, all) = turns(said).unwrap();
        assert_eq!(caller, "Be brief.\n\nIn French.");
        assert_eq!(all, [(true, "Hi\n\nthere".into()), (false, "Hello".into()), (true, "How are you?".into())]);
        let bad = |v: Value| turns(serde_json::from_value(v).unwrap()).err();
        assert!(matches!(bad(json!([{ "role": "user", "content": "Hi" }, { "role": "assistant", "content": "Hello" }])), Some(Fail::Status(400, "no_question"))));
        assert!(matches!(bad(json!([{ "role": "tool", "content": "42" }, { "role": "user", "content": "Hi" }])), Some(Fail::Status(400, "bad_role"))));
        assert!(matches!(bad(json!([{ "role": "user", "content": [{ "type": "image_url", "image_url": { "url": "x" } }] }])), Some(Fail::Status(400, "only_text"))));
        assert_eq!(effort("xhigh"), Some("max"));
        assert_eq!(effort("none"), Some("off"));
        assert_eq!(effort("lots"), None);
    }
}
