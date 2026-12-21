//! Pictures and videos for a chat. Like the files that people attach, they are never saved here:
//! they go from the image server to the browser in small pieces, and back again when one gets changed.

use super::{chats::{embed, wait, Out, Stop}, *};
use crate::{client, live::{Live, Sink}, llm::Embed, tools::{images::{self, Args, Count, Job, State, BETWEEN}, own::Own}};
use serde_json::Value;
use tokio::time::Instant;

/// Why there is no picture: the server has a problem, or the model has to do something else.
pub enum Error { Server(client::Error), Model(String) }
type Made<T> = Result<Result<T, Error>, Stop>;

/// Answers that may fail in a row until a job counts as lost.
const PATIENCE: u32 = 10;

/// Does what a model asked for. Returns what the model gets to know, and what the chat remembers about the file.
pub async fn make(app: &'static App, c: &mut Live, (user, chat): (i64, crate::store::Log), what: Own, args: &str) -> Made<(String, Value)> {
    let model = |s: &str| Ok(Err(Error::Model(s.into())));
    let Ok(a) = serde_json::from_str::<Args>(args) else { return model("The arguments have a wrong type.") };
    let Some(studio) = images::studio(app).await? else { return model("There is no image server any more.") };
    let can = match wait(c, Box::pin(studio.look(app))).await? { Ok(c) => c, Err(e) => return Ok(Err(Error::Server(e))) };
    let mut pictures = Vec::new();
    if what != Own::MakeImage {
        for n in a.numbers() {
            let Some(p) = images::find(app, chat, &c.has, n).await? else { return Ok(Err(Error::Model(format!("There is no picture with the number {n}, or it isn't available any more. The user can attach it again.")))) };
            pictures.push(p);
        }
    }
    let job = match Job::new(what, &a, pictures, &can) { Ok(j) => j, Err(why) => return Ok(Err(Error::Model(why))) };
    let id = match submit(app, c, user, &studio, &job).await? { Ok(i) => i, Err(e) => return Ok(Err(e)) };
    let done = follow(app, c, &studio, &id).await;
    let (state, size) = match done {
        Ok(Ok(d)) => d,
        // Nobody waits for it any more.
        e => { studio.cancel(app, &id).await; return e.map(|r| r.map(|_| unreachable!())) }
    };
    // Pictures are only kept by the browsers that follow the chat.
    if !c.hub.followed() { return Ok(Err(Error::Model("Nobody had the chat open when it was ready, so it is lost. The user can ask for it again.".into()))) }
    let file = images::new_id(&c.has);
    c.keep([file]);
    let (n, mime) = (images::number(file), state.mime(&job.format));
    let mut title = files::clean(a.title());
    while title.len() > 80 { title.pop(); }
    let end = match mime.rsplit('/').next() { Some("x-msvideo") => "avi", Some("jpeg") => "jpg", Some(e) => e, None => "" };
    let mut meta = json!({ "id": file, "name": format!("{}.{end}", title.trim_end()), "mime": mime, "size": size });
    if let Some((w, h)) = job.sides { (meta["width"], meta["height"]) = (w.into(), h.into()) }
    let kind = if what == Own::MakeVideo { "video" } else { "picture" };
    Ok(Ok((format!("The {kind} is ready, and the user sees it now. You can't see it. Its number is {n}."), meta)))
}

/// Sends a job, with the pictures it needs straight from the browser. If too many wait already, this one waits here.
async fn submit(app: &'static App, c: &mut Live, user: i64, studio: &images::Studio, job: &Job) -> Made<String> {
    let wanted = || job.pictures.iter().map(|p| Embed { id: p.id, text: false, size: p.size, len: files::base64_len(p.size), media: "" });
    let mut pause = 2;
    loop {
        let mut feed = None;
        if !job.pictures.is_empty() {
            feed = Some(match files::fetch(app, c, user, &wanted().collect::<Vec<_>>()).await { Err(Fail::Status(..)) => return Ok(Err(Error::Model("The picture isn't available any more. The user can attach it again.".into()))), f => f? });
        }
        let sent = async {
            let (mut call, mut n) = (studio.submit(app, job).await?, 0);
            let mut out = Out::Send(&mut call, &mut n, &mut feed);
            out.put(&job.head).await?;
            for (i, p) in wanted().enumerate() {
                if i > 0 { out.put(BETWEEN).await? }
                embed(p, &mut out).await?;
            }
            out.put(job.tail).await?;
            if let Some(f) = feed { f.finish() }
            Ok::<_, Stop>(studio.accepted(call).await?)
        };
        match Box::pin(sent).await {
            Ok(Some(id)) => return Ok(Ok(id)),
            Ok(None) => {}
            Err(Stop::Llm(e)) => return Ok(Err(Error::Server(e))),
            Err(e) => return Err(e),
        }
        c.event(&json!({ "progress": {} })).await?;
        pass(c, pause).await?;
        pause = (pause * 2).min(30);
    }
}

async fn pass(c: &mut Live, seconds: u64) -> Result<(), Fail> {
    tokio::select! { _ = c.gone() => Err(Fail::Gone), _ = sleep(Duration::from_secs(seconds)) => Ok(()) }
}

/// Tells the browser how far a job is, until its result has gone there. Returns how many bytes it has.
async fn follow(app: &'static App, c: &mut Live, studio: &images::Studio, id: &str) -> Made<(State, u64)> {
    let (start, mut told, mut heard, mut failures) = (Instant::now(), Value::Null, Instant::now(), 0);
    loop {
        pass(c, if start.elapsed().as_secs() < 15 { 1 } else { 2 }).await?;
        let (state, size) = match Box::pin(read(app, c, studio, id)).await {
            Ok(r) => { failures = 0; r }
            Err(Stop::Llm(e)) => {
                failures += 1;
                // The server forgets jobs when it starts again.
                if failures > PATIENCE || e.detail.starts_with("404") || e.detail.starts_with("410") { return Ok(Err(Error::Server(e))) }
                c.ping().await?;
                continue;
            }
            Err(e) => return Err(e),
        };
        match state.status.as_str() {
            "completed" => match size { Some(n) => return Ok(Ok((state, n))), None => return Ok(Err(Error::Server(client::Error { code: "server_protocol", detail: "the result is empty".into() }))) },
            "queued" | "generating" => {}
            _ => return Ok(Err(Error::Server(client::Error { code: "image_failed", detail: state.problem().into() }))),
        }
        let now = state.progress();
        if now != told { c.event(&json!({ "progress": now })).await?; (told, heard) = (now, Instant::now()) }
        else if heard.elapsed().as_secs() >= 15 { c.ping().await?; heard = Instant::now() }
    }
}

/// Asks about a job once. If it is done, its result goes to the browser.
async fn read(app: &App, c: &mut Live, studio: &images::Studio, id: &str) -> Result<(State, Option<u64>), Stop> {
    let (mut answer, mut out, mut count, mut begun) = (studio.job(app, id).await?, Vec::new(), Count::default(), false);
    while answer.next(&mut out).await? {
        for p in out.drain(..) {
            // An earlier try may have ended in the middle.
            if !std::mem::replace(&mut begun, true) { c.event(&json!({ "piece": null })).await? }
            count.add(&p);
            c.event(&json!({ "piece": p })).await?;
        }
    }
    Ok((answer.state, count.bytes()))
}
