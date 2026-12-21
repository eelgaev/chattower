//! Chats that people bring along from other apps. The browser reads the export and sends one chat at a time,
//! and a long one in several requests, so that the server never has much of it in memory.

use super::{chats::Answering, *};
use crate::store::Brought;

/// Largest request; the browser stays below it.
const MAX: usize = 64 * 1024;
/// Most pieces of `store::PART` bytes in one chat: about 16 MB.
const MOST_PARTS: i64 = 4000;
/// Longest name of a model.
const MODEL: usize = 200;

#[derive(Deserialize)]
struct Body { /// Only for a new chat.
    #[serde(default)] title: String, messages: Vec<Brought>, /// The chat is complete and goes into the list.
    #[serde(default)] done: bool }

/// `POST /api/import` begins a chat, `POST /api/import/{chat}` goes on with it. Both answer with the chat's id.
pub async fn route(app: &'static App, c: &mut Conn, r: &Request, user: &User, rest: [Option<&str>; 3]) -> Done {
    if r.method != Post || rest[1].is_some() { return Err(NOT_FOUND) }
    let (mut b, _room) = c.json::<Body>(r, MAX, Room::Kb(&app.room)).await?;
    check(&mut b.messages, super::now())?;
    let (chat, new) = match rest[0] {
        None => {
            if b.messages.first().is_none_or(|m| m.role.is_none()) { return Err(Fail::Status(400, "bad_import")) }
            let title: String = b.title.trim().chars().take(100).collect();
            (app.store.start_import(user.id, title.trim()).await?, true)
        }
        // Only one that is being brought in, which is temporary until it is complete.
        s => (app.store.chat(user.id, id(s)?).await?.filter(|c| c.temporary && c.beside.is_none()).ok_or(NOT_FOUND)?.id, false),
    };
    let _claim = Answering::claim(app, chat).ok_or(Fail::Status(409, "already_answering"))?;
    let added = async {
        if app.store.count_parts(chat).await? > MOST_PARTS { return Err(Fail::Status(413, "chat_too_large")) }
        if !app.store.import(chat, &b.messages).await? { return Err(Fail::Status(400, "bad_import")) }
        if b.done && !app.store.end_import(user.id, chat).await? { return Err(Fail::Status(400, "bad_import")) }
        Ok::<_, Fail>(())
    }.await;
    if added.is_err() && new { app.store.delete_chat(user.id, chat).await?; }
    added?;
    c.reply(&json!({ "id": chat })).await
}

/// Only people and models write, and only models think. A new message needs something in it. Times that can't be right are left out.
fn check(pieces: &mut [Brought], now: i64) -> Done {
    let bad = Fail::Status(400, "bad_import");
    for p in pieces {
        match p.role.as_deref() {
            None => p.model = None,
            Some("user") => { if !p.think.is_empty() { return Err(bad) } p.model = None }
            Some("assistant") => {}
            Some(_) => return Err(bad),
        }
        if p.role.is_some() && p.think.trim().is_empty() && p.text.trim().is_empty() { return Err(bad) }
        p.model = p.model.take().map(|m| m.trim().to_owned()).filter(|m| !m.is_empty());
        if p.model.as_ref().is_some_and(|m| m.len() > MODEL || m.contains(char::is_control)) { return Err(bad) }
        p.created = p.created.filter(|t| *t > 0 && *t <= now + 86400);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn piece(role: Option<&str>, think: &str, text: &str) -> Brought { Brought { role: role.map(Into::into), think: think.into(), text: text.into(), ..Default::default() } }
    #[test]
    fn pieces_are_checked() {
        let mut ok = [Brought { model: Some(" gpt-4o ".into()), created: Some(-5), ..piece(Some("assistant"), "hm", "") }, Brought { model: Some("x".into()), created: Some(99), ..piece(None, "", " more") }, Brought { model: Some("y".into()), ..piece(Some("user"), "", "hi") }];
        check(&mut ok, 1000).unwrap();
        assert_eq!((ok[0].model.as_deref(), ok[0].created, ok[1].model.as_deref(), ok[1].created, ok[2].model.as_deref()), (Some("gpt-4o"), None, None, Some(99), None));
        for bad in [piece(Some("system"), "", "x"), piece(Some("user"), "hm", "x"), piece(Some("assistant"), " ", "\n"), Brought { model: Some("a\nb".into()), ..piece(Some("assistant"), "", "x") }, Brought { model: Some("m".repeat(201)), ..piece(Some("assistant"), "", "x") }] {
            assert!(check(&mut [bad.clone()], 1000).is_err(), "{bad:?}");
        }
        let mut late = [Brought { created: Some(1000 + 86401), ..piece(Some("user"), "", "x") }];
        check(&mut late, 1000).unwrap();
        assert_eq!(late[0].created, None);
    }
}
