//! How models read the files of projects and knowledge bases: one after the other, or by searching all of them
//! for words and, if there is an embedding model, for passages with a similar meaning.

use super::{meaning, own::Own};
use crate::{files::{self, Storage}, store::{Chat, Error as Broken, File, Place, User}, App};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{fs, io, sync::Arc, time::{Duration, Instant}};

/// About how many bytes of a file are one passage.
const PASSAGE: usize = 1200;
/// Most passages in one answer, and how many are kept until all files were searched.
const BEST: usize = 8;
const KEPT: usize = 40;
/// A search for words stops after this time.
const LONGEST: Duration = Duration::from_secs(10);
/// Most bytes of one answer.
const MOST: usize = 16 * 1024;

#[derive(Deserialize)]
struct Args { file: Option<String>, #[serde(default)] from: u64, query: Option<String> }

/// The text for the model, and what it can cite. An error is for the model too.
pub type Answer = Result<(String, Vec<Value>), &'static str>;

/// Runs one of the two tools on the files of the project and of all knowledge bases that are on in this
/// chat. `space` is how many bytes the answer may have.
pub async fn run(app: &App, user: &User, chat: &Chat, what: Own, args: &str, space: usize) -> Result<Answer, Broken> {
    let Ok(a) = serde_json::from_str::<Args>(args) else { return Ok(Err("The arguments have a wrong type.")) };
    let Some(st) = files::storage(app).await? else { return Ok(Err("The files can't be read right now.")) };
    let mut places: Vec<(Place, String)> = chat.home.as_ref().map(|h| (h.place(), String::new())).into_iter().collect();
    places.extend(super::bases(app, user, chat).await?.into_iter().map(|b| (Place::Base(b.id), format!("{}/", b.name))));
    // Room for the line above the text and the one below.
    let space = space.min(MOST).saturating_sub(700);
    if what == Own::SearchFiles { return search(app, chat.id, &st, &places, a.query.as_deref().unwrap_or(""), space).await }

    let (name, mut found) = (a.file.as_deref().unwrap_or("").trim(), None);
    for (p, base) in &places {
        // Searches show files of knowledge bases as "Base/file".
        found = app.store.named_file(*p, name.strip_prefix(base.as_str()).unwrap_or(name)).await?.map(|f| (base, f));
        if found.is_some() { break }
    }
    let Some((base, f)) = found else { return Ok(Err("There is no file with this name. Use the exact name from the list or from a search.")) };
    let words = f.words();
    if a.from >= words.1 { return Ok(Err("The file ends before that.")) }
    let mut b = vec![0; space];
    let Ok((from, got)) = st.open(&f.id).and_then(|d| files::read(&d, words, a.from, &mut b)) else { return Ok(Err("This file can't be read right now.")) };
    let (n, to, text) = (app.store.number_sources(chat.id, 1).await?, from + got as u64, std::str::from_utf8(&b[..got]).unwrap_or(""));
    let more = if to < words.1 { format!("\n[There is more. To go on, read from {to}.]") } else { String::new() };
    Ok(Ok((format!("[{n}] {base}{}, bytes {from} to {to} of {}\n{text}{more}", f.name, words.1), vec![source(n, &f, text)])))
}

/// The link leads to the file. Its beginning shows people what was read.
fn source(n: i64, f: &File, text: &str) -> Value { json!({ "n": n, "title": f.name, "url": format!("/api/files/{}", f.id), "text": text.trim().chars().take(240).collect::<String>() }) }

/// A part of a file that is found as a whole.
pub struct Passage { pub from: u64, pub len: usize, pub page: u32, at: usize }

/// Goes through the passages of a file, a few at a time.
pub struct Walk { file: fs::File, words: (u64, u64), at: u64, page: u32, b: Vec<u8>, last: bool }
impl Walk {
    pub fn new(file: fs::File, words: (u64, u64)) -> Walk { Walk { file, words, at: 0, page: 0, b: vec![0; 8 * 1024], last: false } }

