//! Pictures and videos, made by a stable-diffusion.cpp server.

use crate::{client::{err, Call, Response, Result, Url}, files::base64_len, llm::escape, scan::{Found, Scan}, store::{self, Error as Broken}, App};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::time::{timeout, Instant};
use super::own::Own;

pub const IMAGES: &str = "images";
/// Pictures that one edit may use.
const MOST: usize = 4;
/// Longest video, in seconds.
const LONGEST: f64 = 20.0;

/// The server an admin has set up.
#[derive(Clone)]
pub struct Studio { url: String, key: String }

pub async fn studio(app: &App) -> std::result::Result<Option<Studio>, Broken> {
    let url = app.store.setting("image_url").await?.unwrap_or_default();
    if url.is_empty() { return Ok(None) }
    Ok(Some(Studio { url, key: app.store.setting("image_key").await?.unwrap_or_default() }))
}

/// What the server can do with the model that it runs now.
#[derive(Default, Debug)]
pub struct Can { pub image: Option<Mode>, pub video: Option<Mode>, sides: (u32, u32) }

#[derive(Default, Debug)]
pub struct Mode {
    /// The size the model is made for, or 0.
    width: u32,
    height: u32,
    fps: u32,
    formats: Vec<String>,
    /// Can change a picture, or begin a video with it.
    starts: bool,
    /// Can look at several pictures while it makes a new one.
    refs: bool,
}

impl Can {
    pub fn edits(&self) -> bool { self.image.as_ref().is_some_and(|m| m.starts || m.refs) }

    /// The tools it is good for.
    fn tools(&self) -> Vec<Own> {
        [(Own::MakeImage, self.image.is_some()), (Own::EditImage, self.edits()), (Own::MakeVideo, self.video.is_some())].into_iter().filter(|t| t.1).map(|t| t.0).collect()
    }

    fn see(&mut self, f: Found) {
        let Found::Value(path, v) = f else { return };
        let number = v.as_i64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
        match path {
            "/supported_modes" => match v.as_str() { Some("img_gen") => { self.image.get_or_insert_default(); } Some("vid_gen") => { self.video.get_or_insert_default(); } _ => {} },
            "/limits/min_width" => self.sides.0 = number,
            "/limits/max_width" => self.sides.1 = number,
            _ => {
                let mut p = path[1.min(path.len())..].split('/');
                let (what, mode, key) = (p.next().unwrap_or(""), p.next().unwrap_or(""), p.next().unwrap_or(""));
                // These come before the list of modes, so `read` drops what isn't in that list.
                let m = match mode { "img_gen" => self.image.get_or_insert_default(), "vid_gen" => self.video.get_or_insert_default(), _ => return };
                match (what, key) {
                    ("defaults_by_mode", "width") => m.width = number,
                    ("defaults_by_mode", "height") => m.height = number,
                    ("defaults_by_mode", "fps") => m.fps = number,
                    ("features_by_mode", "init_image") => m.starts = v == true,
                    ("features_by_mode", "ref_images") => m.refs = v == true,
                    ("output_formats_by_mode", "") => if let Some(f) = v.as_str() { m.formats.push(f.into()) },
                    _ => {}
                }
            }
        }
    }
}

impl Studio {
    async fn call(&self, app: &App, method: &str, path: &str, len: usize) -> Result<Call> {
        let Some(mut u) = Url::parse(&self.url).filter(|u| !u.path.contains('?')) else { return err("server_address", "the address is not valid") };
        u.path = format!("{}/sdcpp/v1/{path}", u.path.trim_end_matches('/'));
        Call::open(app, &u, method, &if self.key.is_empty() { String::new() } else { format!("authorization: Bearer {}\r\n", self.key) }, len).await
    }

    async fn answer(&self, call: Call) -> Result<Response> {
        match timeout(Duration::from_secs(60), call.response()).await { Ok(r) => r, Err(_) => err("server_timeout", "the image server did not answer in time") }
    }

