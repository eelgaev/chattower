//! Reads and changes calendar events, which servers keep as iCalendar texts. The text stays the only
//! truth: what this app doesn't know, like alarms or the fields of other apps, is kept as it is.

use jiff::{civil::{Date, DateTime, Time, Weekday}, tz::{Dst, TimeZone}, SignedDuration, Timestamp};
use serde::{Serialize, Serializer};
use std::{collections::HashSet, ops::Range, sync::Arc};

/// Longest text of one event, in bytes.
pub const MAX: usize = 24 * 1024;
/// Longest title or place of one time of an event, in bytes. Longer ones are cut, with … at the end.
pub const TITLE: usize = 400;
/// Most extra times in the RDATE lines of an event.
const MOST_RDATES: usize = 1000;
const DAY: i64 = 86400;

/// A time zone by its name in the IANA database, like Europe/Berlin.
pub fn zone(name: &str) -> Option<TimeZone> {
    if name == "UTC" { return Some(TimeZone::UTC) }
    let (name, data) = jiff_tzdb::get(name)?;
    TimeZone::tzif(name, data).ok()
}

/// A day, or a moment in seconds since 1970.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum At { Day(Date), Time(i64) }
impl Serialize for At {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { match self { At::Day(d) => s.collect_str(d), At::Time(t) => s.serialize_i64(*t) } }
}

/// One time that an event takes place. `key` tells it apart from the others of the same event.
/// `end` is the last day, not the one after it. All times of an event share its title and place.
#[derive(Serialize, Debug)]
pub struct Found { pub key: String, pub start: At, pub end: At, #[serde(serialize_with = "shared")] pub title: Arc<str>, #[serde(serialize_with = "shared")] pub place: Arc<str>, pub repeats: bool }
fn shared<S: Serializer>(t: &Arc<str>, s: S) -> Result<S::Ok, S::Error> { s.serialize_str(t) }

/// Everything the user can see and change. Times are on the clock of the user, like 2026-12-31T10:00, or only a day.
#[derive(Serialize, Debug)]
pub struct Details {
    pub key: String, pub title: String, pub place: String, pub notes: String, pub start: String, pub end: String, pub repeats: bool,
    /// `never`, `day`, `week`, `month`, `year`, or `other` for a rule that this app can only show.
    pub repeat: &'static str, pub interval: i64, pub days: Vec<&'static str>, pub until: Option<At>,
    pub guests: Vec<String>,
}

pub struct Fields { pub title: String, pub place: String, pub notes: String, pub start: String, pub end: String, /** Nothing keeps the rule as it is. */ pub repeat: Option<Repeat> }
pub enum Repeat { Never, Every { what: Every, interval: i64, /** Only for weeks. */ days: Vec<Weekday>, until: Option<Date> } }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Every { Day, Week, Month, Year }

impl Repeat {
    /// An error is a code.
    pub fn read(what: &str, interval: Option<i64>, days: &[String], until: Option<&str>) -> Result<Repeat, &'static str> {
        if what == "never" { return Ok(Repeat::Never) }
        let until = match until.map(str::trim).filter(|u| !u.is_empty()) { Some(u) => Some(day(u).ok_or("bad_time")?), None => None };
        let days = days.iter().map(|d| weekday(d.trim())).collect::<Option<Vec<_>>>().ok_or("bad_setting")?;
        let (what, interval) = (Every::parse(what).ok_or("bad_setting")?, interval.unwrap_or(1));
        if !(1..=99).contains(&interval) || days.len() > 7 { return Err("bad_setting") }
        Ok(Repeat::Every { what, interval, days: if what == Every::Week { days } else { vec![] }, until })
    }
}

impl Every {
    const ALL: [(Every, &'static str, &'static str); 4] = [(Every::Day, "day", "DAILY"), (Every::Week, "week", "WEEKLY"), (Every::Month, "month", "MONTHLY"), (Every::Year, "year", "YEARLY")];
    pub fn parse(s: &str) -> Option<Every> { Self::ALL.iter().find(|e| e.1 == s).map(|e| e.0) }
    fn name(self) -> &'static str { Self::ALL[self as usize].1 }
    fn rule(self) -> &'static str { Self::ALL[self as usize].2 }
}

const DAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
pub fn weekday(s: &str) -> Option<Weekday> { Weekday::from_monday_zero_offset(DAYS.iter().position(|d| d.eq_ignore_ascii_case(s))? as i8).ok() }
fn short(d: Weekday) -> &'static str { DAYS[d.to_monday_zero_offset() as usize] }

/// The days from `from` up to, but without `to`, as the user's clock sees them.
pub struct Window { days: (i64, i64), times: (i64, i64) }
impl Window {
    pub fn new(from: Date, to: Date, tz: &TimeZone) -> Window { Window { days: (seconds(from.to_datetime(Time::midnight())), seconds(to.to_datetime(Time::midnight()))), times: (instant(tz, from.to_datetime(Time::midnight())), instant(tz, to.to_datetime(Time::midnight()))) } }
    /// What to look for among `bounds`, which don't know the user's clock.
    pub fn wide(&self) -> (i64, i64) { (self.days.0 - DAY, self.days.1 + DAY) }
    /// Most times of one event that `found` gives: two on each day.
    fn most(&self) -> usize { 2 * ((self.days.1 - self.days.0).max(0) / DAY + 2) as usize }
}

/// As if it was the time in UTC.
fn seconds(d: DateTime) -> i64 { d.duration_since(DateTime::constant(1970, 1, 1, 0, 0, 0, 0)).as_secs() }
fn instant(tz: &TimeZone, d: DateTime) -> i64 { tz.to_ambiguous_timestamp(d).compatible().map_or_else(|_| seconds(d), |t| t.as_second()) }
fn clock(tz: &TimeZone, at: i64) -> DateTime { tz.to_datetime(Timestamp::from_second(at).unwrap_or(Timestamp::UNIX_EPOCH)) }
fn plus(d: DateTime, seconds: i64) -> Option<DateTime> { d.checked_add(SignedDuration::from_secs(seconds)).ok() }
pub fn later(d: Date, days: i64) -> Option<Date> { d.checked_add(SignedDuration::from_secs(days.checked_mul(DAY)?)).ok() }

#[derive(Clone, PartialEq, Debug)]
enum Kind { Day, Utc, /** On the clock of whoever looks at it. */ Any, Zone(String) }
#[derive(Clone, PartialEq, Debug)]
struct When { local: DateTime, kind: Kind }

impl When {
    fn line(&self, name: &str) -> String {
        let t = self.local;
        let day = format!("{:04}{:02}{:02}", t.year(), t.month(), t.day());
        let time = format!("{day}T{:02}{:02}{:02}", t.hour(), t.minute(), t.second());
        match &self.kind {
            Kind::Day => format!("{name};VALUE=DATE:{day}"),
            Kind::Utc => format!("{name}:{time}Z"),
            Kind::Any => format!("{name}:{time}"),
            Kind::Zone(z) if z.contains([':', ';', ',']) => format!("{name};TZID=\"{z}\":{time}"),
            Kind::Zone(z) => format!("{name};TZID={z}:{time}"),
        }
    }
}

/// A time as it is in a line, and whether it is in UTC.
fn digits(s: &str) -> Option<(DateTime, Kind)> {
    let (s, utc) = s.trim().strip_suffix('Z').map_or((s.trim(), false), |s| (s, true));
    let n = |r: Range<usize>| s.get(r).filter(|p| p.bytes().all(|b| b.is_ascii_digit())).and_then(|p| p.parse::<i16>().ok());
    let day = Date::new(n(0..4)?, n(4..6)? as i8, n(6..8)? as i8).ok()?;
    match (s.len(), s.as_bytes().get(8)) {
        (8, None) => Some((day.to_datetime(Time::midnight()), Kind::Day)),
        // A leap second is the last second of its minute.
        (15, Some(b'T')) => Some((day.to_datetime(Time::new(n(9..11)? as i8, n(11..13)? as i8, n(13..15)?.min(59) as i8, 0).ok()?), if utc { Kind::Utc } else { Kind::Any })),
        _ => None,
    }
}

pub const UTC: TimeZone = TimeZone::UTC;
pub fn today(tz: &TimeZone, now: i64) -> Date { clock(tz, now).date() }
/// A time on the clock of this zone, as `Fields` has it.
pub fn shown(tz: &TimeZone, at: At) -> String { match at { At::Day(d) => d.to_string(), At::Time(t) => { let d = clock(tz, t); format!("{}T{:02}:{:02}", d.date(), d.hour(), d.minute()) } } }
pub fn weekday_name(d: Date) -> &'static str { ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][d.weekday().to_monday_zero_offset() as usize] }

/// When something ends that begins at `start`: as long after it as before, or else after an hour, or on the same day.
pub fn ends(start: &str, before: Option<(&str, &str)>) -> Option<String> {
    let (s, whole) = written(start)?;
    let old = before.and_then(|(a, b)| { let (a, b) = (written(a)?, written(b)?); (a.1 == whole).then(|| seconds(b.0) - seconds(a.0)) });
    let e = plus(s, old.unwrap_or(if whole { 0 } else { 3600 }))?;
    Some(if whole { e.date().to_string() } else { format!("{}T{:02}:{:02}", e.date(), e.hour(), e.minute()) })
}

