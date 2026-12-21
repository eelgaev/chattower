//! What admins manage: users, groups, settings, LLM servers and tool servers.

use super::*;
use crate::{programs, client, llm, store::Error as Broken, tools::{self, own::Own}};

const USER_LIMITS: i64 = 1 << 50;

pub async fn route(app: &'static App, c: &mut Conn, r: &Request, me: &User, area: &str, rest: [Option<&str>; 3]) -> Done {
    match (r.method, area, rest) {
        (Get, "memory", [None, ..]) => c.reply(&memory()).await,

        (Get, "settings", [None, ..]) => {
            let mut out = serde_json::Map::new();
            for s in SETTINGS { out.insert(s.0.into(), app.store.setting(s.0).await?.unwrap_or_else(|| s.1.into()).into()); }
            // Keys never leave the server. The address for messages often contains one.
            for k in ["search_key", "image_key", "speech_key", "hook_url", "mail_password"] { let key = out.remove(k); out.insert(format!("has_{k}"), key.is_some_and(|k| k != "").into()); }
            out.insert("files_suggested".into(), format!("{}/files", app.data).into());
            out.insert("git_suggested".into(), format!("{}/private/repos", app.data).into());
            c.reply(&out).await
        }
        (Post, "settings", [None, ..]) => {
            let (b, _room) = c.json::<std::collections::BTreeMap<String, String>>(r, 4 * SMALL, Room::Kb(&app.room)).await?;
            for (k, v) in &b {
                let s = SETTINGS.iter().find(|s| s.0 == k).ok_or(Fail::Status(400, "bad_setting"))?;
                if !(s.2)(v) { return Err(Fail::Status(400, "bad_setting")) }
            }
            if b.get("files").is_some_and(|v| v == "1") {
                let path = match b.get("files_path") { Some(p) => p.clone(), None => app.store.setting("files_path").await?.unwrap_or_default() };
                if let Err((code, detail)) = files::check_folder(&path, app.store.some_file().await?.as_deref()) { return c.reply_with(400, "", &json!({ "error": code, "detail": detail })).await }
            } else if b.contains_key("files_path") && !b.contains_key("files") { return Err(Fail::Status(400, "bad_setting")) }
            if b.get("git").is_some_and(|v| v == "1") {
                let path = match b.get("git_path") { Some(p) => p.clone(), None => app.store.setting("git_path").await?.unwrap_or_default() };
                if let Err((code, detail)) = files::check_folder(&path, app.store.some_repo().await?.as_deref()) { return c.reply_with(400, "", &json!({ "error": code, "detail": detail })).await }
            } else if b.contains_key("git_path") && !b.contains_key("git") { return Err(Fail::Status(400, "bad_setting")) }
            let mut b = b;
            if let Err((code, detail)) = mail_settings(app, &mut b).await? { return c.reply_with(400, "", &json!({ "error": code, "detail": detail })).await }
            for (k, v) in &b { app.store.set_setting(k, v).await? }
            if b.contains_key("image_url") { app.store.set_setting("image_can", "").await?; *app.looked.lock().unwrap() = None }
            if b.keys().any(|k| k.starts_with("embed_") || k.starts_with("files")) { app.meaning.changed(true) }
            c.reply(&json!({})).await
        }

        (Get, "users", [None, ..]) => {
            let after = r.param("after").and_then(|a| a.parse().ok()).unwrap_or(0);
            let _room = page(app).await?;
            c.reply(&app.store.users(after, month(now())).await?).await
        }
        (Post, "users", [None, ..]) => {
            #[derive(Deserialize)]
            struct Body { email: String, password: String, #[serde(default)] admin: bool }
            let (b, _turn) = c.json::<Body>(r, SMALL, Room::Place(&app.logins)).await?;
            let email = email(&b.email)?;
            check_password(&b.password)?;
            let hash = auth::hash(b.password).await.map_err(Fail::Internal)?;
            c.reply(&json!({ "id": app.store.create_user(&email, &hash, b.admin).await? })).await
        }
        (Post, "users", [s, None, _]) => {
            #[derive(Deserialize)]
            struct Body { admin: bool, disabled: bool, token_limit: Option<i64>, groups: Vec<i64> }
            let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            if b.token_limit.is_some_and(|l| !(0..=USER_LIMITS).contains(&l)) { return Err(Fail::Status(400, "bad_setting")) }
            if !app.store.update_user(id(s)?, b.admin, b.disabled, b.token_limit, &b.groups).await? { return Err(Fail::Status(409, "last_admin")) }
            c.reply(&json!({})).await
        }
        (Post, "users", [s, Some("password"), None]) => {
            #[derive(Deserialize)]
            struct Body { password: String }
            let (b, _turn) = c.json::<Body>(r, SMALL, Room::Place(&app.logins)).await?;
            check_password(&b.password)?;
            let hash = auth::hash(b.password).await.map_err(Fail::Internal)?;
            if app.store.set_password(id(s)?, &hash, true).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) }
        }
        // For somebody who lost their phone. Their passkeys stay.
        (Delete, "users", [s, Some("two-factor"), None]) => if app.store.totp_off(id(s)?).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) },
        (Delete, "users", [s, None, _]) => {
            let id = id(s)?;
            if id == me.id || !app.store.delete_user(id).await? { return Err(Fail::Status(409, "last_admin")) }
            files::sweep(app).await?;
            c.reply(&json!({})).await
        }

        (Get, "groups", [None, ..]) => { let _room = page(app).await?; c.reply(&app.store.groups().await?).await }
        (Post, "groups", [s, None, _]) => {
            #[derive(Deserialize)]
            struct Body { name: String, #[serde(default)] grants: Vec<String> }
            let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            if b.grants.len() > PAGE || !b.grants.iter().all(|g| g.len() <= 64 && g.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b':')) { return Err(Fail::Status(400, "bad_setting")) }
            let group = match s { Some(_) => id(s)?, None => app.store.create_group(name(&b.name)?).await? };
            if app.store.update_group(group, name(&b.name)?, &b.grants).await? { c.reply(&json!({ "id": group })).await } else { Err(NOT_FOUND) }
        }
        (Delete, "groups", [s, None, _]) => if app.store.delete_group(id(s)?).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) },
        (Post, "search-test", [None, ..]) => {
            let Some(e) = tools::engine(app).await? else { return Err(Fail::Status(400, "search_off")) };
            let _turn = app.lists.acquire().await.map_err(|_| Fail::Gone)?;
            match Box::pin(tools::search(app, &e, "weather", 1000)).await {
                Ok(hits) => c.reply(&json!({ "titles": hits.iter().map(|h| &h.title).collect::<Vec<_>>() })).await,
                Err(e) => c.reply_with(502, "", &json!({ "error": e.code, "detail": e.detail })).await,
            }
        }
        (Post, "image-test", [None, ..]) => {
            let Some(s) = tools::images::studio(app).await? else { return Err(Fail::Status(400, "images_off")) };
            match Box::pin(s.look(app)).await {
                Ok(can) => c.reply(&json!({ "image": can.image.is_some(), "edit": can.edits(), "video": can.video.is_some() })).await,
                Err(e) => c.reply_with(502, "", &json!({ "error": e.code, "detail": e.detail })).await,
            }
        }
        (Post, "hook-test", [None, ..]) => {
            let url = app.store.setting("hook_url").await?.unwrap_or_default();
            if url.is_empty() { return Err(Fail::Status(400, "server_address")) }
            let _turn = app.lists.acquire().await.map_err(|_| Fail::Gone)?;
            match hooks::test(app, &url).await {
                Ok(()) => c.reply(&json!({})).await,
                Err(e) => c.reply_with(502, "", &json!({ "error": e.code, "detail": e.detail })).await,
            }
        }
        // Each language that is switched on: its version, or why it doesn't work. The test fails only if none works.
        (Post, "code-test", [None, ..]) => {
            use tools::code::{self, Language};
            if app.store.setting("code").await?.as_deref() != Some("1") { return Err(Fail::Status(400, "code_off")) }
            let _turn = app.turn(me.id).await;
            let (mut all, mut works, mut last) = (Vec::new(), false, client::Error { code: if cfg!(target_os = "linux") { "code_missing" } else { "sandbox_unsupported" }, detail: String::new() });
            for language in Language::ALL {
                if app.store.setting(&format!("code_{}", language.word())).await?.as_deref() == Some("0") { continue }
                let Some(l) = code::limits(app, language).await? else { all.push(json!({ "language": language.word(), "missing": true })); continue };
                match tokio::time::timeout(Duration::from_secs(60), Box::pin(code::test(&l))).await.unwrap_or_else(|_| client::err("server_timeout", "")) {
                    Ok((version, has)) => {
                        if language == Language::Python { app.store.set_setting("code_has", &has).await?; }
                        works = true;
                        all.push(json!({ "language": language.word(), "version": version, "packages": has }));
                    }
                    Err(e) => { all.push(json!({ "language": language.word(), "error": e.code, "detail": e.detail })); last = e }
                }
            }
            if works { c.reply(&json!({ "languages": all })).await } else { c.reply_with(502, "", &json!({ "error": last.code, "detail": last.detail })).await }
        }
        (Post, "git-test", [None, ..]) => match Box::pin(crate::repos::test()).await {
            Ok(version) => c.reply(&json!({ "version": version })).await,
            Err(e) => c.reply_with(502, "", &json!({ "error": e.code, "detail": e.detail })).await,
        },
        (Post, "speech-test", [None, ..]) => Box::pin(speech::test(app, c)).await,
        (Post, "helper-test", [None, ..]) => Box::pin(helper::test(app, c, me)).await,
        (method, "tool-servers", [s, sub, None]) => Box::pin(tool_servers(app, c, r, (method, s, sub))).await,
        // The tools of the app itself, and whether users are asked before they run.
        (Get, "tool-rules", [None, ..]) => {
            let rules = app.store.tool_rules(None).await?;
            let rule = |name: &str| rules.iter().find(|r| r.0 == name).map(|r| r.1.clone());
            let mut v = vec![json!({ "name": tools::SEARCH, "rule": rule(tools::SEARCH), "asks": false })];
            v.extend(Own::ALL.into_iter().filter(|o| o.ruled()).map(|o| json!({ "name": o.name(), "rule": rule(o.name()), "asks": o.careful() || o.touches_others() })));
            c.reply(&v).await
        }
        (Post, "tool-rules", [None, ..]) => set_rule(app, c, r, None, |name| name == tools::SEARCH || Own::ALL.iter().any(|o| o.ruled() && o.name() == name)).await,
        _ => Err(NOT_FOUND),
    }
}

