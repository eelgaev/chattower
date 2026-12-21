//! The tables, once for all databases. To change them after a release, add steps at the end
//! of `steps`; never edit or reorder old ones.

use super::{db::{add, get, one, run}, Error, Result};
use sea_orm::{sea_query::*, DatabaseConnection, DbBackend, TransactionTrait};

enum Step { Table(TableCreateStatement), Column(TableAlterStatement), Index(IndexCreateStatement), Insert(InsertStatement) }

/// Brings the database up to date.
pub async fn migrate(db: &DatabaseConnection) -> Result<()> {
    run(db, Table::create().table("schema_steps").if_not_exists().col(ColumnDef::new("step").big_integer().not_null().primary_key())).await?;
    let done = one(db, Query::select().expr(Func::coalesce([Expr::col("step").max(), Expr::val(0i64)])).from("schema_steps"), |r| get::<i64>(r, 0)).await?.unwrap_or(0) as usize;
    let steps = steps(db.get_database_backend() == DbBackend::MySql);
    if done > steps.len() { return Err(Error::Other("this database was made by a newer version of the app".into())) }
    // SQLite does all or nothing. MySQL can't undo a new table, so it goes on after the last finished step.
    let t = db.begin().await?;
    for (i, step) in steps.iter().enumerate().skip(done) {
        match step { Step::Table(s) => run(&t, s).await?, Step::Column(s) => run(&t, s).await?, Step::Index(s) => run(&t, s).await?, Step::Insert(s) => run(&t, s).await? };
        add(&t, "schema_steps", ["step"], [Expr::val(i as i64 + 1)]).await?;
    }
    Ok(t.commit().await?)
}

