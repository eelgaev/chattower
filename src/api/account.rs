//! Signing in beyond the password: links by email to reset it or confirm the address, a second step with
//! an authenticator app or backup codes, and passkeys.
//!
//! Links and other proofs that work once are kept only as hashes, in the table `tickets`. Answers about an
//! email address are the same whether there is an account for it or not, and come before anything is looked up.

use super::*;
use crate::{mail, passkeys, store::{Auth, Passkey}, totp};
use serde_json::Value;

/// How long a link in an email works.
const RESET_SECONDS: i64 = 3600;
const VERIFY_SECONDS: i64 = 86_400;
/// How long the second step of signing in and a passkey challenge may take.
const STEP_SECONDS: i64 = 300;
/// Wrong codes for one second step; after that, the password is needed again.
const STEP_TRIES: i64 = 5;
/// Every this many wrong codes in a row close the second step of the user for `WAIT` seconds.
const FAILS: i64 = 5;
const WAIT: i64 = 900;
/// Emails to one address per hour, to one user per day, and to everybody per hour.
const PER_ADDRESS: i64 = 3;
const PER_USER: i64 = 10;
const PER_HOUR: i64 = 200;
/// Open passkey challenges of one user, and of people who aren't signed in yet.
const OPEN_ADDS: i64 = 5;
const OPEN_SIGN_INS: i64 = 200;
const WRONG_CODE: Fail = Fail::Status(400, "wrong_code");
const EXPIRED: Fail = Fail::Status(400, "link_expired");
const SECOND_AGAIN: Fail = Fail::Status(400, "second_again");
const WRONG_PASSKEY: Fail = Fail::Status(401, "wrong_passkey");
const PASSKEY_FAILED: Fail = Fail::Status(400, "passkey_failed");

/// The admin's mail server and the address of this app for links in emails; `None` without them.
pub async fn smtp(app: &App) -> Result<Option<(mail::Smtp, String)>, Fail> {
    let get = async |k: &str| -> Result<String, Fail> { Ok(app.store.setting(k).await?.unwrap_or_default()) };
    let (host, site) = (get("mail_host").await?, get("mail_site").await?);
    if host.is_empty() || site.is_empty() { return Ok(None) }
    let s = mail::Smtp {
        host, port: get("mail_port").await?.parse().unwrap_or(587), security: mail::Security::parse(&get("mail_security").await?).unwrap_or(mail::Security::StartTls),
        username: get("mail_user").await?, password: get("mail_password").await?, from: get("mail_from").await?,
    };
    Ok(Some((s, site)))
}

/// Sends one email. Errors go to the log only, without anything secret.
async fn send(app: &App, s: &mail::Smtp, to: &str, subject: &str, text: &str) -> Result<(), mail::Error> {
    // Outgoing TLS takes the same room as other calls to servers.
    let _turn = app.lists.acquire().await.map_err(|_| mail::Error { code: "mail_connection", detail: "shutting down".into() })?;
    mail::send(s, &crate::dns::lookup(&s.host).await, &app.tls, to, subject, text).await
}

pub enum Link { Reset, Verify }

