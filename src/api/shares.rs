//! Links to chats, for other users or for everyone, and what people say about them.

use super::{chats::{history, Answering, Turns}, *};
use crate::store::{Chat, Comment, Shared};
use serde_json::Value;

/// Longest comment, in bytes.
const COMMENT: usize = 2000;
const MAX_COMMENTS: i64 = 1000;

/// Whether the admin lets people without an account open links.
pub async fn public(app: &App) -> Result<bool, Fail> { Ok(app.store.setting("public_links").await?.is_some_and(|v| v == "1")) }

/// The link to a chat of the user.
pub async fn own(app: &'static App, c: &mut Conn, r: &Request, user: &User, chat: &Chat) -> Done {
    match r.method {
        Get => {}
        Post => {
            #[derive(Deserialize)]
            struct Body { public: bool, #[serde(default)] newest: bool }
            if !may(app, user, "share").await? { return Err(Fail::Status(403, "share_off")) }
            if chat.temporary { return Err(Fail::Status(400, "share_temporary")) }
            let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            if b.public && !public(app).await? { return Err(Fail::Status(403, "public_off")) }
            // Nobody gets to see half a reply.
            let _claim = Answering::claim(app, chat.id).ok_or(Fail::Status(409, "already_answering"))?;
            app.store.save_share(chat.id, &auth::new_token(), b.public, b.newest).await?;
        }
        Delete => app.store.delete_share(chat.id).await?,
    }
    c.reply(&app.store.share(chat.id).await?).await
}

/// Someone opens a link. Comments are only for people with an account, who also see each other's addresses.
pub async fn visit(app: &'static App, c: &mut Conn, r: &Request, user: Option<User>, link: &str, rest: [Option<&str>; 2]) -> Done {
    let s = app.store.shared(link).await?;
    // Without an account, a wrong link looks like one that is only for users.
    let open = match &s { Some(s) => s.public && public(app).await?, None => false };
    if user.is_none() && !open { return Err(Fail::Status(401, "signed_out")) }
    let s = s.ok_or(NOT_FOUND)?;
    // Who loses the permission has no more links either.
    if !may(app, &s.owner, "share").await? { return Err(NOT_FOUND) }
    match (r.method, rest, &user) {
        (Get, [None, _], _) => c.reply(&json!({ "title": s.title, "by": user.as_ref().map(|_| &s.owner.email), "mine": user.as_ref().is_some_and(|u| u.id == s.owner.id) })).await,
        (Get, [Some("messages"), None], Some(_)) => history(app, c, s.chat.into(), s.upto, true, None).await,
        (Get, [Some("messages"), None], None) => {
            // People without an account share few places. Who doesn't take a page in time loses the connection.
            let turns = Turns::first(&app.strangers).await?;
            c.patience = Duration::from_secs(10);
            history(app, c, s.chat.into(), s.upto, true, Some(turns)).await
        }
        (_, [Some("comments"), id], Some(u)) => comments(app, c, r, u, &s, link, id).await,
        _ => Err(NOT_FOUND),
    }
}

async fn comments(app: &'static App, c: &mut Conn, r: &Request, user: &User, s: &Shared, link: &str, number: Option<&str>) -> Done {
    let any = user.admin || user.id == s.owner.id;
    match (r.method, number) {
        (Get, None) => {
            c.stream("application/json").await?;
            let (mut after, mut first) = (0, true);
            loop {
                let _room = page(app).await?;
                let list = app.store.comments(link, after).await?;
                let Some(last) = list.last() else { break };
                after = last.id;
                let mut out = String::new();
                for Comment { id, message_id, user_id, email, text, created } in &list {
                    out += if first { "[" } else { "," };
                    first = false;
                    out += &json!({ "id": id, "message": message_id, "by": email, "text": text, "at": created, "can_delete": any || *user_id == user.id }).to_string();
                }
                c.write(out.as_bytes()).await?;
            }
            c.write(if first { b"[]" } else { b"]" }).await
        }
        (Post, None) => {
            #[derive(Deserialize)]
            struct Body { message: i64, text: String }
            let (b, _room) = c.json::<Body>(r, 2 * SMALL, Room::Kb(&app.room)).await?;
            let text = b.text.trim();
            if text.is_empty() { return Err(Fail::Status(400, "empty")) }
            if text.len() > COMMENT { return Err(Fail::Status(413, "too_large")) }
            if app.store.count_comments(link).await? >= MAX_COMMENTS { return Err(Fail::Status(409, "too_many")) }
            let id = app.store.add_comment(link, b.message, user.id, text).await?.ok_or(NOT_FOUND)?;
            c.reply(&json!({ "id": id })).await
        }
        (Delete, Some(_)) => if app.store.delete_comment(link, id(number)?, (!any).then_some(user.id)).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) },
        _ => Err(NOT_FOUND),
    }
}

/// The web pages among the sources of a tool's result. Files are nobody else's business, and neither is what was read.
pub(super) fn pages(meta: Option<&str>) -> Option<String> {
    let meta: Value = serde_json::from_str(meta?).ok()?;
    let web = |s: &&Value| s["url"].as_str().is_some_and(|u| u.starts_with("https://") || u.starts_with("http://"));
    let all: Vec<Value> = meta["sources"].as_array()?.iter().filter(web).map(|s| if s["code"] == true { json!({ "n": s["n"], "title": s["title"], "url": s["url"], "code": true }) } else { json!({ "n": s["n"], "title": s["title"], "url": s["url"] }) }).collect();
    (!all.is_empty()).then(|| json!({ "sources": all }).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_web_pages_leave() {
        let meta = json!({ "id": "x", "sources": [{ "n": 1, "title": "Page", "url": "https://a.example/", "text": "secret" }, { "n": 2, "title": "plan.pdf", "url": "/api/files/abc", "text": "secret" }] }).to_string();
        assert_eq!(pages(Some(&meta)).unwrap(), r#"{"sources":[{"n":1,"title":"Page","url":"https://a.example/"}]}"#);
        for none in [None, Some("{}"), Some(r#"{"sources":[{"n":1,"title":"a","url":"/api/files/b"}]}"#)] { assert_eq!(pages(none), None) }
    }
}
