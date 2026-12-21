//! Signing in through the whole server: links by email, the second step, passkeys and single sign-on,
//! against a fake mail server, fake sign-in services and a fake SAML identity provider.
use super::*;
use crate::{client, http, passkeys::base64url, store::SsoServer, totp};
use ring::{digest, rand::SystemRandom, signature::{self, EcdsaKeyPair, KeyPair}};
use serde_json::Value;
use std::sync::{Arc, Mutex};
use tokio::{io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader}, net::{TcpListener, TcpStream}, sync::Semaphore};

struct T { app: &'static App, port: u16 }

struct Res { status: u16, head: String, body: String }

impl Res {
    fn json(&self) -> Value { serde_json::from_str(&self.body).unwrap_or(Value::Null) }
    fn error(&self) -> String { self.json()["error"].as_str().unwrap_or("").to_owned() }
    fn header(&self, name: &str) -> Option<&str> { self.head.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(": ")) }
    fn cookie(&self, name: &str) -> Option<String> {
        self.head.lines().filter_map(|l| l.strip_prefix("set-cookie: ")).find_map(|c| c.strip_prefix(&format!("{name}="))?.split(';').next().map(str::to_owned)).filter(|v| !v.is_empty())
    }
    /// The cookie header for the session it started.
    fn session(&self) -> String { format!("session={}", self.cookie("session").unwrap_or_else(|| panic!("no session: {} {}", self.status, self.body))) }
}

async fn start() -> T {
    let store = Store::sqlite(":memory:", None).await.unwrap();
    let app: &'static App = Box::leak(Box::new(App::new(store, crate::tls(None).unwrap(), &pool::Limits::new(None, 1024), "/tmp")));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let conns: &'static Semaphore = Box::leak(Box::new(Semaphore::new(64)));
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = l.accept().await else { return };
            tokio::spawn(async move {
                let mut c = Conn::new(s);
                let done = match Box::pin(c.read_request(&app.partial, conns)).await { Ok(r) => Box::pin(handle(app, &mut c, r)).await, Err(e) => Err(e) };
                if let Err(e) = done { Box::pin(c.fail(e)).await }
                Box::pin(c.finish()).await;
            });
        }
    });
    T { app, port }
}

impl T {
    fn origin(&self) -> String { format!("http://localhost:{}", self.port) }

    async fn send(&self, req: &str) -> Res {
        let mut s = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).await.unwrap();
        let out = String::from_utf8(out).unwrap();
        let (head, body) = out.split_once("\r\n\r\n").unwrap();
        Res { status: head[9..12].parse().unwrap(), head: head.into(), body: body.into() }
    }

    /// Like the app in a browser on this site.
    async fn call(&self, method: &str, path: &str, cookie: &str, body: Option<Value>) -> Res {
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let mut h = format!("{method} {path} HTTP/1.1\r\nhost: localhost:{}\r\nsec-fetch-site: same-origin\r\nconnection: close\r\n", self.port);
        if method != "GET" { h += &format!("origin: {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n", self.origin(), body.len()) }
        if !cookie.is_empty() { h += &format!("cookie: {cookie}\r\n") }
        self.send(&format!("{h}\r\n{body}")).await
    }
    async fn post(&self, path: &str, cookie: &str, body: Value) -> Res { self.call("POST", &format!("/api/{path}"), cookie, Some(body)).await }
    async fn get(&self, path: &str, cookie: &str) -> Res { self.call("GET", &format!("/api/{path}"), cookie, None).await }

    /// A form, from `site` (`cross-site` or `same-origin`) with this origin.
    async fn form(&self, path: &str, cookie: &str, site: &str, origin: &str, fields: &[(&str, &str)]) -> Res {
        let body = fields.iter().map(|(k, v)| format!("{k}={}", client::percent(v))).collect::<Vec<_>>().join("&");
        let mut h = format!("POST {path} HTTP/1.1\r\nhost: localhost:{}\r\nsec-fetch-site: {site}\r\norigin: {origin}\r\nconnection: close\r\ncontent-type: application/x-www-form-urlencoded\r\ncontent-length: {}\r\n", self.port, body.len());
        if !cookie.is_empty() { h += &format!("cookie: {cookie}\r\n") }
        self.send(&format!("{h}\r\n{body}")).await
    }

    async fn admin(&self) -> String {
        let r = self.post("setup", "", json!({ "email": "boss@x.example", "password": "password1" })).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.session()
    }
    async fn id(&self, email: &str) -> i64 { self.app.store.user_by_email(email).await.unwrap().unwrap() }
    async fn me(&self, cookie: &str) -> Value { self.get("status", cookie).await.json()["user"].clone() }
}

/// A mail server on this computer that keeps who each email went to and its text.
async fn fake_smtp() -> (u16, Arc<Mutex<Vec<(String, String)>>>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let inbox: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let keep = inbox.clone();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = l.accept().await else { return };
            let keep = keep.clone();
            tokio::spawn(async move {
                let mut io = BufReader::new(s);
                io.write_all(b"220 fake ESMTP\r\n").await.unwrap();
                let (mut to, mut data, mut text) = (String::new(), false, String::new());
                loop {
                    let mut l = String::new();
                    if io.read_line(&mut l).await.unwrap_or(0) == 0 { return }
                    let u = l.to_ascii_uppercase();
                    let r = if data {
                        if l == ".\r\n" { data = false; keep.lock().unwrap().push((to.clone(), std::mem::take(&mut text))); "250 queued\r\n" } else { text += &l; continue }
                    } else if u.starts_with("EHLO ") { "250-fake\r\n250 8BITMIME\r\n" }
                    else if u.starts_with("MAIL FROM:") { "250 ok\r\n" }
                    else if u.starts_with("RCPT TO:") { to = l[8..].trim().trim_matches(['<', '>']).to_owned(); "250 ok\r\n" }
                    else if u.starts_with("DATA") { data = true; "354 go on\r\n" }
                    else if u.starts_with("QUIT") { let _ = io.write_all(b"221 bye\r\n").await; return }
                    else { "500 what\r\n" };
                    io.write_all(r.as_bytes()).await.unwrap();
                }
            });
        }
    });
    (port, inbox)
}

/// The text of an email, without its headers.
fn text_of(m: &str) -> String {
    let body: String = m.split_once("\r\n\r\n").unwrap().1.lines().collect();
    String::from_utf8(files::unbase64(&body.replace('+', "-").replace('/', "_")).unwrap()).unwrap()
}