/// Emails a link that works once, unless too many went out. Call it after the answer was sent: the connection
/// closes first, so nobody can tell from the time it took whether there is an account.
pub async fn send_link(app: &App, c: &mut Conn, user: i64, address: &str, link: Link) -> Done {
    c.finish().await;
    let Some((s, site)) = smtp(app).await? else { return Ok(()) };
    let at = now();
    let (to_address, to_user) = (format!("a:{}", auth::token_hash(address)), format!("u:{user}"));
    if app.store.mails_since(&to_address, at - 3600).await? >= PER_ADDRESS || app.store.mails_since(&to_user, at - 86_400).await? >= PER_USER || app.store.mails_since("all", at - 3600).await? >= PER_HOUR {
        eprintln!("error: email: too many emails, so none was sent");
        return Ok(());
    }
    let token = auth::new_token();
    let (kind, seconds) = match link { Link::Reset => ("reset", RESET_SECONDS), Link::Verify => ("verify", VERIFY_SECONDS) };
    app.store.add_ticket(&auth::token_hash(&token), kind, Some(user), "", at + seconds).await?;
    app.store.mail_sent(&[&to_address, &to_user, "all"]).await?;
    let url = format!("{site}/#{kind}={token}");
    let (subject, text) = match link {
        Link::Reset => ("ChatTower: new password / סיסמה חדשה", format!(
            "Somebody asked for a new password for {address} at ChatTower. To choose one, open this link within an hour:\n\n{url}\n\nIf it wasn't you, nothing changes and you can ignore this email.\n\n\
             מישהו ביקש סיסמה חדשה עבור {address} ב-ChatTower. כדי לבחור אחת, יש לפתוח את הקישור תוך שעה:\n\n{url}\n\nאם זה לא היית את/ה, שום דבר לא משתנה ואפשר להתעלם מהמייל.\n")),
        Link::Verify => ("ChatTower: confirm your address / אישור הכתובת", format!(
            "To confirm that {address} is yours and start using ChatTower, open this link within a day:\n\n{url}\n\nIf you didn't make an account, you can ignore this email.\n\n\
             כדי לאשר ש-{address} שייכת לך ולהתחיל להשתמש ב-ChatTower, יש לפתוח את הקישור תוך יום:\n\n{url}\n\nאם לא יצרת חשבון, אפשר להתעלם מהמייל.\n")),
    };
    if let Err(e) = send(app, &s, address, subject, &text).await { eprintln!("error: email: {}: {}", e.code, e.detail) }
    Ok(())
}

/// The admin tries the mail settings with an email to themselves.
pub async fn mail_test(app: &'static App, c: &mut Conn, me: &User) -> Done {
    let (s, _) = smtp(app).await?.ok_or(Fail::Status(400, "mail_off"))?;
    let text = "This email shows that ChatTower can send emails.\n\nהמייל הזה מראה ש-ChatTower יכולה לשלוח מיילים.\n";
    match send(app, &s, &me.email, "ChatTower: test / בדיקה", text).await {
        Ok(()) => c.reply(&json!({})).await,
        Err(e) => c.reply_with(502, "", &json!({ "error": e.code, "detail": e.detail })).await,
    }
}

/// Everything here that needs no session.
pub async fn signed_out(app: &'static App, c: &mut Conn, r: &Request, area: &str, s1: Option<&str>) -> Done {
    match (area, s1) {
        ("forgot", None) => forgot(app, c, r).await,
        ("reset", None) => reset(app, c, r).await,
        ("verify", None) => verify(app, c, r).await,
        ("second", None) => Box::pin(second(app, c, r)).await,
        ("second", Some("options")) => second_options(app, c, r).await,
        ("passkey", Some("options")) => sign_in_options(app, c, r).await,
        ("passkey", None) => {
            let (b, _room, _turn) = login_json::<Assertion>(app, c, r, 2 * passkeys::MAX_CLIENT_DATA + SMALL).await?;
            // Without a password, the passkey alone has to show that it is this person.
            let id = Box::pin(passkey_user(app, r, &b, None, true)).await?;
            start_session(app, c, r, id).await
        }
        _ => Err(NOT_FOUND),
    }
}

async fn forgot(app: &'static App, c: &mut Conn, r: &Request) -> Done {
    #[derive(Deserialize)]
    struct Body { email: String }
    let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
    if smtp(app).await?.is_none() { return Err(Fail::Status(400, "mail_off")) }
    let address = email(&b.email)?;
    c.reply(&json!({})).await?;
    if let Some(user) = app.store.user_by_email(&address).await? { Box::pin(send_link(app, c, user, &address, Link::Reset)).await? }
    Ok(())
}

