//! Speech for a message. The recording passes from the browser to the speech server in small pieces, and is never saved.

use super::{chats::{self, wait, Stop}, *};
use crate::{client, llm::Embed, tools::speech::{self, Ear}};

/// About ten minutes.
const LARGEST: u64 = 20 << 20;

/// Whether the user can speak instead of type.
pub async fn usable(app: &App, user: &User) -> Result<bool, Fail> { Ok(may(app, user, speech::SPEECH).await? && speech::ear(app).await?.is_some()) }

pub(super) async fn ask(app: &'static App, c: &mut Conn, r: &Request, user: User, later: &mut Option<Later>) -> Done {
    #[derive(Deserialize)]
    struct Body { size: u64 }
    let (Body { size }, room) = c.json::<Body>(r, SMALL, Room::Kb(&app.room)).await?;
    drop(room);
    const OFF: Fail = Fail::Status(403, "speech_off");
    if !may(app, &user, speech::SPEECH).await? { return Err(OFF) }
    let ear = speech::ear(app).await?.ok_or(OFF)?;
    if size <= 44 { return Err(Fail::Status(400, "file_empty")) }
    if size > LARGEST { return Err(Fail::Status(413, "file_too_large")) }
    if chats::used_up(app, &user).await? { return Err(Fail::Status(429, "token_limit")) }
    *later = Some(Later::Listen(Box::new((user, ear)), size));
    Ok(())
}

pub async fn listen(app: &'static App, c: &mut Conn, user: &User, ear: &Ear, size: u64) -> Done {
    // It needs as much memory as a reply, so it stands in the same line.
    let Some(_slot) = chats::stand_in_line(app, c).await? else { return Ok(()) };
    let done = match Box::pin(hear(app, c, user, ear, size)).await {
        Ok(text) => c.event(&json!({ "text": text })).await.map_err(Stop::from),
        Err(e) => Err(e),
    };
    chats::end(c, user, done).await
}

async fn hear(app: &'static App, c: &mut Conn, user: &User, ear: &Ear, size: u64) -> Result<String, Stop> {
    let mut feed = files::fetch(app, c, user.id, &[Embed { id: 0, text: false, size, len: size, media: "" }]).await?;
    let (mut b, mut left) = (vec![0; 8 * 1024], size as usize);
    let first = b.len().min(left);
    feed.fill(&mut b[..first]).await?;
    if &b[..4] != b"RIFF" || &b[8..12] != b"WAVE" { return Err(client::Error { code: "file_kind", detail: String::new() }.into()) }
    let (mut call, tail) = wait(c, ear.begin(app, size)).await??;
    let mut n = first;
    loop {
        left -= n;
        if let Err(e) = call.write(&b[..n]).await { return Err(refused(call, e).await.into()) }
        if left == 0 { break }
        n = b.len().min(left);
        feed.fill(&mut b[..n]).await?;
    }
    drop(b);
    feed.finish();
    if let Err(e) = call.write(tail.as_bytes()).await { return Err(refused(call, e).await.into()) }
    Ok(wait(c, Box::pin(speech::text(call))).await??)
}

/// A server that stops reading may have said why.
async fn refused(call: client::Call, e: client::Error) -> client::Error {
    match speech::text(call).await { Err(why) if why.code != "server_connection" && why.code != "server_protocol" => why, _ => e }
}

/// Sends one second of silence, which is enough to find out whether the address, the key and the model are right.
pub async fn test(app: &'static App, c: &mut Conn) -> Done {
    let Some(ear) = speech::ear(app).await? else { return Err(Fail::Status(400, "speech_off")) };
    let _turn = app.lists.acquire().await.map_err(|_| Fail::Gone)?;
    const SOUND: u32 = 32_000;
    let ask = async {
        let (mut call, tail) = ear.begin(app, 44 + u64::from(SOUND)).await?;
        call.write(&speech::wav(SOUND)).await?;
        for _ in 0..SOUND / 1000 { call.write(&[0; 1000]).await? }
        call.write(tail.as_bytes()).await?;
        speech::text(call).await
    };
    let done = match tokio::time::timeout(Duration::from_secs(60), Box::pin(ask)).await { Ok(r) => r, Err(_) => client::err("server_timeout", "no answer in a minute") };
    match done {
        Ok(_) => c.reply(&json!({})).await,
        Err(e) => c.reply_with(502, "", &json!({ "error": e.code, "detail": e.detail })).await,
    }
}