    /// Asks the server what it can do, and remembers it.
    pub async fn look(&self, app: &App) -> Result<Can> {
        let mut r = self.answer(self.call(app, "GET", "capabilities", 0).await?).await?;
        r.check().await?;
        let (mut scan, mut b, mut can, mut modes) = (Scan::default(), Vec::new(), Can::default(), (false, false));
        while r.read(&mut b).await? {
            scan.feed(&b, &mut |f| {
                if let Found::Value("/supported_modes", v) = &f { modes = (modes.0 || v == "img_gen", modes.1 || v == "vid_gen") }
                can.see(f);
            });
            b.clear();
        }
        if !scan.complete() { return err("server_protocol", "the answer is not JSON") }
        if !modes.0 { can.image = None }
        if !modes.1 { can.video = None }
        let known = can.tools().iter().map(|o| o.name()).collect::<Vec<_>>().join(" ");
        let store = async { if app.store.setting("image_can").await?.as_deref() != Some(&known) { app.store.set_setting("image_can", &known).await? } Ok::<_, Broken>(()) };
        if let Err(e) = store.await { eprintln!("error: {e}") }
        *app.looked.lock().unwrap() = Some(Instant::now());
        Ok(can)
    }

    /// Starts to send a job. The caller writes the body.
    pub async fn submit(&self, app: &App, job: &Job) -> Result<Call> { self.call(app, "POST", job.kind, job.head.len() + job.tail.len() + job.pictures.iter().enumerate().map(|(i, p)| usize::from(i > 0) * BETWEEN.len() + base64_len(p.size) as usize).sum::<usize>()).await }

    /// The number of the job, or `None` if the server has too many already.
    pub async fn accepted(&self, call: Call) -> Result<Option<String>> {
        let mut r = self.answer(call).await?;
        if r.status == 429 { return Ok(None) }
        r.check().await?;
        let (mut scan, mut b, mut id) = (Scan::default(), Vec::new(), None);
        while r.read(&mut b).await? { scan.feed(&b, &mut |f| if let Found::Value("/id", Value::String(s)) = f { id = Some(s) }); b.clear() }
        // It becomes a part of the next addresses.
        match id.filter(|i| !i.is_empty() && i.len() <= 100 && i.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))) { Some(i) => Ok(Some(i)), None => err("server_protocol", "the server did not say which job it started") }
    }

    pub async fn job(&self, app: &App, id: &str) -> Result<Answer> {
        let mut r = self.answer(self.call(app, "GET", &format!("jobs/{id}"), 0).await?).await?;
        r.check().await?;
        Ok(Answer { r, scan: Scan::whole(""), b: Vec::new(), state: State::default() })
    }

    pub async fn cancel(&self, app: &App, id: &str) {
        let _ = timeout(Duration::from_secs(5), async { self.call(app, "POST", &format!("jobs/{id}/cancel"), 0).await?.response().await }).await;
    }
}

/// The tools of the image server, or none if there isn't one. It is asked again from time to time, because
/// somebody may have started it with another model. One that is down keeps its tools, so the model hears about the problem.
pub async fn offer(app: &App) -> std::result::Result<Vec<Own>, Broken> {
    let Some(s) = studio(app).await? else { return Ok(Vec::new()) };
    let known = app.store.setting("image_can").await?.unwrap_or_default();
    let last = *app.looked.lock().unwrap();
    if last.is_none_or(|t| t.elapsed().as_secs() >= if known.is_empty() { 30 } else { 600 }) {
        *app.looked.lock().unwrap() = Some(Instant::now());
        if let Ok(Ok(can)) = timeout(Duration::from_secs(4), s.look(app)).await { return Ok(can.tools()) }
    }
    Ok(Own::PICTURES.into_iter().filter(|o| known.split(' ').any(|k| k == o.name())).collect())
}

/// The number that stands for a picture when the app and a model talk about it. Its real id has too many digits for small models.
pub fn number(id: u64) -> u64 { id % 100_000 }