async fn reset(app: &'static App, c: &mut Conn, r: &Request) -> Done {
    #[derive(Deserialize)]
    struct Body { token: String, password: String }
    let (b, _room, _turn) = login_json::<Body>(app, c, r, SMALL).await?;
    // A password that can't be used doesn't use up the link.
    check_password(&b.password)?;
    let t = app.store.take_ticket(&auth::token_hash(b.token.trim()), "reset").await?.ok_or(EXPIRED)?;
    let hash = auth::hash(b.password).await.map_err(Fail::Internal)?;
    // Everybody who was signed in as this user is signed out, and the user signs in with the new password.
    let user = t.user.ok_or(EXPIRED)?;
    if !app.store.reset_password(user, &hash).await? { return Err(EXPIRED) }
    // The link showed that the address is theirs, so wrong passwords of others don't keep them waiting.
    if let Some(a) = app.store.auth_of(user).await? { app.store.password_passed(&guesser(&a.email)).await? }
    c.reply(&json!({})).await
}

async fn verify(app: &'static App, c: &mut Conn, r: &Request) -> Done {
    #[derive(Deserialize)]
    struct Body { token: String }
    let (b, _room, _turn) = login_json::<Body>(app, c, r, SMALL).await?;
    let t = app.store.take_ticket(&auth::token_hash(b.token.trim()), "verify").await?.ok_or(EXPIRED)?;
    if !app.store.email_verified(t.user.ok_or(EXPIRED)?).await? { return Err(EXPIRED) }
    c.reply(&json!({})).await
}

/// After the password: the browser gets a proof for the second step, and no session yet.
pub async fn after_password(app: &'static App, c: &mut Conn, r: &Request, user: i64) -> Done {
    let a = app.store.auth_of(user).await?.ok_or(Fail::Status(401, "wrong_login"))?;
    if a.unverified {
        // The first email may have gone missing.
        c.reply_with(403, "", &json!({ "error": "unverified" })).await?;
        return Box::pin(send_link(app, c, user, &a.email, Link::Verify)).await;
    }
    if a.totp.is_empty() { return start_session(app, c, r, user).await }
    let token = auth::new_token();
    app.store.add_ticket(&auth::token_hash(&token), "second", Some(user), "", now() + STEP_SECONDS).await?;
    let keys = !app.store.passkeys(user).await?.is_empty();
    c.reply(&json!({ "second": token, "passkeys": keys })).await
}

/// Checks a code of the authenticator app or a backup code, with the limits for guessing.
/// Takes the place for signing in, to give it back before waiting after a wrong code.
async fn check_code(app: &App, user: i64, a: &Auth, code: &str, turn: SemaphorePermit<'_>) -> Result<(), Fail> {
    if a.second_wait > now() { return Err(Fail::Status(429, "too_many_tries")) }
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if code.is_empty() || code.len() > 40 { return Err(WRONG_CODE) }
    let secret = unhex(&a.totp);
    let good = if code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()) {
        match totp::check(&secret, &code, now(), a.totp_step) { Some(step) => app.store.totp_used(user, step).await?, None => false }
    } else { !secret.is_empty() && app.store.use_backup_code(user, &totp::backup_hash(user, &code)).await? };
    if good { app.store.second_passed(user).await?; return Ok(()) }
    drop(turn);
    app.store.second_failed(user, FAILS, WAIT).await?;
    sleep(Duration::from_millis(500)).await;
    Err(WRONG_CODE)
}

fn unhex(s: &str) -> Vec<u8> { (0..s.len() / 2).filter_map(|i| u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()).collect() }

/// What browsers send when a passkey was used, in base64url.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Assertion { id: String, #[serde(rename = "clientDataJSON")] client_data_json: String, authenticator_data: String, signature: String, user_handle: Option<String> }

