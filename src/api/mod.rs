//! The app's HTTP API.

mod account;
mod admin;
mod bases;
mod calendar;
mod chats;
mod mine;
mod pictures;
mod helper;
mod import;
mod keys;
mod projects;
mod prompts;
mod shares;
mod speech;
mod sso;
#[cfg(test)]
mod sign_in_tests;

use crate::{repos, assets, auth, files, hooks, http::{Conn, Fail, Method::*, Request, Room, SMALL}, pool, store::{Store, User, PAGE}, App};
use serde::Deserialize;
use serde_json::json;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::{sync::SemaphorePermit, time::sleep};

type Done = Result<(), Fail>;
const SESSION_DAYS: i64 = 30;
const NOT_FOUND: Fail = Fail::Status(404, "not_found");
/// Room taken while a page of results is loaded and sent. It covers the worst case of escaping.
const PAGE_KB: u32 = 64;
/// Wrong passwords in a row for one address that cost nothing more than the time. From then on, each one closes the
/// address for longer: half a minute, twice as long each time, at most 15 minutes. It never closes for good, so
/// nobody can lock out an admin; passkeys, single sign-on and a new password by email still work meanwhile.
const FREE_GUESSES: i64 = 5;
const FIRST_WAIT: i64 = 30;
const LONGEST_WAIT: i64 = 15 * 60;
const WRONG_LOGIN: Fail = Fail::Status(401, "wrong_login");
/// How long a sign-in waits for one of its few places. A flood of them is told to come back instead of filling
/// every connection the server has while it waits in a line without end.
const PLACE_WAIT: Duration = Duration::from_secs(1);
const BUSY: Fail = Fail::Status(429, "server_busy");

pub fn now() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) }

/// The current month in UTC, like 202612.
fn month(at: i64) -> i64 { let (y, m, _) = date(at); y * 100 + m }

/// The current day in UTC, like 2026-12-31.
fn day(at: i64) -> String { let (y, m, d) = date(at); format!("{y}-{m:02}-{d:02}") }

fn date(at: i64) -> (i64, i64, i64) {
    // Days to civil date, by Howard Hinnant.
    let z = at.div_euclid(86400) + 719468;
    let (era, doe) = (z.div_euclid(146097), z.rem_euclid(146097));
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, doy - (153 * mp + 2) / 5 + 1)
}

