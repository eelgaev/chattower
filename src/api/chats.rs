//! Chats: search, messages and replies.

use super::{pictures::{self, Error}, *};
use crate::{calendar as calendars, programs, client::{self, Call, Response}, files::Attached, ical, llm::{self, Event, Info, Why}, store::{Chat, Log, DRAFT, Part, Server, Speed, ToolServer, PART}, tools::{self, code, own::{self, Own}, questions::{self, Said}, Found, Session, Toolbox, Usual}};
use serde::de::IgnoredAny;
use serde_json::Value;
use crate::{http::{Feed, Quiet}, live::{self, Hub, Live, Pending, Shared, Sink}};
use std::sync::Arc;
use std::{future::Future, pin::Pin};
use tokio::{sync::Semaphore, time::{timeout, Instant}};
mod mixed;
mod versions;
mod compact;
pub(super) mod agents;
pub(super) use compact::compact;

pub async fn route(app: &'static App, c: &mut Conn, r: &Request, user: User, area: &str, rest: [Option<&str>; 3], later: &mut Option<Later>) -> Done {
    match (r.method, area, rest) {
        (Get, "search", [None, ..]) => {
            let q = r.param("q").unwrap_or_default();
            let _room = page(app).await?;
            // The page searches again after every few letters typed, and drops the older search: then it stops here too.
            let Some(hits) = app.store.search(user.id, &q, c.gone()).await? else { return Err(Fail::Gone) };
            c.reply(&hits).await
        }
        (Get, "chats", [None, ..]) => {
            let skip = r.param("skip").and_then(|s| s.parse().ok()).unwrap_or(0);
            let _room = page(app).await?;
            c.reply(&app.store.chats(user.id, skip).await?).await
        }
        // Replies that run on without a browser, to mark them in the list.
        (Get, "running", [None, ..]) => c.reply(&app.replies.of(user.id)).await,
        (Post, "chats", [None, ..]) => {
            let (b, _room) = c.json::<Choice>(r, SMALL, Room::Kb(&app.room)).await?;
            b.check(app, &user).await?;
            c.reply(&json!({ "id": app.store.create_chat(user.id, b.server_id, b.model.as_deref(), b.project_id, b.temporary).await? })).await
        }
        (method, "chats", [s, sub, None]) => {
            let chat = app.store.chat(user.id, id(s)?).await?.ok_or(NOT_FOUND)?;
            match (method, sub) {
                (Get, None) => c.reply(&chat).await,
                (Delete, None) => {
                    if let Some(h) = app.replies.get(chat.id) { h.stop() }
                    app.store.delete_chat(user.id, chat.id).await?; c.reply(&json!({})).await }
                (Post, None) => {
                    #[derive(Deserialize)]
                    struct Body { /// Without it, the title stays.
                        title: Option<String>, project_id: Option<i64> }
                    let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
                    if app.store.organize_chat(user.id, chat.id, match &b.title { Some(t) => name(t)?, None => &chat.title }, b.project_id).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) }
                }
                // Works at any time, also while a reply is written: the next reply comes from the new model.
                (Post, Some("model")) => {
                    let (b, _room) = c.json::<Choice>(r, SMALL, Room::Kb(&app.room)).await?;
                    b.check(app, &user).await?;
                    app.store.set_model(user.id, chat.id, b.server_id, b.model.as_deref()).await?;
                    c.reply(&json!({})).await
                }
                // What the user switched off for this chat, like `web_search tools:2`.
                (Post, Some("tools")) => {
                    #[derive(Deserialize)]
                    struct Body { off: String }
                    let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
                    if b.off.len() > 1000 || !b.off.bytes().all(|b| b.is_ascii_alphanumeric() || b"_: ".contains(&b)) { return Err(Fail::Status(400, "bad_setting")) }
                    app.store.set_tools_off(user.id, chat.id, &b.off).await?;
                    c.reply(&json!({})).await
                }
                (Post, Some("effort")) => {
                    #[derive(Deserialize)]
                    struct Body { effort: String }
                    let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
                    if !["", "off", "low", "medium", "high", "max"].contains(&b.effort.as_str()) { return Err(Fail::Status(400, "bad_setting")) }
                    app.store.set_effort(user.id, chat.id, &b.effort).await?;
                    c.reply(&json!({})).await
                }
                // A second model that writes the final text. Without one, there is only the first again.
                (Post, Some("mixed")) => {
                    let (b, _room) = c.json::<mixed::Writer>(r, SMALL, Room::Kb(&app.room)).await?;
                    b.save(app, &user, &chat).await?;
                    c.reply(&json!({})).await
                }
                // The browser asks for both after a reply, so they cost nothing when nobody looks.
                (Post, Some("title")) => { *later = Some(Later::Title(Box::new((user, chat)))); Ok(()) }
                (Post, Some("follow-ups")) => { *later = Some(Later::FollowUps(Box::new((user, chat)))); Ok(()) }
                // Other models that answer the same questions next to this one.
                (Get, Some("beside")) => { let _room = page(app).await?; c.reply(&app.store.beside(chat.id).await?).await }
                (Post, Some("beside")) => {
                    let (b, _room) = c.json::<Choice>(r, SMALL, Room::Kb(&app.room)).await?;
                    b.check(app, &user).await?;
                    let id = app.store.add_beside(user.id, &chat, b.server_id, b.model.as_deref()).await?.ok_or(Fail::Status(400, "too_many_beside"))?;
                    c.reply(&app.store.chat(user.id, id).await?.ok_or(NOT_FOUND)?).await
                }
                // Goes on with one of them.
                (Post, Some("keep")) => {
                    #[derive(Deserialize)]
                    struct Body { chat: i64 }
                    let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
                    let claim = |chat| Answering::claim(app, chat).ok_or(Fail::Status(409, "already_answering"));
                    let _claims = (claim(chat.id)?, if b.chat == chat.id { None } else { Some(claim(b.chat)?) });
                    if app.store.keep(chat.id, b.chat).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) }
                }
                (_, Some("share")) if chat.beside.is_none() => Box::pin(shares::own(app, c, r, &user, &chat)).await,
                (Get, Some("messages")) => Box::pin(history(app, c, chat.log(), i64::MAX, false, None)).await,
                (Post, Some("messages")) => {
                    #[derive(Deserialize)]
                    struct Body { text: String, #[serde(default)] files: Vec<Attached> }
                    let (b, _room) = c.json::<Body>(r, pool::MAX_BODY, Room::Kb(&app.room)).await?;
                    if b.text.trim().is_empty() && b.files.is_empty() { return Err(Fail::Status(400, "empty")) }
                    if b.files.len() > files::MAX_FILES { return Err(Fail::Status(400, "too_many_files")) }
                    c.reply(&json!({ "id": app.store.post(chat.id, &files::describe(b.files)?, &b.text).await? })).await
                }
                (Post, Some("cut")) => Box::pin(versions::cut(app, c, r, &chat)).await,
                (Get, Some("versions")) => Box::pin(versions::list(app, c, &chat)).await,
                (Post, Some("switch")) => Box::pin(versions::switch(app, c, r, &chat)).await,
                (Post, Some("fork")) => Box::pin(versions::fork(app, c, r, &user, &chat)).await,
                (Post, Some("compact")) => { *later = Some(Later::Compact(Box::new((user, chat)))); Ok(()) }
                (Post, Some("uncompact")) => Box::pin(compact::undo(app, c, r, &chat)).await,
                // A browser that comes back to a reply that runs, or another device.
                (Post, Some("live")) => {
                    #[derive(Deserialize)]
                    struct Body { has: Vec<u64>, folder: Option<String> }
                    let Some(hub) = app.replies.get(chat.id) else { c.stream("text/event-stream").await?; return c.event(&json!({ "running": false, "done": true })).await };
                    if r.body_len() > 0 {
                        let (b, _room) = c.json::<Body>(r, 2 * SMALL, Room::Kb(&app.room)).await?;
                        c.has = b.has.into();
                        c.folder = b.folder;
                    }
                    *later = Some(Later::Follow(Box::new((user, chat)), hub));
                    Ok(())
                }
                (Post, Some("stop")) => {
                    if let Some(hub) = app.replies.get(chat.id) { hub.stop() }
                    c.reply(&json!({})).await
                }
                // A message for the reply that runs: the model reads it after its next step.
                (Post, Some("steer")) => {
                    #[derive(Deserialize)]
                    struct Body { text: String, #[serde(default)] files: Vec<Attached>, #[serde(default)] has: Vec<u64> }
                    let (b, room) = c.json::<Body>(r, STEER, Room::Kb(&app.room)).await?;
                    if b.text.trim().is_empty() && b.files.is_empty() { return Err(Fail::Status(400, "empty")) }
                    if b.files.len() > files::MAX_FILES { return Err(Fail::Status(400, "too_many_files")) }
                    let hub = app.replies.get(chat.id).ok_or(Fail::Status(409, "not_running"))?;
                    if !hub.steer(live::Steer { text: b.text, files: b.files, has: b.has, _room: Some(room) }) { return Err(Fail::Status(429, "too_many_waiting")) }
                    c.reply(&json!({})).await
                }
                // `call` is the tool call that waits, as `message-number`; `allow` is `yes`, `always` or `no`.
                // Answers to the questions of a model come in the body.
                (Post, Some("reply")) => {
                    #[derive(Deserialize)]
                    struct Body { has: Vec<u64>, folder: Option<String>, answers: Option<Vec<Said>> }
                    let mut said = None;
                    if r.body_len() > 0 {
                        let (b, _room) = c.json::<Body>(r, 2 * SMALL + questions::MOST * questions::TEXT, Room::Kb(&app.room)).await?;
                        c.has = b.has.into();
                        c.folder = b.folder;
                        if b.answers.as_ref().is_some_and(|a| !questions::fits(a)) { return Err(Fail::Status(400, "bad_answers")) }
                        said = b.answers;
                    }
                    let answer = r.param("call").map(|call| (call, match (r.param("allow").as_deref(), said) {
                        (Some("yes"), Some(s)) => Answer::Said(s),
                        (Some("yes"), None) => Answer::Yes,
                        (Some("always"), _) => Answer::Always,
                        _ => Answer::No,
                    }));
                    *later = Some(Later::Reply(Box::new((user, chat)), answer));
                    Ok(())
                }
                _ => Err(NOT_FOUND),
            }
        }
        _ => Err(NOT_FOUND),
    }
}

