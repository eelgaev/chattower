//! Signing in with an account of Google, Microsoft, GitHub, Discord, Facebook, Apple, another OpenID Connect
//! service, or a SAML identity provider.
//!
//! The browser keeps what belongs to one attempt in a cookie, so strangers can't fill our memory with
//! attempts. The ID token comes directly from the service over our own connection, so its signature
//! needs no check (OpenID Connect Core 3.1.3.7). SAML answers come through the browser and are signed.
//!
//! Apple and SAML identity providers send the browser back with a form that their website posts to ours.
//! Browsers don't send our "Lax" cookie along with that, so a tiny page of ours posts the same form again,
//! now from here, and only that second one counts.

use super::*;
use crate::{client::{self, err, percent, Call, Url}, files, passkeys::base64url, pool::MAX_BODY, saml, scan::{Found, Scan}, store::{Error as Broken, SsoServer}, tools::valid};
use ring::{digest, hmac, rand::SystemRandom, signature::{EcdsaKeyPair, ECDSA_P256_SHA256_FIXED_SIGNING}};
use serde_json::Value;
use std::sync::OnceLock;
use tokio::time::timeout;

const KINDS: [&str; 8] = ["google", "microsoft", "oidc", "github", "discord", "facebook", "apple", "saml"];
const APPLE: &str = "https://appleid.apple.com";
const AGAIN: Fail = Fail::Status(400, "sso_again");

/// A service that isn't found by asking it: where to sign in, where a code becomes a token, where it tells
/// who it is (only without OpenID Connect), and what to ask for.
struct Fixed { begin: &'static str, token: &'static str, about: &'static str, scope: &'static str }

fn fixed(kind: &str) -> Option<Fixed> {
    Some(match kind {
        "github" => Fixed { begin: "https://github.com/login/oauth/authorize", token: "https://github.com/login/oauth/access_token", about: "https://api.github.com/user", scope: "read:user user:email" },
        "discord" => Fixed { begin: "https://discord.com/oauth2/authorize", token: "https://discord.com/api/oauth2/token", about: "https://discord.com/api/users/@me", scope: "identify email" },
        "facebook" => Fixed { begin: "https://www.facebook.com/v19.0/dialog/oauth", token: "https://graph.facebook.com/v19.0/oauth/access_token", about: "https://graph.facebook.com/v19.0/me?fields=id,email", scope: "email" },
        "apple" => Fixed { begin: "https://appleid.apple.com/auth/authorize", token: "https://appleid.apple.com/auth/token", about: "", scope: "name email" },
        _ => return None,
    })
}
const MOST: usize = 10;
/// Where Microsoft tells about the accounts of one organization.
const MICROSOFT: &str = "https://login.microsoftonline.com/";
const GOOGLE: &str = "https://accounts.google.com";
const LARGEST: usize = 32 * 1024;
/// How long an attempt to sign in lasts.
const ATTEMPT_SECONDS: i64 = 15 * 60;
const END_COOKIE: &str = "set-cookie: sso=; Path=/api/sso; HttpOnly; SameSite=Lax; Max-Age=0\r\n";

