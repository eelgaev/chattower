//! Messages to an address that an admin has set up, about things an admin wants to know.
//! They wait in a short line in memory, so nothing in the app ever waits for them.

use crate::{client::{err, Call, Result, Url}, store::{self, User}, App};
use serde_json::{json, Value};
use std::{collections::{HashMap, VecDeque}, sync::Mutex, time::Duration};
use tokio::{sync::Notify, time::{sleep, timeout, Instant}};

/// What a message can be about.
pub const ABOUT: [&str; 3] = ["account", "limit", "server"];
/// Messages that may wait. When something happens more often than it can be sent, the newest ones are dropped.
const MOST: usize = 20;
/// A server that is away is only worth a message from time to time.
const AGAIN: Duration = Duration::from_secs(3600);

#[derive(Default)]
pub struct State { line: Mutex<VecDeque<String>>, more: Notify, away: Mutex<HashMap<i64, Instant>> }

/// Whether an admin wants messages of this kind.
async fn wanted(app: &App, about: &str) -> std::result::Result<bool, store::Error> {
    Ok(app.store.setting("hook_about").await?.is_some_and(|a| a.split(',').any(|x| x == about)) && app.store.setting("hook_url").await?.is_some_and(|u| !u.is_empty()))
}

fn put(app: &App, about: &str, text: &str, more: Value) {
    let mut line = app.hooks.line.lock().unwrap();
    if line.len() >= MOST { return eprintln!("error: webhook: too many messages are waiting, dropped: {text}") }
    line.push_back(message(about, text, more));
    app.hooks.more.notify_one();
}

/// `text` is for Slack, Mattermost and Google Chat, `content` for Discord, and the rest for programs.
fn message(about: &str, text: &str, more: Value) -> String {
    let mut v = json!({ "text": text, "content": text, "event": about });
    if let (Some(v), Value::Object(more)) = (v.as_object_mut(), more) { v.extend(more) }
    v.to_string()
}

/// Somebody made an account.
pub async fn joined(app: &App, email: &str) -> std::result::Result<(), store::Error> {
    if wanted(app, "account").await? { put(app, "account", &format!("{email} made an account."), json!({ "user": email })) }
    Ok(())
}

/// The last reply used up the tokens of this month.
pub async fn used_up(app: &App, user: &User, limit: i64) -> std::result::Result<(), store::Error> {
    if wanted(app, "limit").await? { put(app, "limit", &format!("{} has used all {limit} tokens of this month.", user.email), json!({ "user": user.email, "limit": limit })) }
    Ok(())
}

/// A chat could not get a reply, because of its LLM server.
pub async fn away(app: &App, id: i64, name: &str, detail: &str) -> std::result::Result<(), store::Error> {
    if !wanted(app, "server").await? { return Ok(()) }
    {
        let mut away = app.hooks.away.lock().unwrap();
        away.retain(|_, at| at.elapsed() < AGAIN);
        if away.contains_key(&id) { return Ok(()) }
        away.insert(id, Instant::now());
    }
    let detail: String = detail.chars().take(300).collect();
    put(app, "server", &format!("The LLM server {name} does not answer. {detail}"), json!({ "server": name, "detail": detail }));
    Ok(())
}

/// Tells the admin whether messages arrive.
pub async fn test(app: &App, url: &str) -> Result<()> { send(app, url, &message("test", "Messages from ChatTower arrive here.", json!({}))).await }

async fn send(app: &App, url: &str, body: &str) -> Result<()> {
    let Some(u) = Url::parse(url) else { return err("server_address", "the address is not valid") };
    // Google Chat refuses messages with anything but the text.
    let only = url.starts_with("https://chat.googleapis.com/").then(|| json!({ "text": serde_json::from_str::<Value>(body).unwrap_or_default()["text"] }).to_string());
    let body = only.as_deref().unwrap_or(body);
    let ask = async {
        let mut call = Call::open(app, &u, "POST", "", body.len()).await?;
        call.write(body.as_bytes()).await?;
        call.response().await?.check().await
    };
    timeout(Duration::from_secs(30), Box::pin(ask)).await.unwrap_or_else(|_| err("server_timeout", "no answer in 30 seconds"))
}

/// Sends what waits, one after the other.
pub async fn run(app: &'static App) {
    loop {
        let next = app.hooks.line.lock().unwrap().pop_front();
        let Some(body) = next else { app.hooks.more.notified().await; continue };
        for pause in [10, 60, 0] {
            // It may have been changed or switched off in the meantime.
            let url = match app.store.setting("hook_url").await { Ok(Some(u)) if !u.is_empty() => u, Ok(_) => break, Err(e) => { eprintln!("error: webhook: {e:?}"); break } };
            let sent = { let Ok(_turn) = app.lists.acquire().await else { return }; send(app, &url, &body).await };
            match sent {
                Ok(()) => break,
                // The address may contain a secret, and is not in this text.
                Err(e) if pause == 0 => eprintln!("error: webhook: {}: {}", e.code, e.detail),
                Err(_) => sleep(Duration::from_secs(pause)).await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn messages() {
        let v: Value = serde_json::from_str(&message("account", "a@b.c made an account.", json!({ "user": "a@b.c" }))).unwrap();
        assert_eq!(v, json!({ "text": "a@b.c made an account.", "content": "a@b.c made an account.", "event": "account", "user": "a@b.c" }));
    }
}