/// An id for something new, whose number none of the others has.
pub fn new_id(others: &[u64]) -> u64 {
    loop {
        let r = u64::from_le_bytes(crate::auth::random()) >> 16;
        let id = (r >> 17) * 100_000 + 10_000 + r % 90_000;
        if !others.iter().any(|o| number(*o) == number(id)) { return id }
    }
}

/// A picture of the chat that a new one is made from.
pub struct Picture { pub id: u64, pub size: u64, pub sides: Option<(u32, u32)> }

impl Picture {
    pub fn new(v: &Value) -> Option<Picture> {
        let side = |k: &str| v[k].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
        Some(Picture { id: v["id"].as_u64()?, size: v["size"].as_u64().filter(|_| v["mime"].as_str().is_some_and(|m| m.starts_with("image/")))?, sides: side("width").zip(side("height")) })
    }
}

/// What a model writes when it calls one of the tools.
#[derive(Deserialize)]
pub struct Args { #[serde(default)] title: String, #[serde(default)] prompt: String, shape: Option<String>, seconds: Option<f64>, #[serde(default)] images: Value, #[serde(default)] image: Value }

impl Args {
    /// Small models mix up numbers, texts and lists.
    pub fn numbers(&self) -> Vec<u64> {
        fn read(v: &Value, all: &mut Vec<u64>) {
            match v {
                Value::Array(l) => l.iter().for_each(|v| read(v, all)),
                Value::String(s) => all.extend(s.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse::<u64>().ok())),
                v => all.extend(v.as_u64()),
            }
        }
        let mut all = Vec::new();
        read(&self.images, &mut all);
        read(&self.image, &mut all);
        let mut seen = Vec::new();
        all.retain(|n| !seen.contains(n) && { seen.push(*n); true });
        all
    }
    pub fn title(&self) -> &str { Some(self.title.trim()).filter(|t| !t.is_empty()).unwrap_or(self.prompt.trim()) }
}

/// Everything for one request: its JSON, with the pictures in the middle.
pub struct Job { pub kind: &'static str, pub head: String, pub tail: &'static str, pub pictures: Vec<Picture>, pub sides: Option<(u32, u32)>, pub format: String }
/// What goes between two pictures.
pub const BETWEEN: &str = "\",\"";

impl Job {
    /// An error is for the model, which can then do better.
    pub fn new(what: Own, a: &Args, mut pictures: Vec<Picture>, can: &Can) -> std::result::Result<Job, String> {
        let video = what == Own::MakeVideo;
        let Some(m) = (if video { &can.video } else { &can.image }) else { return Err(format!("The image server can't make {} at the moment.", if video { "videos" } else { "pictures" })) };
        if a.prompt.trim().is_empty() { return Err("The prompt is missing.".into()) }
        if what == Own::EditImage && pictures.is_empty() { return Err("The number of the picture is missing.".into()) }
        if !pictures.is_empty() && !(m.starts || (m.refs && !video)) { return Err("The image server can't start from a picture with the model that it runs now.".into()) }
        let most = if video || !m.refs { 1 } else { MOST };
        if pictures.len() > most { return Err(format!("It can use only {most} at once.")) }
        let shape = match a.shape.as_deref() {
            None | Some("") => None,
            Some(s) => match s.split_once(':').and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?))).filter(|(w, h): &(u32, u32)| *w > 0 && *h > 0 && w.max(h) <= &(4 * w.min(h))) { Some(s) => Some(s), None => return Err("The shape has to look like 16:9.".into()) },
        };
        // What is made from a picture keeps its shape.
        let sides = match shape.or(pictures.first().and_then(|p| p.sides)) { Some(s) => Some(m.sides(s, can.sides)), None if m.width > 0 && m.height > 0 => Some((m.width, m.height)), None => None };
        let order: &[&str] = if video { &["mp4", "webm", "webp", "avi"] } else { &["png", "jpeg", "webp"] };
        let format = order.iter().find(|f| m.formats.iter().any(|x| x == *f)).map_or(order[if video { 1 } else { 0 }], |f| f);
        // The prompt isn't hidden in the file, because people pass files on.
        let mut head = format!("{{\"prompt\":\"{}\",\"output_format\":\"{format}\",\"embed_image_metadata\":false", escape(a.prompt.trim()));
        if let Some((w, h)) = sides { head += &format!(",\"width\":{w},\"height\":{h}") }
        if let Some(s) = a.seconds.filter(|s| video && s.is_finite() && *s > 0.0) {
            let fps = if m.fps > 0 { m.fps } else { 16 };
            head += &format!(",\"fps\":{fps},\"video_frames\":{}", (s.min(LONGEST) * f64::from(fps)).round() as u32 + 1);
        }
        let tail = match (pictures.is_empty(), m.refs && !video) {
            (true, _) => "}",
            (_, true) => { head += ",\"ref_images\":[\""; "\"]}" }
            _ => { head += ",\"init_image\":\""; "\"}" }
        };
        pictures.shrink_to_fit();
        Ok(Job { kind: if video { "vid_gen" } else { "img_gen" }, head, tail, pictures, sides, format: format.into() })
    }
}