async fn second(app: &'static App, c: &mut Conn, r: &Request) -> Done {
    #[derive(Deserialize)]
    struct Body { token: String, code: Option<String>, passkey: Option<Assertion> }
    let (b, _room, turn) = login_json::<Body>(app, c, r, 2 * passkeys::MAX_CLIENT_DATA + SMALL).await?;
    let hash = auth::token_hash(b.token.trim());
    let t = app.store.ticket(&hash, "second").await?.ok_or(SECOND_AGAIN)?;
    let user = t.user.ok_or(SECOND_AGAIN)?;
    let a = app.store.auth_of(user).await?.filter(|a| !a.totp.is_empty()).ok_or(SECOND_AGAIN)?;
    match (b.code, b.passkey) {
        (_, Some(p)) => { Box::pin(passkey_user(app, r, &p, Some(user), false)).await?; drop(turn) }
        (Some(code), None) => if let Err(e) = check_code(app, user, &a, &code, turn).await {
            if matches!(e, Fail::Status(_, "wrong_code")) { app.store.ticket_missed(&hash, STEP_TRIES).await? }
            return Err(e);
        },
        (None, None) => return Err(WRONG_CODE),
    }
    // Only one of two at the same time gets in.
    app.store.take_ticket(&hash, "second").await?.ok_or(SECOND_AGAIN)?;
    start_session(app, c, r, user).await
}

/// The site the browser is on, which is where passkeys belong: the origin, and the host without a port.
fn site(r: &Request) -> Result<(&str, &str), Fail> {
    let o = r.origin.as_deref().ok_or(PASSKEY_FAILED)?;
    let host = o.strip_prefix("https://").or_else(|| o.strip_prefix("http://")).ok_or(PASSKEY_FAILED)?;
    let host = if host.starts_with('[') { host.split_once(']').map(|(h, _)| &h[1..]).ok_or(PASSKEY_FAILED)? } else { host.split(':').next().unwrap_or("") };
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b)) { return Err(PASSKEY_FAILED) }
    Ok((o, host))
}

/// A new challenge for passkeys, kept for a few minutes.
async fn challenge(app: &App, kind: &str, user: Option<i64>, most: i64) -> Result<String, Fail> {
    if app.store.open_tickets(kind, user).await? >= most { return Err(Fail::Status(429, "too_many")) }
    let ch = passkeys::base64url(&passkeys::challenge());
    app.store.add_ticket(&auth::token_hash(&ch), kind, user, "", now() + STEP_SECONDS).await?;
    Ok(ch)
}

fn allow(keys: &[Passkey]) -> Vec<Value> { keys.iter().map(|k| json!({ "type": "public-key", "id": k.credential })).collect() }

/// For a passkey in the second step: only those of the user who typed the password.
async fn second_options(app: &'static App, c: &mut Conn, r: &Request) -> Done {
    #[derive(Deserialize)]
    struct Body { token: String }
    let (b, _room, _turn) = login_json::<Body>(app, c, r, SMALL).await?;
    let user = app.store.ticket(&auth::token_hash(b.token.trim()), "second").await?.and_then(|t| t.user).ok_or(SECOND_AGAIN)?;
    let (_, rp) = site(r)?;
    let ch = challenge(app, "passkey", Some(user), OPEN_ADDS).await?;
    let keys = app.store.passkeys(user).await?;
    c.reply(&json!({ "publicKey": { "challenge": ch, "rpId": rp, "timeout": STEP_SECONDS * 1000, "userVerification": "preferred", "allowCredentials": allow(&keys) } })).await
}

/// For signing in with a passkey alone: the browser offers the ones it has for this site.
async fn sign_in_options(app: &'static App, c: &mut Conn, r: &Request) -> Done {
    let (_, rp) = site(r)?;
    let ch = challenge(app, "passkey", None, OPEN_SIGN_INS).await?;
    c.reply(&json!({ "publicKey": { "challenge": ch, "rpId": rp, "timeout": STEP_SECONDS * 1000, "userVerification": "required" } })).await
}

fn unb64(s: &str, most: usize) -> Result<Vec<u8>, Fail> { if s.len() > most * 4 / 3 + 4 { return Err(PASSKEY_FAILED) } crate::files::unbase64(s).ok_or(PASSKEY_FAILED) }

/// The challenge in what the browser signed, which tells which ticket it is for.
fn challenge_of(client_data: &[u8]) -> Result<String, Fail> {
    #[derive(Deserialize)]
    struct Data { challenge: String }
    let d: Data = serde_json::from_slice(client_data).map_err(|_| PASSKEY_FAILED)?;
    if d.challenge.len() > 100 { return Err(PASSKEY_FAILED) }
    Ok(d.challenge)
}