/// What a person or a model writes: 2026-12-31, or 2026-12-31T10:00.
fn written(s: &str) -> Option<(DateTime, bool)> {
    let s = s.trim();
    let b = s.as_bytes();
    if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') { return None }
    let plain: String = s.chars().filter(|c| !matches!(c, '-' | ':')).map(|c| if c == ' ' { 'T' } else { c }).collect();
    let (d, kind) = digits(&if plain.len() == 13 { plain + "00" } else { plain })?;
    ((1970..2200).contains(&d.year()) && kind != Kind::Utc).then_some((d, kind == Kind::Day))
}

pub fn day(s: &str) -> Option<Date> { written(s).filter(|w| w.1).map(|w| w.0.date()) }

#[derive(Clone, Copy)]
struct Prop<'a> { name: &'a str, params: &'a str, value: &'a str }
impl<'a> Prop<'a> {
    fn new(line: &'a str) -> Option<Prop<'a>> {
        let mut quoted = false;
        let colon = line.bytes().position(|b| { quoted ^= b == b'"'; b == b':' && !quoted })?;
        let (head, value) = (&line[..colon], &line[colon + 1..]);
        let (name, params) = head.split_once(';').unwrap_or((head, ""));
        Some(Prop { name, params, value })
    }
    fn is(&self, name: &str) -> bool { self.name.eq_ignore_ascii_case(name) }
    fn param(&self, name: &str) -> Option<&'a str> {
        let mut rest = self.params;
        while !rest.is_empty() {
            let mut quoted = false;
            let end = rest.bytes().position(|b| { quoted ^= b == b'"'; b == b';' && !quoted }).unwrap_or(rest.len());
            if let Some((n, v)) = rest[..end].split_once('=') { if n.eq_ignore_ascii_case(name) { return Some(v.trim_matches('"')) } }
            rest = rest.get(end + 1..).unwrap_or("");
        }
        None
    }
}

/// The lines of one part, without those of the parts inside it.
fn props(block: &[String]) -> impl Iterator<Item = (usize, Prop<'_>)> {
    let mut deep = 0;
    block.iter().enumerate().filter_map(move |(i, l)| {
        let p = Prop::new(l)?;
        if p.is("BEGIN") { deep += 1; return None }
        if p.is("END") { deep -= 1; return None }
        (deep == 1).then_some((i, p))
    })
}
fn get<'a>(block: &'a [String], name: &str) -> Option<Prop<'a>> { props(block).map(|p| p.1).find(|p| p.is(name)) }
fn text(block: &[String], name: &str) -> String { get(block, name).map_or(String::new(), |p| plain(p.value)) }
/// The same, at most `TITLE` bytes of it. Only that much is read, however long the line is.
fn label(block: &[String], name: &str) -> Arc<str> {
    let Some(p) = get(block, name) else { return Arc::from("") };
    // Escapes make a text shorter, never longer.
    let raw = &p.value[..p.value.floor_char_boundary(2 * TITLE)];
    let t = plain(raw);
    if t.len() <= TITLE && raw.len() == p.value.len() { return t.into() }
    format!("{}…", &t[..t.floor_char_boundary(TITLE)]).into()
}

/// Puts a line in the place of those with this name, or removes them.
fn set(block: &mut Vec<String>, name: &str, line: Option<String>) {
    let old: Vec<usize> = props(block).filter(|p| p.1.is(name)).map(|p| p.0).collect();
    let at = old.first().copied().unwrap_or_else(|| end(block));
    for i in old.into_iter().rev() { block.remove(i); }
    if let Some(l) = line { block.insert(at, l) }
}
/// Where new lines go: before the parts inside, like alarms.
fn end(block: &[String]) -> usize { block.iter().skip(1).position(|l| Prop::new(l).is_some_and(|p| p.is("BEGIN") || p.is("END"))).map_or(block.len(), |i| i + 1) }

fn plain(s: &str) -> String {
    let (mut out, mut c) = (String::with_capacity(s.len()), s.chars());
    while let Some(x) = c.next() { if x != '\\' { out.push(x) } else { match c.next() { Some('n' | 'N') => out.push('\n'), Some(x) => out.push(x), None => {} } } }
    out
}
fn escaped(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() { match c { '\n' => out += "\\n", '\\' | ';' | ',' => { out.push('\\'); out.push(c) } c if c.is_control() && c != '\t' => {} c => out.push(c) } }
    out
}

/// When an event repeats.
#[derive(Debug)]
struct Rule { every: Every, interval: i64, count: Option<u32>, until: Option<When>, days: Vec<(i8, Weekday)>, month_days: Vec<i8>, months: Vec<i8>, places: Vec<i16>, week: Weekday }

impl Rule {
    /// `None` if it has something that this app doesn't know.
    fn parse(s: &str) -> Option<Rule> {
        let mut r = Rule { every: Every::Day, interval: 1, count: None, until: None, days: vec![], month_days: vec![], months: vec![], places: vec![], week: Weekday::Monday };
        let mut known = false;
        for part in s.split(';').filter(|p| !p.trim().is_empty()) {
            let (k, v) = part.split_once('=')?;
            let v = v.trim().to_ascii_uppercase();
            match k.trim().to_ascii_uppercase().as_str() {
                "FREQ" => { r.every = Every::ALL.iter().find(|e| e.2 == v)?.0; known = true }
                "INTERVAL" => r.interval = v.parse().ok().filter(|n| (1..=10_000).contains(n))?,
                "COUNT" => r.count = Some(v.parse().ok()?),
                "UNTIL" => r.until = digits(&v).map(|(local, kind)| When { local, kind }),
                "WKST" => r.week = weekday(&v)?,
                "BYDAY" => for d in v.split(',') { let at = d.len().checked_sub(2).filter(|i| d.is_char_boundary(*i))?; r.days.push((if at == 0 { 0 } else { d[..at].trim_start_matches('+').parse().ok()? }, weekday(&d[at..])?)) },
                "BYMONTHDAY" => for d in v.split(',') { r.month_days.push(d.trim_start_matches('+').parse().ok().filter(|d| *d != 0 && (-31..=31).contains(d))?) },
                "BYMONTH" => for d in v.split(',') { r.months.push(d.parse().ok().filter(|m| (1..=12).contains(m))?) },
                "BYSETPOS" => for d in v.split(',') { r.places.push(d.parse().ok().filter(|d| *d != 0)?) },
                _ => return None,
            }
        }
        known.then_some(r)
    }

    /// The first day of a period, counted from the one with `start`, and the days in it that fit.
    fn period(&self, start: Date, k: i64) -> Option<(Date, Vec<Date>)> {
        let n = k.checked_mul(self.interval)?;
        let month = |m: i8| self.months.is_empty() || self.months.contains(&m);
        let (first, mut days) = match self.every {
            Every::Day => {
                let d = later(start, n)?;
                let fits = month(d.month()) && (self.month_days.is_empty() || self.month_day(d)) && (self.days.is_empty() || self.days.iter().any(|w| w.1 == d.weekday()));
                (d, if fits { vec![d] } else { vec![] })
            }
            Every::Week => {
                let first = later(start, n.checked_mul(7)? - i64::from(start.weekday().since(self.week)))?;
                let fits = |d: &Date| month(d.month()) && if self.days.is_empty() { d.weekday() == start.weekday() } else { self.days.iter().any(|w| w.1 == d.weekday()) };
                (first, (0..7).filter_map(|i| later(first, i)).filter(fits).collect())
            }
            Every::Month => {
                let m = i64::from(start.year()) * 12 + i64::from(start.month()) - 1 + n;
                let first = Date::new(i16::try_from(m.div_euclid(12)).ok()?, m.rem_euclid(12) as i8 + 1, 1).ok()?;
                (first, if month(first.month()) { self.within(first, first.last_of_month(), start) } else { vec![] })
            }
            Every::Year => {
                let y = i16::try_from(i64::from(start.year()).checked_add(n)?).ok()?;
                let first = Date::new(y, 1, 1).ok()?;
                let months: Vec<i8> = if !self.months.is_empty() { self.months.clone() } else if !self.month_days.is_empty() { (1..=12).collect() } else if self.days.is_empty() { vec![start.month()] } else { vec![] };
                let each = |m: i8| Date::new(y, m, 1).map_or(vec![], |f| self.within(f, f.last_of_month(), start));
                (first, if months.is_empty() { self.within(first, first.last_of_year(), start) } else { months.into_iter().flat_map(each).collect() })
            }
        };
        days.sort_unstable();
        days.dedup();
        if !self.places.is_empty() {
            let at = |p: &i16| if *p > 0 { Some(*p as usize - 1) } else { days.len().checked_sub(p.unsigned_abs() as usize) };
            let mut some: Vec<Date> = self.places.iter().filter_map(at).filter_map(|i| days.get(i).copied()).collect();
            some.sort_unstable();
            days = some;
        }
        Some((first, days))
    }

    fn month_day(&self, d: Date) -> bool { self.month_days.iter().any(|m| if *m > 0 { d.day() == *m } else { d.day() == d.days_in_month() + 1 + m }) }

    /// The days of a month or year that fit.
    fn within(&self, first: Date, last: Date, start: Date) -> Vec<Date> {
        let mut out = vec![];
        let mut next = Some(first);
        while let Some(d) = next.filter(|d| *d <= last) {
            let week = |from: Date, to: Date| to.duration_since(from).as_secs() / DAY / 7 + 1;
            let day = |(n, w): &(i8, Weekday)| *w == d.weekday() && match n { 0 => true, _ if !self.month_days.is_empty() => true, 1.. => week(first, d) == i64::from(*n), _ => week(d, last) == -i64::from(*n) };
            let fits = if self.days.is_empty() && self.month_days.is_empty() { d.day() == start.day() } else { (self.month_days.is_empty() || self.month_day(d)) && (self.days.is_empty() || self.days.iter().any(day)) };
            if fits { out.push(d) }
            next = d.tomorrow().ok();
        }
        out
    }