/// What an admin sets up. The secret never leaves the server.
pub async fn admin(app: &'static App, c: &mut Conn, r: &Request, s: Option<&str>) -> Done {
    match (r.method, s) {
        (Get, None) => {
            let _room = page(app).await?;
            let v: Vec<_> = app.store.sso_servers().await?.into_iter().map(|s| json!({ "id": s.id, "name": s.name, "kind": s.kind, "address": s.address, "client_id": s.client_id, "has_secret": !s.secret.is_empty(), "domains": s.domains, "joins": s.joins, "team_id": s.team_id, "key_id": s.key_id, "site": s.site })).collect();
            c.reply(&v).await
        }
        (Post, s) => {
            #[derive(Deserialize)]
            struct Body { name: String, kind: String, #[serde(default)] address: String, #[serde(default)] client_id: String, secret: Option<String>, #[serde(default)] domains: String, joins: bool,
                #[serde(default)] team_id: String, #[serde(default)] key_id: String, metadata: Option<String>, #[serde(default)] site: String }
            // SAML metadata can be long.
            let (b, room) = c.json::<Body>(r, MAX_BODY, Room::Kb(&app.room)).await?;
            let old = match s { Some(_) => Some(app.store.sso_server(id(s)?).await?.ok_or(NOT_FOUND)?), None => None };
            if !KINDS.contains(&b.kind.as_str()) { return Err(Fail::Status(400, "bad_setting")) }
            if b.domains.len() > 1000 { return Err(Fail::Status(413, "too_large")) }
            let domains = b.domains.split([',', ' ', '\n']).map(|d| d.trim().trim_start_matches('@').to_lowercase()).filter(|d| !d.is_empty()).collect::<Vec<_>>().join(" ");
            let mut new = SsoServer { id: old.as_ref().map_or(0, |o| o.id), name: name(&b.name)?.into(), kind: b.kind.clone(), domains, joins: b.joins, ..SsoServer::default() };
            if b.kind == "saml" {
                // The admin's browser shows the address it is on, and the admin may correct it.
                let site = b.site.trim().trim_end_matches('/');
                if !good_origin(site) { return Err(Fail::Status(400, "sso_site")) }
                new.site = site.into();
                let idp = match b.metadata.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
                    Some(m) => saml::metadata(m),
                    None => old.as_ref().filter(|o| o.kind == "saml").map(idp).ok_or(Fail::Status(400, "bad_setting"))?,
                };
                drop(room);
                let idp = match idp { Ok(i) if i.post => Ok(i), Ok(_) => Err("the identity provider only takes HTTP-Redirect; turn on HTTP-POST there".to_owned()), Err(e) => Err(e) };
                let idp = match idp { Ok(i) => i, Err(e) => return c.reply_with(400, "", &json!({ "error": "saml_metadata", "detail": e })).await };
                let certs: String = idp.certs.iter().map(|c| format!("-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n", files::base64(c))).collect();
                (new.issuer, new.client_id, new.begin, new.address, new.secret, new.basic) = (idp.entity.clone(), idp.entity, idp.sso.clone(), idp.sso, certs, true);
            } else {
                drop(room);
                let address = if b.kind == "microsoft" || b.kind == "oidc" { b.address.trim() } else { "" };
                if address.len() > 300 || b.client_id.len() > 300 || b.team_id.len() > 64 || b.key_id.len() > 64 { return Err(Fail::Status(413, "too_large")) }
                // A stored secret is only ever sent to the service it was entered for.
                let same = old.as_ref().is_some_and(|o| (o.kind.as_str(), o.address.as_str()) == (b.kind.as_str(), address));
                let secret = b.secret.as_deref().map(str::trim).unwrap_or(old.as_ref().filter(|_| same).map_or("", |o| &o.secret));
                // Apple's key comes as a file. It is kept as base64url of its DER, which is printable.
                let secret = if b.kind == "apple" && secret.contains("-----") { apple_key(secret).ok_or(Fail::Status(400, "sso_key"))? } else { secret.to_owned() };
                let printable = |s: &str| s.bytes().all(|b| b.is_ascii_graphic());
                if b.client_id.trim().is_empty() || !printable(b.client_id.trim()) || !printable(&secret) || secret.len() > 1024 { return Err(Fail::Status(400, "bad_setting")) }
                (new.address, new.client_id, new.secret) = (address.into(), b.client_id.trim().into(), secret);
                if b.kind == "apple" {
                    let word = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric());
                    (new.team_id, new.key_id) = (b.team_id.trim().into(), b.key_id.trim().into());
                    if !word(&new.team_id) || !word(&new.key_id) { return Err(Fail::Status(400, "bad_setting")) }
                    if apple_secret(&new, now()).is_err() { return Err(Fail::Status(400, "sso_key")) }
                }
                if let Some(f) = fixed(&b.kind) {
                    (new.begin, new.token, new.about, new.basic) = (f.begin.into(), f.token.into(), f.about.into(), false);
                    new.issuer = if b.kind == "apple" { APPLE.into() } else { b.kind.clone() };
                } else {
                    let _turn = app.lists.acquire().await.map_err(|_| Fail::Gone)?;
                    if let Err(e) = Box::pin(discover(app, &mut new)).await { return c.reply_with(502, "", &json!({ "error": e.code, "detail": e.detail })).await }
                }
            }
            let id = match old {
                // Other people have the same numbers at another service.
                Some(o) => { if !app.store.update_sso_server(&new, o.issuer == new.issuer).await? { return Err(NOT_FOUND) } o.id }
                None => {
                    if app.store.sso_servers().await?.len() >= MOST { return Err(Fail::Status(409, "too_many")) }
                    app.store.add_sso_server(&new).await?
                }
            };
            c.reply(&json!({ "id": id })).await
        }
        (Delete, s) => if app.store.delete_sso_server(id(s)?).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) },
        _ => Err(NOT_FOUND),
    }
}

/// Asks the service where to sign in.
async fn discover(app: &App, s: &mut SsoServer) -> client::Result<()> {
    let base = match s.kind.as_str() {
        "google" => GOOGLE.to_owned(),
        // Outside of one organization, people can give themselves any email address.
        "microsoft" if s.address.is_empty() || ["common", "organizations"].contains(&s.address.as_str()) || !s.address.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b)) => return err("sso_tenant", ""),
        "microsoft" => format!("{MICROSOFT}{}/v2.0", s.address),
        _ => s.address.trim_end_matches("/.well-known/openid-configuration").trim_end_matches('/').to_owned(),
    };
    let address = format!("{base}/.well-known/openid-configuration");
    let Some(u) = Url::parse(&address).filter(|_| valid(&address, "")) else { return err("server_address", "the address is not valid") };
    let (mut basic, mut ways) = (false, false);
    let ask = async {
        let mut r = Call::open(app, &u, "GET", "", 0).await?.response().await?;
        r.check().await?;
        let (mut scan, mut out, mut size) = (Scan::default(), Vec::new(), 0);
        loop {
            out.clear();
            let more = r.read(&mut out).await?;
            size += out.len();
            if size > 256 * 1024 { return err("sso_not", "the answer is too long") }
            scan.feed(&out, &mut |f| if let Found::Value(p, v) = f {
                let Some(v) = v.as_str() else { return };
                match p {
                    "/issuer" => s.issuer = v.into(),
                    "/authorization_endpoint" => s.begin = v.into(),
                    "/token_endpoint" => s.token = v.into(),
                    "/userinfo_endpoint" => s.about = v.into(),
                    "/token_endpoint_auth_methods_supported" => { ways = true; basic |= v == "client_secret_basic" }
                    _ => {}
                }
            });
            if !more { return Ok(()) }
        }
    };
    timeout(Duration::from_secs(20), Box::pin(ask)).await.unwrap_or_else(|_| err("server_timeout", "no answer in 20 seconds"))?;
    s.basic = basic || !ways;
    let good = |a: &str| a.len() <= 1000 && Url::parse(a).is_some();
    if !good(&s.begin) || !good(&s.token) || !(s.about.is_empty() || good(&s.about)) { return err("sso_not", "there is no OpenID Connect service at this address") }
    // The same service, or somebody else who pretends to be one. Microsoft answers with the number of an organization.
    if s.kind != "microsoft" && s.issuer.trim_end_matches('/') != base { return err("sso_not", format!("the service calls itself {}", s.issuer)) }
    Ok(())
}