/// Waits for email number `n` and gives the token of the link in it.
async fn link(inbox: &Mutex<Vec<(String, String)>>, n: usize, to: &str, kind: &str) -> String {
    for _ in 0..200 {
        if let Some((who, m)) = inbox.lock().unwrap().get(n) {
            assert_eq!(who, to);
            let t = text_of(m);
            let token = t.split(&format!("/#{kind}=")).nth(1).unwrap_or_else(|| panic!("no {kind} link in {t}"));
            return token.split_whitespace().next().unwrap().to_owned();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no email number {n}")
}

/// Gives time for an email that should not come.
async fn none_after(inbox: &Mutex<Vec<(String, String)>>, n: usize) {
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(inbox.lock().unwrap().len(), n, "{:?}", inbox.lock().unwrap().last());
}

async fn mail_on(t: &T, admin: &str) -> Arc<Mutex<Vec<(String, String)>>> {
    let (port, inbox) = fake_smtp().await;
    let r = t.post("settings", admin, json!({ "mail_host": "127.0.0.1", "mail_port": port.to_string(), "mail_security": "plain", "mail_from": "ChatTower <tower@x.example>", "mail_site": t.origin() })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    inbox
}

#[tokio::test]
async fn links_by_email() {
    let t = start().await;
    let admin = t.admin().await;
    assert_eq!(t.get("status", "").await.json()["forgot"], false);
    assert_eq!(t.post("forgot", "", json!({ "email": "boss@x.example" })).await.error(), "mail_off");
    assert_eq!(t.post("settings", &admin, json!({ "verify_email": "1" })).await.error(), "mail_off", "not without a mail server");
    let r = t.post("settings", &admin, json!({ "mail_host": "127.0.0.1", "mail_security": "plain", "mail_from": "tower@x.example" })).await;
    assert!(r.status == 400 && r.error() == "mail_settings", "the address for links is missing: {}", r.body);
    for bad in [json!({ "mail_site": "http://x.example/" }), json!({ "mail_port": "0" }), json!({ "mail_security": "ssl" }), json!({ "sign_up_domains": "X.example" })] { assert_eq!(t.post("settings", &admin, bad.clone()).await.error(), "bad_setting", "{bad}") }
    let r = t.post("settings", &admin, json!({ "mail_host": "smtp.x.example", "mail_security": "plain", "mail_from": "tower@x.example", "mail_site": t.origin() })).await;
    assert_eq!(r.error(), "mail_settings", "no plain text to other computers");

    // The admin tries it out.
    let inbox = mail_on(&t, &admin).await;
    assert_eq!(t.post("mail-test", &admin, json!({})).await.status, 200);
    assert_eq!(inbox.lock().unwrap()[0].0, "boss@x.example");
    assert!(text_of(&inbox.lock().unwrap()[0].1).contains("can send emails"));
    let settings = t.get("settings", &admin).await.json();
    assert!(settings["mail_host"] == "127.0.0.1" && settings["has_mail_password"] == false && settings.get("mail_password").is_none());
    assert_eq!(t.get("status", "").await.json()["forgot"], true);

    // Only some domains may sign up.
    t.post("settings", &admin, json!({ "sign_up": "1", "sign_up_domains": "y.example z.example" })).await;
    assert_eq!(t.post("signup", "", json!({ "email": "c@x.example", "password": "password1" })).await.error(), "domain_not_allowed");
    let you = t.post("signup", "", json!({ "email": "you@y.example", "password": "password1" })).await.session();
    assert_eq!(t.me(&you).await["email"], "you@y.example");

    // New accounts confirm their address first.
    t.post("settings", &admin, json!({ "verify_email": "1" })).await;
    let r = t.post("signup", "", json!({ "email": "new@z.example", "password": "password1" })).await;
    assert!(r.status == 200 && r.json()["verify"] == true && r.cookie("session").is_none(), "{}", r.body);
    let first = link(&inbox, 1, "new@z.example", "verify").await;
    let r = t.post("login", "", json!({ "email": "new@z.example", "password": "password1" })).await;
    assert!(r.status == 403 && r.error() == "unverified" && r.cookie("session").is_none());
    let second = link(&inbox, 2, "new@z.example", "verify").await;
    assert_ne!(first, second);
    assert_eq!(t.post("login", "", json!({ "email": "new@z.example", "password": "wrong-one" })).await.error(), "wrong_login", "the password comes first");
    none_after(&inbox, 3).await;
    assert_eq!(t.post("verify", "", json!({ "token": first })).await.status, 200);
    assert_eq!(t.post("verify", "", json!({ "token": first })).await.error(), "link_expired", "once");
    t.post("login", "", json!({ "email": "new@z.example", "password": "password1" })).await.session();

    // A new password, with the same answer whether there is an account or not.
    let r = t.post("forgot", "", json!({ "email": "nobody@y.example" })).await;
    assert_eq!((r.status, r.body.as_str()), (200, "{}"));
    none_after(&inbox, 3).await;
    assert_eq!(t.post("forgot", "", json!({ "email": "not an address" })).await.error(), "bad_email");
    assert_eq!(t.post("forgot", "", json!({ "email": " You@Y.example " })).await.body, "{}");
    let token = link(&inbox, 3, "you@y.example", "reset").await;
    assert_eq!(t.post("reset", "", json!({ "token": token, "password": "short" })).await.error(), "password_too_short");
    assert_eq!(t.post("reset", "", json!({ "token": "x".repeat(64), "password": "password2" })).await.error(), "link_expired");
    let r = t.post("reset", "", json!({ "token": token, "password": "password2" })).await;
    assert!(r.status == 200 && r.cookie("session").is_none());
    assert_eq!(t.me(&you).await, Value::Null, "signed out everywhere");
    assert_eq!(t.post("reset", "", json!({ "token": token, "password": "password3" })).await.error(), "link_expired", "once");
    assert_eq!(t.post("login", "", json!({ "email": "you@y.example", "password": "password1" })).await.error(), "wrong_login");
    t.post("login", "", json!({ "email": "you@y.example", "password": "password2" })).await.session();

    // Not too many emails to one address.
    for _ in 0..4 { assert_eq!(t.post("forgot", "", json!({ "email": "you@y.example" })).await.body, "{}") }
    link(&inbox, 5, "you@y.example", "reset").await;
    none_after(&inbox, 6).await;
    let id = t.id("you@y.example").await;
    assert_eq!(t.app.store.open_tickets("reset", Some(id)).await.unwrap(), 2, "three an hour");
}

/// The time step now, and the secret of the authenticator app that `cookie` sets up.
async fn new_app(t: &T, cookie: &str) -> Vec<u8> {
    let r = t.post("two-factor/new", cookie, json!({})).await;
    let secret = r.json()["secret"].as_str().unwrap().to_owned();
    assert!(r.json()["uri"].as_str().unwrap().starts_with("otpauth://totp/") && r.json()["uri"].as_str().unwrap().contains(&secret));
    let id = t.me(cookie).await["id"].as_i64().unwrap();
    let hex = t.app.store.totp_new(id).await.unwrap();
    let secret: Vec<u8> = (0..hex.len() / 2).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap()).collect();
    secret
}
fn step() -> i64 { now() / totp::PERIOD }

#[tokio::test]
async fn second_step() {
    let t = start().await;
    let admin = t.admin().await;
    t.post("users", &admin, json!({ "email": "you@x.example", "password": "password1" })).await;
    let you = t.post("login", "", json!({ "email": "you@x.example", "password": "password1" })).await.session();
    let secret = new_app(&t, &you).await;
    assert_eq!(t.post("two-factor", &you, json!({ "code": "000000x" })).await.error(), "wrong_code");
    let r = t.post("two-factor", &you, json!({ "code": totp::code(&secret, step()) })).await;
    let codes: Vec<String> = r.json()["codes"].as_array().unwrap().iter().map(|c| c.as_str().unwrap().to_owned()).collect();
    assert_eq!(codes.len(), totp::BACKUP_CODES);
    let me = t.me(&you).await;
    assert!(me["two_factor"] == true && me["backup_codes"] == 10);
    assert_eq!(t.post("two-factor/new", &you, json!({})).await.error(), "already_exists");

    // The password alone gives no session.
    let login = async || {
        let r = t.post("login", "", json!({ "email": "you@x.example", "password": "password1" })).await;
        assert!(r.status == 200 && r.cookie("session").is_none() && r.json()["passkeys"] == false, "{}", r.body);
        r.json()["second"].as_str().unwrap().to_owned()
    };
    let token = login().await;
    assert_eq!(t.post("second", "", json!({ "token": token, "code": "123" })).await.error(), "wrong_code");
    assert_eq!(t.post("second", "", json!({ "token": token, "code": totp::code(&secret, step()) })).await.error(), "wrong_code", "each code once");
    let r = t.post("second", "", json!({ "token": token, "code": totp::code(&secret, step() + 1) })).await;
    assert_eq!(t.me(&r.session()).await["email"], "you@x.example");
    assert_eq!(t.post("second", "", json!({ "token": token, "code": codes[0] })).await.error(), "second_again", "the proof works once");

    // A backup code works once.
    let token = login().await;
    t.post("second", "", json!({ "token": token, "code": codes[0].to_uppercase().replace('-', " - ") })).await.session();
    let token = login().await;
    assert_eq!(t.post("second", "", json!({ "token": token, "code": codes[0] })).await.error(), "wrong_code");
    t.post("second", "", json!({ "token": token, "code": codes[1] })).await.session();
    assert_eq!(t.me(&you).await["backup_codes"], 8);

    // Guessing: the proof is gone after five wrong codes, and then the user has to wait.
    let token = login().await;
    for _ in 0..4 { assert_eq!(t.post("second", "", json!({ "token": token, "code": "000000" })).await.error(), "wrong_code") }
    assert_eq!(t.post("second", "", json!({ "token": token, "code": "999999" })).await.error(), "wrong_code");
    assert_eq!(t.post("second", "", json!({ "token": token, "code": codes[2] })).await.error(), "second_again");
    let token = login().await;
    let r = t.post("second", "", json!({ "token": token, "code": codes[2] })).await;
    assert!(r.status == 429 && r.error() == "too_many_tries");
    assert_eq!(t.post("two-factor/codes", &you, json!({ "code": codes[2] })).await.error(), "too_many_tries");

    // The admin turns it off for somebody who lost their phone.
    let id = t.id("you@x.example").await;
    assert_eq!(t.call("DELETE", &format!("/api/users/{id}/two-factor"), &you, None).await.status, 403);
    assert_eq!(t.call("DELETE", &format!("/api/users/{id}/two-factor"), &admin, None).await.status, 200);
    let r = t.post("login", "", json!({ "email": "you@x.example", "password": "password1" })).await;
    let you = r.session();
    assert_eq!(t.me(&you).await["two_factor"], false);

    // On again: new backup codes, and off with a code.
    let secret = new_app(&t, &you).await;
    let codes = t.post("two-factor", &you, json!({ "code": totp::code(&secret, step()) })).await.json()["codes"].clone();
    assert_eq!(t.post("two-factor/codes", &you, json!({ "code": "nope" })).await.error(), "wrong_code");
    let more = t.post("two-factor/codes", &you, json!({ "code": codes[0] })).await.json()["codes"].clone();
    assert!(more.as_array().unwrap().len() == 10 && more != codes);
    assert_eq!(t.post("two-factor/off", &you, json!({ "code": codes[1] })).await.error(), "wrong_code", "the old codes are gone");
    assert_eq!(t.post("two-factor/off", &you, json!({ "code": more[0] })).await.status, 200);
    assert_eq!(t.me(&you).await["two_factor"], false);
    assert_eq!(t.post("two-factor/off", &you, json!({ "code": more[1] })).await.error(), "two_factor_off");
}

/// An authenticator with one P-256 key.
struct Authenticator { key: EcdsaKeyPair, id: Vec<u8>, rng: SystemRandom }

fn cbor_head(major: u8, n: usize) -> Vec<u8> { if n < 24 { vec![major << 5 | n as u8] } else if n < 256 { vec![major << 5 | 24, n as u8] } else { vec![major << 5 | 25, (n >> 8) as u8, n as u8] } }
fn cbor_bytes(b: &[u8]) -> Vec<u8> { [cbor_head(2, b.len()), b.to_vec()].concat() }
fn cbor_text(s: &str) -> Vec<u8> { [cbor_head(3, s.len()), s.as_bytes().to_vec()].concat() }

impl Authenticator {
    fn new() -> Self {
        let rng = SystemRandom::new();
        let p = EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        Authenticator { key: EcdsaKeyPair::from_pkcs8(&signature::ECDSA_P256_SHA256_ASN1_SIGNING, p.as_ref(), &rng).unwrap(), id: crate::auth::random::<16>().to_vec(), rng }
    }
    fn client_data(kind: &str, challenge: &str, origin: &str) -> Vec<u8> { json!({ "type": kind, "challenge": challenge, "origin": origin, "crossOrigin": false }).to_string().into_bytes() }

    /// What `navigator.credentials.create` gives the app.
    fn create(&self, options: &Value, origin: &str) -> Value {
        let o = &options["publicKey"];
        let rp = o["rp"]["id"].as_str().unwrap();
        let p = self.key.public_key().as_ref();
        let cose = [vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21], cbor_bytes(&p[1..33]), vec![0x22], cbor_bytes(&p[33..65])].concat();
        let data = [digest::digest(&digest::SHA256, rp.as_bytes()).as_ref(), &[0x45], &0u32.to_be_bytes(), &[0; 16], &(self.id.len() as u16).to_be_bytes(), &self.id, &cose].concat();
        let att = [vec![0xa3], cbor_text("fmt"), cbor_text("none"), cbor_text("attStmt"), vec![0xa0], cbor_text("authData"), cbor_bytes(&data)].concat();
        json!({ "clientDataJSON": base64url(&Self::client_data("webauthn.create", o["challenge"].as_str().unwrap(), origin)), "attestationObject": base64url(&att) })
    }

    /// What `navigator.credentials.get` gives the app. `flags` 5 is user present and verified.
    fn get(&self, options: &Value, origin: &str, flags: u8, count: u32, user: Option<i64>) -> Value {
        let o = &options["publicKey"];
        let cd = Self::client_data("webauthn.get", o["challenge"].as_str().unwrap(), origin);
        let data = [digest::digest(&digest::SHA256, o["rpId"].as_str().unwrap().as_bytes()).as_ref(), &[flags], &count.to_be_bytes()].concat();
        let signed = [data.clone(), digest::digest(&digest::SHA256, &cd).as_ref().to_vec()].concat();
        let sig = self.key.sign(&self.rng, &signed).unwrap();
        json!({ "id": base64url(&self.id), "clientDataJSON": base64url(&cd), "authenticatorData": base64url(&data), "signature": base64url(sig.as_ref()), "userHandle": user.map(|u| base64url(&u.to_be_bytes())) })
    }
}

#[tokio::test]
async fn passkeys() {
    let t = start().await;
    let admin = t.admin().await;
    let me = t.id("boss@x.example").await;
    let origin = t.origin();
    let k = Authenticator::new();

    // Made in the settings.
    let o = t.post("passkeys/options", &admin, json!({})).await.json();
    assert!(o["publicKey"]["rp"]["id"] == "localhost" && o["publicKey"]["user"]["id"] == base64url(&me.to_be_bytes()) && o["publicKey"]["excludeCredentials"] == json!([]));
    let mut made = k.create(&o, "https://evil.example");
    made["name"] = "Laptop".into();
    assert_eq!(t.post("passkeys", &admin, made).await.error(), "passkey_failed", "another site");
    let o = t.post("passkeys/options", &admin, json!({})).await.json();
    let mut made = k.create(&o, &origin);
    made["name"] = "Laptop".into();
    let r = t.post("passkeys", &admin, made.clone()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(t.post("passkeys", &admin, made).await.error(), "passkey_failed", "the challenge works once");
    let o = t.post("passkeys/options", &admin, json!({})).await.json();
    assert_eq!(o["publicKey"]["excludeCredentials"][0]["id"], base64url(&k.id));
    let mut again = k.create(&o, &origin);
    again["name"] = "".into();
    assert_eq!(t.post("passkeys", &admin, again).await.error(), "already_exists");
    let list = t.get("passkeys", &admin).await.json();
    assert!(list.as_array().unwrap().len() == 1 && list[0]["name"] == "Laptop" && list[0]["used"] == 0);

    // Signing in with it alone.
    let o = t.post("passkey/options", "", json!({})).await.json();
    assert!(o["publicKey"]["rpId"] == "localhost" && o["publicKey"]["userVerification"] == "required");
    let r = t.post("passkey", "", k.get(&o, &origin, 1, 0, Some(me))).await;
    assert_eq!(r.error(), "wrong_passkey", "without user verification");
    let o = t.post("passkey/options", "", json!({})).await.json();
    let used = k.get(&o, &origin, 5, 0, Some(me));
    let r = t.post("passkey", "", used.clone()).await;
    assert_eq!(t.me(&r.session()).await["email"], "boss@x.example");
    assert_eq!(t.post("passkey", "", used).await.error(), "passkey_failed", "each challenge once");
    let o = t.post("passkey/options", "", json!({})).await.json();
    assert_eq!(t.post("passkey", "", k.get(&o, &origin, 5, 0, Some(me + 1))).await.error(), "wrong_passkey", "somebody else's user handle");
    let o = t.post("passkey/options", "", json!({})).await.json();
    let other = Authenticator::new();
    assert_eq!(t.post("passkey", "", other.get(&o, &origin, 5, 0, None)).await.error(), "wrong_passkey", "an unknown key");
    let o = t.post("passkey/options", "", json!({})).await.json();
    assert_eq!(t.post("passkey", "", Authenticator { id: k.id.clone(), ..Authenticator::new() }.get(&o, &origin, 5, 0, None)).await.error(), "wrong_passkey", "another key with the same id");
    // A key that counts can't go back.
    let o = t.post("passkey/options", "", json!({})).await.json();
    t.post("passkey", "", k.get(&o, &origin, 5, 7, None)).await.session();
    let o = t.post("passkey/options", "", json!({})).await.json();
    assert_eq!(t.post("passkey", "", k.get(&o, &origin, 5, 7, None)).await.error(), "wrong_passkey");
    assert!(t.get("passkeys", &admin).await.json()[0]["used"].as_i64().unwrap() > 0);

    // As the second step.
    let secret = new_app(&t, &admin).await;
    t.post("two-factor", &admin, json!({ "code": totp::code(&secret, step()) })).await;
    let r = t.post("login", "", json!({ "email": "boss@x.example", "password": "password1" })).await;
    assert_eq!(r.json()["passkeys"], true);
    let token = r.json()["second"].as_str().unwrap().to_owned();
    assert_eq!(t.post("second/options", "", json!({ "token": "nope" })).await.error(), "second_again");
    let o = t.post("second/options", "", json!({ "token": token })).await.json();
    assert_eq!(o["publicKey"]["allowCredentials"][0]["id"], base64url(&k.id));
    // Only for that one sign-in.
    let o2 = t.post("passkey/options", "", json!({})).await.json();
    assert_eq!(t.post("second", "", json!({ "token": token, "passkey": k.get(&o2, &origin, 5, 8, None) })).await.error(), "passkey_failed");
    let r = t.post("second", "", json!({ "token": token, "passkey": k.get(&o, &origin, 1, 9, None) })).await;
    assert_eq!(t.me(&r.session()).await["email"], "boss@x.example", "presence is enough with a password");

    // Renamed and removed.
    let id = list[0]["id"].as_i64().unwrap();
    assert_eq!(t.post(&format!("passkeys/{id}"), &admin, json!({ "name": "Phone" })).await.status, 200);
    assert_eq!(t.get("passkeys", &admin).await.json()[0]["name"], "Phone");
    assert_eq!(t.call("DELETE", &format!("/api/passkeys/{id}"), &admin, None).await.status, 200);
    assert_eq!(t.get("passkeys", &admin).await.json(), json!([]));
    let o = t.post("passkey/options", "", json!({})).await.json();
    assert_eq!(t.post("passkey", "", k.get(&o, &origin, 5, 10, None)).await.error(), "wrong_passkey");
}

/// A web server that answers with `answer(method and path, headers, body)`, and keeps what it was asked.
type Answer = dyn Fn(&str, &str, &str) -> (u16, String) + Send + Sync;
async fn fake_service(answer: Arc<Answer>) -> (u16, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let keep = log.clone();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = l.accept().await else { return };
            let (answer, keep) = (answer.clone(), keep.clone());
            tokio::spawn(async move {
                let mut io = BufReader::new(s);
                let (mut first, mut head, mut len) = (String::new(), String::new(), 0);
                io.read_line(&mut first).await.unwrap();
                loop {
                    let mut l = String::new();
                    if io.read_line(&mut l).await.unwrap() == 0 || l == "\r\n" { break }
                    if let Some(v) = l.to_ascii_lowercase().strip_prefix("content-length:") { len = v.trim().parse().unwrap() }
                    head += &l.to_ascii_lowercase();
                }
                let mut body = vec![0; len];
                io.read_exact(&mut body).await.unwrap();
                let what = first.split(' ').take(2).collect::<Vec<_>>().join(" ");
                let body = String::from_utf8(body).unwrap();
                keep.lock().unwrap().push(format!("{what}\n{head}\n{body}"));
                let (status, out) = answer(&what, &head, &body);
                let _ = io.write_all(format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}", out.len()).as_bytes()).await;
            });
        }
    });
    (port, log)
}