    /// About how many periods may be left out because they end before `from`.
    fn skip(&self, start: Date, from: i64) -> i64 {
        let days = from.div_euclid(DAY) - seconds(start.to_datetime(Time::midnight())).div_euclid(DAY);
        let one = match self.every { Every::Day => 1, Every::Week => 7, Every::Month => 31, Every::Year => 366 };
        (days / (one * self.interval) - 2).max(0)
    }
}

/// The times of one event of the text.
struct Event { start: When, /** In seconds. For whole days, in whole days. */ length: i64, rule: Option<Rule>, /** It has a rule, even if this app doesn't know it. */ repeats: bool }

/// Each with its key and its lines.
type Others = Vec<(String, Range<usize>)>;

pub struct Ics { lines: Vec<String>, utc: TimeZone, home: TimeZone, home_name: String, zones: Vec<(String, TimeZone)> }

impl Ics {
    /// `home` is the zone of the user.
    pub fn parse(text: &str, home: &str) -> Option<Ics> {
        let mut lines: Vec<String> = Vec::new();
        for l in text.split('\n') {
            let l = l.strip_suffix('\r').unwrap_or(l);
            match (l.strip_prefix([' ', '\t']), lines.last_mut()) { (Some(more), Some(last)) => last.push_str(more), _ if l.trim().is_empty() => {} _ => lines.push(l.into()) }
        }
        let mut all = Ics::empty(home);
        all.lines = lines;
        let blocks = all.blocks("VEVENT");
        if blocks.is_empty() { return None }
        let mut names: Vec<String> = blocks.iter().flat_map(|b| props(&all.lines[b.clone()])).filter_map(|p| p.1.param("TZID")).map(str::to_owned).collect();
        names.sort_unstable();
        names.dedup();
        for n in names { if let Some(tz) = all.resolve(&n) { all.zones.push((n, tz)) } }
        Some(all)
    }

    fn empty(home: &str) -> Ics { let tz = zone(home); Ics { lines: vec![], utc: TimeZone::UTC, home_name: if tz.is_some() { home.into() } else { "UTC".into() }, home: tz.unwrap_or(TimeZone::UTC), zones: vec![] } }

    /// Lines have up to 75 bytes; longer ones go on after a space.
    pub fn text(&self) -> String {
        let mut out = String::with_capacity(self.lines.iter().map(|l| l.len() + 8).sum());
        for l in &self.lines {
            let mut used = 0;
            for c in l.chars() {
                if used + c.len_utf8() > 74 { out += "\r\n "; used = 1 }
                out.push(c);
                used += c.len_utf8();
            }
            out += "\r\n";
        }
        out
    }

    /// Where the parts of a kind are, with their first and last line.
    fn blocks(&self, kind: &str) -> Vec<Range<usize>> {
        let (mut out, mut open): (Vec<Range<usize>>, Vec<(usize, bool)>) = (vec![], vec![]);
        for (i, l) in self.lines.iter().enumerate() {
            let Some(p) = Prop::new(l) else { continue };
            if p.is("BEGIN") { open.push((i, p.value.trim().eq_ignore_ascii_case(kind))) }
            if p.is("END") { if let Some((from, true)) = open.pop() { out.push(from..i + 1) } }
        }
        out
    }

    fn resolve(&self, id: &str) -> Option<TimeZone> {
        // Some apps put something in front: /mozilla.org/20070129_1/Europe/Berlin
        let mut name = id;
        loop {
            if let Some(tz) = zone(name) { return Some(tz) }
            match name.split_once('/') { Some((_, rest)) => name = rest, None => break }
        }
        // Others have names of their own, and say when their clocks change.
        let block = self.blocks("VTIMEZONE").into_iter().find(|b| get(&self.lines[b.clone()], "TZID").is_some_and(|p| p.value == id))?;
        let half = |kind: &str| -> Option<(i64, String)> {
            let b = self.blocks(kind).into_iter().filter(|b| b.start > block.start && b.end < block.end).max_by_key(|b| get(&self.lines[b.clone()], "DTSTART").map(|p| p.value.to_owned()))?;
            let lines = &self.lines[b];
            let o = get(lines, "TZOFFSETTO")?.value.trim();
            let n = |r: Range<usize>| o.get(r).and_then(|s| s.parse::<i64>().ok());
            let east = (n(1..3)? * 3600 + n(3..5)? * 60 + n(5..7).unwrap_or(0)) * if o.starts_with('-') { -1 } else { 1 };
            let rule = get(lines, "RRULE").and_then(|r| {
                let (r, (at, _)) = (Rule::parse(r.value)?, digits(get(lines, "DTSTART")?.value)?);
                let (&[m], &[(n, d)]) = (r.months.as_slice(), r.days.as_slice()) else { return None };
                Some(format!("M{m}.{}.{}/{}:{:02}", if n < 0 { 5 } else { n.clamp(1, 5) }, d.to_sunday_zero_offset(), at.hour(), at.minute()))
            });
            Some((east, rule.unwrap_or_default()))
        };
        let west = |e: i64| format!("{}{}:{:02}:{:02}", if e > 0 { "-" } else { "" }, e.abs() / 3600, e.abs() / 60 % 60, e.abs() % 60);
        let (winter, back) = half("STANDARD")?;
        let posix = match half("DAYLIGHT") {
            Some((summer, forth)) if !forth.is_empty() && !back.is_empty() => format!("<A>{}<B>{},{forth},{back}", west(winter), west(summer)),
            None => format!("<A>{}", west(winter)),
            _ => return None,
        }.replace("<A>", "AAA").replace("<B>", "BBB");
        TimeZone::posix(&posix).ok()
    }

    /// Zones that the text doesn't know yet can only be the user's.
    fn tz(&self, k: &Kind) -> &TimeZone {
        match k { Kind::Day | Kind::Utc => &self.utc, Kind::Any => &self.home, Kind::Zone(n) => self.zones.iter().find(|z| z.0 == *n).map_or(&self.home, |z| &z.1) }
    }
    /// Days count as if they began in UTC.
    fn at(&self, w: &When) -> i64 { match w.kind { Kind::Day | Kind::Utc => seconds(w.local), _ => instant(self.tz(&w.kind), w.local) } }
    /// The same moment as another kind.
    fn to(&self, w: &When, kind: &Kind) -> When {
        if w.kind == *kind { return w.clone() }
        let local = match (&w.kind, kind) { (_, Kind::Day) => w.local.date().to_datetime(Time::midnight()), (Kind::Day, _) => w.local, _ => clock(self.tz(kind), self.at(w)) };
        When { local, kind: kind.clone() }
    }
    fn key(&self, w: &When) -> String {
        let line = if w.kind == Kind::Day { w.line("") } else { self.to(w, &Kind::Utc).line("") };
        line[line.rfind(':').map_or(0, |i| i + 1)..].into()
    }

    /// The times in a line. Some have several, and lists of periods have an end after a slash.
    fn times(&self, p: &Prop) -> Vec<When> { self.each_time(*p).collect() }
    /// The same, one by one, so that a line with thousands of them needn't be in memory at once.
    fn each_time<'a>(&'a self, p: Prop<'a>) -> impl Iterator<Item = When> + 'a {
        let zone = p.param("TZID");
        p.value.split(',').filter_map(move |s| {
            let (local, kind) = digits(s.split('/').next().unwrap_or(""))?;
            Some(When { local, kind: match (kind, zone) { (Kind::Any, Some(z)) if z == self.home_name || self.zones.iter().any(|x| x.0 == z) => Kind::Zone(z.into()), (k, _) => k } })
        })
    }
    fn time(&self, block: &[String], name: &str) -> Option<When> { self.times(&get(block, name)?).into_iter().next() }

    fn event(&self, block: &[String]) -> Option<Event> {
        let start = self.time(block, "DTSTART")?;
        let whole = start.kind == Kind::Day;
        let length = match (self.time(block, "DTEND"), get(block, "DURATION")) {
            (Some(e), _) => self.at(&e) - self.at(&start),
            (_, Some(d)) => duration(d.value).unwrap_or(0),
            _ => 0,
        }.clamp(if whole { DAY } else { 0 }, 3660 * DAY);
        let rule = get(block, "RRULE");
        Some(Event { length: if whole { length / DAY * DAY } else { length }, repeats: rule.is_some() || get(block, "RDATE").is_some(), rule: rule.and_then(|r| Rule::parse(r.value)), start })
    }

    /// The events of the text: the one that repeats, and those that replace single times of it.
    fn split(&self) -> (Option<Range<usize>>, Others) {
        let (mut main, mut others) = (None, vec![]);
        for b in self.blocks("VEVENT") { match self.time(&self.lines[b.clone()], "RECURRENCE-ID") { Some(w) => others.push((self.key(&w), b)), None => { main.get_or_insert(b); } } }
        (main, others)
    }

