//! Web search through Brave, or through a SearXNG server.

use crate::{client::{err, percent, Call, Result, Url}, scan::{Found, Scan}, store::Error as Broken, App};
use serde_json::Value;

#[derive(Clone)]
pub struct Engine { pub kind: String, pub url: String, pub key: String }

pub struct Hit { pub title: String, pub url: String, pub text: String }

const RESULTS: usize = 10;

/// The search engine an admin has set up.
pub async fn engine(app: &App) -> std::result::Result<Option<Engine>, Broken> {
    let get = |n| async move { Ok::<_, Broken>(app.store.setting(n).await?.unwrap_or_default()) };
    let e = Engine { kind: get("search_kind").await?, url: get("search_url").await?, key: get("search_key").await? };
    Ok((!e.kind.is_empty()).then_some(e))
}

/// Returns up to ten pages with about `space` bytes of text in all.
pub async fn search(app: &App, e: &Engine, query: &str, space: usize) -> Result<Vec<Hit>> {
    // Brave takes at most 75 words.
    let words: Vec<&str> = query.split_whitespace().take(60).collect();
    let mut q = words.join(" ");
    if let Some((i, _)) = q.char_indices().nth(400) { q.truncate(i) }
    let (q, each) = (percent(&q), space / RESULTS);
    if e.kind == "searxng" {
        let Some(mut u) = Url::parse(&e.url).filter(|u| !u.path.contains('?')) else { return err("server_address", "the address is not valid") };
        u.path = format!("{}/search?format=json&q={q}", u.path.trim_end_matches('/'));
        let r = ask(app, &u, "", each).await;
        // Its JSON answers are off at first.
        return match r { Err(x) if x.detail.starts_with("403") => err("search_json", x.detail), r => r };
    }
    let key = format!("x-subscription-token: {}\r\n", e.key);
    let brave = |path: String| Url::parse(&format!("https://api.search.brave.com/res/v1/{path}")).unwrap();
    // Made for models: it has more text from each page, but isn't part of every plan.
    let tokens = (space / 4).clamp(1024, 8192);
    match ask(app, &brave(format!("llm/context?q={q}&count={RESULTS}&maximum_number_of_urls={RESULTS}&maximum_number_of_tokens={tokens}")), &key, each).await {
        Err(x) if x.code == "server_status" => ask(app, &brave(format!("web/search?q={q}&count={RESULTS}&text_decorations=false&extra_snippets=true&result_filter=web")), &key, each).await,
        r => r,
    }
}

async fn ask(app: &App, u: &Url, headers: &str, each: usize) -> Result<Vec<Hit>> {
    let mut r = Call::open(app, u, "GET", &format!("accept: application/json\r\n{headers}"), 0).await?.response().await?;
    r.check().await?;
    let (mut scan, mut b, mut hits) = (Scan::whole(""), Vec::new(), Hits { each, ..Hits::default() });
    while hits.list.len() < RESULTS && r.read(&mut b).await? { scan.feed(&b, &mut |f| hits.see(f)); b.clear() }
    if hits.list.is_empty() && !scan.complete() { return err("server_protocol", "the answer is not JSON") }
    Ok(hits.list)
}

#[derive(Default)]
struct Hits { each: usize, list: Vec<Hit>, title: String, url: String, text: String }

impl Hits {
    fn see(&mut self, f: Found) {
        // Brave for models, Brave's normal search, SearXNG.
        let inside = |p: &str| ["/grounding/generic", "/web/results", "/results"].iter().find_map(|l| p.strip_prefix(l)).map(str::to_owned);
        match f {
            Found::Value(p, Value::String(v)) | Found::Piece(p, v) => match inside(p).as_deref() {
                Some("/title") => self.title = v.chars().take(100).collect(),
                Some("/url") => self.url = v,
                Some("/snippets" | "/description" | "/extra_snippets" | "/content") => {
                    let left = self.each.saturating_sub(self.text.len());
                    let end = (0..=left.min(v.len())).rev().find(|i| v.is_char_boundary(*i)).unwrap_or(0);
                    if end > 0 { if !self.text.is_empty() { self.text.push('\n') } self.text += &v[..end] }
                }
                _ => {}
            },
            Found::End(p) if inside(p).as_deref() == Some("") && self.list.len() < RESULTS => {
                let hit = Hit { title: std::mem::take(&mut self.title), url: std::mem::take(&mut self.url), text: std::mem::take(&mut self.text) };
                // The address becomes a link in the chat.
                if (hit.url.starts_with("https://") || hit.url.starts_with("http://")) && hit.url.len() <= 500 && !self.list.iter().any(|h| h.url == hit.url) { self.list.push(hit) }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_engine_answers_differently() {
        let read = |s: &str| {
            let (mut scan, mut hits) = (Scan::whole(""), Hits { each: 12, ..Hits::default() });
            for b in s.as_bytes().chunks(5) { scan.feed(b, &mut |f| hits.see(f)) }
            hits.list.into_iter().map(|h| (h.title, h.url, h.text)).collect::<Vec<_>>()
        };
        let want = [("A".to_owned(), "https://a".to_owned(), "one\ntwo של".to_owned())];
        assert_eq!(read(r#"{"grounding":{"generic":[{"url":"https://a","title":"A","snippets":["one","two שלום"]},{"url":"javascript:x","title":"B","snippets":[]}],"map":[]},"sources":{"https://a":{"title":"x"}}}"#), want);
        assert_eq!(read(r#"{"query":{"original":"q"},"web":{"results":[{"title":"A","url":"https://a","description":"one","profile":{"url":"https://no"},"extra_snippets":["two שלום"]}]}}"#), want);
        assert_eq!(read(r#"{"query":"q","results":[{"url":"https://a","title":"A","content":"one"},{"url":"https://a","title":"again","content":""}],"infoboxes":[{"content":"no"}]}"#), [("A".into(), "https://a".into(), "one".into())]);
    }
}