/// What happens after signing in somewhere else. `more` is what follows `/api/sso/{id}`.
pub async fn route(app: &'static App, c: &mut Conn, r: &Request, user: Option<User>, what: &str, more: Option<&str>) -> Done {
    let back = match (r.method, what, more) {
        (Post, "callback" | "acs", None) => {
            let saml = what == "acs";
            // Anybody can post here, so the body is only read for a browser that began to sign in, or for one that comes
            // from the service's site, which leaves our cookie behind; that one is only sent on with it.
            let ours = match r.sso.as_deref().and_then(Attempt::read) {
                Some(a) => app.store.sso_server(a.server).await?.is_some_and(|s| (s.kind == "saml") == saml),
                None => false,
            };
            if !ours && !r.cross_site() { return go(c, "/?problem=sso_again", END_COOKIE).await }
            // Room for a body is taken before it arrives. Only one is read at a time, so somebody who never sends
            // theirs can hold back other sign-ins of this kind, but not the room every other request is read in.
            let Ok(Ok(gate)) = timeout(Duration::from_secs(1), app.forms.acquire()).await else { return go(c, "/?problem=server_busy", "").await };
            let (f, _room) = c.form(r, if saml { LARGEST_ANSWER } else { 16 * 1024 }, Room::Kb(&app.room)).await?;
            drop(gate);
            let field = |k: &str| f.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
            let keep: &[&str] = if what == "acs" { &["SAMLResponse", "RelayState"] } else { &["code", "state", "error", "error_description"] };
            if field("again").as_deref() != Some("1") || r.cross_site() {
                let mut fields: Vec<(&str, &str)> = f.iter().filter(|(k, _)| keep.contains(&k.as_str())).map(|(k, v)| (k.as_str(), v.as_str())).collect();
                fields.push(("again", "1"));
                return form_page(c, &format!("/api/sso/{what}"), &fields, true).await;
            }
            if what == "acs" { Back { state: field("RelayState"), saml: field("SAMLResponse"), ..Back::default() } }
            else { Back { state: field("state"), code: field("code"), error: field("error"), description: field("error_description"), saml: None } }
        }
        (Post, _, None) => return begin(app, c, r, user.is_some(), id(Some(what))?).await,
        (Get, "callback", None) => Back { state: r.param("state"), code: r.param("code"), error: r.param("error"), description: r.param("error_description"), saml: None },
        (Get, _, Some("go")) => return match Box::pin(to_idp(app, c, r, id(Some(what))?)).await { Err(Fail::Status(_, code)) => go(c, &format!("/?problem={code}"), END_COOKIE).await, x => x },
        (Get, _, Some("metadata")) => return metadata(app, c, id(Some(what))?).await,
        _ => return Err(NOT_FOUND),
    };
    let to = match Box::pin(finish(app, c, r, user, back)).await {
        Ok(None) => return Ok(()),
        Ok(Some(_)) => "/?connected".to_owned(),
        Err(Trouble::Fail(Fail::Status(_, code))) => format!("/?problem={code}"),
        Err(Trouble::Fail(e)) => return Err(e),
        Err(Trouble::Service(e)) => { eprintln!("error: single sign-on: {}: {}", e.code, e.detail); format!("/?problem={}", if e.code.starts_with("sso") { e.code } else { "sso_failed" }) }
    };
    go(c, &to, END_COOKIE).await
}

/// The largest answer of a SAML identity provider: a signed one with a few attributes is a few kilobytes.
const LARGEST_ANSWER: usize = 64 * 1024;

/// What the service sent back, in the address or in a form.
#[derive(Default)]
struct Back { state: Option<String>, code: Option<String>, error: Option<String>, description: Option<String>, saml: Option<String> }

const SUBMIT: &str = "document.forms[0].submit()";