    /// Goes through the times when an event starts, from about `from` on, until it's `to` or `each` says no.
    fn starts(&self, block: &[String], e: &Event, from: i64, to: i64, mut each: impl FnMut(When) -> bool) {
        // Each time once, and not too many: a text of 24 KB can name the same day thousands of times.
        let extra = || {
            let mut all: Vec<When> = props(block).filter(|p| p.1.is("RDATE")).flat_map(|p| self.each_time(p.1)).take(MOST_RDATES).map(|w| self.to(&w, &e.start.kind)).filter(|w| *w != e.start).collect();
            all.sort_by_key(|w| w.local);
            all.dedup_by_key(|w| w.local);
            all
        };
        if !each(e.start.clone()) { return }
        let Some(rule) = &e.rule else { for w in extra() { if !each(w) { return } } return };
        let (first, time) = (e.start.local.date(), e.start.local.time());
        let skip = if rule.count.is_none() { rule.skip(first, from - e.length) } else { 0 };
        let mut seen = 1;
        'all: for k in skip..skip.saturating_add(20_000) {
            let Some((day, days)) = rule.period(first, k) else { break };
            if seconds(day.to_datetime(Time::midnight())) > to + 2 * DAY { break }
            for d in days.into_iter().filter(|d| *d > first) {
                let w = When { local: d.to_datetime(time), kind: e.start.kind.clone() };
                let at = self.at(&w);
                let over = rule.until.as_ref().is_some_and(|u| match u.kind { Kind::Day => d > u.local.date(), Kind::Utc if e.start.kind != Kind::Day => at > seconds(u.local), _ => w.local > u.local });
                if over || at >= to || rule.count.is_some_and(|c| seen >= c) { break 'all }
                seen += 1;
                if !each(w) { return }
            }
        }
        for w in extra() { if !each(w) { return } }
    }

    /// The keys of the times that don't take place, or that something replaces.
    fn without(&self, main: &[String], others: &[(String, Range<usize>)]) -> HashSet<String> {
        props(main).filter(|p| p.1.is("EXDATE")).flat_map(|p| self.times(&p.1)).map(|w| self.key(&w)).chain(others.iter().map(|o| o.0.clone())).collect()
    }
    /// Some apps only write the day, also for events with a time.
    fn left_out(&self, without: &HashSet<String>, w: &When) -> bool { !without.is_empty() && (without.contains(&self.key(w)) || without.contains(&self.key(&When { local: w.local, kind: Kind::Day }))) }

    fn cancelled(block: &[String]) -> bool { get(block, "STATUS").is_some_and(|s| s.value.trim().eq_ignore_ascii_case("CANCELLED")) }

    fn span(&self, w: &When, length: i64) -> (At, At) {
        if w.kind == Kind::Day { (At::Day(w.local.date()), At::Day(later(w.local.date(), length / DAY - 1).unwrap_or(w.local.date()))) } else { let a = self.at(w); (At::Time(a), At::Time(a + length)) }
    }

    /// The times that this event takes place in the window. A rule has at most one on each day, and more than
    /// two a day can only come from a text that wants to fill our memory.
    pub fn found(&self, window: &Window) -> Vec<Found> {
        let (main, others) = self.split();
        let most = window.most();
        let mut out = vec![];
        // `false` when there are enough.
        let mut push = |names: &(Arc<str>, Arc<str>), key: String, w: &When, length: i64, repeats: bool| {
            let (from, to) = if w.kind == Kind::Day { window.days } else { window.times };
            let at = self.at(w);
            if at >= to || (at + length <= from && at < from) { return true }
            let (start, end) = self.span(w, length);
            out.push(Found { key, start, end, title: names.0.clone(), place: names.1.clone(), repeats });
            out.len() < most
        };
        let names = |block: &[String]| (label(block, "SUMMARY"), label(block, "LOCATION"));
        if let Some(block) = main.map(|m| &self.lines[m]).filter(|b| !Self::cancelled(b)) {
            if let Some(e) = self.event(block) {
                let (without, names) = (self.without(block, &others), names(block));
                let (from, to) = window.wide();
                self.starts(block, &e, from, to, |w| self.left_out(&without, &w) || push(&names, self.key(&w), &w, e.length, e.repeats));
            }
        }
        for (key, b) in others {
            let block = &self.lines[b];
            if Self::cancelled(block) { continue }
            if let Some(e) = self.event(block) { if !push(&names(block), key, &e.start, e.length, true) { break } }
        }
        out
    }

    /// When it begins and ends, to find it in the database. Without an end, it goes on forever.
    pub fn bounds(&self) -> Option<(i64, Option<i64>)> {
        let (mut first, mut last) = (i64::MAX, Some(i64::MIN));
        for b in self.blocks("VEVENT") {
            let block = &self.lines[b];
            let Some(e) = self.event(block) else { continue };
            let mut most = self.at(&e.start);
            first = first.min(most);
            let end = match &e.rule {
                Some(r) if r.count.is_none() => r.until.as_ref().map(|u| self.at(u) + DAY),
                _ => { self.starts(block, &e, 0, i64::MAX - 4 * DAY, |w| { let at = self.at(&w); first = first.min(at); most = most.max(at); true }); Some(most) }
            };
            last = match (last, end) { (Some(a), Some(b)) => Some(a.max(b.max(most) + e.length)), _ => None };
        }
        (first < i64::MAX).then_some((first, last))
    }

    /// Nothing of it takes place any more.
    pub fn over(&self) -> bool {
        let (main, others) = self.split();
        if others.iter().any(|o| !Self::cancelled(&self.lines[o.1.clone()])) { return false }
        let Some(block) = main.map(|m| &self.lines[m]) else { return true };
        let Some(e) = self.event(block) else { return true };
        let (without, mut left) = (self.without(block, &others), false);
        self.starts(block, &e, 0, i64::MAX - 4 * DAY, |w| { left = !self.left_out(&without, &w); !left });
        !left
    }

    /// The lines of the event at one of its times, when that is, and whether it is there only for this time.
    fn find(&self, key: Option<&str>) -> Option<(Range<usize>, When, bool)> {
        let (main, others) = self.split();
        if let Some((_, b)) = others.iter().find(|o| Some(o.0.as_str()) == key) { return Some((b.clone(), self.time(&self.lines[b.clone()], "DTSTART")?, true)) }
        let main = main?;
        let block = &self.lines[main.clone()];
        let e = self.event(block)?;
        let Some(key) = key else { return Some((main, e.start, false)) };
        let (local, kind) = digits(key)?;
        let at = self.at(&When { local, kind });
        let (without, mut hit) = (self.without(block, &others), None);
        self.starts(block, &e, at - DAY, at + DAY, |w| { if self.key(&w) == key && !self.left_out(&without, &w) { hit = Some(w) } hit.is_none() });
        hit.map(|w| (main, w, false))
    }

    pub fn guests(&self) -> bool { self.blocks("VEVENT").into_iter().any(|b| get(&self.lines[b], "ATTENDEE").is_some()) }

    pub fn details(&self, key: Option<&str>) -> Option<Details> {
        let (b, w, _) = self.find(key)?;
        let block = &self.lines[b];
        let length = self.event(block)?.length;
        let main = self.split().0.and_then(|m| self.event(&self.lines[m]));
        let (start, end) = self.shown(&w, length);
        let mut d = Details {
            key: key.map_or_else(|| self.key(&w), str::to_owned), title: text(block, "SUMMARY"), place: text(block, "LOCATION"), notes: text(block, "DESCRIPTION"), start, end,
            repeats: main.as_ref().is_none_or(|m| m.repeats), repeat: "never", interval: 1, days: vec![], until: None,
            guests: props(block).filter(|p| p.1.is("ATTENDEE")).map(|p| p.1.param("CN").unwrap_or(p.1.value.trim_start_matches("mailto:").trim_start_matches("MAILTO:")).to_owned()).collect(),
        };
        let Some(m) = main.filter(|m| m.repeats) else { return Some(d) };
        d.repeat = "other";
        if let Some(r) = m.rule.filter(|r| r.count.is_none() && r.places.is_empty()) {
            let first = m.start.local.date();
            let weekly = r.every == Every::Week && r.days.iter().all(|x| x.0 == 0);
            let same = r.days.is_empty() && (r.month_days.is_empty() || (r.every == Every::Month || r.every == Every::Year) && r.month_days == [first.day()]) && (r.months.is_empty() || r.every == Every::Year && r.months == [first.month()]);
            if same || weekly && r.month_days.is_empty() && r.months.is_empty() {
                (d.repeat, d.interval) = (r.every.name(), r.interval);
                if r.every == Every::Week { d.days = if r.days.is_empty() { vec![short(first.weekday())] } else { r.days.iter().map(|x| short(x.1)).collect() } }
                d.until = r.until.map(|u| self.to(&u, &m.start.kind).local.date()).map(At::Day);
            }
        }
        Some(d)
    }

    /// A time and its end on the clock of the user.
    fn shown(&self, w: &When, length: i64) -> (String, String) {
        let day = |d: DateTime| d.date().to_string();
        if w.kind == Kind::Day { return (day(w.local), day(plus(w.local, length - DAY).unwrap_or(w.local))) }
        let time = |at: i64| { let d = clock(&self.home, at); format!("{}T{:02}:{:02}", d.date(), d.hour(), d.minute()) };
        (time(self.at(w)), time(self.at(w) + length))
    }

