//! Turns recordings into text with whisper.cpp, an API like OpenAI's, or ElevenLabs.

use crate::{auth, client::{err, Call, Result, Url}, scan::{Found, Scan}, store::Error as Broken, App};
use serde_json::Value;

pub const SPEECH: &str = "speech";
pub const KINDS: [&str; 4] = ["", "whisper", "openai", "elevenlabs"];
/// Nobody says more than this in ten minutes.
const LONGEST: usize = 64 * 1024;

pub struct Ear { kind: String, url: String, key: String, model: String }

/// What an admin has set up.
pub async fn ear(app: &App) -> std::result::Result<Option<Ear>, Broken> {
    let get = |n| async move { Ok::<_, Broken>(app.store.setting(n).await?.unwrap_or_default()) };
    let e = Ear { kind: get("speech_kind").await?, url: get("speech_url").await?, key: get("speech_key").await?, model: get("speech_model").await? };
    Ok((!e.kind.is_empty()).then_some(e))
}

impl Ear {
    fn address(&self) -> Option<Url> {
        if self.kind == "elevenlabs" { return Url::parse("https://api.elevenlabs.io/v1/speech-to-text") }
        let mut u = Url::parse(&self.url).filter(|u| !u.path.contains('?'))?;
        let path = u.path.trim_end_matches('/');
        u.path = match (self.kind.as_str(), path) {
            ("whisper", "") => "/inference".into(),
            // Its path can be changed, so any other one is meant like that.
            ("whisper", p) => p.into(),
            (_, "") => "/v1/audio/transcriptions".into(),
            (_, p) if p.ends_with("/audio/transcriptions") => p.into(),
            (_, p) => format!("{p}/audio/transcriptions"),
        };
        Some(u)
    }

    /// What goes before the recording.
    fn head(&self, mark: &str) -> String {
        let fields = match self.kind.as_str() {
            // Without a language it takes everything for English.
            "whisper" => vec![("response_format", "json"), ("language", "auto")],
            "elevenlabs" => vec![("model_id", self.model.as_str()), ("tag_audio_events", "false"), ("timestamps_granularity", "none")],
            _ => vec![("model", self.model.as_str()), ("response_format", "json")],
        };
        let mut s: String = fields.iter().map(|(k, v)| format!("--{mark}\r\ncontent-disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")).collect();
        s += &format!("--{mark}\r\ncontent-disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\ncontent-type: audio/wav\r\n\r\n");
        s
    }

    /// Starts to send a recording of `size` bytes. The caller writes it, and then the text that comes with the call.
    pub async fn begin(&self, app: &App, size: u64) -> Result<(Call, String)> {
        let Some(u) = self.address() else { return err("server_address", "the address is not valid") };
        // Random, so it can't be in the recording.
        let mark = auth::new_token();
        let (head, tail) = (self.head(&mark), format!("\r\n--{mark}--\r\n"));
        let key = match self.kind.as_str() { _ if self.key.is_empty() => String::new(), "elevenlabs" => format!("xi-api-key: {}\r\n", self.key), _ => format!("authorization: Bearer {}\r\n", self.key) };
        let mut call = Call::open(app, &u, "POST", &format!("content-type: multipart/form-data; boundary={mark}\r\n{key}"), head.len() + size as usize + tail.len()).await?;
        call.write(head.as_bytes()).await?;
        Ok((call, tail))
    }
}

/// Reads what was said.
pub async fn text(call: Call) -> Result<String> {
    let mut r = call.response().await?;
    r.check().await?;
    let (mut scan, mut b, mut out) = (Scan::whole(""), Vec::new(), String::new());
    while r.read(&mut b).await? {
        scan.feed(&b, &mut |f| if let Found::Piece("/text", t) | Found::Value("/text", Value::String(t)) = f { if out.len() < LONGEST { out += &t } });
        b.clear();
    }
    if !scan.complete() { return err("server_protocol", "the answer is not JSON") }
    Ok(tidy(&out))
}

/// whisper.cpp starts a new line after every few words, and has a word for silence.
fn tidy(s: &str) -> String { s.split_whitespace().filter(|w| *w != "[BLANK_AUDIO]").collect::<Vec<_>>().join(" ") }

/// The beginning of a WAV file with `len` bytes of sound: one channel, 16 bits, 16,000 times a second.
pub fn wav(len: u32) -> [u8; 44] {
    let mut b = [0; 44];
    for (at, n) in [(4, 36 + len), (16, 16), (24, 16_000), (28, 32_000), (40, len)] { b[at..at + 4].copy_from_slice(&n.to_le_bytes()) }
    for (at, n) in [(20, 1u16), (22, 1), (32, 2), (34, 16)] { b[at..at + 2].copy_from_slice(&n.to_le_bytes()) }
    for (at, t) in [(0, b"RIFF"), (8, b"WAVE"), (12, b"fmt "), (36, b"data")] { b[at..at + 4].copy_from_slice(t) }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ear(kind: &str, url: &str) -> Ear { Ear { kind: kind.into(), url: url.into(), key: String::new(), model: "m".into() } }
    #[test]
    fn addresses() {
        for (kind, url, want) in [("whisper", "http://a:8080", "/inference"), ("whisper", "http://a:8080/", "/inference"), ("whisper", "http://a/ears/inference", "/ears/inference"),
            ("openai", "https://api.openai.com/v1", "/v1/audio/transcriptions"), ("openai", "http://a:8000", "/v1/audio/transcriptions"), ("openai", "http://a/v1/audio/transcriptions/", "/v1/audio/transcriptions"), ("elevenlabs", "", "/v1/speech-to-text")] {
            assert_eq!(ear(kind, url).address().unwrap().path, want, "{kind} {url}");
        }
        assert!(ear("whisper", "").address().is_none() && ear("openai", "http://a/v1?x=1").address().is_none());
    }
    #[test]
    fn heads() {
        let h = ear("openai", "").head("X");
        assert!(h.starts_with("--X\r\ncontent-disposition: form-data; name=\"model\"\r\n\r\nm\r\n--X\r\n") && h.ends_with("content-type: audio/wav\r\n\r\n"), "{h}");
        assert!(ear("elevenlabs", "").head("X").contains("name=\"model_id\"\r\n\r\nm\r\n") && ear("whisper", "").head("X").contains("name=\"language\"\r\n\r\nauto\r\n"));
    }
    #[test]
    fn words() {
        assert_eq!(tidy(" And so my fellow\n Americans, ask not\n"), "And so my fellow Americans, ask not");
        assert_eq!(tidy(" [BLANK_AUDIO]\n"), "");
    }
}
