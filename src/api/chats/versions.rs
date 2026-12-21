//! Versions: writing a message again or asking for another reply keeps what was there, and the user can
//! switch back to it. A chat can also be copied up to any message.

use super::*;

/// A message of the chat.
#[derive(Deserialize)]
pub(super) struct At { message: i64 }

/// Whether other models answer next to this chat, or it is one of them. Only outside of that are versions kept.
async fn comparing(app: &App, chat: &Chat) -> Result<bool, Fail> { Ok(chat.beside.is_some() || !app.store.beside(chat.id).await?.is_empty()) }

/// Puts a message and all after it aside, to write it again or to get another reply. While comparing, they are deleted.
pub(super) async fn cut(app: &'static App, c: &mut Conn, r: &Request, chat: &Chat) -> Done {
    let (b, _room) = c.json::<At>(r, SMALL, Room::Kb(&app.room)).await?;
    let _claim = Answering::claim(app, chat.id).ok_or(Fail::Status(409, "already_answering"))?;
    let done = if comparing(app, chat).await? { app.store.delete_from(chat.id, b.message).await? } else { app.store.branch(chat.id, b.message).await? };
    if done { c.reply(&json!({})).await } else { Err(NOT_FOUND) }
}

/// The other versions, as `[after, first]`: the message each goes on after (0 at the beginning), and its first message.
pub(super) async fn list(app: &'static App, c: &mut Conn, chat: &Chat) -> Done {
    let _room = page(app).await?;
    c.reply(&app.store.versions(chat.id).await?).await
}

/// Shows the version that begins with `message`.
pub(super) async fn switch(app: &'static App, c: &mut Conn, r: &Request, chat: &Chat) -> Done {
    let (b, _room) = c.json::<At>(r, SMALL, Room::Kb(&app.room)).await?;
    if comparing(app, chat).await? { return Err(Fail::Status(409, "comparing")) }
    let _claim = Answering::claim(app, chat.id).ok_or(Fail::Status(409, "already_answering"))?;
    if app.store.switch_version(chat.id, b.message).await? { c.reply(&json!({})).await } else { Err(NOT_FOUND) }
}

/// A new chat with the messages up to `message`, as they are shown now.
pub(super) async fn fork(app: &'static App, c: &mut Conn, r: &Request, user: &User, chat: &Chat) -> Done {
    let (b, _room) = c.json::<At>(r, SMALL, Room::Kb(&app.room)).await?;
    let id = app.store.fork(user.id, chat, b.message).await?.ok_or(NOT_FOUND)?;
    c.reply(&json!({ "id": id })).await
}