    /// Makes a new event. An error is a code.
    pub fn new(f: &Fields, uid: &str, home: &str, now: i64) -> Result<Ics, &'static str> {
        let mut all = Ics::empty(home);
        all.lines = ["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//ChatTower//EN", "BEGIN:VEVENT", &format!("UID:{uid}"), &When { local: DateTime::constant(1970, 1, 1, 0, 0, 0, 0), kind: all.home_kind() }.line("DTSTART"), "END:VEVENT", "END:VCALENDAR"].map(str::to_owned).to_vec();
        let stamp = stamp(now);
        all.lines.insert(5, format!("CREATED:{stamp}"));
        all.change(None, false, f, now)?;
        Ok(all)
    }

    /// Changes one time of the event, or all of them. An error is a code.
    pub fn change(&mut self, key: Option<&str>, only: bool, f: &Fields, now: i64) -> Result<(), &'static str> {
        const GONE: &str = "not_found";
        let (b, seen, replaced) = self.find(key).ok_or(GONE)?;
        let (start, whole) = written(&f.start).ok_or("bad_time")?;
        let (end, same) = written(&f.end).ok_or("bad_time")?;
        if whole != same || end < start { return Err("bad_time") }
        let length = self.event(&self.lines[b.clone()]).ok_or(GONE)?.length;
        let (was, until) = self.shown(&seen, length);
        // Untouched times stay exactly as they are, also if they have seconds.
        let moved = (was != f.start.trim() || until != f.end.trim()).then(|| {
            let kind = if whole { Kind::Day } else if seen.kind == Kind::Day { self.home_kind() } else { seen.kind.clone() };
            let w = |local| When { local, kind: if whole { Kind::Day } else { self.home_kind() } };
            let (a, z) = (w(start), w(end));
            (self.to(&a, &kind), self.at(&z) - self.at(&a) + if whole { DAY } else { 0 })
        });
        let (main, others) = self.split();
        let repeats = main.as_ref().is_some_and(|m| self.event(&self.lines[m.clone()]).is_some_and(|e| e.repeats));

        if (only && repeats) || main.is_none() {
            let mut block = self.lines[b.clone()].to_vec();
            if !replaced {
                for n in ["RRULE", "RDATE", "EXDATE", "EXRULE", "DURATION"] { set(&mut block, n, None) }
                set(&mut block, "RECURRENCE-ID", Some(seen.line("RECURRENCE-ID")));
                self.put(&mut block, &seen, length);
            }
            if let Some((w, length)) = &moved { self.put(&mut block, w, *length) }
            words(&mut block, f);
            touch(&mut block, now);
            // Others of the same event come after it.
            if replaced { self.lines.splice(b, block); } else { self.lines.splice(b.end..b.end, block); }
            self.add_zones();
            return Ok(());
        }

        let main = main.ok_or(GONE)?;
        let mut block = self.lines[main.clone()].to_vec();
        let e = self.event(&block).ok_or(GONE)?;
        words(&mut block, f);
        // How far everything moves, if all times can just move along.
        let mut shift = None;
        let mut first = e.start.clone();
        if let Some((w, length)) = &moved {
            let by = w.local.duration_since(self.to(&seen, &w.kind).local).as_secs();
            let alike = (w.kind == Kind::Day) == (e.start.kind == Kind::Day);
            let to = if alike { e.start.kind.clone() } else { w.kind.clone() };
            first = When { local: plus(self.to(&e.start, &to).local, by).ok_or("bad_time")?, kind: to };
            if !alike { first.local = first.local.date().to_datetime(w.local.time()) }
            if alike && f.repeat.is_none() { shift = Some(by) }
            self.put(&mut block, &first, *length);
            if let Some(r) = get(&block, "RRULE").map(|r| r.value.to_owned()) { set(&mut block, "RRULE", Some(format!("RRULE:{}", self.follow(&r, &e, &first).ok_or("bad_time")?))) }
        }
        match &f.repeat {
            None => {}
            Some(Repeat::Never) => {
                // What is left is the one that the user was looking at.
                if repeats { let (w, length) = moved.clone().unwrap_or((seen.clone(), length)); self.put(&mut block, &w, length) }
                set(&mut block, "RRULE", None);
            }
            Some(Repeat::Every { what, interval, days, until }) => {
                // Otherwise it would move by an hour when the clocks change.
                if first.kind == Kind::Utc { first = self.to(&first, &self.home_kind()); let length = moved.as_ref().map_or(e.length, |m| m.1); self.put(&mut block, &first, length) }
                let mut rule = format!("RRULE:FREQ={}", what.rule());
                if *interval > 1 { rule += &format!(";INTERVAL={interval}") }
                if let Some(u) = until {
                    if *u < first.local.date() { return Err("bad_time") }
                    let last = When { local: u.to_datetime(first.local.time()), kind: first.kind.clone() };
                    rule += &format!(";UNTIL={}", self.key(&last));
                }
                let own = [first.local.weekday()];
                if *what == Every::Week && !days.is_empty() && days[..] != own {
                    // The first time has to be one of these days.
                    if let Some(d) = (0..7).filter_map(|i| later(first.local.date(), i)).find(|d| days.contains(&d.weekday())) { first.local = d.to_datetime(first.local.time()); let length = moved.as_ref().map_or(e.length, |m| m.1); self.put(&mut block, &first, length) }
                    rule += &format!(";BYDAY={}", days.iter().map(|d| short(*d)).collect::<Vec<_>>().join(","));
                }
                set(&mut block, "RRULE", Some(rule));
            }
        }
        let mut rest: Vec<Vec<String>> = others.iter().map(|o| self.lines[o.1.clone()].to_vec()).collect();
        if let Some(by) = shift.filter(|s| *s != 0) { self.shift(&mut block, &mut rest, &e, by).ok_or("bad_time")? }
        else if f.repeat.is_some() || moved.as_ref().is_some_and(|m| (m.0.kind == Kind::Day) != (e.start.kind == Kind::Day)) {
            // The times that were left out or replaced don't exist any more.
            for n in ["EXDATE", "RDATE"] { set(&mut block, n, None) }
            rest.clear();
        }
        if replaced { for (o, b) in others.iter().zip(&mut rest) { if Some(o.0.as_str()) == key { words(b, f) } } }
        touch(&mut block, now);
        // All of them go back to where the first one was.
        let mut old: Vec<_> = others.into_iter().map(|o| o.1).chain([main]).collect();
        old.sort_by_key(|r| r.start);
        let at = old[0].start;
        for b in old.into_iter().rev() { self.lines.drain(b); }
        self.lines.splice(at..at, block.into_iter().chain(rest.into_iter().flatten()));
        self.add_zones();
        Ok(())
    }

    fn home_kind(&self) -> Kind { if self.home_name == "UTC" { Kind::Utc } else { Kind::Zone(self.home_name.clone()) } }

    fn put(&self, block: &mut Vec<String>, start: &When, length: i64) {
        let end = When { local: clock(self.tz(&start.kind), self.at(start) + length), kind: start.kind.clone() };
        set(block, "DURATION", None);
        set(block, "DTSTART", Some(start.line("DTSTART")));
        set(block, "DTEND", Some(end.line("DTEND")));
    }

    /// Moves the times that are left out, and those that are replaced, together with the event.
    fn shift(&self, block: &mut Vec<String>, rest: &mut [Vec<String>], e: &Event, by: i64) -> Option<()> {
        let kind = &e.start.kind;
        let moved = |w: &When| Some(When { local: plus(self.to(w, kind).local, by)?, kind: kind.clone() });
        for n in ["EXDATE", "RDATE"] {
            let all: Vec<When> = props(block).filter(|p| p.1.is(n)).flat_map(|p| self.times(&p.1)).collect();
            if all.is_empty() { continue }
            set(block, n, None);
            for w in &all { block.insert(end(block), moved(w)?.line(n)) }
        }
        for b in rest.iter_mut() {
            let (id, old) = (self.time(b, "RECURRENCE-ID")?, self.event(b)?);
            set(b, "RECURRENCE-ID", Some(moved(&id)?.line("RECURRENCE-ID")));
            self.put(b, &When { local: plus(old.start.local, if old.start.kind == Kind::Day { by / DAY * DAY } else { by })?, kind: old.start.kind.clone() }, old.length);
        }
        Some(())
    }

    /// The rule, once the event has moved to `new`.
    fn follow(&self, rule: &str, e: &Event, new: &When) -> Option<String> {
        let days = e.start.local.date().duration_until(new.local.date()).as_secs() / DAY;
        let weekly = e.rule.as_ref().is_some_and(|r| r.every == Every::Week);
        let until = |v: &str| {
            let (local, kind) = digits(v)?;
            let old = When { local, kind };
            let last = if old.kind == Kind::Day || new.kind == Kind::Day { When { local: later(self.to(&old, &e.start.kind).local.date(), days)?.to_datetime(Time::midnight()), kind: Kind::Day } }
                else { When { local: plus(self.to(&old, &e.start.kind).local, new.local.duration_since(e.start.local).as_secs())?, kind: new.kind.clone() } };
            if last.kind == Kind::Any { last.line("").strip_prefix(':').map(str::to_owned) } else { Some(self.key(&last)) }
        };
        Some(rule.split(';').filter_map(|p| p.split_once('=').map(|(k, v)| (p, k.to_ascii_uppercase(), v))).filter_map(|(p, k, v)| match k.as_str() {
            "UNTIL" => until(v).map(|u| format!("UNTIL={u}")),
            "BYDAY" if days != 0 && weekly => Some(format!("BYDAY={}", v.split(',').filter_map(weekday).map(|d| short(d.wrapping_add(days))).collect::<Vec<_>>().join(","))),
            // From now on, it follows the new day.
            "BYDAY" | "BYMONTHDAY" | "BYMONTH" | "BYSETPOS" if days != 0 && !weekly => None,
            _ => Some(p.to_owned()),
        }).collect::<Vec<_>>().join(";"))
    }

    /// Takes one time out. Check `over` then.
    pub fn leave_out(&mut self, key: &str, now: i64) -> Option<()> {
        let (b, w, replaced) = self.find(Some(key))?;
        let main = self.split().0;
        if let Some(m) = main {
            let kind = self.event(&self.lines[m.clone()])?.start.kind;
            let w = if replaced { self.time(&self.lines[b.clone()], "RECURRENCE-ID")? } else { w };
            let mut block = self.lines[m.clone()].to_vec();
            block.insert(end(&block), self.to(&w, &kind).line("EXDATE"));
            touch(&mut block, now);
            if replaced && b.start > m.start { self.lines.drain(b); self.lines.splice(m, block); } else { self.lines.splice(m, block); if replaced { self.lines.drain(b); } }
        } else { self.lines.drain(b); }
        Some(())
    }

    /// Describes the zones that the events use and the text doesn't explain yet.
    fn add_zones(&mut self) {
        let has: Vec<String> = self.blocks("VTIMEZONE").into_iter().filter_map(|b| get(&self.lines[b], "TZID").map(|p| p.value.to_owned())).collect();
        let mut new: Vec<(String, i16)> = vec![];
        for b in self.blocks("VEVENT") { for (_, p) in props(&self.lines[b]) { if let (Some(z), Some(w)) = (p.param("TZID"), digits(p.value.split(',').next().unwrap_or(""))) { if !has.iter().any(|h| h == z) && !new.iter().any(|n| n.0 == z) { new.push((z.into(), w.0.year())) } } } }
        for (name, year) in new {
            let Some(tz) = zone(&name) else { continue };
            let at = self.lines.iter().skip(1).position(|l| l.starts_with("BEGIN:")).map_or(1, |i| i + 1);
            self.lines.splice(at..at, describe(&name, &tz, year));
            if !self.zones.iter().any(|z| z.0 == name) { self.zones.push((name, tz)) }
        }
    }
}