fn id() -> ColumnDef { ColumnDef::new("id").big_integer().not_null().auto_increment().primary_key().take() }
fn int(name: &'static str) -> ColumnDef { ColumnDef::new(name).big_integer().not_null().take() }
fn yes_no(name: &'static str) -> ColumnDef { ColumnDef::new(name).boolean().not_null().take() }
/// A short text that can be in an index; MySQL needs to know its longest size.
fn key(name: &'static str, max: u32) -> ColumnDef { ColumnDef::new(name).string_len(max).not_null().take() }
fn text(name: &'static str) -> ColumnDef { ColumnDef::new(name).text().not_null().take() }
/// More than the 64 KB of MySQL's normal texts. SQLite takes any type with "text" in its name.
fn long(name: &'static str) -> ColumnDef { ColumnDef::new(name).custom("mediumtext").not_null().take() }
/// The same column, but it may be empty. The last word about this wins.
fn maybe(mut c: ColumnDef) -> ColumnDef { c.null().take() }

fn steps(mysql: bool) -> Vec<Step> {
    let table = |name: &'static str, columns: Vec<ColumnDef>, links: &[(&'static str, &'static str, ForeignKeyAction)], primary: &[&'static str]| {
        let mut t = Table::create().table(name).if_not_exists().take();
        for c in columns { t.col(c); }
        for (from, to, then) in links { t.foreign_key(ForeignKey::create().from(name, *from).to(*to, "id").on_delete(*then)); }
        if !primary.is_empty() {
            let mut i = Index::create();
            for c in primary { i.col(*c); }
            t.primary_key(&mut i);
        }
        // Texts are compared letter by letter, as SQLite does it.
        if mysql { t.engine("InnoDB").character_set("utf8mb4").collate("utf8mb4_bin"); }
        Step::Table(t)
    };
    let index = |name: &'static str, table: &'static str, columns: &[&'static str], unique: bool| {
        let mut i = Index::create().name(name).table(table).take();
        for c in columns { i.col(*c); }
        if unique { i.unique(); }
        Step::Index(i)
    };
    let insert = |table: &'static str, columns: &[&'static str], rows: Vec<Vec<Expr>>| {
        let mut q = Query::insert().into_table(table).columns(columns.iter().copied()).take();
        for r in rows { q.values_panic(r); }
        Step::Insert(q)
    };
    // The rows that are already there get the default, so the column needs one or has to be `maybe`.
    let column = |table: &'static str, c: ColumnDef| Step::Column(Table::alter().table(table).add_column(c).take());
    use ForeignKeyAction::{Cascade, SetNull};
    vec![
        // `token_limit` is per month; empty uses the default from the settings, 0 is unlimited.
        // `vouched` if the email address is certainly theirs. Anybody can sign up with any address.
        table("users", vec![id(), key("email", 255), key("password", 255), yes_no("admin"), yes_no("disabled"), yes_no("vouched"), maybe(int("token_limit")), int("created")], &[], &[]),
        index("users_email", "users", &["email"], true),
        table("sessions", vec![key("token_hash", 128), int("user_id"), int("expires")], &[("user_id", "users", Cascade)], &["token_hash"]),
        index("sessions_by_user", "sessions", &["user_id"], false),
        table("settings", vec![key("name", 64), long("value")], &[], &["name"]),
        // Group 1 is everyone. Permissions only add up: a user may do what any of their groups may do.
        table("groups", vec![id(), key("name", 255)], &[], &[]),
        index("groups_name", "groups", &["name"], true),
        insert("groups", &["id", "name"], vec![vec![Expr::val(1i64), Expr::val("Everyone")]]),
        table("group_members", vec![int("group_id"), int("user_id")], &[("group_id", "groups", Cascade), ("user_id", "users", Cascade)], &["group_id", "user_id"]),
        index("members_by_user", "group_members", &["user_id"], false),
        // `what` is a feature ('files', 'web_search', 'images', 'speech', 'code', 'git') or one thing ('server:3', 'tools:2', 'base:4').
        table("grants", vec![int("group_id"), key("what", 64)], &[("group_id", "groups", Cascade)], &["group_id", "what"]),
        // Files, search, images, speech and code are off until an admin sets them up; from then on they are for everyone, unless the admin changes this.
        insert("grants", &["group_id", "what"], vec![vec![Expr::val(1i64), Expr::val("files")], vec![Expr::val(1i64), Expr::val("web_search")], vec![Expr::val(1i64), Expr::val("share")], vec![Expr::val(1i64), Expr::val("images")], vec![Expr::val(1i64), Expr::val("speech")], vec![Expr::val(1i64), Expr::val("code")]]),
        // `month` is like 202612.
        table("token_usage", vec![int("user_id"), int("month"), int("tokens")], &[("user_id", "users", Cascade)], &["user_id", "month"]),
        table("llm_servers", vec![id(), text("name"), key("kind", 64), text("base_url"), text("api_key"), maybe(text("default_model"))], &[], &[]),
        // What an admin corrected by hand. Empty means: use what the server reports.
        table("model_settings", vec![int("server_id"), key("model", 500), maybe(int("context")), maybe(yes_no("vision")), maybe(yes_no("audio")), maybe(yes_no("video")), maybe(yes_no("tools"))], &[("server_id", "llm_servers", Cascade)], &["server_id", "model"]),
        // MCP servers. Their tools are read again every few minutes. A new list is written under the
        // next generation, and replaces the old one only when it is complete. `prefix` starts the names that models see.
        table("tool_servers", vec![id(), text("name"), key("prefix", 255), text("url"), text("api_key"), key("protocol", 64), int("generation"), int("checked"), maybe(text("error"))], &[], &[]),
        index("tool_servers_prefix", "tool_servers", &["prefix"], true),
        // `alias` is prefix and name, with only the characters every LLM API accepts; `input` is a JSON schema.
        table("tools", vec![id(), int("server_id"), int("generation"), text("name"), key("alias", 255), long("description"), long("input")], &[("server_id", "tool_servers", Cascade)], &[]),
        index("tools_alias", "tools", &["server_id", "generation", "alias"], true),
        table("projects", vec![id(), int("user_id"), text("name"), text("instructions")], &[("user_id", "users", Cascade)], &[]),
        index("projects_by_user", "projects", &["user_id"], false),
        // `tools_off` is what the user switched off here, like 'web_search tools:2';
        // `sources` is the number of web pages found so far, for citing them.
        // For comparing models, a chat can be `beside` another one. It begins with the messages of that chat up to number `split`.
        table("chats", vec![id(), int("user_id"), maybe(int("project_id")), text("title"), maybe(int("server_id")), maybe(text("model")), key("tools_off", 1000), int("sources"), int("updated"), maybe(int("beside")), int("split").default(0).take()],
            &[("user_id", "users", Cascade), ("project_id", "projects", SetNull), ("server_id", "llm_servers", SetNull), ("beside", "chats", Cascade)], &[]),
        index("chats_by_user", "chats", &["user_id", "updated"], false),
        index("chats_by_project", "chats", &["project_id"], false),
        index("chats_by_server", "chats", &["server_id"], false),
        index("chats_beside", "chats", &["beside"], false),
        // `server_id` and `model` are who wrote it; a chat can switch at any time. The server may be gone by now.
        table("messages", vec![id(), int("chat_id"), key("role", 32), maybe(int("server_id")), maybe(text("model")), int("created")], &[("chat_id", "chats", Cascade)], &[]),
        index("messages_by_chat", "messages", &["chat_id", "id"], false),
        // A message is a row of blocks: text, thinking, files, tool calls and their results.
        // A block is cut into pieces of at most 4 KB, so nothing long ever has to be in memory at once.
        // `meta` is JSON on the first piece of a block and empty on the pieces that continue it.
        // `weight` is the bytes it adds to a request, for fitting a chat into a model.
        table("message_parts", vec![int("message_id"), int("seq"), key("kind", 32), maybe(long("meta")), text("body"), int("weight")], &[("message_id", "messages", Cascade)], &["message_id", "seq"]),
        // Knowledge bases: documents that admins collect for groups. The grant is 'base:3'.
        table("bases", vec![id(), text("name"), text("description")], &[], &[]),
        // The files of projects, which belong to a user, and those of knowledge bases, which belong to nobody.
        // `id` is random, and also the name on disk. `mime` is '' until the upload is complete.
        // `size` is the file itself, and `text` the bytes after it on disk: what is written in a PDF.
        // `loose` is since when the file has no place; such files get deleted.
        // `indexed` says what made the vectors for the search by meaning; '' is nothing.
        table("files", vec![key("id", 128), maybe(int("user_id")), maybe(int("project_id")), maybe(int("base_id")), text("name"), key("mime", 255), int("size"), int("text"), maybe(int("loose")), key("indexed", 64).default("").take()],
            &[("user_id", "users", SetNull), ("project_id", "projects", SetNull), ("base_id", "bases", SetNull)], &["id"]),
        index("files_by_user", "files", &["user_id"], false),
        index("files_by_project", "files", &["project_id"], false),
        index("files_by_base", "files", &["base_id"], false),
        index("files_by_loose", "files", &["loose"], false),
        // How much a model should think in this chat: 'low', 'medium', 'high', or '' for what the model does by itself.
        column("chats", key("effort", 16).default("").take()),
        // When users are asked before a tool runs: 'never', 'changes' (unless the tool says it only reads) or 'always'.
        column("tool_servers", key("ask", 16).default("changes").take()),
        // The tool says that it only reads.
        column("tools", yes_no("reads").default(false).take()),
        // The number of the call in this reply that waits for the user's answer.
        column("messages", maybe(int("waits"))),
        // Deleted when its user leaves it, or a day later. It is in no list and no search.
        column("chats", yes_no("temporary").default(false).take()),
        // The user or an LLM chose the title. Until then, it is the beginning of the first message.
        column("chats", yes_no("titled").default(false).take()),
        // Texts that users put into a message by typing `/` and the name. Without a user, they are for everyone.
        table("prompts", vec![id(), maybe(int("user_id")), key("name", 64), long("text")], &[("user_id", "users", Cascade)], &[]),
        index("prompts_by_user", "prompts", &["user_id"], false),
        // How many tokens a reply has, and how many milliseconds the model took to write them.
        column("messages", int("tokens").default(0).take()),
        column("messages", int("took").default(0).take()),
        // Something from the web or a tool server was read in this chat.
        column("chats", yes_no("outside").default(false).take()),
        // With a description of when to use it, it is a skill: models read it by themselves, and `/` doesn't offer it.
        column("prompts", maybe(text("description"))),
        // What models keep in mind about a user, if the user wants that.
        table("memories", vec![id(), int("user_id"), text("text")], &[("user_id", "users", Cascade)], &[]),
        index("memories_by_user", "memories", &["user_id"], false),
        column("users", yes_no("memory").default(true).take()),
        // `due` is a day like 2026-12-31.
        table("tasks", vec![id(), int("user_id"), text("title"), text("notes"), maybe(key("due", 10)), yes_no("done")], &[("user_id", "users", Cascade)], &[]),
        index("tasks_by_user", "tasks", &["user_id", "done"], false),
        // Links to chats. `id` is random and secret. Messages after `upto` aren't shared yet.
        // `public` is for people without an account, and only works while the admin allows it.
        table("shares", vec![key("id", 64), int("chat_id"), int("upto"), yes_no("public")], &[("chat_id", "chats", Cascade)], &["id"]),
        index("shares_by_chat", "shares", &["chat_id"], true),
        table("comments", vec![id(), key("share_id", 64), int("message_id"), int("user_id"), text("text"), int("created")], &[("share_id", "shares", Cascade), ("message_id", "messages", Cascade), ("user_id", "users", Cascade)], &[]),
        index("comments_by_share", "comments", &["share_id"], false),
        index("comments_by_message", "comments", &["message_id"], false),
        index("comments_by_user", "comments", &["user_id"], false),
        // Services that people can sign in with. `subject` is the hash of how a service calls somebody.
        table("sso_servers", vec![id(), text("name"), key("kind", 64), text("address"), text("issuer"), text("client_id"), text("secret"), text("begin"), text("token"), text("about"), yes_no("basic"), text("domains"), yes_no("joins")], &[], &[]),
        table("sso_users", vec![int("server_id"), key("subject", 128), int("user_id")], &[("server_id", "sso_servers", Cascade), ("user_id", "users", Cascade)], &["server_id", "subject"]),
        index("sso_by_user", "sso_users", &["user_id"], false),
        // The clock of the user, like Europe/Berlin. Empty until a browser has said it.
        column("users", key("zone", 64).default("").take()),
        // CalDAV servers. Admins choose them, so that nobody can make the app call any address they like.
        table("calendar_servers", vec![id(), text("name"), text("address")], &[], &[]),
        // `home` is where the server lists the calendars of this user. `error` says why the last sync failed.
        table("calendar_accounts", vec![id(), int("user_id"), int("server_id"), text("username"), text("secret"), text("home"), text("error")], &[("user_id", "users", Cascade), ("server_id", "calendar_servers", Cascade)], &[]),
        index("calendar_accounts_by_user", "calendar_accounts", &["user_id"], false),
        index("calendar_accounts_by_server", "calendar_accounts", &["server_id"], false),
        // Without an account, the calendar is only here. `version` changes on the server with every change in it.
        table("calendars", vec![id(), int("user_id"), maybe(int("account_id")), text("name"), key("color", 16), text("url"), text("version"), yes_no("writable"), yes_no("hidden")], &[("user_id", "users", Cascade), ("account_id", "calendar_accounts", Cascade)], &[]),
        index("calendars_by_user", "calendars", &["user_id"], false),
        index("calendars_by_account", "calendars", &["account_id"], false),
        // `ics` is the event itself, and is empty if it was too large. `first` and `last` are when it begins and ends,
        // and without `last`, it repeats forever. `place` is the hash of `url`, and `mark` one of `url` and `etag`.
        table("events", vec![id(), int("calendar_id"), text("url"), key("place", 64), text("etag"), int("mark"), int("first"), maybe(int("last")), long("ics")], &[("calendar_id", "calendars", Cascade)], &[]),
        index("events_by_place", "events", &["calendar_id", "place"], true),
        index("events_by_calendar", "events", &["calendar_id"], false),
        // Where Claude Code is. Each of its users has their own key.
        column("llm_servers", key("program", 500).default("").take()),
        table("user_keys", vec![int("server_id"), int("user_id"), text("secret")], &[("server_id", "llm_servers", Cascade), ("user_id", "users", Cascade)], &["server_id", "user_id"]),
        index("user_keys_by_user", "user_keys", &["user_id"], false),
        // Git repositories of projects. `id` is random, and also the name of the folder on disk. `at` is the branch or tag, like refs/heads/main,
        // and '' until it was there for the first time; `head` is its commit, and `dated` when that was made. Without a project, it gets deleted.
        table("repos", vec![key("id", 128), maybe(int("project_id")), text("name"), text("url"), text("secret"), text("at"), key("head", 64), int("dated"), int("synced"), int("size"), text("error")], &[("project_id", "projects", SetNull)], &["id"]),
        index("repos_by_project", "repos", &["project_id"], false),
        insert("grants", &["group_id", "what"], vec![vec![Expr::val(1i64), Expr::val("git")]]),
        // Mixed mode: a second model writes the final text from the draft of the first one, in `language` if it isn't empty.
        // Without a `writer_server`, it is off.
        column("chats", maybe(int("writer_server"))),
        column("chats", maybe(text("writer_model"))),
        column("chats", key("language", 64).default("").take()),
        // What new chats of a project begin with. Without `server_id`, it's whatever the user had last. `bases` are the ids of the only
        // knowledge bases that its chats use, with spaces between them; without it, they use all.
        column("projects", maybe(int("server_id"))),
        column("projects", maybe(text("model"))),
        column("projects", maybe(text("bases"))),
        // Who else works in a project. Those who may change it can do everything but delete it and share it.
        table("project_users", vec![int("project_id"), int("user_id"), yes_no("changes")], &[("project_id", "projects", Cascade), ("user_id", "users", Cascade)], &["project_id", "user_id"]),
        index("project_users_by_user", "project_users", &["user_id"], false),
        table("project_groups", vec![int("project_id"), int("group_id"), yes_no("changes")], &[("project_id", "projects", Cascade), ("group_id", "groups", Cascade)], &["project_id", "group_id"]),
        index("project_groups_by_group", "project_groups", &["group_id"], false),
        // With a project, models keep it in mind in all of its chats, and not about the user. It belongs to the owner of the project.
        column("memories", maybe(int("project_id"))),
        // Earlier versions of the messages of chat `holds`: they go on after its message `split`, or from the beginning with 0.
        // Such a chat is in no list. Switching versions moves the messages between it and that chat.
        column("chats", maybe(int("holds"))),
        index("chats_holds", "chats", &["holds", "split"], false),
        // How many tokens of the model's context the chat filled at the end of this reply: the question with everything before it,
        // and the answer. The server's own count, or an estimate when it sends none.
        column("messages", maybe(int("context"))),
        // A new account whose email address isn't confirmed yet, while the admin wants that. Its password doesn't work until then.
        column("users", yes_no("unverified").default(false).take()),
        // Two-factor sign-in: the secret of the authenticator app in hex, empty when it is off; `totp_new` while it is being set up.
        // `totp_step` is the time step of the last code that worked, so a code works once. After every 5 wrong codes in a row,
        // the second step is closed until `second_wait`.
        column("users", key("totp", 64).default("").take()),
        column("users", key("totp_new", 64).default("").take()),
        column("users", int("totp_step").default(0).take()),
        column("users", int("second_fails").default(0).take()),
        column("users", int("second_wait").default(0).take()),
        // Codes for when the phone is gone. Each works once; only hashes are kept.
        table("backup_codes", vec![int("user_id"), key("hash", 64)], &[("user_id", "users", Cascade)], &["user_id", "hash"]),
        // `credential` is the id the browser gives, in base64url, and `credential_hash` its SHA-256 for finding it.
        // `public_key` is in hex, `sign_count` what the passkey counted last. `used` is 0 until it was used.
        table("passkeys", vec![id(), int("user_id"), key("credential_hash", 64), text("credential"), text("public_key"), int("sign_count"), text("name"), int("created"), int("used")], &[("user_id", "users", Cascade)], &[]),
        index("passkeys_credential", "passkeys", &["credential_hash"], true),
        index("passkeys_by_user", "passkeys", &["user_id"], false),
        // Proofs that work once and not for long: links in emails ('reset', 'verify'), the second step of signing in ('second'),
        // and challenges for passkeys ('passkey', 'passkey_add'). `hash` is the SHA-256 of what the browser has. `data` is what
        // belongs to it, like the challenge for a passkey in the second step; `tries` counts wrong guesses.
        table("tickets", vec![key("hash", 64), key("kind", 16), maybe(int("user_id")), text("data"), int("tries"), int("expires")], &[("user_id", "users", Cascade)], &["hash"]),
        index("tickets_by_expiry", "tickets", &["expires"], false),
        index("tickets_by_user", "tickets", &["user_id", "kind"], false),
        // Emails sent, for limits: `who` is 'u:' and a user, 'a:' and the hash of an address, or 'all'.
        table("sent_mails", vec![id(), key("who", 80), int("at")], &[], &[]),
        index("sent_mails_by_who", "sent_mails", &["who", "at"], false),
        // Sign in with Apple: the team, and the key that signs our part.
        column("sso_servers", key("team_id", 64).default("").take()),
        column("sso_servers", key("key_id", 64).default("").take()),
        // Keys with which other programs use the API in the name of a user. Only a hash of the key is kept, and its `hint`
        // shows its beginning and end. `used` is when it last worked, to the minute.
        table("api_keys", vec![id(), int("user_id"), text("name"), key("hash", 128), key("hint", 32), int("created"), maybe(int("used"))], &[("user_id", "users", Cascade)], &[]),
        index("api_keys_hash", "api_keys", &["hash"], true),
        index("api_keys_by_user", "api_keys", &["user_id"], false),
        // Whether users are asked before a tool runs. Without a user, it is the admin's rule for everyone: 'ask' every time, or 'allow'.
        // With one, that user allows it for themselves ('allow'). Without a server, it is a tool of the app itself; `name` is the tool's own name.
        table("tool_rules", vec![id(), maybe(int("user_id")), maybe(int("server_id")), key("name", 200), key("rule", 16)], &[("user_id", "users", Cascade), ("server_id", "tool_servers", Cascade)], &[]),
        index("tool_rules_by_name", "tool_rules", &["name", "server_id"], false),
        index("tool_rules_by_user", "tool_rules", &["user_id"], false),
        // SAML: the address of this site as the admin saved it, like https://chat.example. It is our name at the identity
        // provider and where its answers go, so it can't come from the browser, which could name another site.
        column("sso_servers", key("site", 300).default("").take()),
        // Wrong passwords in a row for one typed address, whether it has an account or not. `who` is a hash of the address.
        // Passwords for it aren't checked until `closed_until`; `failed_at` is the last wrong one, and old rows go.
        table("password_fails", vec![key("who", 64), int("fails"), int("closed_until"), int("failed_at")], &[], &["who"]),
        index("password_fails_by_time", "password_fails", &["failed_at"], false),
    ]
}
