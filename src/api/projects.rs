//! Projects: chats that belong together, with instructions and files that are for all of them.

use super::*;
use crate::{repos::{self, Storage, To}, store::{Access, File, Memory, Repo, Who}};

/// Longest instructions, in bytes. They are part of every request.
const INSTRUCTIONS: usize = 8000;

pub async fn route(app: &'static App, c: &mut Conn, r: &Request, user: &User, rest: [Option<&str>; 3]) -> Done {
    #[derive(Deserialize)]
    struct Body { name: String, instructions: Option<String> }
    #[derive(serde::Serialize)]
    struct Whole { id: i64, name: String, instructions: String, files: Vec<File>, notes: Vec<Memory>, mine: bool, changes: bool, shared: bool }
    // What this user may do in the project: use it, or also change it.
    let enter = async |s: Option<&str>, change: bool| { let a = app.store.access(user.id, id(s)?).await?.ok_or(NOT_FOUND)?; if change && !a.changes { Err(Fail::Status(403, "not_yours")) } else { Ok(a) } };
    match (r.method, rest) {
        (Get, [None, ..]) => { let _room = page(app).await?; c.reply(&app.store.projects(user.id).await?).await }
        (Get, [s, None, _]) => {
            let (a, _room) = (enter(s, false).await?, page(app).await?);
            let (name, instructions) = app.store.project(a.owner, a.project).await?.ok_or(NOT_FOUND)?;
            let files = if files::storage(app).await?.is_some() { app.store.files(a.place(), 0, PAGE).await? } else { Vec::new() };
            let notes = app.store.memories(a.owner, Some(a.project)).await?;
            c.reply(&Whole { id: a.project, name, instructions, files, notes, mine: a.owner == user.id, changes: a.changes, shared: a.shared }).await
        }
        (Post, [s, None, _]) => {
            let (b, _room) = c.json::<Body>(r, 2 * INSTRUCTIONS + SMALL, Room::Kb(&app.room)).await?;
            let (name, text) = (name(&b.name)?, b.instructions.as_deref().map(str::trim));
            if text.is_some_and(|t| t.len() > INSTRUCTIONS) { return Err(Fail::Status(413, "instructions_too_long")) }
            let id = match s {
                None => app.store.create_project(user.id, name, text.unwrap_or("")).await?,
                Some(_) => { let a = enter(s, true).await?; if !app.store.change_project(a.owner, a.project, name, text).await? { return Err(NOT_FOUND) } a.project }
            };
            c.reply(&json!({ "id": id })).await
        }
        (Delete, [s, None, _]) => {
            if !app.store.delete_project(user.id, id(s)?).await? { return Err(NOT_FOUND) }
            repos::sweep(app).await?;
            files::sweep(app).await?;
            c.reply(&json!({})).await
        }
        (Post, [s, Some("files"), None]) => Box::pin(files::upload(app, c, r, user, enter(s, true).await?.place())).await,
        // What its new chats begin with.
        (Post, [s, Some("model"), None]) => {
            let a = enter(s, true).await?;
            let (b, _room) = c.json::<chats::Choice>(r, SMALL, Room::Kb(&app.room)).await?;
            b.check(app, user).await?;
            app.store.set_project_model(a.project, b.server_id, b.model.as_deref()).await?;
            c.reply(&json!({})).await
        }
        (Post, [s, Some("bases"), None]) => {
            #[derive(Deserialize)]
            struct Body { bases: Option<Vec<i64>> }
            let a = enter(s, true).await?;
            let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            if b.bases.as_ref().is_some_and(|b| b.len() > PAGE) { return Err(Fail::Status(400, "bad_setting")) }
            app.store.set_project_bases(a.project, b.bases.as_deref()).await?;
            c.reply(&json!({})).await
        }
        (Post | Delete, [s, Some("notes"), one]) => { let a = enter(s, true).await?; mine::change(app, c, r, (a.owner, Some(a.project)), one).await }
        (_, [s, Some("people"), one]) => { let a = enter(s, false).await?; Box::pin(people(app, c, r, user, a, one)).await }
        (_, [s, Some(what @ ("repos" | "refs" | "switch")), sub]) => {
            if !may(app, user, repos::GIT).await? { return Err(Fail::Status(403, "git_off")) }
            let (a, st) = (enter(s, r.method != Get).await?, repos::storage(app).await?.ok_or(Fail::Status(403, "git_off"))?);
            Box::pin(git(app, c, r, (user, &a, &st), what, sub)).await
        }
        _ => Err(NOT_FOUND),
    }
}

