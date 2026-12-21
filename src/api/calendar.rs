//! The calendar page, and the calendar servers that an admin allows.

use super::*;
use crate::{calendar::{self, Stop, Which}, client::Url, ical::{self, Fields, Ics, Repeat, Window}, store::Calendar};

/// After about this many bytes, the browser has to ask for the rest.
const ANSWER: usize = 32 * 1024;
/// Longest body: everything an event may have, where every letter may need an escape.
const EVENT: usize = 24 * 1024;

/// The browser gets the code, and admins also what the server said.
async fn refuse(c: &mut Conn, user: &User, s: Stop) -> Done {
    match s {
        Stop::Store(e) => Err(e.into()),
        Stop::Code(code) => Err(Fail::Status(match code { "not_found" => 404, "too_large" => 413, "too_many" => 409, "calendar_refused" => 403, _ => 400 }, code)),
        Stop::Server(e) => c.reply_with(if e.code == "calendar_changed" { 409 } else { 502 }, "", &json!({ "error": e.code, "detail": (user.admin && e.code != "calendar_changed").then_some(e.detail) })).await,
    }
}
/// Waits for a server, and at the end says what was done.
async fn tell<T: serde::Serialize>(c: &mut Conn, user: &User, done: Result<T, Stop>) -> Done { match done { Ok(v) => c.reply(&v).await, Err(s) => refuse(c, user, s).await } }

pub async fn route(app: &'static App, c: &mut Conn, r: &Request, user: &User, rest: [Option<&str>; 3]) -> Done {
    match (r.method, rest) {
        (Get, [None, ..]) => month(app, c, r, user).await,
        (Post, [Some("sync"), None, _]) => {
            let all = calendar::sync(app, user.id, r.param("now").is_some(), Duration::from_secs(20)).await?;
            c.reply(&all).await
        }
        (Get, [Some("events"), s, None]) => {
            let _room = page(app).await?;
            let e = app.store.event(user.id, id(s)?).await?.ok_or(NOT_FOUND)?;
            let d = Ics::parse(&e.ics, &app.store.zone(user.id).await?).and_then(|i| i.details(r.param("at").as_deref())).ok_or(NOT_FOUND)?;
            c.reply(&json!({ "calendar": e.calendar, "event": d })).await
        }
        (Post, [Some("events"), s, None]) => {
            #[derive(Deserialize)]
            struct Body { calendar: Option<i64>, at: Option<String>, #[serde(default)] only: bool, title: String, #[serde(default)] place: String, #[serde(default)] notes: String, start: String, end: String, repeat: Option<String>, interval: Option<i64>, #[serde(default)] days: Vec<String>, until: Option<String> }
            let which = s.map(|_| id(s)).transpose()?;
            let (b, room) = c.json::<Body>(r, EVENT, Room::Kb(&app.room)).await?;
            drop(room);
            let repeat = b.repeat.as_deref().map(|w| Repeat::read(w, b.interval, &b.days, b.until.as_deref())).transpose().map_err(|e| Fail::Status(400, e))?;
            let f = Fields { title: b.title, place: b.place, notes: b.notes, start: b.start, end: b.end, repeat };
            let done = match which { Some(id) => Box::pin(calendar::change(app, user.id, &Which { id, key: b.at }, b.only, &f)).await, None => Box::pin(calendar::add(app, user.id, b.calendar, &f)).await };
            tell(c, user, done.map(|id| json!({ "id": id }))).await
        }
        (Delete, [Some("events"), s, None]) => {
            let done = Box::pin(calendar::delete(app, user.id, &Which { id: id(s)?, key: r.param("at") })).await;
            tell(c, user, done.map(|()| json!({}))).await
        }
        (Post, [Some("accounts"), None, _]) => {
            #[derive(Deserialize)]
            struct Body { server: i64, username: String, password: String }
            let (b, room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            drop(room);
            let name = name(&b.username)?;
            if b.password.is_empty() { return Err(Fail::Status(400, "empty")) }
            if b.password.len() > 1000 { return Err(Fail::Status(413, "too_large")) }
            let done = Box::pin(calendar::connect(app, user.id, b.server, name, &b.password)).await;
            tell(c, user, done.map(|id| json!({ "id": id }))).await
        }
        (Delete, [Some("accounts"), s, None]) => if app.store.delete_calendar_account(user.id, id(s)?).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) },
        (Post, [Some("calendars"), s, None]) => {
            #[derive(Deserialize)]
            struct Body { name: Option<String>, color: Option<String>, hidden: Option<bool> }
            let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            let mut v = match s {
                Some(_) => app.store.calendar(user.id, id(s)?).await?.ok_or(NOT_FOUND)?,
                None => {
                    if app.store.calendars(user.id).await?.len() >= 100 { return Err(Fail::Status(409, "too_many")) }
                    Calendar { writable: true, color: calendar::COLORS[0].into(), ..Calendar::default() }
                }
            };
            if let Some(h) = b.hidden { v.hidden = h }
            // The others get both from their server.
            if v.account.is_none() {
                if let Some(n) = &b.name { v.name = name(n)?.into() } else if v.id == 0 { return Err(Fail::Status(400, "empty")) }
                if let Some(c) = b.color { if !calendar::good_color(&c) { return Err(Fail::Status(400, "bad_setting")) } v.color = c }
            }
            let id = app.store.save_calendar(user.id, &v).await?;
            c.reply(&json!({ "id": id })).await
        }
        (Delete, [Some("calendars"), s, None]) => {
            let v = app.store.calendar(user.id, id(s)?).await?.filter(|v| v.account.is_none()).ok_or(NOT_FOUND)?;
            app.store.delete_calendar(user.id, v.id).await?;
            c.reply(&json!({})).await
        }
        _ => Err(NOT_FOUND),
    }
}

