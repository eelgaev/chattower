//! Lets models read and change the user's calendars.

use super::own::{Own, MAX_ARGS};
use crate::{calendar::{self, Stop, Which}, ical::{self, At, Fields, Found, Ics, Repeat, Window}, store::{Error as Broken, User}, App};
use serde::Deserialize;

/// More days at once would only fill the model.
const MOST_DAYS: i64 = 100;
const MOST_EVENTS: usize = 150;
/// In bytes.
const MOST_TEXT: usize = 10_000;

/// Models write numbers as texts and the other way around.
#[derive(Deserialize)]
#[serde(untagged)]
enum Id { Number(i64), Text(String) }
impl Id {
    fn which(&self) -> Option<Which> {
        let t = match self { Id::Number(id) => return Some(Which { id: *id, key: None }), Id::Text(t) => t };
        let (id, key) = t.trim().trim_start_matches('#').split_once('/').map_or((t.trim().trim_start_matches('#'), None), |(a, b)| (a, Some(b.to_owned())));
        Some(Which { id: id.parse().ok()?, key })
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Args { id: Option<Id>, from: Option<String>, to: Option<String>, title: Option<String>, place: Option<String>, notes: Option<String>, start: Option<String>, end: Option<String>, calendar: Option<i64>, repeat: Option<String>, interval: Option<i64>, days: Vec<String>, until: Option<String> }
fn read(args: &str) -> Option<Args> { Some(args).filter(|a| a.len() <= MAX_ARGS).and_then(|a| serde_json::from_str(a).ok()) }

/// An error is for the model.
pub async fn run(app: &App, user: &User, what: Own, args: &str) -> Result<Result<String, String>, Broken> {
    let Some(a) = read(args) else { return Ok(Err("The arguments have a wrong type, or are too long.".into())) };
    let done = match what { Own::Events => events(app, user, &a).await, Own::SaveEvent => save(app, user, a).await, _ => delete(app, user, &a).await };
    Ok(match done {
        Ok(t) => Ok(t),
        Err(Stop::Store(e)) => return Err(e),
        Err(Stop::Code(c)) => Err(match c {
            "not_found" => "There is no such event or calendar. Use the ids from the events tool.",
            "bad_time" => "The times have to look like 2026-12-31T10:00, or 2026-12-31 for whole days, both the same way, and the end must not be before the start.",
            "bad_setting" => "repeat has to be never, day, week, month or year, days like MO, and until a day like 2026-12-31.",
            "empty" => "The event needs a title.",
            "too_large" => "The text is too long.",
            "too_many" => "The calendar is full.",
            "calendar_refused" => "This calendar can only be read.",
            "guests" => "This event has guests, who could get a message about it. Only the user can change it, on the calendar page.",
            _ => "This doesn't work right now.",
        }.into()),
        Err(Stop::Server(e)) => Err(match e.code { "calendar_changed" => "Somebody else has changed this event in the meantime. Read it again first.".into(), c => format!("The calendar server doesn't take this: {c}. Nothing was changed.") }),
    })
}

/// The name of an event that the model only gives the id of.
pub async fn about(app: &App, user: &User, args: &str) -> Result<Option<String>, Broken> {
    let Some(w) = read(args).and_then(|a| a.id?.which()) else { return Ok(None) };
    let zone = app.store.zone(user.id).await?;
    Ok(app.store.event(user.id, w.id).await?.and_then(|e| Ics::parse(&e.ics, &zone)?.details(w.key.as_deref())).map(|d| format!("{}, {}", d.title, d.start.replace('T', " "))))
}

async fn events(app: &App, user: &User, a: &Args) -> Result<String, Stop> {
    let name = app.store.zone(user.id).await?;
    let tz = ical::zone(&name).unwrap_or(ical::UTC);
    if let Some(id) = &a.id {
        let w = id.which().ok_or(Stop::Code("not_found"))?;
        let e = app.store.event(user.id, w.id).await?.ok_or(Stop::Code("not_found"))?;
        let d = Ics::parse(&e.ics, &name).and_then(|i| i.details(w.key.as_deref())).ok_or(Stop::Code("not_found"))?;
        return Ok(serde_json::to_string(&d).unwrap_or_default());
    }
    let now = calendar::now();
    let day = |s: &Option<String>| match s.as_deref().map(str::trim).filter(|s| !s.is_empty()) { Some(s) => ical::day(s.get(..10).unwrap_or(s)).map(Some).ok_or(Stop::Code("bad_time")), None => Ok(None) };
    let from = day(&a.from)?.unwrap_or_else(|| ical::today(&tz, now));
    let to = day(&a.to)?.unwrap_or_else(|| ical::later(from, 7).unwrap_or(from)).clamp(from, ical::later(from, MOST_DAYS).unwrap_or(from));
    let window = Window::new(from, ical::later(to, 1).unwrap_or(to), &tz);
    let calendars = app.store.calendars(user.id).await?;
    let (mut all, mut many): (Vec<(i64, usize, Found)>, _) = (vec![], false);
    'all: for (n, c) in calendars.iter().enumerate().filter(|c| !c.1.hidden) {
        let mut at = 0;
        while let Some(e) = app.store.next_event(c.id, window.wide(), at).await? {
            at = e.id;
            for mut f in Ics::parse(&e.ics, &name).map_or(vec![], |i| i.found(&window)) {
                if all.len() == MOST_EVENTS { many = true; break 'all }
                for t in [&mut f.title, &mut f.place] { if t.len() > 200 { *t = t.chars().take(100).chain(['…']).collect::<String>().into() } }
                all.push((e.id, n, f));
            }
        }
    }
    all.sort_by_key(|x| (ical::shown(&tz, x.2.start), x.0));
    let at = ical::shown(&tz, At::Time(now));
    let mut out = format!("It is {} {} in the user's time zone, {}.\nCalendars:", ical::weekday_name(ical::today(&tz, now)), at.replace('T', " "), if name.is_empty() { "UTC" } else { &name });
    for c in &calendars { out += &format!("\n- {}: {}{}{}", c.id, if c.name.is_empty() { "Calendar" } else { &c.name }, if c.writable { "" } else { " (read only)" }, if c.hidden { " (hidden, not listed here)" } else { "" }) }
    out += &format!("\n\nEvents from {from} to {to}: ");
    if all.is_empty() { out += "none" }
    for (id, n, f) in all {
        if out.len() > MOST_TEXT { many = true; break }
        let (start, end) = (ical::shown(&tz, f.start), ical::shown(&tz, f.end));
        let (day, end) = (ical::day(&start[..10]).map_or("", ical::weekday_name), if start == end { String::new() } else { format!(" to {}", if start[..10] == end[..10] { &end[11..] } else { &end }) });
        out += &format!("\n- id {id}{}: {day} {start}{end}, {}{}{}", if f.repeats { format!("/{}", f.key) } else { String::new() }, f.title, if f.place.is_empty() { String::new() } else { format!(", at {}", f.place) }, if calendars.len() > 1 { format!(" [calendar {}]", calendars[n].id) } else { String::new() });
    }
    if many { out += "\nThere are more. Ask for fewer days to see them." }
    for a in app.store.calendar_accounts(user.id).await? { if !a.error.is_empty() { out += &format!("\nThe calendars of {} may be out of date, because the server doesn't answer as it should.", a.server) } }
    Ok(out)
}

/// The event and its text, unless guests could hear about it.
async fn open(app: &App, user: &User, id: &Id) -> Result<(Which, Ics), Stop> {
    let w = id.which().ok_or(Stop::Code("not_found"))?;
    let e = app.store.event(user.id, w.id).await?.ok_or(Stop::Code("not_found"))?;
    let ics = Ics::parse(&e.ics, &app.store.zone(user.id).await?).ok_or(Stop::Code("not_found"))?;
    if ics.guests() { return Err(Stop::Code("guests")) }
    Ok((w, ics))
}

async fn save(app: &App, user: &User, a: Args) -> Result<String, Stop> {
    let repeat = a.repeat.as_deref().map(|r| Repeat::read(r, a.interval, &a.days, a.until.as_deref())).transpose().map_err(Stop::Code)?;
    let (id, title) = match &a.id {
        None => {
            let start = a.start.ok_or(Stop::Code("bad_time"))?;
            let end = match a.end { Some(e) => e, None => ical::ends(&start, None).ok_or(Stop::Code("bad_time"))? };
            let f = Fields { title: a.title.unwrap_or_default(), place: a.place.unwrap_or_default(), notes: a.notes.unwrap_or_default(), start, end, repeat };
            (calendar::add(app, user.id, a.calendar, &f).await?, f)
        }
        Some(id) => {
            let (w, ics) = open(app, user, id).await?;
            let d = ics.details(w.key.as_deref()).ok_or(Stop::Code("not_found"))?;
            let (start, end) = match (a.start, a.end) {
                (None, None) => (d.start, d.end),
                (None, Some(e)) => (d.start, e),
                (Some(s), Some(e)) => (s, e),
                (Some(s), None) => { let e = ical::ends(&s, Some((&d.start, &d.end))).ok_or(Stop::Code("bad_time"))?; (s, e) }
            };
            let f = Fields { title: a.title.unwrap_or(d.title), place: a.place.unwrap_or(d.place), notes: a.notes.unwrap_or(d.notes), start, end, repeat };
            // A new rule can only be for all times.
            (calendar::change(app, user.id, &w, w.key.is_some() && f.repeat.is_none(), &f).await?, f)
        }
    };
    Ok(format!("Saved with the id {id}: {}, {} to {}.", title.title.trim(), title.start, title.end))
}

async fn delete(app: &App, user: &User, a: &Args) -> Result<String, Stop> {
    let (w, _) = open(app, user, a.id.as_ref().ok_or(Stop::Code("not_found"))?).await?;
    calendar::delete(app, user.id, &w).await?;
    Ok(if w.key.is_some() { "Deleted this one time." } else { "Deleted." }.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ical::Every;
    #[test]
    fn ids() {
        let w = |s: &str| serde_json::from_str::<Args>(s).ok().and_then(|a| a.id?.which());
        assert_eq!(w(r#"{"id":12}"#), Some(Which { id: 12, key: None }));
        assert_eq!(w(r#"{"id":"12"}"#), w(r##"{"id":" #12"}"##));
        assert_eq!(w(r#"{"id":"12/20261231T100000"}"#), Some(Which { id: 12, key: Some("20261231T100000".into()) }));
        for bad in [r#"{"id":"x"}"#, "{}", r#"{"id":[]}"#] { assert_eq!(w(bad), None) }
        assert!(["day", "week", "month", "year"].iter().all(|e| Every::parse(e).is_some()));
    }
}
