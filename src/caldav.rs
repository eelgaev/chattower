//! Speaks to calendar servers (RFC 4791). Answers are read as they arrive, because a list of events can be long.

use crate::{client::{err, Call, Error, Response, Result, Url}, files::base64, ical, xml::{escape, Found, Xml}, App};

pub struct Login<'a> { pub username: &'a str, pub secret: &'a str }

/// What an answer says about one thing on the server.
#[derive(Default, Debug, PartialEq)]
pub struct Item {
    pub href: String, pub etag: String,
    pub data: Option<String>,
    /// The event is longer than `ical::MAX`.
    pub long: bool,
    status: String,
    principal: Option<String>, homes: Vec<String>,
    calendar: bool, kinds: Vec<String>, rights: Option<Vec<String>>,
    pub name: String, pub color: String, pub version: String,
}
impl Item {
    /// It is a calendar, and has events and not only tasks.
    pub fn has_events(&self) -> bool { self.calendar && (self.kinds.is_empty() || self.kinds.iter().any(|k| k.eq_ignore_ascii_case("VEVENT"))) }
    pub fn writable(&self) -> bool { self.rights.as_ref().is_none_or(|r| r.iter().any(|r| ["all", "write", "write-content", "bind"].contains(&r.as_str()))) }
    /// The server says with this that it left something out of the list.
    pub fn cut(&self) -> bool { self.status.contains("507") }
}

/// An answer, item by item.
pub struct Items { response: Response, xml: Xml, item: Item }
impl Items {
    fn new(response: Response) -> Items { Items { response, xml: Xml::default(), item: Item::default() } }

    /// The next few items, or `None` at the end.
    pub async fn next(&mut self) -> Result<Option<Vec<Item>>> {
        let (mut b, mut out) = (Vec::new(), Vec::new());
        loop {
            let Ok(more) = tokio::time::timeout(std::time::Duration::from_secs(60), self.response.read(&mut b)).await else { return err("server_timeout", "the server stopped in the middle of its answer") };
            if !more? { return if self.xml.complete() { Ok(None) } else { err("server_protocol", "the answer is not complete XML") } }
            let item = &mut self.item;
            self.xml.feed(&b, &mut |f| if read(item, f) { out.push(std::mem::take(item)) });
            if !out.is_empty() { return Ok(Some(out)) }
            b.clear();
        }
    }
}

/// Takes what is in the answer; `true` when an item is complete.
fn read(i: &mut Item, f: Found) -> bool {
    const ITEM: &str = "/multistatus/response";
    const PROP: &str = "/multistatus/response/propstat/prop/";
    match f {
        Found::Begin(p) => if let Some(p) = p.strip_prefix(PROP) {
            if p == "resourcetype/calendar" { i.calendar = true }
            if p == "current-user-privilege-set" { i.rights.get_or_insert_default(); }
            if let (Some(r), Some(p)) = (&mut i.rights, p.strip_prefix("current-user-privilege-set/privilege/")) { r.push(p.into()) }
        },
        Found::Attribute(p, "name", v) => if p.strip_prefix(PROP) == Some("supported-calendar-component-set/comp") { i.kinds.push(v.into()) },
        Found::Attribute(..) => {}
        Found::End(ITEM, _) => return true,
        Found::End(p, text) => {
            let t = || text.unwrap_or("").trim().to_owned();
            match p.strip_prefix(PROP) {
                Some("getetag") => i.etag = t(),
                Some("calendar-data") => { i.long = text.is_none(); i.data = text.filter(|t| !t.trim().is_empty()).map(str::to_owned) }
                Some("displayname") => i.name = t(),
                Some("calendar-color") => i.color = t(),
                Some("getctag") if !t().is_empty() => i.version = t(),
                Some("sync-token") if i.version.is_empty() => i.version = t(),
                Some("current-user-principal/href") => i.principal = Some(t()).filter(|t| !t.is_empty()),
                Some("calendar-home-set/href") => if !t().is_empty() { i.homes.push(t()) },
                _ if p == "/multistatus/response/href" => i.href = t(),
                _ if p == "/multistatus/response/status" => i.status = t(),
                _ => {}
            }
        }
    }
    false
}