/// More than these would fill the request of any model with descriptions.
const MAX_TOOL_SERVERS: usize = 20;

async fn tool_servers(app: &'static App, c: &mut Conn, r: &Request, what: (crate::http::Method, Option<&str>, Option<&str>)) -> Done {
    match what {
        (Get, None, _) => {
            let _room = page(app).await?;
            let v: Vec<_> = app.store.tool_servers().await?.into_iter().map(|s| json!({ "id": s.id, "name": s.name, "url": s.url, "has_key": !s.api_key.is_empty(), "error": s.error, "ask": s.ask })).collect();
            c.reply(&v).await
        }
        (Get, s, None) => {
            let _room = page(app).await?;
            let server = app.store.tool_server(id(s)?).await?.ok_or(NOT_FOUND)?;
            let rules = app.store.tool_rules(Some(server.id)).await?;
            let rule = |name: &str| rules.iter().find(|r| r.0 == name).map(|r| r.1.clone());
            let v: Vec<_> = app.store.tool_names(server.id).await?.into_iter()
                .map(|(name, text, reads)| json!({ "rule": rule(&name), "asks": tools::usual(&server.ask, reads) != tools::Usual::Runs, "name": name, "description": text })).collect();
            c.reply(&v).await
        }
        // Whether users are asked before one tool runs. `rule` is `ask`, `allow` or `null` for what the server says.
        (Post, s, Some("rule")) => {
            let server = app.store.tool_server(id(s)?).await?.ok_or(NOT_FOUND)?;
            set_rule(app, c, r, Some(server.id), |_| true).await
        }
        (Post, s, None) => {
            #[derive(Deserialize)]
            struct Body { name: String, url: String, api_key: Option<String>, ask: Option<String> }
            let (b, room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            drop(room);
            let (label, url, key) = (name(&b.name)?, b.url.trim(), b.api_key.as_deref().map(str::trim));
            if url.len() > 300 { return Err(Fail::Status(413, "too_large")) }
            if !tools::valid(url, key.unwrap_or("")) { return Err(Fail::Status(400, "server_address")) }
            let old = match s { Some(_) => Some(app.store.tool_server(id(s)?).await?.ok_or(NOT_FOUND)?), None => None };
            let ask = b.ask.as_deref().unwrap_or(old.as_ref().map_or("changes", |o| &o.ask));
            if !tools::ASK.contains(&ask) { return Err(Fail::Status(400, "bad_setting")) }
            let moved = old.as_ref().is_some_and(|o| o.url != url);
            // A stored key is only ever sent to the address it was entered for.
            let key = key.unwrap_or(old.as_ref().filter(|_| !moved).map_or("", |o| &o.api_key));
            if old.is_none() && app.store.tool_servers().await?.len() >= MAX_TOOL_SERVERS { return Err(Fail::Status(409, "too_many")) }
            let mut n = 1;
            let id = loop {
                let prefix = prefix(label, n);
                let done = match &old {
                    Some(o) => app.store.update_tool_server(o.id, label, &prefix, url, key, ask).await.map(|_| o.id),
                    None => app.store.add_tool_server(label, &prefix, url, key, ask).await,
                };
                match done { Err(Broken::Duplicate) => n += 1, done => break done? }
            };
            // The old tools are not at the new address.
            if moved { app.store.start_tools(id, -1).await? }
            read_tools(app, c, id).await
        }
        (Post, s, Some("refresh")) => read_tools(app, c, id(s)?).await,
        (Delete, s, None) => if app.store.delete_tool_server(id(s)?).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) },
        _ => Err(NOT_FOUND),
    }
}

