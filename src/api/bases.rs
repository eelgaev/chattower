//! Knowledge bases: documents that admins collect, and that models can search for the people in some groups.

use super::*;
use crate::{client::Error, store::{Base, Place}, tools::meaning};

/// More than these would fill the requests of small models with descriptions.
const MOST: usize = 50;
/// Longest description, in bytes.
const DESCRIPTION: usize = 1000;

pub async fn route(app: &'static App, c: &mut Conn, r: &Request, user: &User, area: &str, rest: [Option<&str>; 3]) -> Done {
    if area == "meaning" { return search(app, c, r, rest).await }
    match (r.method, rest) {
        (Get, [None, ..]) => {
            let _room = page(app).await?;
            let mut v = Vec::new();
            for b in app.store.bases().await? { v.push(json!({ "id": b.id, "name": b.name, "description": b.description, "groups": app.store.groups_with(&format!("base:{}", b.id)).await?, "count": app.store.count_files(Place::Base(b.id)).await? })) }
            c.reply(&v).await
        }
        (Get, [s, Some("files"), None]) => {
            let (place, _room) = (Place::Base(id(s)?), page(app).await?);
            let skip = r.param("skip").and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
            c.reply(&json!({ "files": app.store.files(place, skip.into(), PAGE).await?, "count": app.store.count_files(place).await? })).await
        }
        (Post, [s, None, _]) => {
            #[derive(Deserialize)]
            struct Body { name: String, #[serde(default)] description: String, #[serde(default)] groups: Vec<i64> }
            let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            let description = b.description.split_whitespace().collect::<Vec<_>>().join(" ");
            if description.len() > DESCRIPTION || b.groups.len() > PAGE { return Err(Fail::Status(413, "too_large")) }
            let id = match s { Some(_) => id(s)?, None if app.store.bases().await?.len() >= MOST => return Err(Fail::Status(409, "too_many")), None => 0 };
            let id = app.store.save_base(&Base { id, name: name(&b.name)?.into(), description }, &b.groups).await?.ok_or(NOT_FOUND)?;
            c.reply(&json!({ "id": id })).await
        }
        (Delete, [s, None, _]) => {
            if !app.store.delete_base(id(s)?).await? { return Err(NOT_FOUND) }
            files::sweep(app).await?;
            c.reply(&json!({})).await
        }
        (Post, [s, Some("files"), None]) => Box::pin(files::upload(app, c, r, user, Place::Base(id(s)?))).await,
        (Delete, [s, Some("files"), Some(file)]) => {
            if !app.store.drop_base_file(id(s)?, file).await? { return Err(NOT_FOUND) }
            files::sweep(app).await?;
            c.reply(&json!({})).await
        }
        _ => Err(NOT_FOUND),
    }
}

/// How far the search by meaning is, and a test of the chosen model.
async fn search(app: &'static App, c: &mut Conn, r: &Request, rest: [Option<&str>; 3]) -> Done {
    // Asking for the name of the model can take a list of all models.
    let model = { let _turn = app.lists.acquire().await.map_err(|_| Fail::Gone)?; Box::pin(meaning::model(app)).await? };
    let failed = |e: Error| json!({ "error": e.code, "detail": e.detail });
    match (r.method, rest) {
        (Get, [None, ..]) => {
            let (m, broken) = match model { Some(Ok(m)) => (m, app.meaning.problem().map(|(code, detail)| Error { code, detail })), Some(Err(e)) => return c.reply(&json!({ "on": true, "problem": failed(e) })).await, None => return c.reply(&json!({ "on": false })).await };
            let (all, done) = app.store.count_indexed(&m.tag).await?;
            c.reply(&json!({ "on": true, "files": all, "done": done, "problem": broken.map(failed) })).await
        }
        (Post, [Some("test"), None, _]) => {
            let Some(m) = model else { return Err(Fail::Status(400, "pick_model")) };
            let _turn = app.lists.acquire().await.map_err(|_| Fail::Gone)?;
            let m = match m { Ok(m) => Box::pin(meaning::test(app, &m)).await, Err(e) => Err(e) };
            match m { Ok(n) => c.reply(&json!({ "numbers": n })).await, Err(e) => c.reply_with(502, "", &failed(e)).await }
        }
        _ => Err(NOT_FOUND),
    }
}