/// The events between two days. `next` is where to go on if there are too many for one answer.
async fn month(app: &'static App, c: &mut Conn, r: &Request, user: &User) -> Done {
    let day = |n: &str| r.param(n).and_then(|d| ical::day(&d)).ok_or(Fail::Status(400, "bad_time"));
    let (from, to) = (day("from")?, day("to")?);
    if to < from || ical::later(from, 100).is_none_or(|l| to > l) { return Err(Fail::Status(400, "bad_time")) }
    let (mut calendar, mut after) = match r.param("after") { None => (0, 0), Some(a) => a.split_once('.').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))).ok_or(Fail::Status(400, "bad_setting"))? };
    let _room = page(app).await?;
    let zone = app.store.zone(user.id).await?;
    let window = Window::new(from, to, &ical::zone(&zone).unwrap_or(ical::UTC));
    let all = app.store.calendars(user.id).await?;
    let (mut events, mut bytes, mut next) = (Vec::new(), 0, None);
    'all: for v in &all {
        if v.hidden || v.id < calendar { continue }
        if v.id != calendar { (calendar, after) = (v.id, 0) }
        while let Some(e) = app.store.next_event(calendar, window.wide(), after).await? {
            // Titles and places come cut to `ical::TITLE` already.
            for f in Ics::parse(&e.ics, &zone).map_or(vec![], |i| i.found(&window)) {
                // An answer holds all times of an event. One with very many long ones loses the rest, rather than fill the memory.
                if bytes > 4 * ANSWER { break }
                bytes += f.title.len() + f.place.len() + 150;
                events.push(json!({ "id": e.id, "calendar": calendar, "at": f }));
            }
            after = e.id;
            if bytes > ANSWER { next = Some(format!("{calendar}.{after}")); break 'all }
        }
    }
    let mut large = 0;
    for v in all.iter().filter(|v| v.account.is_some()) { large += app.store.count_events(v.id).await?.1 }
    let servers = app.store.calendar_servers().await?;
    c.reply(&json!({ "zone": zone, "calendars": all, "accounts": app.store.calendar_accounts(user.id).await?, "servers": servers, "events": events, "next": next, "large": large })).await
}

/// Only admins choose the servers, so nobody else can make this app call an address of their choice.
pub async fn servers(app: &'static App, c: &mut Conn, r: &Request, rest: [Option<&str>; 3]) -> Done {
    match (r.method, rest) {
        (Get, [None, ..]) => { let v: Vec<_> = app.store.calendar_servers().await?.into_iter().map(|s| json!({ "id": s.id, "name": s.name, "url": s.address })).collect(); c.reply(&v).await }
        (Post, [None, ..]) => {
            #[derive(Deserialize)]
            struct Body { name: String, url: String }
            let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            let (label, url) = (name(&b.name)?, Url::parse(&b.url).ok_or(Fail::Status(400, "server_address"))?.to_string());
            if url.len() > 300 { return Err(Fail::Status(413, "too_large")) }
            if app.store.calendar_servers().await?.len() >= 50 { return Err(Fail::Status(409, "too_many")) }
            let id = app.store.add_calendar_server(label, &url).await?;
            c.reply(&json!({ "id": id })).await
        }
        (Delete, [s, None, _]) => if app.store.delete_calendar_server(id(s)?).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) },
        _ => Err(NOT_FOUND),
    }
}

/// Every browser knows the zone of its user.
pub async fn zone(app: &'static App, c: &mut Conn, r: &Request, user: &User) -> Done {
    #[derive(Deserialize)]
    struct Body { zone: String }
    let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
    if b.zone.len() > 64 || ical::zone(&b.zone).is_none() { return Err(Fail::Status(400, "bad_setting")) }
    app.store.set_zone(user.id, &b.zone).await?;
    c.reply(&json!({})).await
}