async fn page(app: &'static App) -> Result<SemaphorePermit<'static>, Fail> { app.room.acquire_many(PAGE_KB).await.map_err(|_| Fail::Gone) }

/// A name typed by a user.
fn name(s: &str) -> Result<&str, Fail> {
    let s = s.trim();
    if s.is_empty() { Err(Fail::Status(400, "empty")) } else if s.len() > 200 { Err(Fail::Status(413, "too_large")) } else { Ok(s) }
}

async fn may(app: &App, user: &User, what: &str) -> Result<bool, Fail> { Ok(user.admin || app.store.may(user.id, what).await?) }

/// What a request leads to that may have to wait in line. Until then it costs only this, and not what it took to get here.
enum Later {
    Reply(Box<(User, crate::store::Chat)>, Option<(String, chats::Answer)>),
    Title(Box<(User, crate::store::Chat)>),
    Follow(Box<(User, crate::store::Chat)>, std::sync::Arc<crate::live::Hub>),
    FollowUps(Box<(User, crate::store::Chat)>),
    Listen(Box<(User, crate::tools::speech::Ear)>, u64),
    Compact(Box<(User, crate::store::Chat)>),
}

pub async fn handle(app: &'static App, c: &mut Conn, r: Request) -> Done {
    // Other programs, with an API key instead of a session.
    if r.path.starts_with("/v1/") { return Box::pin(chats::agents::serve(app, c, r)).await }
    let mut later = None;
    match Box::pin(route(app, c, &r, &mut later)).await {
        // A browser or a program can tell from this when to try again.
        Err(Fail::Status(429, "server_busy")) if !c.started() => return c.reply_with(429, "retry-after: 1\r\n", &json!({ "error": "server_busy" })).await,
        done => done?,
    }
    drop(r);
    match later {
        None => Ok(()),
        Some(Later::Reply(who, answer)) => Box::pin(chats::reply(app, c, who, answer)).await,
        Some(Later::Follow(who, hub)) => Box::pin(chats::follow(app, c, &who.1, hub)).await,
        Some(Later::Title(who)) => Box::pin(helper::title(app, c, &who.0, &who.1)).await,
        Some(Later::FollowUps(who)) => Box::pin(helper::follow_ups(app, c, &who.0, &who.1)).await,
        Some(Later::Listen(who, size)) => Box::pin(speech::listen(app, c, &who.0, &who.1, size)).await,
        Some(Later::Compact(who)) => Box::pin(chats::compact(app, c, who)).await,
    }
}

async fn route(app: &'static App, c: &mut Conn, r: &Request, later: &mut Option<Later>) -> Done {
    // Some services send the browser back with a form from their website. Nothing happens before it was posted again from here.
    if !(r.method == Post && matches!(r.path.as_str(), "/api/sso/callback" | "/api/sso/acs")) { r.check_origin()? }
    let Some(path) = r.path.strip_prefix("/api/") else {
        return if r.method == Get { assets::serve(c, &r.path).await } else { Err(NOT_FOUND) };
    };
    let user = match &r.session { Some(t) => app.store.session_user(&auth::token_hash(t), now()).await?, None => None };
    let mut seg = path.split('/');
    let (area, s1, s2, s3) = (seg.next().unwrap_or(""), seg.next(), seg.next(), seg.next());
    if seg.next().is_some() { return Err(NOT_FOUND) }
    let rest = [s1, s2, s3];

    match (r.method, area, rest) {
        (Get, "status", [None, ..]) => return Box::pin(status(app, c, user)).await,
        (Post, "setup" | "login" | "signup", [None, ..]) => return Box::pin(sign_in(app, c, r, area)).await,
        (Post, "forgot" | "reset" | "verify" | "second" | "passkey", [s1, None, _]) => return Box::pin(account::signed_out(app, c, r, area, s1)).await,
        (Get | Post, "sso", [Some(what), more, None]) => return Box::pin(sso::route(app, c, r, user, what, more)).await,
        (_, "shared", [Some(link), ..]) => return Box::pin(shares::visit(app, c, r, user, link, [s2, s3])).await,
        _ => {}
    }
    let user = user.ok_or(Fail::Status(401, "signed_out"))?;
    match area {
        "logout" if r.method == Post && s1.is_none() => {
            if let Some(t) = &r.session { app.store.delete_session(&auth::token_hash(t)).await? }
            c.reply_with(200, "set-cookie: session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0\r\n", &json!({})).await
        }
        "password" if r.method == Post && s1.is_none() => Box::pin(change_password(app, c, r, &user)).await,
        // Signing in there doesn't work any more. With nothing else left, the user couldn't come back.
        "sso" if r.method == Delete => {
            let (password, at) = app.store.ways_in(user.id).await?;
            if !password && at.len() < 2 { return Err(Fail::Status(409, "sso_last")) }
            if app.store.disconnect_sso(id(s1)?, user.id).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) }
        }
        "sso-servers" if user.admin && s2.is_none() => Box::pin(sso::admin(app, c, r, s1)).await,
        "two-factor" | "passkeys" => Box::pin(account::mine(app, c, r, &user, area, rest)).await,
        "mail-test" if r.method == Post && s1.is_none() => {
            if !user.admin { return Err(Fail::Status(403, "admin_only")) }
            Box::pin(account::mail_test(app, c, &user)).await
        }
        "servers" => Box::pin(admin::servers(app, c, r, &user, rest)).await,
        "tools" if r.method == Get && s1.is_none() => Box::pin(admin::usable_tools(app, c, &user)).await,
        "files" => match (r.method, rest) {
            // A reply asked the browser for files of the chat.
            (Post, [Some(name), None, _]) => Box::pin(files::feed(app, c, r, &user, name)).await,
            (Get, [Some(id), None, _]) => Box::pin(files::download(app, c, &user, id)).await,
            (Delete, [Some(id), None, _]) => {
                if !app.store.drop_file(user.id, id).await? { return Err(NOT_FOUND) }
                files::sweep(app).await?;
                c.reply(&json!({})).await
            }
            _ => Err(NOT_FOUND),
        },
        // A reply asked the browser to do something in the folder that is open there.
        "folder" if r.method == Post && s2.is_none() => Box::pin(files::said(app, c, r, &user, s1.unwrap_or(""))).await,
        "projects" => Box::pin(projects::route(app, c, r, &user, rest)).await,
        "chats" | "search" | "running" => Box::pin(chats::route(app, c, r, user, area, rest, later)).await,
        "import" => Box::pin(import::route(app, c, r, &user, rest)).await,
        "memories" => Box::pin(mine::memories(app, c, r, &user, rest)).await,
        "keys" => Box::pin(keys::mine(app, c, r, &user, rest)).await,
        "api-keys" if user.admin => Box::pin(keys::all(app, c, r, rest)).await,
        "speech" if r.method == Post && s1.is_none() => Box::pin(speech::ask(app, c, r, user, later)).await,
        "calendar" => Box::pin(calendar::route(app, c, r, &user, rest)).await,
        "calendar-servers" if user.admin => Box::pin(calendar::servers(app, c, r, rest)).await,
        "zone" if r.method == Post && s1.is_none() => Box::pin(calendar::zone(app, c, r, &user)).await,
        "tasks" => Box::pin(mine::tasks(app, c, r, &user, rest)).await,
        "allowed-tools" => Box::pin(mine::allowed_tools(app, c, r, &user, rest)).await,
        "prompts" | "skills" => Box::pin(prompts::route(app, c, r, &user, area == "skills", rest)).await,
        "bases" | "meaning" if user.admin => Box::pin(bases::route(app, c, r, &user, area, rest)).await,
        "users" | "sso-servers" | "calendar-servers" | "groups" | "bases" | "meaning" | "settings" | "memory" | "tool-servers" | "tool-rules" | "search-test" | "image-test" | "code-test" | "speech-test" | "hook-test" | "helper-test" | "git-test" => {
            if !user.admin { return Err(Fail::Status(403, "admin_only")) }
            Box::pin(admin::route(app, c, r, &user, area, rest)).await
        }
        _ => Err(NOT_FOUND),
    }
}

