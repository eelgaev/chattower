//! Personal API keys, with which other programs use ChatTower in the name of a user.

use super::*;

/// Every key begins with this, so people and secret scanners can tell what it is.
const PREFIX: &str = "ct-";

/// Whether the admin has turned the API on.
pub async fn on(app: &App) -> Result<bool, Fail> { Ok(app.store.setting("api").await?.is_some_and(|v| v == "1")) }

/// Who sends the request, by the key in `Authorization: Bearer <key>`. Cookies don't count here, so other websites
/// can't make a browser use the API.
pub async fn bearer(app: &App, r: &Request) -> Result<User, Fail> {
    if !on(app).await? { return Err(Fail::Status(403, "api_off")) }
    let key = r.bearer.as_deref().ok_or(Fail::Status(401, "no_key"))?;
    let found = if key.starts_with(PREFIX) && key.len() <= 100 { app.store.key_user(&auth::token_hash(key), now()).await? } else { None };
    found.ok_or(Fail::Status(401, "wrong_key"))
}

/// A user's own keys: `GET` lists them, `POST` makes one and shows it this once, `DELETE /<id>` revokes one.
pub async fn mine(app: &'static App, c: &mut Conn, r: &Request, user: &User, rest: [Option<&str>; 3]) -> Done {
    match (r.method, rest) {
        (Get, [None, ..]) => { let _room = page(app).await?; c.reply(&json!({ "on": on(app).await?, "list": app.store.api_keys(Some(user.id), 0).await? })).await }
        (Post, [None, ..]) => {
            #[derive(Deserialize)]
            struct Body { name: String }
            let (b, _room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
            let name = name(&b.name)?;
            if !on(app).await? { return Err(Fail::Status(403, "api_off")) }
            let key = format!("{PREFIX}{}", auth::new_token());
            let hint = format!("{}…{}", &key[..PREFIX.len() + 4], &key[key.len() - 4..]);
            let id = app.store.add_api_key(user.id, name, &auth::token_hash(&key), &hint).await?.ok_or(Fail::Status(400, "too_many_keys"))?;
            c.reply(&json!({ "id": id, "key": key })).await
        }
        (Delete, [s @ Some(_), None, _]) => if app.store.delete_api_key(Some(user.id), id(s)?).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) },
        _ => Err(NOT_FOUND),
    }
}

/// Everyone's keys, for admins: a page at a time with `?skip=`, and any of them can be revoked.
pub async fn all(app: &'static App, c: &mut Conn, r: &Request, rest: [Option<&str>; 3]) -> Done {
    match (r.method, rest) {
        (Get, [None, ..]) => {
            let skip = r.param("skip").and_then(|s| s.parse().ok()).unwrap_or(0);
            let _room = page(app).await?;
            c.reply(&app.store.api_keys(None, skip).await?).await
        }
        (Delete, [s @ Some(_), None, _]) => if app.store.delete_api_key(None, id(s)?).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) },
        _ => Err(NOT_FOUND),
    }
}
