//! Small jobs next to the chats, done by the LLM that an admin chose for them: titles and follow-up questions.

use super::*;
use crate::{client::{self, Error}, llm::{self, Event}, store::{Chat, Log, Part, Server}};
use tokio::time::timeout;

const TITLE: &str = "Write a title for the chat below: at most 6 words, in the language of the chat, without quotes. Answer with the title only.";
const FOLLOW_UPS: &str = "Suggest 3 short things the user could ask or say next in the chat below, in its language and from the user's point of view. Write each in its own line, without numbers or quotes, and nothing else.";
/// Longest answer that is read, in bytes.
const MAX_ANSWER: usize = 2000;

/// The LLM for one of the jobs, if an admin switched it on.
pub async fn llm(app: &App, job: &str) -> Result<Option<Server>, Fail> {
    if app.store.setting(job).await?.as_deref() != Some("1") { return Ok(None) }
    match app.store.setting("helper_server").await?.and_then(|s| s.parse().ok()) { Some(id) => Ok(app.store.server(id).await?.filter(|s| !crate::programs::is(&s.kind))), None => Ok(None) }
}

pub async fn title(app: &'static App, c: &mut Conn, user: &User, chat: &Chat) -> Done {
    if chat.titled || chat.temporary { return c.reply(&json!({ "title": null })).await }
    let _slot = chats::slot(app, c).await?;
    Box::pin(find_title(app, c, user, chat)).await
}

async fn find_title(app: &'static App, c: &mut Conn, user: &User, chat: &Chat) -> Done {
    let nothing = json!({ "title": null });
    if chats::used_up(app, user).await? { return c.reply(&nothing).await }
    let Some(server) = llm(app, "titles").await? else { return c.reply(&nothing).await };
    let text = excerpt(app, chat.log(), 0, 1500).await?;
    if text.is_empty() { return c.reply(&nothing).await }
    match ask(app, c, user, &server, TITLE, &text).await? {
        Ok(answer) => {
            let title = lines(&answer, 1, 80).pop();
            if let Some(t) = &title { app.store.auto_title(chat.id, t).await?; }
            c.reply(&json!({ "title": title })).await
        }
        Err(e) => refuse(c, user, e).await,
    }
}

pub async fn follow_ups(app: &'static App, c: &mut Conn, user: &User, chat: &Chat) -> Done {
    let _slot = chats::slot(app, c).await?;
    Box::pin(find_follow_ups(app, c, user, chat)).await
}

async fn find_follow_ups(app: &'static App, c: &mut Conn, user: &User, chat: &Chat) -> Done {
    let nothing = json!({ "questions": [] });
    if chats::used_up(app, user).await? { return c.reply(&nothing).await }
    let Some(server) = llm(app, "follow_ups").await? else { return c.reply(&nothing).await };
    let Some(question) = app.store.last_question(chat.log()).await? else { return c.reply(&nothing).await };
    let text = excerpt(app, chat.log(), question, 3000).await?;
    match ask(app, c, user, &server, FOLLOW_UPS, &text).await? {
        Ok(answer) => c.reply(&json!({ "questions": lines(&answer, 3, 200) })).await,
        Err(e) => refuse(c, user, e).await,
    }
}

/// Lets an admin see what the chosen LLM makes of an example.
pub async fn test(app: &'static App, c: &mut Conn, me: &User) -> Done {
    let server = match app.store.setting("helper_server").await?.and_then(|s| s.parse().ok()) { Some(id) => app.store.server(id).await?.filter(|s| !crate::programs::is(&s.kind)), None => None };
    let Some(server) = server else { return Err(Fail::Status(400, "pick_model")) };
    let _slot = chats::slot(app, c).await?;
    match ask(app, c, me, &server, TITLE, "User: How do I keep basil alive in winter?\n\nAssistant: Give it at least six hours of light, and water it only when the soil is dry.").await? {
        Ok(answer) => match lines(&answer, 1, 80).pop() { Some(t) => c.reply(&json!({ "title": t })).await, None => refuse(c, me, Error { code: "llm_empty", detail: String::new() }).await },
        Err(e) => refuse(c, me, e).await,
    }
}

async fn refuse(c: &mut Conn, user: &User, e: Error) -> Done { c.reply_with(502, "", &json!({ "error": e.code, "detail": user.admin.then_some(e.detail) })).await }

/// The beginning of a question and of its reply, without thinking and tools.
async fn excerpt(app: &'static App, log: Log, from: i64, each: usize) -> Result<String, Fail> {
    let (mut w, mut out, mut left) = (chats::Walk::new(log, from, i64::MAX), String::new(), 0);
    let mut seen: Vec<i64> = Vec::new();
    loop {
        let (parts, _room) = w.next(app).await?;
        if parts.is_empty() { return Ok(out) }
        for p in &parts {
            if seen.last() != Some(&p.message_id) {
                if seen.len() == 2 { return Ok(out) }
                seen.push(p.message_id);
                out += if p.role == "user" { "\n\nUser: " } else { "\n\nAssistant: " };
                left = each;
            }
            if p.kind != "text" && p.kind != "file" { continue }
            let end = (0..=p.body.len().min(left)).rev().find(|i| p.body.is_char_boundary(*i)).unwrap_or(0);
            out += &p.body[..end];
            left -= end;
            // On to the next message.
            if end < p.body.len() { w.at = (p.message_id, i64::MAX); break }
        }
    }
}