    /// Nothing means that this was all.
    pub fn next(&mut self) -> io::Result<Vec<Passage>> {
        let mut all = Vec::new();
        if self.last { return Ok(all) }
        let (from, n) = files::read(&self.file, self.words, self.at, &mut self.b)?;
        self.last = n == 0 || from + n as u64 >= self.words.1;
        let (text, mut done) = (std::str::from_utf8(&self.b[..n]).unwrap_or(""), 0);
        // The end is looked at again, together with what comes after it.
        while done < text.len() && (self.last || text.len() - done > PASSAGE) {
            let len = cut(&text[done..]);
            if let Some(n) = page_in(&text[done..]) { self.page = n }
            all.push(Passage { from: from + done as u64, len, page: self.page, at: done });
            done += len;
        }
        self.at = from + done as u64;
        Ok(all)
    }

    /// The words of a passage that `next` returned last.
    pub fn text(&self, p: &Passage) -> &str { std::str::from_utf8(&self.b[p.at..p.at + p.len]).unwrap_or("") }
}

struct Hit { file: Arc<File>, place: usize, from: u64, len: usize, page: u32, words: u16, score: f32 }

/// The passages with the highest scores so far.
#[derive(Default)]
pub struct Best(Vec<Hit>);
impl Best {
    /// `at` is where the passage begins, its length and its page.
    pub fn add(&mut self, file: &Arc<File>, place: usize, at: (u64, usize, u32), words: u16, score: f32) {
        let all = &mut self.0;
        let hit = || Hit { file: file.clone(), place, from: at.0, len: at.1, page: at.2, words, score };
        if all.len() < KEPT { return all.push(hit()) }
        if let Some(worst) = all.iter_mut().min_by(|a, b| a.score.total_cmp(&b.score)).filter(|w| w.score < score) { *worst = hit() }
    }
    fn sort(&mut self) { self.0.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| (a.place, &a.file.name, a.from).cmp(&(b.place, &b.file.name, b.from)))) }
}

/// Joins two lists. What both found, or one of them found first, is the best.
fn join(lists: [Best; 2]) -> Vec<Hit> {
    let mut all: Vec<Hit> = Vec::new();
    for mut l in lists {
        l.sort();
        for (i, mut h) in l.0.into_iter().enumerate() {
            h.score = 1.0 / (60 + i) as f32;
            match all.iter_mut().find(|a| a.file.id == h.file.id && a.from == h.from) { Some(a) => a.score += h.score, None => all.push(h) }
        }
    }
    let mut all = Best(all);
    all.sort();
    all.0.truncate(BEST);
    all.0
}

/// Goes through the files of all places.
#[derive(Default)]
struct Files { place: usize, skip: i64, page: std::vec::IntoIter<File> }
impl Files {
    async fn next(&mut self, app: &App, places: &[(Place, String)]) -> Result<Option<(usize, Arc<File>)>, Broken> {
        while let Some((p, _)) = places.get(self.place) {
            if let Some(f) = self.page.next() { self.skip += 1; return Ok(Some((self.place, Arc::new(f)))) }
            self.page = app.store.files(*p, self.skip, 25).await?.into_iter();
            if self.page.len() == 0 { self.place += 1; self.skip = 0 }
        }
        Ok(None)
    }
}

