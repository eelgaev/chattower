//! `Store` on SeaORM: every query is put together with its builder, and works on SQLite and on MySQL or MariaDB.

use super::{schema, split, Access, ApiKey, KEYS, Brought, Account, Member, Who, Base, Chat, Error, File, Group, Hit, Memory, ModelSettings, Part, Place, Project, Prompt, Repo, Result, Server, Speed, SsoServer, Task, Tool, ToolServer, User, Waiting, EVERYONE, PAGE, Calendar, CalendarAccount, CalendarServer, Event, Comment, Share, Shared, Log, BESIDE, DRAFT, REWRITTEN, SUMMARY, Auth, Passkey, Ticket};
use sea_orm::{sea_query::*, ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr, QueryResult, SqlErr, StatementBuilder, TransactionTrait, TryGetable};
use std::{collections::BTreeSet, future::Future, pin::{pin, Pin}, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};
use tokio::sync::{Mutex, Semaphore};

impl From<DbErr> for Error {
    fn from(e: DbErr) -> Self {
        match e.sql_err() { Some(SqlErr::UniqueConstraintViolation(_) | SqlErr::ForeignKeyConstraintViolation(_)) => Error::Duplicate, _ => Error::Other(e.to_string()) }
    }
}

pub(super) fn get<T: TryGetable>(r: &QueryResult, i: usize) -> Result<T> { Ok(r.try_get_by_index(i)?) }
/// Returns how many rows were changed, added or deleted.
pub(super) async fn run<S: StatementBuilder>(c: &impl ConnectionTrait, q: &S) -> Result<u64> { Ok(c.execute(q).await?.rows_affected()) }
async fn list<T>(c: &impl ConnectionTrait, q: &SelectStatement, f: impl Fn(&QueryResult) -> Result<T>) -> Result<Vec<T>> { c.query_all(q).await?.iter().map(f).collect() }
pub(super) async fn one<T>(c: &impl ConnectionTrait, q: &SelectStatement, f: impl Fn(&QueryResult) -> Result<T>) -> Result<Option<T>> { c.query_one(q).await?.as_ref().map(f).transpose() }
/// Whether there is at least one row.
async fn any(c: &impl ConnectionTrait, q: &mut SelectStatement) -> Result<bool> { Ok(c.query_one(q.limit(1)).await?.is_some()) }

fn insert<const N: usize>(table: &'static str, columns: [&'static str; N], values: [Expr; N]) -> InsertStatement { Query::insert().into_table(table).columns(columns).values_panic(values).take() }
/// Adds a row and returns its id.
pub(super) async fn add<const N: usize>(c: &impl ConnectionTrait, table: &'static str, columns: [&'static str; N], values: [Expr; N]) -> Result<i64> {
    Ok(c.execute(&insert(table, columns, values)).await?.last_insert_id() as i64)
}
fn select<const N: usize>(table: &'static str, columns: [&'static str; N]) -> SelectStatement { Query::select().columns(columns).from(table).take() }
fn update(table: &'static str) -> UpdateStatement { Query::update().table(table).take() }
fn delete(table: &'static str) -> DeleteStatement { Query::delete().from_table(table).take() }
fn is(column: impl IntoColumnRef, v: impl Into<Value>) -> Expr { Expr::col(column).eq(Expr::val(v)) }
fn v(v: impl Into<Value>) -> Expr { Expr::val(v) }

fn now() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) }

const CHAT: [&str; 14] = ["id", "title", "project_id", "server_id", "model", "tools_off", "effort", "temporary", "titled", "beside", "split", "writer_server", "writer_model", "language"];
fn chat(r: &QueryResult) -> Result<Chat> { Ok(Chat { id: get(r, 0)?, title: get(r, 1)?, project_id: get(r, 2)?, server_id: get(r, 3)?, model: get(r, 4)?, tools_off: get(r, 5)?, effort: get(r, 6)?, temporary: get(r, 7)?, titled: get(r, 8)?, beside: get(r, 9)?, split: get(r, 10)?, writer_server: get(r, 11)?, writer_model: get(r, 12)?, language: get(r, 13)?, home: None, caller: String::new() }) }
const SERVER: [&str; 7] = ["id", "name", "kind", "base_url", "api_key", "default_model", "program"];
fn server(r: &QueryResult) -> Result<Server> { Ok(Server { id: get(r, 0)?, name: get(r, 1)?, kind: get(r, 2)?, base_url: get(r, 3)?, api_key: get(r, 4)?, default_model: get(r, 5)?, program: get(r, 6)? }) }
const SSO_SERVER: [&str; 16] = ["id", "name", "kind", "address", "issuer", "client_id", "secret", "begin", "token", "about", "basic", "domains", "joins", "team_id", "key_id", "site"];
fn sso_server(r: &QueryResult) -> Result<SsoServer> {
    Ok(SsoServer { id: get(r, 0)?, name: get(r, 1)?, kind: get(r, 2)?, address: get(r, 3)?, issuer: get(r, 4)?, client_id: get(r, 5)?, secret: get(r, 6)?, begin: get(r, 7)?, token: get(r, 8)?, about: get(r, 9)?, basic: get(r, 10)?, domains: get(r, 11)?, joins: get(r, 12)?, team_id: get(r, 13)?, key_id: get(r, 14)?, site: get(r, 15)? })
}
const SSO_FIELDS: [&str; 15] = ["name", "kind", "address", "issuer", "client_id", "secret", "begin", "token", "about", "basic", "domains", "joins", "team_id", "key_id", "site"];
fn sso_values(s: &SsoServer) -> [Expr; 15] {
    [v(s.name.as_str()), v(s.kind.as_str()), v(s.address.as_str()), v(s.issuer.as_str()), v(s.client_id.as_str()), v(s.secret.as_str()), v(s.begin.as_str()), v(s.token.as_str()), v(s.about.as_str()), v(s.basic), v(s.domains.as_str()), v(s.joins), v(s.team_id.as_str()), v(s.key_id.as_str()), v(s.site.as_str())]
}
async fn add_user(db: &impl ConnectionTrait, email: &str, password_hash: &str, admin: bool, vouched: bool) -> Result<i64> {
    add(db, "users", ["email", "password", "admin", "disabled", "vouched", "created"], [v(email), v(password_hash), v(admin), v(false), v(vouched), v(now())]).await
}
const PASSKEY: [&str; 8] = ["id", "user_id", "credential", "public_key", "sign_count", "name", "created", "used"];
fn passkey(r: &QueryResult) -> Result<Passkey> { Ok(Passkey { id: get(r, 0)?, user_id: get(r, 1)?, credential: get(r, 2)?, public_key: get(r, 3)?, sign_count: get(r, 4)?, name: get(r, 5)?, created: get(r, 6)?, used: get(r, 7)? }) }
/// Most passkeys of one user.
pub const MAX_PASSKEYS: i64 = 10;
async fn put_codes(t: &DatabaseTransaction, user: i64, codes: &[String]) -> Result<()> {
    run(t, delete("backup_codes").and_where(is("user_id", user))).await?;
    for c in codes { run(t, &insert("backup_codes", ["user_id", "hash"], [v(user), v(c.as_str())])).await?; }
    Ok(())
}
/// Before a new password by a link in an email or from an admin: if nobody had shown yet that the address is the user's,
/// whoever used the account so far may not be its owner. Anybody can sign up with the address of somebody else, and
/// then a key for the API, a passkey or another service would still let them in after the owner set a password, and
/// an authenticator app of theirs would keep the owner out.
async fn forget_strangers(t: &DatabaseTransaction, user: i64) -> Result<()> {
    if one(t, select("users", ["vouched"]).and_where(is("id", user)), |r| get::<bool>(r, 0)).await? != Some(false) { return Ok(()) }
    for table in ["api_keys", "passkeys", "sso_users", "backup_codes"] { run(t, delete(table).and_where(is("user_id", user))).await?; }
    run(t, update("users").value("totp", "").value("totp_new", "").value("totp_step", 0i64).value("second_fails", 0i64).value("second_wait", 0i64).and_where(is("id", user))).await?;
    Ok(())
}

/// One name at each service is enough, so a new one replaces the old one.
async fn connect(t: &DatabaseTransaction, server: i64, subject: &str, user: i64) -> Result<()> {
    // Deleting what isn't there would still make MySQL lock the rows around it, and many new users would block each other.
    if any(t, select("sso_users", ["user_id"]).and_where(is("server_id", server)).and_where(is("user_id", user))).await? { run(t, delete("sso_users").and_where(is("server_id", server)).and_where(is("user_id", user))).await?; }
    run(t, insert("sso_users", ["server_id", "subject", "user_id"], [v(server), v(subject), v(user)]).on_conflict(OnConflict::columns(["server_id", "subject"]).update_column("user_id").to_owned())).await?;
    Ok(())
}