/// A value from a form or an address.
fn field(s: &str, name: &str) -> Option<String> { http::fields(s.split_once('?').map_or(s, |x| x.1)).into_iter().find(|(k, _)| k == name).map(|(_, v)| v) }

/// Begins signing in at server `id`: the address to go to, and the cookie for the way back.
async fn begin(t: &T, id: i64, cookie: &str) -> (String, String) {
    let r = t.post(&format!("sso/{id}"), cookie, json!({ "origin": t.origin() })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let sso = format!("sso={}", r.cookie("sso").unwrap());
    (r.json()["url"].as_str().unwrap().to_owned(), if cookie.is_empty() { sso } else { format!("{cookie}; {sso}") })
}

#[tokio::test]
async fn github_discord_facebook() {
    let t = start().await;
    let admin = t.admin().await;
    // Who each access token is, at each service.
    let (port, log) = fake_service(Arc::new(|what: &str, head: &str, body: &str| {
        let token = head.lines().find_map(|l| l.strip_prefix("authorization: bearer ")).unwrap_or("").trim().to_owned();
        match what {
            "POST /token" => {
                assert!(body.contains("client_secret=s3cret") && body.contains("code_verifier="), "{body}");
                (200, json!({ "access_token": format!("t-{}", field(body, "code").unwrap()), "token_type": "bearer" }).to_string())
            }
            "GET /user" => (200, json!({ "id": if token == "t-gh2" { 43 } else { 42 }, "login": "octo" }).to_string()),
            "GET /user/emails" => (200, json!([{ "email": "other@x.example", "primary": false, "verified": true }, { "email": "Octo@X.example", "primary": true, "verified": token == "t-gh1" }]).to_string()),
            "GET /users/@me" => (200, json!({ "id": "80351110224678912", "email": "disc@x.example", "verified": token == "t-dc1" }).to_string()),
            "GET /me?fields=id,email" => (200, json!({ "id": token.clone(), "email": if token == "t-fb1" { "fb@x.example" } else { "boss@x.example" } }).to_string()),
            _ => (404, "{}".into()),
        }
    })).await;
    let at = |p: &str| format!("http://127.0.0.1:{port}{p}");
    let mut ids = vec![];
    for (kind, about) in [("github", "/user"), ("discord", "/users/@me"), ("facebook", "/me?fields=id,email")] {
        let s = SsoServer { name: kind.into(), kind: kind.into(), issuer: kind.into(), client_id: "app".into(), secret: "s3cret".into(), begin: at("/authorize"), token: at("/token"), about: at(about), joins: true, ..SsoServer::default() };
        ids.push(t.app.store.add_sso_server(&s).await.unwrap());
    }
    let sso = t.get("status", "").await.json()["sso"].clone();
    assert_eq!(sso[0], json!({ "id": ids[0], "name": "github", "kind": "github" }));

    let back = async |id: i64, code: &str| {
        let (url, cookie) = begin(&t, id, "").await;
        assert!(url.starts_with(&at("/authorize?")) && field(&url, "code_challenge_method").as_deref() == Some("S256") && field(&url, "redirect_uri") == Some(format!("{}/api/sso/callback", t.origin())), "{url}");
        let state = field(&url, "state").unwrap();
        let r = t.call("GET", &format!("/api/sso/callback?code={code}&state={state}"), &cookie, None).await;
        assert_eq!(r.status, 302);
        (r.header("location").unwrap().to_owned(), r.cookie("session"))
    };
    // GitHub: only the primary address, if it was confirmed.
    let (to, session) = back(ids[0], "gh1").await;
    assert!(to == "/" && session.is_some(), "{to}");
    assert!(t.app.store.user_by_email("octo@x.example").await.unwrap().is_some());
    assert!(log.lock().unwrap().iter().any(|l| l.starts_with("POST /token") && l.contains("code=gh1")));
    assert_eq!(field(&begin(&t, ids[0], "").await.0, "scope").as_deref(), Some("read:user user:email"));
    let (to, session) = back(ids[0], "gh2").await;
    assert!(to == "/?problem=sso_email" && session.is_none(), "{to}");
    // Discord: only a confirmed address.
    assert_eq!(back(ids[1], "dc2").await.0, "/?problem=sso_email");
    let (to, session) = back(ids[1], "dc1").await;
    assert!(to == "/" && session.is_some());
    // Facebook: a new account, but not into somebody else's.
    let (to, session) = back(ids[2], "fb1").await;
    assert!(to == "/" && session.is_some());
    assert_eq!(back(ids[2], "fb2").await.0, "/?problem=sso_connect");
    // Wrong state, and the user said no.
    let (url, cookie) = begin(&t, ids[0], "").await;
    assert_eq!(t.call("GET", "/api/sso/callback?code=gh1&state=x", &cookie, None).await.header("location"), Some("/?problem=sso_again"));
    let state = field(&url, "state").unwrap();
    assert_eq!(t.call("GET", &format!("/api/sso/callback?error=access_denied&state={state}"), &cookie, None).await.header("location"), Some("/?problem=sso_denied"));
    // The admin sees no secret, and the addresses of the services are fixed.
    let list = t.get("sso-servers", &admin).await.json();
    assert!(list[0]["has_secret"] == true && !list.to_string().contains("s3cret"));
    let r = t.post("sso-servers", &admin, json!({ "name": "GitHub", "kind": "github", "client_id": "c", "secret": "s", "joins": false, "address": "https://evil.example" })).await;
    let s = t.app.store.sso_server(r.json()["id"].as_i64().unwrap()).await.unwrap().unwrap();
    assert!(s.begin == "https://github.com/login/oauth/authorize" && s.address.is_empty() && s.about == "https://api.github.com/user");
}

fn pem(label: &str, der: &[u8]) -> String {
    let b = files::base64(der);
    let lines: Vec<&str> = b.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap()).collect();
    format!("-----BEGIN {label}-----\n{}\n-----END {label}-----\n", lines.join("\n"))
}

