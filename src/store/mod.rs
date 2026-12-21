//! The only door to the database. It is built on SeaORM's query builder, so the same code
//! runs on SQLite and on MySQL or MariaDB.
//!
//! - no SQL text anywhere, not even here (tests/boundary.rs checks this)
//! - callers only see the plain types in this file, never a type of the database library
//! - results come in small pages

mod db;
mod schema;
#[cfg(test)]
mod tests;
pub use db::{Store, MAX_PASSKEYS};

use serde::{Deserialize, Serialize};

/// Longest piece of text in one `Part`, in bytes.
pub const PART: usize = 4096;
/// The group every user belongs to.
pub const EVERYONE: i64 = 1;
/// Most rows in one page of a list.
pub const PAGE: usize = 100;
/// How many API keys a user can have.
pub const KEYS: i64 = 20;

#[derive(Debug)]
pub enum Error { Duplicate, Other(String) }
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { match self { Error::Duplicate => f.write_str("already exists"), Error::Other(e) => write!(f, "database: {e}") } }
}
pub type Result<T> = std::result::Result<T, Error>;

/// The signed-in user of a request.
#[derive(Debug, Clone, PartialEq)]
pub struct User { pub id: i64, pub email: String, pub admin: bool }

/// A user as admins see it. `used` is the number of tokens this month.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Account { pub id: i64, pub email: String, pub admin: bool, pub disabled: bool, pub token_limit: Option<i64>, pub used: i64, pub groups: Vec<i64>, pub two_factor: bool }

/// What signing in needs to know about a user besides the password. `totp` is the secret of the authenticator app in hex,
/// empty if two-factor sign-in is off; `totp_step` the time step of the last code that worked. The second step is closed
/// until `second_wait` after too many wrong codes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Auth { pub email: String, pub unverified: bool, pub totp: String, pub totp_step: i64, pub second_fails: i64, pub second_wait: i64 }

/// A proof that works once: see the table `tickets`.
#[derive(Debug, Clone, PartialEq)]
pub struct Ticket { pub user: Option<i64>, pub data: String, pub tries: i64 }

/// `credential` is the id that browsers know it by, in base64url; `public_key` is in hex. `used` is 0 until it was used.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Passkey { pub id: i64, pub user_id: i64, pub credential: String, pub public_key: String, pub sign_count: i64, pub name: String, pub created: i64, pub used: i64 }

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Group { pub id: i64, pub name: String, pub grants: Vec<String> }

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Server { pub id: i64, pub name: String, pub kind: String, pub base_url: String, pub api_key: String, pub default_model: Option<String>, /// Where Claude Code is on this computer; empty for real servers.
    pub program: String }

/// What an admin corrected about a model by hand; `None` means the server's own report counts.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ModelSettings { pub model: String, pub context: Option<i64>, pub vision: Option<bool>, pub audio: Option<bool>, pub video: Option<bool>, pub tools: Option<bool> }

/// An MCP server. `protocol` is the version it speaks; `error` is why its tools couldn't be read last time.
/// `ask` is when users have to agree to a call: `never`, `changes` or `always`.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolServer { pub id: i64, pub name: String, pub prefix: String, pub url: String, pub api_key: String, pub protocol: String, pub generation: i64, pub error: Option<String>, pub ask: String }

/// A service that people can sign in with. `address` is what the admin typed, and `issuer` how the service calls
/// itself. People sign in at `begin`, and we ask `token` and `about` for who they are; `basic` is how we prove who we are.
/// `joins` lets new people in, if their email address is at one of the `domains` (separated by spaces), or at any if there are none.
#[derive(Debug, Clone, Default, PartialEq)]
/// Apple has a `team_id`, and the `secret` is a private key whose name is `key_id`. A SAML server has the `site` it
/// belongs to, like https://chat.example; empty if it was saved before there was one.
pub struct SsoServer { pub id: i64, pub name: String, pub kind: String, pub address: String, pub issuer: String, pub client_id: String, pub secret: String, pub begin: String, pub token: String, pub about: String, pub basic: bool, pub domains: String, pub joins: bool, pub team_id: String, pub key_id: String, pub site: String }