/// Sets the admin's rule for a tool of a server, or of the app itself, if `known` knows its name.
async fn set_rule(app: &'static App, c: &mut Conn, r: &Request, server: Option<i64>, known: impl Fn(&str) -> bool) -> Done {
    #[derive(Deserialize)]
    struct Body { name: String, rule: Option<String> }
    let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
    if b.name.is_empty() || b.name.len() > 200 || !known(&b.name) { return Err(NOT_FOUND) }
    if b.rule.as_deref().is_some_and(|r| !tools::RULES.contains(&r)) { return Err(Fail::Status(400, "bad_setting")) }
    if b.rule.is_some() && server.is_some() && app.store.tool_rules(server).await?.len() >= 2 * PAGE && app.store.tool_rule(0, server, &b.name).await?.0.is_none() { return Err(Fail::Status(409, "too_many")) }
    app.store.set_tool_rule(server, &b.name, b.rule.as_deref()).await?;
    c.reply(&json!({})).await
}

/// Starts the names that models see, so that tools of different servers stay apart.
fn prefix(name: &str, n: usize) -> String {
    let p = tools::plain(&name.to_lowercase(), 20);
    let p = p.trim_matches('_');
    match (if p.is_empty() { "tools" } else { p }, n) { (p, 1) => p.into(), (p, n) => format!("{p}_{n}") }
}