async fn search(app: &App, chat: i64, st: &Storage, places: &[(Place, String)], query: &str, space: usize) -> Result<Answer, Broken> {
    let words = words(query);
    if words.is_empty() { return Ok(Err("The query has no words.")) }
    let (mut near, mut part) = (Best::default(), false);
    if let Some(q) = Box::pin(meaning::question(app, query)).await? {
        let (mut all, until, mut missing) = (Files::default(), Instant::now() + LONGEST / 2, false);
        while let Some((place, f)) = all.next(app, places).await? {
            // New files can only be found by their words for a moment.
            if f.indexed != q.tag { missing = true; continue }
            match meaning::closest(st, &f, place, &q, until, &mut near).await {
                Ok(true) => {}
                Ok(false) => { part = true; break }
                Err(_) => { app.store.set_indexed(&f.id, "").await?; missing = true }
            }
        }
        if missing && app.meaning.problem().is_none() { app.meaning.changed(false) }
    }
    let (mut seen, mut hits, mut all, until) = (Seen::new(words.len()), Best::default(), Files::default(), Instant::now() + LONGEST);
    'files: while let Some((place, f)) = all.next(app, places).await? {
        let Ok(d) = st.open(&f.id) else { part = true; continue };
        let mut walk = Walk::new(d, f.words());
        loop {
            let Ok(list) = walk.next() else { part = true; break };
            if list.is_empty() { break }
            for p in list {
                let found = matches(&words, walk.text(&p));
                seen.add(found);
                if found > 0 { hits.add(&f, place, (p.from, p.len, p.page), found, seen.score(found)) }
            }
            if Instant::now() > until { part = true; break 'files }
            tokio::task::yield_now().await;
        }
    }
    // Only now it is known how rare each word is.
    for h in &mut hits.0 { h.score = seen.score(h.words) }
    let hits = join([hits, near]);
    if hits.is_empty() { return Ok(Ok((format!("Nothing was found.{}", if part { " Not all files could be searched." } else { " Try other words, or read a file." }), Vec::new()))) }
    let first = app.store.number_sources(chat, hits.len() as i64).await?;
    let (mut out, mut sources) = (String::new(), Vec::new());
    for (n, h) in (first..).zip(hits) {
        let (f, mut b) = (&h.file, vec![0; h.len]);
        let Ok((_, got)) = st.open(&f.id).and_then(|d| files::read(&d, f.words(), h.from, &mut b)) else { continue };
        let text = std::str::from_utf8(&b[..got]).unwrap_or("").trim();
        let line = format!("[{n}] {}{}{}, from byte {}\n{text}\n\n", places[h.place].1, f.name, if h.page > 0 { format!(", page {}", h.page) } else { String::new() }, h.from);
        if !out.is_empty() && out.len() + line.len() > space { break }
        out += &line;
        sources.push(source(n, f, text));
    }
    if part { out += "Not all files could be searched." }
    Ok(Ok((out, sources)))
}

/// How often each word was found, to know which ones are rare and so say more.
struct Seen { all: u32, with: Vec<u32> }
impl Seen {
    fn new(words: usize) -> Self { Seen { all: 0, with: vec![0; words] } }
    fn add(&mut self, found: u16) { self.all += 1; for (i, n) in self.with.iter_mut().enumerate() { *n += u32::from(found >> i & 1) } }
    fn score(&self, found: u16) -> f32 { self.with.iter().enumerate().filter(|(i, _)| found >> i & 1 == 1).map(|(_, n)| (1.0 + self.all as f32 / *n.max(&1) as f32).ln()).sum() }
}

/// The different words of a query, at most 16.
fn words(query: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for w in query.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase) { if all.len() < 16 && !all.contains(&w) { all.push(w) } }
    all
}

/// Which words are in a text, one bit each. English words have to begin there; other languages put
/// small words in front of them, like Hebrew.
fn matches(words: &[String], text: &str) -> u16 {
    let text = text.to_lowercase();
    words.iter().enumerate().filter(|(_, w)| text.match_indices(w.as_str()).any(|(i, _)| !w.is_ascii() || !text[..i].ends_with(|c: char| c.is_alphanumeric()))).map(|(i, _)| 1 << i).sum()
}

/// The page that begins with a passage. The browser marks them when it reads a PDF.
fn page_in(text: &str) -> Option<u32> { text.strip_prefix("[Page ")?.split(']').next()?.parse().ok() }