pub fn stamp(now: i64) -> String { let l = When { local: clock(&TimeZone::UTC, now), kind: Kind::Utc }.line(""); l[1..].into() }

/// Every change has a number, so that other apps see which one is newer.
fn touch(block: &mut Vec<String>, now: i64) {
    let (s, n) = (stamp(now), get(block, "SEQUENCE").and_then(|p| p.value.trim().parse::<u32>().ok()).map_or(0, |n| n.saturating_add(1)));
    set(block, "DTSTAMP", Some(format!("DTSTAMP:{s}")));
    set(block, "LAST-MODIFIED", Some(format!("LAST-MODIFIED:{s}")));
    set(block, "SEQUENCE", Some(format!("SEQUENCE:{n}")));
}

fn words(block: &mut Vec<String>, f: &Fields) {
    for (name, new) in [("SUMMARY", &f.title), ("LOCATION", &f.place), ("DESCRIPTION", &f.notes)] {
        let new = new.trim().replace("\r\n", "\n");
        if text(block, name).trim() == new { continue }
        set(block, name, (!new.is_empty()).then(|| format!("{name}:{}", escaped(&new))));
        // The same notes as HTML, which would still say the old ones.
        if name == "DESCRIPTION" { set(block, "X-ALT-DESC", None) }
    }
}

/// Like P1DT2H30M, in seconds.
fn duration(s: &str) -> Option<i64> {
    let (mut sum, mut n) = (0i64, 0i64);
    for c in s.trim().trim_start_matches('+').strip_prefix('P')?.chars() {
        if let Some(d) = c.to_digit(10) { n = n.checked_mul(10)?.checked_add(i64::from(d))?; continue }
        sum = sum.checked_add(n.checked_mul(match c { 'W' => 7 * DAY, 'D' => DAY, 'H' => 3600, 'M' => 60, 'S' => 1, 'T' => 0, _ => return None })?)?;
        n = 0;
    }
    Some(sum)
}