/// A page that posts a form at once. Everything in it may come from strangers, so it is escaped,
/// and no other script can run.
async fn form_page(c: &mut Conn, to: &str, fields: &[(&str, &str)], here: bool) -> Done {
    let mut page = format!(r#"<!DOCTYPE html><html><head><meta charset="utf-8"><meta name="referrer" content="no-referrer"><title>ChatTower</title></head><body><form method="post" action="{}">"#, crate::xml::escape(to));
    for (k, v) in fields { page += &format!(r#"<input type="hidden" name="{}" value="{}">"#, crate::xml::escape(k), crate::xml::escape(v)) }
    page += &format!(r#"<noscript><button type="submit">&#8594;</button></noscript></form><script>{SUBMIT}</script></body></html>"#);
    let hash = files::base64(digest::digest(&digest::SHA256, SUBMIT.as_bytes()).as_ref());
    let only = if here { "; form-action 'self'" } else { "" };
    let head = format!("content-security-policy: default-src 'none'; script-src 'sha256-{hash}'; base-uri 'none'; frame-ancestors 'none'{only}\r\nreferrer-policy: no-referrer\r\ncache-control: no-store\r\n");
    c.send(200, "text/html; charset=utf-8", &head, page.as_bytes()).await
}

/// Our name at a SAML identity provider, which is also where it finds out about us, and where its answers go.
fn sp_entity(origin: &str, server: i64) -> String { format!("{origin}/api/sso/{server}/metadata") }
fn acs(origin: &str) -> String { format!("{origin}/api/sso/acs") }

/// The address of this site that the admin saved for a SAML server. Our name at the identity provider and where its answers
/// go are made from it, and never from what a browser says: another service provider of the same identity provider,
/// like a second ChatTower, would otherwise get answers that work here.
fn site(s: &SsoServer) -> Result<&str, Fail> { if s.site.is_empty() { Err(Fail::Status(409, "sso_site_missing")) } else { Ok(&s.site) } }

/// The identity provider, as it was stored.
fn idp(s: &SsoServer) -> Result<saml::Idp, String> { saml::manual(&s.issuer, &s.begin, &s.secret).map(|i| saml::Idp { post: s.basic, ..i }) }

/// Sends the browser on to the identity provider with a request, after `begin`.
async fn to_idp(app: &'static App, c: &mut Conn, r: &Request, server: i64) -> Done {
    let a = r.sso.as_deref().and_then(Attempt::read).filter(|a| a.server == server).ok_or(AGAIN)?;
    let s = app.store.sso_server(server).await?.filter(|s| s.kind == "saml").ok_or(NOT_FOUND)?;
    let site = site(&s)?;
    if a.origin != site { return Err(AGAIN) }
    let idp = idp(&s).map_err(|_| Fail::Status(500, "sso_failed"))?;
    let request = saml::request(&sp_entity(site, s.id), &acs(site), &idp, &format!("_{}", a.state), now());
    form_page(c, &idp.sso, &[("SAMLRequest", &files::base64(request.as_bytes())), ("RelayState", &a.state)], false).await
}

/// What the identity provider needs to know about us.
async fn metadata(app: &'static App, c: &mut Conn, server: i64) -> Done {
    let s = app.store.sso_server(server).await?.filter(|s| s.kind == "saml").ok_or(NOT_FOUND)?;
    let origin = site(&s)?;
    let x = format!(r#"<?xml version="1.0" encoding="UTF-8"?><md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata" entityID="{}"><md:SPSSODescriptor AuthnRequestsSigned="false" WantAssertionsSigned="true" protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol"><md:NameIDFormat>urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress</md:NameIDFormat><md:AssertionConsumerService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST" Location="{}" index="0" isDefault="true"/></md:SPSSODescriptor></md:EntityDescriptor>"#,
        crate::xml::escape(&sp_entity(origin, server)), crate::xml::escape(&acs(origin)));
    c.send(200, "application/samlmetadata+xml", "cache-control: no-store\r\n", x.as_bytes()).await
}

async fn go(c: &mut Conn, to: &str, extra: &str) -> Done { c.send(302, "text/plain", &format!("location: {to}\r\ncache-control: no-store\r\n{extra}"), b"").await }

/// One attempt to sign in: `state` proves that it began in this browser, `nonce` that the answer is for it,
/// and `proof` that we are the ones who asked.
struct Attempt { server: i64, state: String, nonce: String, proof: String, connect: bool, origin: String }

/// Signs the cookies of attempts, so that a browser can't change what an attempt is about, like the site it began on.
/// The key is new at each start: an attempt lasts 15 minutes, and after a restart people just begin again.
fn cookie_key() -> &'static hmac::Key {
    static KEY: OnceLock<hmac::Key> = OnceLock::new();
    KEY.get_or_init(|| hmac::Key::generate(hmac::HMAC_SHA256, &SystemRandom::new()).expect("the system has no random numbers"))
}

fn unhex(s: &str) -> Option<Vec<u8>> { s.as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect() }

impl Attempt {
    /// The end of the attempt is in it too: the browser forgets the cookie by then, but somebody who kept it shouldn't
    /// be able to use it for longer.
    fn cookie(&self) -> String {
        let body = format!("{}.{}.{}.{}.{}.{}.{}", self.server, self.state, self.nonce, self.proof, u8::from(self.connect), auth::hex(self.origin.as_bytes()), now() + ATTEMPT_SECONDS);
        let mac = hmac::sign(cookie_key(), body.as_bytes());
        format!("{body}.{}", auth::hex(mac.as_ref()))
    }
    fn read(s: &str) -> Option<Attempt> {
        let (body, mac) = s.rsplit_once('.')?;
        // In constant time, so its bytes can't be guessed one by one.
        hmac::verify(cookie_key(), body.as_bytes(), &unhex(mac)?).ok()?;
        let mut p = body.split('.').map(str::to_owned);
        let (server, state, nonce, proof, connect, origin) = (p.next()?.parse().ok()?, p.next()?, p.next()?, p.next()?, p.next()? == "1", p.next()?);
        if p.next()?.parse::<i64>().ok()? <= now() || p.next().is_some() { return None }
        let origin = unhex(&origin)?;
        Some(Attempt { server, state, nonce, proof, connect, origin: String::from_utf8(origin).ok().filter(|o| good_origin(o))? })
    }
    /// The address has to be registered at the service, so nobody can have answers sent elsewhere.
    fn back(&self) -> String { format!("{}/api/sso/callback", self.origin) }
}

fn good_origin(o: &str) -> bool { o.len() <= 300 && Url::parse(o).is_some_and(|u| u.path.is_empty()) }

/// Tells the browser where to sign in.
async fn begin(app: &'static App, c: &mut Conn, r: &Request, signed_in: bool, server: i64) -> Done {
    #[derive(Deserialize)]
    struct Body { origin: String }
    let (b, _room, _turn) = login_json::<Body>(app, c, r, SMALL).await?;
    let s = app.store.sso_server(server).await?.ok_or(NOT_FOUND)?;
    if !good_origin(&b.origin) { return Err(Fail::Status(400, "bad_request")) }
    // The answer of a SAML identity provider is only checked against the address that the admin saved.
    if s.kind == "saml" && b.origin != site(&s)? { return c.reply_with(400, "", &json!({ "error": "sso_site_other", "detail": s.site })).await }
    // Somebody who is signed in connects the account they already have.
    let a = Attempt { server, state: auth::new_token(), nonce: auth::new_token(), proof: auth::new_token(), connect: signed_in, origin: b.origin };
    let start = format!("{}{}response_type=code&client_id={}&redirect_uri={}&state={}", s.begin, if s.begin.contains('?') { '&' } else { '?' }, percent(&s.client_id), percent(&a.back()), a.state);
    let pkce = format!("code_challenge={}&code_challenge_method=S256", auth::challenge(&a.proof));
    let url = match (s.kind.as_str(), fixed(&s.kind)) {
        ("saml", _) => format!("{}/api/sso/{}/go", a.origin, s.id),
        // The answer comes as a form, because Apple wants that when it is asked for the email address.
        ("apple", Some(f)) => format!("{start}&response_mode=form_post&scope={}&nonce={}", percent(f.scope), a.nonce),
        (_, Some(f)) => format!("{start}&scope={}&{pkce}", percent(f.scope)),
        _ => format!("{start}&scope=openid%20email%20profile&nonce={}&{pkce}&prompt=select_account", a.nonce),
    };
    let secure = if a.origin.starts_with("https:") { "; Secure" } else { "" };
    // The answer comes from another website, and "Lax" lets the cookie come along then.
    c.reply_with(200, &format!("set-cookie: sso={}; Path=/api/sso; HttpOnly; SameSite=Lax; Max-Age={ATTEMPT_SECONDS}{secure}\r\n", a.cookie()), &json!({ "url": url })).await
}

enum Trouble { Fail(Fail), Service(client::Error) }
impl From<Fail> for Trouble { fn from(e: Fail) -> Self { Trouble::Fail(e) } }
impl From<client::Error> for Trouble { fn from(e: client::Error) -> Self { Trouble::Service(e) } }
impl From<Broken> for Trouble { fn from(e: Broken) -> Self { Trouble::Fail(e.into()) } }

/// The browser is back. `None` if it is signed in and has its answer.
async fn finish(app: &'static App, c: &mut Conn, r: &Request, user: Option<User>, back: Back) -> Result<Option<()>, Trouble> {
    let a = r.sso.as_deref().and_then(Attempt::read).ok_or(AGAIN)?;
    // A form that came back is posted by our own page, which is where the attempt began.
    if r.method == Post && r.origin.as_deref().is_some_and(|o| o != a.origin) { return Err(AGAIN.into()) }
    if back.state.is_none_or(|s| s != a.state) { return Err(AGAIN.into()) }
    let s = app.store.sso_server(a.server).await?.ok_or(NOT_FOUND)?;
    let who = if s.kind == "saml" {
        let answer = back.saml.ok_or(AGAIN)?;
        saml_who(app, &s, &a, &answer).await?
    } else {
        let Some(code) = back.code else {
            let why = back.error.unwrap_or_default();
            // The user changed their mind.
            if why == "access_denied" || why == "user_cancelled_authorize" { return Err(Fail::Status(403, "sso_denied").into()) }
            return Ok(err("sso_failed", format!("{why} {}", back.description.unwrap_or_default()))?);
        };
        let _turn = app.lists.acquire().await.map_err(|_| Fail::Gone)?;
        timeout(Duration::from_secs(30), Box::pin(who(app, &s, &a, &code))).await.unwrap_or_else(|_| err("server_timeout", "no answer in 30 seconds"))?
    };
    // Only a hash, because any text may be in there.
    let subject = auth::token_hash(&who.subject);
    let known = app.store.sso_user(s.id, &subject).await?;
    if a.connect {
        let user = user.ok_or(Fail::Status(401, "signed_out"))?;
        if known.is_some_and(|k| k != user.id) { return Err(Fail::Status(409, "sso_taken").into()) }
        app.store.connect_sso(s.id, &subject, user.id).await?;
        return Ok(Some(()));
    }
    let id = match known {
        Some(id) => id,
        None => {
            let address = email(&who.email).map_err(|_| Fail::Status(400, "sso_email"))?;
            match app.store.owner(&address).await? {
                // Both addresses are certainly theirs, so it is the same person. Otherwise somebody could sign up with
                // the address of another person first, and wait for them in what they think is their own account.
                Some((id, true)) if who.sure => { app.store.connect_sso(s.id, &subject, id).await?; id }
                Some(_) => return Err(Fail::Status(409, "sso_connect").into()),
                None if !s.joins || !who.belongs(&s, &address) => return Err(Fail::Status(403, "sso_closed").into()),
                None => {
                    let id = app.store.join_sso(&address, who.sure, s.id, &subject).await?;
                    hooks::joined(app, &address).await?;
                    id
                }
            }
        }
    };
    if !app.store.enabled(id).await? { return Err(Fail::Status(403, "sso_disabled").into()) }
    let session = new_session(app, a.origin.starts_with("https:"), id).await?;
    go(c, "/", &format!("{END_COOKIE}{session}")).await?;
    Ok(None)
}

/// Who signed in. `sure` if the email address is certainly theirs.
#[derive(Debug, Default, PartialEq)]
struct Who { subject: String, email: String, sure: bool, verified: bool, organization: Option<String> }

impl Who {
    /// Whether a new account is fine for the domains that the admin has chosen.
    fn belongs(&self, s: &SsoServer, email: &str) -> bool {
        if s.domains.is_empty() { return true }
        let own = email.rsplit('@').next().unwrap_or("");
        let domain = match s.kind.as_str() {
            // Anybody can make a Google account with an address of their company, and keep it when they leave.
            "google" => self.organization.as_deref().or((own == "gmail.com").then_some(own)),
            "microsoft" => Some(own),
            _ => self.verified.then_some(own),
        };
        domain.is_some_and(|d| s.domains.split(' ').any(|x| x == d))
    }

    /// Reads the answer, after checking that it is from this service, for this app and for this attempt.
    fn read(s: &SsoServer, nonce: &str, v: &Value, at: i64) -> client::Result<Who> {
        let text = |k: &str| v[k].as_str().unwrap_or("").to_owned();
        let ours = match &v["aud"] { Value::Array(a) => a.iter().any(|x| *x == s.client_id) && v["azp"].as_str().is_none_or(|z| z == s.client_id), x => *x == s.client_id };
        let wrong = if text("iss") != s.issuer { "it is from another service" } else if !ours { "it is for another app" }
            else if v["exp"].as_f64().is_none_or(|e| (e as i64) < at - 120) { "it is too old; is the clock right?" } else if text("nonce") != nonce { "it is for another attempt" }
            else if text("sub").is_empty() { "nobody is in it" } else { "" };
        if !wrong.is_empty() { return err("sso_failed", format!("the ID token is wrong: {wrong}")) }
        let mut who = Who { subject: text("sub"), ..Who::default() };
        who.see(s, v);
        Ok(who)
    }

    fn see(&mut self, s: &SsoServer, v: &Value) {
        let text = |k: &str| v[k].as_str().unwrap_or("").to_owned();
        self.email = text("email");
        if self.email.is_empty() && s.kind == "microsoft" { self.email = text("preferred_username") }
        self.verified = v["email_verified"] == true || v["email_verified"] == "true";
        self.organization = v["hd"].as_str().map(str::to_lowercase);
        self.sure = self.verified && match s.kind.as_str() {
            // Google only answers for addresses it gives out itself.
            "google" => self.organization.is_some() || self.email.to_lowercase().ends_with("@gmail.com"),
            // Microsoft passes on what an administrator typed.
            "microsoft" => false,
            _ => true,
        };
    }
}

/// Exchanges the code for who it is about.
async fn who(app: &App, s: &SsoServer, a: &Attempt, code: &str) -> client::Result<Who> {
    let mut body = format!("grant_type=authorization_code&code={}&redirect_uri={}", percent(code), percent(&a.back()));
    if s.kind != "apple" { body += &format!("&code_verifier={}", a.proof) }
    let secret = if s.kind == "apple" { apple_secret(s, now())? } else { s.secret.clone() };
    let mut headers = String::from("content-type: application/x-www-form-urlencoded\r\naccept: application/json\r\n");
    if s.basic && !secret.is_empty() { headers += &format!("authorization: Basic {}\r\n", files::base64(format!("{}:{}", percent(&s.client_id), percent(&secret)).as_bytes())) }
    else {
        body += &format!("&client_id={}", percent(&s.client_id));
        if !secret.is_empty() { body += &format!("&client_secret={}", percent(&secret)) }
    }
    #[derive(Deserialize)]
    struct Answer { #[serde(default)] id_token: String, #[serde(default)] access_token: String }
    let Ok(Answer { id_token, access_token }) = serde_json::from_slice(&ask(app, &s.token, "POST", &headers, &body).await?) else { return err("sso_failed", "the answer can't be read") };
    if fixed(&s.kind).is_some_and(|f| !f.about.is_empty()) { return about(app, s, &access_token).await }
    let claims = id_token.split('.').nth(1).and_then(files::unbase64).and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let Some(claims) = claims else { return err("sso_failed", "there is no readable ID token in the answer") };
    let mut who = Who::read(s, &a.nonce, &claims, now())?;
    // Some services only tell the address when they are asked for it.
    if who.email.is_empty() && !s.about.is_empty() && access_token.bytes().all(|b| b.is_ascii_graphic()) {
        let headers = format!("content-type: application/json\r\naccept: application/json\r\nauthorization: Bearer {access_token}\r\n");
        // Only new people need an address, so this may fail.
        let more: Value = match ask(app, &s.about, "GET", &headers, "").await {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_default(),
            Err(e) => { eprintln!("error: single sign-on: no email address: {}: {}", e.code, e.detail); Value::Null }
        };
        if more["sub"] == who.subject.as_str() { who.see(s, &more) }
    }
    Ok(who)
}

/// Services without OpenID Connect tell who it is at another address. Only addresses they confirmed count.
async fn about(app: &App, s: &SsoServer, token: &str) -> client::Result<Who> {
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) { return err("sso_failed", "there is no access token in the answer") }
    let headers = format!("accept: application/json\r\nauthorization: Bearer {token}\r\n");
    let me = read_json(app, &s.about, &headers).await?;
    let subject = match &me["id"] { Value::Number(n) => n.to_string(), Value::String(t) => t.clone(), _ => String::new() };
    if subject.is_empty() || subject.len() > 200 { return err("sso_failed", "nobody is in the answer") }
    let mut who = Who { subject, ..Who::default() };
    let text = |v: &Value| v["email"].as_str().unwrap_or("").to_owned();
    match s.kind.as_str() {
        // Only the list of addresses tells which are confirmed.
        "github" => {
            let all = read_json(app, &format!("{}/emails", s.about), &headers).await?;
            if let Some(e) = all.as_array().and_then(|l| l.iter().find(|e| e["primary"] == true && e["verified"] == true)) { (who.email, who.verified, who.sure) = (text(e), true, true) }
        }
        "discord" => if me["verified"] == true { (who.email, who.verified, who.sure) = (text(&me), true, true) },
        // Facebook only gives out addresses that were confirmed, but has no word for it, and doesn't answer for whole domains.
        _ => { who.email = text(&me); who.verified = !who.email.is_empty() }
    }
    Ok(who)
}

async fn read_json(app: &App, url: &str, headers: &str) -> client::Result<Value> {
    serde_json::from_slice(&ask(app, url, "GET", headers, "").await?).or_else(|_| err("sso_failed", "the answer can't be read"))
}

/// Who signed in at a SAML identity provider. Each of its answers works once.
async fn saml_who(app: &App, s: &SsoServer, a: &Attempt, answer: &str) -> Result<Who, Trouble> {
    let at = now();
    let site = site(s)?;
    let idp = idp(s).or_else(|e| err("sso_failed", e))?;
    let w = saml::verify(answer, &idp, &saml::Expect { sp_entity: &sp_entity(site, s.id), acs: &acs(site), request_id: &format!("_{}", a.state), now: at }).or_else(|e| err("sso_failed", e))?;
    if w.name_id_format.ends_with(":transient") { return Ok(err("sso_failed", "the identity provider gives a new name each time; set its NameID format to persistent or email")?) }
    let seen = auth::token_hash(&format!("{}\n{}", s.issuer, w.assertion_id));
    match app.store.add_ticket(&seen, "saml", None, "", w.not_on_or_after.clamp(at + 60, at + 86_400)).await { Err(Broken::Duplicate) => return Err(AGAIN.into()), x => x? }
    let email = w.email.filter(|e| e.contains('@')).or_else(|| w.name_id.contains('@').then(|| w.name_id.clone())).unwrap_or_default();
    // The people who run it type in the addresses.
    Ok(Who { subject: w.name_id, email, sure: false, verified: true, organization: None })
}

/// The DER of a private key from Apple's .p8 file, in base64url; `None` if it can't sign.
fn apple_key(pem: &str) -> Option<String> {
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).flat_map(|l| l.trim().chars()).map(|c| match c { '+' => '-', '/' => '_', c => c }).collect();
    let der = files::unbase64(&b64)?;
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der, &SystemRandom::new()).ok()?;
    Some(base64url(&der))
}

/// Apple wants a short-lived token signed with the admin's key, instead of a fixed secret.
fn apple_secret(s: &SsoServer, at: i64) -> client::Result<String> {
    let rng = SystemRandom::new();
    let Some(key) = files::unbase64(&s.secret).and_then(|d| EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &d, &rng).ok()) else { return err("sso_key", "the private key of Apple can't be read") };
    let head = base64url(json!({ "alg": "ES256", "kid": s.key_id }).to_string().as_bytes());
    let claims = base64url(json!({ "iss": s.team_id, "iat": at, "exp": at + 300, "aud": APPLE, "sub": s.client_id }).to_string().as_bytes());
    let signed = format!("{head}.{claims}");
    let Ok(sig) = key.sign(&rng, signed.as_bytes()) else { return err("sso_key", "signing failed") };
    Ok(format!("{signed}.{}", base64url(sig.as_ref())))
}