/// A server that can't be reached now stays set up, so its admin can fix it later.
async fn read_tools(app: &'static App, c: &mut Conn, id: i64) -> Done {
    let s = app.store.tool_server(id).await?.ok_or(NOT_FOUND)?;
    match Box::pin(tools::read(app, &s)).await? {
        Ok(n) => c.reply(&json!({ "id": id, "count": n })).await,
        Err(client::Error { code, detail }) => c.reply(&json!({ "id": id, "problem": code, "detail": detail })).await,
    }
}

/// What the user may switch on and off in a chat.
pub async fn usable_tools(app: &'static App, c: &mut Conn, user: &User) -> Done {
    let _room = page(app).await?;
    let mut v = Vec::new();
    if may(app, user, tools::SEARCH).await? && tools::engine(app).await?.is_some() { v.push(json!({ "what": tools::SEARCH })) }
    let pictures = may(app, user, tools::images::IMAGES).await? && tools::images::studio(app).await?.is_some();
    for s in app.store.tool_servers().await? {
        let what = format!("tools:{}", s.id);
        if may(app, user, &what).await? { v.push(json!({ "what": what, "name": s.name })) }
    }
    if files::storage(app).await?.is_some() { for b in app.store.usable_bases(user).await? { v.push(json!({ "what": format!("base:{}", b.id), "name": b.name })) } }
    if !v.is_empty() { v.push(json!({ "what": "agent" })) }
    if pictures { v.push(json!({ "what": tools::images::IMAGES })) }
    if may(app, user, tools::code::CODE).await? && !tools::code::languages(app).await?.is_empty() { v.push(json!({ "what": tools::code::CODE })) }
    if app.store.remembers(user.id).await? { v.push(json!({ "what": "memory" })) }
    if app.store.has_skills(user.id).await? { v.push(json!({ "what": "skills" })) }
    v.push(json!({ "what": "tasks" }));
    v.push(json!({ "what": "calendar" }));
    c.reply(&v).await
}