/// Deletes what nobody needs any more. Runs every hour.
pub async fn tidy(app: &'static App) -> Done {
    loop {
        let old = app.store.old_temporary(now() - 86400).await?;
        if old.is_empty() { break }
        for (user, chat) in old { app.store.delete_chat(user, chat).await?; }
    }
    repos::sweep(app).await?;
    files::sweep(app).await
}

fn id(s: Option<&str>) -> Result<i64, Fail> { s.and_then(|s| s.parse().ok()).ok_or(NOT_FOUND) }

async fn status(app: &'static App, c: &mut Conn, user: Option<User>) -> Done {
    let setup = !app.store.has_users().await?;
    let sign_up = app.store.setting("sign_up").await?.is_some_and(|v| v == "1");
    let user = match user {
        Some(u) => {
            let may: Vec<String> = app.store.grants_of(u.id).await?.into_iter().filter(|w| !w.contains(':')).collect();
            let banners: serde_json::Value = app.store.setting("banners").await?.and_then(|b| serde_json::from_str(&b).ok()).unwrap_or(json!([]));
            // Largest file for a project in bytes, or 0 if the user can't store any.
            let max = files::storage(app).await?.filter(|_| u.admin || may.iter().any(|w| w == "files")).map_or(0, |s| s.max);
            let (password, connected) = app.store.ways_in(u.id).await?;
            let two_factor = app.store.auth_of(u.id).await?.is_some_and(|a| !a.totp.is_empty());
            let backup_codes = if two_factor { app.store.backup_codes_left(u.id).await? } else { 0 };
            Some(json!({ "id": u.id, "two_factor": two_factor, "backup_codes": backup_codes, "password": password, "connected": connected, "email": u.email, "admin": u.admin, "may": may, "files": max, "git": (u.admin || may.iter().any(|w| w == "git")) && repos::storage(app).await?.is_some(), "banners": banners, "speech": speech::usable(app, &u).await?,
                "share": if !u.admin && !may.iter().any(|w| w == "share") { "" } else if shares::public(app).await? { "public" } else { "users" },
                "zone": app.store.zone(u.id).await?, "titles": helper::llm(app, "titles").await?.is_some(), "follow_ups": helper::llm(app, "follow_ups").await?.is_some() }))
        }
        None => None,
    };
    let sso: Vec<_> = app.store.sso_servers().await?.into_iter().map(|s| json!({ "id": s.id, "name": s.name, "kind": s.kind })).collect();
    let forgot = account::smtp(app).await?.is_some();
    c.reply(&json!({ "setup": setup, "sign_up": sign_up, "forgot": forgot, "sso": sso, "user": user })).await
}