impl Mode {
    /// Sides of a shape with as many dots as the model is made for: more would need more memory than its computer may have.
    fn sides(&self, (w, h): (u32, u32), (least, most): (u32, u32)) -> (u32, u32) {
        let area = if self.width > 0 && self.height > 0 { f64::from(self.width) * f64::from(self.height) } else { 768.0 * 768.0 };
        let ratio = (f64::from(w) / f64::from(h)).clamp(0.25, 4.0);
        let side = |x: f64| ((x / 64.0).round() as u32 * 64).clamp(least.max(64), if most >= 64 { most } else { 4096 });
        (side((area * ratio).sqrt()), side((area / ratio).sqrt()))
    }
}

/// How far a job is.
#[derive(Default, Debug, PartialEq, Clone)]
pub struct State {
    pub status: String,
    /// Jobs that come first.
    ahead: i64,
    stage: String,
    done: i64,
    of: i64,
    mime: String,
    problem: String,
    /// The first picture is complete.
    whole: bool,
}

impl State {
    /// Keeps what is about the job, and returns a piece of the picture or video.
    fn see(&mut self, f: Found) -> Option<String> {
        match f {
            Found::Piece("/result/images/b64_json" | "/result/b64_json", s) if !self.whole => return Some(s),
            Found::Value(path, v) => match (path, &v) {
                ("/result/images/b64_json" | "/result/b64_json", Value::String(s)) if !self.whole => { self.whole = true; return Some(s.clone()) }
                ("/status", Value::String(s)) => self.status.clone_from(s),
                ("/queue_position", _) => self.ahead = v.as_i64().unwrap_or(0),
                ("/progress/stage", Value::String(s)) => self.stage.clone_from(s),
                ("/progress/completed", _) => self.done = v.as_i64().unwrap_or(0),
                ("/progress/total", _) => self.of = v.as_i64().unwrap_or(0),
                ("/result/mime_type" | "/result/output_format", Value::String(s)) => if let Some(m) = mime(s) { self.mime = m.into() },
                ("/error/message", Value::String(s)) => self.problem = s.chars().take(300).collect(),
                _ => {}
            },
            _ => {}
        }
        None
    }
    /// For the browser: people in front, or the part that is done.
    pub fn progress(&self) -> Value {
        if self.status == "queued" { return json!({ "ahead": self.ahead.max(1) }) }
        // The other stages are short, or don't say how long they take.
        if self.stage == "sampling" && self.of > 0 { json!({ "part": (self.done as f64 / self.of as f64).clamp(0.0, 1.0) }) } else { json!({}) }
    }
    pub fn mime(&self, format: &str) -> &'static str { mime(&self.mime).or(mime(format)).unwrap_or("application/octet-stream") }
    /// Why there is no picture.
    pub fn problem(&self) -> &str { if self.problem.is_empty() { "the job was cancelled" } else { &self.problem } }
}