/// Messages from the admins that everyone sees above the chats.
fn good_banners(v: &str) -> bool {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Banner { kind: String, text: String }
    serde_json::from_str::<Vec<Banner>>(v).is_ok_and(|b| b.len() <= 5 && b.iter().all(|b| ["info", "warning"].contains(&b.kind.as_str()) && !b.text.trim().is_empty() && b.text.len() <= 2000))
}

/// Checks the mail settings together, as they will be. A password only goes to the server it was typed for.
async fn mail_settings(app: &App, b: &mut std::collections::BTreeMap<String, String>) -> Result<Result<(), (&'static str, String)>, Fail> {
    if !b.keys().any(|k| k.starts_with("mail_") || k == "verify_email") { return Ok(Ok(())) }
    let mut v = std::collections::BTreeMap::new();
    for k in ["mail_host", "mail_port", "mail_security", "mail_user", "mail_password", "mail_from", "mail_site", "verify_email"] {
        let old = app.store.setting(k).await?.unwrap_or_else(|| SETTINGS.iter().find(|s| s.0 == k).map_or("", |s| s.1).into());
        v.insert(k, old);
    }
    if b.get("mail_host").is_some_and(|h| *h != v["mail_host"]) && !b.contains_key("mail_password") { b.insert("mail_password".into(), String::new()); }
    for (k, x) in b.iter() { if let Some(o) = v.get_mut(k.as_str()) { *o = x.clone() } }
    if v["mail_host"].is_empty() {
        return Ok(if v["verify_email"] == "1" { Err(("mail_off", String::new())) } else { Ok(()) });
    }
    let s = crate::mail::Smtp { host: v["mail_host"].clone(), port: v["mail_port"].parse().unwrap_or(0), security: crate::mail::Security::parse(&v["mail_security"]).unwrap_or(crate::mail::Security::StartTls),
        username: v["mail_user"].clone(), password: v["mail_password"].clone(), from: v["mail_from"].clone() };
    if let Err(e) = crate::mail::check(&s) { return Ok(Err((e.code, e.detail))) }
    if v["mail_site"].is_empty() { return Ok(Err(("mail_settings", "the address of this app for links is missing".into()))) }
    Ok(Ok(()))
}

