//! Search by meaning, if an admin has chosen an embedding model. It turns every passage of the files
//! into a list of numbers, a vector, and texts that mean similar things get similar ones. Vectors are
//! kept on disk next to their file. A search reads them in small pieces, so they never fill the memory.

use super::project::{Best, Walk};
use crate::{auth, client::{err, Error, Result}, files::{self, Storage}, llm, scan::{Found, Scan}, store::{self, File, Server}, App};
use serde_json::Value;
use crate::os::FileExt;
use std::{future::Future, io, sync::{atomic::{AtomicU64, Ordering::Relaxed}, Arc, Mutex}, time::{Duration, Instant}};
use tokio::{sync::Notify, time::{sleep, timeout}};

/// Longest vectors, in numbers. No common model makes longer ones.
const MOST: usize = 4096;
/// Bytes before the first vector: how many numbers each has, and how many vectors there are.
const HEAD: usize = 8;
/// Before the numbers: where the passage begins, its length, its page, and the length of the vector.
const ROW: usize = 20;
/// The name of a model is asked for again after this time.
const KEEP: Duration = Duration::from_secs(600);

#[derive(Clone)]
pub struct Model {
    server: Server,
    name: String,
    /// Some models want to know what a text is, and say which words to put before it.
    question: String,
    passage: String,
    /// Vectors can only be compared if this is the same. It is stored with every file.
    pub tag: String,
}