/// The first few lines of an answer, without the marks that models like to put around them.
fn lines(answer: &str, count: usize, longest: usize) -> Vec<String> {
    // Some servers leave the thinking in the text.
    let text = answer.rsplit("</think>").next().unwrap_or("").replace("**", "");
    text.lines().map(|l| {
        let l = l.trim();
        let n = l.trim_start_matches(|c: char| c.is_ascii_digit());
        let l = if n.len() < l.len() { n.strip_prefix(['.', ')']).unwrap_or(l) } else { l };
        l.trim_matches(|c: char| c.is_whitespace() || "-*•#\"“”„`".contains(c)).chars().take(longest).collect::<String>()
    }).filter(|l| !l.is_empty()).take(count).collect()
}

/// Asks for something short. Whoever calls this has a place, like a chat.
async fn ask(app: &'static App, c: &Conn, user: &User, server: &Server, order: &str, text: &str) -> Result<client::Result<String>, Fail> {
    let work = async {
        let model = app.store.setting("helper_model").await?.filter(|m| !m.is_empty());
        let late = || Err(Error { code: "server_timeout", detail: String::new() });
        let (answer, tokens) = timeout(Duration::from_secs(90), Box::pin(answer(app, user, server, model.as_deref(), order, text))).await.unwrap_or((late(), 0));
        chats::count(app, user, tokens).await?;
        Ok(answer)
    };
    tokio::select! { a = work => a, _ = c.gone() => Err(Fail::Gone) }
}

/// The answer, and the tokens it took.
async fn answer(app: &App, user: &User, server: &Server, model: Option<&str>, order: &str, text: &str) -> (client::Result<String>, i64) {
    let mut tokens = 0;
    let done = async {
        let Some((model, mut info)) = llm::find(app, server, model).await? else { return client::err("pick_model", "") };
        // Nobody needs deep thoughts about a title.
        info.adaptive = false;
        let mut effort = if info.effort.or(info.thinking) == Some(true) { "off" } else { "" };
        loop {
            let req = llm::Request::new(&server.kind, &model, &info, user.id, "", false, effort);
            let mut body = format!("{}{}", req.head, req.middle);
            let mut enc = req.encoder(&server.kind, &info, 0, false);
            enc.part(&Part { message_id: 1, seq: 0, role: "user".into(), server_id: None, model: None, kind: "text".into(), meta: Some("{}".into()), body: format!("{order}\n{text}") }, &mut body);
            enc.finish(&mut body);
            body += req.tail;
            let mut call = llm::start(app, server, "POST", false, &req.path, body.len()).await?;
            call.write(body.as_bytes()).await?;
            let mut r = call.response().await?;
            match r.check().await {
                Err(e) if !effort.is_empty() && llm::refuses_effort(&e) => { effort = ""; continue }
                other => other?,
            }
            let (mut events, mut found, mut out, mut written) = (llm::Events::new(&server.kind), Vec::new(), String::new(), 0);
            let (mut input, mut output) = (None, None);
            loop {
                let more = r.read(&mut events.buf).await?;
                if !more { events.buf.push(b'\n') }
                let parsed = events.take(&mut found);
                let mut done = !more;
                for e in found.drain(..) {
                    match e {
                        Event::Text(t) => { written += t.len(); out += &t }
                        Event::Think(t) => written += t.len(),
                        Event::Tokens { input: i, output: o } => (input, output) = (i.or(input), o.or(output)),
                        Event::Done => done = true,
                        _ => {}
                    }
                }
                tokens = input.unwrap_or(body.len() as i64 / 4) + output.unwrap_or(written as i64 / 4);
                // Thinking inside of the text can be long, and only its end matters.
                if out.len() > MAX_ANSWER { match out.rfind("</think>") { Some(n) => { out.drain(..n); } None if out.trim_start().starts_with("<think>") => { let n = (out.len() - 20..out.len()).find(|i| out.is_char_boundary(*i)).unwrap_or(0); out.replace_range(7..n, "") } None => done = true } }
                parsed?;
                if done { return Ok(out) }
            }
        }
    }.await;
    (done, tokens)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn answers_are_cleaned() {
        assert_eq!(lines("<think>\nhm\n</think>\n\n\"**Basil** in Winter\"\nmore", 1, 80), ["Basil in Winter"]);
        assert_eq!(lines("1. What about mint?\n2) Why six hours?\n\n- 3 pots or 4?\n4. x", 3, 200), ["What about mint?", "Why six hours?", "3 pots or 4?"]);
        assert_eq!(lines("בזיליקום בחורף", 1, 5), ["בזילי"]);
        assert!(lines(" \n**\n", 3, 9).is_empty());
    }
}
