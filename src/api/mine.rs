//! What models remember about a user, and the user's tasks.

use super::*;
use crate::{store::{Task, PAGE}, tools::own};

pub async fn memories(app: &'static App, c: &mut Conn, r: &Request, user: &User, rest: [Option<&str>; 3]) -> Done {
    match (r.method, rest) {
        (Get, [None, ..]) => { let _room = page(app).await?; c.reply(&json!({ "on": app.store.remembers(user.id).await?, "list": app.store.memories(user.id, None).await? })).await }
        (Post, [Some("switch"), None, _]) => {
            #[derive(Deserialize)]
            struct Body { on: bool }
            let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            app.store.set_remembers(user.id, b.on).await?;
            c.reply(&json!({})).await
        }
        (_, [s, None, _]) => change(app, c, r, (user.id, None), s).await,
        _ => Err(NOT_FOUND),
    }
}

/// Changes the memories about a user, or those of a project and its owner. Without `s`, that is a new one, or all of them.
pub async fn change(app: &'static App, c: &mut Conn, r: &Request, (owner, project): (i64, Option<i64>), s: Option<&str>) -> Done {
    match r.method {
        Post => {
            #[derive(Deserialize)]
            struct Body { text: String }
            let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            let t = b.text.trim();
            if t.is_empty() { return Err(Fail::Status(400, "empty")) }
            if t.len() > own::MEMORY { return Err(Fail::Status(413, "too_large")) }
            if s.is_some() { if !app.store.update_memory(owner, project, id(s)?, t).await? { return Err(NOT_FOUND) } }
            else {
                if app.store.memories(owner, project).await?.len() >= PAGE { return Err(Fail::Status(409, "too_many")) }
                app.store.add_memory(owner, project, t).await?;
            }
        }
        Delete => { let one = s.map(|_| id(s)).transpose()?; if !app.store.forget(owner, project, one).await? && one.is_some() { return Err(NOT_FOUND) } }
        _ => return Err(NOT_FOUND),
    }
    c.reply(&json!({})).await
}

pub async fn tasks(app: &'static App, c: &mut Conn, r: &Request, user: &User, rest: [Option<&str>; 3]) -> Done {
    match (r.method, rest) {
        (Get, [None, ..]) => { let _room = page(app).await?; c.reply(&app.store.tasks(user.id, true).await?).await }
        (Post, [s, None, _]) => {
            #[derive(Deserialize)]
            struct Body { title: String, #[serde(default)] notes: String, due: Option<String>, #[serde(default)] done: bool }
            let id = if s.is_some() { id(s)? } else { 0 };
            let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            match own::save(app, user, Task { id, title: b.title, notes: b.notes, due: b.due, done: b.done }).await? {
                Ok(id) => c.reply(&json!({ "id": id })).await,
                Err(own::Refused(code, _)) => Err(Fail::Status(match code { "not_found" => 404, "too_large" => 413, "too_many" => 409, _ => 400 }, code)),
            }
        }
        (Delete, [Some("done"), None, _]) => { app.store.delete_done_tasks(user.id).await?; c.reply(&json!({})).await }
        (Delete, [s, None, _]) => if app.store.delete_task(user.id, id(s)?).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) },
        _ => Err(NOT_FOUND),
    }
}

/// The tools that the user allowed to run without asking them first, and taking that back.
pub async fn allowed_tools(app: &'static App, c: &mut Conn, r: &Request, user: &User, rest: [Option<&str>; 3]) -> Done {
    match (r.method, rest) {
        (Get, [None, ..]) => {
            let _room = page(app).await?;
            let v: Vec<_> = app.store.allowed_tools(user.id).await?.into_iter().map(|(id, server, name)| json!({ "id": id, "server": server, "name": name })).collect();
            c.reply(&v).await
        }
        (Delete, [s, None, _]) => if app.store.unallow_tool(user.id, id(s)?).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) },
        _ => Err(NOT_FOUND),
    }
}