const TOOL_SERVER: [&str; 9] = ["id", "name", "prefix", "url", "api_key", "protocol", "generation", "error", "ask"];
fn tool_server(r: &QueryResult) -> Result<ToolServer> { Ok(ToolServer { id: get(r, 0)?, name: get(r, 1)?, prefix: get(r, 2)?, url: get(r, 3)?, api_key: get(r, 4)?, protocol: get(r, 5)?, generation: get(r, 6)?, error: get(r, 7)?, ask: get(r, 8)? }) }
/// Tools of the complete lists only.
fn tools() -> SelectStatement {
    Query::select().columns(["id", "server_id", "name", "alias", "description", "input", "reads"].map(|c| ("tools", c))).from("tools")
        .inner_join("tool_servers", Expr::col(("tool_servers", "id")).equals(("tools", "server_id")).and(Expr::col(("tool_servers", "generation")).equals(("tools", "generation")))).take()
}
/// The rules about the tools of a server, or without one, about those of the app.
fn of_server(server: Option<i64>) -> Expr { match server { Some(s) => is("server_id", s), None => Expr::col("server_id").is_null() } }
fn tool(r: &QueryResult) -> Result<Tool> { Ok(Tool { id: get(r, 0)?, server_id: get(r, 1)?, name: get(r, 2)?, alias: get(r, 3)?, description: get(r, 4)?, input: get(r, 5)?, reads: get(r, 6)? }) }
/// The sum of a column, 0 without rows. MySQL would answer with a decimal number.
fn sum(column: impl IntoColumnRef) -> Expr { Expr::expr(Func::coalesce([Expr::col(column).sum(), v(0i64)])).cast_as("signed") }
const FILE: [&str; 6] = ["id", "name", "mime", "size", "text", "indexed"];
fn file(r: &QueryResult) -> Result<File> { Ok(File { id: get(r, 0)?, name: get(r, 1)?, mime: get(r, 2)?, size: get(r, 3)?, text: get(r, 4)?, indexed: get(r, 5)? }) }
/// The complete files. During an upload, nobody can see a file.
fn ready() -> SelectStatement { select("files", FILE).and_where(Expr::col("mime").ne("")).take() }
/// The files in one place.
fn here(p: Place) -> Expr { match p { Place::Project { user, id } => is("project_id", id).and(is("user_id", user)), Place::Base(id) => is("base_id", id) } }
/// The files that are in any place.
fn placed() -> Condition { Condition::any().add(Expr::col("project_id").is_not_null()).add(Expr::col("base_id").is_not_null()) }
const REPO: [&str; 10] = ["id", "name", "url", "secret", "at", "head", "dated", "synced", "size", "error"];
fn repo(r: &QueryResult) -> Result<Repo> { Ok(Repo { id: get(r, 0)?, name: get(r, 1)?, url: get(r, 2)?, secret: get(r, 3)?, at: get(r, 4)?, head: get(r, 5)?, dated: get(r, 6)?, synced: get(r, 7)?, size: get(r, 8)?, error: get(r, 9)? }) }
/// The repositories in all projects of a user.
fn own_repos(user: i64) -> SelectStatement {
    Query::select().columns(REPO.map(|c| ("repos", c))).from("repos").inner_join("projects", Expr::col(("projects", "id")).equals(("repos", "project_id"))).and_where(is(("projects", "user_id"), user)).order_by(("repos", "name"), Order::Asc).take()
}
const BASE: [&str; 3] = ["id", "name", "description"];
fn base(r: &QueryResult) -> Result<Base> { Ok(Base { id: get(r, 0)?, name: get(r, 1)?, description: get(r, 2)? }) }
async fn count(c: &impl ConnectionTrait, table: &'static str, which: Expr) -> Result<i64> { Ok(one(c, Query::select().expr(Expr::col("id").count()).from(table).and_where(which), |r| get(r, 0)).await?.unwrap_or(0)) }
/// The groups a user was put into.
fn groups_of(user: i64) -> SelectStatement { select("group_members", ["group_id"]).and_where(is("user_id", user)).take() }
fn granted(user: i64) -> Condition { Condition::any().add(is("group_id", EVERYONE)).add(Expr::col("group_id").in_subquery(groups_of(user))) }

/// Whether there is another admin who can sign in.
async fn other_admin(t: &impl ConnectionTrait, id: i64) -> Result<bool> { any(t, select("users", ["id"]).and_where(is("admin", true)).and_where(is("disabled", false)).and_where(Expr::col("id").ne(id))).await }

/// The prompts someone may change: their own, and as an admin also those for everyone.
fn own_prompts(user: i64, admin: bool) -> Condition {
    let own = Condition::any().add(is("user_id", user));
    if admin { own.add(Expr::col("user_id").is_null()) } else { own }
}

/// The comments that a link shows: those on versions that it doesn't show stay hidden, like the versions themselves.
fn shown_comments(share: &str) -> SelectStatement {
    let (c, s, m) = (|x| ("comments", x), |x| ("shares", x), |x| ("messages", x));
    Query::select().from("comments").inner_join("shares", Expr::col(s("id")).equals(c("share_id"))).inner_join("messages", Expr::col(m("id")).equals(c("message_id")))
        .and_where(Expr::col(m("chat_id")).equals(s("chat_id"))).and_where(Expr::col(m("id")).lte(Expr::col(s("upto")))).and_where(is(c("share_id"), share)).take()
}

/// A chat and those beside it.
fn with_beside(chat: i64) -> Expr { is("id", chat).or(is("beside", chat)) }

/// The newest message that a user wrote.
async fn question(c: &impl ConnectionTrait, chat: i64, upto: i64) -> Result<Option<i64>> {
    one(c, select("messages", ["id"]).and_where(is("chat_id", chat)).and_where(is("role", "user")).and_where(Expr::col("id").lte(upto)).order_by("id", Order::Desc).limit(1), |r| get(r, 0)).await
}
async fn last_question(c: &impl ConnectionTrait, log: Log) -> Result<Option<i64>> {
    match (question(c, log.chat, i64::MAX).await?, log.before) { (None, Some((main, split))) => question(c, main, split).await, (q, _) => Ok(q) }
}

async fn owns_project(c: &impl ConnectionTrait, user: i64, id: i64) -> Result<bool> { any(c, select("projects", ["id"]).and_where(is("id", id)).and_where(is("user_id", user))).await }

fn ids(s: Option<String>) -> Option<Vec<i64>> { s.map(|s| s.split(' ').filter_map(|i| i.parse().ok()).collect()) }
/// What a user may do in a project: `None` if it is neither theirs nor shared with them.
async fn access(c: &impl ConnectionTrait, user: i64, id: i64) -> Result<Option<Access>> {
    let Some((owner, bases)) = one(c, select("projects", ["user_id", "bases"]).and_where(is("id", id)), |r| Ok((get::<i64>(r, 0)?, get(r, 1)?))).await? else { return Ok(None) };
    let mut may: Vec<bool> = list(c, select("project_users", ["changes"]).and_where(is("project_id", id)).and_where(is("user_id", user)), |r| get(r, 0)).await?;
    may.extend(list(c, select("project_groups", ["changes"]).and_where(is("project_id", id)).cond_where(granted(user)), |r| get::<bool>(r, 0)).await?);
    if owner != user && may.is_empty() { return Ok(None) }
    let shared = any(c, select("project_users", ["user_id"]).and_where(is("project_id", id))).await? || any(c, select("project_groups", ["group_id"]).and_where(is("project_id", id))).await?;
    Ok(Some(Access { project: id, owner, changes: owner == user || may.contains(&true), shared, bases: ids(bases) }))
}
/// Where it is written whom a project is shared with.
fn shared_with(who: Who) -> (&'static str, &'static str, i64) { match who { Who::User(i) => ("project_users", "user_id", i), Who::Group(i) => ("project_groups", "group_id", i) } }
/// The memories about a user, or those of a project, which belong to its owner.
fn about(user: i64, project: Option<i64>) -> Expr { is("user_id", user).and(match project { Some(p) => is("project_id", p), None => Expr::col("project_id").is_null() }) }

/// Every word has to be in the same piece of text. Databases disagree on what is the same letter
/// outside of English, so we look for the usual ways to write a word. SQLite's LIKE already ignores the case of
/// English letters, so there one way does for a word of only those, and each text is read once instead of four times.
fn contains(words: &[&str], sqlite: bool) -> Condition {
    let mut all = Condition::all().add(Expr::col(("message_parts", "kind")).is_in(["text", "file"]));
    for w in words {
        let mut first = w.chars();
        let title = first.next().into_iter().flat_map(char::to_uppercase).chain(first.as_str().to_lowercase().chars()).collect();
        // Words are only letters and digits, so they can't contain the signs that LIKE gives a meaning.
        let ways = if sqlite && w.is_ascii() { BTreeSet::from([String::from(*w)]) } else { BTreeSet::from([String::from(*w), w.to_lowercase(), w.to_uppercase(), title]) };
        all = all.add(ways.into_iter().fold(Condition::any(), |c, w| c.add(Expr::col(("message_parts", "body")).like(format!("%{w}%")))));
    }
    all
}

/// The chats after `(updated, id)` in a list of the newest first.
fn after((updated, id): (i64, i64)) -> Condition {
    // The first half alone lets the database start in the index where the last batch ended.
    Condition::all().add(Expr::col("updated").lte(updated)).add(Condition::any().add(Expr::col("updated").lt(updated)).add(Expr::col("id").lt(id)))
}

/// How many chats a long job does in one turn of the database, so that others don't wait long for theirs. It begins with
/// `size`, and then does as many as take about `TURN`, but at least `least` and at most `most`. Disks differ a lot, and so
/// does what is in the cache.
pub(super) struct Pace { pub size: u64, pub least: u64, pub most: u64 }
impl Pace {
    fn took(&mut self, time: Duration) {
        // It grows slowly, because a quick batch may have been one of short chats.
        let more = (TURN.as_secs_f64() / time.as_secs_f64().max(1e-5)).min(2.0);
        self.size = ((self.size as f64 * more) as u64).clamp(self.least, self.most);
    }
}
/// How long one turn of a long job should take. Most requests take two turns, the first for the session.
const TURN: Duration = Duration::from_millis(5);
const SEARCH: Pace = Pace { size: 200, least: 20, most: 5000 };
const DELETE: Pace = Pace { size: 50, least: 5, most: 1000 };

/// About 16 words of a text, starting a little before the first one that was searched for.
fn around(text: &str, words: &[&str]) -> String {
    let words: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let all: Vec<&str> = text.split_whitespace().collect();
    let hit = all.iter().position(|t| { let t = t.to_lowercase(); words.iter().any(|w| t.contains(w.as_str())) }).unwrap_or(0);
    let from = hit.saturating_sub(5).min(all.len().saturating_sub(16));
    let mut out = String::from(if from > 0 { "…" } else { "" });
    for (i, w) in all.iter().skip(from).take(16).enumerate() {
        if i > 0 { out.push(' ') }
        // A text without spaces is one very long word.
        out.extend(w.chars().take(100));
    }
    if from + 16 < all.len() { out.push('…') }
    out
}

/// `admins` is held while something is decided by looking at all admins, so two requests can't both be the last one.
/// Always lock it before taking a turn, never during one.
pub struct Store { db: DatabaseConnection, turns: Semaphore, admins: Mutex<()> }

impl Store {
    /// `memory` is for the whole app, in MB; `None` is unlimited.
    pub async fn sqlite(path: &str, memory: Option<u64>) -> Result<Store> {
        let memory_only = path == ":memory:";
        let mut o = ConnectOptions::new(if memory_only { "sqlite::memory:" } else { "sqlite://file" });
        // One connection: its cache and the lock are all that SQLite needs.
        let statements = memory.map_or(100, |mb| std::cmp::min(mb * 2, 100)) as usize;
        o.max_connections(1).min_connections(1).idle_timeout(None).max_lifetime(None).test_before_acquire(false);
        // SQLite is C code and doesn't use the Rust pool, so it gets its own hard limit: 1 of 8 MB.
        // From the soft limit on it reuses its cache instead of growing, which keeps it far away from the hard one.
        // More than 256 MB of cache wouldn't help any more.
        let part = memory.map_or(0, |mb| mb * (1 << 20) / 8);
        let cache = memory.map_or(1 << 16, |mb| std::cmp::min(mb * 32, 1 << 18));
        let path = path.to_owned();
        o.map_sqlx_sqlite_opts(move |o| {
            let o = o.statement_cache_capacity(statements);
            let o = if memory_only { o } else { o.filename(&path).create_if_missing(true) };
            o.pragma("hard_heap_limit", part.to_string()).pragma("soft_heap_limit", (part / 8 * 5).to_string()).pragma("cache_size", format!("-{cache}"))
                .pragma("journal_mode", "WAL").pragma("synchronous", "NORMAL").pragma("temp_store", "FILE").pragma("foreign_keys", "ON")
        });
        Store::connect(o, 1, (part > 0).then_some(part as i64)).await
    }

    /// Connects to an address like `mysql://user:password@host/database`.
    pub async fn mysql(url: &str, connections: usize) -> Result<Store> {
        // The address contains the password, so no message may repeat it.
        if !url.starts_with("mysql://") { return Err(Error::Other("the address must look like mysql://user:password@host/database".into())) }
        let mut o = ConnectOptions::new(url);
        o.max_connections(connections as u32).map_sqlx_mysql_opts(|o| o.statement_cache_capacity(16));
        // Otherwise each connection keeps room for the largest message it ever carried, which once used up the whole pool.
        o.map_sqlx_mysql_pool_opts(|o| o.after_release(|c, _| Box::pin(async move { sea_orm::sqlx::Connection::shrink_buffers(c); Ok(true) })));
        Store::connect(o, connections, None).await
    }

    /// `heap` is SQLite's own hard limit, if it has one.
    async fn connect(mut o: ConnectOptions, connections: usize, heap: Option<i64>) -> Result<Store> {
        o.acquire_timeout(Duration::from_secs(30)).sqlx_logging(false);
        let db = Database::connect(o).await?;
        crate::pool::trim_now();
        // A schema step that builds an index sorts a whole table. With 10,000 chats or more, that didn't fit into
        // SQLite's usual 1 of 8 MB, and the app couldn't start after an upgrade. So the steps get half of all memory.
        // That is safe because nothing else runs yet: no request is served before this returns, the Rust pool is
        // still almost empty, and the limit is back before anything else can use SQLite.
        let set = |hard: i64| unsafe {
            libsqlite3_sys::sqlite3_hard_heap_limit64(hard);
            libsqlite3_sys::sqlite3_soft_heap_limit64(hard / 8 * 5);
        };
        if let Some(h) = heap { set(h * 4) }
        let done = schema::migrate(&db).await;
        if let Some(h) = heap { set(h) }
        done?;
        crate::pool::trim_now();
        Ok(Store { db, turns: Semaphore::new(connections), admins: Mutex::new(()) })
    }

    /// Waits for a free connection and does something with it. The library could wait too, but needs
    /// several KB for everyone in line. Here, `f` gets its memory only when it is its turn.
    /// It must not take another turn: with one connection, that would never come.
    async fn turn<T>(&self, f: impl AsyncFnOnce(&DatabaseConnection) -> Result<T>) -> Result<T> {
        let _turn = self.turns.acquire().await.map_err(|_| Error::Other("the database is closed".into()))?;
        Box::pin(f(&self.db)).await
    }

    /// The same as `turn`, unless `stop` finishes while it waits: `None` then.
    async fn turn_unless<T>(&self, stop: &mut Pin<&mut impl Future<Output = ()>>, f: impl AsyncFnOnce(&DatabaseConnection) -> Result<T>) -> Result<Option<T>> {
        let _turn = tokio::select! {
            biased;
            () = stop.as_mut() => return Ok(None),
            t = self.turns.acquire() => t.map_err(|_| Error::Other("the database is closed".into()))?,
        };
        Ok(Some(Box::pin(f(&self.db)).await?))
    }

    /// The most memory SQLite ever used.
    pub fn peak_kb() -> i64 { unsafe { libsqlite3_sys::sqlite3_memory_highwater(0) / 1024 } }

    // Accounts

    pub async fn has_users(&self) -> Result<bool> { self.turn(async |db| { any(db, &mut select("users", ["id"])).await }).await }

    /// Returns `None` if there already is a user.
    pub async fn create_first_admin(&self, email: &str, password_hash: &str) -> Result<Option<i64>> {
        let _alone = self.admins.lock().await;
        if self.has_users().await? { return Ok(None) }
        Ok(Some(self.create_user(email, password_hash, true).await?))
    }

    /// An admin makes an account for somebody.
    pub async fn create_user(&self, email: &str, password_hash: &str, admin: bool) -> Result<i64> { self.turn(async |db| { add_user(db, email, password_hash, admin, true).await }).await }

    /// Somebody makes an account for themselves, and may have typed the email address of somebody else.
    /// It is `unverified` if the address has to be confirmed before the password works.
    pub async fn sign_up(&self, email: &str, password_hash: &str, unverified: bool) -> Result<i64> {
        self.turn(async |db| {
            let id = add_user(db, email, password_hash, false, false).await?;
            if unverified { run(db, update("users").value("unverified", true).and_where(is("id", id))).await?; }
            Ok(id)
        }).await
    }

    /// A page of accounts with ids above `after`.
    pub async fn users(&self, after: i64, month: i64) -> Result<Vec<Account>> {
        self.turn(async |db| {
            let q = Query::select().columns(["id", "email", "admin", "disabled", "token_limit"].map(|c| ("users", c))).column(("token_usage", "tokens")).column(("users", "totp")).from("users")
                .left_join("token_usage", Expr::col(("token_usage", "user_id")).equals(("users", "id")).and(is(("token_usage", "month"), month)))
                .and_where(Expr::col(("users", "id")).gt(after)).order_by(("users", "id"), Order::Asc).limit(PAGE as u64).take();
            let mut users = list(db, &q, |r| Ok(Account { id: get(r, 0)?, email: get(r, 1)?, admin: get(r, 2)?, disabled: get(r, 3)?, token_limit: get(r, 4)?, used: get::<Option<i64>>(r, 5)?.unwrap_or(0), groups: Vec::new(), two_factor: !get::<String>(r, 6)?.is_empty() })).await?;
            for u in &mut users { u.groups = list(db, groups_of(u.id).order_by("group_id", Order::Asc), |r| get(r, 0)).await? }
            Ok(users)
        }).await
    }

    /// `false` if the user doesn't exist or is the last admin and would stop being one.
    pub async fn update_user(&self, id: i64, admin: bool, disabled: bool, token_limit: Option<i64>, groups: &[i64]) -> Result<bool> {
        let _alone = self.admins.lock().await;
        self.turn(async |db| {
            let t = db.begin().await?;
            if !(admin && !disabled) && !other_admin(&t, id).await? { return Ok(false) }
            if run(&t, update("users").value("admin", admin).value("disabled", disabled).value("token_limit", token_limit).and_where(is("id", id))).await? == 0 { return Ok(false) }
            if disabled { run(&t, delete("sessions").and_where(is("user_id", id))).await?; }
            run(&t, delete("group_members").and_where(is("user_id", id))).await?;
            let known: BTreeSet<i64> = list(&t, select("groups", ["id"]).and_where(Expr::col("id").is_in(groups.iter().copied())).and_where(Expr::col("id").ne(EVERYONE)), |r| get(r, 0)).await?.into_iter().collect();
            for g in known { run(&t, &insert("group_members", ["group_id", "user_id"], [v(g), v(id)])).await?; }
            t.commit().await?;
            Ok(true)
        }).await
    }

    pub async fn delete_user(&self, id: i64) -> Result<bool> { self.delete_user_by(id, DELETE).await }

    /// Deletes the chats first, a batch in each turn. All at once, a long history ran out of SQLite's memory, and before
    /// that kept every other request waiting. If it fails halfway, some chats are gone and the user is still there;
    /// deleting again finishes it.
    pub(super) async fn delete_user_by(&self, id: i64, mut pace: Pace) -> Result<bool> {
        let _alone = self.admins.lock().await;
        if !self.turn(async |db| other_admin(db, id).await).await? { return Ok(false) }
        while self.delete_chats(is("user_id", id), &mut pace).await? {}
        self.turn(async |db| {
            let t = db.begin().await?;
            if !other_admin(&t, id).await? { return Ok(false) }
            run(&t, update("files").value("loose", 0i64).and_where(is("user_id", id))).await?;
            let done = run(&t, delete("users").and_where(is("id", id))).await? == 1;
            t.commit().await?;
            Ok(done)
        }).await
    }

    /// Changes a password and signs the user out everywhere. `by_admin` if the user didn't type the old one.
    pub async fn set_password(&self, id: i64, hash: &str, by_admin: bool) -> Result<bool> {
        self.turn(async |db| {
            let t = db.begin().await?;
            if by_admin { forget_strangers(&t, id).await?; }
            let n = run(&t, update("users").value("password", hash).and_where(is("id", id))).await?;
            run(&t, delete("sessions").and_where(is("user_id", id))).await?;
            t.commit().await?;
            Ok(n == 1)
        }).await
    }

    pub async fn password_of(&self, email: &str) -> Result<Option<(i64, String)>> { self.turn(async |db| {
        one(db, select("users", ["id", "password"]).and_where(is("email", email)).and_where(is("disabled", false)), |r| Ok((get(r, 0)?, get(r, 1)?))).await }).await }

    pub async fn create_session(&self, token_hash: &str, user: i64, expires: i64) -> Result<()> {
        self.turn(async |db| {
            run(db, delete("sessions").and_where(Expr::col("expires").lte(now()))).await?;
            run(db, &insert("sessions", ["token_hash", "user_id", "expires"], [v(token_hash), v(user), v(expires)])).await?;
            Ok(())
        }).await
    }

    pub async fn session_user(&self, token_hash: &str, at: i64) -> Result<Option<User>> {
        self.turn(async |db| {
            one(db, Query::select().columns(["id", "email", "admin"].map(|c| ("users", c))).from("sessions").inner_join("users", Expr::col(("users", "id")).equals(("sessions", "user_id")))
                .and_where(is(("sessions", "token_hash"), token_hash)).and_where(Expr::col(("sessions", "expires")).gt(at)).and_where(is(("users", "disabled"), false)),
                |r| Ok(User { id: get(r, 0)?, email: get(r, 1)?, admin: get(r, 2)? })).await
        }).await
    }

    pub async fn delete_session(&self, token_hash: &str) -> Result<()> { self.turn(async |db| { run(db, delete("sessions").and_where(is("token_hash", token_hash))).await?; Ok(()) }).await }

    // Email addresses, two-factor sign-in and passkeys

    /// The enabled user with this address.
    pub async fn user_by_email(&self, email: &str) -> Result<Option<i64>> { self.turn(async |db| { one(db, select("users", ["id"]).and_where(is("email", email)).and_where(is("disabled", false)), |r| get(r, 0)).await }).await }

    pub async fn auth_of(&self, user: i64) -> Result<Option<Auth>> {
        self.turn(async |db| {
            one(db, select("users", ["email", "unverified", "totp", "totp_step", "second_fails", "second_wait"]).and_where(is("id", user)).and_where(is("disabled", false)),
                |r| Ok(Auth { email: get(r, 0)?, unverified: get(r, 1)?, totp: get(r, 2)?, totp_step: get(r, 3)?, second_fails: get(r, 4)?, second_wait: get(r, 5)? })).await
        }).await
    }

    /// The address was shown to belong to the user, by a link in an email.
    pub async fn email_verified(&self, user: i64) -> Result<bool> {
        self.turn(async |db| { Ok(run(db, update("users").value("unverified", false).value("vouched", true).and_where(is("id", user)).and_where(is("disabled", false))).await? == 1) }).await
    }

    /// A new password by a link in an email, which also shows that the address is the user's. Signs the user out everywhere.
    pub async fn reset_password(&self, user: i64, hash: &str) -> Result<bool> {
        self.turn(async |db| {
            let t = db.begin().await?;
            if !any(&t, select("users", ["id"]).and_where(is("id", user)).and_where(is("disabled", false))).await? { return Ok(false) }
            forget_strangers(&t, user).await?;
            let n = run(&t, update("users").value("password", hash).value("unverified", false).value("vouched", true).and_where(is("id", user)).and_where(is("disabled", false))).await?;
            run(&t, delete("sessions").and_where(is("user_id", user))).await?;
            run(&t, delete("tickets").and_where(is("user_id", user)).and_where(Expr::col("kind").is_in(["reset", "verify", "second"]))).await?;
            t.commit().await?;
            Ok(n == 1)
        }).await
    }

    /// The secret of an authenticator app that is being set up, in hex; empty if none.
    pub async fn totp_new(&self, user: i64) -> Result<String> { self.turn(async |db| { Ok(one(db, select("users", ["totp_new"]).and_where(is("id", user)), |r| get(r, 0)).await?.unwrap_or_default()) }).await }

    pub async fn set_totp_new(&self, user: i64, secret: &str) -> Result<()> { self.turn(async |db| { run(db, update("users").value("totp_new", secret).and_where(is("id", user))).await?; Ok(()) }).await }

    /// Turns two-factor sign-in on with the app being set up, if its secret is still `secret`, and new backup codes.
    pub async fn totp_on(&self, user: i64, secret: &str, step: i64, codes: &[String]) -> Result<bool> {
        self.turn(async |db| {
            let t = db.begin().await?;
            if run(&t, update("users").value("totp", secret).value("totp_new", "").value("totp_step", step).value("second_fails", 0i64).value("second_wait", 0i64)
                .and_where(is("id", user)).and_where(is("totp_new", secret))).await? != 1 { return Ok(false) }
            put_codes(&t, user, codes).await?;
            t.commit().await?;
            Ok(true)
        }).await
    }

    /// Turns two-factor sign-in off, also when an admin does it for a user who lost their phone. Passkeys stay.
    pub async fn totp_off(&self, user: i64) -> Result<bool> {
        self.turn(async |db| {
            let t = db.begin().await?;
            let n = run(&t, update("users").value("totp", "").value("totp_new", "").value("totp_step", 0i64).value("second_fails", 0i64).value("second_wait", 0i64).and_where(is("id", user))).await?;
            run(&t, delete("backup_codes").and_where(is("user_id", user))).await?;
            t.commit().await?;
            Ok(n == 1)
        }).await
    }

    /// Notes that the code of time step `step` was used, unless that or a later one already was: then `false`.
    pub async fn totp_used(&self, user: i64, step: i64) -> Result<bool> {
        self.turn(async |db| { Ok(run(db, update("users").value("totp_step", step).and_where(is("id", user)).and_where(Expr::col("totp_step").lt(step))).await? == 1) }).await
    }

    /// New backup codes in place of the old ones, only while two-factor sign-in is on.
    pub async fn set_backup_codes(&self, user: i64, codes: &[String]) -> Result<bool> {
        self.turn(async |db| {
            let t = db.begin().await?;
            if !any(&t, select("users", ["id"]).and_where(is("id", user)).and_where(Expr::col("totp").ne(""))).await? { return Ok(false) }
            put_codes(&t, user, codes).await?;
            t.commit().await?;
            Ok(true)
        }).await
    }

    /// Uses up a backup code; `false` if the user has no such code.
    pub async fn use_backup_code(&self, user: i64, hash: &str) -> Result<bool> {
        self.turn(async |db| { Ok(run(db, delete("backup_codes").and_where(is("user_id", user)).and_where(is("hash", hash))).await? == 1) }).await
    }

    pub async fn backup_codes_left(&self, user: i64) -> Result<i64> {
        self.turn(async |db| { Ok(one(db, Query::select().expr(Expr::col("hash").count()).from("backup_codes").and_where(is("user_id", user)), |r| get(r, 0)).await?.unwrap_or(0)) }).await
    }

    /// One more wrong code in the second step. Every `every` of them in a row close it for `wait` seconds.
    pub async fn second_failed(&self, user: i64, every: i64, wait: i64) -> Result<()> {
        self.turn(async |db| {
            run(db, update("users").value("second_fails", Expr::col("second_fails").add(1)).and_where(is("id", user))).await?;
            let fails: i64 = one(db, select("users", ["second_fails"]).and_where(is("id", user)), |r| get(r, 0)).await?.unwrap_or(0);
            if fails > 0 && fails % every == 0 { run(db, update("users").value("second_wait", now() + wait).and_where(is("id", user))).await?; }
            Ok(())
        }).await
    }

    pub async fn second_passed(&self, user: i64) -> Result<()> {
        self.turn(async |db| { run(db, update("users").value("second_fails", 0i64).value("second_wait", 0i64).and_where(is("id", user)).and_where(Expr::col("second_fails").ne(0i64))).await?; Ok(()) }).await
    }

    /// Until when passwords for `who` aren't checked; in the past if they are.
    pub async fn password_wait(&self, who: &str) -> Result<i64> {
        self.turn(async |db| { Ok(one(db, select("password_fails", ["closed_until"]).and_where(is("who", who)), |r| get(r, 0)).await?.unwrap_or(0)) }).await
    }

    /// One more wrong password for `who`. The first `free` in a row cost nothing more; from then on each one closes it for
    /// `first` seconds, twice as long each time, up to `most`. Returns until when it is closed, 0 if it isn't. A day without
    /// wrong passwords starts over.
    pub async fn password_failed(&self, who: &str, free: i64, first: i64, most: i64) -> Result<i64> {
        self.turn(async |db| {
            let at = now();
            run(db, delete("password_fails").and_where(Expr::col("failed_at").lt(at - 86_400))).await?;
            run(db, insert("password_fails", ["who", "fails", "closed_until", "failed_at"], [v(who), v(1i64), v(0i64), v(at)])
                .on_conflict(OnConflict::column("who").value("fails", Expr::col(("password_fails", "fails")).add(1)).value("failed_at", Expr::val(at)).to_owned())).await?;
            let fails: i64 = one(db, select("password_fails", ["fails"]).and_where(is("who", who)), |r| get(r, 0)).await?.unwrap_or(1);
            if fails < free { return Ok(0) }
            let until = at + std::cmp::min(first.saturating_mul(1 << std::cmp::min(fails - free, 30)), most);
            run(db, update("password_fails").value("closed_until", until).and_where(is("who", who))).await?;
            Ok(until)
        }).await
    }

    /// The right password, or a new one by email: the count starts over.
    pub async fn password_passed(&self, who: &str) -> Result<()> { self.turn(async |db| { run(db, delete("password_fails").and_where(is("who", who))).await?; Ok(()) }).await }

    /// Keeps a proof that works once until `expires`. Proofs whose time is over go away.
    pub async fn add_ticket(&self, hash: &str, kind: &str, user: Option<i64>, data: &str, expires: i64) -> Result<()> {
        self.turn(async |db| {
            run(db, delete("tickets").and_where(Expr::col("expires").lte(now()))).await?;
            run(db, &insert("tickets", ["hash", "kind", "user_id", "data", "tries", "expires"], [v(hash), v(kind), v(user), v(data), v(0i64), v(expires)])).await?;
            Ok(())
        }).await
    }

    /// How many proofs of a kind are still open, of a user or of nobody.
    pub async fn open_tickets(&self, kind: &str, user: Option<i64>) -> Result<i64> {
        self.turn(async |db| {
            let whose = match user { Some(u) => is("user_id", u), None => Expr::col("user_id").is_null() };
            Ok(one(db, Query::select().expr(Expr::col("hash").count()).from("tickets").and_where(is("kind", kind)).and_where(whose).and_where(Expr::col("expires").gt(now())), |r| get(r, 0)).await?.unwrap_or(0))
        }).await
    }

    /// A proof that is still good, without using it up.
    pub async fn ticket(&self, hash: &str, kind: &str) -> Result<Option<Ticket>> {
        self.turn(async |db| {
            one(db, select("tickets", ["user_id", "data", "tries"]).and_where(is("hash", hash)).and_where(is("kind", kind)).and_where(Expr::col("expires").gt(now())),
                |r| Ok(Ticket { user: get(r, 0)?, data: get(r, 1)?, tries: get(r, 2)? })).await
        }).await
    }

    /// Uses up a proof. Only one of two at the same time gets it.
    pub async fn take_ticket(&self, hash: &str, kind: &str) -> Result<Option<Ticket>> {
        let Some(t) = self.ticket(hash, kind).await? else { return Ok(None) };
        self.turn(async |db| { Ok((run(db, delete("tickets").and_where(is("hash", hash)).and_where(is("kind", kind))).await? == 1).then_some(t)) }).await
    }

    /// One more wrong guess with a proof; after `most` of them it is gone.
    pub async fn ticket_missed(&self, hash: &str, most: i64) -> Result<()> {
        self.turn(async |db| {
            run(db, update("tickets").value("tries", Expr::col("tries").add(1)).and_where(is("hash", hash))).await?;
            run(db, delete("tickets").and_where(is("hash", hash)).and_where(Expr::col("tries").gte(most))).await?;
            Ok(())
        }).await
    }

    /// How many emails went to `who` since `since`.
    pub async fn mails_since(&self, who: &str, since: i64) -> Result<i64> { self.turn(async |db| { count(db, "sent_mails", is("who", who).and(Expr::col("at").gt(since))).await }).await }

    /// Notes an email for the limits, and forgets those older than a day.
    pub async fn mail_sent(&self, whos: &[&str]) -> Result<()> {
        self.turn(async |db| {
            let at = now();
            run(db, delete("sent_mails").and_where(Expr::col("at").lt(at - 86_400))).await?;
            for w in whos { run(db, &insert("sent_mails", ["who", "at"], [v(*w), v(at)])).await?; }
            Ok(())
        }).await
    }

    /// Returns `None` if the user already has the most passkeys, and `Error::Duplicate` if the credential is known.
    pub async fn add_passkey(&self, user: i64, credential: &str, public_key: &str, sign_count: i64, name: &str) -> Result<Option<i64>> {
        self.turn(async |db| {
            if count(db, "passkeys", is("user_id", user)).await? >= MAX_PASSKEYS { return Ok(None) }
            let hash = crate::auth::token_hash(credential);
            Ok(Some(add(db, "passkeys", ["user_id", "credential_hash", "credential", "public_key", "sign_count", "name", "created", "used"],
                [v(user), v(hash), v(credential), v(public_key), v(sign_count), v(name), v(now()), v(0i64)]).await?))
        }).await
    }

    pub async fn passkeys(&self, user: i64) -> Result<Vec<Passkey>> { self.turn(async |db| { list(db, select("passkeys", PASSKEY).and_where(is("user_id", user)).order_by("id", Order::Asc), passkey).await }).await }

    /// The passkey with this credential id, in base64url, of an enabled user.
    pub async fn passkey_by_credential(&self, credential: &str) -> Result<Option<Passkey>> {
        self.turn(async |db| {
            let k = one(db, select("passkeys", PASSKEY).and_where(is("credential_hash", crate::auth::token_hash(credential))), passkey).await?;
            Ok(match k { Some(k) if k.credential == credential && any(db, select("users", ["id"]).and_where(is("id", k.user_id)).and_where(is("disabled", false))).await? => Some(k), _ => None })
        }).await
    }

    /// Keeps what the passkey counted, unless another sign-in got there first with a higher count.
    pub async fn passkey_used(&self, id: i64, old_count: i64, sign_count: i64) -> Result<bool> {
        self.turn(async |db| { Ok(run(db, update("passkeys").value("sign_count", sign_count).value("used", now()).and_where(is("id", id)).and_where(is("sign_count", old_count))).await? == 1) }).await
    }

    pub async fn rename_passkey(&self, user: i64, id: i64, name: &str) -> Result<bool> {
        self.turn(async |db| { Ok(run(db, update("passkeys").value("name", name).and_where(is("id", id)).and_where(is("user_id", user))).await? == 1) }).await
    }

    pub async fn delete_passkey(&self, user: i64, id: i64) -> Result<bool> { self.turn(async |db| { Ok(run(db, delete("passkeys").and_where(is("id", id)).and_where(is("user_id", user))).await? == 1) }).await }

    // API keys

    /// At most `KEYS` for each user; `None` when there are that many already.
    pub async fn add_api_key(&self, user: i64, name: &str, hash: &str, hint: &str) -> Result<Option<i64>> {
        self.turn(async |db| {
            let t = db.begin().await?;
            if count(&t, "api_keys", is("user_id", user)).await? >= KEYS { return Ok(None) }
            let id = add(&t, "api_keys", ["user_id", "name", "hash", "hint", "created"], [v(user), v(name), v(hash), v(hint), v(now())]).await?;
            t.commit().await?;
            Ok(Some(id))
        }).await
    }

    /// The keys of a user, or with `None` of everyone, newest first, after skipping `skip`.
    pub async fn api_keys(&self, user: Option<i64>, skip: i64) -> Result<Vec<ApiKey>> {
        self.turn(async |db| {
            let mut q = Query::select().columns(["id", "name", "hint", "created", "used"].map(|c| ("api_keys", c))).column(("users", "email")).from("api_keys")
                .inner_join("users", Expr::col(("users", "id")).equals(("api_keys", "user_id"))).take();
            if let Some(u) = user { q.and_where(is(("api_keys", "user_id"), u)); }
            list(db, q.order_by(("api_keys", "id"), Order::Desc).limit(PAGE as u64).offset(std::cmp::max(skip, 0) as u64),
                |r| Ok(ApiKey { id: get(r, 0)?, name: get(r, 1)?, hint: get(r, 2)?, created: get(r, 3)?, used: get(r, 4)?, email: if user.is_none() { Some(get(r, 5)?) } else { None } })).await
        }).await
    }

    /// Only the user's own key, or with `None` anyone's.
    pub async fn delete_api_key(&self, user: Option<i64>, id: i64) -> Result<bool> {
        self.turn(async |db| {
            let mut q = delete("api_keys").and_where(is("id", id)).take();
            if let Some(u) = user { q.and_where(is("user_id", u)); }
            Ok(run(db, &q).await? == 1)
        }).await
    }

    /// Who the key with this hash belongs to, if they may still sign in. Notes when it was used, at most once a minute.
    pub async fn key_user(&self, hash: &str, at: i64) -> Result<Option<User>> {
        self.turn(async |db| {
            let found = one(db, Query::select().columns(["id", "email", "admin"].map(|c| ("users", c))).column(("api_keys", "id")).column(("api_keys", "used")).from("api_keys")
                .inner_join("users", Expr::col(("users", "id")).equals(("api_keys", "user_id"))).and_where(is(("api_keys", "hash"), hash)).and_where(is(("users", "disabled"), false)),
                |r| Ok((User { id: get(r, 0)?, email: get(r, 1)?, admin: get(r, 2)? }, get::<i64>(r, 3)?, get::<Option<i64>>(r, 4)?))).await?;
            let Some((user, key, used)) = found else { return Ok(None) };
            if used.is_none_or(|u| at - u >= 60) { run(db, update("api_keys").value("used", at).and_where(is("id", key))).await?; }
            Ok(Some(user))
        }).await
    }

    // Settings

    pub async fn setting(&self, name: &str) -> Result<Option<String>> { self.turn(async |db| { one(db, select("settings", ["value"]).and_where(is("name", name)), |r| get(r, 0)).await }).await }

    pub async fn set_setting(&self, name: &str, value: &str) -> Result<()> {
        self.turn(async |db| {
            run(db, insert("settings", ["name", "value"], [v(name), v(value)]).on_conflict(OnConflict::column("name").update_column("value").to_owned())).await?;
            Ok(())
        }).await
    }

    // Groups and permissions

    pub async fn groups(&self) -> Result<Vec<Group>> {
        self.turn(async |db| {
            let mut groups = list(db, select("groups", ["id", "name"]).order_by("id", Order::Asc).limit(PAGE as u64), |r| Ok(Group { id: get(r, 0)?, name: get(r, 1)?, grants: Vec::new() })).await?;
            for g in &mut groups { g.grants = list(db, select("grants", ["what"]).and_where(is("group_id", g.id)).order_by("what", Order::Asc), |r| get(r, 0)).await? }
            Ok(groups)
        }).await
    }

    pub async fn create_group(&self, name: &str) -> Result<i64> { self.turn(async |db| { add(db, "groups", ["name"], [v(name)]).await }).await }

    pub async fn update_group(&self, id: i64, name: &str, grants: &[String]) -> Result<bool> {
        self.turn(async |db| {
            let t = db.begin().await?;
            if run(&t, update("groups").value("name", name).and_where(is("id", id))).await? == 0 { return Ok(false) }
            run(&t, delete("grants").and_where(is("group_id", id))).await?;
            for w in grants.iter().collect::<BTreeSet<_>>() { run(&t, &insert("grants", ["group_id", "what"], [v(id), v(w.as_str())])).await?; }
            t.commit().await?;
            Ok(true)
        }).await
    }

    pub async fn delete_group(&self, id: i64) -> Result<bool> { self.turn(async |db| { Ok(id != EVERYONE && run(db, delete("groups").and_where(is("id", id))).await? == 1) }).await }

    /// Whether one of the user's groups allows something. Admins may do everything; callers check that.
    pub async fn may(&self, user: i64, what: &str) -> Result<bool> { self.turn(async |db| { any(db, select("grants", ["what"]).and_where(is("what", what)).cond_where(granted(user))).await }).await }

    pub async fn grants_of(&self, user: i64) -> Result<Vec<String>> { self.turn(async |db| { list(db, select("grants", ["what"]).distinct().cond_where(granted(user)).order_by("what", Order::Asc), |r| get(r, 0)).await }).await }

    // Tokens

    pub async fn add_tokens(&self, user: i64, month: i64, tokens: i64) -> Result<()> {
        self.turn(async |db| {
            run(db, insert("token_usage", ["user_id", "month", "tokens"], [v(user), v(month), v(tokens)])
                .on_conflict(OnConflict::columns(["user_id", "month"]).value("tokens", Expr::col(("token_usage", "tokens")).add(tokens)).to_owned())).await?;
            Ok(())
        }).await
    }

    /// Tokens used in a month, and the user's own limit.
    pub async fn tokens(&self, user: i64, month: i64) -> Result<(i64, Option<i64>)> {
        self.turn(async |db| {
            let used = one(db, select("token_usage", ["tokens"]).and_where(is("user_id", user)).and_where(is("month", month)), |r| get(r, 0)).await?.unwrap_or(0);
            Ok((used, one(db, select("users", ["token_limit"]).and_where(is("id", user)), |r| get(r, 0)).await?.flatten()))
        }).await
    }

    // LLM servers

    pub async fn servers(&self) -> Result<Vec<Server>> { self.turn(async |db| { list(db, select("llm_servers", SERVER).order_by("id", Order::Asc).limit(PAGE as u64), server).await }).await }

    pub async fn server(&self, id: i64) -> Result<Option<Server>> { self.turn(async |db| { one(db, select("llm_servers", SERVER).and_where(is("id", id)), server).await }).await }

    /// Adds a server that everyone may use.
    pub async fn add_server(&self, s: &Server) -> Result<i64> {
        self.turn(async |db| {
            let t = db.begin().await?;
            let id = add(&t, "llm_servers", ["name", "kind", "base_url", "api_key", "program"], [v(s.name.as_str()), v(s.kind.as_str()), v(s.base_url.as_str()), v(s.api_key.as_str()), v(s.program.as_str())]).await?;
            run(&t, &insert("grants", ["group_id", "what"], [v(EVERYONE), v(format!("server:{id}"))])).await?;
            t.commit().await?;
            Ok(id)
        }).await
    }

    /// Changes a server. With `keep`, the stored key stays as it is. Keys of users are only for the address they were entered for.
    pub async fn update_server(&self, s: &Server, keep: bool) -> Result<bool> {
        self.turn(async |db| {
            let same = any(db, select("llm_servers", ["id"]).and_where(is("id", s.id)).and_where(is("kind", s.kind.as_str())).and_where(is("base_url", s.base_url.as_str()))).await?;
            if !same && any(db, select("user_keys", ["user_id"]).and_where(is("server_id", s.id))).await? { run(db, delete("user_keys").and_where(is("server_id", s.id))).await?; }
            let mut q = update("llm_servers").value("name", s.name.as_str()).value("kind", s.kind.as_str()).value("base_url", s.base_url.as_str()).value("default_model", s.default_model.as_deref()).value("program", s.program.as_str()).and_where(is("id", s.id)).take();
            if !keep { q.value("api_key", s.api_key.as_str()); }
            Ok(run(db, &q).await? == 1)
        }).await
    }

    pub async fn delete_server(&self, id: i64) -> Result<bool> {
        self.turn(async |db| { run(db, update("chats").value("writer_server", None::<i64>).and_where(is("writer_server", id))).await }).await?;
        self.delete_with_grants("llm_servers", id, format!("server:{id}")).await
    }

    /// The user's own key for a server where everyone brings one.
    pub async fn user_key(&self, server: i64, user: i64) -> Result<Option<String>> {
        self.turn(async |db| { one(db, select("user_keys", ["secret"]).and_where(is("server_id", server)).and_where(is("user_id", user)), |r| get(r, 0)).await }).await
    }

    /// Saves it; empty deletes it.
    pub async fn set_user_key(&self, server: i64, user: i64, key: &str) -> Result<()> {
        self.turn(async |db| {
            if key.is_empty() { run(db, delete("user_keys").and_where(is("server_id", server)).and_where(is("user_id", user))).await?; return Ok(()) }
            run(db, insert("user_keys", ["server_id", "user_id", "secret"], [v(server), v(user), v(key)]).on_conflict(OnConflict::columns(["server_id", "user_id"]).update_column("secret").to_owned())).await?;
            Ok(())
        }).await
    }

    async fn delete_with_grants(&self, table: &'static str, id: i64, what: String) -> Result<bool> {
        self.turn(async |db| {
            let t = db.begin().await?;
            let n = run(&t, delete(table).and_where(is("id", id))).await?;
            run(&t, delete("grants").and_where(is("what", what))).await?;
            t.commit().await?;
            Ok(n == 1)
        }).await
    }

    pub async fn model_settings(&self, server: i64) -> Result<Vec<ModelSettings>> {
        self.turn(async |db| {
            list(db, select("model_settings", ["model", "context", "vision", "audio", "video", "tools"]).and_where(is("server_id", server)).order_by("model", Order::Asc).limit(PAGE as u64),
                |r| Ok(ModelSettings { model: get(r, 0)?, context: get(r, 1)?, vision: get(r, 2)?, audio: get(r, 3)?, video: get(r, 4)?, tools: get(r, 5)? })).await
        }).await
    }

    /// Saves corrections for one model; if there are none left, the entry goes away.
    pub async fn set_model_settings(&self, server: i64, m: &ModelSettings) -> Result<()> {
        self.turn(async |db| {
            if m.context.is_none() && m.vision.is_none() && m.audio.is_none() && m.video.is_none() && m.tools.is_none() { run(db, delete("model_settings").and_where(is("server_id", server)).and_where(is("model", m.model.as_str()))).await?; return Ok(()) }
            run(db, insert("model_settings", ["server_id", "model", "context", "vision", "audio", "video", "tools"], [v(server), v(m.model.as_str()), v(m.context), v(m.vision), v(m.audio), v(m.video), v(m.tools)])
                .on_conflict(OnConflict::columns(["server_id", "model"]).update_columns(["context", "vision", "audio", "video", "tools"]).to_owned())).await?;
            Ok(())
        }).await
    }

    // Single sign-on

    pub async fn sso_servers(&self) -> Result<Vec<SsoServer>> { self.turn(async |db| { list(db, select("sso_servers", SSO_SERVER).order_by("id", Order::Asc).limit(PAGE as u64), sso_server).await }).await }

    pub async fn sso_server(&self, id: i64) -> Result<Option<SsoServer>> { self.turn(async |db| { one(db, select("sso_servers", SSO_SERVER).and_where(is("id", id)), sso_server).await }).await }

    pub async fn add_sso_server(&self, s: &SsoServer) -> Result<i64> { self.turn(async |db| { add(db, "sso_servers", SSO_FIELDS, sso_values(s)).await }).await }

    /// Forgets who is who if the people are not the `same`.
    pub async fn update_sso_server(&self, s: &SsoServer, same: bool) -> Result<bool> {
        self.turn(async |db| {
            let t = db.begin().await?;
            if !same { run(&t, delete("sso_users").and_where(is("server_id", s.id))).await?; }
            let n = run(&t, Query::update().table("sso_servers").values(SSO_FIELDS.into_iter().zip(sso_values(s))).and_where(is("id", s.id))).await?;
            t.commit().await?;
            Ok(n == 1)
        }).await
    }

    pub async fn delete_sso_server(&self, id: i64) -> Result<bool> { self.turn(async |db| { Ok(run(db, delete("sso_servers").and_where(is("id", id))).await? == 1) }).await }

    pub async fn sso_user(&self, server: i64, subject: &str) -> Result<Option<i64>> { self.turn(async |db| {
        one(db, select("sso_users", ["user_id"]).and_where(is("server_id", server)).and_where(is("subject", subject)), |r| get(r, 0)).await }).await }

    /// From now on, this is how the user is called there.
    pub async fn connect_sso(&self, server: i64, subject: &str, user: i64) -> Result<()> {
        self.turn(async |db| {
            let t = db.begin().await?;
            connect(&t, server, subject, user).await?;
            Ok(t.commit().await?)
        }).await
    }

    /// Creates a user who has no password and signs in there.
    pub async fn join_sso(&self, email: &str, vouched: bool, server: i64, subject: &str) -> Result<i64> {
        self.turn(async |db| {
            let t = db.begin().await?;
            let user = add_user(&t, email, "", false, vouched).await?;
            connect(&t, server, subject, user).await?;
            t.commit().await?;
            Ok(user)
        }).await
    }

    pub async fn disconnect_sso(&self, server: i64, user: i64) -> Result<bool> { self.turn(async |db| { Ok(run(db, delete("sso_users").and_where(is("server_id", server)).and_where(is("user_id", user))).await? > 0) }).await }

    /// Whether somebody has a password, and the services they are connected with.
    pub async fn ways_in(&self, user: i64) -> Result<(bool, Vec<i64>)> {
        self.turn(async |db| {
            let password = one(db, select("users", ["password"]).and_where(is("id", user)), |r| get::<String>(r, 0)).await?.is_some_and(|p| !p.is_empty());
            Ok((password, list(db, select("sso_users", ["server_id"]).and_where(is("user_id", user)).order_by("server_id", Order::Asc), |r| get(r, 0)).await?))
        }).await
    }

    /// Who has this address, and whether it is certainly theirs.
    pub async fn owner(&self, email: &str) -> Result<Option<(i64, bool)>> { self.turn(async |db| { one(db, select("users", ["id", "vouched"]).and_where(is("email", email)), |r| Ok((get(r, 0)?, get(r, 1)?))).await }).await }

    pub async fn enabled(&self, user: i64) -> Result<bool> { self.turn(async |db| { any(db, select("users", ["id"]).and_where(is("id", user)).and_where(is("disabled", false))).await }).await }

    // Tool servers

    pub async fn tool_servers(&self) -> Result<Vec<ToolServer>> { self.turn(async |db| { list(db, select("tool_servers", TOOL_SERVER).order_by("id", Order::Asc).limit(PAGE as u64), tool_server).await }).await }

    pub async fn tool_server(&self, id: i64) -> Result<Option<ToolServer>> { self.turn(async |db| { one(db, select("tool_servers", TOOL_SERVER).and_where(is("id", id)), tool_server).await }).await }

    /// Adds a tool server that everyone may use.
    pub async fn add_tool_server(&self, name: &str, prefix: &str, url: &str, api_key: &str, ask: &str) -> Result<i64> {
        self.turn(async |db| {
            let t = db.begin().await?;
            let id = add(&t, "tool_servers", ["name", "prefix", "url", "api_key", "ask", "protocol", "generation", "checked"], [v(name), v(prefix), v(url), v(api_key), v(ask), v(""), v(0i64), v(0i64)]).await?;
            run(&t, &insert("grants", ["group_id", "what"], [v(EVERYONE), v(format!("tools:{id}"))])).await?;
            t.commit().await?;
            Ok(id)
        }).await
    }

    pub async fn update_tool_server(&self, id: i64, name: &str, prefix: &str, url: &str, api_key: &str, ask: &str) -> Result<bool> { self.turn(async |db| {
        Ok(run(db, update("tool_servers").value("name", name).value("prefix", prefix).value("url", url).value("api_key", api_key).value("ask", ask).and_where(is("id", id))).await? == 1) }).await }

    pub async fn delete_tool_server(&self, id: i64) -> Result<bool> { self.delete_with_grants("tool_servers", id, format!("tools:{id}")).await }

    /// Whether the tools were last read before `before`. Only one caller gets a yes, and should read them again.
    pub async fn tools_are_old(&self, server: i64, before: i64) -> Result<bool> { self.turn(async |db| {
        Ok(run(db, update("tool_servers").value("checked", now()).and_where(is("id", server)).and_where(Expr::col("checked").lt(before))).await? == 1) }).await }

    /// Starts a new list of tools under the generation after `current`. The old list stays in use.
    pub async fn start_tools(&self, server: i64, current: i64) -> Result<()> { self.turn(async |db| { run(db, delete("tools").and_where(is("server_id", server)).and_where(Expr::col("generation").ne(current))).await?; Ok(()) }).await }

    pub async fn add_tool(&self, t: &Tool, generation: i64) -> Result<()> {
        self.turn(async |db| {
            run(db, insert("tools", ["server_id", "generation", "name", "alias", "description", "input", "reads"], [v(t.server_id), v(generation), v(t.name.as_str()), v(t.alias.as_str()), v(t.description.as_str()), v(t.input.as_str()), v(t.reads)])
                .on_conflict(OnConflict::columns(["server_id", "generation", "alias"]).do_nothing_on(["id"]).to_owned())).await?;
            Ok(())
        }).await
    }

    /// Replaces the old list with the new one.
    pub async fn finish_tools(&self, server: i64, generation: i64, protocol: &str) -> Result<()> {
        self.turn(async |db| {
            let t = db.begin().await?;
            run(&t, update("tool_servers").value("generation", generation).value("protocol", protocol).value("checked", now()).value("error", None::<String>).and_where(is("id", server))).await?;
            run(&t, delete("tools").and_where(is("server_id", server)).and_where(Expr::col("generation").ne(generation))).await?;
            Ok(t.commit().await?)
        }).await
    }

    pub async fn set_tool_error(&self, server: i64, error: &str) -> Result<()> { self.turn(async |db| { run(db, update("tool_servers").value("error", error).and_where(is("id", server))).await?; Ok(()) }).await }

    /// The next tool of a server after the one with id `after`.
    pub async fn next_tool(&self, server: i64, after: i64) -> Result<Option<Tool>> { self.turn(async |db| {
        one(db, tools().and_where(is(("tools", "server_id"), server)).and_where(Expr::col(("tools", "id")).gt(after)).order_by(("tools", "id"), Order::Asc).limit(1), tool).await }).await }

    pub async fn tool_by_alias(&self, alias: &str) -> Result<Option<Tool>> { self.turn(async |db| { one(db, tools().and_where(is(("tools", "alias"), alias)).limit(1), tool).await }).await }

    /// Names and the beginning of the descriptions of a server's tools, and whether they change nothing.
    pub async fn tool_names(&self, server: i64) -> Result<Vec<(String, String, bool)>> {
        // One at a time, because a description can be long.
        let (mut names, mut after) = (Vec::new(), 0);
        while names.len() < PAGE {
            let Some(t) = self.next_tool(server, after).await? else { break };
            after = t.id;
            names.push((t.name, t.description.chars().take(150).collect(), t.reads));
        }
        Ok(names)
    }

    /// How many tools a server has in its complete list.
    pub async fn count_tools(&self, server: i64) -> Result<i64> { self.turn(async |db| {
        let q = Query::select().expr(Expr::col(("tools", "id")).count()).from("tools")
            .inner_join("tool_servers", Expr::col(("tool_servers", "id")).equals(("tools", "server_id")).and(Expr::col(("tool_servers", "generation")).equals(("tools", "generation"))))
            .and_where(is(("tools", "server_id"), server)).take();
        Ok(one(db, &q, |r| get(r, 0)).await?.unwrap_or(0)) }).await }

    // Rules about asking users before a tool runs

    /// The admin's rule for a tool, and whether the user allows it for themselves. Without a server, it is a tool of the app.
    pub async fn tool_rule(&self, user: i64, server: Option<i64>, name: &str) -> Result<(Option<String>, bool)> { self.turn(async |db| {
        let rows = list(db, select("tool_rules", ["user_id", "rule"]).and_where(is("name", name)).and_where(of_server(server))
            .cond_where(Condition::any().add(Expr::col("user_id").is_null()).add(is("user_id", user))).limit(4), |r| Ok((get::<Option<i64>>(r, 0)?, get::<String>(r, 1)?))).await?;
        Ok((rows.iter().find(|r| r.0.is_none()).map(|r| r.1.clone()), rows.iter().any(|r| r.0.is_some()))) }).await }

    /// The admin's rules for the tools of a server, or of the app: name and rule.
    pub async fn tool_rules(&self, server: Option<i64>) -> Result<Vec<(String, String)>> { self.turn(async |db| {
        list(db, select("tool_rules", ["name", "rule"]).and_where(of_server(server)).and_where(Expr::col("user_id").is_null()).order_by("name", Order::Asc).limit(2 * PAGE as u64), |r| Ok((get(r, 0)?, get(r, 1)?))).await }).await }

    /// The rules for the app's own tools that count for this user: name, rule, and whether it is the user's own.
    pub async fn own_rules(&self, user: i64) -> Result<Vec<(String, String, bool)>> { self.turn(async |db| {
        list(db, select("tool_rules", ["name", "rule", "user_id"]).and_where(Expr::col("server_id").is_null()).cond_where(Condition::any().add(Expr::col("user_id").is_null()).add(is("user_id", user))).limit(2 * PAGE as u64),
            |r| Ok((get(r, 0)?, get(r, 1)?, get::<Option<i64>>(r, 2)?.is_some()))).await }).await }

    /// Sets the admin's rule for a tool. `None` goes back to what the tool's server or the app does by itself.
    pub async fn set_tool_rule(&self, server: Option<i64>, name: &str, rule: Option<&str>) -> Result<()> { self.turn(async |db| {
        let t = db.begin().await?;
        run(&t, delete("tool_rules").and_where(is("name", name)).and_where(of_server(server)).and_where(Expr::col("user_id").is_null())).await?;
        if let Some(r) = rule { run(&t, &insert("tool_rules", ["user_id", "server_id", "name", "rule"], [v(None::<i64>), v(server), v(name), v(r)])).await?; }
        Ok(t.commit().await?) }).await }

    /// The user allows a tool from now on without being asked. `false` if they already allow too many.
    pub async fn allow_tool(&self, user: i64, server: Option<i64>, name: &str) -> Result<bool> { self.turn(async |db| {
        let t = db.begin().await?;
        if any(&t, select("tool_rules", ["id"]).and_where(is("user_id", user)).and_where(is("name", name)).and_where(of_server(server))).await? { return Ok(true) }
        if count(&t, "tool_rules", is("user_id", user)).await? >= PAGE as i64 { return Ok(false) }
        run(&t, &insert("tool_rules", ["user_id", "server_id", "name", "rule"], [v(user), v(server), v(name), v("allow")])).await?;
        t.commit().await?;
        Ok(true) }).await }

    /// What the user allows without being asked: the rule's id, the server and its name, and the tool's name.
    pub async fn allowed_tools(&self, user: i64) -> Result<Vec<(i64, Option<String>, String)>> { self.turn(async |db| {
        let q = Query::select().columns([("tool_rules", "id")]).column(("tool_servers", "name")).column(("tool_rules", "name")).from("tool_rules")
            .left_join("tool_servers", Expr::col(("tool_servers", "id")).equals(("tool_rules", "server_id")))
            .and_where(is(("tool_rules", "user_id"), user)).order_by(("tool_rules", "id"), Order::Asc).limit(PAGE as u64).take();
        list(db, &q, |r| Ok((get(r, 0)?, get(r, 1)?, get(r, 2)?))).await }).await }

    /// Asks the user again about a tool they allowed.
    pub async fn unallow_tool(&self, user: i64, id: i64) -> Result<bool> { self.turn(async |db| { Ok(run(db, delete("tool_rules").and_where(is("id", id)).and_where(is("user_id", user))).await? == 1) }).await }

    // Projects: chats that belong together, with instructions and files for all of them

    /// Their own, and those that others share with them.
    pub async fn projects(&self, user: i64) -> Result<Vec<Project>> { self.turn(async |db| {
        let given = |who: SelectStatement| Expr::col(("projects", "id")).in_subquery(who);
        let q = Query::select().columns(["id", "name", "server_id", "model", "bases", "user_id"].map(|c| ("projects", c))).column(("users", "email")).from("projects")
            .inner_join("users", Expr::col(("users", "id")).equals(("projects", "user_id")))
            .cond_where(Condition::any().add(is(("projects", "user_id"), user)).add(given(select("project_users", ["project_id"]).and_where(is("user_id", user)).take())).add(given(select("project_groups", ["project_id"]).cond_where(granted(user)).take())))
            .order_by(("projects", "name"), Order::Asc).order_by(("projects", "id"), Order::Asc).limit(PAGE as u64).take();
        list(db, &q, |r| Ok(Project { id: get(r, 0)?, name: get(r, 1)?, server_id: get(r, 2)?, model: get(r, 3)?, bases: ids(get(r, 4)?), owner: if get::<i64>(r, 5)? == user { None } else { Some(get(r, 6)?) } })).await }).await }

    pub async fn access(&self, user: i64, project: i64) -> Result<Option<Access>> { self.turn(async |db| access(db, user, project).await).await }

    /// What new chats in it begin with.
    pub async fn set_project_model(&self, id: i64, server: Option<i64>, model: Option<&str>) -> Result<()> { self.turn(async |db| { run(db, update("projects").value("server_id", server).value("model", model).and_where(is("id", id))).await?; Ok(()) }).await }

    pub async fn set_project_bases(&self, id: i64, bases: Option<&[i64]>) -> Result<()> { self.turn(async |db| {
        let all = bases.map(|b| b.iter().map(i64::to_string).collect::<Vec<_>>().join(" "));
        run(db, update("projects").value("bases", all).and_where(is("id", id))).await?; Ok(()) }).await }

    /// The people and the groups that it is shared with.
    pub async fn members(&self, project: i64) -> Result<(Vec<Member>, Vec<Member>)> { self.turn(async |db| {
        let all = async |table: &'static str, id: &'static str, of: &'static str, name: &'static str| {
            let q = Query::select().column((of, "id")).column((of, name)).column((table, "changes")).from(table).inner_join(of, Expr::col((of, "id")).equals((table, id))).and_where(is((table, "project_id"), project)).order_by((of, name), Order::Asc).limit(PAGE as u64).take();
            list(db, &q, |r| Ok(Member { id: get(r, 0)?, name: get(r, 1)?, changes: get(r, 2)? })).await
        };
        Ok((all("project_users", "user_id", "users", "email").await?, all("project_groups", "group_id", "groups", "name").await?)) }).await }

    /// `false` if it is shared with enough.
    pub async fn share_project(&self, project: i64, who: Who, changes: bool) -> Result<bool> { self.turn(async |db| {
        let (table, column, id) = shared_with(who);
        let there = any(db, select(table, [column]).and_where(is("project_id", project)).and_where(is(column, id))).await?;
        if !there && one(db, Query::select().expr(Expr::col(column).count()).from(table).and_where(is("project_id", project)), |r| get::<i64>(r, 0)).await?.unwrap_or(0) >= PAGE as i64 { return Ok(false) }
        run(db, insert(table, ["project_id", column, "changes"], [v(project), v(id), v(changes)]).on_conflict(OnConflict::columns(["project_id", column]).update_column("changes").to_owned())).await?;
        Ok(true) }).await }

    /// `false` if it wasn't shared with them.
    pub async fn unshare_project(&self, project: i64, who: Who) -> Result<bool> { self.turn(async |db| { let (table, column, id) = shared_with(who); Ok(run(db, delete(table).and_where(is("project_id", project)).and_where(is(column, id))).await? == 1) }).await }

    /// The groups someone can share with: their own ones and everyone, and for admins all.
    pub async fn own_groups(&self, user: &User) -> Result<Vec<Group>> { self.turn(async |db| {
        let mut q = select("groups", ["id", "name"]);
        if !user.admin { q.cond_where(Condition::any().add(is("id", EVERYONE)).add(Expr::col("id").in_subquery(groups_of(user.id)))); }
        list(db, q.order_by("id", Order::Asc).limit(PAGE as u64), |r| Ok(Group { id: get(r, 0)?, name: get(r, 1)?, grants: Vec::new() })).await }).await }

    /// Its name and its instructions.
    pub async fn project(&self, user: i64, id: i64) -> Result<Option<(String, String)>> { self.turn(async |db| {
        one(db, select("projects", ["name", "instructions"]).and_where(is("id", id)).and_where(is("user_id", user)), |r| Ok((get(r, 0)?, get(r, 1)?))).await }).await }

    pub async fn create_project(&self, user: i64, name: &str, instructions: &str) -> Result<i64> { self.turn(async |db| { add(db, "projects", ["user_id", "name", "instructions"], [v(user), v(name), v(instructions)]).await }).await }

    /// Without instructions, the old ones stay.
    pub async fn change_project(&self, user: i64, id: i64, name: &str, instructions: Option<&str>) -> Result<bool> { self.turn(async |db| {
        let mut q = update("projects").value("name", name).and_where(is("id", id)).and_where(is("user_id", user)).take();
        if let Some(i) = instructions { q.value("instructions", i); }
        Ok(run(db, &q).await? == 1) }).await }

    /// Its chats stay. Its files are ready for deletion at once.
    pub async fn delete_project(&self, user: i64, id: i64) -> Result<bool> {
        self.turn(async |db| {
            let t = db.begin().await?;
            run(&t, update("files").value("loose", 0i64).and_where(is("project_id", id)).and_where(is("user_id", user))).await?;
            run(&t, delete("memories").and_where(about(user, Some(id)))).await?;
            let done = run(&t, delete("projects").and_where(is("id", id)).and_where(is("user_id", user))).await? == 1;
            t.commit().await?;
            Ok(done)
        }).await
    }

    // Git repositories of projects

    pub async fn repos(&self, user: i64, project: i64) -> Result<Vec<Repo>> { self.turn(async |db| { list(db, &own_repos(user).and_where(is(("repos", "project_id"), project)).take(), repo).await }).await }

    pub async fn repo(&self, user: i64, project: i64, id: &str) -> Result<Option<Repo>> { self.turn(async |db| { one(db, &own_repos(user).and_where(is(("repos", "project_id"), project)).and_where(is(("repos", "id"), id)).take(), repo).await }).await }

    /// Gives it a name that is free in its project, and fails with a code if it can't be added.
    pub async fn add_repo(&self, user: i64, project: i64, r: &Repo, most: usize) -> Result<std::result::Result<String, &'static str>> {
        self.turn(async |db| {
            let t = db.begin().await?;
            if !owns_project(&t, user, project).await? { return Ok(Err("not_found")) }
            let names: Vec<String> = list(&t, select("repos", ["name"]).and_where(is("project_id", project)), |r| get(r, 0)).await?;
            if names.len() >= most { return Ok(Err("too_many")) }
            let free = |n: &String| !names.iter().any(|o| o.eq_ignore_ascii_case(n));
            let name = std::iter::once(r.name.clone()).chain((2..).map(|i| format!("{}-{i}", r.name))).find(free).unwrap_or_default();
            run(&t, &insert("repos", ["id", "project_id", "name", "url", "secret", "at", "head", "dated", "synced", "size", "error"], [v(&r.id), v(project), v(&name), v(&r.url), v(&r.secret), v(""), v(""), v(0i64), v(0i64), v(0i64), v("")])).await?;
            t.commit().await?;
            Ok(Ok(name))
        }).await
    }

    /// How it is right now, unless it was deleted.
    pub async fn repo_now(&self, id: &str) -> Result<Option<Repo>> { self.turn(async |db| { one(db, Query::select().columns(REPO).from("repos").and_where(is("id", id)).and_where(Expr::col("project_id").is_not_null()), repo).await }).await }

    /// Where it is now. `false` if it was deleted meanwhile.
    pub async fn repo_synced(&self, r: &Repo) -> Result<bool> { self.turn(async |db| {
        let q = update("repos").value("at", &r.at).value("head", &r.head).value("dated", r.dated).value("synced", r.synced).value("size", r.size).value("error", &r.error).and_where(is("id", &r.id)).and_where(Expr::col("project_id").is_not_null()).take();
        Ok(run(db, &q).await? == 1 || any(db, select("repos", ["id"]).and_where(is("id", &r.id)).and_where(Expr::col("project_id").is_not_null())).await?) }).await }

    pub async fn set_repo_secret(&self, id: &str, secret: &str) -> Result<()> { self.turn(async |db| { run(db, update("repos").value("secret", secret).and_where(is("id", id))).await?; Ok(()) }).await }

    /// Takes it out of its project, ready for deletion.
    pub async fn drop_repo(&self, id: &str) -> Result<()> { self.turn(async |db| { run(db, update("repos").value("project_id", None::<i64>).and_where(is("id", id))).await?; Ok(()) }).await }

    /// Those that belong to no project any more.
    pub async fn loose_repos(&self) -> Result<Vec<String>> { self.turn(async |db| { list(db, select("repos", ["id"]).and_where(Expr::col("project_id").is_null()).limit(PAGE as u64), |r| get(r, 0)).await }).await }
    pub async fn delete_repo(&self, id: &str) -> Result<()> { self.turn(async |db| { run(db, delete("repos").and_where(is("id", id))).await?; Ok(()) }).await }

    /// Those that were added, but never got here.
    pub async fn new_repos(&self) -> Result<Vec<(i64, String)>> { self.turn(async |db| {
        let q = Query::select().columns([("projects", "user_id"), ("repos", "id")]).from("repos").inner_join("projects", Expr::col(("projects", "id")).equals(("repos", "project_id"))).and_where(is(("repos", "at"), "")).and_where(is(("repos", "error"), "")).limit(PAGE as u64).take();
        list(db, &q, |r| Ok((get(r, 0)?, get(r, 1)?))).await }).await }

    /// Some repository that has to be on disk, to see whether a folder is the right one.
    pub async fn some_repo(&self) -> Result<Option<String>> { self.turn(async |db| { one(db, select("repos", ["id"]).and_where(Expr::col("project_id").is_not_null()).and_where(Expr::col("at").ne("")).limit(1), |r| get(r, 0)).await }).await }

    /// How many bytes all repositories of a user take.
    pub async fn repos_size(&self, user: i64) -> Result<i64> { self.turn(async |db| {
        let q = Query::select().expr(sum(("repos", "size"))).from("repos").inner_join("projects", Expr::col(("projects", "id")).equals(("repos", "project_id"))).and_where(is(("projects", "user_id"), user)).take();
        Ok(one(db, &q, |r| get(r, 0)).await?.unwrap_or(0)) }).await }

    // Chats

    /// A page of chats, newest first, after skipping `skip`.
    pub async fn chats(&self, user: i64, skip: i64) -> Result<Vec<Chat>> { self.turn(async |db| {
        list(db, select("chats", CHAT).and_where(is("user_id", user)).and_where(is("temporary", false)).and_where(Expr::col("beside").is_null()).and_where(Expr::col("holds").is_null()).order_by("updated", Order::Desc).order_by("id", Order::Desc).limit(PAGE as u64).offset(std::cmp::max(skip, 0) as u64), chat).await }).await }

    pub async fn chat(&self, user: i64, id: i64) -> Result<Option<Chat>> { self.turn(async |db| {
        let mut found = one(db, select("chats", CHAT).and_where(is("id", id)).and_where(is("user_id", user)).and_where(Expr::col("holds").is_null()), chat).await?;
        if let Some(c) = &mut found { if let Some(p) = c.project_id { c.home = access(db, user, p).await? } }
        Ok(found) }).await }

    pub async fn create_chat(&self, user: i64, server: Option<i64>, model: Option<&str>, project: Option<i64>, temporary: bool) -> Result<i64> {
        self.turn(async |db| {
            let project = match project { Some(p) if access(db, user, p).await?.is_some() => Some(p), _ => None };
            add(db, "chats", ["user_id", "title", "server_id", "model", "tools_off", "sources", "updated", "project_id", "temporary"], [v(user), v(""), v(server), v(model), v(""), v(0i64), v(now()), v(project), v(temporary)]).await
        }).await
    }

    /// Opens a chat beside another one of the user, to compare models. It begins with all messages up to the newest question.
    /// `None` if there are enough, or if that chat is itself beside another.
    pub async fn add_beside(&self, user: i64, main: &Chat, server: Option<i64>, model: Option<&str>) -> Result<Option<i64>> {
        self.turn(async |db| {
            if main.beside.is_some() || count(db, "chats", is("beside", main.id)).await? >= BESIDE { return Ok(None) }
            let split = question(db, main.id, i64::MAX).await?.unwrap_or(0);
            let (sources, outside) = one(db, select("chats", ["sources", "outside"]).and_where(is("id", main.id)), |r| Ok((get::<i64>(r, 0)?, get::<bool>(r, 1)?))).await?.unwrap_or((0, true));
            Ok(Some(add(db, "chats", ["user_id", "title", "server_id", "model", "tools_off", "effort", "sources", "outside", "updated", "project_id", "temporary", "beside", "split"],
                [v(user), v(main.title.as_str()), v(server), v(model), v(main.tools_off.as_str()), v(main.effort.as_str()), v(sources), v(outside), v(now()), v(main.project_id), v(main.temporary), v(main.id), v(split)]).await?))
        }).await
    }

    /// The chats beside another one, the oldest first.
    pub async fn beside(&self, main: i64) -> Result<Vec<Chat>> { self.turn(async |db| { list(db, select("chats", CHAT).and_where(is("beside", main)).order_by("id", Order::Asc), chat).await }).await }

    /// Ends a comparison: the chat goes on with the messages of `chosen`, which is itself or one beside it, and the others are deleted.
    /// `false` if `chosen` is neither.
    pub async fn keep(&self, main: i64, chosen: i64) -> Result<bool> {
        self.turn(async |db| {
            let t = db.begin().await?;
            if chosen != main {
                let found = one(&t, select("chats", ["split", "server_id", "model", "sources", "outside"]).and_where(is("id", chosen)).and_where(is("beside", main)),
                    |r| Ok((get::<i64>(r, 0)?, get::<Option<i64>>(r, 1)?, get::<Option<String>>(r, 2)?, get::<i64>(r, 3)?, get::<bool>(r, 4)?))).await?;
                let Some((split, server, model, sources, outside)) = found else { return Ok(false) };
                run(&t, delete("messages").and_where(is("chat_id", main)).and_where(Expr::col("id").gt(split))).await?;
                prune(&t, main).await?;
                run(&t, update("messages").value("chat_id", main).and_where(is("chat_id", chosen))).await?;
                // Who has a link sees nothing new until the user shares it.
                run(&t, update("shares").value("upto", split).and_where(is("chat_id", main)).and_where(Expr::col("upto").gt(split))).await?;
                run(&t, update("chats").value("server_id", server).value("model", model).value("sources", sources).value("outside", outside).and_where(is("id", main))).await?;
            }
            run(&t, delete("chats").and_where(is("beside", main))).await?;
            t.commit().await?;
            Ok(true)
        }).await
    }

    pub async fn set_model(&self, user: i64, chat: i64, server: Option<i64>, model: Option<&str>) -> Result<bool> { self.turn(async |db| {
        Ok(run(db, update("chats").value("server_id", server).value("model", model).and_where(is("id", chat)).and_where(is("user_id", user))).await? == 1) }).await }

    pub async fn set_tools_off(&self, user: i64, chat: i64, off: &str) -> Result<bool> { self.turn(async |db| { Ok(run(db, update("chats").value("tools_off", off).and_where(with_beside(chat)).and_where(is("user_id", user))).await? > 0) }).await }

    /// Sets the second model of a chat, or with `None`, takes it away.
    pub async fn set_writer(&self, user: i64, chat: i64, server: Option<i64>, model: Option<&str>, language: &str) -> Result<bool> { self.turn(async |db| {
        Ok(run(db, update("chats").value("writer_server", server).value("writer_model", model).value("language", language).and_where(is("id", chat)).and_where(is("user_id", user))).await? == 1) }).await }

    /// Nobody has rewritten this message, so its draft is all there is.
    pub async fn keep_draft(&self, message: i64) -> Result<()> { self.turn(async |db| {
        let last = async |kind: &str| one(db, select("message_parts", ["seq"]).and_where(is("message_id", message)).and_where(is("kind", kind)).order_by("seq", Order::Desc).limit(1), |r| get::<i64>(r, 0)).await;
        if last("text").await? > last(DRAFT).await? { return Ok(()) }
        run(db, update("message_parts").value("kind", "text").and_where(is("message_id", message)).and_where(is("kind", DRAFT))).await?;
        Ok(()) }).await }

    pub async fn set_effort(&self, user: i64, chat: i64, effort: &str) -> Result<bool> { self.turn(async |db| { Ok(run(db, update("chats").value("effort", effort).and_where(with_beside(chat)).and_where(is("user_id", user))).await? > 0) }).await }

    /// Remembers that something from the web or a tool server was read in this chat.
    pub async fn set_outside(&self, chat: i64) -> Result<()> { self.turn(async |db| { run(db, update("chats").value("outside", true).and_where(is("id", chat))).await?; Ok(()) }).await }

    pub async fn outside(&self, chat: i64) -> Result<bool> { self.turn(async |db| { Ok(one(db, select("chats", ["outside"]).and_where(is("id", chat)), |r| get(r, 0)).await?.unwrap_or(true)) }).await }

    /// Continues the numbers for citing web pages of one chat in another.
    pub async fn copy_sources(&self, from: i64, to: i64) -> Result<()> { self.turn(async |db| {
        let n: i64 = one(db, select("chats", ["sources"]).and_where(is("id", from)), |r| get(r, 0)).await?.unwrap_or(0);
        run(db, update("chats").value("sources", n).and_where(is("id", to))).await?;
        Ok(()) }).await }

    /// Takes the next `n` numbers for citing web pages in a chat, and returns the first.
    pub async fn number_sources(&self, chat: i64, n: i64) -> Result<i64> {
        self.turn(async |db| {
            let t = db.begin().await?;
            run(&t, update("chats").value("sources", Expr::col("sources").add(n)).and_where(is("id", chat))).await?;
            let last: i64 = one(&t, select("chats", ["sources"]).and_where(is("id", chat)), |r| get(r, 0)).await?.unwrap_or(n);
            t.commit().await?;
            Ok(last - n + 1)
        }).await
    }

    /// Sets title and project. `false` if the chat isn't the user's, or if they may not work in the project.
    pub async fn organize_chat(&self, user: i64, chat: i64, title: &str, project: Option<i64>) -> Result<bool> {
        self.turn(async |db| {
            if let Some(p) = project { if access(db, user, p).await?.is_none() { return Ok(false) } }
            // `titled` comes first: MySQL compares with what was already set.
            Ok(run(db, update("chats").value("titled", Expr::col("titled").or(Expr::col("title").ne(title))).value("title", title).value("project_id", project).and_where(with_beside(chat)).and_where(is("user_id", user))).await? > 0)
        }).await
    }

    /// Sets a title that an LLM wrote, unless the user was faster.
    pub async fn auto_title(&self, chat: i64, title: &str) -> Result<bool> { self.turn(async |db| { Ok(run(db, update("chats").value("title", title).value("titled", true).and_where(is("id", chat)).and_where(is("titled", false))).await? == 1) }).await }

    /// Some temporary chats that nobody used since `before`, each with its user.
    pub async fn old_temporary(&self, before: i64) -> Result<Vec<(i64, i64)>> { self.turn(async |db| {
        list(db, select("chats", ["user_id", "id"]).and_where(is("temporary", true)).and_where(Expr::col("beside").is_null()).and_where(Expr::col("holds").is_null()).and_where(Expr::col("updated").lt(before)).limit(PAGE as u64), |r| Ok((get(r, 0)?, get(r, 1)?))).await }).await }

    pub async fn delete_chat(&self, user: i64, id: i64) -> Result<bool> { self.turn(async |db| {
        let t = db.begin().await?;
        let done = run(&t, delete("chats").and_where(is("id", id)).and_where(is("user_id", user))).await? == 1;
        // Its hidden versions go with it.
        if done { run(&t, delete("chats").and_where(is("holds", id))).await?; }
        t.commit().await?;
        Ok(done) }).await }

    /// Deletes a batch of the chats that `which` picks, with everything in them. `true` if there may be more.
    async fn delete_chats(&self, which: Expr, pace: &mut Pace) -> Result<bool> {
        let (more, took) = self.turn(async |db| {
            let started = Instant::now();
            // MySQL can't delete from a table that it reads in the same statement.
            let some: Vec<i64> = list(db, select("chats", ["id"]).and_where(which).limit(pace.size), |r| get(r, 0)).await?;
            if !some.is_empty() { run(db, delete("chats").and_where(Expr::col("id").is_in(some.iter().copied()))).await?; }
            Ok((some.len() as u64 == pace.size, started.elapsed()))
        }).await?;
        pace.took(took);
        Ok(more)
    }

    /// Chats whose messages contain all words, the newest first. `None` if `gone` finished first: then nobody wants the answer.
    pub async fn search(&self, user: i64, text: &str, gone: impl Future<Output = ()>) -> Result<Option<Vec<Hit>>> { self.search_by(user, text, gone, SEARCH).await }

    pub(super) async fn search_by(&self, user: i64, text: &str, gone: impl Future<Output = ()>, mut pace: Pace) -> Result<Option<Vec<Hit>>> {
        let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).take(10).collect();
        if words.is_empty() { return Ok(Some(Vec::new())) }
        let has = contains(&words, self.db.get_database_backend() == DbBackend::Sqlite);
        let found = || Query::select().from("messages").inner_join("message_parts", Expr::col(("message_parts", "message_id")).equals(("messages", "id"))).cond_where(has.clone()).take();
        let mut gone = pin!(gone);
        // A rare word means reading the whole history, which can take seconds. So it goes through the chats from the newest
        // to the oldest, one batch per turn, and other requests get their turns in between. It stops after 20, and nothing
        // has to be sorted, which a long history would need a lot of memory for.
        let (mut chats, mut before) = (Vec::new(), None);
        loop {
            let want = 20 - chats.len() as u64;
            let Some((some, next, took)) = self.turn_unless(&mut gone, async |db| {
                let started = Instant::now();
                let mine = || { let mut q = Query::select().from("chats").and_where(is("user_id", user)).take(); if let Some(b) = before { q.cond_where(after(b)); } q };
                // The oldest chat of this batch. Without one, this is the last batch.
                let last = one(db, mine().columns(["updated", "id"]).order_by("updated", Order::Desc).order_by("id", Order::Desc).limit(1).offset(pace.size - 1), |r| Ok((get::<i64>(r, 0)?, get::<i64>(r, 1)?))).await?;
                let inside = found().expr(v(1i64)).and_where(Expr::col(("messages", "chat_id")).equals(("chats", "id"))).take();
                let mut q = mine().columns(["id", "title"]).and_where(is("temporary", false)).and_where(Expr::col("beside").is_null()).and_where(Expr::col("holds").is_null()).and_where(Expr::exists(inside)).take();
                if let Some((updated, id)) = last { q.and_where(Expr::col("updated").gte(updated)).cond_where(Condition::any().add(Expr::col("updated").gt(updated)).add(Expr::col("id").gte(id))); }
                let some = list(db, q.order_by("updated", Order::Desc).order_by("id", Order::Desc).limit(want), |r| Ok((get::<i64>(r, 0)?, get::<String>(r, 1)?))).await?;
                Ok((some, last, started.elapsed()))
            }).await? else { return Ok(None) };
            chats.extend(some);
            match next { Some(n) if chats.len() < 20 => before = Some(n), _ => break }
            pace.took(took);
        }
        let mut hits = Vec::new();
        for (chat_id, title) in chats {
            let newest = found().column(("message_parts", "body")).and_where(is(("messages", "chat_id"), chat_id)).order_by(("messages", "id"), Order::Desc).order_by(("message_parts", "seq"), Order::Asc).limit(1).take();
            let Some(body) = self.turn_unless(&mut gone, async |db| one(db, &newest, |r| get::<String>(r, 0)).await).await? else { return Ok(None) };
            hits.extend(body.map(|b| Hit { chat_id, title, text: around(&b, &words) }));
        }
        Ok(Some(hits))
    }

    // Prompts

    /// The user's own prompts and those for everyone, or the same of skills.
    pub async fn prompts(&self, user: i64, skills: bool) -> Result<Vec<Prompt>> { self.turn(async |db| {
        let kind = if skills { Expr::col("description").is_not_null() } else { Expr::col("description").is_null() };
        list(db, select("prompts", ["id", "name", "user_id", "description"]).cond_where(own_prompts(user, true)).and_where(kind).order_by("name", Order::Asc).order_by("id", Order::Asc).limit(2 * PAGE as u64),
            |r| Ok(Prompt { id: get(r, 0)?, name: get(r, 1)?, everyone: get::<Option<i64>>(r, 2)?.is_none(), description: get(r, 3)? })).await }).await }

    pub async fn prompt_text(&self, user: i64, id: i64) -> Result<Option<String>> { self.turn(async |db| { one(db, select("prompts", ["text"]).and_where(is("id", id)).cond_where(own_prompts(user, true)), |r| get(r, 0)).await }).await }

    /// The text of a skill. The user's own wins over one for everyone.
    pub async fn skill(&self, user: i64, name: &str) -> Result<Option<String>> { self.turn(async |db| {
        one(db, select("prompts", ["text"]).and_where(is("name", name)).and_where(Expr::col("description").is_not_null()).cond_where(own_prompts(user, true)).order_by_expr(Expr::col("user_id").is_null(), Order::Asc).limit(1), |r| get(r, 0)).await }).await }

    pub async fn has_skills(&self, user: i64) -> Result<bool> { self.turn(async |db| { any(db, select("prompts", ["id"]).and_where(Expr::col("description").is_not_null()).cond_where(own_prompts(user, true))).await }).await }

    pub async fn add_prompt(&self, owner: Option<i64>, name: &str, description: Option<&str>, text: &str) -> Result<i64> { self.turn(async |db| {
        add(db, "prompts", ["user_id", "name", "description", "text"], [v(owner), v(name), v(description), v(text)]).await }).await }

    /// `owner` is who it belongs to from now on; `None` is everyone.
    pub async fn update_prompt(&self, user: &User, id: i64, owner: Option<i64>, name: &str, description: Option<&str>, text: &str) -> Result<bool> { self.turn(async |db| {
        Ok(run(db, update("prompts").value("user_id", owner).value("name", name).value("description", description).value("text", text).and_where(is("id", id)).cond_where(own_prompts(user.id, user.admin))).await? == 1) }).await }

    pub async fn delete_prompt(&self, user: &User, id: i64) -> Result<bool> { self.turn(async |db| { Ok(run(db, delete("prompts").and_where(is("id", id)).cond_where(own_prompts(user.id, user.admin))).await? == 1) }).await }

    // Memory

    pub async fn remembers(&self, user: i64) -> Result<bool> { self.turn(async |db| { Ok(one(db, select("users", ["memory"]).and_where(is("id", user)), |r| get(r, 0)).await?.unwrap_or(false)) }).await }

    pub async fn set_remembers(&self, user: i64, on: bool) -> Result<()> { self.turn(async |db| { run(db, update("users").value("memory", on).and_where(is("id", user))).await?; Ok(()) }).await }

    /// The newest first.
    pub async fn memories(&self, user: i64, project: Option<i64>) -> Result<Vec<Memory>> { self.turn(async |db| {
        list(db, select("memories", ["id", "text"]).and_where(about(user, project)).order_by("id", Order::Desc).limit(PAGE as u64), |r| Ok(Memory { id: get(r, 0)?, text: get(r, 1)? })).await }).await }

    pub async fn add_memory(&self, user: i64, project: Option<i64>, text: &str) -> Result<i64> { self.turn(async |db| { add(db, "memories", ["user_id", "project_id", "text"], [v(user), v(project), v(text)]).await }).await }

    pub async fn update_memory(&self, user: i64, project: Option<i64>, id: i64, text: &str) -> Result<bool> { self.turn(async |db| { Ok(run(db, update("memories").value("text", text).and_where(is("id", id)).and_where(about(user, project))).await? == 1) }).await }

    /// Without an id, all of them.
    pub async fn forget(&self, user: i64, project: Option<i64>, id: Option<i64>) -> Result<bool> { self.turn(async |db| {
        let mut q = delete("memories").and_where(about(user, project)).take();
        if let Some(i) = id { q.and_where(is("id", i)); }
        Ok(run(db, &q).await? > 0) }).await }

    // Tasks

    /// Open tasks come first, and of these, the ones that are due soon.
    pub async fn tasks(&self, user: i64, done: bool) -> Result<Vec<Task>> { self.turn(async |db| {
        let mut q = select("tasks", ["id", "title", "notes", "due", "done"]);
        q.and_where(is("user_id", user));
        if !done { q.and_where(is("done", false)); }
        list(db, q.order_by("done", Order::Asc).order_by_expr(Expr::col("due").is_null(), Order::Asc).order_by("due", Order::Asc).order_by("id", Order::Desc).limit(PAGE as u64), |r| Ok(Task { id: get(r, 0)?, title: get(r, 1)?, notes: get(r, 2)?, due: get(r, 3)?, done: get(r, 4)? })).await }).await }

    pub async fn task(&self, user: i64, id: i64) -> Result<Option<Task>> { self.turn(async |db| {
        one(db, select("tasks", ["id", "title", "notes", "due", "done"]).and_where(is("user_id", user)).and_where(is("id", id)), |r| Ok(Task { id: get(r, 0)?, title: get(r, 1)?, notes: get(r, 2)?, due: get(r, 3)?, done: get(r, 4)? })).await }).await }

    /// Adds a task, or changes the one with its id. 0 is a new one.
    pub async fn save_task(&self, user: i64, t: &Task) -> Result<Option<i64>> { self.turn(async |db| {
        if t.id == 0 { return add(db, "tasks", ["user_id", "title", "notes", "due", "done"], [v(user), v(t.title.as_str()), v(t.notes.as_str()), v(t.due.as_deref()), v(t.done)]).await.map(Some) }
        let q = update("tasks").value("title", t.title.as_str()).value("notes", t.notes.as_str()).value("due", t.due.as_deref()).value("done", t.done).and_where(is("id", t.id)).and_where(is("user_id", user)).take();
        Ok((run(db, &q).await? == 1).then_some(t.id)) }).await }

    pub async fn delete_done_tasks(&self, user: i64) -> Result<()> { self.turn(async |db| { run(db, delete("tasks").and_where(is("user_id", user)).and_where(is("done", true))).await?; Ok(()) }).await }

    pub async fn delete_task(&self, user: i64, id: i64) -> Result<bool> { self.turn(async |db| { Ok(run(db, delete("tasks").and_where(is("id", id)).and_where(is("user_id", user))).await? == 1) }).await }

    // Calendars

    /// The name of the user's time zone, or nothing if no browser has said it yet.
    pub async fn zone(&self, user: i64) -> Result<String> { Ok(self.turn(async |db| { one(db, select("users", ["zone"]).and_where(is("id", user)), |r| get(r, 0)).await }).await?.unwrap_or_default()) }
    pub async fn set_zone(&self, user: i64, zone: &str) -> Result<()> { self.turn(async |db| { run(db, update("users").value("zone", zone).and_where(is("id", user))).await?; Ok(()) }).await }

    pub async fn calendar_servers(&self) -> Result<Vec<CalendarServer>> { self.turn(async |db| { list(db, select("calendar_servers", ["id", "name", "address"]).order_by("id", Order::Asc), calendar_server).await }).await }
    pub async fn calendar_server(&self, id: i64) -> Result<Option<CalendarServer>> { self.turn(async |db| { one(db, select("calendar_servers", ["id", "name", "address"]).and_where(is("id", id)), calendar_server).await }).await }
    pub async fn add_calendar_server(&self, name: &str, address: &str) -> Result<i64> { self.turn(async |db| { add(db, "calendar_servers", ["name", "address"], [v(name), v(address)]).await }).await }
    /// Also forgets everyone's account there, and the calendars that came from it.
    pub async fn delete_calendar_server(&self, id: i64) -> Result<bool> { self.turn(async |db| { Ok(run(db, delete("calendar_servers").and_where(is("id", id))).await? == 1) }).await }

    pub async fn calendar_accounts(&self, user: i64) -> Result<Vec<CalendarAccount>> { self.turn(async |db| { list(db, calendar_accounts(user).order_by(("calendar_accounts", "id"), Order::Asc), calendar_account).await }).await }
    pub async fn calendar_account(&self, user: i64, id: i64) -> Result<Option<CalendarAccount>> { self.turn(async |db| { one(db, calendar_accounts(user).and_where(is(("calendar_accounts", "id"), id)), calendar_account).await }).await }
    pub async fn add_calendar_account(&self, user: i64, server: i64, username: &str, secret: &str, home: &str) -> Result<i64> { self.turn(async |db| {
        add(db, "calendar_accounts", ["user_id", "server_id", "username", "secret", "home", "error"], [v(user), v(server), v(username), v(secret), v(home), v("")]).await }).await }
    pub async fn set_calendar_error(&self, account: i64, error: &str) -> Result<()> { self.turn(async |db| { run(db, update("calendar_accounts").value("error", error).and_where(is("id", account))).await?; Ok(()) }).await }
    pub async fn delete_calendar_account(&self, user: i64, id: i64) -> Result<bool> { self.turn(async |db| { Ok(run(db, delete("calendar_accounts").and_where(is("id", id)).and_where(is("user_id", user))).await? == 1) }).await }

    pub async fn calendars(&self, user: i64) -> Result<Vec<Calendar>> { self.turn(async |db| { list(db, select("calendars", CALENDAR).and_where(is("user_id", user)).order_by("id", Order::Asc), calendar).await }).await }
    pub async fn calendar(&self, user: i64, id: i64) -> Result<Option<Calendar>> { self.turn(async |db| { one(db, select("calendars", CALENDAR).and_where(is("user_id", user)).and_where(is("id", id)), calendar).await }).await }
    /// Adds a calendar, or with an id, changes it.
    pub async fn save_calendar(&self, user: i64, c: &Calendar) -> Result<i64> { self.turn(async |db| {
        if c.id == 0 { return add(db, "calendars", ["user_id", "account_id", "name", "color", "url", "version", "writable", "hidden"], [v(user), v(c.account), v(c.name.as_str()), v(c.color.as_str()), v(c.url.as_str()), v(c.version.as_str()), v(c.writable), v(c.hidden)]).await }
        run(db, update("calendars").value("name", c.name.as_str()).value("color", c.color.as_str()).value("version", c.version.as_str()).value("writable", c.writable).value("hidden", c.hidden).and_where(is("id", c.id)).and_where(is("user_id", user))).await?;
        Ok(c.id) }).await }
    pub async fn delete_calendar(&self, user: i64, id: i64) -> Result<bool> { self.turn(async |db| { Ok(run(db, delete("calendars").and_where(is("id", id)).and_where(is("user_id", user))).await? == 1) }).await }

    /// The first event after `after` that may take place between two times.
    pub async fn next_event(&self, calendar: i64, (from, to): (i64, i64), after: i64) -> Result<Option<Event>> { self.turn(async |db| {
        one(db, select("events", EVENT).and_where(is("calendar_id", calendar)).and_where(Expr::col("id").gt(after)).and_where(Expr::col("first").lt(to)).and_where(Expr::col("last").is_null().or(Expr::col("last").gte(from))).order_by("id", Order::Asc).limit(1), event).await }).await }
    pub async fn event(&self, user: i64, id: i64) -> Result<Option<Event>> { self.turn(async |db| {
        let mine = select("calendars", ["id"]).and_where(is("user_id", user)).take();
        one(db, select("events", EVENT).and_where(is("id", id)).and_where(Expr::col("calendar_id").in_subquery(mine)), event).await }).await }
    /// Saves an event by its id, or if that is 0, by its address in its calendar.
    pub async fn save_event(&self, e: &Event) -> Result<i64> { self.turn(async |db| {
        let place = crate::auth::token_hash(&e.url);
        let old = if e.id > 0 { Some(e.id) } else { one(db, select("events", ["id"]).and_where(is("calendar_id", e.calendar)).and_where(is("place", place.as_str())), |r| get(r, 0)).await? };
        let Some(id) = old else { return add(db, "events", ["calendar_id", "url", "place", "etag", "mark", "first", "last", "ics"], [v(e.calendar), v(e.url.as_str()), v(place), v(e.etag.as_str()), v(e.mark), v(e.first), v(e.last), v(e.ics.as_str())]).await };
        run(db, update("events").value("etag", e.etag.as_str()).value("mark", e.mark).value("first", e.first).value("last", e.last).value("ics", e.ics.as_str()).and_where(is("id", id))).await?;
        Ok(id) }).await }
    pub async fn delete_event(&self, id: i64) -> Result<()> { self.turn(async |db| { run(db, delete("events").and_where(is("id", id))).await?; Ok(()) }).await }

    /// The marks of all events, in order.
    pub async fn event_marks(&self, calendar: i64) -> Result<Vec<i64>> {
        let mut all = Vec::new();
        loop {
            let mut q = select("events", ["mark"]).and_where(is("calendar_id", calendar)).order_by("mark", Order::Asc).limit(500).take();
            if let Some(m) = all.last() { q.and_where(Expr::col("mark").gt(*m)); }
            let more = self.turn(async |db| list(db, &q, |r| get::<i64>(r, 0)).await).await?;
            if more.is_empty() { return Ok(all) }
            all.extend(more);
        }
    }
    pub async fn drop_events(&self, calendar: i64, marks: &[i64]) -> Result<()> { for some in marks.chunks(100) { self.turn(async |db| run(db, delete("events").and_where(is("calendar_id", calendar)).and_where(Expr::col("mark").is_in(some.iter().copied()))).await).await?; } Ok(()) }
    /// How many events there are, and how many of them were too large to keep.
    pub async fn count_events(&self, calendar: i64) -> Result<(i64, i64)> { self.turn(async |db| {
        let count = async |q: &mut SelectStatement| one(db, q.expr(Func::count(Expr::col("id"))).from("events").and_where(is("calendar_id", calendar)), |r| get::<i64>(r, 0)).await;
        Ok((count(&mut Query::select()).await?.unwrap_or(0), count(Query::select().and_where(is("ics", ""))).await?.unwrap_or(0))) }).await }

    // Files

    /// Remembers a file that is about to arrive, and returns its name, which gets a number if there is
    /// one like it. It can't be used before `file_ready`. An error is a code for the browser.
    pub async fn add_file(&self, place: Place, f: &File) -> Result<std::result::Result<String, &'static str>> {
        self.turn(async |db| {
            let t = db.begin().await?;
            // Others who add a file at the same moment wait here, so that names stay different.
            let mut lock = match place { Place::Project { user, id } => select("projects", ["id"]).and_where(is("id", id)).and_where(is("user_id", user)).take(), Place::Base(id) => select("bases", ["id"]).and_where(is("id", id)).take() };
            if !any(&t, lock.lock_exclusive()).await? { return Ok(Err("not_found")) }
            if count(&t, "files", here(place)).await? >= place.room() { return Ok(Err("too_many")) }
            let (stem, end) = f.name.rsplit_once('.').filter(|p| !p.0.is_empty()).map_or((f.name.as_str(), String::new()), |(a, b)| (a, format!(".{b}")));
            let (mut name, mut n) = (f.name.clone(), 1);
            while any(&t, select("files", ["id"]).and_where(here(place)).and_where(is("name", name.as_str()))).await? { n += 1; name = format!("{stem} ({n}){end}") }
            let (user, project, base) = match place { Place::Project { user, id } => (Some(user), Some(id), None), Place::Base(id) => (None, None, Some(id)) };
            run(&t, &insert("files", ["id", "user_id", "project_id", "base_id", "name", "mime", "size", "text", "loose"], [v(&f.id), v(user), v(project), v(base), v(&name), v(""), v(f.size), v(f.text), v(now())])).await?;
            t.commit().await?;
            Ok(Ok(name))
        }).await
    }

    /// `false` if the project or the knowledge base was deleted in the meantime.
    pub async fn file_ready(&self, id: &str, mime: &str) -> Result<bool> { self.turn(async |db| {
        Ok(run(db, update("files").value("mime", mime).value("loose", None::<i64>).and_where(is("id", id)).cond_where(placed())).await? == 1) }).await }

    /// A file of one of the projects that the user may work in.
    pub async fn file(&self, user: i64, id: &str) -> Result<Option<File>> { self.turn(async |db| {
        let Some((project, f)) = one(db, ready().column("project_id").and_where(Expr::col("project_id").is_not_null()).and_where(is("id", id)), |r| Ok((get(r, FILE.len())?, file(r)?))).await? else { return Ok(None) };
        Ok(access(db, user, project).await?.map(|_| f)) }).await }

    /// A file of a knowledge base, and which one it is.
    pub async fn base_file(&self, id: &str) -> Result<Option<(i64, File)>> { self.turn(async |db| { one(db, ready().column("base_id").and_where(Expr::col("base_id").is_not_null()).and_where(is("id", id)), |r| Ok((get(r, FILE.len())?, file(r)?))).await }).await }

    /// At most `max` files in a place, by name, after skipping `skip`.
    pub async fn files(&self, place: Place, skip: i64, max: usize) -> Result<Vec<File>> { self.turn(async |db| { list(db, ready().and_where(here(place)).order_by("name", Order::Asc).order_by("id", Order::Asc).limit(max as u64).offset(skip as u64), file).await }).await }

    pub async fn named_file(&self, place: Place, name: &str) -> Result<Option<File>> { self.turn(async |db| { one(db, ready().and_where(here(place)).and_where(is("name", name)), file).await }).await }

    pub async fn count_files(&self, place: Place) -> Result<i64> { self.turn(async |db| { count(db, "files", here(place).and(Expr::col("mime").ne(""))).await }).await }

    /// Takes a file out of its project, so that it gets deleted. `false` if the user may not do that.
    pub async fn drop_file(&self, user: i64, id: &str) -> Result<bool> { self.turn(async |db| {
        let Some(project) = one(db, select("files", ["project_id"]).and_where(Expr::col("project_id").is_not_null()).and_where(is("id", id)), |r| get(r, 0)).await? else { return Ok(false) };
        if !access(db, user, project).await?.is_some_and(|a| a.changes) { return Ok(false) }
        Ok(run(db, update("files").value("loose", 0i64).value("project_id", None::<i64>).and_where(is("id", id)).and_where(is("project_id", project))).await? == 1) }).await }

    /// Takes a file out of a knowledge base, so that it gets deleted.
    pub async fn drop_base_file(&self, base: i64, id: &str) -> Result<bool> { self.turn(async |db| {
        Ok(run(db, update("files").value("loose", 0i64).value("base_id", None::<i64>).and_where(is("id", id)).and_where(is("base_id", base))).await? == 1) }).await }

    /// The next file, by id, whose vectors were not made by `by`.
    pub async fn next_unindexed(&self, by: &str, after: &str) -> Result<Option<File>> { self.turn(async |db| {
        one(db, ready().and_where(Expr::col("loose").is_null()).and_where(Expr::col("indexed").ne(by)).and_where(Expr::col("id").gt(after)).order_by("id", Order::Asc).limit(1), file).await }).await }

    /// `false` if the file is gone.
    pub async fn set_indexed(&self, id: &str, by: &str) -> Result<bool> { self.turn(async |db| { Ok(run(db, update("files").value("indexed", by).and_where(is("id", id)).and_where(Expr::col("loose").is_null()).cond_where(placed())).await? == 1) }).await }

    /// How many files there are, and how many of them have vectors made by `by`.
    pub async fn count_indexed(&self, by: &str) -> Result<(i64, i64)> { self.turn(async |db| {
        let all = || Expr::col("mime").ne("").and(Expr::col("loose").is_null());
        Ok((count(db, "files", all()).await?, count(db, "files", all().and(is("indexed", by))).await?)) }).await }

    // Knowledge bases

    pub async fn bases(&self) -> Result<Vec<Base>> { self.turn(async |db| { list(db, select("bases", BASE).order_by("name", Order::Asc).order_by("id", Order::Asc).limit(PAGE as u64), base).await }).await }

    /// Those that have files and that the user may look into.
    pub async fn usable_bases(&self, user: &User) -> Result<Vec<Base>> { self.turn(async |db| {
        let mut q = select("bases", BASE);
        q.and_where(Expr::col("id").in_subquery(select("files", ["base_id"]).and_where(Expr::col("base_id").is_not_null()).and_where(Expr::col("mime").ne("")).take()));
        if !user.admin {
            let may = list(db, select("grants", ["what"]).distinct().and_where(Expr::col("what").like("base:%")).cond_where(granted(user.id)), |r| get::<String>(r, 0)).await?;
            let may: Vec<i64> = may.iter().filter_map(|w| w.strip_prefix("base:")?.parse().ok()).collect();
            if may.is_empty() { return Ok(Vec::new()) }
            q.and_where(Expr::col("id").is_in(may));
        }
        list(db, q.order_by("name", Order::Asc).order_by("id", Order::Asc).limit(PAGE as u64), base).await }).await }

    /// Adds a knowledge base for some groups, or changes the one with its id. 0 is a new one.
    pub async fn save_base(&self, b: &Base, groups: &[i64]) -> Result<Option<i64>> {
        self.turn(async |db| {
            let t = db.begin().await?;
            let (mut id, name, text) = (b.id, v(b.name.as_str()), v(b.description.as_str()));
            if id == 0 { id = add(&t, "bases", ["name", "description"], [name, text]).await? }
            else if run(&t, update("bases").value("name", name).value("description", text).and_where(is("id", id))).await? == 0 { return Ok(None) }
            let what = format!("base:{id}");
            run(&t, delete("grants").and_where(is("what", what.as_str()))).await?;
            for g in groups.iter().collect::<BTreeSet<_>>() { run(&t, &insert("grants", ["group_id", "what"], [v(*g), v(what.as_str())])).await?; }
            t.commit().await?;
            Ok(Some(id))
        }).await
    }

    /// The groups that were allowed something.
    pub async fn groups_with(&self, what: &str) -> Result<Vec<i64>> { self.turn(async |db| { list(db, select("grants", ["group_id"]).and_where(is("what", what)).order_by("group_id", Order::Asc), |r| get(r, 0)).await }).await }

    /// Its files are ready for deletion at once.
    pub async fn delete_base(&self, id: i64) -> Result<bool> {
        self.turn(async |db| {
            let t = db.begin().await?;
            run(&t, update("files").value("loose", 0i64).and_where(is("base_id", id))).await?;
            let n = run(&t, delete("bases").and_where(is("id", id))).await?;
            run(&t, delete("grants").and_where(is("what", format!("base:{id}")))).await?;
            t.commit().await?;
            Ok(n == 1)
        }).await
    }

    /// Any file, to check that a new folder has the old files.
    pub async fn some_file(&self) -> Result<Option<String>> { self.turn(async |db| { one(db, select("files", ["id"]).and_where(Expr::col("mime").ne("")).and_where(Expr::col("loose").is_null()).limit(1), |r| get(r, 0)).await }).await }

    /// Bytes of all files of a user.
    pub async fn files_size(&self, user: i64) -> Result<i64> { self.turn(async |db| { Ok(one(db, Query::select().expr(Expr::expr(Func::coalesce([Expr::col("size").add(Expr::col("text")).sum(), v(0i64)])).cast_as("signed")).from("files").and_where(is("user_id", user)), |r| get(r, 0)).await?.unwrap_or(0)) }).await }

    /// Some files that no project has since `before`, or whose upload began then and never ended.
    pub async fn loose_files(&self, before: i64) -> Result<Vec<String>> { self.turn(async |db| { list(db, select("files", ["id"]).and_where(Expr::col("loose").lte(before)).order_by("id", Order::Asc).limit(PAGE as u64), |r| get(r, 0)).await }).await }

    pub async fn delete_file(&self, id: &str) -> Result<()> { self.turn(async |db| { run(db, delete("files").and_where(is("id", id))).await?; Ok(()) }).await }

    // Shared chats

    pub async fn share(&self, chat: i64) -> Result<Option<Share>> {
        self.turn(async |db| {
            let Some((id, public, upto)) = one(db, select("shares", ["id", "public", "upto"]).and_where(is("chat_id", chat)), |r| Ok((get::<String>(r, 0)?, get(r, 1)?, get::<i64>(r, 2)?))).await? else { return Ok(None) };
            let newer = any(db, select("messages", ["id"]).and_where(is("chat_id", chat)).and_where(Expr::col("id").gt(upto))).await?;
            let comments = one(db, shown_comments(&id).expr(Expr::col(("comments", "id")).count()), |r| get(r, 0)).await?.unwrap_or(0);
            Ok(Some(Share { id, public, newer, comments }))
        }).await
    }

    /// Changes the link to a chat, or makes one with this secret `id`. With `newest`, everything written so far is shared.
    pub async fn save_share(&self, chat: i64, id: &str, public: bool, newest: bool) -> Result<()> {
        self.turn(async |db| {
            let t = db.begin().await?;
            let last: i64 = one(&t, select("messages", ["id"]).and_where(is("chat_id", chat)).order_by("id", Order::Desc).limit(1), |r| get(r, 0)).await?.unwrap_or(0);
            if any(&t, select("shares", ["id"]).and_where(is("chat_id", chat))).await? {
                let mut q = update("shares").value("public", public).and_where(is("chat_id", chat)).take();
                if newest { q.value("upto", last); }
                run(&t, &q).await?;
            } else { run(&t, &insert("shares", ["id", "chat_id", "upto", "public"], [v(id), v(chat), v(last), v(public)])).await?; }
            Ok(t.commit().await?)
        }).await
    }

    /// The link stops working, and its comments are gone.
    pub async fn delete_share(&self, chat: i64) -> Result<()> { self.turn(async |db| { run(db, delete("shares").and_where(is("chat_id", chat))).await?; Ok(()) }).await }

    /// What a link leads to, unless the account of its owner is disabled.
    pub async fn shared(&self, id: &str) -> Result<Option<Shared>> {
        self.turn(async |db| {
            let (s, c, u) = (|x| ("shares", x), |x| ("chats", x), |x| ("users", x));
            one(db, Query::select().columns([c("id"), c("title"), s("upto"), s("public"), u("id"), u("email"), u("admin")]).from("shares")
                .inner_join("chats", Expr::col(s("chat_id")).equals(c("id"))).inner_join("users", Expr::col(c("user_id")).equals(u("id")))
                .and_where(is(s("id"), id)).and_where(is(u("disabled"), false)),
                |r| Ok(Shared { chat: get(r, 0)?, title: get(r, 1)?, upto: get(r, 2)?, public: get(r, 3)?, owner: User { id: get(r, 4)?, email: get(r, 5)?, admin: get(r, 6)? } })).await
        }).await
    }

    /// The next few comments after number `after`.
    pub async fn comments(&self, share: &str, after: i64) -> Result<Vec<Comment>> {
        self.turn(async |db| {
            let (c, u) = (|x| ("comments", x), |x| ("users", x));
            list(db, shown_comments(share).columns([c("id"), c("message_id"), c("user_id"), u("email"), c("text"), c("created")]).inner_join("users", Expr::col(c("user_id")).equals(u("id"))).and_where(Expr::col(c("id")).gt(after)).order_by(c("id"), Order::Asc).limit(8),
                |r| Ok(Comment { id: get(r, 0)?, message_id: get(r, 1)?, user_id: get(r, 2)?, email: get(r, 3)?, text: get(r, 4)?, created: get(r, 5)? })).await
        }).await
    }

    pub async fn count_comments(&self, share: &str) -> Result<i64> { self.turn(async |db| { Ok(one(db, shown_comments(share).expr(Expr::col(("comments", "id")).count()), |r| get(r, 0)).await?.unwrap_or(0)) }).await }

    /// Returns `None` if the link doesn't show this message.
    pub async fn add_comment(&self, share: &str, message: i64, user: i64, text: &str) -> Result<Option<i64>> {
        self.turn(async |db| {
            let (s, m) = (|x| ("shares", x), |x| ("messages", x));
            let shown = any(db, Query::select().column(m("id")).from("messages").inner_join("shares", Expr::col(s("chat_id")).equals(m("chat_id")))
                .and_where(is(s("id"), share)).and_where(is(m("id"), message)).and_where(Expr::col(m("id")).lte(Expr::col(s("upto")))).and_where(Expr::col(m("role")).ne(SUMMARY))).await?;
            if !shown { return Ok(None) }
            Ok(Some(add(db, "comments", ["share_id", "message_id", "user_id", "text", "created"], [v(share), v(message), v(user), v(text), v(now())]).await?))
        }).await
    }

    /// Without a `user`, it may be anyone's.
    pub async fn delete_comment(&self, share: &str, id: i64, user: Option<i64>) -> Result<bool> { self.turn(async |db| {
        let mut q = delete("comments").and_where(is("id", id)).and_where(is("share_id", share)).take();
        if let Some(u) = user { q.and_where(is("user_id", u)); }
        Ok(run(db, &q).await? == 1) }).await }

    // Messages

    /// `by` is the server and the model that write it.
    pub async fn add_message(&self, chat: i64, role: &str, by: Option<(i64, &str)>) -> Result<i64> {
        self.turn(async |db| {
            let t = db.begin().await?;
            let id = add(&t, "messages", ["chat_id", "role", "server_id", "model", "created"], [v(chat), v(role), v(by.map(|b| b.0)), v(by.map(|b| b.1)), v(now())]).await?;
            run(&t, update("chats").value("updated", now()).and_where(is("id", chat))).await?;
            t.commit().await?;
            Ok(id)
        }).await
    }

    /// Adds a block at the end of a message.
    pub async fn add_block(&self, message: i64, kind: &str, meta: &str, body: &str) -> Result<()> {
        self.turn(async |db| {
            let t = db.begin().await?;
            for (i, piece) in split(body).enumerate() { insert_part(&t, message, shown(kind), (i == 0).then_some(meta), piece, weight(kind, piece)).await? }
            Ok(t.commit().await?)
        }).await
    }

    /// Continues the last block of a message that is still being written.
    pub async fn add_piece(&self, message: i64, kind: &str, body: &str) -> Result<()> { self.turn(async |db| { insert_part(db, message, shown(kind), None, body, weight(kind, body)).await }).await }

    /// Replaces the `meta` of a block; without a number, of the newest one.
    pub async fn set_meta(&self, message: i64, seq: Option<i64>, meta: &str) -> Result<()> {
        self.turn(async |db| {
            let seq = match seq {
                Some(s) => Some(s),
                None => one(db, select("message_parts", ["seq"]).and_where(is("message_id", message)).and_where(Expr::col("meta").is_not_null()).order_by("seq", Order::Desc).limit(1), |r| get::<i64>(r, 0)).await?,
            };
            if let Some(s) = seq { run(db, update("message_parts").value("meta", meta).and_where(is("message_id", message)).and_where(is("seq", s))).await?; }
            Ok(())
        }).await
    }

    /// Says how many bytes the newest block adds to a request, when its text is somewhere else.
    pub async fn set_weight(&self, message: i64, weight: i64) -> Result<()> {
        self.turn(async |db| {
            let last = one(db, select("message_parts", ["seq"]).and_where(is("message_id", message)).order_by("seq", Order::Desc).limit(1), |r| get::<i64>(r, 0)).await?;
            if let Some(s) = last { run(db, update("message_parts").value("weight", weight).and_where(is("message_id", message)).and_where(is("seq", s))).await?; }
            Ok(())
        }).await
    }

    /// The `meta` of the block with the picture `id`, if it is in this chat: a file of the user, or the result of a tool.
    pub async fn picture(&self, log: impl Into<Log>, id: u64) -> Result<Option<String>> {
        let log = log.into();
        self.turn(async |db| {
            let (m, p) = (|c| ("messages", c), |c| ("message_parts", c));
            let find = async |chat: i64, upto: i64| one(db, Query::select().column(p("meta")).from("messages").inner_join("message_parts", Expr::col(p("message_id")).equals(m("id")))
                .and_where(is(m("chat_id"), chat)).and_where(Expr::col(m("id")).lte(upto)).and_where(Expr::col(p("kind")).is_in(["file", "result"])).and_where(Expr::col(p("meta")).like(format!("%\"id\":{id},%")))
                .order_by(m("id"), Order::Desc).limit(1), |r| get(r, 0)).await;
            match (find(log.chat, i64::MAX).await?, log.before) { (None, Some((main, split))) => find(main, split).await, (p, _) => Ok(p) }
        }).await
    }

    /// The next block of a kind in a message after number `after`, with its `meta`.
    pub async fn next_block(&self, message: i64, kind: &str, after: i64) -> Result<Option<(i64, String)>> {
        self.turn(async |db| {
            one(db, select("message_parts", ["seq", "meta"]).and_where(is("message_id", message)).and_where(is("kind", kind)).and_where(Expr::col("seq").gt(after)).and_where(Expr::col("meta").is_not_null()).order_by("seq", Order::Asc).limit(1),
                |r| Ok((get(r, 0)?, get(r, 1)?))).await
        }).await
    }

    /// The whole text of a block, unless it has more than `max` bytes.
    pub async fn block(&self, message: i64, seq: i64, max: usize) -> Result<Option<String>> {
        self.turn(async |db| {
            let (mut out, mut at) = (String::new(), seq);
            loop {
                let pieces = list(db, select("message_parts", ["seq", "body", "meta"]).and_where(is("message_id", message)).and_where(Expr::col("seq").gte(at)).order_by("seq", Order::Asc).limit(2),
                    |r| Ok((get::<i64>(r, 0)?, get::<String>(r, 1)?, get::<Option<String>>(r, 2)?.is_some()))).await?;
                let (mut own, mut size) = (0, 0);
                for (n, body, starts) in &pieces { if *starts && *n != seq { break } own += 1; size += body.len(); }
                if out.len() + size > max { return Ok(None) }
                // Growing bit by bit would need twice the memory, in blocks that the pool may not have.
                if out.capacity() - out.len() < size { out.reserve_exact(if own == 2 { max - out.len() } else { size }) }
                for (n, body, _) in &pieces[..own] { out += body; at = n + 1 }
                if own < 2 { return Ok(Some(out)) }
            }
        }).await
    }

    /// Saves what a user wrote, and what files it had: `meta`, name, and about how many bytes of text each is worth.
    pub async fn post(&self, chat: i64, files: &[(String, String, i64)], text: &str) -> Result<i64> {
        self.turn(async |db| {
            let t = db.begin().await?;
            let id = add(&t, "messages", ["chat_id", "role", "created"], [v(chat), v("user"), v(now())]).await?;
            for (meta, name, weight) in files { insert_part(&t, id, "file", Some(meta), name, *weight).await? }
            let some = !text.trim().is_empty();
            if some { for (i, piece) in split(text).enumerate() { insert_part(&t, id, "text", (i == 0).then_some("{}"), piece, weight("text", piece)).await? } }
            let title = if some { text } else { files.first().map_or("", |f| f.1.as_str()) };
            let title: String = title.trim().lines().next().unwrap_or("").chars().take(60).collect();
            run(&t, update("chats").value("updated", now()).and_where(is("id", chat))).await?;
            run(&t, update("chats").value("title", title).and_where(is("id", chat)).and_where(is("title", ""))).await?;
            t.commit().await?;
            Ok(id)
        }).await
    }

    /// Deletes a message and everything after it, also in the chats beside this one if it belongs to them too.
    pub async fn delete_from(&self, chat: i64, message: i64) -> Result<bool> {
        self.turn(async |db| {
            let t = db.begin().await?;
            let done = run(&t, delete("messages").and_where(is("chat_id", chat)).and_where(Expr::col("id").gte(message))).await? > 0;
            if done { cut_beside(&t, chat, message).await?; prune(&t, chat).await?; }
            t.commit().await?;
            Ok(done)
        }).await
    }

    /// Starts a chat that is brought in from another app. It stays temporary until `end_import`, so one that never ends goes away by itself.
    pub async fn start_import(&self, user: i64, title: &str) -> Result<i64> {
        self.turn(async |db| { add(db, "chats", ["user_id", "title", "titled", "tools_off", "sources", "updated", "temporary"], [v(user), v(title), v(!title.is_empty()), v(""), v(0i64), v(now()), v(true)]).await }).await
    }

    /// Adds the pieces to a chat that is brought in, all or none. A message without a time gets that of the one before it, or now. `false` if the first goes on with a message that isn't there.
    pub async fn import(&self, chat: i64, pieces: &[Brought]) -> Result<bool> {
        self.turn(async |db| {
            let t = db.begin().await?;
            let newest = one(&t, select("messages", ["id", "created"]).and_where(is("chat_id", chat)).order_by("id", Order::Desc).limit(1), |r| Ok((get::<i64>(r, 0)?, get::<i64>(r, 1)?))).await?;
            let (mut message, mut at) = (newest.map(|n| n.0), newest.map_or_else(now, |n| n.1));
            for p in pieces {
                let mut last = None;
                if let Some(role) = &p.role {
                    at = p.created.unwrap_or(at);
                    message = Some(add(&t, "messages", ["chat_id", "role", "model", "created"], [v(chat), v(role.as_str()), v(p.model.as_deref()), v(at)]).await?);
                    let title: String = p.text.trim().lines().next().unwrap_or("").chars().take(60).collect();
                    if role == "user" && !title.is_empty() { run(&t, update("chats").value("title", title).and_where(is("id", chat)).and_where(is("title", ""))).await?; }
                }
                let Some(m) = message else { return Ok(false) };
                if p.role.is_none() { last = one(&t, select("message_parts", ["kind"]).and_where(is("message_id", m)).order_by("seq", Order::Desc).limit(1), |r| get::<String>(r, 0)).await? }
                for (kind, body) in [("think", &p.think), ("text", &p.text)] {
                    if body.is_empty() { continue }
                    let goes_on = last.as_deref() == Some(kind);
                    for (i, piece) in split(body).enumerate() { insert_part(&t, m, kind, (i == 0 && !goes_on).then_some("{}"), piece, weight(kind, piece)).await? }
                    last = Some(kind.into());
                }
            }
            // Not yet in the list, but in use.
            run(&t, update("chats").value("updated", now()).and_where(is("id", chat))).await?;
            t.commit().await?;
            Ok(true)
        }).await
    }

    /// Puts a chat that was brought in into the list of its user, at the time of its newest message. `false` if it has none, or isn't being brought in.
    pub async fn end_import(&self, user: i64, chat: i64) -> Result<bool> {
        self.turn(async |db| {
            let newest = one(db, Query::select().expr(Expr::col("created").max()).from("messages").and_where(is("chat_id", chat)), |r| get::<Option<i64>>(r, 0)).await?.flatten();
            let Some(at) = newest else { return Ok(false) };
            Ok(run(db, update("chats").value("temporary", false).value("updated", at).and_where(is("id", chat)).and_where(is("user_id", user)).and_where(is("temporary", true)).and_where(Expr::col("beside").is_null())).await? == 1)
        }).await
    }

    /// How many pieces of at most `PART` bytes the messages of a chat have.
    pub async fn count_parts(&self, chat: i64) -> Result<i64> {
        self.turn(async |db| {
            Ok(one(db, Query::select().expr(Expr::col(("message_parts", "seq")).count()).from("message_parts").inner_join("messages", Expr::col(("messages", "id")).equals(("message_parts", "message_id"))).and_where(is(("messages", "chat_id"), chat)), |r| get(r, 0)).await?.unwrap_or(0))
        }).await
    }

    /// Puts a message and everything after it aside as an earlier version, so that the chat can go on in another way from there.
    /// `false` if there is nothing from there on.
    pub async fn branch(&self, chat: i64, message: i64) -> Result<bool> {
        self.turn(async |db| {
            let t = db.begin().await?;
            let parent = one(&t, select("messages", ["id"]).and_where(is("chat_id", chat)).and_where(Expr::col("id").lt(message)).order_by("id", Order::Desc).limit(1), |r| get(r, 0)).await?.unwrap_or(0);
            let done = aside(&t, chat, parent).await?;
            t.commit().await?;
            Ok(done)
        }).await
    }

    /// Shows the version that begins with message `first`, and puts aside what was shown after the same message.
    /// `false` if the chat has no such version.
    pub async fn switch_version(&self, chat: i64, first: i64) -> Result<bool> {
        self.turn(async |db| {
            let t = db.begin().await?;
            let (c, m) = (|x| ("chats", x), |x| ("messages", x));
            let found = one(&t, Query::select().columns([c("id"), c("split")]).from("chats").inner_join("messages", Expr::col(m("chat_id")).equals(c("id"))).and_where(is(m("id"), first)).and_where(is(c("holds"), chat)),
                |r| Ok((get::<i64>(r, 0)?, get::<i64>(r, 1)?))).await?;
            let Some((hidden, parent)) = found else { return Ok(false) };
            // It may go on after a message that is itself in a version that isn't shown.
            if parent != 0 && !any(&t, select("messages", ["id"]).and_where(is("chat_id", chat)).and_where(is("id", parent))).await? { return Ok(false) }
            aside(&t, chat, parent).await?;
            run(&t, update("messages").value("chat_id", chat).and_where(is("chat_id", hidden))).await?;
            run(&t, delete("chats").and_where(is("id", hidden))).await?;
            t.commit().await?;
            Ok(true)
        }).await
    }

    /// The versions that the chat could show in place of what it shows: after which message each begins (0 at the
    /// beginning), and its first message, in that order.
    pub async fn versions(&self, chat: i64) -> Result<Vec<(i64, i64)>> {
        self.turn(async |db| {
            let (c, m) = (|x| ("chats", x), |x| ("messages", x));
            let shown = select("messages", ["id"]).and_where(is("chat_id", chat)).take();
            let mut all: Vec<(i64, i64)> = list(db, Query::select().column(c("split")).expr(Expr::col(m("id")).min()).from("chats").inner_join("messages", Expr::col(m("chat_id")).equals(c("id")))
                .and_where(is(c("holds"), chat)).cond_where(Condition::any().add(is(c("split"), 0i64)).add(Expr::col(c("split")).in_subquery(shown)))
                .group_by_col(c("id")).group_by_col(c("split")).limit(10 * PAGE as u64), |r| Ok((get(r, 0)?, get(r, 1)?))).await?;
            all.sort_unstable();
            Ok(all)
        }).await
    }

    /// Copies a chat up to and including message `upto` into a new chat of the user, without its other versions, links and comments.
    /// `None` if there is nothing to copy.
    pub async fn fork(&self, user: i64, chat: &Chat, upto: i64) -> Result<Option<i64>> {
        self.turn(async |db| {
            let t = db.begin().await?;
            let found = one(&t, select("chats", ["sources", "outside"]).and_where(is("id", chat.id)).and_where(is("user_id", user)), |r| Ok((get::<i64>(r, 0)?, get::<bool>(r, 1)?))).await?;
            let Some((sources, outside)) = found else { return Ok(None) };
            let project = match chat.project_id { Some(p) if access(&t, user, p).await?.is_some() => Some(p), _ => None };
            let id = add(&t, "chats", ["user_id", "title", "project_id", "server_id", "model", "tools_off", "effort", "sources", "outside", "updated", "temporary", "titled", "writer_server", "writer_model", "language"],
                [v(user), v(chat.title.as_str()), v(project), v(chat.server_id), v(chat.model.as_deref()), v(chat.tools_off.as_str()), v(chat.effort.as_str()), v(sources), v(outside), v(now()), v(chat.temporary), v(chat.titled),
                 v(chat.writer_server), v(chat.writer_model.as_deref()), v(chat.language.as_str())]).await?;
            let mut copied = 0;
            if let Some((main, split)) = chat.log().before { copied += copy(&t, main, std::cmp::min(split, upto), id).await? }
            copied += copy(&t, chat.id, upto, id).await?;
            if copied == 0 { return Ok(None) }
            t.commit().await?;
            Ok(Some(id))
        }).await
    }

    /// Keeps a summary that a model wrote of the chat up to message `last`, unless the chat went on meanwhile.
    /// `tokens` is about how many it takes; `by` is the server and the model.
    pub async fn add_summary(&self, chat: i64, last: i64, text: &str, tokens: i64, by: (i64, &str)) -> Result<Option<i64>> {
        self.turn(async |db| {
            let t = db.begin().await?;
            let newest: Option<i64> = one(&t, select("messages", ["id"]).and_where(is("chat_id", chat)).order_by("id", Order::Desc).limit(1), |r| get(r, 0)).await?;
            if newest != Some(last) || text.trim().is_empty() { return Ok(None) }
            let id = add(&t, "messages", ["chat_id", "role", "server_id", "model", "created", "tokens"], [v(chat), v(SUMMARY), v(by.0), v(by.1), v(now()), v(tokens)]).await?;
            for (i, piece) in split(text).enumerate() { insert_part(&t, id, SUMMARY, (i == 0).then_some("{}"), piece, piece.len() as i64).await? }
            t.commit().await?;
            Ok(Some(id))
        }).await
    }

    /// The newest summary up to message `upto`: models get nothing older.
    pub async fn summary(&self, log: impl Into<Log>, upto: i64) -> Result<Option<i64>> {
        let log = log.into();
        self.turn(async |db| {
            let find = async |chat: i64, upto: i64| one(db, select("messages", ["id"]).and_where(is("chat_id", chat)).and_where(is("role", SUMMARY)).and_where(Expr::col("id").lte(upto)).order_by("id", Order::Desc).limit(1), |r| get(r, 0)).await;
            match (find(log.chat, upto).await?, log.before) { (None, Some((main, split))) => find(main, std::cmp::min(split, upto)).await, (s, _) => Ok(s) }
        }).await
    }

    /// Models get the older messages again.
    pub async fn drop_summary(&self, chat: i64, id: i64) -> Result<bool> { self.turn(async |db| {
        Ok(run(db, delete("messages").and_where(is("id", id)).and_where(is("chat_id", chat)).and_where(is("role", SUMMARY))).await? == 1) }).await }

    /// The newest message of a chat: its number, who wrote it, and whether it waits for the user to allow a call.
    pub async fn newest(&self, chat: i64) -> Result<Option<(i64, String, bool)>> { self.turn(async |db| {
        one(db, select("messages", ["id", "role", "waits"]).and_where(is("chat_id", chat)).order_by("id", Order::Desc).limit(1), |r| Ok((get(r, 0)?, get(r, 1)?, get::<Option<i64>>(r, 2)?.is_some()))).await }).await }

    /// The newest message, if it still waits for a reply.
    pub async fn unanswered(&self, log: impl Into<Log>) -> Result<Option<i64>> {
        let log = log.into();
        self.turn(async |db| {
            let find = async |chat: i64, upto: i64| one(db, select("messages", ["id", "role"]).and_where(is("chat_id", chat)).and_where(Expr::col("id").lte(upto)).order_by("id", Order::Desc).limit(1), |r| Ok((get::<i64>(r, 0)?, get::<String>(r, 1)?))).await;
            let last = match (find(log.chat, i64::MAX).await?, log.before) { (None, Some((main, split))) => find(main, split).await?, (l, _) => l };
            Ok(last.filter(|l| l.1 == "user").map(|l| l.0))
        }).await
    }

    /// The newest message that a user wrote.
    pub async fn last_question(&self, log: impl Into<Log>) -> Result<Option<i64>> { let log = log.into(); self.turn(async |db| { last_question(db, log).await }).await }

    /// Adds to what a reply took so far, as it can have several parts with tools between them.
    pub async fn add_speed(&self, message: i64, s: Speed) -> Result<()> { self.turn(async |db| {
        run(db, update("messages").value("tokens", Expr::col("tokens").add(s.tokens)).value("took", Expr::col("took").add(s.took)).and_where(is("id", message))).await?;
        Ok(()) }).await }

    pub async fn speed(&self, message: i64) -> Result<Speed> { self.turn(async |db| {
        Ok(one(db, select("messages", ["tokens", "took", "context"]).and_where(is("id", message)), |r| Ok(Speed { tokens: get(r, 0)?, took: get(r, 1)?, context: get(r, 2)? })).await?.unwrap_or_default()) }).await }

    /// How full the model's context was after a round of its reply.
    pub async fn set_context(&self, message: i64, tokens: i64) -> Result<()> { self.turn(async |db| {
        run(db, update("messages").value("context", tokens).and_where(is("id", message))).await?;
        Ok(()) }).await }

    /// Says which call of a reply waits for the user's answer, or with `None`, that it got one.
    pub async fn set_waits(&self, message: i64, seq: Option<i64>) -> Result<()> { self.turn(async |db| { run(db, update("messages").value("waits", seq).and_where(is("id", message))).await?; Ok(()) }).await }

    /// The newest message, if one of its calls waits for the user's answer.
    pub async fn waiting(&self, log: impl Into<Log>) -> Result<Option<Waiting>> {
        let log = log.into();
        self.turn(async |db| {
            let last = one(db, select("messages", ["id", "waits", "server_id", "model"]).and_where(is("chat_id", log.chat)).order_by("id", Order::Desc).limit(1),
                |r| Ok((get::<i64>(r, 0)?, get::<Option<i64>>(r, 1)?, get(r, 2)?, get(r, 3)?))).await?;
            let Some((message, Some(seq), server, model)) = last else { return Ok(None) };
            Ok(last_question(db, log).await?.map(|question| Waiting { question, message, seq, server, model }))
        }).await
    }

    /// Messages before and including `upto`, newest first, with their role and size in bytes.
    pub async fn sizes(&self, log: impl Into<Log>, upto: i64) -> Result<Vec<(i64, String, i64)>> {
        let log = log.into();
        self.turn(async |db| {
            let find = async |chat: i64, upto: i64| {
                let weight = Query::select().expr(sum(("message_parts", "weight"))).from("message_parts").and_where(Expr::col(("message_parts", "message_id")).equals(("messages", "id"))).take();
                list(db, select("messages", ["id", "role"]).expr(Expr::SubQuery(None, Box::new(weight.into()))).and_where(is("chat_id", chat)).and_where(Expr::col("id").lte(upto)).order_by("id", Order::Desc).limit(PAGE as u64),
                    |r| Ok((get(r, 0)?, get(r, 1)?, get(r, 2)?))).await
            };
            let own = find(log.chat, upto).await?;
            match log.before { Some((main, split)) if own.is_empty() => find(main, std::cmp::min(split, upto)).await, _ => Ok(own) }
        }).await
    }

    /// The next few pieces after `(message, seq)`, up to and including message `upto`. Start with `(0, -1)`.
    pub async fn parts(&self, log: impl Into<Log>, upto: i64, after: (i64, i64)) -> Result<Vec<Part>> {
        let log = log.into();
        self.turn(async |db| {
            let (m, p) = (|c| ("messages", c), |c| ("message_parts", c));
            let find = async |chat: i64, upto: i64| list(db, Query::select().columns([m("id"), p("seq"), m("role"), m("server_id"), m("model"), p("kind"), p("meta"), p("body")]).from("messages").inner_join("message_parts", Expr::col(p("message_id")).equals(m("id")))
                .and_where(is(m("chat_id"), chat)).and_where(Expr::col(m("id")).lte(upto)).and_where(Expr::col(m("id")).gte(after.0))
                .cond_where(Condition::any().add(Expr::col(m("id")).gt(after.0)).add(Expr::col(p("seq")).gt(after.1)))
                .order_by(m("id"), Order::Asc).order_by(p("seq"), Order::Asc).limit(2),
                |r| Ok(Part { message_id: get(r, 0)?, seq: get(r, 1)?, role: get(r, 2)?, server_id: get(r, 3)?, model: get(r, 4)?, kind: get(r, 5)?, meta: get(r, 6)?, body: get(r, 7)? })).await;
            if let Some((main, split)) = log.before.filter(|b| after.0 <= b.1) {
                let shared = find(main, std::cmp::min(split, upto)).await?;
                if !shared.is_empty() { return Ok(shared) }
            }
            find(log.chat, upto).await
        }).await
    }
}

