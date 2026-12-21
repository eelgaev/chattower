//! Texts that users put into a message by typing `/`, and skills: texts that models read when they need them.

use super::*;
use crate::store::PAGE;

const MAX_TEXT: usize = 16 * 1024;

/// `skills` tells which of the two it is about.
pub async fn route(app: &'static App, c: &mut Conn, r: &Request, user: &User, skills: bool, rest: [Option<&str>; 3]) -> Done {
    match (r.method, rest) {
        (Get, [None, ..]) => { let _room = page(app).await?; c.reply(&app.store.prompts(user.id, skills).await?).await }
        (Get, [s, None, _]) => { let _room = page(app).await?; c.reply(&json!({ "text": app.store.prompt_text(user.id, id(s)?).await?.ok_or(NOT_FOUND)? })).await }
        (Post, [s, None, _]) => {
            #[derive(Deserialize)]
            struct Body { name: String, text: String, description: Option<String>, #[serde(default)] everyone: bool }
            let (b, _room) = c.json::<Body>(r, 2 * MAX_TEXT, Room::Kb(&app.room)).await?;
            let name = name(&b.name)?;
            // Users type the name of a prompt after a slash, so it has to be one word.
            if name.chars().count() > 64 || name.contains(|c: char| if skills { c.is_control() } else { c.is_whitespace() || c == '/' }) { return Err(Fail::Status(400, "bad_setting")) }
            let about = b.description.as_deref().map(str::trim).filter(|_| skills);
            if skills && !about.is_some_and(|d| !d.is_empty() && d.chars().count() <= 250) { return Err(Fail::Status(400, "bad_setting")) }
            if b.text.trim().is_empty() { return Err(Fail::Status(400, "empty")) }
            if b.text.len() > MAX_TEXT { return Err(Fail::Status(413, "too_large")) }
            if b.everyone && !user.admin { return Err(Fail::Status(403, "admin_only")) }
            let owner = (!b.everyone).then_some(user.id);
            let id = match s {
                Some(_) => { let i = id(s)?; if !app.store.update_prompt(user, i, owner, name, about, &b.text).await? { return Err(NOT_FOUND) } i }
                None => {
                    if app.store.prompts(user.id, skills).await?.iter().filter(|p| p.everyone == b.everyone).count() >= PAGE { return Err(Fail::Status(409, "too_many")) }
                    app.store.add_prompt(owner, name, about, &b.text).await?
                }
            };
            c.reply(&json!({ "id": id })).await
        }
        (Delete, [s, None, _]) => if app.store.delete_prompt(user, id(s)?).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) },
        _ => Err(NOT_FOUND),
    }
}