/// Whose passkey signed the challenge. `who` is the user it must be, if the challenge was for one.
async fn passkey_user(app: &App, r: &Request, a: &Assertion, who: Option<i64>, need_verified: bool) -> Result<i64, Fail> {
    let (origin, rp) = site(r)?;
    let client_data = unb64(&a.client_data_json, passkeys::MAX_CLIENT_DATA)?;
    let data = unb64(&a.authenticator_data, passkeys::MAX_CLIENT_DATA)?;
    let signature = unb64(&a.signature, 1024)?;
    let ch = challenge_of(&client_data)?;
    // A challenge works once, even when the passkey is wrong.
    let t = app.store.take_ticket(&auth::token_hash(&ch), "passkey").await?.ok_or(PASSKEY_FAILED)?;
    if t.user != who { return Err(PASSKEY_FAILED) }
    if a.id.len() > passkeys::MAX_ID * 4 / 3 + 4 { return Err(WRONG_PASSKEY) }
    let k = app.store.passkey_by_credential(&a.id).await?.ok_or(WRONG_PASSKEY)?;
    if who.is_some_and(|u| u != k.user_id) { return Err(WRONG_PASSKEY) }
    if let Some(h) = a.user_handle.as_deref().filter(|h| !h.is_empty()) { if unb64(h, 64)? != k.user_id.to_be_bytes() { return Err(WRONG_PASSKEY) } }
    let key = unhex(&k.public_key);
    let stored = passkeys::Stored { public_key: &key, sign_count: k.sign_count as u32 };
    let count = passkeys::verify(&stored, &client_data, &data, &signature, &crate::files::unbase64(&ch).ok_or(PASSKEY_FAILED)?, origin, rp, need_verified).map_err(|_| WRONG_PASSKEY)?;
    // Two sign-ins with the same count at once: only one of them.
    if !app.store.passkey_used(k.id, k.sign_count, i64::from(count)).await? { return Err(WRONG_PASSKEY) }
    Ok(k.user_id)
}