/// Moves the messages of a chat after message `parent` into a new hidden chat that keeps them as a version. `false` if there are none.
async fn aside(t: &DatabaseTransaction, chat: i64, parent: i64) -> Result<bool> {
    // Who has a link sees nothing new until the user shares it again.
    run(t, update("shares").value("upto", parent).and_where(is("chat_id", chat)).and_where(Expr::col("upto").gt(parent))).await?;
    if !any(t, select("messages", ["id"]).and_where(is("chat_id", chat)).and_where(Expr::col("id").gt(parent))).await? { return Ok(false) }
    let Some((user, temporary)) = one(t, select("chats", ["user_id", "temporary"]).and_where(is("id", chat)), |r| Ok((get::<i64>(r, 0)?, get::<bool>(r, 1)?))).await? else { return Ok(false) };
    let id = add(t, "chats", ["user_id", "title", "tools_off", "sources", "updated", "temporary", "holds", "split"], [v(user), v(""), v(""), v(0i64), v(now()), v(temporary), v(chat), v(parent)]).await?;
    run(t, update("messages").value("chat_id", id).and_where(is("chat_id", chat)).and_where(Expr::col("id").gt(parent))).await?;
    Ok(true)
}

/// Deletes the versions that went on after a message that is gone.
async fn prune(t: &DatabaseTransaction, chat: i64) -> Result<()> {
    loop {
        let hidden = select("chats", ["id"]).and_where(is("holds", chat)).take();
        let kept = select("messages", ["id"]).cond_where(Condition::any().add(is("chat_id", chat)).add(Expr::col("chat_id").in_subquery(hidden))).take();
        // MySQL can't delete from a table that it reads in the same statement.
        let gone: Vec<i64> = list(t, select("chats", ["id"]).and_where(is("holds", chat)).and_where(Expr::col("split").ne(0i64)).and_where(Expr::col("split").not_in_subquery(kept)).limit(PAGE as u64), |r| get(r, 0)).await?;
        if gone.is_empty() { return Ok(()) }
        run(t, delete("chats").and_where(Expr::col("id").is_in(gone))).await?;
    }
}