async fn ask(app: &App, url: &str, method: &str, headers: &str, body: &str) -> client::Result<Vec<u8>> {
    let Some(u) = Url::parse(url) else { return err("server_address", "the address is not valid") };
    let mut call = Call::open(app, &u, method, headers, body.len()).await?;
    call.write(body.as_bytes()).await?;
    let mut r = call.response().await?;
    r.check().await?;
    let mut out = Vec::new();
    while r.read(&mut out).await? { if out.len() > LARGEST { return err("sso_failed", "the answer is too long") } }
    Ok(out)
}

/// A signed cookie for an attempt at `origin`, as if somebody could make one.
#[cfg(test)]
pub(super) fn cookie_at(server: i64, state: &str, origin: &str) -> String {
    Attempt { server, state: state.into(), nonce: "n".into(), proof: "p".into(), connect: false, origin: origin.into() }.cookie()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn server(kind: &str, domains: &str) -> SsoServer { SsoServer { kind: kind.into(), issuer: "https://id.example".into(), client_id: "app".into(), domains: domains.into(), ..SsoServer::default() } }
    fn claims(more: Value) -> Value {
        let mut v = json!({ "iss": "https://id.example", "aud": "app", "exp": 1000, "nonce": "n", "sub": "7", "email": "a@b.c" });
        for (k, x) in more.as_object().unwrap() { v[k] = x.clone() }
        v
    }
    #[test]
    fn attempts_survive_the_cookie() {
        let a = Attempt { server: 3, state: "ab".into(), nonce: "cd".into(), proof: "ef".into(), connect: true, origin: "https://chat.example:8443".into() };
        let good = a.cookie();
        let b = Attempt::read(&good).unwrap();
        assert_eq!((b.server, b.state, b.nonce, b.proof, b.connect, b.origin), (3, a.state, a.nonce, a.proof, true, a.origin));
        for bad in ["", "1.2.3.4.0", "1.a.b.c.0.zz", "x.a.b.c.0.68", "1.a.b.c.0.é"] { assert!(Attempt::read(bad).is_none(), "{bad}") }
        // Signed: what was fine before signing is not, and every change breaks it.
        let mac = |body: &str| format!("{body}.{}", auth::hex(hmac::sign(cookie_key(), body.as_bytes()).as_ref()));
        let x = "1.a.b.c.0.68747470733a2f2f782e6578616d706c65";
        assert!(Attempt::read(&mac(&format!("{x}.{}", now() + 60))).is_some());
        // Not after its end, and not without one.
        for bad in [mac(&format!("{x}.{}", now() - 1)), mac(x), mac(&format!("{x}.soon"))] { assert!(Attempt::read(&bad).is_none(), "{bad}") }
        for bad in ["1.a.b.c.0.68747470733a2f2f782e6578616d706c65", "1.a.b.c.0.68747470733a2f2f782e6578616d706c65.00", "1.a.b.c.0.68747470733a2f2f782e6578616d706c65.zz"] { assert!(Attempt::read(bad).is_none(), "{bad}") }
        let staging = Attempt { origin: "https://staging.example".into(), ..Attempt::read(&good).unwrap() }.cookie();
        let (body, sig) = good.rsplit_once('.').unwrap();
        let forged = format!("{}.{sig}", staging.rsplit_once('.').unwrap().0);
        let mut flipped = good.clone().into_bytes();
        let last = flipped.len() - 1;
        flipped[last] = if flipped[last] == b'0' { b'1' } else { b'0' };
        for bad in [forged, format!("{body}.{}", &sig[..sig.len() - 2]), format!("{body}.{sig}00"), String::from_utf8(flipped).unwrap(), format!("4{good}")] { assert!(Attempt::read(&bad).is_none(), "{bad}") }
    }
    #[test]
    fn only_answers_for_us() {
        let s = server("oidc", "");
        assert_eq!(Who::read(&s, "n", &claims(json!({})), 900).unwrap(), Who { subject: "7".into(), email: "a@b.c".into(), ..Who::default() });
        assert!(Who::read(&s, "n", &claims(json!({ "aud": ["other", "app"], "azp": "app" })), 900).is_ok());
        for bad in [json!({ "iss": "https://evil.example" }), json!({ "aud": "other" }), json!({ "aud": ["app", "other"], "azp": "other" }), json!({ "nonce": "m" }), json!({ "nonce": null }), json!({ "exp": 100 }), json!({ "exp": null }), json!({ "sub": "" })] { assert!(Who::read(&s, "n", &claims(bad.clone()), 900).is_err(), "{bad}") }
    }
    #[test]
    fn whose_address_it_is() {
        let see = |kind: &str, domains: &str, more: Value| { let s = server(kind, domains); let w = Who::read(&s, "n", &claims(more), 900).unwrap(); (w.sure, w.belongs(&s, &w.email)) };
        assert_eq!(see("oidc", "b.c", json!({})), (false, false));
        assert_eq!(see("oidc", "x.y b.c", json!({ "email_verified": true })), (true, true));
        assert_eq!(see("oidc", "", json!({ "email_verified": false })), (false, true));
        // A private Google account with an address of the company.
        assert_eq!(see("google", "b.c", json!({ "email_verified": true })), (false, false));
        assert_eq!(see("google", "b.c", json!({ "email_verified": true, "hd": "b.c" })), (true, true));
        assert_eq!(see("google", "gmail.com", json!({ "email_verified": true, "email": "x@gmail.com" })), (true, true));
        assert_eq!(see("microsoft", "b.c", json!({ "email_verified": true })), (false, true));
        assert_eq!(see("microsoft", "b.c", json!({ "email": null, "preferred_username": "z@b.c" })), (false, true));
    }
}