/// Only these get to the browser: something else could be a page with a program in it.
fn mime(s: &str) -> Option<&'static str> {
    Some(match s.rsplit('/').next().unwrap_or("") { "png" => "image/png", "jpeg" | "jpg" => "image/jpeg", "webp" => "image/webp", "webm" => "video/webm", "mp4" => "video/mp4", "avi" | "x-msvideo" => "video/x-msvideo", _ => return None })
}

/// What the server says about a job. A finished one carries all of its result, so it is read in small pieces.
pub struct Answer { r: Response, scan: Scan, b: Vec<u8>, pub state: State }

impl Answer {
    /// Adds the next pieces of the result to `out`; `false` after the last one.
    pub async fn next(&mut self, out: &mut Vec<String>) -> Result<bool> {
        match timeout(Duration::from_secs(60), self.r.read(&mut self.b)).await { Ok(r) => if !r? { return if self.scan.complete() { Ok(false) } else { err("server_protocol", "the answer is not complete") } }, Err(_) => return err("server_timeout", "the image server stopped in the middle of its answer") }
        let state = &mut self.state;
        self.scan.feed(&self.b, &mut |f| out.extend(state.see(f)));
        self.b.clear();
        Ok(true)
    }
}

/// How many bytes a base64 text stands for, piece by piece.
#[derive(Default)]
pub struct Count { letters: u64, ends: u64 }
impl Count {
    pub fn add(&mut self, s: &str) { self.letters += s.len() as u64; self.ends += s.bytes().rev().take(2).filter(|b| *b == b'=').count() as u64 }
    /// `None` if it isn't complete.
    pub fn bytes(&self) -> Option<u64> { (self.letters > 0 && self.letters.is_multiple_of(4)).then(|| self.letters / 4 * 3 - self.ends.min(2)) }
}