/// `alias` is the name that models see, `input` the JSON schema of the arguments, and `reads` whether it changes nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool { pub id: i64, pub server_id: i64, pub name: String, pub alias: String, pub description: String, pub input: String, pub reads: bool }

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Project { pub id: i64, pub name: String, /// Who shared it, if it is someone else's.
    pub owner: Option<String>, pub server_id: Option<i64>, pub model: Option<String>, /// The only knowledge bases its chats use.
    pub bases: Option<Vec<i64>> }

/// What someone may do in a project. Everything in it belongs to its owner.
#[derive(Debug, Clone, PartialEq)]
pub struct Access { pub project: i64, pub owner: i64, pub changes: bool, /// Others work in it too.
    pub shared: bool, pub bases: Option<Vec<i64>> }
impl Access { pub fn place(&self) -> Place { Place::Project { user: self.owner, id: self.project } } }

/// Someone a project is shared with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Who { User(i64), Group(i64) }
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Member { pub id: i64, pub name: String, pub changes: bool }

/// A git repository of a project. Its secret is `user:token`, or empty.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Repo { pub id: String, pub name: String, pub url: String, #[serde(skip)] pub secret: String, pub at: String, pub head: String, pub dated: i64, pub synced: i64, pub size: i64, pub error: String }

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Chat { pub id: i64, pub title: String, pub project_id: Option<i64>, pub server_id: Option<i64>, pub model: Option<String>, pub tools_off: String, pub effort: String, pub temporary: bool, pub titled: bool, pub beside: Option<i64>, #[serde(skip)] pub split: i64, /// In mixed mode, who writes the final text, and in which language.
    pub writer_server: Option<i64>, pub writer_model: Option<String>, pub language: String, /// Its project, if the user still may work in it.
    #[serde(skip)] pub home: Option<Access>, /// What a program that uses the API tells the model, for this reply only.
    #[serde(skip)] pub caller: String }
impl Chat { pub fn log(&self) -> Log { Log { chat: self.id, before: self.beside.map(|b| (b, self.split)) } } }

/// Where the messages of a chat are: `before` is the chat it is beside, with the newest message that belongs to both.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Log { pub chat: i64, pub before: Option<(i64, i64)> }
/// For a chat that isn't beside another one.
impl From<i64> for Log { fn from(chat: i64) -> Self { Log { chat, before: None } } }

/// Kinds of blocks in mixed mode: what the first model wrote, and what the second one made of it.
pub const DRAFT: &str = "draft";
pub const REWRITTEN: &str = "rewritten";
/// The role and the kind of block of a summary that a model wrote of the messages before it. From there on,
/// models get the summary in place of those messages.
pub const SUMMARY: &str = "summary";

/// How many models can be compared with the first one.
pub const BESIDE: i64 = 2;

/// A text to put into messages, or with a description, a skill for models. Only admins can make one for everyone.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Prompt { pub id: i64, pub name: String, pub everyone: bool, pub description: Option<String> }

/// A key with which another program uses the API as a user. `email` is the user's, for admins. `used` is when it last worked.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ApiKey { pub id: i64, pub name: String, pub hint: String, pub created: i64, pub used: Option<i64>, #[serde(skip_serializing_if = "Option::is_none")] pub email: Option<String> }

/// Something that models remember about a user.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Memory { pub id: i64, pub text: String }

/// `due` is a day like 2026-12-31.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Task { pub id: i64, pub title: String, pub notes: String, pub due: Option<String>, pub done: bool }

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hit { pub chat_id: i64, pub title: String, pub text: String }

/// A link to a chat, as its owner sees it. `newer` is whether the chat has messages that aren't shared.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Share { pub id: String, pub public: bool, pub newer: bool, pub comments: i64 }

/// What a link leads to: a chat of `owner`, up to and including message `upto`.
#[derive(Debug, Clone, PartialEq)]
pub struct Shared { pub chat: i64, pub title: String, pub upto: i64, pub public: bool, pub owner: User }

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Comment { pub id: i64, pub message_id: i64, pub user_id: i64, pub email: String, pub text: String, pub created: i64 }

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CalendarServer { pub id: i64, pub name: String, #[serde(skip)] pub address: String }

/// How a user signs in at a calendar server. `home` is where it lists their calendars.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CalendarAccount { pub id: i64, pub server: String, pub username: String, #[serde(skip)] pub secret: String, #[serde(skip)] pub home: String, pub error: String }

/// Without an account it is only here. An empty name is for the first one, which the browser names.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Calendar { pub id: i64, pub account: Option<i64>, pub name: String, pub color: String, #[serde(skip)] pub url: String, #[serde(skip)] pub version: String, pub writable: bool, pub hidden: bool }

/// An event with all its times. `first` and `last` are its `ical::Ics::bounds`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Event { pub id: i64, pub calendar: i64, pub url: String, pub etag: String, pub mark: i64, pub first: i64, pub last: Option<i64>, pub ics: String }

/// A knowledge base. The description tells models when to look into it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Base { pub id: i64, pub name: String, pub description: String }

/// Where a file is kept: in a project of a user, or in a knowledge base.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place { Project { user: i64, id: i64 }, Base(i64) }
impl Place {
    /// How many files fit.
    pub fn room(self) -> i64 { match self { Place::Project { .. } => PAGE as i64, Place::Base(_) => 2000 } }
}

/// A file of a project or a knowledge base. `mime` is what it really is, not what its name says. Where a PDF is stored,
/// its words come after it and take `text` bytes; a text file has 0 there, because it is its own text.
/// `indexed` says what made its vectors.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct File { pub id: String, pub name: String, pub mime: String, pub size: i64, pub text: i64, #[serde(skip)] pub indexed: String }
impl File {
    /// Where its words are on disk: the first byte, and how many there are.
    pub fn words(&self) -> (u64, u64) { if self.text > 0 { (self.size as u64, self.text as u64) } else { (0, self.size as u64) } }
}

/// One piece of a message. `meta` is only there on the first piece of a block.
#[derive(Debug, Clone, PartialEq)]
pub struct Part { pub message_id: i64, pub seq: i64, pub role: String, pub server_id: Option<i64>, pub model: Option<String>, pub kind: String, pub meta: Option<String>, pub body: String }

/// A piece of a chat that is brought in from another app. With a role, it begins a message that `model` wrote at `created`,
/// in seconds. Without one, it goes on with the newest message, and its thinking and text continue the last block of their kind.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Brought { pub role: Option<String>, pub model: Option<String>, pub created: Option<i64>, #[serde(default)] pub think: String, #[serde(default)] pub text: String }

/// How fast a reply was written: so many tokens in so many milliseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Speed { pub tokens: i64, pub took: i64, pub context: Option<i64> }

/// A reply that waits until its user allows a tool call: number `seq` of `message`, which answers
/// `question` and is written by `model` on `server`.
#[derive(Debug, Clone, PartialEq)]
pub struct Waiting { pub question: i64, pub message: i64, pub seq: i64, pub server: Option<i64>, pub model: Option<String> }

/// Where to cut a text so that the first piece has at most `PART` bytes:
/// after a space if there is one near, and never inside a character.
pub fn cut(s: &str) -> usize {
    if s.len() <= PART { return s.len() }
    let mut n = PART;
    while !s.is_char_boundary(n) { n -= 1 }
    s[..n].rfind(char::is_whitespace).filter(|i| *i > PART / 2).map_or(n, |i| i + s[i..].chars().next().map_or(0, char::len_utf8))
}

/// Splits text into pieces of at most `PART` bytes; always at least one.
pub fn split(mut s: &str) -> impl Iterator<Item = &str> {
    let mut first = true;
    std::iter::from_fn(move || {
        if s.is_empty() && !first { return None }
        first = false;
        let (a, b) = s.split_at(cut(s));
        s = b;
        Some(a)
    })
}
