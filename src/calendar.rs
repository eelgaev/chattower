//! The calendars of users. Some are only here, others come from a CalDAV server and are kept in step with it:
//! they are read again when somebody looks, and every change goes to the server first.

use crate::{auth, caldav::{self, Login}, client::{self, Url}, ical::{self, Fields, Ics}, store::{Calendar, CalendarAccount, Error as Broken, Event}, App};
use std::{collections::{HashMap, HashSet}, sync::Mutex, time::Duration};
use tokio::{sync::SemaphorePermit, time::Instant};

/// What was read this short ago is good enough.
const FRESH: Duration = Duration::from_secs(300);
/// More events don't fit into one calendar.
const MOST: usize = 4000;
/// In bytes: the addresses that one pass collects, before it reads those events.
const ONCE: usize = 24 * 1024;
/// How many events are read with one request.
const BATCH: usize = 25;

#[derive(Default)]
pub struct State { read: Mutex<HashMap<i64, Instant>>, busy: Mutex<HashSet<i64>> }

#[derive(Debug)]
pub enum Stop { /** A code for the browser. */ Code(&'static str), Server(client::Error), Store(Broken) }
impl From<client::Error> for Stop { fn from(e: client::Error) -> Self { Stop::Server(e) } }
impl From<Broken> for Stop { fn from(e: Broken) -> Self { Stop::Store(e) } }

/// `more` is whether there is more to read, because time was up.
#[derive(Default, Clone, Copy, serde::Serialize)]
pub struct Synced { pub changed: bool, pub more: bool }

fn login(a: &CalendarAccount) -> Login<'_> { Login { username: &a.username, secret: &a.secret } }
fn address(s: &str) -> client::Result<Url> { Url::parse(s).ok_or(client::Error { code: "server_address", detail: s.into() }) }
/// Changes whenever the event or its version does.
fn mark(url: &str, etag: &str) -> i64 { i64::from_str_radix(&auth::token_hash(&format!("{url}\0{etag}"))[..15], 16).unwrap_or(0) }

/// Reads what changed on the servers of this user, for about as long as `time`. Problems are noted at the account.
pub async fn sync(app: &App, user: i64, force: bool, time: Duration) -> Result<Synced, Broken> {
    let (until, mut all) = (Instant::now() + time, Synced::default());
    for a in app.store.calendar_accounts(user).await? {
        if !force && app.calendars.read.lock().unwrap().get(&a.id).is_some_and(|t| t.elapsed() < FRESH) { continue }
        if !app.calendars.busy.lock().unwrap().insert(a.id) { continue }
        let _busy = Busy(app, a.id);
        let Ok(_turn) = app.lists.acquire().await else { break };
        let error = match Box::pin(account(app, user, &a, until, &mut all.changed)).await {
            Err(Stop::Store(e)) => return Err(e),
            Ok(true) => { all.more = true; continue }
            Ok(false) => "",
            Err(Stop::Code(c)) => c,
            Err(Stop::Server(e)) => { eprintln!("error: calendar server {}: {}: {}", a.server, e.code, e.detail.lines().next().unwrap_or("")); e.code }
        };
        {
            let mut read = app.calendars.read.lock().unwrap();
            read.retain(|_, t| t.elapsed() < FRESH);
            read.insert(a.id, Instant::now());
        }
        if error != a.error { app.store.set_calendar_error(a.id, error).await?; all.changed = true }
    }
    Ok(all)
}

/// Two at once would add everything twice.
struct Busy<'a>(&'a App, i64);
impl Drop for Busy<'_> { fn drop(&mut self) { self.0.calendars.busy.lock().unwrap().remove(&self.1); } }

/// Returns whether there is more.
async fn account(app: &App, user: i64, a: &CalendarAccount, until: Instant, changed: &mut bool) -> Result<bool, Stop> {
    let there = caldav::calendars(app, &login(a), &address(&a.home)?).await?;
    let mut here: Vec<Calendar> = app.store.calendars(user).await?.into_iter().filter(|c| c.account == Some(a.id)).collect();
    for (n, t) in there.into_iter().enumerate() {
        let old = here.iter().position(|c| c.url == t.href).map(|i| here.swap_remove(i));
        let color = match t.color.get(..7) { Some(c) if good_color(c) => c.to_ascii_lowercase(), _ => old.as_ref().map_or_else(|| COLORS[n % COLORS.len()].into(), |o| o.color.clone()) };
        let name = if t.name.is_empty() { t.href.trim_end_matches('/').rsplit('/').next().unwrap_or("").into() } else { t.name.chars().take(100).collect() };
        // The version is noted when everything is here.
        let mut c = Calendar { name, color, writable: t.writable(), ..old.clone().unwrap_or_else(|| Calendar { account: Some(a.id), url: t.href.clone(), ..Calendar::default() }) };
        if old.as_ref() != Some(&c) { c.id = app.store.save_calendar(user, &c).await?; *changed = true }
        if !t.version.is_empty() && t.version == c.version { continue }
        if events(app, a, &c, until, changed).await? { return Ok(true) }
        // It may have been hidden while this took its time.
        let Some(now) = app.store.calendar(user, c.id).await? else { continue };
        if now.version != t.version { app.store.save_calendar(user, &Calendar { version: t.version, ..now }).await?; }
    }
    for c in here { app.store.delete_calendar(user, c.id).await?; *changed = true }
    Ok(false)
}

pub const COLORS: [&str; 6] = ["#3b82f6", "#16a34a", "#ea580c", "#9333ea", "#db2777", "#0891b2"];
pub fn good_color(c: &str) -> bool { c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit()) }