/// Name, default and check of every setting an admin can change.
type Setting = (&'static str, &'static str, fn(&str) -> bool);
const SETTINGS: &[Setting] = &[
    ("sign_up", "0", |v| v == "0" || v == "1"),
    ("token_limit", "0", |v| v.parse::<i64>().is_ok_and(|n| (0..=USER_LIMITS).contains(&n))),
    ("files", "0", |v| v == "0" || v == "1"),
    ("files_path", "", |v| v.len() <= 500 && !v.contains('\0')),
    ("files_max_mb", "20", |v| v.parse::<i64>().is_ok_and(|n| (1..=2000).contains(&n))),
    ("files_user_mb", "1000", |v| v.parse::<i64>().is_ok_and(|n| (0..=1 << 40).contains(&n))),
    ("search_kind", "", |v| ["", "brave", "searxng"].contains(&v)),
    ("search_url", "", |v| v.len() <= 300 && (v.is_empty() || tools::valid(v, ""))),
    // The LLM for small jobs, and which of them it does.
    ("helper_server", "", |v| v.is_empty() || v.parse::<i64>().is_ok()),
    ("helper_model", "", |v| v.len() <= 500),
    ("titles", "0", |v| v == "0" || v == "1"),
    ("follow_ups", "0", |v| v == "0" || v == "1"),
    // The LLM for the search by meaning, and what it wants before a question and before a passage.
    ("embed_server", "", |v| v.is_empty() || v.parse::<i64>().is_ok()),
    ("embed_model", "", |v| v.len() <= 500),
    ("embed_question", "", |v| v.len() <= 500),
    ("embed_passage", "", |v| v.len() <= 500),
    // Whether users can share chats with people who have no account.
    ("public_links", "0", |v| v == "0" || v == "1"),
    // Whether other programs can use the API at /v1 with the keys of users.
    ("api", "0", |v| v == "0" || v == "1"),
    ("banners", "[]", good_banners),
    // Where messages for admins go, and what they are about.
    ("hook_url", "", |v| v.len() <= 1000 && (v.is_empty() || tools::valid(v, ""))),
    ("hook_about", "", |v| v.is_empty() || v.split(',').all(|a| hooks::ABOUT.contains(&a))),
    ("image_url", "", |v| v.len() <= 300 && (v.is_empty() || tools::valid(v, ""))),
    ("image_key", "", |v| v.len() <= 1024 && v.bytes().all(|b| b.is_ascii_graphic())),
    // Whether models may run programs, and how much memory and time each gets.
    ("code", "0", |v| v == "0" || v == "1"),
    ("code_mb", "512", |v| v.parse::<u64>().is_ok_and(|n| (128..=16384).contains(&n))),
    ("code_seconds", "30", |v| v.parse::<u64>().is_ok_and(|n| (1..=300).contains(&n))),
    // Each language can be switched off. Only those that are installed are offered.
    ("code_python", "1", |v| v == "0" || v == "1"),
    ("code_javascript", "1", |v| v == "0" || v == "1"),
    ("code_lua", "1", |v| v == "0" || v == "1"),
    // Git repositories in projects: where they are, how large one and all of a user may be, and whether they may be in the network of this server.
    ("git", "0", |v| v == "0" || v == "1"),
    ("git_path", "", |v| v.len() <= 500 && !v.contains('\0')),
    ("git_mb", "500", |v| v.parse::<i64>().is_ok_and(|n| (1..=1 << 20).contains(&n))),
    ("git_user_mb", "2000", |v| v.parse::<i64>().is_ok_and(|n| (0..=1 << 40).contains(&n))),
    ("git_local", "0", |v| v == "0" || v == "1"),
    ("speech_kind", "", |v| tools::speech::KINDS.contains(&v)),
    ("speech_url", "", |v| v.len() <= 300 && (v.is_empty() || tools::valid(v, ""))),
    // It becomes part of the request as it is.
    ("speech_model", "", |v| v.len() <= 200 && !v.contains(char::is_control)),
    ("speech_key", "", |v| v.len() <= 1024 && v.bytes().all(|b| b.is_ascii_graphic())),
    ("search_key", "", |v| v.len() <= 1024 && v.bytes().all(|b| b.is_ascii_graphic())),
    // New accounts confirm their address first, and only some domains may make one; empty means any.
    ("verify_email", "0", |v| v == "0" || v == "1"),
    ("sign_up_domains", "", |v| v.is_empty() || (v.len() <= 1000 && v.split(' ').all(|d| d.len() <= 253 && d.contains('.') && !d.starts_with('.') && d.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-".contains(&b))))),
    // The mail server for links to reset a password or confirm an address, and the address of this app in them.
    ("mail_host", "", |v| v.len() <= 253 && !v.contains(char::is_whitespace)),
    ("mail_port", "587", |v| v.parse::<u16>().is_ok_and(|p| p > 0)),
    ("mail_security", "starttls", |v| crate::mail::Security::parse(v).is_some()),
    ("mail_user", "", |v| v.len() <= 255 && !v.contains(char::is_control)),
    ("mail_password", "", |v| v.len() <= 255 && !v.contains(char::is_control)),
    ("mail_from", "", |v| v.len() <= 300 && !v.contains(char::is_control)),
    ("mail_site", "", |v| v.is_empty() || (v.len() <= 300 && !v.ends_with('/') && crate::client::Url::parse(v).is_some_and(|u| u.path.is_empty()))),
    // With more tools of servers than this, models get only their names and search for what they need. 0 sends all of them.
    ("tool_search", "20", |v| v.parse::<i64>().is_ok_and(|n| (0..=10_000).contains(&n))),
];

pub async fn servers(app: &'static App, c: &mut Conn, r: &Request, me: &User, rest: [Option<&str>; 3]) -> Done {
    if let (Post, [s, Some("key"), None]) = (r.method, rest) {
        #[derive(Deserialize)]
        struct Body { key: String }
        let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
        let s = app.store.server(id(s)?).await?.filter(|s| programs::is(&s.kind)).ok_or(NOT_FOUND)?;
        if !may(app, me, &format!("server:{}", s.id)).await? { return Err(NOT_FOUND) }
        let key = b.key.trim();
        if !llm::valid(&s.kind, &s.base_url, key) { return Err(Fail::Status(400, "bad_key")) }
        app.store.set_user_key(s.id, me.id, key).await?;
        return c.reply(&json!({})).await;
    }
    if r.method != Get && !me.admin { return Err(Fail::Status(403, "admin_only")) }
    match (r.method, rest) {
        (Get, [None, ..]) => {
            let _room = page(app).await?;
            let mut v = Vec::new();
            for s in app.store.servers().await? {
                if !may(app, me, &format!("server:{}", s.id)).await? { continue }
                // The key never leaves the server, and addresses are for admins only.
                let mut j = if me.admin { json!({ "id": s.id, "name": s.name, "kind": s.kind, "base_url": s.base_url, "has_key": !s.api_key.is_empty(), "default_model": s.default_model, "program": s.program }) } else { json!({ "id": s.id, "name": s.name, "kind": s.kind }) };
                // Where everyone brings their own key, whether this user has.
                if programs::is(&s.kind) { j["own_key"] = app.store.user_key(s.id, me.id).await?.is_some().into() }
                v.push(j);
            }
            c.reply(&v).await
        }
        (Get, [s, Some("models"), None]) => {
            let mut s = app.store.server(id(s)?).await?.ok_or(NOT_FOUND)?;
            if !may(app, me, &format!("server:{}", s.id)).await? { return Err(NOT_FOUND) }
            if !super::chats::own_key(app, me, &mut s).await? { return Err(Fail::Status(400, "own_key_missing")) }
            // Embedding models are not for chats, so lists for chats may leave them out.
            list_models(app, c, me, &s, if r.param("for").as_deref() == Some("vectors") { llm::Use::Vectors } else { llm::Use::Chat }).await
        }
        (Post, [s, None, _]) => {
            #[derive(Deserialize)]
            struct Body { #[serde(default)] name: String, kind: String, base_url: String, api_key: Option<String>, default_model: Option<String>, #[serde(default)] program: String, /// The admin has read what can happen.
                #[serde(default)] accept: bool }
            let (b, room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            drop(room);
            let url = b.base_url.trim();
            let key = b.api_key.as_deref().map(str::trim);
            if url.len() > 300 || b.name.len() > 200 || b.default_model.as_ref().is_some_and(|m| m.len() > 500) { return Err(Fail::Status(413, "too_large")) }
            if !llm::valid(&b.kind, url, key.unwrap_or("")) { return Err(Fail::Status(400, "server_address")) }
            let special = programs::is(&b.kind);
            let program = b.program.trim();
            if special && !program.is_empty() && (!program.starts_with('/') || program.len() > 500 || program.contains('\0')) { return Err(Fail::Status(400, "program_missing")) }
            let label = if b.name.trim().is_empty() { url } else { b.name.trim() };
            // Nobody but its users has a key for it.
            let key = if special { Some("") } else { key };
            let mut now = Server { id: 0, name: label.into(), kind: b.kind, base_url: url.into(), api_key: key.unwrap_or("").into(), default_model: b.default_model, program: if special { program.into() } else { String::new() } };
            match s {
                Some("test") if special => {
                    let _turn = app.programs.acquire().await.map_err(|_| Fail::Gone)?;
                    match Box::pin(programs::test(&now.kind, &now.program)).await {
                        Ok(v) => c.reply(&json!({ "version": v })).await,
                        Err(e) => c.reply_with(502, "", &json!({ "error": e.code, "detail": e.detail })).await,
                    }
                }
                Some("test") => list_models(app, c, me, &now, llm::Use::Chat).await,
                _ if special && !b.accept && !matches!(s, Some(s) if app.store.server(id(Some(s))?).await?.is_some_and(|s| s.kind == now.kind)) => Err(Fail::Status(400, "risk_not_accepted")),
                Some(_) => {
                    now.id = id(s)?;
                    // A stored key is only ever sent to the address it was entered for.
                    let old = app.store.server(now.id).await?.ok_or(NOT_FOUND)?;
                    app.store.update_server(&now, key.is_none() && old.base_url == url).await?;
                    c.reply(&json!({})).await
                }
                None => c.reply(&json!({ "id": app.store.add_server(&now).await? })).await,
            }
        }
        (Post, [s, Some("model"), None]) => {
            let (b, _room) = c.json::<crate::store::ModelSettings>(r, SMALL, Room::Kb(&app.room)).await?;
            if b.model.is_empty() || b.model.len() > 500 || b.context.is_some_and(|n| !(256..=1 << 30).contains(&n)) { return Err(Fail::Status(400, "bad_setting")) }
            let s = app.store.server(id(s)?).await?.ok_or(NOT_FOUND)?;
            app.store.set_model_settings(s.id, &b).await?;
            llm::forget(app, s.id);
            c.reply(&json!({})).await
        }
        (Delete, [s, None, _]) => if app.store.delete_server(id(s)?).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) },
        _ => Err(NOT_FOUND),
    }
}

use crate::store::Server;

async fn list_models(app: &'static App, c: &mut Conn, me: &User, s: &Server, to: llm::Use) -> Done {
    let _turn = app.lists.acquire().await.map_err(|_| Fail::Gone)?;
    let (mut v, mut size) = (Vec::new(), 0);
    let done = llm::models(app, s, to, |name, info| {
        size += name.len() + 150;
        if size <= 24 * 1024 { v.push((name, info)) }
    }).await;
    if let Err(mut e) = done {
        if programs::is(&s.kind) { e = programs::explain(e) }
        return c.reply_with(502, "", &json!({ "error": e.code, "detail": (me.admin || programs::OWN_ACCOUNT.contains(&e.code)).then_some(e.detail) })).await;
    }
    // One model is cheap to ask about in detail; for a long list the chat does it when a model is used.
    if let ([(name, info)], llm::Use::Chat) = (&mut v[..], to) { llm::complete(app, s, name, info).await }
    let fixed = app.store.model_settings(s.id).await?;
    let v: Vec<_> = v.into_iter().map(|(name, mut info)| {
        let own = fixed.iter().find(|f| f.model == name);
        if let Some(f) = own { info.apply(f) }
        json!({ "name": name, "context": info.context, "vision": info.vision, "audio": info.audio, "video": info.video, "tools": info.tools, "thinking": info.thinking, "effort": info.takes_effort(),
            "fixed": own.filter(|_| me.admin).map(|f| json!({ "context": f.context, "vision": f.vision, "audio": f.audio, "video": f.video, "tools": f.tools })) })
    }).collect();
    c.reply(&json!({ "models": v })).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn banners() {
        assert!(good_banners("[]") && good_banners(r#"[{"kind":"warning","text":"Maintenance on Friday"}]"#));
        for bad in ["", "{}", r#"[{"kind":"x","text":"a"}]"#, r#"[{"kind":"info","text":" "}]"#, r#"[{"kind":"info","text":"a","x":1}]"#] { assert!(!good_banners(bad), "{bad}") }
    }
    #[test]
    fn prefixes() {
        for (name, n, want) in [("My Weather!", 1, "my_weather"), ("My Weather", 2, "my_weather_2"), ("מזג אוויר", 1, "tools"), ("מזג", 3, "tools_3")] { assert_eq!(prefix(name, n), want) }
    }
}