/// A zone for apps that don't know its name: when the clocks change, from the year before on.
fn describe(name: &str, tz: &TimeZone, year: i16) -> Vec<String> {
    let offset = |s: i32| { let a = s.abs(); format!("{}{:02}{:02}{}", if s < 0 { '-' } else { '+' }, a / 3600, a / 60 % 60, if a % 60 > 0 { format!("{:02}", a % 60) } else { String::new() }) };
    let from = Timestamp::from_second(instant(&TimeZone::UTC, DateTime::constant(year.clamp(1971, 2200) - 1, 1, 1, 0, 0, 0, 0))).unwrap_or(Timestamp::UNIX_EPOCH);
    let info = tz.to_offset_info(from);
    // The clocks change on the same days again after 28 years.
    let mut all: Vec<(DateTime, i32, i32, bool, String)> = vec![];
    let mut before = info.offset().seconds();
    for t in tz.following(from).take(56) {
        let to = t.offset().seconds();
        all.push((clock(&TimeZone::UTC, t.timestamp().as_second() + i64::from(before)), before, to, tz.to_offset_info(t.timestamp()).dst() == Dst::Yes, t.abbreviation().into()));
        before = to;
    }
    let mut out = vec!["BEGIN:VTIMEZONE".into(), format!("TZID:{name}")];
    let mut part = |kind: &str, start: DateTime, from: i32, to: i32, name: &str, more: Vec<String>| {
        out.push(format!("BEGIN:{kind}"));
        out.push(When { local: start, kind: Kind::Any }.line("DTSTART"));
        out.extend([format!("TZOFFSETFROM:{}", offset(from)), format!("TZOFFSETTO:{}", offset(to)), format!("TZNAME:{name}")]);
        out.extend(more);
        out.push(format!("END:{kind}"));
    };
    if all.is_empty() { part("STANDARD", DateTime::constant(1970, 1, 1, 0, 0, 0, 0), before, before, info.abbreviation(), vec![]) }
    for dst in [true, false] {
        let some: Vec<_> = all.iter().filter(|t| t.3 == dst).collect();
        let Some(first) = some.first() else { continue };
        let kind = if dst { "DAYLIGHT" } else { "STANDARD" };
        let d = first.0;
        let alike = some.len() == 28 && some.iter().all(|t| (t.0.month(), t.0.weekday(), t.0.time(), t.1, t.2) == (d.month(), d.weekday(), d.time(), first.1, first.2));
        let (low, high) = some.iter().fold((31, 1), |(a, z), t| (a.min(t.0.day()), z.max(t.0.day())));
        let day = short(d.weekday());
        let rule = if alike && high - low < 7 {
            let days = if low % 7 == 1 { format!("BYDAY={}{day}", low / 7 + 1) } else if high == d.days_in_month() { format!("BYDAY=-1{day}") } else { format!("BYMONTHDAY={};BYDAY={day}", (low..low + 7).map(|n| n.to_string()).collect::<Vec<_>>().join(",")) };
            vec![format!("RRULE:FREQ=YEARLY;BYMONTH={};{days}", d.month())]
        } else { some.iter().skip(1).take(10).map(|t| When { local: t.0, kind: Kind::Any }.line("RDATE")).collect() };
        part(kind, d, first.1, first.2, &first.4, rule);
    }
    out.push("END:VTIMEZONE".into());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ics(body: &str) -> Ics { Ics::parse(&format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{}\r\nEND:VCALENDAR\r\n", body.trim().replace('\n', "\r\n")), "Asia/Jerusalem").unwrap() }
    fn event(body: &str) -> Ics { ics(&format!("BEGIN:VEVENT\nUID:1\n{}\nBEGIN:VALARM\nTRIGGER:-PT5M\nDESCRIPTION:Alarm\nEND:VALARM\nEND:VEVENT", body.trim())) }
    fn window(from: &str, to: &str) -> Window { Window::new(day(from).unwrap(), day(to).unwrap(), &zone("Asia/Jerusalem").unwrap()) }
    /// Every time on the clock of the user, in order.
    fn list(i: &Ics, from: &str, to: &str) -> Vec<String> {
        let mut all = i.found(&window(from, to));
        all.sort_by_key(|f| match f.start { At::Day(d) => seconds(d.to_datetime(Time::midnight())), At::Time(t) => t });
        all.iter().map(|f| { let d = i.details(Some(&f.key)).unwrap(); format!("{}-{} {}", d.start, d.end.split('T').nth(1).unwrap_or(&d.end), f.title) }).collect()
    }
    fn fields(i: &Ics, key: Option<&str>) -> Fields { let d = i.details(key).unwrap(); Fields { title: d.title, place: d.place, notes: d.notes, start: d.start, end: d.end, repeat: None } }
    /// Reads its own text again, as the app does after every change.
    fn again(i: Ics) -> Ics { let t = i.text(); assert!(t.split("\r\n").all(|l| l.len() <= 75) && t.ends_with("END:VCALENDAR\r\n")); Ics::parse(&t, "Asia/Jerusalem").unwrap() }

    #[test]
    fn rules_give_the_same_days_as_dateutil() {
        // Made with python-dateutil: the first day, the rule, how many there are before 2036, their sum, and the first four.
        for l in include_str!("ical_rules.txt").lines() {
            let p: Vec<&str> = l.split(' ').collect();
            let i = event(&format!("DTSTART:{}T100000\nRRULE:{}", p[0], p[1]));
            let (mut n, mut sum, mut first) = (0, 0, vec![]);
            let b = &i.lines[i.blocks("VEVENT")[0].clone()];
            let e = i.event(b).unwrap();
            assert!(e.rule.is_some(), "{l}");
            i.starts(b, &e, 0, 2082758400, |w| { n += 1; sum += seconds(w.local).div_euclid(DAY); if n <= 4 { first.push(i.to(&w, &Kind::Day).line("X")[13..].to_owned()) } true });
            assert_eq!((n.to_string().as_str(), sum.to_string().as_str(), first.join(",").as_str()), (p[2], p[3], p[4]), "{l}");
            // Skipping what is long over must not change what comes after it.
            let all = |from: &str| list(&i, from, "2035-01-01");
            let late = all("2033-02-10");
            assert!(all("2020-01-01").ends_with(&late), "{l}");
        }
    }

    #[test]
    fn hostile_events_stay_small() {
        // Once aborted the server: a long title, and the same day 700 times, made each time a copy of the title.
        let long = "x".repeat(11_500);
        let i = event(&format!("DTSTART;VALUE=DATE:20260105\nRDATE;VALUE=DATE:{}\nSUMMARY:{long}\nLOCATION:\\,{}", vec!["20260106"; 700].join(","), "x".repeat(4000)));
        assert!(i.text().len() <= MAX);
        let all = i.found(&window("2026-01-01", "2026-02-01"));
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|f| f.title.len() == TITLE + '…'.len_utf8() && f.title.ends_with('…') && f.place.starts_with(",x") && Arc::ptr_eq(&f.title, &all[0].title)));
        // Many different times, all on one day.
        let times: Vec<String> = (0..1300).map(|n| format!("20260106T{:02}{:02}00Z", n / 60 % 24, n % 60)).collect();
        let i = event(&format!("DTSTART:20260105T100000Z\nRDATE:{}\nSUMMARY:x", times.join(",")));
        assert!(i.text().len() <= MAX);
        assert_eq!(i.found(&window("2026-01-01", "2026-02-01")).len(), 2 * 33);
        // Short titles and those with escapes stay as they are.
        let i = event("DTSTART;VALUE=DATE:20260105\nSUMMARY:a\\, b\\nc");
        assert_eq!(&*i.found(&window("2026-01-01", "2026-02-01"))[0].title, "a, b\nc");
    }

    #[test]
    fn times_follow_the_clock_of_their_zone() {
        let i = event("DTSTART;TZID=Europe/Berlin:20260325T090000\nDTEND;TZID=Europe/Berlin:20260325T100000\nRRULE:FREQ=DAILY;COUNT=7\nSUMMARY:A\\, b\\nc");
        // Israel changes its clocks on Friday the 27th, Berlin on Sunday the 29th.
        assert_eq!(list(&i, "2026-03-26", "2026-03-31"), ["2026-03-26T10:00-11:00 A, b\nc", "2026-03-27T11:00-12:00 A, b\nc", "2026-03-28T11:00-12:00 A, b\nc", "2026-03-29T10:00-11:00 A, b\nc", "2026-03-30T10:00-11:00 A, b\nc"]);
        let one = |s: &str| list(&event(s), "2026-07-01", "2026-07-03");
        assert_eq!(one("DTSTART:20260701T060000Z\nDURATION:PT1H30M\nSUMMARY:x"), ["2026-07-01T09:00-10:30 x"]);
        assert_eq!(one("DTSTART:20260701T060000\nSUMMARY:x"), ["2026-07-01T06:00-06:00 x"]);
        assert_eq!(one("DTSTART;TZID=\"/mozilla.org/2007_1/Europe/Berlin\":20260701T060000\nSUMMARY:x"), ["2026-07-01T07:00-07:00 x"]);
        // Over midnight, and a day that isn't in UTC.
        assert_eq!(one("DTSTART:20260630T200000Z\nDTEND:20260630T213000Z\nSUMMARY:x"), ["2026-06-30T23:00-00:30 x"]);
        assert_eq!(one("DTSTART;VALUE=DATE:20260629\nDTEND;VALUE=DATE:20260702\nSUMMARY:x"), ["2026-06-29-2026-07-01 x"]);
        assert_eq!(one("DTSTART;VALUE=DATE:20260629\nDTEND;VALUE=DATE:20260701\nSUMMARY:x"), [""; 0]);
        assert_eq!(one("DTSTART;VALUE=DATE:20260702"), ["2026-07-02-2026-07-02 "]);
        assert_eq!(one("DTSTART;VALUE=DATE:20260703"), [""; 0]);
    }

    #[test]
    fn zones_of_other_apps() {
        let outlook = "BEGIN:VTIMEZONE\nTZID:W. Europe Standard Time\nBEGIN:STANDARD\nDTSTART:16010101T030000\nTZOFFSETFROM:+0200\nTZOFFSETTO:+0100\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=10\nEND:STANDARD\nBEGIN:DAYLIGHT\nDTSTART:16010101T020000\nTZOFFSETFROM:+0100\nTZOFFSETTO:+0200\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=3\nEND:DAYLIGHT\nEND:VTIMEZONE\nBEGIN:VEVENT\nUID:1\nDTSTART;TZID=W. Europe Standard Time:20261024T090000\nDURATION:PT1H\nRRULE:FREQ=DAILY;COUNT=3\nEND:VEVENT";
        // Both change on the 25th.
        assert_eq!(list(&ics(outlook), "2026-10-01", "2026-11-01"), ["2026-10-24T10:00-11:00 ", "2026-10-25T10:00-11:00 ", "2026-10-26T10:00-11:00 "]);
        for name in ["Europe/Berlin", "America/New_York", "Asia/Jerusalem", "Asia/Tokyo", "Africa/Casablanca", "Australia/Lord_Howe", "America/Sao_Paulo"] {
            // Described by us under another name, a zone has to mean the same.
            let mut lines = vec!["BEGIN:VCALENDAR".to_owned()];
            lines.extend(describe("Mine", &zone(name).unwrap(), 2026));
            let all = lines.join("\n");
            let i = Ics { lines, ..Ics::empty("UTC") };
            // Rules with days of the month have no POSIX form, so only their days are checked.
            if all.contains("RDATE") || all.contains("BYMONTHDAY") { continue }
            let mine = i.resolve("Mine").unwrap_or_else(|| panic!("{name}\n{all}"));
            for t in (0..400).map(|d| 1_780_000_000 + d * 80_000) { assert_eq!(clock(&mine, t), clock(&zone(name).unwrap(), t), "{name} {t}\n{all}"); }
        }
        let israel = describe("Asia/Jerusalem", &zone("Asia/Jerusalem").unwrap(), 2026).join("\n");
        assert!(israel.contains("BEGIN:DAYLIGHT\nDTSTART:20250328T020000\nTZOFFSETFROM:+0200\nTZOFFSETTO:+0300\nTZNAME:IDT\nRRULE:FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=23,24,25,26,27,28,29;BYDAY=FR"), "{israel}");
        assert!(israel.contains("RRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU"), "{israel}");
    }

    const WEEKLY: &str = "BEGIN:VEVENT\nUID:1\nDTSTART;TZID=Asia/Jerusalem:20260601T100000\nDTEND;TZID=Asia/Jerusalem:20260601T110000\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE;UNTIL=20260617T070000Z\nEXDATE;TZID=Asia/Jerusalem:20260603T100000\nSUMMARY:Team\nX-OTHER;A=\"x:y\":kept\nEND:VEVENT\nBEGIN:VEVENT\nUID:1\nRECURRENCE-ID:20260608T070000Z\nDTSTART;TZID=Asia/Jerusalem:20260609T120000\nDTEND;TZID=Asia/Jerusalem:20260609T130000\nSUMMARY:Team late\nEND:VEVENT\nBEGIN:VEVENT\nUID:1\nRECURRENCE-ID;TZID=Asia/Jerusalem:20260610T100000\nDTSTART;TZID=Asia/Jerusalem:20260610T100000\nSTATUS:CANCELLED\nEND:VEVENT";

    #[test]
    fn single_times_can_differ() {
        let i = ics(WEEKLY);
        let june = |i: &Ics| list(i, "2026-06-01", "2026-07-01");
        assert_eq!(june(&i), ["2026-06-01T10:00-11:00 Team", "2026-06-09T12:00-13:00 Team late", "2026-06-15T10:00-11:00 Team", "2026-06-17T10:00-11:00 Team"]);
        assert_eq!(i.bounds(), Some((1780297200, Some(1781679600 + DAY + 3600))));
        let d = i.details(Some("20260615T070000Z")).unwrap();
        assert_eq!((d.repeat, d.interval, d.days, d.until, d.repeats), ("week", 1, vec!["MO", "WE"], Some(At::Day(day("2026-06-17").unwrap())), true));
        assert!(i.details(Some("20260603T070000Z")).is_none() && i.details(Some("20260616T070000Z")).is_none());

        // Only one.
        let mut a = ics(WEEKLY);
        let f = Fields { title: "Special".into(), start: "2026-06-16T09:00".into(), end: "2026-06-16T09:30".into(), ..fields(&a, Some("20260615T070000Z")) };
        a.change(Some("20260615T070000Z"), true, &f, 0).unwrap();
        let mut a = again(a);
        assert_eq!(june(&a), ["2026-06-01T10:00-11:00 Team", "2026-06-09T12:00-13:00 Team late", "2026-06-16T09:00-09:30 Special", "2026-06-17T10:00-11:00 Team"]);
        // It can be changed again, and taken out.
        a.change(Some("20260615T070000Z"), true, &Fields { notes: "n".into(), ..fields(&a, Some("20260615T070000Z")) }, 0).unwrap();
        assert_eq!(a.details(Some("20260615T070000Z")).unwrap().notes, "n");
        for k in ["20260615T070000Z", "20260601T070000Z"] { a.leave_out(k, 0).unwrap(); a = again(a) }
        assert_eq!(june(&a), ["2026-06-09T12:00-13:00 Team late", "2026-06-17T10:00-11:00 Team"]);
        assert!(!a.over());
        for k in ["20260608T070000Z", "20260617T070000Z"] { a.leave_out(k, 0).unwrap() }
        assert!(a.over() && a.leave_out("20260617T070000Z", 0).is_none());
    }

    #[test]
    fn changes_for_all_times() {
        let june = |i: &Ics| list(i, "2026-06-01", "2026-07-01");
        // A day and an hour later, also what was left out or differs.
        let mut a = ics(WEEKLY);
        let f = Fields { start: "2026-06-16T11:00".into(), end: "2026-06-16T12:00".into(), ..fields(&a, Some("20260615T070000Z")) };
        a.change(Some("20260615T070000Z"), false, &f, 0).unwrap();
        let a = again(a);
        assert_eq!(june(&a), ["2026-06-02T11:00-12:00 Team", "2026-06-10T13:00-14:00 Team late", "2026-06-16T11:00-12:00 Team", "2026-06-18T11:00-12:00 Team"]);
        assert!(a.text().contains("RRULE:FREQ=WEEKLY;BYDAY=TU,TH;UNTIL=20260618T080000Z") && a.text().contains("X-OTHER;A=\"x:y\":kept"));
        // Only a name: everything else stays, letter by letter.
        let mut a = ics(WEEKLY);
        a.change(Some("20260601T070000Z"), false, &Fields { title: "New".into(), ..fields(&a, Some("20260601T070000Z")) }, 1780297200).unwrap();
        assert_eq!(a.text().replace("\r\n", "\n"), ics(WEEKLY).text().replace("\r\n", "\n").replacen("SUMMARY:Team\nX-OTHER;A=\"x:y\":kept\n", "SUMMARY:New\nX-OTHER;A=\"x:y\":kept\nDTSTAMP:20260601T070000Z\nLAST-MODIFIED:20260601T070000Z\nSEQUENCE:0\n", 1).replacen("BEGIN:VEVENT", &(describe("Asia/Jerusalem", &a.home, 2026).join("\n") + "\nBEGIN:VEVENT"), 1));
        // Another rule, whole days, and no rule any more.
        let rule = |what, interval, days: &[&str], until: &str| Some(Repeat::Every { what, interval, days: days.iter().filter_map(|d| weekday(d)).collect(), until: day(until) });
        let mut a = ics(WEEKLY);
        a.change(Some("20260615T070000Z"), false, &Fields { repeat: rule(Every::Week, 2, &["WE"], "2026-06-30"), ..fields(&a, Some("20260615T070000Z")) }, 0).unwrap();
        let mut a = again(a);
        assert_eq!(june(&a), ["2026-06-03T10:00-11:00 Team", "2026-06-17T10:00-11:00 Team"]);
        a.change(Some("20260617T070000Z"), false, &Fields { start: "2026-06-18".into(), end: "2026-06-19".into(), ..fields(&a, Some("20260617T070000Z")) }, 0).unwrap();
        let mut a = again(a);
        assert_eq!(a.found(&window("2026-06-01", "2026-07-01")).iter().map(|f| f.start).collect::<Vec<_>>(), [At::Day(day("2026-06-04").unwrap()), At::Day(day("2026-06-18").unwrap())]);
        assert_eq!(a.details(Some("20260618")).unwrap().until, Some(At::Day(day("2026-07-01").unwrap())));
        a.change(Some("20260618"), false, &Fields { repeat: Some(Repeat::Never), ..fields(&a, Some("20260618")) }, 0).unwrap();
        assert_eq!(june(&again(a)), ["2026-06-18-2026-06-19 Team"]);
    }

    #[test]
    fn small_things() {
        for (s, before, end) in [("2026-12-31T23:30", None, Some("2027-01-01T00:30")), ("2026-12-31", None, Some("2026-12-31")), ("2026-12-31", Some(("2026-01-01", "2026-01-03")), Some("2027-01-02")), ("2026-12-31T10:00", Some(("2026-01-01", "2026-01-03")), Some("2026-12-31T11:00")), ("2026-12-31T10:00", Some(("2026-01-01T09:00", "2026-01-01T09:15")), Some("2026-12-31T10:15")), ("soon", None, None)] { assert_eq!(ends(s, before).as_deref(), end, "{s}") }
        let read = |what: &str, n, days: &[&str], until| Repeat::read(what, n, &days.iter().map(|d| d.to_string()).collect::<Vec<_>>(), until);
        assert!(matches!(read("never", Some(0), &["XX"], None), Ok(Repeat::Never)));
        assert!(matches!(read("week", None, &["mo", "SU"], Some("2026-12-31")), Ok(Repeat::Every { what: Every::Week, interval: 1, days, until: Some(_) }) if days == [Weekday::Monday, Weekday::Sunday]));
        assert!(matches!(read("day", Some(2), &["MO"], Some("")), Ok(Repeat::Every { interval: 2, days, until: None, .. }) if days.is_empty()));
        for bad in [read("hour", None, &[], None), read("day", Some(0), &[], None), read("week", None, &["M"], None), read("day", None, &[], Some("2026-12-31T10:00"))] { assert!(bad.is_err()) }
        assert_eq!((weekday_name(day("2026-12-20").unwrap()), shown(&zone("Asia/Jerusalem").unwrap(), At::Time(1_797_768_000)).as_str()), ("Sun", "2026-12-20T14:00"));
    }

    #[test]
    fn new_events() {
        let f = |start: &str, end: &str, repeat| Fields { title: "Grüße, שלום; \\ \"x\"".repeat(6), place: "Here".into(), notes: "a\nb".into(), start: start.into(), end: end.into(), repeat };
        let new = |f: &Fields| Ics::new(f, "uid", "Asia/Jerusalem", 0);
        let i = again(new(&f("2026-03-26T10:00", "2026-03-26T11:30", Some(Repeat::Every { what: Every::Day, interval: 1, days: vec![], until: day("2026-03-28") }))).unwrap());
        let d = i.details(None).unwrap();
        assert_eq!((d.title.as_str(), d.notes.as_str(), d.start.as_str(), d.end.as_str(), d.repeat, d.until), ("Grüße, שלום; \\ \"x\"".repeat(6).as_str(), "a\nb", "2026-03-26T10:00", "2026-03-26T11:30", "day", Some(At::Day(day("2026-03-28").unwrap()))));
        assert_eq!(i.found(&window("2026-03-01", "2026-04-01")).len(), 3);
        assert!(i.text().contains("BEGIN:VTIMEZONE\r\nTZID:Asia/Jerusalem\r\n"));
        let i = again(new(&f("2026-03-26", "2026-03-26", None)).unwrap());
        assert!(i.text().contains("\r\nDTSTART;VALUE=DATE:20260326\r\n") && i.text().contains("\r\nDTEND;VALUE=DATE:20260327\r\n"));
        for (a, b) in [("2026-03-26", "2026-03-25"), ("2026-03-26T10:00", "2026-03-26"), ("", ""), ("2026-13-01", "2026-13-01"), ("2026-03-26T25:00", "2026-03-27T10:00"), ("tomorrow", "tomorrow"), ("0001-01-01", "0001-01-01"), ("2026-03-26T10:00Z", "2026-03-26T11:00Z")] { assert_eq!(new(&f(a, b, None)).err(), Some("bad_time"), "{a} {b}") }
    }

    #[test]
    fn strange_texts_do_no_harm() {
        for t in ["", "x", "BEGIN:VCALENDAR", "BEGIN:VEVENT\nEND:VEVENT", "BEGIN:VEVENT\nDTSTART:x\nEND:VEVENT", "END:VEVENT\nBEGIN:VEVENT\nDTSTART:20260101\nRRULE:FREQ=SECONDLY\nEND:VEVENT", "BEGIN:VEVENT\nDTSTART:99991231T235959\nRRULE:FREQ=YEARLY;COUNT=99999\nDURATION:P99999999999999999999D\nEND:VEVENT",
            "BEGIN:VEVENT\nDTSTART:00010101\nRRULE:FREQ=MONTHLY;BYMONTH=2;BYMONTHDAY=30;COUNT=5\nEND:VEVENT", "BEGIN:VEVENT\nDTSTART:20260101\nRRULE:FREQ=DAILY;INTERVAL=0\nEXDATE:שלום\nEND:VEVENT", "BEGIN:VEVENT\nDTSTART;TZID=\":20260101\nRRULE:FREQ=WEEKLY;BYDAY=ש\nRECURRENCE-ID:20260101T99\nEND:VEVENT"] {
            let Some(mut i) = Ics::parse(t, "Nowhere/Else") else { continue };
            i.found(&window("2026-01-01", "2026-02-01")); i.bounds(); i.over(); i.guests(); i.details(None); i.text();
            let _ = i.change(None, false, &Fields { title: "x".into(), place: "".into(), notes: "".into(), start: "2026-01-01T10:00".into(), end: "2026-01-01T10:00".into(), repeat: None }, 0);
            i.leave_out("20260101", 0);
        }
        let i = event("DTSTART:20260101T100000\nRRULE:FREQ=MINUTELY\nSUMMARY:x");
        assert_eq!((i.found(&window("2026-01-01", "2026-02-01")).len(), i.details(None).unwrap().repeat), (1, "other"));
    }
}