/// Reads the events that are new or different, and drops those that are gone. Returns whether there is more.
async fn events(app: &App, a: &CalendarAccount, c: &Calendar, until: Instant, changed: &mut bool) -> Result<bool, Stop> {
    let (login, at) = (login(a), address(&c.url)?);
    let from = ical::stamp(now() - 366 * 86400);
    loop {
        let known = app.store.event_marks(c.id).await?;
        let (mut seen, mut whole, mut cut) = (vec![false; known.len()], true, false);
        let (mut new, mut bytes, mut count) = (Vec::<String>::new(), 0, 0);
        let mut items = caldav::list(app, &login, &at, &from).await?;
        while let Some(some) = items.next().await? {
            for i in some {
                whole &= !i.cut();
                if i.etag.is_empty() || i.href.is_empty() { continue }
                count += 1;
                if let Ok(n) = known.binary_search(&mark(&i.href, &i.etag)) { seen[n] = true; continue }
                if count > MOST { continue }
                bytes += i.href.len() + 24;
                if bytes <= ONCE { new.push(i.href) } else { cut = true }
            }
        }
        drop(items);
        let gone: Vec<i64> = known.into_iter().zip(seen).filter(|k| !k.1).map(|k| k.0).collect();
        let mut got = 0;
        for some in new.chunks(BATCH) {
            if Instant::now() > until { return Ok(true) }
            got += read(app, &login, &at, c.id, some).await?;
        }
        *changed |= got > 0 || !gone.is_empty();
        // The old versions of those that were just read have new marks now, so they stay.
        if whole { app.store.drop_events(c.id, &gone).await? }
        if !cut || got == 0 { return Ok(false) }
    }
}

/// Reads some events and saves them. Returns how many there were.
async fn read(app: &App, login: &Login<'_>, at: &Url, calendar: i64, hrefs: &[String]) -> Result<usize, Stop> {
    let (mut items, mut got) = (caldav::get(app, login, at, hrefs).await?, 0);
    while let Some(some) = items.next().await? {
        for i in some {
            if i.data.is_none() && !i.long { continue }
            let mut e = Event { calendar, mark: mark(&i.href, &i.etag), url: i.href, etag: i.etag, first: 0, last: Some(i64::MIN), ..Event::default() };
            // What can't be read is remembered too, so that it isn't read again and again.
            if let Some((ics, (first, last))) = i.data.and_then(|d| { let b = Ics::parse(&d, "UTC")?.bounds()?; Some((d, b)) }) { (e.ics, e.first, e.last) = (ics, first, last) }
            app.store.save_event(&e).await?;
            got += 1;
        }
    }
    Ok(got)
}

pub fn now() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) }

/// Signs in at a server and remembers it.
pub async fn connect(app: &App, user: i64, server: i64, username: &str, secret: &str) -> Result<i64, Stop> {
    let s = app.store.calendar_server(server).await?.ok_or(Stop::Code("not_found"))?;
    if app.store.calendar_accounts(user).await?.len() >= 10 { return Err(Stop::Code("too_many")) }
    let Ok(_turn) = app.lists.acquire().await else { return Err(Stop::Code("internal")) };
    let home = caldav::home(app, &Login { username, secret }, &address(&s.address)?).await?;
    Ok(app.store.add_calendar_account(user, server, username, secret, &home.to_string()).await?)
}

/// One time of an event, or without `key` the event with all its times.
#[derive(Debug, PartialEq, Clone)]
pub struct Which { pub id: i64, pub key: Option<String> }

fn check(f: &Fields) -> Result<(), Stop> {
    if f.title.trim().is_empty() { return Err(Stop::Code("empty")) }
    if f.title.len() > 500 || f.place.len() > 1000 || f.notes.len() > 8000 { Err(Stop::Code("too_large")) } else { Ok(()) }
}

/// Memory for a change: for a text of the size of a page, or also for a connection if the user has servers.
/// Nobody who calls this may hold a part of `room`.
async fn turn(app: &App, user: i64) -> Result<SemaphorePermit<'_>, Stop> {
    let turn = if app.store.calendar_accounts(user).await?.is_empty() { app.room.acquire_many(64).await } else { app.lists.acquire().await };
    turn.map_err(|_| Stop::Code("internal"))
}