/// The chats beside one lose what is deleted from it from `message` on.
async fn cut_beside(t: &DatabaseTransaction, chat: i64, message: i64) -> Result<()> {
    let both = || Expr::col("split").gte(message).and(is("beside", chat));
    run(t, delete("messages").and_where(Expr::col("chat_id").in_subquery(select("chats", ["id"]).and_where(both()).take()))).await?;
    run(t, update("chats").value("split", message - 1).and_where(both())).await?;
    Ok(())
}

/// Copies the messages of a chat up to `upto` to the end of another one. Returns how many.
async fn copy(t: &DatabaseTransaction, from: i64, upto: i64, to: i64) -> Result<usize> {
    let (mut after, mut n) = (0, 0);
    loop {
        let page = list(t, select("messages", ["id", "role", "server_id", "model", "created", "tokens", "took"]).and_where(is("chat_id", from)).and_where(Expr::col("id").gt(after)).and_where(Expr::col("id").lte(upto)).order_by("id", Order::Asc).limit(PAGE as u64),
            |r| Ok((get::<i64>(r, 0)?, get::<String>(r, 1)?, get::<Option<i64>>(r, 2)?, get::<Option<String>>(r, 3)?, get::<i64>(r, 4)?, get::<i64>(r, 5)?, get::<i64>(r, 6)?))).await?;
        let Some(last) = page.last() else { return Ok(n) };
        after = last.0;
        for (old, role, server, model, created, tokens, took) in page {
            // A call that waits for the user stays unanswered: the question to allow it belongs to the old message.
            let id = add(t, "messages", ["chat_id", "role", "server_id", "model", "created", "tokens", "took"], [v(to), v(role), v(server), v(model), v(created), v(tokens), v(took)]).await?;
            let parts = Query::select().expr(v(id)).columns(["seq", "kind", "meta", "body", "weight"]).from("message_parts").and_where(is("message_id", old)).take();
            let mut q = Query::insert().into_table("message_parts").columns(["message_id", "seq", "kind", "meta", "body", "weight"]).take();
            q.select_from(parts).map_err(|e| Error::Other(e.to_string()))?;
            run(t, &q).await?;
            n += 1;
        }
    }
}