/// Finds a picture of this chat that the browser still has.
pub async fn find(app: &App, chat: store::Log, has: &[u64], n: u64) -> store::Result<Option<Picture>> {
    for id in has.iter().rev().filter(|id| number(**id) == n) {
        let Some(meta) = app.store.picture(chat, *id).await?.and_then(|m| serde_json::from_str::<Value>(&m).ok()) else { continue };
        let found = [&meta, &meta["made"]].into_iter().filter(|m| m["id"] == *id).find_map(Picture::new);
        if found.is_some() { return Ok(found) }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ABOUT: &str = r#"{"defaults_by_mode":{"img_gen":{"width":1024,"height":1024,"sample_params":{"width":1}},"vid_gen":{"width":832,"height":480,"fps":16}},"features_by_mode":{"img_gen":{"init_image":true,"ref_images":REFS},"vid_gen":{"init_image":true,"ref_images":true}},
        "limits":{"min_width":64,"max_width":4096},"output_formats_by_mode":{"img_gen":["png","jpeg"],"vid_gen":["webm","webp","avi"]},"supported_modes":["img_gen","vid_gen"]}"#;
    fn can(refs: bool) -> Can {
        let (mut scan, mut c) = (Scan::default(), Can::default());
        for b in ABOUT.replace("REFS", if refs { "true" } else { "false" }).as_bytes().chunks(7) { scan.feed(b, &mut |f| c.see(f)) }
        assert!(scan.complete());
        c
    }
    fn args(s: &str) -> Args { serde_json::from_str(s).unwrap() }
    fn picture(id: u64, sides: Option<(u32, u32)>) -> Picture { Picture { id, size: 5, sides } }

    #[test]
    fn jobs() {
        let body = |j: &Job| { let s = format!("{}{}{}", j.head, vec!["QUFBQUE="; j.pictures.len()].join(BETWEEN), j.tail); serde_json::from_str::<Value>(&s).unwrap() };
        let j = Job::new(Own::MakeImage, &args(r#"{"prompt":" a \"fox\"\n","shape":"16:9"}"#), vec![], &can(true)).unwrap();
        assert_eq!((j.kind, body(&j)), ("img_gen", json!({ "prompt": "a \"fox\"", "output_format": "png", "embed_image_metadata": false, "width": 1344, "height": 768 })));
        let j = Job::new(Own::EditImage, &args(r#"{"prompt":"x"}"#), vec![picture(1, Some((500, 1000))), picture(2, None)], &can(true)).unwrap();
        assert_eq!((j.sides, body(&j)["ref_images"].as_array().unwrap().len()), (Some((704, 1472)), 2));
        let j = Job::new(Own::EditImage, &args(r#"{"prompt":"x"}"#), vec![picture(1, None)], &can(false)).unwrap();
        assert_eq!((&body(&j)["init_image"], j.sides), (&json!("QUFBQUE="), Some((1024, 1024))));
        let j = Job::new(Own::MakeVideo, &args(r#"{"prompt":"x","seconds":2}"#), vec![picture(1, Some((832, 480)))], &can(true)).unwrap();
        let b = body(&j);
        assert_eq!((j.kind, &b["video_frames"], &b["init_image"], &b["output_format"]), ("vid_gen", &json!(33), &json!("QUFBQUE="), &json!("webm")));
        for (what, a, pictures) in [(Own::MakeImage, r#"{"prompt":" "}"#, 0), (Own::EditImage, r#"{"prompt":"x"}"#, 0), (Own::EditImage, r#"{"prompt":"x"}"#, 5), (Own::MakeImage, r#"{"prompt":"x","shape":"wide"}"#, 0), (Own::MakeImage, r#"{"prompt":"x","shape":"1:90"}"#, 0), (Own::MakeVideo, r#"{"prompt":"x"}"#, 2)] {
            assert!(Job::new(what, &args(a), (0..pictures).map(|i| picture(i, None)).collect(), &can(true)).is_err(), "{what:?} {a} {pictures}");
        }
        assert!(Job::new(Own::MakeVideo, &args(r#"{"prompt":"x"}"#), vec![], &Can { video: None, ..can(true) }).is_err());
    }
    #[test]
    fn numbers_come_in_any_form() {
        for (a, want) in [(r#"{"images":[12345,"67890"]}"#, &[12345, 67890][..]), (r##"{"images":"#12345, #67890"}"##, &[12345, 67890]), (r#"{"image":12345}"#, &[12345]), (r#"{"images":12345,"image":"12345"}"#, &[12345]), (r#"{"image":""}"#, &[]), (r#"{"image":null}"#, &[])] { assert_eq!(args(a).numbers(), want, "{a}") }
        for _ in 0..100 { let id = new_id(&[]); assert!((10_000..100_000).contains(&number(id)) && id < 1 << 53) }
    }
    #[test]
    fn results_come_in_pieces() {
        for (len, video) in [(1, false), (2, true), (3, false), (9000, true), (9001, false)] {
            let data = crate::files::base64(&vec![7; len]);
            let s = if video { format!(r#"{{"error":null,"progress":{{"completed":4,"stage":"decoding","total":4}},"queue_position":0,"result":{{"b64_json":"{data}","fps":16,"mime_type":"video/webm"}},"status":"completed"}}"#) }
                else { format!(r#"{{"result":{{"images":[{{"b64_json":"{data}","index":0}},{{"b64_json":"AAAA","index":1}}],"output_format":"png"}},"status":"completed"}}"#) };
            let (mut scan, mut state, mut out, mut n) = (Scan::whole(""), State::default(), String::new(), Count::default());
            for b in s.as_bytes().chunks(1000) { scan.feed(b, &mut |f| if let Some(p) = state.see(f) { n.add(&p); out += &p }) }
            assert!(out == data && n.bytes() == Some(len as u64) && state.status == "completed" && state.mime("x") == if video { "video/webm" } else { "image/png" }, "{len}");
        }
        let mut scan = Scan::whole("");
        let mut state = State::default();
        scan.feed(br#"{"progress":{"completed":5,"stage":"sampling","total":20},"result":null,"status":"generating"}"#, &mut |f| assert!(state.see(f).is_none()));
        assert_eq!(state.progress(), json!({ "part": 0.25 }));
        assert_eq!(mime("text/html"), None);
    }
}