/// Exactly one @, as for sending email: with two, the part after the last one could pass the list of domains
/// for sign-ups while mail goes somewhere else.
fn email(s: &str) -> Result<String, Fail> {
    let e = s.trim().to_lowercase();
    let ok = e.len() <= 254 && !e.contains(char::is_whitespace) && e.split_once('@').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('@'));
    if ok { Ok(e) } else { Err(Fail::Status(400, "bad_email")) }
}

fn check_password(p: &str) -> Done {
    if p.len() > auth::MAX_PASSWORD { return Err(Fail::Status(400, "password_too_long")) }
    if p.chars().count() < 8 { return Err(Fail::Status(400, "password_too_short")) }
    Ok(())
}

/// Whose wrong passwords these are: the address that was typed, whether it has an account or not, so that the
/// answers don't tell which addresses have one. Only a hash is kept.
pub(super) fn guesser(email: &str) -> String { auth::token_hash(&format!("password\n{email}")) }

/// Passwords for this address aren't checked now. Waiting costs nothing: no password is hashed, and no place is taken.
async fn closed(app: &App, who: &str) -> Result<Option<i64>, Fail> { let s = app.store.password_wait(who).await? - now(); Ok((s > 0).then_some(s)) }

/// One of the few places for signing in: they share the processor with chats, as hashing passwords takes much of it.
async fn login_place(app: &'static App) -> Result<SemaphorePermit<'static>, Fail> {
    match tokio::time::timeout(PLACE_WAIT, app.logins.acquire()).await { Ok(p) => p.map_err(|_| Fail::Gone), Err(_) => Err(BUSY) }
}

/// The body of a request for signing in, and a place for it. A small body has arrived before it waits for a place,
/// so somebody who never sends it can't keep one. A larger one takes its place first, so that only a few at a time
/// hold room for theirs.
async fn login_json<T: serde::de::DeserializeOwned>(app: &'static App, c: &mut Conn, r: &Request, max: usize) -> Result<(T, SemaphorePermit<'static>, SemaphorePermit<'static>), Fail> {
    if r.body_len() <= SMALL {
        let (b, room) = c.json::<T>(r, max, Room::Kb(&app.room)).await?;
        Ok((b, room, login_place(app).await?))
    } else {
        let place = login_place(app).await?;
        let (b, room) = c.json::<T>(r, max, Room::Kb(&app.room)).await?;
        Ok((b, room, place))
    }
}

async fn come_back(c: &mut Conn, seconds: i64, error: &str) -> Done { c.reply_with(429, &format!("retry-after: {seconds}\r\n"), &json!({ "error": error })).await }

async fn sign_in(app: &'static App, c: &mut Conn, r: &Request, how: &str) -> Done {
    #[derive(Deserialize)]
    struct Body { email: String, password: String }
    let (b, room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
    // What stays is small, so the room for reading it is given back before waiting for anything.
    let too_long = b.password.len() > auth::MAX_PASSWORD || b.email.len() > 320;
    drop(room);
    let user = if how == "login" {
        if too_long { return Err(WRONG_LOGIN) }
        let email = b.email.trim().to_lowercase();
        let who = guesser(&email);
        if let Some(s) = closed(app, &who).await? { return come_back(c, s, "too_many_passwords").await }
        // Sign-ins have their own few places, so strangers can't use up the processor that chats need.
        let turn = login_place(app).await?;
        // Others may have guessed while this one waited for its place.
        if let Some(s) = closed(app, &who).await? { drop(turn); return come_back(c, s, "too_many_passwords").await }
        let (id, hash) = app.store.password_of(&email).await?.unzip();
        // Who only signs in somewhere else has none.
        let hash = hash.filter(|h| !h.is_empty());
        if !auth::verify(b.password, hash).await {
            // The place is given back first: the wait slows down the guesser, not everybody else.
            drop(turn);
            app.store.password_failed(&who, FREE_GUESSES, FIRST_WAIT, LONGEST_WAIT).await?;
            sleep(Duration::from_millis(500)).await;
            return Err(WRONG_LOGIN);
        }
        drop(turn);
        app.store.password_passed(&who).await?;
        let id = id.ok_or(WRONG_LOGIN)?;
        return Box::pin(account::after_password(app, c, r, id)).await;
    } else {
        if too_long { return Err(Fail::Status(400, if b.password.len() > auth::MAX_PASSWORD { "password_too_long" } else { "bad_email" })) }
        let _turn = login_place(app).await?;
        let open = if how == "setup" { !app.store.has_users().await? } else { app.store.setting("sign_up").await?.is_some_and(|v| v == "1") && app.store.has_users().await? };
        if !open { return Err(if how == "setup" { Fail::Status(409, "already_set_up") } else { Fail::Status(403, "sign_up_closed") }) }
        let email = email(&b.email)?;
        check_password(&b.password)?;
        if how == "setup" {
            let hash = auth::hash(b.password).await.map_err(Fail::Internal)?;
            app.store.create_first_admin(&email, &hash).await?.ok_or(Fail::Status(409, "already_set_up"))?
        } else {
            let domains = app.store.setting("sign_up_domains").await?.unwrap_or_default();
            let domain = email.rsplit('@').next().unwrap_or("");
            if !domains.is_empty() && !domains.split(' ').any(|d| d == domain) { return Err(Fail::Status(403, "domain_not_allowed")) }
            let verify = app.store.setting("verify_email").await?.is_some_and(|v| v == "1");
            if verify && account::smtp(app).await?.is_none() { return Err(Fail::Status(503, "mail_off")) }
            let hash = auth::hash(b.password).await.map_err(Fail::Internal)?;
            let id = app.store.sign_up(&email, &hash, verify).await?;
            hooks::joined(app, &email).await?;
            if verify {
                drop(_turn);
                c.reply(&json!({ "verify": true })).await?;
                return Box::pin(account::send_link(app, c, id, &email, account::Link::Verify)).await;
            }
            id
        }
    };
    start_session(app, c, r, user).await
}

async fn start_session(app: &'static App, c: &mut Conn, r: &Request, user: i64) -> Done {
    let cookie = new_session(app, r.https, user).await?;
    c.reply_with(200, &cookie, &json!({})).await
}

/// The header that signs the browser in.
async fn new_session(app: &'static App, https: bool, user: i64) -> Result<String, Fail> {
    let token = auth::new_token();
    app.store.create_session(&auth::token_hash(&token), user, now() + SESSION_DAYS * 86400).await?;
    let secure = if https { "; Secure" } else { "" };
    Ok(format!("set-cookie: session={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{secure}\r\n", SESSION_DAYS * 86400))
}

async fn change_password(app: &'static App, c: &mut Conn, r: &Request, user: &User) -> Done {
    #[derive(Deserialize)]
    struct Body { old: String, new: String }
    const WRONG: Fail = Fail::Status(400, "wrong_password");
    let (b, room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
    check_password(&b.new)?;
    if b.old.len() > auth::MAX_PASSWORD { return Err(WRONG) }
    drop(room);
    // Somebody who found a browser that is still signed in gets no more guesses here than at signing in.
    let who = guesser(&user.email);
    if let Some(s) = closed(app, &who).await? { return come_back(c, s, "too_many_passwords").await }
    let turn = login_place(app).await?;
    if let Some(s) = closed(app, &who).await? { drop(turn); return come_back(c, s, "too_many_passwords").await }
    let hash = app.store.password_of(&user.email).await?.map(|p| p.1).filter(|h| !h.is_empty());
    if !auth::verify(b.old, hash).await {
        drop(turn);
        app.store.password_failed(&who, FREE_GUESSES, FIRST_WAIT, LONGEST_WAIT).await?;
        sleep(Duration::from_millis(500)).await;
        return Err(WRONG);
    }
    app.store.password_passed(&who).await?;
    let hash = auth::hash(b.new).await.map_err(Fail::Internal)?;
    app.store.set_password(user.id, &hash, false).await?;
    start_session(app, c, r, user.id).await
}

fn memory() -> serde_json::Value {
    json!({ "pool_kb": pool::used_kb(), "pool_peak_kb": pool::peak_kb(), "pool_size_kb": pool::size_kb(), "sqlite_peak_kb": Store::peak_kb() })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn months() {
        for (at, m) in [(0, 197001), (951782400, 200002), (951868800, 200003), (1798761599, 202612), (1798761600, 202701)] { assert_eq!(month(at), m) }
        for (at, d) in [(0, "1970-01-01"), (951782400, "2000-02-29"), (1798761599, "2026-12-31")] { assert_eq!(day(at), d) }
    }
    #[test]
    fn emails() {
        assert_eq!(email(" A@B.c ").unwrap(), "a@b.c");
        for bad in ["", "a", "@", "a@", "a b@c", "x@evil.example@corp.example", "a@@b.c", "@a@b"] { assert!(email(bad).is_err(), "{bad}") }
    }
}