/// A rewritten text is the text of the message.
fn shown(kind: &str) -> &str { if kind == REWRITTEN { "text" } else { kind } }
/// Thinking and rewritten texts stay in the history but aren't sent again.
fn weight(kind: &str, body: &str) -> i64 { if matches!(kind, "think" | "sign" | REWRITTEN) { 0 } else { body.len() as i64 } }

fn calendar_server(r: &QueryResult) -> Result<CalendarServer> { Ok(CalendarServer { id: get(r, 0)?, name: get(r, 1)?, address: get(r, 2)? }) }
fn calendar_accounts(user: i64) -> SelectStatement {
    let mine = |c: &'static str| ("calendar_accounts", c);
    Query::select().column(mine("id")).column(("calendar_servers", "name")).columns(["username", "secret", "home", "error"].map(mine)).from("calendar_accounts").inner_join("calendar_servers", Expr::col(("calendar_servers", "id")).equals(mine("server_id"))).and_where(is(mine("user_id"), user)).take()
}
fn calendar_account(r: &QueryResult) -> Result<CalendarAccount> { Ok(CalendarAccount { id: get(r, 0)?, server: get(r, 1)?, username: get(r, 2)?, secret: get(r, 3)?, home: get(r, 4)?, error: get(r, 5)? }) }
const CALENDAR: [&str; 8] = ["id", "account_id", "name", "color", "url", "version", "writable", "hidden"];
fn calendar(r: &QueryResult) -> Result<Calendar> { Ok(Calendar { id: get(r, 0)?, account: get(r, 1)?, name: get(r, 2)?, color: get(r, 3)?, url: get(r, 4)?, version: get(r, 5)?, writable: get(r, 6)?, hidden: get(r, 7)? }) }
const EVENT: [&str; 8] = ["id", "calendar_id", "url", "etag", "mark", "first", "last", "ics"];
fn event(r: &QueryResult) -> Result<Event> { Ok(Event { id: get(r, 0)?, calendar: get(r, 1)?, url: get(r, 2)?, etag: get(r, 3)?, mark: get(r, 4)?, first: get(r, 5)?, last: get(r, 6)?, ics: get(r, 7)? }) }

/// Only one request at a time writes to a message, so the next number can be read first.
async fn insert_part(c: &impl ConnectionTrait, message: i64, kind: &str, meta: Option<&str>, body: &str, weight: i64) -> Result<()> {
    let last: i64 = one(c, select("message_parts", ["seq"]).and_where(is("message_id", message)).order_by("seq", Order::Desc).limit(1), |r| get(r, 0)).await?.unwrap_or(-1);
    run(c, &insert("message_parts", ["message_id", "seq", "kind", "meta", "body", "weight"], [v(message), v(last + 1), v(kind), v(meta), v(body), v(weight)])).await?;
    Ok(())
}