/// Which server and model a chat uses. No model means "whatever is running".
#[derive(Deserialize)]
pub(super) struct Choice { pub(super) server_id: Option<i64>, pub(super) model: Option<String>, project_id: Option<i64>, #[serde(default)] temporary: bool }
impl Choice {
    pub(super) async fn check(&self, app: &App, user: &User) -> Done {
        if self.model.as_ref().is_some_and(|m| m.len() > 500) { return Err(Fail::Status(413, "too_large")) }
        if let Some(id) = self.server_id { if app.store.server(id).await?.is_none() || !may(app, user, &format!("server:{id}")).await? { return Err(Fail::Status(400, "no_such_server")) } }
        Ok(())
    }
}

/// Walks through a chat a few KB at a time.
pub(super) struct Walk { log: Log, upto: i64, pub(super) at: (i64, i64) }
impl Walk {
    pub(super) fn new(log: Log, from: i64, upto: i64) -> Self { Walk { log, upto, at: (from, -1) } }
    /// The next parts, with room for them and for their JSON; empty at the end.
    pub(super) async fn next(&mut self, app: &'static App) -> Result<(Vec<Part>, SemaphorePermit<'static>), Fail> {
        let room = page(app).await?;
        Ok((self.next_in(app).await?, room))
    }
    /// The same, in room that the caller has.
    async fn next_in(&mut self, app: &'static App) -> Result<Vec<Part>, Fail> {
        let parts = app.store.parts(self.log, self.upto, self.at).await?;
        if let Some(l) = parts.last() { self.at = (l.message_id, l.seq) }
        Ok(parts)
    }
}

/// Sends a chat up to message `upto`, as a list of messages, each with its blocks. Other people only get
/// what was written, the names of attached files, and links to web pages.
/// With `turns`, it takes a turn for each page, and the first one is already taken.
pub(super) async fn history(app: &'static App, c: &mut Conn, log: Log, upto: i64, others: bool, turns: Option<Turns>) -> Done {
    c.stream("application/json").await?;
    messages(app, c, log, (0, upto), others, None, turns).await
}

/// Few places that people take turns in, page by page: who reads slowly holds up the others for one page at most.
pub(super) struct Turns { of: &'static Semaphore, now: Option<SemaphorePermit<'static>> }
impl Turns {
    pub(super) async fn first(of: &'static Semaphore) -> Result<Turns, Fail> {
        let now = timeout(Duration::from_secs(20), of.acquire()).await.map_err(|_| Fail::Status(503, "server_busy"))?.map_err(|_| Fail::Gone)?;
        Ok(Turns { of, now: Some(now) })
    }
    /// Lets the next one go first, if somebody waits.
    async fn next(&mut self) -> Done {
        self.now = None;
        self.now = Some(timeout(Duration::from_secs(20), self.of.acquire()).await.map_err(|_| Fail::Gone)?.map_err(|_| Fail::Gone)?);
        Ok(())
    }
}

/// Writes the messages from `from` up to `upto` as JSON. With `room`, all of it is done in that room.
async fn messages(app: &'static App, c: &mut Conn, log: Log, (from, upto): (i64, i64), others: bool, room: Option<SemaphorePermit<'static>>, mut turns: Option<Turns>) -> Done {
    let (mut w, mut message, mut open) = (Walk::new(log, from, upto), None, false);
    let mut out = String::from("[");
    for page in 0.. {
        if let Some(t) = turns.as_mut().filter(|_| page > 0) { t.next().await? }
        let (parts, _room) = match &room { Some(_) => (w.next_in(app).await?, None), None => { let (p, r) = w.next(app).await?; (p, Some(r)) } };
        if parts.is_empty() { break }
        for p in &parts {
            // Proofs of thinking are only for the model's server.
            if p.kind == "sign" { continue }
            let pages = if p.kind == "result" && others { shares::pages(p.meta.as_deref()) } else { None };
            if others && pages.is_none() && !matches!(p.kind.as_str(), "text" | "file") { continue }
            if message != Some(p.message_id) {
                if message.is_some() { out += if open { "\"}]}," } else { "]}," }; }
                let s = if p.role == "user" { Speed::default() } else { app.store.speed(p.message_id).await? };
                out += &format!("{{\"id\":{},\"role\":\"{}\",\"server_id\":{},\"model\":{},\"speed\":[{},{}],\"context\":{},\"blocks\":[", p.message_id, p.role, json!(p.server_id), json!(p.model), s.tokens, s.took, json!(s.context));
                (message, open) = (Some(p.message_id), false);
            }
            if let Some(m) = pages.as_ref().or(p.meta.as_ref()) {
                if open { out += "\"}," }
                out += &format!("{{\"kind\":\"{}\",\"meta\":{m},\"body\":\"", p.kind);
                open = true;
            }
            if pages.is_none() { out += &llm::escape(&p.body) }
        }
        c.write(out.as_bytes()).await?;
        out.clear();
    }
    out += match (message, open) { (None, _) => "]", (_, true) => "\"}]}]", _ => "]}]" };
    c.write(out.as_bytes()).await
}

/// Marks a chat as being answered, so it never gets two replies at once.
pub(super) struct Answering(&'static App, i64);
impl Answering {
    pub(super) fn claim(app: &'static App, chat: i64) -> Option<Self> {
        // A claim that fails must not be made at all: dropping it would lock again and take away the claim of the other.
        let fresh = app.answering.lock().unwrap().insert(chat);
        fresh.then(|| Answering(app, chat))
    }
}
impl Drop for Answering { fn drop(&mut self) { self.0.answering.lock().unwrap().remove(&self.1); } }

/// Longest message for a reply that runs, in bytes. A few of them wait in memory.
const STEER: usize = 4 * SMALL;

/// Starts the reply to the newest message and follows it. The reply runs by itself from then on: the browser can go
/// and come back, and only the stop button ends it. The message is already saved, so whatever happens, asking again
/// continues where it stopped.
///
/// With `answer`, the user allows or denies a tool call, or answers questions, and the reply that stopped there goes on.
pub(super) async fn reply(app: &'static App, c: &mut Conn, mut who: Box<(User, Chat)>, answer: Option<(String, Answer)>) -> Done {
    let claim = Answering::claim(app, who.1.id).ok_or(Fail::Status(409, "already_answering"))?;
    let (question, resume) = Box::pin(open_question(app, &mut who, answer)).await?;
    // Even the line is full: the browser keeps the place visible and asks again by itself.
    let Ok(place) = app.line.try_acquire() else { return c.reply_with(202, "", &json!({ "waiting": true })).await };
    let hub = app.replies.start(who.1.id, who.0.id, question).ok_or(Fail::Status(409, "already_answering"))?;
    let (has, folder) = (c.has.clone(), c.folder.take());
    let from = hub.follow(has.clone(), folder.clone());
    tokio::spawn(run(app, Live::new(hub, has, folder), who, (question, resume), (claim, place)));
    c.stream("text/event-stream").await?;
    live::pass(c, from).await
}

/// A reply from its beginning to its end, also when nobody follows it any more.
async fn run(app: &'static App, mut c: Live, who: Box<(User, Chat)>, (mut question, mut resume): (i64, Option<Resume>), (_claim, place): (Answering, SemaphorePermit<'static>)) {
    let (user, chat) = (&who.0, &who.1);
    let done = async {
        let _slot = queue(app, &mut c).await?;
        drop(place);
        loop {
            // A reply that waits for the user ends here.
            if !Box::pin(generate(app, &mut c, user, chat, question, resume.take())).await? { return Ok(()) }
            // What the user wrote while the model was writing is answered next.
            match steer(app, &mut c, chat).await? { Some(q) => question = q, None => return Ok(()) }
            if used_up(app, user).await? { return stop("token_limit") }
        }
    };
    let mut done = done.await;
    // What came too late stays in the chat, to be answered next time.
    for s in c.hub.close() {
        if done.is_err() { break }
        let files = match files::describe(s.files) { Ok(f) => f, Err(e) => { done = Err(e.into()); break } };
        let metas: Vec<Value> = files.iter().map(|f| serde_json::from_str(&f.0).unwrap_or_default()).collect();
        match app.store.post(chat.id, &files, &s.text).await {
            Ok(id) => { let _ = c.event(&json!({ "steered": { "id": id, "text": s.text, "files": metas, "late": true } })).await; }
            Err(e) => done = Err(Fail::from(e).into()),
        }
    }
    let done = if c.stopped() { c.event(&json!({ "stopped": true, "done": true })).await } else { Box::pin(end(&mut c, user, done)).await };
    if let Err(Fail::Internal(e)) = done { eprintln!("error: {e}") }
    app.replies.end(&c.hub);
}

/// Waits for one of the few places for replies.
async fn queue(app: &'static App, c: &mut Live) -> Result<SemaphorePermit<'static>, Stop> {
    let slot = match app.chats.try_acquire() {
        Ok(s) => s,
        Err(_) => {
            c.event(&json!({ "waiting": true })).await?;
            tokio::select! { s = app.chats.acquire() => s.map_err(|_| Fail::Gone)?, _ = c.gone() => return Err(Fail::Gone.into()) }
        }
    };
    c.event(&json!({ "waiting": false })).await?;
    Ok(slot)
}

/// Saves the next message that the user sent into the running reply. Its number, if there was one.
async fn steer(app: &'static App, c: &mut Live, chat: &Chat) -> Result<Option<i64>, Stop> {
    if c.quiet.is_some() { return Ok(None) }
    let Some(s) = c.hub.steered() else { return Ok(None) };
    let files = files::describe(s.files)?;
    let metas: Vec<Value> = files.iter().map(|f| serde_json::from_str(&f.0).unwrap_or_default()).collect();
    let id = app.store.post(chat.id, &files, &s.text).await?;
    c.keep(s.has);
    c.event(&json!({ "steered": { "id": id, "text": s.text, "files": metas } })).await?;
    Ok(Some(id))
}

/// Catches a browser up with a running reply, also on another device: first what is written of it so far, from the
/// database, then everything that comes. The unsaved rest is saved first, so that nothing is missing or twice.
pub(super) async fn follow(app: &'static App, c: &mut Conn, chat: &Chat, hub: Arc<Hub>) -> Done {
    // Chats are only ever their owner's, so the owner of the reply is who follows it.
    let Some(_place) = app.replies.watch(hub.user) else { return Err(Fail::Status(429, "too_many_open")) };
    c.stream("text/event-stream").await?;
    // The room comes first: the reply may hold room and wait for what is shown.
    let room = page(app).await?;
    let shown = hub.shown();
    let mut p = match &shown { Some(s) => Some(s.lock().await), None => None };
    if let Some(p) = &mut p { save_pending(app, p).await? }
    c.write(format!("data: {{\"question\":{},\"messages\":", hub.question()).as_bytes()).await?;
    Box::pin(messages(app, c, chat.log(), (hub.question() + 1, i64::MAX), false, Some(room), None)).await?;
    c.write(b"}\n\n").await?;
    let from = hub.follow(c.has.clone(), c.folder.take());
    drop(p);
    live::pass(c, from).await
}

/// What there is to answer.
async fn open_question(app: &'static App, (user, chat): &mut (User, Chat), answer: Option<(String, Answer)>) -> Result<(i64, Option<Resume>), Fail> {
    let nothing = Fail::Status(409, "nothing_to_answer");
    let (question, resume) = match answer {
        None => (app.store.unanswered(chat.log()).await?.ok_or(nothing)?, None),
        Some((call, answer)) => {
            // Another window may show a question that is already answered.
            let w = app.store.waiting(chat.log()).await?.filter(|w| call == format!("{}-{}", w.message, w.seq)).ok_or(nothing)?;
            // The same model finishes what it began. The chat may have moved on to another one.
            (chat.server_id, chat.model) = (w.server.or(chat.server_id), w.model);
            (w.question, Some(Resume { message: w.message, seq: w.seq, answer }))
        }
    };
    if used_up(app, user).await? { return Err(Fail::Status(429, "token_limit")) }
    Ok((question, resume))
}

/// The same for something short that nobody has to wait for. The browser sees nothing of it.
pub(super) async fn slot(app: &'static App, c: &Conn) -> Result<SemaphorePermit<'static>, Fail> {
    tokio::select! { s = app.chats.acquire() => s.map_err(|_| Fail::Gone), _ = c.gone() => Err(Fail::Gone) }
}

/// Waits for one of the few places for replies, and starts to send events. `None` if the browser has to ask again.
pub(super) async fn stand_in_line(app: &'static App, c: &mut Conn) -> Result<Option<SemaphorePermit<'static>>, Fail> {
    // Even the line is full: the browser keeps the place visible and asks again by itself.
    let Ok(_place) = app.line.try_acquire() else { c.reply_with(202, "", &json!({ "waiting": true })).await?; return Ok(None) };
    c.stream("text/event-stream").await?;
    let slot = match app.chats.try_acquire() {
        Ok(s) => s,
        Err(_) => {
            c.event(&json!({ "waiting": true })).await?;
            let turn = app.chats.acquire();
            tokio::pin!(turn);
            loop {
                tokio::select! {
                    s = &mut turn => break s.map_err(|_| Fail::Gone)?,
                    _ = c.gone() => return Err(Fail::Gone),
                    _ = sleep(Duration::from_secs(15)) => {}
                }
                c.ping().await?;
            }
        }
    };
    c.event(&json!({ "waiting": false })).await?;
    Ok(Some(slot))
}

/// The last event says how it went.
pub(super) async fn end(c: &mut impl Sink, user: &User, done: Result<(), Stop>) -> Done {
    match done {
        Ok(()) => c.event(&json!({ "done": true })).await,
        Err(Stop::Fail(Fail::Internal(e))) => { eprintln!("error: {e}"); c.event(&json!({ "error": "internal" })).await }
        Err(Stop::Fail(Fail::Status(_, code))) => c.event(&json!({ "error": code })).await,
        Err(Stop::Fail(Fail::Gone)) => Ok(()),
        Err(Stop::Llm(e)) => c.event(&json!({ "error": e.code, "detail": (user.admin || programs::OWN_ACCOUNT.contains(&e.code)).then_some(e.detail) })).await,
    }
}

/// Whether the user has no tokens left this month.
pub(super) async fn used_up(app: &App, user: &User) -> Result<bool, Fail> {
    let (used, own) = app.store.tokens(user.id, month(now())).await?;
    let limit = limit(app, own).await?;
    Ok(limit > 0 && used >= limit)
}

/// The limit of a user with or without their own one. 0 is none.
async fn limit(app: &App, own: Option<i64>) -> Result<i64, Fail> {
    Ok(match own { Some(l) => l, None => app.store.setting("token_limit").await?.and_then(|l| l.parse().ok()).unwrap_or(0) })
}

/// Tells the admins if a server can't be used at all.
async fn tell(app: &App, server: &Server, e: &client::Error) -> Done {
    if !["server_unreachable", "server_connection", "server_tls", "server_key", "server_timeout"].contains(&e.code) { return Ok(()) }
    Ok(hooks::away(app, server.id, &server.name, &e.detail).await?)
}

/// Counts what a reply has used.
pub(super) async fn count(app: &App, user: &User, tokens: i64) -> Done {
    app.store.add_tokens(user.id, month(now()), tokens).await?;
    let (used, own) = app.store.tokens(user.id, month(now())).await?;
    let limit = limit(app, own).await?;
    // Only the reply that crosses the limit.
    if limit > 0 && used >= limit && used - tokens < limit { hooks::used_up(app, user, limit).await? }
    Ok(())
}

pub(super) enum Stop { Fail(Fail), Llm(client::Error) }
impl From<Fail> for Stop { fn from(e: Fail) -> Self { Stop::Fail(e) } }
impl From<client::Error> for Stop { fn from(e: client::Error) -> Self { Stop::Llm(e) } }
impl From<crate::store::Error> for Stop { fn from(e: crate::store::Error) -> Self { Stop::Fail(e.into()) } }
fn stop<T>(code: &'static str) -> Result<T, Stop> { Err(Stop::Llm(client::Error { code, detail: String::new() })) }

/// The server of a chat, or the only one its user may use.
async fn server_for(app: &App, user: &User, chosen: Option<i64>) -> Result<Server, Stop> {
    let mut usable = Vec::new();
    for s in app.store.servers().await? {
        if !may(app, user, &format!("server:{}", s.id)).await? { continue }
        if chosen == Some(s.id) { return Ok(s) }
        usable.push(s);
    }
    if usable.len() == 1 { Ok(usable.remove(0)) } else { stop("pick_model") }
}

/// Where everyone brings their own key, this puts it in. `false` if this user hasn't entered one.
pub(super) async fn own_key(app: &App, user: &User, s: &mut Server) -> Result<bool, Fail> {
    if !programs::is(&s.kind) { return Ok(true) }
    let key = app.store.user_key(s.id, user.id).await?;
    s.api_key = key.unwrap_or_default();
    Ok(!s.api_key.is_empty())
}

/// What the browser already knows about this reply.
#[derive(Default)]
struct Told { model: bool, unread: bool, gone: bool, files: bool }

/// What of a chat goes to the model.
struct Fit {
    from: i64,
    shortened: bool,
    /// About how many bytes are left for the results of tools. Older messages make room for them.
    spare: i64,
}

/// Finds the oldest message that still fits into the model together with all newer ones.
/// `extra` is the size of what isn't a message. The question and all after it have to fit.
async fn fit(app: &App, span: &Span, info: &Info, extra: i64) -> Result<Fit, Fail> {
    // A summary stands for all before it.
    let start = app.store.summary(span.log, span.upto).await?.unwrap_or(0);
    let Some(context) = info.context else { return Ok(Fit { from: start, shortened: false, spare: 4 * MAX_RESULT }) };
    // Nobody but the model can count its tokens exactly. 3 bytes each is a careful guess,
    // and a quarter of the context, up to 4096 tokens, is kept free for the reply.
    let mut left = (context - (context / 4).min(4096)) * 3 - extra;
    let mut fit = Fit { from: span.question, shortened: true, spare: 0 };
    let mut at = span.upto;
    loop {
        let sizes = app.store.sizes(span.log, at).await?;
        let Some(last) = sizes.last() else { return Ok(Fit { from: 0, shortened: false, ..fit }) };
        for (id, role, size) in &sizes {
            left -= size + 60;
            if *id >= span.question { fit.spare = left; continue }
            if left < 0 { return Ok(fit) }
            // A chat has to start with the user.
            if role == "user" { fit.from = *id }
            if *id == start { return Ok(Fit { from: start, shortened: false, ..fit }) }
        }
        at = last.0 - 1;
    }
}

/// The part of a chat that a request is about: up to `upto`, which is the question
/// or, after using tools, the unfinished reply to it.
struct Span { log: Log, question: i64, upto: i64 }

/// How often a model may use tools before it has to be done.
const ROUNDS: usize = 20;
/// Longest arguments of a tool call, and the longest result, in bytes.
const MAX_ARGS: usize = 48 * 1024;
const MAX_RESULT: i64 = 40_000;

/// `true` if the reply is complete, `false` if it waits for the user.
async fn generate(app: &'static App, c: &mut Live, user: &User, chat: &Chat, question: i64, resume: Option<Resume>) -> Result<bool, Stop> {
    let mut server = server_for(app, user, chat.server_id).await?;
    if !own_key(app, user, &mut server).await? { return stop("own_key_missing") }
    let found = Box::pin(llm::find(app, &server, chat.model.as_deref())).await.map_err(|e| if programs::is(&server.kind) { programs::explain(e) } else { e });
    if let Err(e) = &found { tell(app, &server, e).await? }
    let Some((model, mut info)) = found? else { return stop("pick_model") };
    let mut save = Save::new(app, chat.id, (server.id, &model), resume.as_ref().map(|r| r.message), if chat.writer_server.is_some() { DRAFT } else { "text" }, "{}".into());
    c.show(&save.p);
    let mut sessions = Vec::new();
    let done = rounds(app, c, (user, chat, question, resume), &server, &mut info, &mut save, &mut sessions).await;
    for (s, with) in sessions { Box::pin(with.close(app, &s)).await }
    let done = done.map_err(|e| match e { Stop::Llm(e) if programs::is(&server.kind) => Stop::Llm(programs::explain(e)), e => e });
    if let Err(Stop::Llm(e)) = &done { tell(app, &server, e).await? }
    let (Some(_), Some(message)) = (chat.writer_server, save.message().await) else { return done.map(|q| q.is_some()) };
    let question = match done { Ok(Some(q)) => q, Ok(None) => return Ok(false), Err(e) => { app.store.keep_draft(message).await?; return Err(e) } };
    let done = Box::pin(mixed::rewrite(app, c, user, chat, question, message)).await;
    if done.is_err() { app.store.keep_draft(message).await? }
    done.map(|_| true)
}

/// Asks the model, runs the tools it calls, and asks again with their results, until it is done.
/// The question that it answered in the end, or `None` if it has to wait for the user.
async fn rounds(app: &'static App, c: &mut Live, (user, chat, mut question, mut resume): (&User, &Chat, i64, Option<Resume>), server: &Server, info: &mut Info, save: &mut Save<'_>, sessions: &mut Vec<(ToolServer, Session)>) -> Result<Option<i64>, Stop> {
    let (mut told, mut seq) = (Told::default(), -1);
    for _ in 0..ROUNDS {
        c.refresh();
        let span = Span { log: chat.log(), question, upto: save.message().await.unwrap_or(question) };
        if let Some(r) = resume.take() {
            c.loaded = loaded_in(app, r.message).await?;
            let (tools, system) = toolbox(app, c, user, chat, info).await?;
            let spare = fit(app, &span, info, tools.bytes + system.len() as i64).await?.spare;
            c.event(&json!({ "model": save.model, "server_id": server.id })).await?;
            told.model = true;
            // From here on the answer counts, so that nothing can run twice.
            app.store.set_waits(r.message, None).await?;
            seq = r.seq - 1;
            if Box::pin(run_calls(app, c, (user, chat), r.message, &mut seq, &tools, spare, save, sessions, Some(r.answer))).await? { return Ok(None) }
            continue;
        }
        let (r, len, tools, spare) = Box::pin(ask(app, c, (user, chat), server, save.model, info, &span, &mut told, None)).await?;
        let why = Box::pin(hear(app, c, user, &server.kind, r, len, save)).await?;
        let Some(message) = save.message().await else { return stop("llm_empty") };
        if !save.called || why == Some(Why::Length) {
            c.event(&json!({ "id": message })).await?;
            if why == Some(Why::Length) { c.event(&json!({ "cut": true })).await? }
            return Ok(Some(question));
        }
        // Their tools are off, so something is wrong, and every further question costs the user money.
        if programs::is(&server.kind) { return stop("server_protocol") }
        if Box::pin(run_calls(app, c, (user, chat), message, &mut seq, &tools, spare, save, sessions, None)).await? { return Ok(None) }
        if used_up(app, user).await? { return stop("token_limit") }
        // The user wrote something in the meantime: the model reads it before it goes on, in a new message.
        if !c.hub.has_steer() || c.quiet.is_some() { continue }
        save.close().await?;
        c.event(&json!({ "id": message })).await?;
        if let Some(q) = steer(app, c, chat).await? { (question, seq) = (q, -1); save.p.lock().await.message = None }
    }
    stop("tool_rounds")
}

/// Passes one answer of a model on, keeps it, and counts what it took. Says why the model stopped.
async fn hear(app: &'static App, c: &mut Live, user: &User, kind: &str, mut r: Response, len: usize, save: &mut Save<'_>) -> Result<Option<Why>, Stop> {
    let mut seen = Seen::default();
    (save.bytes, save.called) = (0, false);
    let result = relay(app, c, &mut r, kind, save, &mut seen).await;
    drop(r);
    // Keep what has arrived, also after an error or when the user pressed stop.
    save.close().await?;
    // Servers that don't count get an estimate.
    let used = [seen.input.unwrap_or(len as i64 / 4), seen.output.unwrap_or(save.bytes / 4)];
    let tokens = used[0] + used[1];
    count(app, user, tokens).await?;
    let speed = seen.clock.speed(seen.output);
    if let Some(m) = save.message().await {
        if speed.took >= SHORTEST && speed.tokens > 0 { app.store.add_speed(m, speed).await? }
        app.store.set_context(m, tokens).await?;
        // `used` is for programs that use the API: what went in, and what came out.
        c.event(&json!({ "context": tokens, "used": used })).await?;
    }
    result?;
    if seen.why == Some(Why::Refused) { return stop("llm_refused") }
    if !save.called && save.bytes == 0 { return stop("llm_empty") }
    Ok(seen.why)
}

/// A tool call that has its answer now.
struct Resume { message: i64, seq: i64, answer: Answer }

/// What the user says about a tool call that waits for them.
pub(super) enum Answer {
    Yes,
    /// Yes, and from now on without asking.
    Always,
    No,
    /// The answers to the questions of a model.
    Said(Vec<Said>),
}

/// The tools that searches loaded during the reply in `message`, so that it goes on with them.
async fn loaded_in(app: &App, message: i64) -> Result<Vec<String>, Fail> {
    let (mut all, mut at) = (Vec::new(), -1);
    while let Some((seq, meta)) = app.store.next_block(message, "result", at).await? {
        at = seq;
        let Ok(m) = serde_json::from_str::<Value>(&meta) else { continue };
        for alias in m["loaded"].as_array().into_iter().flatten().filter_map(Value::as_str) { load(&mut all, alias) }
    }
    Ok(all)
}

/// Adds a tool that a search found. The oldest go when there are too many.
fn load(all: &mut Vec<String>, alias: &str) {
    if all.iter().any(|a| a == alias) { return }
    if all.len() >= tools::LOADED { all.remove(0); }
    all.push(alias.into());
}

/// What day it is for this user.
pub(super) async fn today(app: &App, user: &User) -> Result<String, Fail> { Ok(ical::zone(&app.store.zone(user.id).await?).map_or_else(|| day(now()), |z| ical::today(&z, now()).to_string())) }

/// The tools for this reply, and what the model has to know about them.
async fn toolbox(app: &'static App, c: &mut Live, user: &User, chat: &Chat, info: &Info) -> Result<(Toolbox, String), Stop> {
    // Half of the model is enough for tools.
    let space = info.context.map_or(150_000, |c| (c * 3 / 2).min(150_000));
    // Helpers work without the user, who has to look at every change.
    let folder = c.folder.clone().filter(|_| c.quiet.is_none());
    let loaded = c.loaded.clone();
    let tools = if info.tools == Some(false) { Toolbox::none(app, user, chat, folder).await? } else { wait(c, Box::pin(Toolbox::open(app, user, chat, folder, space, now(), &loaded))).await?? };
    // Nobody else's list is in memory at the same time.
    let _room = page(app).await?;
    let system = tools.instructions(app, user, chat, &today(app, user).await?, (space as usize / 6).min(3000)).await?;
    Ok((tools, system))
}

/// Sends the chat to the model and waits for the beginning of the answer. With an `order`, it is the second
/// model in mixed mode, which only gets the question and the draft.
#[allow(clippy::too_many_arguments)]
async fn ask(app: &'static App, c: &mut Live, (user, chat): (&User, &Chat), server: &Server, model: &str, info: &mut Info, span: &Span, told: &mut Told, order: Option<&str>) -> Result<(Response, usize, Toolbox, i64), Stop> {
    let start = Instant::now();
    let (mut changed, mut loading) = (0, 3);
    loop {
        // Made again each time, as it may have changed.
        let (tools, system) = match order { Some(o) => (Toolbox::default(), o.to_owned()), None => toolbox(app, c, user, chat, info).await? };
        let fit = if order.is_some() { Fit { from: span.question, shortened: false, spare: 0 } } else { fit(app, span, info, tools.bytes + system.len() as i64).await? };
        // Even with few letters in each token this can't fit, so the server would only refuse it.
        if info.context.is_some_and(|c| fit.spare < -3 * c) { return stop("llm_too_long") }
        if !told.model { c.event(&json!({ "model": model, "server_id": server.id, "shortened": fit.shortened, "tools_cut": tools.cut })).await?; told.model = true }
        if tools.misses() && !told.files { c.event(&json!({ "no_files": true })).await?; told.files = true }

        let req = llm::Request::new(&server.kind, model, info, user.id, &system, tools.count > 0, &chat.effort);
        drop(system);
        let has = c.has.clone();
        let all = Walked { app, has: &has, req: &req, tools: &tools, server, info, span, from: fit.from, rewrites: order.is_some() };
        let (mut len, mut sent, mut files) = (0, 0, Vec::new());
        let (unread, gone) = all.walk(&mut Out::Count(&mut len, &mut files)).await?;
        if order.is_some() && info.context.is_some_and(|c| len as i64 > 6 * c) { return stop("llm_too_long") }
        if unread && !told.unread { c.event(&json!({ "unread": true })).await?; told.unread = true }
        if gone && !told.gone { c.event(&json!({ "gone": true })).await?; told.gone = true }
        // First of all, so that the model's server needn't wait for them.
        let mut feed = match files.is_empty() {
            true => None,
            false => Some(match files::fetch(app, c, user.id, &files).await { Err(Fail::Status(_, code)) => return stop(code), f => f? }),
        };
        let mut call = if programs::is(&server.kind) { programs::start(app, server, wait(c, app.program(user.id)).await?, len) } else { Box::pin(llm::start(app, server, "POST", false, &req.path, len)).await? };
        all.walk(&mut Out::Send(&mut call, &mut sent, &mut feed)).await?;
        if sent != len {
            // An admin changed the tools just now.
            changed += 1;
            if changed > 3 { return stop("internal") }
            continue;
        }
        if let Some(f) = feed { f.finish() }
        let mut r = wait(c, call.response()).await??;
        // While a model is being loaded, its server answers 503.
        if r.status == 503 && start.elapsed().as_secs() < 600 {
            drop(r);
            c.event(&json!({ "loading": true })).await?;
            tokio::select! { _ = c.gone() => return Err(Fail::Gone.into()), _ = sleep(Duration::from_secs(loading)) => {} }
            // Files travel from the browser each time.
            if !files.is_empty() { loading = (loading * 2).min(30) }
            continue;
        }
        match r.check().await {
            Ok(()) => return Ok((r, len, tools, fit.spare)),
            // Some servers only say that they can't do tools when they get some.
            Err(e) if tools.count > 0 && info.tools.is_none() && e.code == "server_status" && e.detail.to_ascii_lowercase().contains("tool") => {
                llm::learn(app, server.id, model, |i| i.tools = Some(false));
                info.tools = Some(false);
                // Nobody asked for the tools of the app itself.
                if tools.outside() { c.event(&json!({ "no_tools": true })).await? }
            }
            // Or that the model can't see or hear. Then it at least hears the names of the files.
            Err(e) if info.refused(&files, &e) => { let now = info.clone(); llm::learn(app, server.id, model, |i| (i.vision, i.audio, i.video) = (now.vision, now.audio, now.video)) }
            // Or that they don't take a wish for how much to think.
            Err(e) if !chat.effort.is_empty() && info.takes_effort() && llm::refuses_effort(&e) => {
                // Many models know the usual levels, but not how to think not at all or as much as possible.
                if !["off", "max"].contains(&chat.effort.as_str()) { llm::learn(app, server.id, model, |i| i.effort = Some(false)) }
                info.effort = Some(false);
                if order.is_none() { c.event(&json!({ "no_effort": true })).await? }
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// Waits for something slow. Reading a long prompt can take minutes, so only silence
/// is limited, and the browser gets pings.
pub(super) async fn wait<T>(c: &mut impl Sink, f: impl Future<Output = T>) -> Result<T, Stop> {
    tokio::pin!(f);
    for _ in 0..40 {
        tokio::select! { r = &mut f => return Ok(r), _ = c.gone() => return Err(Fail::Gone.into()), _ = sleep(Duration::from_secs(15)) => {} }
        c.ping().await?;
    }
    stop("server_timeout")
}

/// Whether the user has to allow a call first. `Some(true)` if they may also allow its tool for good.
async fn asking(app: &App, (user, chat): (&User, &Chat), tools: &Toolbox, found: &Found) -> Result<Option<bool>, Fail> {
    Ok(match found {
        Found::Mcp(m) => tools::asks(app, user.id, Some(m.0.id), &m.1.name, tools::usual(&m.0.ask, m.1.reads)).await?,
        Found::Own(o) if o.ruled() => {
            // Others may have written the instructions of a shared project, and what is in it.
            let shared = chat.home.as_ref().is_some_and(|h| h.shared);
            let usual = shared && o.touches_others() || o.careful() && (shared || tools.reads_repos() || app.store.outside(chat.id).await?);
            tools::asks(app, user.id, None, o.name(), if usual { Usual::Asks } else { Usual::Runs }).await?
        }
        Found::Own(_) => None,
        Found::Search(_) => tools::asks(app, user.id, None, tools::SEARCH, Usual::Runs).await?,
    })
}

/// Runs the calls after block `seq` one after the other. Whatever goes wrong with a tool is
/// told to the model, which can then try something else. `allowed` is the user's answer about the
/// first of them. `true` if a call needs such an answer: then the reply stops here, and keeps no memory.
#[allow(clippy::too_many_arguments)]
async fn run_calls(app: &'static App, c: &mut Live, (user, chat): (&User, &Chat), message: i64, seq: &mut i64, tools: &Toolbox, mut spare: i64, save: &mut Save<'_>, sessions: &mut Vec<(ToolServer, Session)>, mut allowed: Option<Answer>) -> Result<bool, Stop> {
    while let Some((at, meta)) = app.store.next_block(message, "call", *seq).await? {
        *seq = at;
        let mut meta: Value = serde_json::from_str(&meta).unwrap_or_default();
        let (id, name) = (meta["id"].clone(), meta["name"].as_str().unwrap_or("").to_owned());
        let mut room = Some(page(app).await?);
        let mut args = app.store.block(message, at, MAX_ARGS).await?.filter(|a| a.trim_start().starts_with('{') && serde_json::from_str::<IgnoredAny>(a).is_ok());
        if let (Some(_), Some(m)) = (&args, meta.as_object_mut()) { m.remove("bad"); app.store.set_meta(message, Some(at), &meta.to_string()).await?; }
        // Long arguments are rare. Others needn't wait until a slow tool has read short ones.
        if args.as_ref().is_none_or(|a| a.len() <= PART) { if let Some(a) = &mut args { a.shrink_to_fit() } room = None }

        let found = tools.find(app, &name).await?;
        let answer = allowed.take();
        let question = matches!(found, Some(Found::Own(Own::AskUser)));
        let mut about = match (&args, &found) { (Some(a), Some(Found::Own(o))) => own::about(app, user, chat, *o, a).await?, _ => None };
        if let (None, Some(a), Some(f)) = (&answer, &args, &found) {
            // Questions that break the rules go back to the model at once.
            let asks = if question { questions::parse(a).map(|_| false) } else { asking(app, (user, chat), tools, f).await? };
            if let Some(keep) = asks {
                meta["ask"] = format!("{message}-{at}").into();
                if keep { meta["keep"] = true.into() }
                if let Some(a) = about { meta["about"] = a.into() }
                app.store.set_meta(message, Some(at), &meta.to_string()).await?;
                app.store.set_waits(message, Some(at)).await?;
                c.event(&json!({ "ask": meta, "id": message })).await?;
                return Ok(true);
            }
        }
        // The user may skip questions, but answers allow no other tool.
        let yes = answer.as_ref().map(|a| match a { Answer::No => false, Answer::Said(_) => question, Answer::Yes | Answer::Always => true });
        if let (Some(Answer::Always), Some(f)) = (&answer, &found) {
            // The admin may have changed the rule since the question.
            if asking(app, (user, chat), tools, f).await? == Some(true) {
                let (server, name) = match f { Found::Mcp(m) => (Some(m.0.id), m.1.name.as_str()), Found::Own(o) => (None, o.name()), Found::Search(_) => (None, tools::SEARCH) };
                app.store.allow_tool(user.id, server, name).await?;
            }
        }
        if let (Some(yes), Some(m)) = (yes, meta.as_object_mut()) {
            m.remove("ask");
            m.remove("keep");
            m.insert("allowed".into(), yes.into());
            app.store.set_meta(message, Some(at), &meta.to_string()).await?;
            c.event(&json!({ "asked": meta })).await?;
        }
        save.open(c, "result", json!({ "id": id }).to_string(), json!({ "result": { "id": id } })).await?;
        let mut out = Output { c, save, left: (spare / 2).clamp(1000, MAX_RESULT), used: 0 };
        let (mut failed, mut sources, mut made, mut held, mut loaded) = (true, Vec::new(), None, None, Vec::new());
        if matches!(found, Some(Found::Search(_) | Found::Mcp(_) | Found::Own(Own::Agent | Own::ReadFile | Own::SearchFiles | Own::Events | Own::RepoFiles | Own::SearchRepos | Own::ReadRepoFile | Own::Branches | Own::SwitchBranch | Own::CompareBranches | Own::ListFolder | Own::SearchFolder | Own::ReadFolderFile))) { app.store.set_outside(chat.id).await? }
        match (args, found) {
            _ if yes == Some(false) && question => out.put("The user skipped the questions. Go on without the answers, or ask in your reply.").await?,
            _ if yes == Some(false) => out.put("The user did not allow this call. Don't try it again unless they ask for it.").await?,
            (None, _) => out.put("The arguments are not a valid JSON object, or too long.").await?,
            (_, None) => out.put("There is no tool with this name.").await?,
            (Some(a), Some(Found::Search(e))) => {
                #[derive(Deserialize)]
                struct Query { query: String }
                match serde_json::from_str::<Query>(&a).ok().filter(|q| !q.query.trim().is_empty()) {
                    None => out.put("The query is missing.").await?,
                    Some(q) => match wait(out.c, Box::pin(tools::search(app, &e, &q.query, (out.left as usize).min(12_000)))).await? {
                        Err(e) => out.put(&broken(&e, user)).await?,
                        Ok(hits) => {
                            failed = false;
                            if hits.is_empty() { out.put("Nothing was found.").await? }
                            let first = app.store.number_sources(out.save.chat, hits.len() as i64).await?;
                            for (n, h) in (first..).zip(hits) {
                                out.put(&format!("[{n}] {}\n{}\n{}\n\n", h.title, h.url, h.text)).await?;
                                sources.push(json!({ "n": n, "title": h.title, "url": h.url }));
                            }
                        }
                    },
                }
            }
            (Some(a), Some(Found::Own(Own::AskUser))) => match questions::parse(&a) {
                None => out.put("Ask one to four questions, each with two to four answers that have a label of up to 200 bytes.").await?,
                Some(q) => {
                    failed = false;
                    let said = match answer { Some(Answer::Said(s)) => s, _ => Vec::new() };
                    out.put(&q.result(&said)).await?
                }
            },
            (Some(a), Some(Found::Own(Own::ToolSearch))) => {
                #[derive(Deserialize)]
                struct Query { query: String }
                match serde_json::from_str::<Query>(&a).ok().filter(|q| !q.query.trim().is_empty()) {
                    None => out.put("The query is missing.").await?,
                    Some(q) => {
                        let found = tools.search(app, &q.query).await?;
                        if found.is_empty() { out.put("No tool fits. Try other words, or fewer of them.").await? }
                        else {
                            failed = false;
                            out.put("These tools are loaded now, and you can call them:").await?;
                            for (alias, text) in found {
                                out.put(&format!("\n- {alias}: {text}")).await?;
                                load(&mut out.c.loaded, &alias);
                                loaded.push(alias);
                            }
                        }
                    }
                }
            }
            // The browser shows the steps. There is nothing to run, so the model only has to get the form right.
            (Some(a), Some(Found::Own(Own::Plan))) => {
                failed = !serde_json::from_str::<tools::Plan>(&a).is_ok_and(|p| p.good());
                out.put(if failed { "A plan needs a title, and steps that each have a title and the status pending, running or done." } else { "Shown." }).await?;
            }
            (Some(a), Some(Found::Own(Own::Agent))) => {
                #[derive(Deserialize)]
                struct Job { task: String }
                match serde_json::from_str::<Job>(&a).ok().filter(|j| !j.task.trim().is_empty()) {
                    None => out.put("The task is missing.").await?,
                    Some(j) => {
                        drop(a);
                        drop(room.take());
                        match agent(app, out.c, (user, chat), (out.save.server, out.save.model), &j.task).await? {
                            Err(e) => out.put(&format!("The helper could not finish: {}", broken(&e, user))).await?,
                            Ok(said) => {
                                failed = false;
                                out.put(said.text.trim()).await?;
                                sources = said.sources;
                                sources.retain(|s| said.text.contains(&format!("[{}]", s["n"])));
                            }
                        }
                    }
                }
            }
            (Some(a), Some(Found::Own(o @ (Own::RunPython | Own::RunJavaScript | Own::RunLua)))) => {
                #[derive(Deserialize)]
                struct Program { code: String }
                let program = serde_json::from_str::<Program>(&a).ok().filter(|p| !p.code.trim().is_empty());
                drop(a);
                match (program, code::limits(app, code::Language::of(o)).await?) {
                    (None, _) => out.put("The code is missing.").await?,
                    (_, None) => out.put("This can't run any more.").await?,
                    (Some(p), Some(l)) => match Box::pin(run_code(app, user.id, &mut out, p.code, &l, &mut room)).await {
                        Ok(f) => failed = f,
                        Err(Stop::Llm(e)) => out.put(&broken(&e, user)).await?,
                        Err(e) => return Err(e),
                    },
                }
            }
            (Some(a), Some(Found::Own(o @ (Own::ReadFile | Own::SearchFiles)))) => {
                drop(room.take());
                let _page = page(app).await?;
                match tools::project::run(app, user, chat, o, &a, out.left as usize).await? {
                    Ok((text, found)) => { (failed, sources) = (false, found); out.put(&text).await? }
                    Err(why) => out.put(why).await?,
                }
            }
            (Some(a), Some(Found::Own(o))) if Own::REPOS.contains(&o) => {
                drop(room.take());
                let space = out.left as usize;
                // It gets its memory by itself, as it may have to wait for a branch first.
                match wait(out.c, Box::pin(tools::repos::run(app, user, chat, o, &a, space))).await?? {
                    Ok((text, found)) => { (failed, sources) = (false, found); out.put(&text).await? }
                    Err(why) => out.put(&why).await?,
                }
            }
            // The folder is on the user's computer, so the browser does this. What it reads there isn't saved here.
            (Some(a), Some(Found::Own(o))) if Own::FOLDER.contains(&o) => {
                drop(a);
                drop(room.take());
                match files::act(app, out.c, user.id, &id, out.left as u64).await? {
                    None => out.put("The user's browser did not answer. The folder may be closed.").await?,
                    Some(s) => {
                        failed = s.bad;
                        out.c.has = out.c.has.iter().copied().chain([s.id]).collect();
                        held = Some(s);
                    }
                }
            }
            (Some(a), Some(Found::Own(o))) if Own::PICTURES.contains(&o) => {
                drop(room.take());
                match Box::pin(pictures::make(app, out.c, (user.id, chat.log()), o, &a)).await? {
                    Ok((text, file)) => { (failed, made) = (false, Some(file)); out.put(&text).await? }
                    Err(Error::Server(e)) => out.put(&broken(&e, user)).await?,
                    Err(Error::Model(why)) => out.put(&why).await?,
                }
            }
            (Some(a), Some(Found::Own(o))) if Own::CALENDAR.contains(&o) => {
                drop(room.take());
                if o == Own::Events { wait(out.c, Box::pin(calendars::sync(app, user.id, false, Duration::from_secs(15)))).await??; }
                // Changes get their memory by themselves.
                let _page = if o == Own::Events { Some(page(app).await?) } else { None };
                let done = Box::pin(tools::calendar::run(app, user, o, &a)).await?;
                match done { Ok(t) => { failed = false; out.put(&t).await? } Err(why) => out.put(&why).await? }
            }
            (Some(a), Some(Found::Own(o))) => {
                drop(room.take());
                let _page = page(app).await?;
                let done = own::run(app, user, chat, o, &a).await?;
                // The task may have a new title.
                if o == Own::SaveTask && done.is_ok() { about = own::about(app, user, chat, o, &a).await? }
                match done { Ok(t) => { failed = false; out.put(&t).await? } Err(why) => out.put(why).await? }
            }
            (Some(a), Some(Found::Mcp(m))) => match Box::pin(run_tool(app, &mut out, &m.0, &m.1.name, a, &mut room, sessions)).await {
                Ok(f) => failed = f,
                Err(Stop::Llm(e)) => {
                    // The next call starts over, in case only the session was lost.
                    sessions.retain(|s| s.0.id != m.0.id);
                    out.put(&broken(&e, user)).await?;
                }
                Err(e) => return Err(e),
            },
        }
        if out.used == 0 && held.is_none() { out.put("(The result has no text.)").await? }
        spare -= out.used + held.as_ref().map_or(0, |h| h.size as i64);
        save.close().await?;
        let mut meta = json!({ "id": id });
        if failed { meta["error"] = true.into() }
        if let Some(a) = about { meta["about"] = a.into() }
        if let Some(q) = &mut c.quiet { if q.sources.len() < 100 { q.sources.extend(sources.iter().cloned()) } }
        if let Some(m) = made { meta["made"] = m }
        if !sources.is_empty() { meta["sources"] = sources.into() }
        if !loaded.is_empty() { meta["loaded"] = loaded.into() }
        if let Some(h) = &held { meta["held"] = json!({ "id": h.id, "size": h.size, "json": h.json }); app.store.set_weight(message, h.size as i64).await? }
        app.store.set_meta(message, None, &meta.to_string()).await?;
        c.event(&json!({ "ended": meta })).await?;
    }
    Ok(false)
}

/// Longest report of a helper, in bytes.
const REPORT: usize = 16 * 1024;

/// Lets the same model do a job in a chat of its own that nobody sees, and returns what it says in the end.
/// A future that contains itself has to be in a box with a name.
fn agent<'a>(app: &'static App, c: &'a mut Live, (user, chat): (&'a User, &'a Chat), (server, model): (i64, &'a str), task: &'a str) -> Pin<Box<dyn Future<Output = Result<client::Result<Quiet>, Fail>> + Send + 'a>> {
    Box::pin(async move {
        let id = app.store.create_chat(user.id, Some(server), Some(model), None, true).await?;
        let own = Chat { id, server_id: Some(server), model: Some(model.into()), tools_off: format!("{} agent memory tasks calendar plan {} {}", chat.tools_off, tools::images::IMAGES, tools::ASKING), temporary: true, beside: None, writer_server: None, ..chat.clone() };
        app.store.copy_sources(chat.id, id).await?;
        let question = app.store.post(id, &[], task).await?;
        c.quiet = Some(Quiet::default());
        // The helper can use what the reply has loaded, but what it loads is its own.
        let loaded = c.loaded.clone();
        let done = generate(app, c, user, &own, question, None).await;
        c.loaded = loaded;
        let said = c.quiet.take().unwrap_or_default();
        app.store.copy_sources(id, chat.id).await?;
        app.store.delete_chat(user.id, id).await?;
        match done { Ok(_) => Ok(Ok(said)), Err(Stop::Llm(e)) => Ok(Err(e)), Err(Stop::Fail(f)) => Err(f) }
    })
}

/// Calls a tool of an MCP server and passes its result on. `true` if the tool reports an error.
async fn run_tool(app: &'static App, out: &mut Output<'_, '_>, server: &ToolServer, tool: &str, args: String, room: &mut Option<SemaphorePermit<'static>>, sessions: &mut Vec<(ToolServer, Session)>) -> Result<bool, Stop> {
    let with = match sessions.iter().find(|s| s.0.id == server.id) {
        Some(s) => s.1.clone(),
        None => { let s = wait(out.c, Box::pin(tools::connect(app, server))).await??; sessions.push((server.clone(), s.clone())); s }
    };
    let call = wait(out.c, Box::pin(tools::Running::start(app, server, &with, tool, &args))).await??;
    drop(args);
    *room = None;
    let mut run = wait(out.c, async { tools::Running::answered(call.response().await?).await }).await??;
    while let Some(t) = wait(out.c, run.next()).await?? {
        out.put(&t).await?;
        if out.left <= 0 { break }
    }
    Ok(run.failed)
}

/// Runs a program of the model and passes on what it prints. `true` if it failed.
async fn run_code(app: &'static App, user: i64, out: &mut Output<'_, '_>, program: String, l: &code::Limits, room: &mut Option<SemaphorePermit<'static>>) -> Result<bool, Stop> {
    let _turn = wait(out.c, app.turn(user)).await?;
    let mut run = code::start(&program, l).await?;
    drop(program);
    *room = None;
    let (end, mut b, mut more) = (tokio::time::Instant::now() + Duration::from_secs(l.seconds), Vec::new(), true);
    while more {
        let Ok(r) = wait(out.c, tokio::time::timeout_at(end, run.read(&mut b))).await? else { break };
        more = r.map_err(client::Error::from)?;
        out.put(&code::text(&mut b, !more)).await?;
        // Nobody would read the rest.
        if out.left <= 0 { return Ok(false) }
    }
    let ended = if more { None } else { wait(out.c, tokio::time::timeout_at(end, async { match run.problem().await { Some(e) => Err(e), None => Ok(run.code().await) } })).await?.ok() };
    let Some(n) = ended else { out.put(&format!("\n[It was stopped after {} seconds.]", l.seconds)).await?; return Ok(true) };
    let n = n?;
    if let Some(t) = code::ending(n) { out.put(&format!("\n{t}")).await? }
    Ok(n != 0)
}

/// What the model gets to read when a tool server or search engine has a problem. Only admins see addresses.
fn broken(e: &client::Error, user: &User) -> String {
    let more = if user.admin { e.detail.chars().take(300).collect() } else { String::new() };
    format!("This tool doesn't work right now: {}. {more}", e.code)
}

/// Passes the result of a tool to the browser and the database, until it gets too long.
struct Output<'a, 'b> { c: &'a mut Live, save: &'a mut Save<'b>, left: i64, used: i64 }
impl Output<'_, '_> {
    async fn put(&mut self, t: &str) -> Result<(), Fail> {
        if self.left <= 0 { return Ok(()) }
        let end = (0..=t.len().min(self.left as usize)).rev().find(|i| t.is_char_boundary(*i)).unwrap_or(0);
        self.used += end as i64;
        self.left -= t.len() as i64;
        let note = if end < t.len() { self.left = 0; "\n[The result is longer. The rest was left out.]" } else { "" };
        for t in [&t[..end], note] {
            if t.is_empty() { continue }
            self.save.put(self.c, "result", t, json!({ "output": t })).await?;
        }
        Ok(())
    }
}

/// The request goes out in small pieces, so its length is counted in a first pass.
pub(super) enum Out<'a> { Count(&'a mut usize, &'a mut Vec<llm::Embed>), Send(&'a mut Call, &'a mut usize, &'a mut Option<Feed>) }
impl Out<'_> {
    pub(super) async fn put(&mut self, s: &str) -> client::Result<()> {
        match self { Out::Count(n, _) => { **n += s.len(); Ok(()) } Out::Send(c, n, _) => { **n += s.len(); c.write(s.as_bytes()).await } }
    }
}

/// Everything a request is made of.
struct Walked<'a> { app: &'static App, has: &'a [u64], req: &'a llm::Request, tools: &'a Toolbox, server: &'a Server, info: &'a Info, span: &'a Span, from: i64, /// In mixed mode, the second model gets only the question and the draft.
    rewrites: bool }

impl Walked<'_> {
    /// Whether the newest question has files that the model can't read, and files that are gone.
    async fn walk(&self, out: &mut Out<'_>) -> Result<(bool, bool), Stop> {
        let (app, req, mut s) = (self.app, self.req, String::new());
        out.put(&req.head).await?;
        if self.tools.count > 0 {
            let ((open, close), mut at, mut first) = (req.around_tools(), (0, 0), true);
            out.put(open).await?;
            while let Some(t) = self.tools.next(app, &mut at).await? {
                if !std::mem::take(&mut first) { s.push(',') }
                s += &req.tool(&t);
                out.put(&s).await?;
                s.clear();
            }
            out.put(close).await?;
        }
        out.put(&req.middle).await?;
        let (mut enc, mut w) = (req.encoder(&self.server.kind, self.info, self.span.question, self.tools.takes_pictures()), Walk::new(self.span.log, self.from, self.span.upto));
        let (mut sheet, mut recap) = (self.rewrites.then(mixed::Sheet::default), compact::Recap::default());
        loop {
            let (mut parts, room) = w.next(app).await?;
            if parts.is_empty() { break }
            let mut file = None;
            for p in &mut parts {
                if sheet.as_mut().is_some_and(|s| !s.take(p)) { continue }
                if let Some(a) = recap.take(p) { enc.part(&a, &mut s); }
                files::mark_gone(self.has, p);
                file = enc.part(p, &mut s);
                if file.is_some() { w.at = (p.message_id, p.seq); break }
            }
            drop(parts);
            out.put(&s).await?;
            s = String::new();
            // Sending a large file can take a while, and others need the room.
            drop(room);
            if let Some(f) = file { embed(f, out).await? }
        }
        if let Some(a) = recap.end() { enc.part(&a, &mut s); }
        if sheet.is_some() { enc.part(&mixed::Sheet::end(), &mut s); }
        enc.finish(&mut s);
        s += req.tail;
        out.put(&s).await?;
        Ok((enc.unread, enc.gone))
    }
}

/// Writes a file into the request, as base64 or as text inside of JSON, while it arrives from the browser.
pub(super) async fn embed(f: llm::Embed, out: &mut Out<'_>) -> Result<(), Stop> {
    if let Out::Count(n, files) = out { **n += f.len as usize; files.push(f); return Ok(()) }
    let (mut b, mut kept, mut left, mut written) = (vec![0; 6 * 1024], 0, f.size as usize, 0);
    while left > 0 {
        let have = b.len().min(kept + left);
        // The files come in the order in which they were asked for.
        let Out::Send(_, _, Some(feed)) = out else { return stop("file_gone") };
        feed.fill(&mut b[kept..have]).await?;
        left -= have - kept;
        kept = 0;
        if !f.text { out.put(&files::base64(&b[..have])).await?; continue }
        // A piece can end in the middle of a character.
        let end = match std::str::from_utf8(&b[..have]) { Ok(s) => s.len(), Err(e) if e.error_len().is_none() && left > 0 => e.valid_up_to(), Err(_) => return stop("file_kind") };
        let half = (0..=end / 2).rev().find(|i| b[*i] & 0xc0 != 0x80).unwrap_or(0);
        // Escaped text can be six times as long, so it goes out in two parts.
        for t in [&b[..half], &b[half..end]] {
            let t = llm::escape(std::str::from_utf8(t).unwrap_or(""));
            written += t.len() as u64;
            out.put(&t).await?;
        }
        b.copy_within(end..have, 0);
        kept = have - end;
    }
    // The browser counted wrong, and the length is already sent.
    if f.text && written != f.len { return stop("internal") }
    Ok(())
}

#[derive(Default)]
struct Seen { input: Option<i64>, output: Option<i64>, why: Option<Why>, clock: Clock }

/// Measures how fast a model writes, from its first sign of life on: reading the question doesn't count.
#[derive(Default)]
struct Clock { began: Option<Instant>, told: Option<Instant>, ms: i64, /// Tokens written after the server counted last.
    since: i64 }
impl Clock {
    /// Programs that run models send every token by itself. Cloud services send several at once, about 4 letters each.
    fn piece(&mut self, t: &str, single: bool) { self.since += if single { 1 } else { (t.chars().count() as i64 / 4).max(1) } }
    fn speed(&self, counted: Option<i64>) -> Speed { Speed { tokens: counted.unwrap_or(0) + self.since, took: self.ms, context: None } }
}
/// For less than this, the numbers are just noise.
const SHORTEST: i64 = 250;

async fn relay(app: &'static App, c: &mut Live, r: &mut Response, kind: &str, save: &mut Save<'_>, seen: &mut Seen) -> Result<(), Stop> {
    let (mut events, mut found, mut quiet, mut room) = (llm::Events::new(kind), Vec::new(), 0, None);
    let single = llm::SELF_HOSTED.contains(&kind);
    // What the reply took before this round.
    let before = match save.message().await { Some(m) => app.store.speed(m).await?, None => Speed::default() };
    loop {
        let more = tokio::select! {
            x = timeout(Duration::from_secs(15), r.read(&mut events.buf)) => x,
            _ = c.gone() => return Err(Fail::Gone.into()),
        };
        let Ok(more) = more else {
            quiet += 1;
            if quiet > 40 { return stop("server_timeout") }
            c.ping().await?;
            continue;
        };
        quiet = 0;
        let more = more?;
        if !more { events.buf.push(b'\n') }
        // Very long lines are rare, so they share room instead of every reply having its own.
        if events.buf.len() > 8 * 1024 { if room.is_none() { room = Some(app.room.acquire_many(2 * PAGE_KB).await.map_err(|_| Fail::Gone)?) } } else { room = None }
        let parsed = events.take(&mut found);
        let mut done = !more;
        if events.begun && seen.clock.began.is_none() { seen.clock.began = Some(Instant::now()) }
        for e in found.drain(..) {
            if let Event::Text(t) | Event::Think(t) | Event::Args(t) = &e { if !t.is_empty() { seen.clock.piece(t, single) } }
            if let Some(q) = &mut c.quiet {
                match &e { Event::Text(t) if q.text.len() + t.len() <= REPORT => q.text += t, Event::Call { .. } => q.text.clear(), _ => {} }
            }
            let shown = match &e {
                Event::Text(t) => Some(if save.words == DRAFT { json!({ "draft": t }) } else { json!({ "text": t }) }),
                Event::Think(t) if !t.is_empty() => Some(json!({ "think": t })),
                Event::Call { id, name } => Some(json!({ "call": { "id": id, "name": tools::plain(name, 64) } })),
                Event::Args(t) => Some(json!({ "args": t })),
                Event::Tokens { input, output } => {
                    if output.is_some() { seen.clock.since = 0 }
                    (seen.input, seen.output) = (input.or(seen.input), output.or(seen.output));
                    None
                }
                Event::Stop(w) => { seen.why = Some(*w); None }
                Event::Done => { done = true; None }
                _ => None,
            };
            save.add(c, e, shown).await?;
        }
        if let Some(b) = seen.clock.began {
            seen.clock.ms = b.elapsed().as_millis() as i64;
            let due = seen.clock.told.is_none_or(|t| t.elapsed().as_millis() >= 500);
            if seen.clock.ms >= SHORTEST && (due || done) {
                let s = seen.clock.speed(seen.output);
                c.event(&json!({ "speed": [before.tokens + s.tokens, before.took + s.took] })).await?;
                seen.clock.told = Some(Instant::now());
            }
        }
        parsed?;
        if done { return Ok(()) }
    }
}

/// Writes a reply to the database piece by piece. What isn't saved yet is shared with browsers that come back.
struct Save<'a> {
    app: &'static App,
    chat: i64,
    server: i64,
    model: &'a str,
    p: Shared,
    /// What the model wrote in this round, and whether it called a tool.
    bytes: i64,
    called: bool,
    /// The kind of block for what the model says, and its `meta`. In mixed mode, there are two.
    words: &'static str,
    about: String,
}

impl<'a> Save<'a> {
    fn new(app: &'static App, chat: i64, (server, model): (i64, &'a str), message: Option<i64>, words: &'static str, about: String) -> Self {
        let p = Pending { chat, server, model: model.into(), message, kind: "", meta: None, text: String::new(), words };
        Save { app, chat, server, model, p: Arc::new(tokio::sync::Mutex::new(p)), bytes: 0, called: false, words, about }
    }

    async fn message(&self) -> Option<i64> { self.p.lock().await.message }

    /// Shows what the model sent, and keeps it. Both happen at once, for browsers that come in the middle.
    async fn add(&mut self, c: &mut Live, e: Event, shown: Option<Value>) -> Result<(), Fail> {
        let (app, about) = (self.app, &self.about);
        let mut p = self.p.lock().await;
        if let Some(v) = shown { c.event(&v).await? }
        match e {
            Event::Text(t) => { self.bytes += t.len() as i64; let w = p.words; put(app, &mut p, about, w, &t).await }
            Event::Think(t) => { self.bytes += t.len() as i64; put(app, &mut p, about, "think", &t).await }
            Event::Sign(t) => put(app, &mut p, about, "sign", &t).await,
            Event::Redacted(t) => { open(app, &mut p, "sign", json!({ "redacted": true }).to_string()).await?; put(app, &mut p, about, "sign", &t).await }
            Event::Call { id, name } => {
                self.called = true;
                // Until the arguments are complete and checked, they count as broken.
                open(app, &mut p, "call", json!({ "id": id, "name": tools::plain(&name, 64), "bad": true }).to_string()).await
            }
            Event::Args(t) => { self.bytes += t.len() as i64; put(app, &mut p, about, "call", &t).await }
            _ => Ok(()),
        }
    }

    /// Shows a block that begins, and keeps it.
    async fn open(&mut self, c: &mut Live, kind: &'static str, meta: String, shown: Value) -> Result<(), Fail> {
        let mut p = self.p.lock().await;
        c.event(&shown).await?;
        open(self.app, &mut p, kind, meta).await
    }

    async fn put(&mut self, c: &mut Live, kind: &'static str, t: &str, shown: Value) -> Result<(), Fail> {
        let mut p = self.p.lock().await;
        c.event(&shown).await?;
        put(self.app, &mut p, &self.about, kind, t).await
    }

    async fn close(&mut self) -> Result<(), Fail> { close(self.app, &mut *self.p.lock().await).await }
}

async fn put(app: &App, p: &mut Pending, about: &str, kind: &'static str, t: &str) -> Result<(), Fail> {
    if p.kind != kind { let meta = if kind == p.words { about.to_owned() } else { "{}".into() }; open(app, p, kind, meta).await? }
    p.text += t;
    while p.text.len() >= PART { let n = crate::store::cut(&p.text); flush(app, p, n).await? }
    Ok(())
}

async fn open(app: &App, p: &mut Pending, kind: &'static str, meta: String) -> Result<(), Fail> {
    close(app, p).await?;
    (p.kind, p.meta) = (kind, Some(meta));
    Ok(())
}

/// Ends the open block. Text without a single letter isn't worth one, and Anthropic refuses it later.
async fn close(app: &App, p: &mut Pending) -> Result<(), Fail> {
    if p.kind == "call" && p.meta.is_some() && p.text.trim().is_empty() { p.text = "{}".into() }
    let empty = p.meta.is_some() && ((p.kind == p.words && p.text.trim().is_empty()) || p.kind.is_empty());
    if empty { p.text.clear() } else if p.meta.is_some() || !p.text.is_empty() { flush(app, p, p.text.len()).await? }
    (p.kind, p.meta) = ("", None);
    Ok(())
}

/// Saves what is written so far, without ending the block: a browser comes back and reads it from the database.
pub(super) async fn save_pending(app: &App, p: &mut Pending) -> Result<(), Fail> {
    let words = p.kind == p.words && p.text.trim().is_empty();
    if !p.kind.is_empty() && !words && (p.meta.is_some() || !p.text.is_empty()) { flush(app, p, p.text.len()).await? }
    Ok(())
}

async fn flush(app: &App, p: &mut Pending, n: usize) -> Result<(), Fail> {
    let store = &app.store;
    let m = match p.message { Some(m) => m, None => store.add_message(p.chat, "assistant", Some((p.server, &p.model))).await? };
    p.message = Some(m);
    match p.meta.take() { Some(meta) => store.add_block(m, p.kind, &meta, &p.text[..n]).await?, None => store.add_piece(m, p.kind, &p.text[..n]).await? }
    p.text.drain(..n);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn turns_go_round_page_by_page() {
        let one: &'static Semaphore = Box::leak(Box::new(Semaphore::new(1)));
        let mut slow = Turns::first(one).await.unwrap();
        let other = tokio::spawn(async move { let t = Turns::first(one).await.unwrap(); sleep(Duration::from_millis(200)).await; drop(t) });
        sleep(Duration::from_millis(50)).await;
        // The next page of the slow one waits until the other has had its turn.
        let start = Instant::now();
        slow.next().await.unwrap();
        assert!(other.is_finished() && start.elapsed() >= Duration::from_millis(150));
    }
}