#[tokio::test]
async fn apple() {
    let t = start().await;
    let admin = t.admin().await;
    let rng = SystemRandom::new();
    let p8 = EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let public = EcdsaKeyPair::from_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, p8.as_ref(), &rng).unwrap().public_key().as_ref().to_vec();
    let nonce: Arc<Mutex<String>> = Arc::default();
    let n = nonce.clone();
    let (port, _) = fake_service(Arc::new(move |what: &str, _: &str, body: &str| {
        assert_eq!(what, "POST /auth/token");
        // Apple checks the secret that we signed with the admin's key.
        let jwt = field(body, "client_secret").unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        let part = |i: usize| serde_json::from_slice::<Value>(&files::unbase64(parts[i]).unwrap()).unwrap();
        assert_eq!(part(0), json!({ "alg": "ES256", "kid": "KEY123" }));
        let c = part(1);
        assert!(c["iss"] == "TEAM123" && c["sub"] == "com.x.app" && c["aud"] == "https://appleid.apple.com" && c["exp"].as_i64().unwrap() > now(), "{c}");
        let signed = format!("{}.{}", parts[0], parts[1]);
        if signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, &public).verify(signed.as_bytes(), &files::unbase64(parts[2]).unwrap()).is_err() { return (400, json!({ "error": "invalid_client" }).to_string()) }
        assert!(field(body, "code_verifier").is_none() && field(body, "client_id").as_deref() == Some("com.x.app"));
        let claims = json!({ "iss": "https://appleid.apple.com", "aud": "com.x.app", "exp": now() + 600, "sub": "001234.abc", "nonce": *n.lock().unwrap(), "email": "x7@privaterelay.appleid.com", "email_verified": "true" });
        let id_token = format!("e30.{}.sig", base64url(claims.to_string().as_bytes()));
        (200, json!({ "access_token": "a", "id_token": id_token }).to_string())
    })).await;

    // Set up with the .p8 file.
    let mut apple = json!({ "name": "Apple", "kind": "apple", "client_id": "com.x.app", "team_id": "TEAM123", "key_id": "KEY123", "joins": true, "secret": "-----BEGIN PRIVATE KEY-----\nnope\n-----END PRIVATE KEY-----" });
    assert_eq!(t.post("sso-servers", &admin, apple.clone()).await.error(), "sso_key");
    apple["secret"] = pem("PRIVATE KEY", p8.as_ref()).into();
    apple["team_id"] = "TEAM 1".into();
    assert_eq!(t.post("sso-servers", &admin, apple.clone()).await.error(), "bad_setting");
    apple["team_id"] = "TEAM123".into();
    let r = t.post("sso-servers", &admin, apple).await;
    let id = r.json()["id"].as_i64().unwrap_or_else(|| panic!("{}", r.body));
    let mut s = t.app.store.sso_server(id).await.unwrap().unwrap();
    assert!(s.issuer == "https://appleid.apple.com" && s.begin == "https://appleid.apple.com/auth/authorize");
    s.token = format!("http://127.0.0.1:{port}/auth/token");
    t.app.store.update_sso_server(&s, true).await.unwrap();

    let (url, cookie) = begin(&t, id, "").await;
    assert!(field(&url, "response_mode").as_deref() == Some("form_post") && field(&url, "scope").as_deref() == Some("name email") && field(&url, "code_challenge").is_none(), "{url}");
    *nonce.lock().unwrap() = field(&url, "nonce").unwrap();
    let state = field(&url, "state").unwrap();
    // Apple posts the answer from its own site, so the cookie doesn't come along. A page of ours posts it again.
    let r = t.form("/api/sso/callback", "", "cross-site", "https://appleid.apple.com", &[("code", "c1"), ("state", &state), ("user", "{\"name\":{}}"), ("again", "1")]).await;
    assert!(r.status == 200 && r.cookie("session").is_none() && r.header("content-type").unwrap().starts_with("text/html"));
    let csp = r.header("content-security-policy").unwrap();
    assert!(csp.contains("default-src 'none'") && csp.contains("form-action 'self'"), "{csp}");
    assert!(r.body.contains(r#"action="/api/sso/callback""#) && r.body.contains(r#"name="code" value="c1""#) && r.body.contains(r#"name="again" value="1""#) && !r.body.contains("name=\"user\""), "{}", r.body);
    // Escaped.
    let r = t.form("/api/sso/callback", "", "cross-site", "https://appleid.apple.com", &[("code", "\"><script>x()</script>"), ("state", &state)]).await;
    assert!(r.body.contains("&quot;&gt;&lt;script&gt;") && !r.body.contains("<script>x()"));
    // From another site with the cookie: not before our page posted it.
    let r = t.form("/api/sso/callback", &cookie, "same-origin", "https://evil.example", &[("code", "c1"), ("state", &state), ("again", "1")]).await;
    assert_eq!(r.header("location"), Some("/?problem=sso_again"));
    let r = t.form("/api/sso/callback", &cookie, "same-origin", &t.origin(), &[("code", "c1"), ("state", &state), ("again", "1")]).await;
    assert_eq!(r.header("location"), Some("/"), "{}", r.head);
    assert_eq!(t.me(&r.session()).await["email"], "x7@privaterelay.appleid.com");
}

/// A time as SAML writes it.
fn iso(t: i64) -> String { format!("{}T{:02}:{:02}:{:02}Z", day(t), t % 86400 / 3600, t % 3600 / 60, t % 60) }

/// The answer of the identity provider to request `req`, signed.
fn saml_answer(t: &T, id: i64, req: &str, assertion: &str, email: &str) -> String { saml_answer_for(&t.origin(), id, req, assertion, email) }

/// The same for the service provider at `origin`, which may be another site.
fn saml_answer_for(origin: &str, id: i64, req: &str, assertion: &str, email: &str) -> String {
    let (acs, sp, at) = (format!("{origin}/api/sso/acs"), format!("{origin}/api/sso/{id}/metadata"), now());
    let xml = format!(r#"<samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" ID="_r{assertion}" Version="2.0" IssueInstant="{now}" Destination="{acs}" InResponseTo="{req}"><saml:Issuer>https://idp.example/</saml:Issuer><samlp:Status><samlp:StatusCode Value="urn:oasis:names:tc:SAML:2.0:status:Success"/></samlp:Status><saml:Assertion ID="{assertion}" Version="2.0" IssueInstant="{now}"><saml:Issuer>https://idp.example/</saml:Issuer>{sig}<saml:Subject><saml:NameID Format="urn:oasis:names:tc:SAML:2.0:nameid-format:persistent">u-17</saml:NameID><saml:SubjectConfirmation Method="urn:oasis:names:tc:SAML:2.0:cm:bearer"><saml:SubjectConfirmationData InResponseTo="{req}" Recipient="{acs}" NotOnOrAfter="{until}"/></saml:SubjectConfirmation></saml:Subject><saml:Conditions NotBefore="{before}" NotOnOrAfter="{until}"><saml:AudienceRestriction><saml:Audience>{sp}</saml:Audience></saml:AudienceRestriction></saml:Conditions><saml:AuthnStatement AuthnInstant="{now}"><saml:AuthnContext><saml:AuthnContextClassRef>urn:oasis:names:tc:SAML:2.0:ac:classes:Password</saml:AuthnContextClassRef></saml:AuthnContext></saml:AuthnStatement><saml:AttributeStatement><saml:Attribute Name="mail"><saml:AttributeValue>{email}</saml:AttributeValue></saml:Attribute></saml:AttributeStatement></saml:Assertion></samlp:Response>"#,
        now = iso(at), until = iso(at + 300), before = iso(at - 60), sig = crate::saml::fake_idp::signature(assertion));
    files::base64(crate::saml::fake_idp::sign(&xml).as_bytes())
}

fn idp_metadata(binding: &str) -> String {
    let cert: String = crate::saml::fake_idp::CERT.lines().filter(|l| !l.starts_with("-----")).collect();
    format!(r#"<md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata" entityID="https://idp.example/"><md:IDPSSODescriptor protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol"><md:KeyDescriptor use="signing"><ds:KeyInfo xmlns:ds="http://www.w3.org/2000/09/xmldsig#"><ds:X509Data><ds:X509Certificate>{cert}</ds:X509Certificate></ds:X509Data></ds:KeyInfo></md:KeyDescriptor><md:SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:{binding}" Location="https://idp.example/sso"/></md:IDPSSODescriptor></md:EntityDescriptor>"#)
}

/// Value `name` in a page with a form.
fn input(page: &str, name: &str) -> String {
    let v = page.split(&format!(r#"name="{name}" value=""#)).nth(1).unwrap().split('"').next().unwrap();
    v.replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

#[tokio::test]
async fn saml() {
    let t = start().await;
    let admin = t.admin().await;
    let r = t.post("sso-servers", &admin, json!({ "name": "Okta", "kind": "saml", "joins": true, "domains": "", "metadata": idp_metadata("HTTP-Redirect"), "site": t.origin() })).await;
    assert!(r.status == 400 && r.error() == "saml_metadata" && r.json()["detail"].as_str().unwrap().contains("HTTP-POST"));
    assert_eq!(t.post("sso-servers", &admin, json!({ "name": "Okta", "kind": "saml", "joins": true, "metadata": "<x/>", "site": t.origin() })).await.error(), "saml_metadata");
    // The address of this site comes with it.
    for bad in ["", "javascript:x", "https://x.example/path"] {
        assert_eq!(t.post("sso-servers", &admin, json!({ "name": "Okta", "kind": "saml", "joins": true, "metadata": idp_metadata("HTTP-POST"), "site": bad })).await.error(), "sso_site", "{bad}");
    }
    let r = t.post("sso-servers", &admin, json!({ "name": "Okta", "kind": "saml", "joins": true, "domains": "", "metadata": idp_metadata("HTTP-POST"), "site": format!("{}/", t.origin()) })).await;
    let id = r.json()["id"].as_i64().unwrap_or_else(|| panic!("{}", r.body));
    assert_eq!(t.app.store.sso_server(id).await.unwrap().unwrap().site, t.origin());
    // Saved again without metadata, it keeps what it had.
    assert_eq!(t.post(&format!("sso-servers/{id}"), &admin, json!({ "name": "Okta!", "kind": "saml", "joins": true, "site": t.origin() })).await.status, 200);
    assert_eq!(t.get("sso-servers", &admin).await.json()[0]["site"], t.origin());

    // Saved before there was an address: nobody can sign in with it until an admin saves it again.
    let mut s = t.app.store.sso_server(id).await.unwrap().unwrap();
    s.site = String::new();
    t.app.store.update_sso_server(&s, true).await.unwrap();
    assert_eq!(t.post(&format!("sso/{id}"), "", json!({ "origin": t.origin() })).await.error(), "sso_site_missing");
    assert_eq!(t.call("GET", &format!("/api/sso/{id}/metadata"), "", None).await.status, 409);
    s.site = t.origin();
    t.app.store.update_sso_server(&s, true).await.unwrap();
    // Only from the saved address.
    let r = t.post(&format!("sso/{id}"), "", json!({ "origin": "https://staging.example" })).await;
    assert!(r.error() == "sso_site_other" && r.json()["detail"] == t.origin() && r.cookie("sso").is_none(), "{}", r.body);

    let m = t.call("GET", &format!("/api/sso/{id}/metadata"), "", None).await;
    assert!(m.status == 200 && m.body.contains(&format!(r#"entityID="{}/api/sso/{id}/metadata""#, t.origin())) && m.body.contains(&format!(r#"Location="{}/api/sso/acs""#, t.origin())), "{}", m.body);

    // To the identity provider, by a form of ours.
    let (url, cookie) = begin(&t, id, "").await;
    assert_eq!(url, format!("{}/api/sso/{id}/go", t.origin()));
    assert_eq!(t.call("GET", &url[t.origin().len()..], "", None).await.header("location"), Some("/?problem=sso_again"), "not without the cookie");
    let page = t.call("GET", &url[t.origin().len()..], &cookie, None).await.body;
    assert!(page.contains(r#"action="https://idp.example/sso""#));
    let relay = input(&page, "RelayState");
    let request = String::from_utf8(files::unbase64(&input(&page, "SAMLRequest").replace('+', "-").replace('/', "_")).unwrap()).unwrap();
    let req = format!("_{relay}");
    assert!(request.contains(&format!(r#"ID="{req}""#)), "{request}");

    // And back, posted from its site and then from ours.
    let answer = saml_answer(&t, id, &req, "_a1", "Pat@Y.example");
    let r = t.form("/api/sso/acs", "", "cross-site", "https://idp.example", &[("SAMLResponse", &answer), ("RelayState", &relay)]).await;
    assert!(r.body.contains(r#"action="/api/sso/acs""#) && input(&r.body, "SAMLResponse") == answer && input(&r.body, "again") == "1");
    let post = async |answer: &str| t.form("/api/sso/acs", &cookie, "same-origin", &t.origin(), &[("SAMLResponse", answer), ("RelayState", &relay), ("again", "1")]).await;
    let r = post(&answer).await;
    assert_eq!(r.header("location"), Some("/"), "{}", r.head);
    assert_eq!(t.me(&r.session()).await["email"], "pat@y.example");
    // Each answer once.
    assert_eq!(post(&answer).await.header("location"), Some("/?problem=sso_again"));
    // Signed by the identity provider, and for our request.
    let changed = files::base64(String::from_utf8(files::unbase64(&answer.replace('+', "-").replace('/', "_")).unwrap()).unwrap().replace("Pat@Y.example", "boss@x.example").as_bytes());
    assert_eq!(post(&changed).await.header("location"), Some("/?problem=sso_failed"));
    assert_eq!(post(&saml_answer(&t, id, "_other", "_a2", "pat@y.example")).await.header("location"), Some("/?problem=sso_failed"));
    // Another sign-in finds the same person by the name the identity provider gives.
    let (_, cookie) = begin(&t, id, "").await;
    let page = t.call("GET", &format!("/api/sso/{id}/go"), &cookie, None).await.body;
    let relay = input(&page, "RelayState");
    let r = t.form("/api/sso/acs", &cookie, "same-origin", &t.origin(), &[("SAMLResponse", &saml_answer(&t, id, &format!("_{relay}"), "_a3", "changed@y.example")), ("RelayState", &relay), ("again", "1")]).await;
    assert_eq!(t.me(&r.session()).await["email"], "pat@y.example");

    // An answer of the same identity provider for another service provider, like a ChatTower for tests at another address.
    // Even with a cookie that names that address (which only the server can sign), it is for the address that the admin saved.
    let staging = "https://staging.example";
    let cookie = format!("sso={}", super::sso::cookie_at(id, "st1", staging));
    let r = t.form("/api/sso/acs", &cookie, "same-origin", staging, &[("SAMLResponse", &saml_answer_for(staging, id, "_st1", "_a4", "pat@y.example")), ("RelayState", "st1"), ("again", "1")]).await;
    assert_eq!(r.header("location"), Some("/?problem=sso_failed"), "{}", r.head);
    assert!(r.cookie("session").is_none());
    // A cookie that was changed in the browser doesn't count.
    let (_, cookie) = begin(&t, id, "").await;
    let page = t.call("GET", &format!("/api/sso/{id}/go"), &cookie, None).await.body;
    let relay = input(&page, "RelayState");
    let forged = cookie.replace(&auth::hex(t.origin().as_bytes()), &auth::hex(staging.as_bytes()));
    assert_ne!(forged, cookie);
    assert_eq!(t.call("GET", &format!("/api/sso/{id}/go"), &forged, None).await.header("location"), Some("/?problem=sso_again"));
    let answer = saml_answer(&t, id, &format!("_{relay}"), "_a5", "pat@y.example");
    let r = t.form("/api/sso/acs", &forged, "same-origin", staging, &[("SAMLResponse", &answer), ("RelayState", &relay), ("again", "1")]).await;
    assert_eq!(r.header("location"), Some("/?problem=sso_again"));
    // The real one still works with the same answer.
    let r = t.form("/api/sso/acs", &cookie, "same-origin", &t.origin(), &[("SAMLResponse", &answer), ("RelayState", &relay), ("again", "1")]).await;
    assert_eq!(t.me(&r.session()).await["email"], "pat@y.example");
}

#[tokio::test]
async fn wrong_passwords_wait() {
    let t = start().await;
    t.admin().await;
    t.app.store.create_user("pat@x.example", &auth::hash("password2".into()).await.unwrap(), false).await.unwrap();
    let login = async |email: &str, password: &str| t.post("login", "", json!({ "email": email, "password": password })).await;
    let waits = |r: &Res| r.status == 429 && r.error() == "too_many_passwords" && r.header("retry-after").and_then(|s| s.parse::<i64>().ok()).is_some_and(|s| (FIRST_WAIT - 5..=FIRST_WAIT).contains(&s));
    // The right password starts the count over.
    for _ in 1..FREE_GUESSES { assert_eq!(login("pat@x.example", "wrong-one").await.error(), "wrong_login") }
    assert_eq!(login("Pat@X.example", "password2").await.status, 200);
    for _ in 0..FREE_GUESSES { assert_eq!(login("pat@x.example", "wrong-one").await.error(), "wrong_login") }
    // Then even the right one waits, and the answer says for how long.
    let r = login("pat@x.example", "password2").await;
    assert!(waits(&r), "{} {}", r.head, r.body);
    // Others don't wait.
    assert_eq!(login("boss@x.example", "password1").await.status, 200);
    // An address without an account answers the same way, so it can't be told from one with an account.
    for _ in 0..FREE_GUESSES { assert_eq!(login("nobody@x.example", "wrong-one").await.error(), "wrong_login") }
    let r = login("nobody@x.example", "password2").await;
    assert!(waits(&r), "{} {}", r.head, r.body);

    // The current password when changing it counts for the same address.
    t.app.store.create_user("carl@x.example", &auth::hash("password3".into()).await.unwrap(), false).await.unwrap();
    let session = login("carl@x.example", "password3").await.session();
    let change = async |old: &str| t.post("password", &session, json!({ "old": old, "new": "password4" })).await;
    for _ in 0..FREE_GUESSES { assert_eq!(change("wrong-one").await.error(), "wrong_password") }
    let r = change("password3").await;
    assert!(waits(&r), "{} {}", r.head, r.body);
    assert!(waits(&login("carl@x.example", "password3").await));
    // A new password by email shows that the address is theirs, so they don't wait for the guesses of others.
    let inbox = mail_on(&t, &login("boss@x.example", "password1").await.session()).await;
    assert_eq!(t.post("forgot", "", json!({ "email": "pat@x.example" })).await.status, 200);
    let token = link(&inbox, 0, "pat@x.example", "reset").await;
    assert_eq!(t.post("reset", "", json!({ "token": token, "password": "password5" })).await.status, 200);
    assert_eq!(login("pat@x.example", "password5").await.status, 200);
}

#[tokio::test]
async fn sign_up_domains() {
    let t = start().await;
    t.admin().await;
    for (k, v) in [("sign_up", "1"), ("sign_up_domains", "corp.example")] { t.app.store.set_setting(k, v).await.unwrap() }
    let join = async |email: &str| t.post("signup", "", json!({ "email": email, "password": "password1" })).await;
    // The domain after the last @ is on the list, but the address has two.
    assert_eq!(join("x@evil.example@corp.example").await.error(), "bad_email");
    assert_eq!(join("x@evil.example").await.error(), "domain_not_allowed");
    assert_eq!(join("x@corp.example").await.status, 200);
}

#[tokio::test]
async fn sign_ins_dont_wait_in_line_for_ever() {
    let t = start().await;
    t.admin().await;
    let login = async |password: &str| t.post("login", "", json!({ "email": "boss@x.example", "password": password })).await;
    // While every place is taken, a sign-in is told soon to come back, and when.
    let all = t.app.logins.acquire_many(pool::MAX_LOGINS as u32).await.unwrap();
    let began = std::time::Instant::now();
    for r in [login("password1").await, t.post("passkey", "", json!({ "id": "x", "clientDataJSON": "x", "authenticatorData": "x", "signature": "x" })).await, t.post("second", "", json!({ "token": "x", "code": "123456" })).await] {
        assert_eq!((r.status, r.error().as_str(), r.header("retry-after")), (429, "server_busy", Some("1")), "{}", r.body);
    }
    assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
    drop(all);
    assert_eq!(login("password1").await.status, 200);
    // A wrong password gives its place back before it waits, so that waiting doesn't keep others out. With one place
    // left and three wrong passwords at the same time, none of them waits for the others' half seconds.
    let three = t.app.logins.acquire_many(pool::MAX_LOGINS as u32 - 1).await.unwrap();
    let (a, b, c) = tokio::join!(login("wrong-one"), login("wrong-one"), login("wrong-one"));
    let wrong = [a, b, c];
    assert!(wrong.iter().all(|r| r.error() == "wrong_login"), "{:?}", wrong.iter().map(|r| &r.body).collect::<Vec<_>>());
    drop(three);
}

#[tokio::test]
async fn forms_from_services_cant_hold_the_room() {
    let t = start().await;
    t.admin().await;
    let head = |site: &str, len: usize| format!("POST /api/sso/acs HTTP/1.1\r\nhost: localhost:{}\r\nsec-fetch-site: {site}\r\norigin: https://idp.example\r\nconnection: close\r\ncontent-type: application/x-www-form-urlencoded\r\ncontent-length: {len}\r\n\r\n", t.port);
    let room = t.app.room.available_permits();
    // Without an attempt of this browser, nothing is read: it is sent to begin again, at once.
    let began = std::time::Instant::now();
    let r = t.send(&head("same-origin", 60_000)).await;
    assert_eq!((r.status, r.header("location")), (302, Some("/?problem=sso_again")), "{}", r.body);
    let id = t.app.store.add_sso_server(&SsoServer { name: "Corp".into(), kind: "saml".into(), site: t.origin(), ..SsoServer::default() }).await.unwrap();
    let good = super::sso::cookie_at(id, "st", &t.origin());
    let other = super::sso::cookie_at(id + 1, "st", &t.origin());
    for cookie in [format!("{}{}", &good[..good.len() - 1], if good.ends_with('0') { '1' } else { '0' }), other] {
        let r = t.send(&head("same-origin", 60_000).replace("\r\n\r\n", &format!("\r\ncookie: sso={cookie}\r\n\r\n"))).await;
        assert_eq!(r.header("location"), Some("/?problem=sso_again"), "{cookie}");
    }
    // With one, it is.
    let r = t.form("/api/sso/acs", &format!("sso={good}"), "same-origin", &t.origin(), &[("SAMLResponse", "x"), ("RelayState", "st"), ("again", "1")]).await;
    assert_eq!(r.header("location"), Some("/?problem=sso_failed"));
    assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
    assert_eq!(t.send(&head("cross-site", 64 * 1024 + 1)).await.status, 413);
    // From the service's site, a body that never comes holds back only the next one of these.
    let mut slow = TcpStream::connect(("127.0.0.1", t.port)).await.unwrap();
    slow.write_all(head("cross-site", 60_000).as_bytes()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(t.app.room.available_permits() >= room - 120, "it takes room for one body at most");
    let r = t.form("/api/sso/acs", "", "cross-site", "https://idp.example", &[("SAMLResponse", "x"), ("RelayState", "y")]).await;
    assert_eq!(r.header("location"), Some("/?problem=server_busy"));
    assert_eq!(t.post("login", "", json!({ "email": "boss@x.example", "password": "password1" })).await.status, 200, "others go on");
    drop(slow);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(t.app.room.available_permits(), room);
    let r = t.form("/api/sso/acs", "", "cross-site", "https://idp.example", &[("SAMLResponse", "x"), ("RelayState", "y")]).await;
    assert!(r.status == 200 && r.body.contains(r#"name="again" value="1""#), "{} {}", r.status, r.body);
}