/// Where to end a passage: before a new page, else after a line or a word if possible, and never inside of a letter.
fn cut(s: &str) -> usize {
    if let Some(i) = s.find("\n[Page ").filter(|i| *i < PASSAGE) { return i + 1 }
    if s.len() <= PASSAGE { return s.len() }
    let end = (0..=PASSAGE).rev().find(|i| s.is_char_boundary(*i)).unwrap_or(0);
    let after = |p: fn(char) -> bool| s[..end].char_indices().rfind(|(i, c)| *i > PASSAGE / 2 && p(*c)).map(|(i, c)| i + c.len_utf8());
    after(|c| c == '\n').or_else(|| after(char::is_whitespace)).unwrap_or(end)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn words_are_found_where_they_begin() {
        let w = words("Cat, cat שלום? 42");
        assert_eq!(w, ["cat", "שלום", "42"]);
        for (text, found) in [("A CAT.", 1), ("cats", 1), ("concat", 0), ("bobcat cat", 1), ("בשלום", 2), ("in 42 cats", 5), ("142", 0), ("", 0)] { assert_eq!(matches(&w, text), found, "{text}") }
    }
    #[test]
    fn rare_words_count_more() {
        let mut s = Seen::new(2);
        for i in 0..100 { s.add(if i == 0 { 3 } else { 1 }) }
        assert!(s.score(2) > s.score(1) && s.score(3) > s.score(2));
    }
    #[test]
    fn what_both_searches_find_comes_first() {
        let f = |id: &str| Arc::new(File { id: id.into(), name: id.into(), ..File::default() });
        let (a, b) = (f("a"), f("b"));
        let (mut by_word, mut near) = (Best::default(), Best::default());
        for (i, s) in [(1, 9.0), (2, 8.0), (3, 7.0)] { by_word.add(&a, 0, (i, 1, 0), 1, s) }
        for (f, i, s) in [(&b, 1, 0.9), (&a, 3, 0.8)] { near.add(f, 0, (i, 1, 0), 0, s) }
        let got: Vec<_> = join([by_word, near]).iter().map(|h| (h.file.id.clone(), h.from)).collect();
        assert_eq!(got, [("a".into(), 3), ("a".into(), 1), ("b".into(), 1), ("a".into(), 2)]);
        let mut many = Best::default();
        for i in 0..1000 { many.add(&a, 0, (i, 1, 0), 0, (i * 7 % 1000) as f32) }
        assert!(many.0.len() == KEPT && many.0.iter().all(|h| h.score >= (1000 - KEPT) as f32));
    }
    #[test]
    fn a_walk_sees_every_byte_once() {
        let path = std::env::temp_dir().join(crate::auth::new_token());
        let text: String = (1..40).map(|p| format!("[Page {p}]\n{}\n\n", "שלום world 123\n".repeat(p * 5))).collect();
        fs::write(&path, &text).unwrap();
        let (mut w, mut all, mut pages) = (Walk::new(fs::File::open(&path).unwrap(), (0, text.len() as u64)), String::new(), Vec::new());
        loop {
            let list = w.next().unwrap();
            if list.is_empty() { break }
            for p in list { assert!(p.from == all.len() as u64 && p.len <= PASSAGE + 1); all += w.text(&p); pages.push(p.page) }
        }
        pages.dedup();
        assert!(all == text && pages == (1..40).collect::<Vec<_>>());
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn passages_end_after_a_line() {
        let (a, b) = ("x".repeat(700), "y ".repeat(600));
        assert_eq!(cut(&format!("{a}\n{b}")), 701);
        assert_eq!(cut(&b), PASSAGE);
        let long = "א".repeat(2000);
        assert_eq!(cut(&long), PASSAGE);
        assert_eq!(cut("short"), 5);
        assert_eq!(cut("[Page 3]\nx\n\n[Page 4]\ny"), 12);
        assert_eq!(page_in("[Page 4]\ny"), Some(4));
        assert_eq!(page_in("[Page one]"), None);
    }
}