/// Adds an event to a calendar, or the first one that takes it.
pub async fn add(app: &App, user: i64, calendar: Option<i64>, f: &Fields) -> Result<i64, Stop> {
    check(f)?;
    let _turn = turn(app, user).await?;
    let all = app.store.calendars(user).await?;
    let c = match calendar { Some(id) => Some(all.into_iter().find(|c| c.id == id).ok_or(Stop::Code("not_found"))?), None => all.into_iter().find(|c| c.writable && !c.hidden) };
    let c = match c { Some(c) => c, None => {
        let mut c = Calendar { color: COLORS[0].into(), writable: true, ..Calendar::default() };
        c.id = app.store.save_calendar(user, &c).await?;
        c
    } };
    if app.store.count_events(c.id).await?.0 as usize >= MOST { return Err(Stop::Code("too_many")) }
    let uid = auth::hex(&auth::random::<16>());
    let ics = Ics::new(f, &uid, &app.store.zone(user).await?, now()).map_err(Stop::Code)?;
    let url = if c.account.is_some() { format!("{}/{uid}.ics", c.url.trim_end_matches('/')) } else { uid };
    // Servers name events without themselves.
    let url = Url::parse(&url).map_or(url, |u| u.path);
    put(app, user, &c, Event { calendar: c.id, url, ..Event::default() }, &ics).await
}

/// Changes an event. With `only`, its other times stay as they are.
pub async fn change(app: &App, user: i64, which: &Which, only: bool, f: &Fields) -> Result<i64, Stop> {
    check(f)?;
    let _turn = turn(app, user).await?;
    let (c, e, mut ics) = find(app, user, which.id).await?;
    ics.change(which.key.as_deref(), only, f, now()).map_err(Stop::Code)?;
    put(app, user, &c, e, &ics).await
}

/// Deletes one time of an event, or the whole event.
pub async fn delete(app: &App, user: i64, which: &Which) -> Result<(), Stop> {
    let _turn = turn(app, user).await?;
    let (c, e, mut ics) = find(app, user, which.id).await?;
    if let Some(k) = &which.key {
        ics.leave_out(k, now()).ok_or(Stop::Code("not_found"))?;
        if !ics.over() { put(app, user, &c, e, &ics).await?; return Ok(()) }
    }
    if let Some(id) = c.account {
        let a = app.store.calendar_account(user, id).await?.ok_or(Stop::Code("not_found"))?;
        let at = address(&c.url)?;
        let to = at.join(&e.url).ok_or(Stop::Code("server_address"))?;
        if let Err(p) = caldav::delete(app, &login(&a), &to, &e.etag).await { return Err(again(app, &a, &at, e, p).await?) }
    }
    Ok(app.store.delete_event(e.id).await?)
}

/// An event with its calendar, if it can be changed.
async fn find(app: &App, user: i64, id: i64) -> Result<(Calendar, Event, Ics), Stop> {
    let gone = || Stop::Code("not_found");
    let e = app.store.event(user, id).await?.ok_or_else(gone)?;
    let c = app.store.calendar(user, e.calendar).await?.ok_or_else(gone)?;
    if !c.writable { return Err(Stop::Code("calendar_refused")) }
    let ics = Ics::parse(&e.ics, &app.store.zone(user).await?).ok_or_else(gone)?;
    Ok((c, e, ics))
}

/// Saves the text of an event, on the server first.
async fn put(app: &App, user: i64, c: &Calendar, mut e: Event, ics: &Ics) -> Result<i64, Stop> {
    if !c.writable { return Err(Stop::Code("calendar_refused")) }
    e.ics = ics.text();
    if e.ics.len() > ical::MAX { return Err(Stop::Code("too_large")) }
    (e.first, e.last) = ics.bounds().ok_or(Stop::Code("bad_time"))?;
    if let Some(id) = c.account {
        let a = app.store.calendar_account(user, id).await?.ok_or(Stop::Code("not_found"))?;
        let at = address(&c.url)?;
        let to = at.join(&e.url).ok_or(Stop::Code("server_address"))?;
        let etag = match caldav::put(app, &login(&a), &to, &e.etag, &e.ics).await { Ok(t) => t, Err(p) => return Err(again(app, &a, &at, e, p).await?) };
        // Without a version, the server has changed something in it, so it is read again at once.
        e.etag = etag.unwrap_or_default();
        e.mark = mark(&e.url, &e.etag);
        let (id, url) = (app.store.save_event(&e).await?, [e.url]);
        if e.etag.is_empty() { read(app, &login(&a), &at, c.id, &url).await?; }
        return Ok(id);
    }
    Ok(app.store.save_event(&e).await?)
}

/// Somebody else was faster: gets their version, so that the next try is about that one.
async fn again(app: &App, a: &CalendarAccount, at: &Url, e: Event, p: client::Error) -> Result<Stop, Stop> {
    if p.code == "calendar_changed" && e.id > 0 && read(app, &login(a), at, e.calendar, &[e.url]).await? == 0 { app.store.delete_event(e.id).await? }
    Ok(Stop::Server(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn marks() {
        assert!(mark("a", "1") != mark("a", "2") && mark("a", "1") != mark("b", "1") && mark("a", "1") == mark("a", "1"));
        assert!(good_color("#12aBcd") && !good_color("#12aBc") && !good_color("1234567") && !good_color("#12345é"));
    }
}
