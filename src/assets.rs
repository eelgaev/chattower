//! Serves the frontend that the `embed` feature put inside the binary.

use crate::http::{Conn, Fail};

#[cfg(feature = "embed")]
include!(concat!(env!("OUT_DIR"), "/assets.rs"));
#[cfg(not(feature = "embed"))]
static FILES: &[(&str, &str, &[u8])] = &[];

pub async fn serve(c: &mut Conn, path: &str) -> Result<(), Fail> {
    let find = |p: &str| FILES.iter().find(|f| f.0 == p);
    let last = path.rsplit('/').next().unwrap_or("");
    let file = find(path).or_else(|| if last.contains('.') { None } else { find("/index.html") });
    let Some((url, kind, gz)) = file else { return Err(Fail::Status(404, "not_found")) };
    let cache = if url.starts_with("/assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    // The editor draws with its own style elements. The app puts no HTML from elsewhere into its pages, and styles can't load anything from other addresses.
    // This page shows HTML that models wrote: it may run, but it can't reach the app. It can't load from the network either,
    // but it may still send out by WebRTC: `webrtc 'block'` stops that only in browsers that know it.
    let policy = if *url == "/preview.html" { "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; webrtc 'block'; frame-ancestors 'self'" }
        else { "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'" };
    // Search engines shouldn't list links to chats.
    let hide = if path.starts_with("/share/") { "x-robots-tag: noindex\r\n" } else { "" };
    let extra = format!("{hide}content-encoding: gzip\r\ncache-control: {cache}\r\nreferrer-policy: same-origin\r\ncontent-security-policy: {policy}\r\n");
    c.send(200, kind, &extra, gz).await
}