/// What the search and the task in the background know of each other.
#[derive(Default)]
pub struct State { wake: Notify, version: AtomicU64, model: Mutex<Option<(Model, Instant)>>, problem: Mutex<Option<(&'static str, String)>> }
impl State {
    /// There are new files, or other settings.
    pub fn changed(&self, settings: bool) {
        if settings { self.version.fetch_add(1, Relaxed); *self.model.lock().unwrap() = None }
        self.wake.notify_one();
    }
    /// Why the last attempt failed.
    pub fn problem(&self) -> Option<(&'static str, String)> { self.problem.lock().unwrap().clone() }
}

/// The chosen model, or nothing while this is off.
pub async fn model(app: &App) -> store::Result<Option<Result<Model>>> {
    if let Some((m, at)) = &*app.meaning.model.lock().unwrap() { if at.elapsed() < KEEP { return Ok(Some(Ok(m.clone()))) } }
    let version = app.meaning.version.load(Relaxed);
    let get = async |name| Ok::<_, store::Error>(app.store.setting(name).await?.unwrap_or_default());
    let Some(server) = (match get("embed_server").await?.parse() { Ok(id) => app.store.server(id).await?, Err(_) => None }) else { return Ok(None) };
    let (chosen, question, passage) = (get("embed_model").await?, get("embed_question").await?, get("embed_passage").await?);
    if server.kind == "anthropic" || crate::programs::is(&server.kind) { return Ok(Some(err("embed_none", ""))) }
    let name = match llm::choose(app, &server, llm::Use::Vectors, Some(chosen.as_str()).filter(|c| !c.is_empty())).await { Ok(Some((n, _))) => n, Ok(None) => return Ok(Some(err("pick_model", ""))), Err(e) => return Ok(Some(Err(e))) };
    let m = Model { tag: auth::token_hash(&format!("1 {} {name} {passage}", server.id)), server, name, question, passage };
    let mut known = app.meaning.model.lock().unwrap();
    if app.meaning.version.load(Relaxed) == version { *known = Some((m.clone(), Instant::now())) }
    Ok(Some(Ok(m)))
}

/// Asks for the vectors of some texts, with `before` in front of each. `each` gets their numbers one by one.
async fn embed(app: &App, m: &Model, before: &str, texts: &[&str], each: &mut (dyn FnMut(usize, &[f32]) + Send)) -> Result<()> {
    let name = llm::escape(m.name.strip_prefix("models/").filter(|_| m.server.kind == "google").unwrap_or(&m.name));
    let (path, head, open, close) = if m.server.kind == "google" {
        (format!("/models/{}:batchEmbedContents", crate::client::percent(&name)), r#"{"requests":["#.into(), format!(r#"{{"model":"models/{name}","content":{{"parts":[{{"text":""#), r#""}]}}"#)
    } else { ("/embeddings".into(), format!(r#"{{"model":"{name}","input":["#), "\"".into(), "\"") };
    let before = format!("{open}{}", llm::escape(before));
    let size = head.len() + texts.iter().map(|t| before.len() + llm::escape(t).len() + close.len() + 1).sum::<usize>() - 1 + 2;
    let mut call = llm::start(app, &m.server, "POST", false, &path, size).await?;
    call.write(head.as_bytes()).await?;
    for (i, t) in texts.iter().enumerate() { call.write(format!("{}{before}{}{close}", if i > 0 { "," } else { "" }, llm::escape(t)).as_bytes()).await? }
    call.write(b"]}").await?;
    let mut r = call.response().await?;
    r.check().await?;
    let (mut scan, mut buf, mut v, mut at, mut got, mut good) = (Scan::default(), Vec::new(), Vec::new(), None, 0, true);
    while r.read(&mut buf).await? {
        scan.feed(&buf, &mut |f| match f {
            Found::Value("/data/index", n) => at = n.as_u64(),
            Found::Value("/data/embedding" | "/embeddings/values", Value::Number(n)) => if v.len() <= MOST { v.push(n.as_f64().unwrap_or(f64::NAN) as f32) },
            Found::End("/data" | "/embeddings") => {
                let i = at.take().map_or(got, |i| i as usize);
                good &= i < texts.len() && (1..=MOST).contains(&v.len()) && v.iter().all(|n| n.is_finite());
                if good { each(i, &v) }
                got += 1;
                v.clear();
            }
            _ => {}
        });
        buf.clear();
    }
    if !good || got != texts.len() || !scan.complete() { return err("embed_answer", format!("{got} of {} vectors", texts.len())) }
    Ok(())
}

/// A vector with one byte for each number, which is enough to compare them, and its length.
fn small(v: &[f32]) -> (Vec<i8>, f32) {
    let most = v.iter().fold(0f32, |m, n| m.max(n.abs())).max(f32::MIN_POSITIVE);
    let s: Vec<i8> = v.iter().map(|n| (n / most * 127.0).round() as i8).collect();
    let long = (s.iter().map(|n| i32::from(*n).pow(2)).sum::<i32>() as f32).sqrt();
    (s, long)
}

/// How many numbers a vector of this model has.
pub async fn test(app: &App, m: &Model) -> Result<usize> {
    let mut n = 0;
    timed(60, embed(app, m, &m.question, &["test"], &mut |_, v| n = v.len())).await?;
    Ok(n)
}

async fn timed<T>(secs: u64, f: impl Future<Output = Result<T>>) -> Result<T> { timeout(Duration::from_secs(secs), Box::pin(f)).await.unwrap_or_else(|_| err("server_timeout", "")) }

/// A question that can be compared with the files.
pub struct Question { pub tag: String, v: Vec<i8>, long: f32 }

/// `None` if this is off or doesn't work right now: a search for the words is still useful then.
pub async fn question(app: &App, text: &str) -> store::Result<Option<Question>> {
    let m = match model(app).await? { Some(Ok(m)) => m, _ => return Ok(None) };
    // A question can be long, but its beginning says what it is about.
    let text = &text[..(0..=text.len().min(1000)).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0)];
    let mut q = None;
    let done = timed(10, embed(app, &m, &m.question, &[text], &mut |_, v| q = Some(small(v)))).await;
    if done.is_err() { *app.meaning.model.lock().unwrap() = None }
    Ok(q.filter(|_| done.is_ok()).map(|(v, long)| Question { tag: m.tag, v, long }))
}

/// Compares the question with every passage of a file.
pub async fn closest(st: &Storage, f: &Arc<File>, place: usize, q: &Question, until: Instant, best: &mut Best) -> io::Result<bool> {
    let d = st.open(&vectors(&f.id))?;
    let mut head = [0; HEAD];
    d.read_exact_at(&mut head, 0)?;
    let (dims, count) = (u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize, u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize);
    if dims != q.v.len() { return Ok(true) }
    let size = ROW + dims;
    let mut b = vec![0; (8192 / size).max(1) * size];
    let mut at = 0;
    while at < count {
        let n = (count - at).min(b.len() / size);
        d.read_exact_at(&mut b[..n * size], (HEAD + at * size) as u64)?;
        for r in b[..n * size].chunks_exact(size) {
            let (h, v) = r.split_at(ROW);
            let int = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
            let same: i32 = v.iter().zip(&q.v).map(|(a, b)| i32::from(*a as i8) * i32::from(*b)).sum();
            let score = same as f32 / (f32::from_bits(int(16)) * q.long).max(1.0);
            best.add(f, place, (u64::from(int(0)) | u64::from(int(4)) << 32, int(8) as usize, int(12)), 0, score);
        }
        at += n;
        if Instant::now() > until { return Ok(false) }
        tokio::task::yield_now().await;
    }
    Ok(true)
}

/// The name of the file with the vectors.
pub fn vectors(id: &str) -> String { format!("{id}.vec") }

/// Makes vectors whenever there are new files or another model. While there is nothing to do, it sleeps.
pub async fn run(app: &'static App) {
    let mut pause = 60;
    loop {
        let done = Box::pin(all(app)).await;
        let failed = done.is_err();
        *app.meaning.problem.lock().unwrap() = done.err().map(|e| (e.code, e.detail));
        tokio::select! { _ = app.meaning.wake.notified() => pause = 60, _ = sleep(Duration::from_secs(pause)), if failed => pause = (pause * 2).min(3600) }
    }
}

fn broken(e: impl std::fmt::Display) -> Error { Error { code: "internal", detail: e.to_string() } }

async fn all(app: &'static App) -> Result<()> {
    let version = app.meaning.version.load(Relaxed);
    let Some(st) = files::storage(app).await.map_err(broken)? else { return Ok(()) };
    let m = {
        let _slot = app.chats.acquire().await.map_err(broken)?;
        let Some(m) = model(app).await.map_err(broken)? else { return Ok(()) };
        m?
    };
    let (mut after, mut bad, mut last) = (String::new(), 0, Ok(()));
    while let Some(f) = app.store.next_unindexed(&m.tag, &after).await.map_err(broken)? {
        match index(app, &st, &m, &f, version).await {
            Ok(false) => return Ok(()),
            Ok(true) => bad = 0,
            // One file can be strange. If it goes on like this, the server is the problem.
            Err(e) => { bad += 1; last = Err(Error { code: e.code, detail: format!("{}: {}", f.name, e.detail) }); if bad == 3 || e.code != "server_status" { return last } }
        }
        after = f.id;
    }
    last
}

/// Makes the vectors of one file. `false` if the settings changed meanwhile.
async fn index(app: &'static App, st: &Storage, m: &Model, f: &File, version: u64) -> Result<bool> {
    let name = vectors(&f.id);
    let mut walk = Walk::new(st.open(&f.id).map_err(broken)?, f.words());
    app.store.set_indexed(&f.id, "").await.map_err(broken)?;
    let out = Arc::new(st.create(&name).map_err(broken)?);
    let (mut count, mut dims, mut wrong, mut waiting) = (0, 0, None, 0);
    let before = format!("{}{}\n", m.passage, f.name);
    loop {
        // It stands in line for every few passages, so that chats hardly have to wait for it.
        let _slot = app.chats.acquire().await.map_err(broken)?;
        let _room = app.room.acquire_many(32).await.map_err(broken)?;
        if app.meaning.version.load(Relaxed) != version { return Ok(false) }
        let list = walk.next().map_err(broken)?;
        if list.is_empty() { break }
        let list: Vec<_> = list.into_iter().filter(|p| !walk.text(p).trim().is_empty()).collect();
        if list.is_empty() { continue }
        let mut each = |i: usize, v: &[f32]| {
            if dims == 0 { dims = v.len() }
            if dims != v.len() { return wrong = Some(broken("vectors of different sizes")) }
            let ((v, long), p) = (small(v), &list[i]);
            let mut row = Vec::with_capacity(ROW + dims);
            row.extend_from_slice(&p.from.to_le_bytes());
            for n in [p.len as u32, p.page, long.to_bits()] { row.extend_from_slice(&n.to_le_bytes()) }
            row.extend(v.iter().map(|n| *n as u8));
            if let Err(e) = out.write_all_at(&row, (HEAD + (count + i) * row.len()) as u64) { wrong = Some(broken(e)) }
        };
        let texts: Vec<&str> = list.iter().map(|p| walk.text(p)).collect();
        match timed(120, embed(app, m, &before, &texts, &mut each)).await {
            // Maybe one of them is too long for the model. Then its beginning has to do.
            Err(e) if e.code == "server_status" => for (i, t) in texts.iter().enumerate() {
                let mut part = t.len();
                loop {
                    let text = &t[..(0..=part).rev().find(|i| t.is_char_boundary(*i)).unwrap_or(0)];
                    match timed(120, embed(app, m, &before, &[text], &mut |_, v| each(i, v))).await {
                        Err(e) if e.code == "server_status" && part > t.len() / 4 => part /= 2,
                        done => { done?; break }
                    }
                }
            },
            done => done?,
        }
        if let Some(e) = wrong { return Err(e) }
        count += list.len();
        waiting += list.len() * dims;
        if waiting >= files::DISK { waiting = 0; files::settle(&out).await }
    }
    let head: Vec<u8> = [dims as u32, count as u32].iter().flat_map(|n| n.to_le_bytes()).collect();
    out.write_all_at(&head, 0).map_err(broken)?;
    files::settle(&out).await;
    // The file may be gone by now.
    if !app.store.set_indexed(&f.id, &m.tag).await.map_err(broken)? { st.delete(&name).map_err(broken)? }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small_vectors_still_show_what_is_similar() {
        let cos = |a: &[f32], b: &[f32]| { let ((a, x), (b, y)) = (small(a), small(b)); a.iter().zip(&b).map(|(a, b)| i32::from(*a) * i32::from(*b)).sum::<i32>() as f32 / (x * y) };
        assert!((cos(&[0.1, 0.2, -0.3], &[1.0, 2.0, -3.0]) - 1.0).abs() < 0.001);
        assert!((cos(&[1.0, 0.0], &[0.0, 0.01])).abs() < 0.001);
        assert!((cos(&[1.0, 1.0], &[1.0, 0.0]) - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01);
        assert_eq!(small(&[0.0, 0.0]).0, [0, 0]);
    }
}