/// Settings of a signed-in user: two-factor sign-in and passkeys.
pub async fn mine(app: &'static App, c: &mut Conn, r: &Request, me: &User, area: &str, rest: [Option<&str>; 3]) -> Done {
    #[derive(Deserialize)]
    struct Code { code: String }
    match (r.method, area, rest) {
        (Post, "two-factor", [Some("new"), None, _]) => {
            let a = app.store.auth_of(me.id).await?.ok_or(Fail::Status(401, "signed_out"))?;
            if !a.totp.is_empty() { return Err(Fail::Status(409, "already_exists")) }
            let secret = totp::new_secret();
            app.store.set_totp_new(me.id, &auth::hex(&secret)).await?;
            c.reply(&json!({ "secret": totp::base32(&secret), "uri": totp::uri(&secret, "ChatTower", &me.email) })).await
        }
        (Post, "two-factor", [None, ..]) => {
            let (b, _room, turn) = login_json::<Code>(app, c, r, SMALL).await?;
            let new = app.store.totp_new(me.id).await?;
            let code: String = b.code.chars().filter(|c| !c.is_whitespace()).collect();
            let Some(step) = totp::check(&unhex(&new), &code, now(), 0).filter(|_| !new.is_empty()) else { drop(turn); sleep(Duration::from_millis(500)).await; return Err(WRONG_CODE) };
            let codes = totp::backup_codes();
            let hashes: Vec<String> = codes.iter().map(|c| totp::backup_hash(me.id, c)).collect();
            if !app.store.totp_on(me.id, &new, step, &hashes).await? { return Err(WRONG_CODE) }
            c.reply(&json!({ "codes": codes })).await
        }
        (Post, "two-factor", [Some(what @ ("codes" | "off")), None, _]) => {
            let (b, _room, turn) = login_json::<Code>(app, c, r, SMALL).await?;
            let a = app.store.auth_of(me.id).await?.filter(|a| !a.totp.is_empty()).ok_or(Fail::Status(409, "two_factor_off"))?;
            check_code(app, me.id, &a, &b.code, turn).await?;
            if what == "off" { app.store.totp_off(me.id).await?; return c.reply(&json!({})).await }
            let codes = totp::backup_codes();
            let hashes: Vec<String> = codes.iter().map(|c| totp::backup_hash(me.id, c)).collect();
            app.store.set_backup_codes(me.id, &hashes).await?;
            c.reply(&json!({ "codes": codes })).await
        }
        (Get, "passkeys", [None, ..]) => {
            let v: Vec<_> = app.store.passkeys(me.id).await?.into_iter().map(|k| json!({ "id": k.id, "name": k.name, "created": k.created, "used": k.used })).collect();
            c.reply(&v).await
        }
        (Post, "passkeys", [Some("options"), None, _]) => {
            let (_, rp) = site(r)?;
            let keys = app.store.passkeys(me.id).await?;
            if keys.len() as i64 >= crate::store::MAX_PASSKEYS { return Err(Fail::Status(409, "too_many")) }
            let ch = challenge(app, "passkey_add", Some(me.id), OPEN_ADDS).await?;
            let algs: Vec<Value> = passkeys::ALGORITHMS.iter().map(|a| json!({ "type": "public-key", "alg": a })).collect();
            c.reply(&json!({ "publicKey": {
                "challenge": ch, "rp": { "name": "ChatTower", "id": rp }, "user": { "id": passkeys::base64url(&me.id.to_be_bytes()), "name": me.email, "displayName": me.email },
                "pubKeyCredParams": algs, "timeout": STEP_SECONDS * 1000, "attestation": "none", "excludeCredentials": allow(&keys),
                "authenticatorSelection": { "residentKey": "required", "requireResidentKey": true, "userVerification": "preferred" } } })).await
        }
        (Post, "passkeys", [None, ..]) => {
            #[derive(Deserialize)]
            struct Body { name: String, #[serde(rename = "clientDataJSON")] client_data_json: String, #[serde(rename = "attestationObject")] attestation_object: String }
            let (b, _room) = c.json::<Body>(r, 2 * passkeys::MAX_ATTESTATION, Room::Kb(&app.room)).await?;
            let (origin, rp) = site(r)?;
            let client_data = unb64(&b.client_data_json, passkeys::MAX_CLIENT_DATA)?;
            let attestation = unb64(&b.attestation_object, passkeys::MAX_ATTESTATION)?;
            let ch = challenge_of(&client_data)?;
            let t = app.store.take_ticket(&auth::token_hash(&ch), "passkey_add").await?.ok_or(PASSKEY_FAILED)?;
            if t.user != Some(me.id) { return Err(PASSKEY_FAILED) }
            let made = passkeys::register(&client_data, &attestation, &crate::files::unbase64(&ch).ok_or(PASSKEY_FAILED)?, origin, rp).map_err(|_| PASSKEY_FAILED)?;
            let name = if b.name.trim().is_empty() { "Passkey" } else { name(&b.name)? };
            match app.store.add_passkey(me.id, &passkeys::base64url(&made.id), &auth::hex(&made.public_key), i64::from(made.sign_count), name).await {
                Ok(Some(id)) => c.reply(&json!({ "id": id })).await,
                Ok(None) => Err(Fail::Status(409, "too_many")),
                Err(crate::store::Error::Duplicate) => Err(Fail::Status(409, "already_exists")),
                Err(e) => Err(e.into()),
            }
        }
        (Post, "passkeys", [s @ Some(_), None, _]) => {
            #[derive(Deserialize)]
            struct Body { name: String }
            let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            if app.store.rename_passkey(me.id, id(s)?, name(&b.name)?).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) }
        }
        (Delete, "passkeys", [s @ Some(_), None, _]) => if app.store.delete_passkey(me.id, id(s)?).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) },
        _ => Err(NOT_FOUND),
    }
}