/// `headers` are complete lines.
async fn send(app: &App, l: &Login<'_>, to: &Url, method: &str, headers: &str, body: &str) -> Result<Response> {
    let headers = format!("{headers}authorization: Basic {}\r\n", base64(format!("{}:{}", l.username, l.secret).as_bytes()));
    let mut call = Call::open(app, to, method, &headers, body.len()).await?;
    call.write(body.as_bytes()).await?;
    match tokio::time::timeout(std::time::Duration::from_secs(60), call.response()).await { Ok(r) => r, Err(_) => err("server_timeout", "the server did not answer in time") }
}

async fn check(r: &mut Response) -> Result<()> {
    let found = r.check().await;
    if r.status == 401 { return err("calendar_login", "401") }
    // Only 401 is about the password.
    found.map_err(|e| if e.code == "server_key" { Error { code: "server_status", ..e } } else { e })
}

/// Asks for properties, and goes where the server sends us. `to` is the final address then.
async fn ask(app: &App, l: &Login<'_>, to: &mut Url, method: &str, depth: u8, body: &str) -> Result<Items> {
    if to.path.is_empty() { to.path = "/".into() }
    for _ in 0..5 {
        let mut r = send(app, l, to, method, &format!("content-type: application/xml; charset=utf-8\r\ndepth: {depth}\r\n"), &format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>{body}")).await?;
        if matches!(r.status, 301 | 302 | 303 | 307 | 308) {
            let Some(next) = r.location.as_deref().and_then(|n| to.join(n)) else { return check(&mut r).await.and(err("server_status", "a redirect to an address that is not safe")) };
            *to = moved(to, next)?;
            continue;
        }
        check(&mut r).await?;
        return if r.status == 207 { Ok(Items::new(r)) } else { err("server_protocol", format!("{}: this is not a calendar server", r.status)) };
    }
    err("server_status", "too many redirects")
}

/// Where a redirect leads, if the password may go there too. Another server would get it with every request
/// after this one, so the user enters that address themselves. A server of the same name over HTTPS is fine:
/// services like Fastmail send example.com/.well-known/caldav on to caldav.example.com.
fn moved(from: &Url, mut to: Url) -> Result<Url> {
    let under = to.is_private() && to.host().len() > from.host().len() && to.host()[..to.host().len() - from.host().len()].ends_with('.')
        && to.host()[to.host().len() - from.host().len()..].eq_ignore_ascii_case(from.host()) && from.host().contains('.');
    if !from.shares_key(&to) && !under { return err("server_status", format!("it moved to another server, {to}; enter that address")) }
    to.outside = from.outside;
    Ok(to)
}

/// Where the server lists the calendars of this user. The address may be any of the server's.
pub async fn home(app: &App, l: &Login<'_>, address: &Url) -> Result<Url> {
    const WHO: &str = r#"<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:current-user-principal/><c:calendar-home-set/><d:resourcetype/></d:prop></d:propfind>"#;
    let mut problem = None;
    for path in ["", "/.well-known/caldav", "/"] {
        let Some(mut at) = (if path.is_empty() { Some(address.clone()) } else { address.join(path) }) else { continue };
        // First the address itself, then what it says about the user.
        for _ in 0..2 {
            let found: Result<Vec<Item>> = async { let mut items = ask(app, l, &mut at, "PROPFIND", 0, WHO).await?; let mut all = vec![]; while let Some(i) = items.next().await? { all.extend(i); if all.len() > 20 { break } } Ok(all) }.await;
            let all = match found { Ok(a) => a, Err(e) if ["server_status", "server_protocol"].contains(&e.code) => { problem.get_or_insert(e); break } Err(e) => return Err(e) };
            if let Some(h) = all.iter().flat_map(|i| &i.homes).find_map(|h| at.join(h)) { return Ok(h) }
            if all.iter().any(Item::has_events) { return Ok(at) }
            let Some(p) = all.iter().find_map(|i| at.join(i.principal.as_deref()?)) else { break };
            at = p;
        }
    }
    Err(problem.unwrap_or(Error { code: "calendar_none", detail: "the server names no calendars of this user".into() }))
}

/// Every calendar of the user. Their addresses are complete.
pub async fn calendars(app: &App, l: &Login<'_>, home: &Url) -> Result<Vec<Item>> {
    const WHAT: &str = r#"<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:a="http://apple.com/ns/ical/" xmlns:s="http://calendarserver.org/ns/"><d:prop><d:resourcetype/><d:displayname/><d:current-user-privilege-set/><c:supported-calendar-component-set/><a:calendar-color/><s:getctag/><d:sync-token/></d:prop></d:propfind>"#;
    let (mut at, mut all) = (home.clone(), vec![]);
    let mut items = ask(app, l, &mut at, "PROPFIND", 1, WHAT).await?;
    while let Some(some) = items.next().await? {
        for mut i in some.into_iter().filter(Item::has_events) {
            let Some(u) = at.join(&i.href) else { continue };
            i.href = u.to_string();
            all.push(i);
        }
        all.truncate(MOST);
    }
    Ok(all)
}
/// More calendars than this are left out.
const MOST: usize = 50;

/// The addresses and versions of all events that aren't over since `from`, which looks like 20261231T000000Z.
pub async fn list(app: &App, l: &Login<'_>, calendar: &Url, from: &str) -> Result<Items> {
    ask(app, l, &mut calendar.clone(), "REPORT", 1, &format!(r#"<c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:getetag/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:time-range start="{from}"/></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"#)).await
}

/// The events themselves.
pub async fn get(app: &App, l: &Login<'_>, calendar: &Url, hrefs: &[String]) -> Result<Items> {
    let hrefs: String = hrefs.iter().map(|h| format!("<d:href>{}</d:href>", escape(h))).collect();
    ask(app, l, &mut calendar.clone(), "REPORT", 1, &format!(r#"<c:calendar-multiget xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:getetag/><c:calendar-data/></d:prop>{hrefs}</c:calendar-multiget>"#)).await
}

/// The event was changed there since we have read it.
const CHANGED: &str = "calendar_changed";

async fn write(app: &App, l: &Login<'_>, to: &Url, method: &str, version: &str, ics: &str) -> Result<Response> {
    let mut r = send(app, l, to, method, &format!("content-type: text/calendar; charset=utf-8\r\n{version}"), ics).await?;
    match r.status { 412 => err(CHANGED, "412"), 403 | 405 => err("calendar_refused", r.status), _ => { check(&mut r).await?; Ok(r) } }
}

/// Saves an event if it still is the version `etag`, or if that is empty, only if there is nothing yet. Returns the new version if the server says it.
pub async fn put(app: &App, l: &Login<'_>, to: &Url, etag: &str, ics: &str) -> Result<Option<String>> {
    debug_assert!(ics.len() <= ical::MAX);
    let version = if etag.is_empty() { "if-none-match: *\r\n".into() } else { format!("if-match: {etag}\r\n") };
    // A weak one can't be used for the next change.
    Ok(write(app, l, to, "PUT", &version, ics).await?.etag.filter(|e| !e.starts_with("W/")))
}

pub async fn delete(app: &App, l: &Login<'_>, to: &Url, etag: &str) -> Result<()> {
    match write(app, l, to, "DELETE", &if etag.is_empty() { String::new() } else { format!("if-match: {etag}\r\n") }, "").await { Err(e) if e.detail.starts_with("404") || e.detail.starts_with("410") => Ok(()), r => r.map(|_| ()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn items(s: &str) -> Vec<Item> {
        let (mut x, mut i, mut out) = (Xml::default(), Item::default(), vec![]);
        x.feed(s.as_bytes(), &mut |f| if read(&mut i, f) { out.push(std::mem::take(&mut i)) });
        assert!(x.complete());
        out
    }
    #[test]
    fn calendars_of_different_servers() {
        // The way Nextcloud answers, then Apple's, then one that says little.
        let all = items(r##"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:cal="urn:ietf:params:xml:ns:caldav" xmlns:cs="http://calendarserver.org/ns/">
            <d:response><d:href>/dav/calendars/me/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat><d:propstat><d:prop><cs:getctag/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response>
            <d:response><d:href>/dav/calendars/me/work/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/><cal:calendar/></d:resourcetype><d:displayname>Work &amp; more</d:displayname><cs:getctag>7</cs:getctag><d:sync-token>t</d:sync-token><cal:supported-calendar-component-set><cal:comp name="VEVENT"/><cal:comp name="VTODO"/></cal:supported-calendar-component-set><d:current-user-privilege-set><d:privilege><d:read/></d:privilege></d:current-user-privilege-set></d:prop></d:propstat></d:response>
            <d:response><d:href>/dav/calendars/me/tasks/</d:href><d:propstat><d:prop><d:resourcetype><cal:calendar/></d:resourcetype><cal:supported-calendar-component-set><cal:comp name="VTODO"/></cal:supported-calendar-component-set></d:prop></d:propstat></d:response></d:multistatus>"##);
        assert_eq!(all.iter().map(|i| (i.href.as_str(), i.has_events(), i.writable())).collect::<Vec<_>>(), [("/dav/calendars/me/", false, true), ("/dav/calendars/me/work/", true, false), ("/dav/calendars/me/tasks/", false, true)]);
        assert_eq!((all[1].name.as_str(), all[1].version.as_str()), ("Work & more", "7"));
        let all = items(r##"<multistatus xmlns="DAV:"><response><href>/1/home/</href><propstat><prop><resourcetype><collection/><calendar xmlns="urn:ietf:params:xml:ns:caldav"/></resourcetype><calendar-color xmlns="http://apple.com/ns/ical/">#FF2968FF</calendar-color><sync-token>s</sync-token><current-user-privilege-set><privilege><read/></privilege><privilege><write/></privilege></current-user-privilege-set></prop></propstat></response></multistatus>"##);
        assert!(all[0].has_events() && all[0].writable() && all[0].color == "#FF2968FF" && all[0].version == "s");
    }
    #[test]
    fn the_password_stays_with_its_server() {
        let at = Url::parse("http://cal.example.com/dav/").unwrap();
        let to = |l: &str| moved(&at, at.join(l).unwrap()).map(|u| u.to_string());
        assert_eq!(to("/remote.php/dav/").unwrap(), "http://cal.example.com/remote.php/dav/");
        assert_eq!(to("https://cal.example.com/dav/").unwrap(), "https://cal.example.com/dav/");
        let safe = Url::parse("https://cal.example.com/").unwrap();
        assert_eq!(moved(&safe, safe.join("https://dav.cal.example.com/").unwrap()).unwrap().to_string(), "https://dav.cal.example.com/");
        for other in ["https://evilcal.example.com/", "https://example.com/", "https://cal.example.com.evil.net/"] { assert!(moved(&safe, safe.join(other).unwrap()).is_err(), "{other}") }
        for other in ["https://evil.example.net/dav/", "//cal.example.com.evil.net/", "https://cal.example.com:8443/dav/"] { assert_eq!(to(other).unwrap_err().code, "server_status", "{other}") }
    }
    #[test]
    fn events_and_homes() {
        let all = items(&format!("<multistatus><response><href>/a.ics</href><propstat><prop><getetag>&quot;1&quot;</getetag><calendar-data>BEGIN:VCALENDAR\r\nX:&lt;1\r\n</calendar-data></prop></propstat></response><response><href>/b.ics</href><status>HTTP/1.1 404 Not Found</status></response><response><href>/c.ics</href><propstat><prop><calendar-data>{}</calendar-data></prop></propstat></response><response><href>/</href><status>HTTP/1.1 507 Insufficient Storage</status></response></multistatus>", "x".repeat(ical::MAX + 1)));
        assert_eq!((all[0].etag.as_str(), all[0].data.as_deref(), all[0].long), ("\"1\"", Some("BEGIN:VCALENDAR\r\nX:<1\r\n"), false));
        assert!(all[1].data.is_none() && !all[1].long && all[2].data.is_none() && all[2].long && !all[2].cut() && all[3].cut());
        let all = items("<multistatus><response><href>/</href><propstat><prop><current-user-principal><href>/p/me/</href></current-user-principal><calendar-home-set><href>/c/me/</href><href>/c/team/</href></calendar-home-set></prop></propstat></response></multistatus>");
        assert_eq!((all[0].principal.as_deref(), all[0].homes.len(), all[0].href.as_str()), (Some("/p/me/"), 2, "/"));
    }
}