/// Who works in a project: its owner decides, and others can leave.
async fn people(app: &'static App, c: &mut Conn, r: &Request, user: &User, a: Access, one: Option<&str>) -> Done {
    #[derive(Deserialize)]
    struct Body { /// The email address of a person, as it is written in their account.
        email: Option<String>, group: Option<i64>, #[serde(default)] changes: bool }
    if a.owner != user.id {
        // Someone who is in it as a part of a group can't get out alone.
        if (r.method, one) != (Delete, Some("me")) { return Err(Fail::Status(403, "not_yours")) }
        return if app.store.unshare_project(a.project, Who::User(user.id)).await? { c.reply(&json!({})).await } else { Err(Fail::Status(409, "by_group")) }
    }
    match (r.method, one) {
        (Get, None) => {
            let _room = page(app).await?;
            let (people, groups) = app.store.members(a.project).await?;
            let offer: Vec<_> = if may(app, user, "share").await? { app.store.own_groups(user).await?.into_iter().map(|g| json!({ "id": g.id, "name": g.name })).collect() } else { Vec::new() };
            c.reply(&json!({ "people": people, "groups": groups, "offer": offer })).await
        }
        (Post, None) => {
            let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            if !may(app, user, "share").await? { return Err(Fail::Status(403, "share_off")) }
            let who = match (&b.email, b.group) {
                (Some(e), _) => match app.store.password_of(&e.trim().to_lowercase()).await? { Some((id, _)) if id != user.id => Who::User(id), _ => return Err(Fail::Status(404, "no_such_person")) },
                (None, Some(g)) if app.store.own_groups(user).await?.iter().any(|o| o.id == g) || app.store.members(a.project).await?.1.iter().any(|m| m.id == g) => Who::Group(g),
                _ => return Err(NOT_FOUND),
            };
            if !app.store.share_project(a.project, who, b.changes).await? { return Err(Fail::Status(409, "too_many")) }
            c.reply(&json!({})).await
        }
        // `u5` is a person and `g3` a group.
        (Delete, Some(s)) => {
            let who = match s.split_at_checked(1) { Some(("u", i)) => Who::User(id(Some(i))?), Some(("g", i)) => Who::Group(id(Some(i))?), _ => return Err(NOT_FOUND) };
            if !app.store.unshare_project(a.project, who).await? { return Err(NOT_FOUND) }
            c.reply(&json!({})).await
        }
        _ => Err(NOT_FOUND),
    }
}

/// A repository as its user sees it. `loading` is how many bytes have arrived.
fn shown(app: &App, user: &User, r: &Repo) -> serde_json::Value {
    let mut v = json!(r);
    // What exactly went wrong may say something about this computer and its network.
    if !user.admin { v["error"] = r.error.split(' ').next().into() }
    v["has_secret"] = (!r.secret.is_empty()).into();
    if let Some(n) = app.repos.loading(&r.id) { v["loading"] = n.into() }
    v
}

/// Most names in one answer.
const NAMES: usize = 60;

async fn git(app: &'static App, c: &mut Conn, r: &Request, (user, a, st): (&User, &Access, &Storage), what: &str, sub: Option<&str>) -> Done {
    let (owner, project) = (a.owner, a.project);
    #[derive(Deserialize)]
    struct New { url: String, #[serde(default)] user: String, #[serde(default)] token: String }
    #[derive(Deserialize)]
    struct Switch { /// The full name of a branch or tag. Without it, everything gets its newest version.
        to: Option<String>, /// Only this one.
        repo: Option<String> }
    let secret = |name: &str, token: &str| {
        let (name, token) = (name.trim(), token.trim());
        // It becomes a header.
        if token.len() > 1000 || name.len() > 200 || name.contains(':') || (name.to_owned() + token).contains(|c: char| c.is_control()) { return Err(Fail::Status(400, "bad_key")) }
        Ok(if token.is_empty() { String::new() } else { format!("{}:{token}", if name.is_empty() { "oauth2" } else { name }) })
    };
    match (r.method, what, sub) {
        (Get, "repos", None) => { let _room = page(app).await?; c.reply(&app.store.repos(owner, project).await?.iter().map(|r| shown(app, user, r)).collect::<Vec<_>>()).await }
        (Post, "repos", None) => {
            let (b, room) = c.json::<New>(r, SMALL, Room::Kb(&app.room)).await?;
            drop(room);
            let (url, name) = repos::address(&b.url).ok_or(Fail::Status(400, "git_address"))?;
            match repos::add(app, owner, project, url, name, secret(&b.user, &b.token)?).await? { Ok(r) => c.reply(&shown(app, user, &r)).await, Err("not_found") => Err(NOT_FOUND), Err(e) => Err(Fail::Status(409, e)) }
        }
        (Post, "repos", Some(id)) => {
            #[derive(Deserialize)]
            struct Key { #[serde(default)] user: String, token: String }
            let (b, room) = c.json::<Key>(r, SMALL, Room::Kb(&app.room)).await?;
            drop(room);
            let mut one = app.store.repo(owner, project, id).await?.ok_or(NOT_FOUND)?;
            one.secret = secret(&b.user, &b.token)?;
            app.store.set_repo_secret(&one.id, &one.secret).await?;
            repos::begin(app, owner, &one.id, To::Newest);
            c.reply(&json!({})).await
        }
        (Delete, "repos", Some(id)) => {
            let one = app.store.repo(owner, project, id).await?.ok_or(NOT_FOUND)?;
            app.store.drop_repo(&one.id).await?;
            repos::sweep(app).await?;
            c.reply(&json!({})).await
        }
        (Post, "switch", None) => {
            let (b, _room) = c.json::<Switch>(r, SMALL, Room::Kb(&app.room)).await?;
            let mut stay = Vec::new();
            for one in app.store.repos(owner, project).await?.into_iter().filter(|r| b.repo.as_ref().is_none_or(|i| *i == r.id)) {
                let to = match &b.to { None => To::Newest, Some(t) => match repos::find(st, &one, t).await { Some(full) if full == one.at => continue, Some(full) => To::Switch(full), None => { stay.push(one.name); continue } } };
                if !repos::begin(app, owner, &one.id, to) { stay.push(one.name) }
            }
            c.reply(&json!({ "stay": stay })).await
        }
        // Branches and tags of one repository or of all, each with how many have it.
        (Get, "refs", None) => {
            let (q, only) = (r.param("q").unwrap_or_default().trim().to_lowercase(), r.param("repo"));
            let all: Vec<Repo> = app.store.repos(owner, project).await?.into_iter().filter(|r| only.as_ref().is_none_or(|i| *i == r.id)).collect();
            let old: Vec<String> = all.iter().filter(|r| !r.at.is_empty() && repos::old_names(st, r)).map(|r| r.id.clone()).collect();
            for one in all.iter().filter(|r| old.contains(&r.id)) { repos::begin(app, owner, &one.id, To::Names); }
            // New branches should be there, but nobody waits long for a server that is down.
            let _ = tokio::time::timeout(Duration::from_secs(5), app.repos.idle(&old)).await;
            let _room = page(app).await?;
            let (mut found, mut more) = (Vec::<(String, usize)>::new(), false);
            for one in &all {
                repos::names(st, one, |n| {
                    if !repos::short(n).to_lowercase().contains(&q) { return true }
                    match found.iter().position(|f| f.0 == n) { Some(i) => found[i].1 += 1, None if found.len() < NAMES => found.push((n.into(), 1)), None => more = true }
                    true
                }).await;
            }
            // Exact hits, then what most repositories have, and branches before tags.
            found.sort_by_key(|(n, count)| (repos::short(n).to_lowercase() != q, std::cmp::Reverse(*count), n.starts_with("refs/tags/")));
            c.reply(&json!({ "refs": found.iter().map(|(n, count)| json!({ "name": n, "count": count })).collect::<Vec<_>>(), "more": more, "of": all.len() })).await
        }
        _ => Err(NOT_FOUND),
    }
}
