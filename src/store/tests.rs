//! The contract of `Store`. Every test runs on SQLite, and with `make test-mysql` also on MySQL or MariaDB.
use super::*;

async fn with_admin(s: Store) -> (Store, i64) {
    let me = s.create_first_admin("a@x", "hash").await.unwrap().unwrap();
    (s, me)
}

/// An empty database on the server that tests/mysql.py started, if it did.
async fn mysql(name: &str) -> Option<Store> {
    use sea_orm::ConnectionTrait;
    let url = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/target/test-mysql/server.url")).ok()?;
    let server = sea_orm::Database::connect(url.trim()).await.unwrap();
    // The builder has no way to create a whole database.
    server.execute_unprepared(&format!("CREATE DATABASE {name}")).await.unwrap();
    Some(Store::mysql(&format!("{}{name}", url.trim()), 4).await.unwrap())
}

impl Store {
    /// A search that nobody cancels.
    async fn find(&self, user: i64, text: &str) -> Result<Vec<Hit>> { Ok(self.search(user, text, std::future::pending()).await?.expect("not cancelled")) }
}

macro_rules! both {
    ($name:ident, $s:ident, $me:pat, $test:block) => {
        mod $name {
            use super::*;
            #[tokio::test]
            async fn sqlite() { let ($s, $me) = with_admin(Store::sqlite(":memory:", None).await.unwrap()).await; $test }
            #[tokio::test]
            async fn mysql() { let Some(s) = super::mysql(stringify!($name)).await else { return }; let ($s, $me) = with_admin(s).await; $test }
        }
    };
}

async fn all(s: &Store, chat: impl Into<Log> + Copy, upto: i64) -> Vec<(String, String, String)> {
    let (mut out, mut at) = (Vec::<(String, String, String)>::new(), (0, -1));
    loop {
        let page = s.parts(chat, upto, at).await.unwrap();
        let Some(last) = page.last() else { return out };
        at = (last.message_id, last.seq);
        for p in page { if p.meta.is_some() { out.push((p.role, p.kind, p.body)) } else { out.last_mut().unwrap().2 += &p.body } }
    }
}

both!(accounts_and_sessions, s, id, {
    assert!(s.has_users().await.unwrap());
    assert_eq!(s.create_first_admin("b@x", "hash").await.unwrap(), None, "only one first admin");
    assert_eq!(s.password_of("a@x").await.unwrap(), Some((id, "hash".into())));
    assert!(matches!(s.create_user("a@x", "h", false).await, Err(Error::Duplicate)));
    s.create_session("live", id, i64::MAX - 1).await.unwrap();
    assert_eq!(s.session_user("live", 99).await.unwrap(), Some(User { id, email: "a@x".into(), admin: true }));
    assert_eq!(s.session_user("live", i64::MAX - 1).await.unwrap(), None, "expired");
    s.delete_session("live").await.unwrap();
    assert_eq!(s.session_user("live", 1).await.unwrap(), None);
});

both!(one_admin_always_stays, s, a, {
    assert!(!s.update_user(a, false, false, None, &[]).await.unwrap(), "the only admin can't step down");
    assert!(!s.update_user(a, true, true, None, &[]).await.unwrap(), "or be disabled");
    assert!(!s.delete_user(a).await.unwrap(), "or be deleted");
    let b = s.create_user("b@x", "h", true).await.unwrap();
    s.create_session("t", a, i64::MAX).await.unwrap();
    assert!(s.update_user(a, true, true, Some(5), &[]).await.unwrap());
    assert_eq!(s.session_user("t", 1).await.unwrap(), None, "a disabled user is signed out");
    assert_eq!(s.password_of("a@x").await.unwrap(), None, "and can't sign in");
    assert!(!s.delete_user(b).await.unwrap(), "a disabled admin doesn't count");
    assert!(s.delete_user(a).await.unwrap());
});

both!(pictures_are_found_in_their_chat, s, me, {
    let (a, b) = (s.create_chat(me, None, None, None, false).await.unwrap(), s.create_chat(me, None, None, None, false).await.unwrap());
    let m = s.add_message(a, "user", None).await.unwrap();
    s.add_block(m, "file", r#"{"id":700012345,"name":"a.png","mime":"image/png","size":4}"#, "a.png").await.unwrap();
    s.add_block(m, "result", r#"{"id":"c","made":{"id":900054321,"mime":"image/png","size":4}}"#, "done").await.unwrap();
    s.add_block(m, "text", r#"{"id":5,"x":1}"#, "").await.unwrap();
    assert!(s.picture(a, 700012345).await.unwrap().unwrap().contains("a.png"));
    assert!(s.picture(a, 900054321).await.unwrap().unwrap().contains("made"));
    for (chat, id) in [(b, 700012345), (a, 12345), (a, 70001234), (a, 5)] { assert_eq!(s.picture(chat, id).await.unwrap(), None, "{id}") }
});

both!(groups_give_permissions, s, _, {
    let u = s.create_user("u@x", "h", false).await.unwrap();
    let g = s.create_group("team").await.unwrap();
    s.update_group(g, "team", &["web_search".into()]).await.unwrap();
    assert!(s.may(u, "files").await.unwrap() && s.may(u, "web_search").await.unwrap(), "what an admin sets up is for everyone at first");
    s.update_group(EVERYONE, "Everyone", &[]).await.unwrap();
    assert!(!s.may(u, "web_search").await.unwrap());
    s.update_user(u, false, false, None, &[g, EVERYONE, 999]).await.unwrap();
    assert!(s.may(u, "web_search").await.unwrap());
    assert!(!s.may(u, "files").await.unwrap());
    s.update_group(EVERYONE, "Everyone", &["files".into()]).await.unwrap();
    assert!(s.may(u, "files").await.unwrap());
    assert_eq!(s.grants_of(u).await.unwrap(), ["files", "web_search"]);
    assert_eq!(s.users(0, 0).await.unwrap().last().unwrap().groups, [g], "no unknown groups, and everyone is not listed");
    assert!(!s.delete_group(EVERYONE).await.unwrap());
    assert!(s.delete_group(g).await.unwrap());
    assert!(!s.may(u, "web_search").await.unwrap());
});

both!(servers_and_who_may_use_them, s, me, {
    let u = s.create_user("u@x", "h", false).await.unwrap();
    let v = s.add_server(&Server { name: "home".into(), kind: "other".into(), base_url: "http://x/v1".into(), api_key: "key".into(), ..Server::default() }).await.unwrap();
    assert_eq!(s.server(v).await.unwrap().unwrap().api_key, "key");
    assert!(s.may(u, &format!("server:{v}")).await.unwrap(), "new servers are for everyone");
    for k in ["a", "b"] { s.set_user_key(v, u, k).await.unwrap(); }
    s.set_user_key(v, me, "c").await.unwrap();
    s.set_user_key(v, me, "").await.unwrap();
    assert_eq!((s.user_key(v, u).await.unwrap().as_deref(), s.user_key(v, me).await.unwrap()), (Some("b"), None));
    let mut now = Server { name: "new".into(), api_key: "other".into(), ..s.server(v).await.unwrap().unwrap() };
    assert!(s.update_server(&now, true).await.unwrap());
    assert_eq!((s.server(v).await.unwrap().unwrap().api_key, s.user_key(v, u).await.unwrap()), ("key".into(), Some("b".into())));
    now.base_url = "http://y/v1".into();
    assert!(s.update_server(&now, false).await.unwrap());
    assert_eq!((s.server(v).await.unwrap().unwrap().api_key, s.user_key(v, u).await.unwrap()), ("other".into(), None), "a key is only for the address it was entered for");
    s.set_user_key(v, u, "d").await.unwrap();
    let c = s.create_chat(me, Some(v), Some("m"), None, false).await.unwrap();
    assert!(s.delete_server(v).await.unwrap());
    assert_eq!(s.user_key(v, u).await.unwrap(), None);
    assert_eq!(s.chat(me, c).await.unwrap().unwrap().server_id, None, "the chat stays");
    assert!(!s.may(u, &format!("server:{v}")).await.unwrap(), "a later server must not inherit permissions");
});

both!(tokens_are_counted_per_month, s, me, {
    s.add_tokens(me, 202612, 10).await.unwrap();
    s.add_tokens(me, 202612, 5).await.unwrap();
    s.add_tokens(me, 202701, 1).await.unwrap();
    assert_eq!(s.tokens(me, 202612).await.unwrap(), (15, None));
    assert_eq!(s.users(0, 202701).await.unwrap()[0].used, 1);
});

both!(chats_and_projects_belong_to_their_user, s, me, {
    let other = s.create_user("u@x", "h", false).await.unwrap();
    let f = s.create_project(me, "work", "").await.unwrap();
    let c = s.create_chat(me, None, None, Some(f), false).await.unwrap();
    assert!(s.chat(other, c).await.unwrap().is_none());
    assert!(!s.delete_chat(other, c).await.unwrap());
    assert!(!s.delete_project(other, f).await.unwrap());
    assert!(s.projects(other).await.unwrap().is_empty());
    let d = s.create_chat(other, None, None, Some(f), false).await.unwrap();
    assert_eq!(s.chat(other, d).await.unwrap().unwrap().project_id, None, "not into somebody else's project");
    assert!(!s.organize_chat(other, d, "t", Some(f)).await.unwrap());
    assert!(s.organize_chat(me, c, "new title", None).await.unwrap());
    assert_eq!(s.chat(me, c).await.unwrap().unwrap().title, "new title");
    assert!(s.organize_chat(me, c, "new title", Some(f)).await.unwrap());
    assert!(s.delete_project(me, f).await.unwrap());
    assert_eq!(s.chats(me, 0).await.unwrap()[0].project_id, None, "deleting a project keeps its chats");
    assert!(s.delete_chat(me, c).await.unwrap());
});

both!(a_reply_can_wait_for_its_user, s, me, {
    let c = s.create_chat(me, None, None, None, false).await.unwrap();
    let q = s.post(c, &[], "go").await.unwrap();
    assert_eq!(s.waiting(c).await.unwrap(), None);
    let a = s.add_message(c, "assistant", Some((7, "m"))).await.unwrap();
    s.add_block(a, "text", "{}", "let me").await.unwrap();
    s.add_block(a, "call", "{}", "{}").await.unwrap();
    s.set_waits(a, Some(1)).await.unwrap();
    assert_eq!(s.waiting(c).await.unwrap(), Some(Waiting { question: q, message: a, seq: 1, server: Some(7), model: Some("m".into()) }));
    s.set_waits(a, None).await.unwrap();
    assert_eq!(s.waiting(c).await.unwrap(), None, "answered");
    s.set_waits(a, Some(1)).await.unwrap();
    s.post(c, &[], "never mind").await.unwrap();
    assert_eq!(s.waiting(c).await.unwrap(), None, "the chat went on");
    assert!(s.set_effort(me, c, "low").await.unwrap());
    assert_eq!(s.chat(me, c).await.unwrap().unwrap().effort, "low");
});

both!(prompts_belong_to_someone_or_to_everyone, s, me, {
    let you = s.create_user("b@x", "hash", false).await.unwrap();
    let user = |id, admin| User { id, email: String::new(), admin };
    let (admin, other) = (user(me, true), user(you, false));
    let all = s.add_prompt(None, "all", None, "for all").await.unwrap();
    let mine = s.add_prompt(Some(you), "mine", None, "שלום").await.unwrap();
    let names = async |u| s.prompts(u, false).await.unwrap().into_iter().map(|p| (p.name, p.everyone)).collect::<Vec<_>>();
    assert_eq!(names(you).await, [("all".to_owned(), true), ("mine".to_owned(), false)]);
    assert_eq!(names(me).await, [("all".to_owned(), true)]);
    assert_eq!(s.prompt_text(you, mine).await.unwrap().as_deref(), Some("שלום"));
    assert_eq!(s.prompt_text(me, mine).await.unwrap(), None, "not even for admins");
    assert!(!s.update_prompt(&other, all, Some(you), "x", None, "x").await.unwrap() && !s.delete_prompt(&other, all).await.unwrap() && !s.delete_prompt(&admin, mine).await.unwrap());
    assert!(s.update_prompt(&admin, all, Some(me), "own", None, "x").await.unwrap());
    assert_eq!(names(you).await, [("mine".to_owned(), false)]);
    assert!(s.delete_prompt(&admin, all).await.unwrap() && s.delete_prompt(&other, mine).await.unwrap());
});

both!(temporary_chats_are_in_no_list, s, me, {
    let c = s.create_chat(me, None, None, None, true).await.unwrap();
    s.post(c, &[], "secret word").await.unwrap();
    assert!(s.chat(me, c).await.unwrap().unwrap().temporary);
    assert!(s.chats(me, 0).await.unwrap().is_empty() && s.find(me, "secret").await.unwrap().is_empty());
    assert!(s.old_temporary(0).await.unwrap().is_empty());
    let kept = s.create_chat(me, None, None, None, false).await.unwrap();
    assert_eq!(s.old_temporary(i64::MAX).await.unwrap(), [(me, c)]);
    assert_eq!(s.chats(me, 0).await.unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), [kept]);
});

both!(people_win_over_automatic_titles, s, me, {
    let title = async |c| { let c = s.chat(me, c).await.unwrap().unwrap(); (c.title, c.titled) };
    let c = s.create_chat(me, None, None, None, false).await.unwrap();
    let q = Some(s.post(c, &[], "hello there").await.unwrap());
    assert_eq!(s.last_question(c).await.unwrap(), q);
    let f = s.create_project(me, "f", "").await.unwrap();
    assert!(s.organize_chat(me, c, "hello there", Some(f)).await.unwrap());
    assert_eq!(title(c).await, ("hello there".into(), false), "moving it is not a new title");
    assert!(s.auto_title(c, "Greeting").await.unwrap() && !s.auto_title(c, "Again").await.unwrap());
    let c = s.create_chat(me, None, None, None, false).await.unwrap();
    assert!(s.organize_chat(me, c, "Mine", None).await.unwrap() && !s.auto_title(c, "Other").await.unwrap());
    assert_eq!(title(c).await, ("Mine".into(), true));
});

both!(messages_survive_splitting, s, me, {
    let c = s.create_chat(me, None, None, None, false).await.unwrap();
    assert_eq!(s.unanswered(c).await.unwrap(), None);
    let long = "שלום 👋 ".repeat(3000);
    let q = s.post(c, &[], &long).await.unwrap();
    assert_eq!(s.unanswered(c).await.unwrap(), Some(q));
    let a = s.add_message(c, "assistant", Some((7, "m"))).await.unwrap();
    s.add_block(a, "text", "{}", "he").await.unwrap();
    s.add_piece(a, "text", "llo").await.unwrap();
    s.add_block(a, "text", "{}", "again").await.unwrap();
    assert_eq!(s.unanswered(c).await.unwrap(), None);
    let t = |r: &str, b: &str| (r.to_owned(), "text".to_owned(), b.to_owned());
    assert_eq!(all(&s, c, i64::MAX).await, [t("user", &long), t("assistant", "hello"), t("assistant", "again")]);
    assert_eq!(all(&s, c, q).await.len(), 1);
    let part = s.parts(c, i64::MAX, (a, -1)).await.unwrap().remove(0);
    assert_eq!((part.server_id, part.model.as_deref()), (Some(7), Some("m")));
    assert!(s.chats(me, 0).await.unwrap()[0].title.starts_with("שלום"));
    assert_eq!(s.sizes(c, i64::MAX).await.unwrap(), [(a, "assistant".into(), 10), (q, "user".into(), long.len() as i64)]);
    s.delete_from(c, a).await.unwrap();
    assert_eq!(s.unanswered(c).await.unwrap(), Some(q));
});

both!(search_finds_only_own_chats, s, me, {
    let other = s.create_user("u@x", "h", false).await.unwrap();
    for (u, text) in [(me, "the quick brown fox"), (me, "שלום לכולם"), (other, "the quick secret")] {
        let c = s.create_chat(u, None, None, None, false).await.unwrap();
        let m = s.post(c, &[], text).await.unwrap();
        s.add_block(m, "think", "{}", "quick thought").await.unwrap();
    }
    assert_eq!(s.find(me, "QUI brown").await.unwrap().len(), 1, "any letter case, and the start of a word is enough");
    assert_eq!(s.find(me, "שלום").await.unwrap().len(), 1);
    assert_eq!(s.find(me, "secret").await.unwrap(), []);
    assert_eq!(s.find(me, "thought").await.unwrap(), []);
    for odd in ["", "\"", "* OR", "a:b", "NEAR(", "-"] { s.find(me, odd).await.unwrap(); }
    assert_eq!(s.find(me, "ROWN fo").await.unwrap()[0].text, "the quick brown fox");
    let umlaut = s.create_chat(me, None, None, None, false).await.unwrap();
    s.post(umlaut, &[], "Über die Brücke").await.unwrap();
    assert_eq!((s.find(me, "über").await.unwrap().len(), s.find(me, "ÜBER").await.unwrap().len()), (1, 1), "also in other alphabets");
    let c = s.find(me, "fox").await.unwrap()[0].chat_id;
    s.delete_chat(me, c).await.unwrap();
    assert_eq!(s.find(me, "fox").await.unwrap(), []);
});

/// Batches of 3 chats, to see what happens where they meet.
const THREES: db::Pace = db::Pace { size: 3, least: 3, most: 3 };

both!(search_goes_through_all_batches, s, me, {
    let other = s.create_user("u@x", "h", false).await.unwrap();
    let mut mine = Vec::new();
    // Many are made in the same second, so the order within one second has to hold too.
    for i in 0..40 {
        let c = s.create_chat(if i % 4 == 3 { other } else { me }, None, None, None, false).await.unwrap();
        s.post(c, &[], if i % 2 == 0 { "an even zebra" } else { "an odd one" }).await.unwrap();
        if i % 4 != 3 { mine.push((c, i)) }
    }
    let ids = async |text: &str| s.search_by(me, text, std::future::pending(), THREES).await.unwrap().unwrap().into_iter().map(|h| h.chat_id).collect::<Vec<_>>();
    let newest = |even: bool, n: usize| mine.iter().rev().filter(|(_, i)| (i % 2 == 0) == even).take(n).map(|(c, _)| *c).collect::<Vec<_>>();
    assert_eq!(ids("zebra").await, newest(true, 20), "the newest 20, and none of somebody else's");
    assert_eq!(ids("odd").await, newest(false, 20));
    assert_eq!(ids("ODD One").await, newest(false, 20));
    assert_eq!(ids("absent").await, Vec::<i64>::new());
    assert_eq!(s.find(me, "zebra").await.unwrap().iter().map(|h| h.chat_id).collect::<Vec<_>>(), newest(true, 20), "the same in the usual batches");
});

both!(a_search_stops_when_nobody_waits_for_it, s, me, {
    let c = s.create_chat(me, None, None, None, false).await.unwrap();
    s.post(c, &[], "hello").await.unwrap();
    assert_eq!(s.search(me, "hello", std::future::ready(())).await.unwrap(), None);
});

/// A user with 12 chats, on SQLite: one connection, so the order of the turns is certain. (MySQL has several.)
async fn twelve_chats() -> (Store, i64, i64) {
    let (s, me) = with_admin(Store::sqlite(":memory:", None).await.unwrap()).await;
    let other = s.create_user("u@x", "h", false).await.unwrap();
    for i in 0..12 {
        let c = s.create_chat(other, None, None, None, false).await.unwrap();
        s.post(c, &[], &format!("chat {i}")).await.unwrap();
    }
    (s, me, other)
}

#[tokio::test]
async fn a_search_lets_others_in_and_stops_when_dropped() {
    let (s, me, other) = twelve_chats().await;
    let done = std::cell::RefCell::new(Vec::new());
    // A search for what isn't there reads everything. The list waits for one batch, not for all of them.
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let (stopped, _) = tokio::join!(
        async { let r = s.search_by(other, "absent", async { let _ = rx.await; }, THREES).await.unwrap(); done.borrow_mut().push("search"); r },
        async { s.chats(me, 0).await.unwrap(); done.borrow_mut().push("list"); tx.send(()).unwrap() });
    assert_eq!((stopped, done.into_inner()), (None, vec!["list", "search"]), "and when its browser is gone, the search stops at the next batch");
}

#[tokio::test]
async fn deleting_a_user_lets_others_in() {
    let (s, me, other) = twelve_chats().await;
    let done = std::cell::RefCell::new(Vec::new());
    tokio::join!(
        async { assert!(s.delete_user_by(other, THREES).await.unwrap()); done.borrow_mut().push("delete") },
        async { s.chats(me, 0).await.unwrap(); done.borrow_mut().push("list") });
    assert_eq!(done.into_inner(), ["list", "delete"]);
}

both!(deleting_a_user_deletes_their_chats_in_batches, s, me, {
    let other = s.create_user("u@x", "h", false).await.unwrap();
    let kept = s.create_chat(me, None, None, None, false).await.unwrap();
    s.post(kept, &[], "mine").await.unwrap();
    let mut theirs = Vec::new();
    for i in 0..10 {
        let c = s.create_chat(other, None, None, None, i == 9).await.unwrap();
        s.post(c, &[], &format!("theirs {i}")).await.unwrap();
        theirs.push(c);
    }
    let main = s.chat(other, theirs[0]).await.unwrap().unwrap();
    theirs.push(s.add_beside(other, &main, None, None).await.unwrap().unwrap());
    s.save_share(theirs[1], "link", false, true).await.unwrap();
    let said = all(&s, theirs[1], i64::MAX).await.len();
    let q = s.last_question(theirs[1]).await.unwrap().unwrap();
    s.add_comment("link", q, me, "nice").await.unwrap().unwrap();
    assert_eq!(said, 1);
    assert!(s.delete_user_by(other, THREES).await.unwrap());
    assert_eq!(s.password_of("u@x").await.unwrap(), None);
    for c in &theirs { assert!(s.chat(other, *c).await.unwrap().is_none() && all(&s, *c, i64::MAX).await.is_empty()) }
    assert!(s.shared("link").await.unwrap().is_none());
    assert_eq!((s.chats(me, 0).await.unwrap().len(), all(&s, kept, i64::MAX).await.len()), (1, 1), "the chats of others stay");
    assert!(!s.delete_user_by(me, THREES).await.unwrap() && s.chat(me, kept).await.unwrap().is_some(), "the last admin and their chats stay");
});

both!(tools_are_replaced_all_at_once, s, _, {
    let u = s.create_user("u@x", "h", false).await.unwrap();
    let v = s.add_tool_server("Weather", "weather", "http://x/mcp", "", "changes").await.unwrap();
    assert!(matches!(s.add_tool_server("weather", "weather", "http://y", "", "never").await, Err(Error::Duplicate)), "prefixes keep tools apart");
    assert!(s.may(u, &format!("tools:{v}")).await.unwrap());
    assert!(s.tools_are_old(v, 5).await.unwrap());
    assert!(!s.tools_are_old(v, 5).await.unwrap(), "only one caller reads them again");
    let tool = |name: &str| Tool { id: 0, server_id: v, name: name.into(), alias: format!("weather__{name}"), description: "d".into(), input: "{}".into(), reads: name == "now" };
    s.start_tools(v, 0).await.unwrap();
    s.add_tool(&tool("a"), 1).await.unwrap();
    s.add_tool(&tool("a"), 1).await.unwrap();
    assert_eq!(s.next_tool(v, 0).await.unwrap(), None, "not visible before the list is complete");
    s.finish_tools(v, 1, "p").await.unwrap();
    let a = s.next_tool(v, 0).await.unwrap().unwrap();
    assert_eq!((a.name.as_str(), s.next_tool(v, a.id).await.unwrap()), ("a", None));
    // A list that was never finished leaves nothing behind.
    s.start_tools(v, 1).await.unwrap();
    s.add_tool(&tool("lost"), 2).await.unwrap();
    s.start_tools(v, 1).await.unwrap();
    s.add_tool(&tool("b"), 2).await.unwrap();
    assert!(s.tool_by_alias("weather__a").await.unwrap().is_some() && s.tool_by_alias("weather__b").await.unwrap().is_none());
    s.finish_tools(v, 2, "p").await.unwrap();
    assert_eq!(s.tool_names(v).await.unwrap(), [("b".into(), "d".into(), false)]);
    assert_eq!(s.count_tools(v).await.unwrap(), 1, "only the complete list counts");
    assert!(s.delete_tool_server(v).await.unwrap());
    assert!(s.tool_by_alias("weather__b").await.unwrap().is_none() && !s.may(u, &format!("tools:{v}")).await.unwrap());
});

both!(rules_say_who_is_asked_about_tools, s, me, {
    let u = s.create_user("u@x", "h", false).await.unwrap();
    let v = s.add_tool_server("Weather", "weather", "http://x/mcp", "", "changes").await.unwrap();
    assert_eq!(s.tool_rule(u, Some(v), "now").await.unwrap(), (None, false), "nothing set");
    s.set_tool_rule(Some(v), "now", Some("ask")).await.unwrap();
    s.set_tool_rule(Some(v), "now", Some("allow")).await.unwrap();
    s.set_tool_rule(None, "run_python", Some("ask")).await.unwrap();
    assert_eq!(s.tool_rule(u, Some(v), "now").await.unwrap(), (Some("allow".into()), false), "the newest rule replaces the old one");
    assert_eq!(s.tool_rule(u, None, "now").await.unwrap(), (None, false), "the app's tools are apart from those of servers");
    assert_eq!(s.tool_rules(Some(v)).await.unwrap(), [("now".into(), "allow".into())]);
    assert!(s.allow_tool(u, Some(v), "later").await.unwrap() && s.allow_tool(u, Some(v), "later").await.unwrap() && s.allow_tool(u, None, "remember").await.unwrap());
    assert_eq!(s.tool_rule(u, Some(v), "later").await.unwrap(), (None, true));
    assert_eq!(s.tool_rule(me, Some(v), "later").await.unwrap(), (None, false), "only for the user who allowed it");
    assert_eq!(s.tool_rules(Some(v)).await.unwrap().len(), 1, "what users allow is no rule of the admin");
    let mut own = s.own_rules(u).await.unwrap();
    own.sort();
    assert_eq!(own, [("remember".into(), "allow".into(), true), ("run_python".into(), "ask".into(), false)]);
    let allowed = s.allowed_tools(u).await.unwrap();
    assert_eq!(allowed.iter().map(|a| (a.1.clone(), a.2.clone())).collect::<Vec<_>>(), [(Some("Weather".into()), "later".into()), (None, "remember".into())], "each once");
    assert!(!s.unallow_tool(me, allowed[0].0).await.unwrap() && s.unallow_tool(u, allowed[0].0).await.unwrap());
    assert_eq!(s.tool_rule(u, Some(v), "later").await.unwrap(), (None, false));
    s.set_tool_rule(Some(v), "now", None).await.unwrap();
    assert_eq!(s.tool_rule(u, Some(v), "now").await.unwrap(), (None, false), "back to what the server says");
    assert!(s.delete_tool_server(v).await.unwrap());
    assert_eq!(s.allowed_tools(u).await.unwrap().len(), 1, "the rules of a server go with it");
    assert_eq!(s.count_tools(v).await.unwrap(), 0);
});

both!(blocks_can_be_found_and_changed, s, me, {
    let c = s.create_chat(me, None, None, None, false).await.unwrap();
    let m = s.add_message(c, "assistant", None).await.unwrap();
    s.add_block(m, "text", "{}", "hi").await.unwrap();
    s.add_block(m, "call", "{\"id\":1}", "{\"a\":").await.unwrap();
    s.add_piece(m, "call", "1}").await.unwrap();
    s.add_block(m, "call", "{\"id\":2}", "{}").await.unwrap();
    let (first, meta) = s.next_block(m, "call", -1).await.unwrap().unwrap();
    assert_eq!((meta.as_str(), s.block(m, first, 99).await.unwrap().as_deref()), ("{\"id\":1}", Some("{\"a\":1}")));
    assert_eq!(s.block(m, first, 6).await.unwrap(), None, "too long");
    let (second, _) = s.next_block(m, "call", first).await.unwrap().unwrap();
    assert_eq!(s.block(m, second, 99).await.unwrap().as_deref(), Some("{}"));
    assert_eq!(s.next_block(m, "call", second).await.unwrap(), None);
    s.set_meta(m, Some(first), "{\"id\":3}").await.unwrap();
    s.set_meta(m, None, "{\"id\":4}").await.unwrap();
    assert_eq!((s.next_block(m, "call", -1).await.unwrap().unwrap().1, s.next_block(m, "call", first).await.unwrap().unwrap().1), ("{\"id\":3}".into(), "{\"id\":4}".into()));
    assert_eq!((s.number_sources(c, 10).await.unwrap(), s.number_sources(c, 3).await.unwrap()), (1, 11));
});

both!(chats_only_know_what_their_files_were, s, me, {
    let c = s.create_chat(me, None, None, None, false).await.unwrap();
    let m = s.post(c, &[("{\"id\":1}".into(), "a.png".into(), 7)], "").await.unwrap();
    assert_eq!(s.chat(me, c).await.unwrap().unwrap().title, "a.png");
    assert_eq!(s.sizes(c, m).await.unwrap()[0].2, 7);
    assert_eq!(s.find(me, "a.png").await.unwrap().len(), 1, "found by name");
});

fn mine(user: i64, id: i64) -> Place { Place::Project { user, id } }
both!(files_added_at_once_get_different_names, s, me, {
    let new = |id: &str, name: &str, text| File { id: id.into(), name: name.into(), size: 10, text, ..File::default() };
    let same = s.create_project(me, "At once", "").await.unwrap();
    let (a, b, c) = (new("g", "x.md", 1), new("h", "x.md", 1), new("i", "x.md", 1));
    let (a, b, c) = tokio::join!(s.add_file(mine(me, same), &a), s.add_file(mine(me, same), &b), s.add_file(mine(me, same), &c));
    let mut got = [a, b, c].map(|r| r.unwrap().unwrap()); got.sort();
    assert_eq!(got, ["x (2).md", "x (3).md", "x.md"]);
});
both!(files_belong_to_a_project, s, me, {
    let other = s.create_user("u@x", "h", false).await.unwrap();
    let new = |id: &str, name: &str, text| File { id: id.into(), name: name.into(), size: 10, text, ..File::default() };
    let (p, theirs) = (s.create_project(me, "work", "Be brief.").await.unwrap(), s.create_project(other, "x", "").await.unwrap());
    assert_eq!(s.project(me, p).await.unwrap().unwrap(), ("work".into(), "Be brief.".into()));
    assert!(s.project(other, p).await.unwrap().is_none() && !s.change_project(other, p, "mine", None).await.unwrap());
    assert!(s.change_project(me, p, "Work", None).await.unwrap() && s.change_project(me, p, "Work", None).await.unwrap(), "also without a change");
    assert_eq!(s.project(me, p).await.unwrap().unwrap().1, "Be brief.", "they stay");
    assert_eq!(s.add_file(mine(other, p), &new("z", "z", 0)).await.unwrap(), Err("not_found"));
    for (id, name, gets) in [("a", "a.b.pdf", "a.b.pdf"), ("b", "a.b.pdf", "a.b (2).pdf"), ("c", "a.b.pdf", "a.b (3).pdf"), ("d", ".env", ".env"), ("e", ".env", ".env (2)")] { assert_eq!(s.add_file(mine(me, p), &new(id, name, 5)).await.unwrap().unwrap(), gets) }
    assert!(s.file(me, "a").await.unwrap().is_none() && s.files(mine(me, p), 0, 100).await.unwrap().is_empty(), "not complete yet");
    for id in ["a", "b"] { assert!(s.file_ready(id, "application/pdf").await.unwrap()) }
    assert_eq!(s.file(me, "a").await.unwrap().unwrap().words(), (10, 5));
    assert!(s.file(other, "a").await.unwrap().is_none() && s.files(mine(other, p), 0, 100).await.unwrap().is_empty(), "only for its owner");
    assert_eq!(s.files(mine(me, p), 0, 100).await.unwrap().iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["a.b (2).pdf", "a.b.pdf"]);
    assert_eq!(s.files_size(me).await.unwrap(), 75);
    assert_eq!(s.loose_files(i64::MAX - 1).await.unwrap(), ["c", "d", "e"], "uploads that never ended");
    assert!(!s.drop_file(other, "a").await.unwrap() && s.drop_file(me, "a").await.unwrap() && !s.drop_file(me, "a").await.unwrap());
    assert_eq!(s.loose_files(0).await.unwrap(), ["a"]);
    assert!(s.delete_project(me, p).await.unwrap());
    assert_eq!(s.loose_files(0).await.unwrap(), ["a", "b", "c", "d", "e"]);
    assert!(!s.file_ready("c", "text/plain").await.unwrap(), "the project was deleted during the upload");
    for id in ["a", "b", "c", "d", "e"] { s.delete_file(id).await.unwrap() }
    s.add_file(mine(other, theirs), &new("f", "f", 0)).await.unwrap().unwrap();
    s.delete_user(other).await.unwrap();
    assert_eq!(s.loose_files(0).await.unwrap(), ["f"]);
});

both!(groups_may_use_knowledge_bases, s, me, {
    let other = s.create_user("u@x", "h", false).await.unwrap();
    let group = s.create_group("Support").await.unwrap();
    s.update_user(other, false, false, None, &[group]).await.unwrap();
    let (boss, user) = (User { id: me, email: String::new(), admin: true }, User { id: other, email: String::new(), admin: false });
    let names = async |u: &User| s.usable_bases(u).await.unwrap().into_iter().map(|b| b.name).collect::<Vec<_>>();
    let new = |id, name: &str, text: &str| Base { id, name: name.into(), description: text.into() };
    let a = s.save_base(&new(0, "Manuals", "How things work"), &[group]).await.unwrap().unwrap();
    let b = s.save_base(&new(0, "Contracts", ""), &[]).await.unwrap().unwrap();
    assert!(names(&boss).await.is_empty(), "no files yet");
    for (id, base) in [("a", a), ("b", b), ("c", a)] {
        s.add_file(Place::Base(base), &File { id: id.into(), name: "x.md".into(), size: 10, text: 10, ..File::default() }).await.unwrap().unwrap();
        assert!(s.file_ready(id, "text/plain").await.unwrap());
    }
    assert_eq!((names(&boss).await, names(&user).await), (vec!["Contracts".into(), "Manuals".into()], vec!["Manuals".to_owned()]));
    assert!(s.may(other, &format!("base:{a}")).await.unwrap() && !s.may(other, &format!("base:{b}")).await.unwrap());
    assert_eq!(s.groups_with(&format!("base:{a}")).await.unwrap(), [group]);
    assert_eq!(s.save_base(&new(a, "Guides", "New"), &[]).await.unwrap(), Some(a));
    assert!(s.save_base(&new(999, "x", ""), &[]).await.unwrap().is_none() && names(&user).await.is_empty());
    assert_eq!(s.bases().await.unwrap().iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["Contracts", "Guides"]);
    assert_eq!(s.files_size(me).await.unwrap(), 0, "they count for nobody");
    assert!(s.file(me, "a").await.unwrap().is_none() && !s.drop_file(me, "a").await.unwrap(), "not a file of a project");
    let (place, got) = s.base_file("c").await.unwrap().unwrap();
    assert_eq!((place, got.name.as_str(), s.count_files(Place::Base(a)).await.unwrap()), (a, "x (2).md", 2));
    assert_eq!(s.files(Place::Base(a), 1, 5).await.unwrap().iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["a"]);
    assert_eq!(s.named_file(Place::Base(b), "x.md").await.unwrap().unwrap().id, "b");
    assert!(!s.drop_base_file(b, "a").await.unwrap() && s.drop_base_file(a, "a").await.unwrap());
    assert_eq!(s.loose_files(0).await.unwrap(), ["a"]);
    assert!(s.delete_base(a).await.unwrap() && !s.delete_base(a).await.unwrap());
    assert_eq!(s.loose_files(0).await.unwrap(), ["a", "c"]);
});
both!(vectors_belong_to_one_model, s, me, {
    let p = s.create_project(me, "p", "").await.unwrap();
    for id in ["a", "b", "c"] { s.add_file(mine(me, p), &File { id: id.into(), name: id.into(), ..File::default() }).await.unwrap().unwrap(); }
    for id in ["a", "b"] { assert!(s.file_ready(id, "text/plain").await.unwrap()) }
    let next = async |by: &str, after: &str| s.next_unindexed(by, after).await.unwrap().map(|f| f.id);
    assert_eq!((next("one", "").await.as_deref(), next("one", "a").await.as_deref(), next("one", "b").await), (Some("a"), Some("b"), None));
    assert!(s.set_indexed("a", "one").await.unwrap() && s.set_indexed("a", "one").await.unwrap() && !s.set_indexed("c", "one").await.unwrap());
    assert_eq!((next("one", "").await.as_deref(), s.count_indexed("one").await.unwrap(), s.count_indexed("two").await.unwrap()), (Some("b"), (2, 1), (2, 0)));
    assert!(s.drop_file(me, "a").await.unwrap() && !s.set_indexed("a", "two").await.unwrap());
});

/// (No memory limit: SQLite would apply it to all tests that run at the same time.)
/// Opening a database again must keep what is in it, and not repeat any step of the schema.
#[tokio::test]
async fn a_database_survives_a_restart() {
    let dir = std::env::temp_dir().join(format!("chattower-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Signs that mean something in an address must not matter in a path.
    let path = dir.join("a b?c%20d#.db").display().to_string();
    with_admin(Store::sqlite(&path, None).await.unwrap()).await;
    assert!(std::path::Path::new(&path).exists());
    assert!(Store::sqlite(&path, None).await.unwrap().has_users().await.unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
}

both!(skills_are_prompts_that_models_find, s, me, {
    let you = s.create_user("b@x", "hash", false).await.unwrap();
    s.add_prompt(None, "taxes", Some("About taxes"), "for all").await.unwrap();
    s.add_prompt(Some(me), "hello", None, "hi").await.unwrap();
    assert_eq!(s.prompts(me, false).await.unwrap().len(), 1, "skills aren't among the prompts");
    assert_eq!(s.prompts(me, true).await.unwrap()[0].description.as_deref(), Some("About taxes"));
    assert_eq!(s.skill(me, "hello").await.unwrap(), None);
    s.add_prompt(Some(me), "taxes", Some("Mine"), "own").await.unwrap();
    assert_eq!((s.skill(me, "taxes").await.unwrap().as_deref(), s.skill(you, "taxes").await.unwrap().as_deref()), (Some("own"), Some("for all")));
});

both!(memories_and_tasks_are_private, s, me, {
    let you = s.create_user("b@x", "hash", false).await.unwrap();
    assert!(s.remembers(me).await.unwrap());
    s.set_remembers(me, false).await.unwrap();
    assert!(!s.remembers(me).await.unwrap() && s.remembers(you).await.unwrap());
    let a = s.add_memory(me, None, "likes tea").await.unwrap();
    s.add_memory(me, None, "גר בחיפה").await.unwrap();
    assert!(!s.update_memory(you, None, a, "x").await.unwrap() && !s.forget(you, None, Some(a)).await.unwrap() && !s.forget(you, None, None).await.unwrap());
    assert!(s.update_memory(me, None, a, "likes coffee").await.unwrap());
    assert_eq!(s.memories(me, None).await.unwrap().into_iter().map(|m| m.text).collect::<Vec<_>>(), ["גר בחיפה", "likes coffee"]);
    assert!(s.forget(me, None, None).await.unwrap() && s.memories(me, None).await.unwrap().is_empty());

    let task = |id, title: &str, due: Option<&str>, done| Task { id, title: title.into(), notes: String::new(), due: due.map(str::to_owned), done };
    let late = s.save_task(me, &task(0, "late", Some("2027-05-01"), false)).await.unwrap().unwrap();
    s.save_task(me, &task(0, "some day", None, false)).await.unwrap();
    s.save_task(me, &task(0, "soon", Some("2027-01-01"), false)).await.unwrap();
    let titles = async |done| s.tasks(me, done).await.unwrap().into_iter().map(|t| t.title).collect::<Vec<_>>();
    assert_eq!(titles(false).await, ["soon", "late", "some day"]);
    assert_eq!(s.save_task(you, &task(late, "x", None, false)).await.unwrap(), None);
    assert_eq!(s.save_task(me, &task(late, "late", None, true)).await.unwrap(), Some(late));
    assert_eq!((titles(false).await.len(), titles(true).await.last().map(String::as_str)), (2, Some("late")));
    assert!(s.tasks(you, true).await.unwrap().is_empty() && s.task(you, late).await.unwrap().is_none() && !s.delete_task(you, late).await.unwrap() && s.delete_task(me, late).await.unwrap());
});

both!(a_reply_adds_up_its_speed, s, me, {
    let c = s.create_chat(me, None, None, None, false).await.unwrap();
    let m = s.add_message(c, "assistant", None).await.unwrap();
    for _ in 0..2 { s.add_speed(m, Speed { tokens: 50, took: 1000, context: None }).await.unwrap(); }
    assert_eq!(s.speed(m).await.unwrap(), Speed { tokens: 100, took: 2000, context: None });
    // The last round of a reply says how full the context is.
    s.set_context(m, 900).await.unwrap();
    s.set_context(m, 1400).await.unwrap();
    assert_eq!(s.speed(m).await.unwrap(), Speed { tokens: 100, took: 2000, context: Some(1400) });
});

both!(what_a_chat_read_outside_is_known, s, me, {
    let c = s.create_chat(me, None, None, None, false).await.unwrap();
    assert!(!s.outside(c).await.unwrap() && s.outside(c + 1).await.unwrap(), "careful with a chat that is gone");
    s.set_outside(c).await.unwrap();
    let hidden = s.create_chat(me, None, None, None, true).await.unwrap();
    s.number_sources(c, 4).await.unwrap();
    s.copy_sources(c, hidden).await.unwrap();
    assert!(s.outside(c).await.unwrap() && s.number_sources(hidden, 1).await.unwrap() == 5);
});

both!(models_side_by_side, s, me, {
    let main = s.create_chat(me, None, Some("a"), None, false).await.unwrap();
    let (q1, a1) = (s.post(main, &[], "one").await.unwrap(), s.add_message(main, "assistant", None).await.unwrap());
    s.add_block(a1, "text", "{}", "main one").await.unwrap();
    s.save_share(main, "link", false, true).await.unwrap();
    s.number_sources(main, 3).await.unwrap();
    let chat = async |id| s.chat(me, id).await.unwrap().unwrap();
    let said = async |id| all(&s, chat(id).await.log(), i64::MAX).await.into_iter().map(|b| b.2).collect::<Vec<_>>();

    // It begins at the newest question, which it answers itself.
    let b = s.add_beside(me, &chat(main).await, None, Some("b")).await.unwrap().unwrap();
    let side = chat(b).await;
    assert_eq!((side.beside, side.split, side.title.as_str(), side.model.as_deref()), (Some(main), q1, "one", Some("b")));
    assert_eq!((s.unanswered(side.log()).await.unwrap(), s.last_question(side.log()).await.unwrap(), s.unanswered(main).await.unwrap()), (Some(q1), Some(q1), None));
    let b1 = s.add_message(b, "assistant", None).await.unwrap();
    s.add_block(b1, "call", r#"{"id":77000000001,"x":1}"#, "").await.unwrap();
    s.set_waits(b1, Some(0)).await.unwrap();
    assert_eq!(s.waiting(side.log()).await.unwrap().map(|w| (w.question, w.message)), Some((q1, b1)));
    s.add_block(b1, "text", "{}", "side one").await.unwrap();
    for c in [main, b] { s.post(c, &[], "two").await.unwrap(); }
    assert_eq!((said(main).await, said(b).await), (["one", "main one", "two"].map(String::from).to_vec(), ["one", "", "side one", "two"].map(String::from).to_vec()));
    assert_eq!(s.sizes(side.log(), i64::MAX).await.unwrap().iter().map(|x| x.2).collect::<Vec<_>>(), [3, 8]);
    assert_eq!(s.sizes(side.log(), b1 - 1).await.unwrap().iter().map(|x| x.0).collect::<Vec<_>>(), [q1]);

    // It is in no list, and there are only so many.
    assert_eq!((s.chats(me, 0).await.unwrap().len(), s.find(me, "side").await.unwrap().len(), s.beside(main).await.unwrap().len()), (1, 0, 1));
    assert!(s.add_beside(me, &side, None, None).await.unwrap().is_none());
    let c = s.add_beside(me, &chat(main).await, None, None).await.unwrap().unwrap();
    assert!(s.add_beside(me, &chat(main).await, None, None).await.unwrap().is_none());
    assert!(s.set_effort(me, main, "low").await.unwrap() && chat(b).await.effort == "low");

    // One of them goes on. A link shows nothing of it yet.
    assert!(!s.keep(b, main).await.unwrap() && s.keep(main, b).await.unwrap());
    assert_eq!(said(main).await, ["one", "", "side one", "two"]);
    assert_eq!((chat(main).await.model.as_deref(), s.shared("link").await.unwrap().unwrap().upto, s.number_sources(main, 1).await.unwrap()), (Some("b"), q1, 4));
    assert!(s.chat(me, b).await.unwrap().is_none() && s.chat(me, c).await.unwrap().is_none());

    // Writing a question again that belongs to both changes both.
    let d = s.add_beside(me, &chat(main).await, None, None).await.unwrap().unwrap();
    s.add_message(d, "assistant", None).await.unwrap();
    s.delete_from(main, q1).await.unwrap();
    for c in [main, d] { s.post(c, &[], "new").await.unwrap(); }
    assert_eq!((said(main).await, said(d).await), (vec!["new".into()], vec!["new".into()]));
    assert!(s.keep(main, main).await.unwrap() && s.chat(me, d).await.unwrap().is_none());
    let e = s.add_beside(me, &chat(main).await, None, None).await.unwrap().unwrap();
    assert!(s.delete_chat(me, main).await.unwrap() && s.chat(me, e).await.unwrap().is_none());
});

both!(two_models_in_one_chat, s, me, {
    let server = s.add_server(&Server { id: 0, name: "w".into(), kind: "other".into(), base_url: "http://x".into(), api_key: String::new(), default_model: None, program: String::new() }).await.unwrap();
    let c = s.create_chat(me, None, Some("a"), None, false).await.unwrap();
    assert!(s.set_writer(me, c, Some(server), Some("b"), "Hebrew").await.unwrap() && !s.set_writer(me + 1, c, None, None, "").await.unwrap());
    let chat = s.chat(me, c).await.unwrap().unwrap();
    assert_eq!((chat.writer_server, chat.writer_model.as_deref(), chat.language.as_str()), (Some(server), Some("b"), "Hebrew"));
    s.post(c, &[], "one").await.unwrap();
    let kinds = async || all(&s, c, i64::MAX).await.into_iter().map(|b| (b.1, b.2)).collect::<Vec<_>>();
    let is = |all: &[(&str, &str)]| all.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
    // A draft that nobody rewrote is the text. The rewritten text isn't sent to models, so it has no weight.
    let a = s.add_message(c, "assistant", None).await.unwrap();
    s.add_block(a, "text", "{}", "let me").await.unwrap();
    s.add_block(a, DRAFT, "{}", "dra").await.unwrap();
    s.add_piece(a, DRAFT, "ft").await.unwrap();
    s.keep_draft(a).await.unwrap();
    assert_eq!(kinds().await, is(&[("text", "one"), ("text", "let me"), ("text", "draft")]));
    let a = s.add_message(c, "assistant", None).await.unwrap();
    s.add_block(a, DRAFT, "{}", "draft").await.unwrap();
    s.add_block(a, REWRITTEN, r#"{"by":"b"}"#, "ni").await.unwrap();
    s.add_piece(a, REWRITTEN, "ce").await.unwrap();
    s.keep_draft(a).await.unwrap();
    assert_eq!(kinds().await[3..], is(&[("draft", "draft"), ("text", "nice")]));
    assert_eq!(s.sizes(c, i64::MAX).await.unwrap()[0].2, 5);
    s.delete_server(server).await.unwrap();
    assert_eq!(s.chat(me, c).await.unwrap().unwrap().writer_server, None);
});

both!(shared_chats_and_comments, s, me, {
    let (other, chat) = (s.create_user("b@x", "h", false).await.unwrap(), s.create_chat(me, None, None, None, false).await.unwrap());
    let first = s.post(chat, &[], "one").await.unwrap();
    assert_eq!(s.share(chat).await.unwrap(), None);
    s.save_share(chat, "link", false, false).await.unwrap();
    let later = s.post(chat, &[], "two").await.unwrap();
    let share = |public, newer, comments| Some(Share { id: "link".into(), public, newer, comments });
    assert_eq!(s.share(chat).await.unwrap(), share(false, true, 0));
    s.save_share(chat, "another", true, false).await.unwrap();
    let seen = s.shared("link").await.unwrap().unwrap();
    assert_eq!((seen.chat, seen.title.as_str(), seen.upto, seen.public, seen.owner.id), (chat, "one", first, true, me), "the link stays the same, and shows no more than before");
    assert_eq!(s.shared("another").await.unwrap(), None);

    assert_eq!(s.add_comment("link", later, other, "hidden").await.unwrap(), None, "this message isn't shared yet");
    let c = s.add_comment("link", first, other, "nice").await.unwrap().unwrap();
    let mine = s.add_comment("link", first, me, "thanks").await.unwrap().unwrap();
    assert_eq!(s.comments("link", 0).await.unwrap().iter().map(|c| (c.message_id, c.email.as_str(), c.text.as_str())).collect::<Vec<_>>(), [(first, "b@x", "nice"), (first, "a@x", "thanks")]);
    assert!(!s.delete_comment("link", mine, Some(other)).await.unwrap() && s.delete_comment("link", c, None).await.unwrap());
    s.save_share(chat, "x", true, true).await.unwrap();
    assert_eq!(s.share(chat).await.unwrap(), share(true, false, 1));
    s.add_comment("link", later, other, "now").await.unwrap().unwrap();
    s.delete_from(chat, later).await.unwrap();
    assert_eq!(s.count_comments("link").await.unwrap(), 1, "a comment goes with its message");

    assert!(s.update_user(me, true, false, None, &[]).await.unwrap() && s.update_user(other, true, false, None, &[]).await.unwrap() && s.update_user(me, false, true, None, &[]).await.unwrap());
    assert_eq!(s.shared("link").await.unwrap(), None, "a disabled account shares nothing");
    s.delete_share(chat).await.unwrap();
    assert_eq!((s.share(chat).await.unwrap(), s.count_comments("link").await.unwrap()), (None, 0));
});

both!(versions_of_messages, s, me, {
    let chat = s.create_chat(me, None, Some("a"), None, false).await.unwrap();
    let said = async |c: i64| all(&s, c, i64::MAX).await.into_iter().map(|b| b.2).collect::<Vec<_>>();
    let ids = async |c: i64| s.sizes(c, i64::MAX).await.unwrap().into_iter().rev().map(|x| x.0).collect::<Vec<_>>();
    let answer = async |text: &str| { let a = s.add_message(chat, "assistant", None).await.unwrap(); s.add_block(a, "text", "{}", text).await.unwrap(); a };
    let q1 = s.post(chat, &[], "one").await.unwrap();
    let a1 = answer("first answer").await;
    let q2 = s.post(chat, &[], "two").await.unwrap();
    answer("second answer").await;
    s.save_share(chat, "link", false, true).await.unwrap();
    let c = s.add_comment("link", q2, me, "on two").await.unwrap().unwrap();

    // Writing the second question again keeps the first try as a version.
    assert!(s.branch(chat, q2).await.unwrap() && !s.branch(chat, q2).await.unwrap());
    assert_eq!((said(chat).await, s.versions(chat).await.unwrap()), (["one", "first answer"].map(String::from).to_vec(), vec![(a1, q2)]));
    assert_eq!((s.shared("link").await.unwrap().unwrap().upto, s.comments("link", 0).await.unwrap().len(), s.count_comments("link").await.unwrap()), (a1, 0, 0), "the link shows no version");
    let q3 = s.post(chat, &[], "two again").await.unwrap();
    assert!(q3 > q2);
    assert_eq!((s.unanswered(chat).await.unwrap(), s.last_question(chat).await.unwrap()), (Some(q3), Some(q3)));
    let a3 = answer("third answer").await;
    s.set_waits(a3, Some(0)).await.unwrap();
    assert_eq!(s.waiting(chat).await.unwrap().map(|w| (w.question, w.message)), Some((q3, a3)));

    // Versions are in no list, and only reachable through their chat.
    assert_eq!((s.chats(me, 0).await.unwrap().len(), s.find(me, "second").await.unwrap().len(), s.find(me, "third").await.unwrap().len()), (1, 0, 1));
    assert!(s.chat(me, chat + 1).await.unwrap().is_none());

    // Switching back shows the old one, and keeps the new one.
    assert!(!s.switch_version(chat, q1).await.unwrap() && !s.switch_version(chat + 1, q2).await.unwrap());
    assert!(s.switch_version(chat, q2).await.unwrap());
    assert_eq!((said(chat).await, s.versions(chat).await.unwrap()), (["one", "first answer", "two", "second answer"].map(String::from).to_vec(), vec![(a1, q3)]));
    assert_eq!((s.waiting(chat).await.unwrap(), s.unanswered(chat).await.unwrap()), (None, None));
    assert_eq!((s.shared("link").await.unwrap().unwrap().upto, s.comments("link", 0).await.unwrap().len()), (a1, 0), "nothing that the user didn't share again");
    s.save_share(chat, "link", false, true).await.unwrap();
    assert_eq!(s.comments("link", 0).await.unwrap().iter().map(|x| x.id).collect::<Vec<_>>(), [c]);
    assert!(s.switch_version(chat, q3).await.unwrap());
    assert_eq!(s.waiting(chat).await.unwrap().map(|w| w.message), Some(a3), "a call that waits still waits");

    // Writing the first question again nests the versions; the inner one comes back with its outer one.
    assert!(s.branch(chat, q1).await.unwrap());
    assert_eq!((said(chat).await.len(), s.versions(chat).await.unwrap()), (0, vec![(0, q1)]));
    let q4 = s.post(chat, &[], "one again").await.unwrap();
    assert_eq!(s.versions(chat).await.unwrap(), vec![(0, q1)]);
    assert!(s.switch_version(chat, q1).await.unwrap());
    assert_eq!((ids(chat).await, s.versions(chat).await.unwrap()), (vec![q1, a1, q3, a3], vec![(0, q4), (a1, q2)]));
    let next = s.post(chat, &[], "three").await.unwrap();
    assert!(next > a3 && next > q4, "numbers keep growing");

    // A comparison deletes what it replaces, and the versions after it.
    let side = s.add_beside(me, &s.chat(me, chat).await.unwrap().unwrap(), None, None).await.unwrap().unwrap();
    assert!(s.delete_from(chat, a1).await.unwrap() && s.keep(chat, side).await.unwrap());
    assert_eq!(s.versions(chat).await.unwrap(), vec![(0, q4)]);

    // Deleting the chat deletes its versions.
    let other = s.create_chat(me, None, None, None, true).await.unwrap();
    s.post(other, &[], "x").await.unwrap();
    s.branch(other, 0).await.unwrap();
    assert!(s.delete_chat(me, chat).await.unwrap());
    assert_eq!((s.versions(chat).await.unwrap(), s.find(me, "one").await.unwrap().len()), (vec![], 0));
    assert_eq!(s.old_temporary(i64::MAX).await.unwrap(), vec![(me, other)], "a version of a temporary chat is not one more chat");
    assert!(s.delete_chat(me, other).await.unwrap() && s.old_temporary(i64::MAX).await.unwrap().is_empty());
});

both!(fork_a_chat, s, me, {
    let project = s.create_project(me, "p", "").await.unwrap();
    let chat = s.create_chat(me, None, Some("a"), Some(project), false).await.unwrap();
    s.set_effort(me, chat, "low").await.unwrap();
    let q1 = s.post(chat, &[(r#"{"id":5}"#.into(), "f.txt".into(), 10)], "one").await.unwrap();
    let a1 = s.add_message(chat, "assistant", Some((1, "m"))).await.unwrap();
    s.add_block(a1, "think", "{}", "hm").await.unwrap();
    s.add_block(a1, "text", "{}", &"long ".repeat(2000)).await.unwrap();
    s.add_speed(a1, Speed { tokens: 9, took: 2, context: None }).await.unwrap();
    s.set_waits(a1, Some(1)).await.unwrap();
    s.post(chat, &[], "two").await.unwrap();
    s.branch(chat, a1).await.unwrap();
    let a2 = s.add_message(chat, "assistant", Some((1, "m"))).await.unwrap();
    s.add_block(a2, "text", "{}", "kept").await.unwrap();
    s.set_waits(a2, Some(0)).await.unwrap();
    let copy = async |upto| s.fork(me, &s.chat(me, chat).await.unwrap().unwrap(), upto).await.unwrap();

    assert_eq!(copy(q1 - 1).await, None, "nothing to copy");
    let f = copy(a2).await.unwrap();
    let new = s.chat(me, f).await.unwrap().unwrap();
    assert_eq!((new.title.as_str(), new.project_id, new.model.as_deref(), new.effort.as_str(), new.temporary), ("one", Some(project), Some("a"), "low", false));
    assert_eq!(all(&s, f, i64::MAX).await, all(&s, chat, i64::MAX).await);
    assert_eq!((s.versions(f).await.unwrap(), s.waiting(f).await.unwrap()), (vec![], None));
    let ids = s.sizes(f, i64::MAX).await.unwrap();
    assert!(ids.iter().all(|x| x.0 > a2) && ids.len() == 2);
    let f2 = copy(q1).await.unwrap();
    assert_eq!((all(&s, f2, i64::MAX).await.len(), s.unanswered(f2).await.unwrap().is_some()), (2, true));
    assert_eq!(s.chats(me, 0).await.unwrap().len(), 3);

    // From a chat beside another one, with what they share.
    let side = s.add_beside(me, &s.chat(me, chat).await.unwrap().unwrap(), None, Some("b")).await.unwrap().unwrap();
    let b1 = s.add_message(side, "assistant", None).await.unwrap();
    s.add_block(b1, "text", "{}", "side").await.unwrap();
    let f3 = s.fork(me, &s.chat(me, side).await.unwrap().unwrap(), b1).await.unwrap().unwrap();
    let got = all(&s, f3, i64::MAX).await;
    assert_eq!((got.len(), got.last().unwrap().2.as_str(), s.chat(me, f3).await.unwrap().unwrap().beside), (3, "side", None));
    let other = s.create_user("b@x", "h", false).await.unwrap();
    assert_eq!(s.fork(other, &s.chat(me, chat).await.unwrap().unwrap(), a2).await.unwrap(), None, "only the owner");
});

both!(summaries, s, me, {
    let main = s.create_chat(me, None, None, None, false).await.unwrap();
    let q1 = s.post(main, &[], "one").await.unwrap();
    let a1 = s.add_message(main, "assistant", None).await.unwrap();
    s.add_block(a1, "text", "{}", "answer").await.unwrap();
    assert_eq!(s.newest(main).await.unwrap(), Some((a1, "assistant".into(), false)));
    assert_eq!(s.add_summary(main, q1, "late", 3, (1, "m")).await.unwrap(), None, "the chat went on");
    let text = "s".repeat(5000);
    let sum = s.add_summary(main, a1, &text, 7, (1, "m")).await.unwrap().unwrap();
    assert_eq!((s.summary(main, i64::MAX).await.unwrap(), s.summary(main, a1).await.unwrap()), (Some(sum), None));
    assert_eq!((s.unanswered(main).await.unwrap(), s.last_question(main).await.unwrap(), s.speed(sum).await.unwrap().tokens), (None, Some(q1), 7));
    assert_eq!(all(&s, main, i64::MAX).await.last().unwrap(), &("summary".into(), "summary".into(), text.clone()));
    assert_eq!(s.sizes(main, i64::MAX).await.unwrap()[0], (sum, "summary".into(), 5000));
    let q2 = s.post(main, &[], "two").await.unwrap();
    assert_eq!((s.unanswered(main).await.unwrap(), s.summary(main, q2).await.unwrap()), (Some(q2), Some(sum)));

    // Nobody can comment on it, and a chat beside this one has it too.
    s.save_share(main, "link", false, true).await.unwrap();
    assert_eq!(s.add_comment("link", sum, me, "x").await.unwrap(), None);
    let side = s.add_beside(me, &s.chat(me, main).await.unwrap().unwrap(), None, None).await.unwrap().unwrap();
    let log = s.chat(me, side).await.unwrap().unwrap().log();
    assert_eq!(s.summary(log, i64::MAX).await.unwrap(), Some(sum));
    s.keep(main, main).await.unwrap();

    // It goes with its version, and can be undone.
    s.branch(main, a1).await.unwrap();
    assert_eq!(s.summary(main, i64::MAX).await.unwrap(), None);
    s.switch_version(main, a1).await.unwrap();
    assert!(!s.drop_summary(main, q2).await.unwrap() && !s.drop_summary(main + 1, sum).await.unwrap() && s.drop_summary(main, sum).await.unwrap());
    assert_eq!(s.summary(main, i64::MAX).await.unwrap(), None);
});

both!(single_sign_on, s, me, {
    let mut one = SsoServer { name: "One".into(), kind: "oidc".into(), issuer: "https://one".into(), basic: true, site: "https://chat.example".into(), ..SsoServer::default() };
    one.id = s.add_sso_server(&one).await.unwrap();
    let two = s.add_sso_server(&SsoServer { name: "Two".into(), ..one.clone() }).await.unwrap();
    assert_eq!((s.sso_server(one.id).await.unwrap(), s.sso_servers().await.unwrap().len()), (Some(one.clone()), 2));
    let new = s.join_sso("new@b.c", false, one.id, "S").await.unwrap();
    assert_eq!((s.sso_user(one.id, "S").await.unwrap(), s.sso_user(one.id, "s").await.unwrap(), s.sso_user(two, "S").await.unwrap()), (Some(new), None, None));
    assert_eq!((s.ways_in(new).await.unwrap(), s.ways_in(me).await.unwrap()), ((false, vec![one.id]), (true, vec![])));
    // Nothing of a second try stays.
    assert!(matches!(s.join_sso("new@b.c", true, one.id, "other").await, Err(Error::Duplicate)));
    assert_eq!(s.sso_user(one.id, "other").await.unwrap(), None);
    // One name at each service.
    s.connect_sso(one.id, "T", new).await.unwrap();
    s.connect_sso(two, "T", new).await.unwrap();
    assert_eq!((s.sso_user(one.id, "S").await.unwrap(), s.sso_user(one.id, "T").await.unwrap(), s.ways_in(new).await.unwrap().1), (None, Some(new), vec![one.id, two]));
    assert!(s.disconnect_sso(two, new).await.unwrap() && !s.disconnect_sso(two, new).await.unwrap());
    // The same people only if it is still the same service.
    one.name = "Uno".into();
    assert!(s.update_sso_server(&one, true).await.unwrap());
    assert_eq!((s.sso_user(one.id, "T").await.unwrap(), s.sso_server(one.id).await.unwrap().unwrap().name), (Some(new), "Uno".into()));
    s.update_sso_server(&one, false).await.unwrap();
    assert_eq!(s.sso_user(one.id, "T").await.unwrap(), None);
    s.connect_sso(one.id, "T", new).await.unwrap();
    assert!(s.delete_sso_server(one.id).await.unwrap());
    assert!(s.ways_in(new).await.unwrap().1.is_empty() && s.enabled(new).await.unwrap() && !s.enabled(999).await.unwrap());
    // Whose address it is.
    let signed_up = s.sign_up("up@b.c", "x", false).await.unwrap();
    let made = s.create_user("made@b.c", "x", false).await.unwrap();
    for (email, who) in [("a@x", Some((me, true))), ("new@b.c", Some((new, false))), ("up@b.c", Some((signed_up, false))), ("made@b.c", Some((made, true))), ("no@b.c", None)] { assert_eq!(s.owner(email).await.unwrap(), who, "{email}") }
});

both!(calendars, s, me, {
    assert_eq!(s.zone(me).await.unwrap(), "");
    s.set_zone(me, "Asia/Jerusalem").await.unwrap();
    assert_eq!(s.zone(me).await.unwrap(), "Asia/Jerusalem");
    let you = s.create_user("you@b.c", "x", false).await.unwrap();
    let server = s.add_calendar_server("Cloud", "https://c").await.unwrap();
    assert_eq!(s.calendar_server(server).await.unwrap(), s.calendar_servers().await.unwrap().pop());
    let account = s.add_calendar_account(me, server, "me", "secret", "https://c/me/").await.unwrap();
    s.set_calendar_error(account, "calendar_login").await.unwrap();
    let a = CalendarAccount { id: account, server: "Cloud".into(), username: "me".into(), secret: "secret".into(), home: "https://c/me/".into(), error: "calendar_login".into() };
    assert_eq!((s.calendar_accounts(me).await.unwrap(), s.calendar_account(me, account).await.unwrap(), s.calendar_account(you, account).await.unwrap()), (vec![a.clone()], Some(a), None));

    let mut mine = Calendar { name: "Work".into(), color: "#112233".into(), writable: true, ..Calendar::default() };
    mine.id = s.save_calendar(me, &mine).await.unwrap();
    let mut cloud = Calendar { account: Some(account), url: "https://c/me/1/".into(), ..mine.clone() };
    cloud.id = 0;
    cloud.id = s.save_calendar(me, &cloud).await.unwrap();
    mine.hidden = true;
    s.save_calendar(me, &mine).await.unwrap();
    s.save_calendar(you, &Calendar { name: "Stolen".into(), ..mine.clone() }).await.unwrap();
    assert_eq!((s.calendars(me).await.unwrap(), s.calendar(you, mine.id).await.unwrap()), (vec![mine.clone(), cloud.clone()], None));

    let long = "\u{5e9}".repeat(12_000);
    let event = |url: &str, mark, first, last| Event { id: 0, calendar: cloud.id, url: url.into(), etag: "1".into(), mark, first, last, ics: long.clone() };
    let mut ids = vec![];
    for (url, mark, first, last) in [("a", i64::MAX, 10, Some(20)), ("A", i64::MIN, 30, None), ("c", 0, 50, Some(60))] { ids.push(s.save_event(&event(url, mark, first, last)).await.unwrap()) }
    let find = async |from, to| { let (mut out, mut at) = (vec![], 0); while let Some(e) = s.next_event(cloud.id, (from, to), at).await.unwrap() { at = e.id; out.push(e.url) } out };
    assert_eq!((find(0, 10).await, find(0, 11).await, find(20, 30).await, find(21, 31).await, find(55, 99).await), (vec![], vec!["a".to_owned()], vec!["a".into()], vec!["A".into()], vec!["A".into(), "c".into()]));
    assert_eq!((s.event_marks(cloud.id).await.unwrap(), s.event_marks(mine.id).await.unwrap()), (vec![i64::MIN, 0, i64::MAX], vec![]));
    // The same address is the same event.
    assert_eq!(s.save_event(&Event { ics: String::new(), ..event("a", 7, 0, Some(-1)) }).await.unwrap(), ids[0]);
    assert_eq!(s.count_events(cloud.id).await.unwrap(), (3, 1));
    assert_eq!(s.event(me, ids[1]).await.unwrap().unwrap(), Event { id: ids[1], ..event("A", i64::MIN, 30, None) });
    assert_eq!(s.event(you, ids[1]).await.unwrap(), None);
    s.drop_events(cloud.id, &[7, i64::MAX, i64::MIN]).await.unwrap();
    s.save_event(&Event { id: ids[2], first: 51, ..event("c", 1, 0, None) }).await.unwrap();
    assert_eq!((s.event_marks(cloud.id).await.unwrap(), s.event(me, ids[2]).await.unwrap().unwrap().first), (vec![1], 51));

    assert!(!s.delete_calendar(you, mine.id).await.unwrap() && !s.delete_calendar_account(you, account).await.unwrap());
    assert!(s.delete_calendar_server(server).await.unwrap());
    assert_eq!((s.calendars(me).await.unwrap(), s.calendar_accounts(me).await.unwrap(), s.event(me, ids[2]).await.unwrap()), (vec![mine.clone()], vec![], None));
    assert!(s.delete_calendar(me, mine.id).await.unwrap());
});

both!(projects_are_shared_with_people_and_groups, s, me, {
    let (you, them) = (s.create_user("you@x", "h", false).await.unwrap(), s.create_user("them@x", "h", false).await.unwrap());
    let (p, other) = (s.create_project(me, "work", "").await.unwrap(), s.create_project(me, "mine alone", "").await.unwrap());
    let f = File { id: "a".into(), name: "a.md".into(), size: 10, ..File::default() };
    s.add_file(mine(me, p), &f).await.unwrap().unwrap(); s.file_ready("a", "text/plain").await.unwrap();
    assert!(s.access(you, p).await.unwrap().is_none() && s.file(you, "a").await.unwrap().is_none() && s.projects(you).await.unwrap().is_empty());
    assert_eq!(s.access(me, p).await.unwrap().unwrap(), Access { project: p, owner: me, changes: true, shared: false, bases: None });

    // To use it.
    assert!(s.share_project(p, Who::User(you), false).await.unwrap() && s.share_project(p, Who::User(you), false).await.unwrap(), "also twice");
    let a = s.access(you, p).await.unwrap().unwrap();
    assert!(!a.changes && a.shared && a.owner == me && s.access(me, p).await.unwrap().unwrap().shared && s.access(you, other).await.unwrap().is_none());
    assert!(s.file(you, "a").await.unwrap().is_some() && !s.drop_file(you, "a").await.unwrap());
    let seen = s.projects(you).await.unwrap();
    assert!(seen.len() == 1 && seen[0].owner.is_some() && s.projects(me).await.unwrap().iter().all(|p| p.owner.is_none()));
    let c = s.create_chat(you, None, None, Some(p), false).await.unwrap();
    assert_eq!(s.chat(you, c).await.unwrap().unwrap().home, Some(a));
    assert!(s.chat(me, c).await.unwrap().is_none(), "chats stay private");
    assert!(!s.delete_project(you, p).await.unwrap() && !s.change_project(you, p, "x", None).await.unwrap());

    // To change it, as a part of a group. The most that anything allows counts.
    let g = s.create_group("team").await.unwrap();
    s.share_project(p, Who::Group(g), true).await.unwrap();
    assert!(!s.access(you, p).await.unwrap().unwrap().changes && s.access(them, p).await.unwrap().is_none());
    for u in [you, them] { s.update_user(u, false, false, None, &[g]).await.unwrap(); }
    assert!(s.access(you, p).await.unwrap().unwrap().changes && s.access(them, p).await.unwrap().unwrap().changes);
    assert_eq!(s.projects(you).await.unwrap().len(), 1, "only once");
    let (people, groups) = s.members(p).await.unwrap();
    assert!(people.len() == 1 && people[0].id == you && !people[0].changes && groups.len() == 1 && groups[0].name == "team" && groups[0].changes);
    assert!(s.drop_file(them, "a").await.unwrap());

    // It has a memory of its own.
    let m = s.add_memory(me, Some(p), "we use tabs").await.unwrap();
    s.add_memory(me, None, "likes tea").await.unwrap();
    assert!(s.memories(me, None).await.unwrap().len() == 1 && s.memories(me, Some(p)).await.unwrap()[0].text == "we use tabs" && !s.forget(me, None, Some(m)).await.unwrap() && !s.update_memory(me, Some(other), m, "x").await.unwrap());
    assert!(s.forget(me, None, None).await.unwrap() && s.memories(me, Some(p)).await.unwrap().len() == 1, "forgetting everything about a user leaves their projects alone");

    s.set_project_model(p, Some(7), Some("m")).await.unwrap(); s.set_project_bases(p, Some(&[3, 12])).await.unwrap();
    let w = s.projects(them).await.unwrap().remove(0);
    assert!(w.server_id == Some(7) && w.model.as_deref() == Some("m") && w.bases == Some(vec![3, 12]));
    s.set_project_bases(p, Some(&[])).await.unwrap();
    assert_eq!(s.access(me, p).await.unwrap().unwrap().bases, Some(vec![]), "none is not all");

    // And back.
    assert!(s.unshare_project(p, Who::Group(g)).await.unwrap() && s.unshare_project(p, Who::User(you)).await.unwrap() && !s.unshare_project(p, Who::User(you)).await.unwrap());
    let left = s.chat(you, c).await.unwrap().unwrap();
    assert!(left.home.is_none() && left.project_id == Some(p) && s.projects(you).await.unwrap().is_empty(), "their chat stays, but it is in no project for them");
    assert!(s.delete_project(me, p).await.unwrap() && s.memories(me, Some(p)).await.unwrap().is_empty());
});

both!(chats_are_brought_in_piece_by_piece, s, me, {
    let b = |role: Option<&str>, created: Option<i64>, think: &str, text: &str| Brought { role: role.map(Into::into), model: role.filter(|r| *r == "assistant").map(|_| "gpt-4o".into()), created, think: think.into(), text: text.into() };
    let c = s.start_import(me, "").await.unwrap();
    assert!(s.chats(me, 0).await.unwrap().is_empty() && s.find(me, "bring").await.unwrap().is_empty(), "nothing shows until it is complete");
    assert!(!s.import(c, &[b(None, None, "", "lost")]).await.unwrap(), "nothing to go on with");
    let long = "ab 👋 ".repeat(2000);
    assert!(s.import(c, &[b(Some("user"), Some(100), "", "Bring this\nalong"), b(Some("assistant"), Some(200), "hm", "Sure, "), b(None, None, "", &long)]).await.unwrap());
    // The next request goes on with the text, then begins to think again in the same message.
    assert!(s.import(c, &[b(None, None, "", "done."), b(None, None, "more", ""), b(Some("user"), None, "", "next")]).await.unwrap());
    assert!(s.count_parts(c).await.unwrap() > 4);
    let x = |r: &str, k: &str, body: &str| (r.to_owned(), k.to_owned(), body.to_owned());
    assert_eq!(all(&s, c, i64::MAX).await, [x("user", "text", "Bring this\nalong"), x("assistant", "think", "hm"), x("assistant", "text", &format!("Sure, {long}done.")), x("assistant", "think", "more"), x("user", "text", "next")]);
    let part = s.parts(c, i64::MAX, (0, -1)).await.unwrap().into_iter().find(|p| p.role == "assistant").unwrap();
    assert_eq!((part.server_id, part.model.as_deref()), (None, Some("gpt-4o")));
    let sizes = s.sizes(c, i64::MAX).await.unwrap();
    assert_eq!(sizes[1].2, ("Sure, ".len() + long.len() + "done.".len()) as i64, "thinking is not sent to models");
    assert_eq!(s.unanswered(c).await.unwrap(), Some(sizes[0].0));
    let other = s.create_user("u@x", "h", false).await.unwrap();
    assert!(!s.end_import(other, c).await.unwrap(), "only its user");
    assert!(s.end_import(me, c).await.unwrap() && !s.end_import(me, c).await.unwrap());
    let chat = s.chat(me, c).await.unwrap().unwrap();
    assert_eq!((chat.title.as_str(), chat.titled, chat.temporary), ("Bring this", false, false));
    assert_eq!(s.chats(me, 0).await.unwrap().len(), 1);
    assert_eq!(s.find(me, "along").await.unwrap().len(), 1);
    // Chats are listed by the time of their newest message; one without a time has that of the message before it.
    let old = s.start_import(me, "Old one").await.unwrap();
    assert!(s.import(old, &[b(Some("user"), Some(100), "", "hello"), b(Some("assistant"), Some(300), "", "hi")]).await.unwrap());
    assert!(s.import(old, &[b(Some("user"), None, "", "again")]).await.unwrap());
    assert!(s.end_import(me, old).await.unwrap());
    let chat = s.chat(me, old).await.unwrap().unwrap();
    assert_eq!((chat.title.as_str(), chat.titled), ("Old one", true));
    assert_eq!(s.chats(me, 0).await.unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), [old, c]);
    let empty = s.start_import(me, "x").await.unwrap();
    assert!(!s.end_import(me, empty).await.unwrap(), "an empty chat isn't kept");
    assert_eq!(s.old_temporary(i64::MAX).await.unwrap(), [(me, empty)], "and goes away by itself");
});

both!(links_second_step_and_passkeys, s, me, {
    // A new account waits for its address to be confirmed; a link in an email does that.
    let you = s.sign_up("you@x", "h", true).await.unwrap();
    assert_eq!(s.user_by_email("you@x").await.unwrap(), Some(you));
    assert!(s.auth_of(you).await.unwrap().unwrap().unverified);
    assert!(s.email_verified(you).await.unwrap() && !s.auth_of(you).await.unwrap().unwrap().unverified);

    // Proofs work once, until their time is over, and only for their kind.
    let far = crate::api::now() + 3600;
    s.add_ticket("h1", "reset", Some(you), "", far).await.unwrap();
    assert!(matches!(s.add_ticket("h1", "reset", Some(you), "", far).await, Err(Error::Duplicate)));
    s.add_ticket("old", "reset", Some(you), "", 1).await.unwrap();
    assert_eq!(s.open_tickets("reset", Some(you)).await.unwrap(), 1, "the old one doesn't count");
    assert!(s.take_ticket("h1", "verify").await.unwrap().is_none() && s.take_ticket("old", "reset").await.unwrap().is_none());
    assert_eq!(s.take_ticket("h1", "reset").await.unwrap(), Some(Ticket { user: Some(you), data: String::new(), tries: 0 }));
    assert!(s.take_ticket("h1", "reset").await.unwrap().is_none(), "once");
    s.add_ticket("h2", "second", Some(you), "", far).await.unwrap();
    s.add_ticket("h3", "passkey", None, "", far).await.unwrap();
    assert_eq!(s.open_tickets("passkey", None).await.unwrap(), 1);
    for _ in 0..2 { s.ticket_missed("h2", 3).await.unwrap() }
    assert_eq!(s.ticket("h2", "second").await.unwrap().unwrap().tries, 2);
    s.ticket_missed("h2", 3).await.unwrap();
    assert!(s.ticket("h2", "second").await.unwrap().is_none(), "too many wrong guesses");

    // A new password signs the user out everywhere and ends the other links.
    s.create_session("sess", you, i64::MAX - 1).await.unwrap();
    s.add_ticket("h4", "verify", Some(you), "", far).await.unwrap();
    s.add_ticket("h5", "second", Some(you), "", far).await.unwrap();
    assert!(s.reset_password(you, "new").await.unwrap());
    assert_eq!(s.password_of("you@x").await.unwrap(), Some((you, "new".into())));
    assert!(s.session_user("sess", 1).await.unwrap().is_none() && s.ticket("h4", "verify").await.unwrap().is_none() && s.ticket("h5", "second").await.unwrap().is_none());
    assert!(s.ticket("h3", "passkey").await.unwrap().is_some(), "not the user's");

    // Emails are counted for the limits.
    s.mail_sent(&["a:1", "all"]).await.unwrap();
    s.mail_sent(&["a:1"]).await.unwrap();
    assert_eq!((s.mails_since("a:1", 0).await.unwrap(), s.mails_since("all", 0).await.unwrap(), s.mails_since("a:1", far).await.unwrap()), (2, 1, 0));

    // Two-factor sign-in: only the secret that was shown can be turned on.
    s.set_totp_new(you, "abcd").await.unwrap();
    assert_eq!(s.totp_new(you).await.unwrap(), "abcd");
    let codes = vec!["c1".to_owned(), "c2".to_owned()];
    assert!(!s.totp_on(you, "other", 5, &codes).await.unwrap());
    assert!(!s.set_backup_codes(you, &codes).await.unwrap(), "only while it is on");
    assert!(s.totp_on(you, "abcd", 5, &codes).await.unwrap());
    let a = s.auth_of(you).await.unwrap().unwrap();
    assert!(a.totp == "abcd" && a.totp_step == 5 && s.totp_new(you).await.unwrap().is_empty());
    assert!(!s.totp_used(you, 5).await.unwrap() && s.totp_used(you, 6).await.unwrap() && !s.totp_used(you, 6).await.unwrap(), "each code once");
    assert!(s.use_backup_code(you, "c1").await.unwrap() && !s.use_backup_code(you, "c1").await.unwrap() && !s.use_backup_code(me, "c2").await.unwrap());
    assert_eq!(s.backup_codes_left(you).await.unwrap(), 1);
    assert!(s.set_backup_codes(you, &["n1".into(), "n2".into(), "n3".into()]).await.unwrap() && s.backup_codes_left(you).await.unwrap() == 3 && !s.use_backup_code(you, "c2").await.unwrap());
    for _ in 0..4 { s.second_failed(you, 2, 900).await.unwrap() }
    let a = s.auth_of(you).await.unwrap().unwrap();
    assert!(a.second_fails == 4 && a.second_wait > crate::api::now());
    s.second_passed(you).await.unwrap();
    assert_eq!(s.auth_of(you).await.unwrap().unwrap().second_wait, 0);
    assert!(s.users(0, 0).await.unwrap().iter().any(|u| u.id == you && u.two_factor));
    assert!(s.totp_off(you).await.unwrap() && s.auth_of(you).await.unwrap().unwrap().totp.is_empty() && s.backup_codes_left(you).await.unwrap() == 0);

    // Passkeys.
    let k = s.add_passkey(you, "cred1", "aa", 3, "Phone").await.unwrap().unwrap();
    assert!(matches!(s.add_passkey(me, "cred1", "bb", 0, "x").await, Err(Error::Duplicate)));
    let p = s.passkey_by_credential("cred1").await.unwrap().unwrap();
    assert!(p.id == k && p.user_id == you && p.public_key == "aa" && p.sign_count == 3 && p.name == "Phone" && p.used == 0);
    assert!(s.passkey_by_credential("cred2").await.unwrap().is_none());
    assert!(s.passkey_used(k, 3, 4).await.unwrap() && !s.passkey_used(k, 3, 5).await.unwrap(), "another sign-in got there first");
    assert!(s.passkeys(you).await.unwrap()[0].used > 0);
    assert!(!s.rename_passkey(me, k, "Mine").await.unwrap() && s.rename_passkey(you, k, "Laptop").await.unwrap() && s.passkeys(you).await.unwrap()[0].name == "Laptop");
    for i in 1..MAX_PASSKEYS { s.add_passkey(you, &format!("more{i}"), "aa", 0, "k").await.unwrap().unwrap(); }
    assert_eq!(s.add_passkey(you, "one_too_many", "aa", 0, "k").await.unwrap(), None);
    assert!(!s.delete_passkey(me, k).await.unwrap() && s.delete_passkey(you, k).await.unwrap());
    s.update_user(you, false, true, None, &[]).await.unwrap();
    assert!(s.passkey_by_credential("more1").await.unwrap().is_none() && s.user_by_email("you@x").await.unwrap().is_none() && s.auth_of(you).await.unwrap().is_none(), "disabled");
});

both!(api_keys, s, me, {
    let other = s.create_user("u@x", "h", false).await.unwrap();
    let k = s.add_api_key(me, "Bot", "h1", "ct-ab…yz").await.unwrap().unwrap();
    let theirs = s.add_api_key(other, "Theirs", "h2", "ct-cd…wx").await.unwrap().unwrap();
    assert!(matches!(s.add_api_key(me, "Again", "h1", "x").await, Err(Error::Duplicate)), "a hash is only once there");
    let mine = s.api_keys(Some(me), 0).await.unwrap();
    assert_eq!((mine.len(), mine[0].name.as_str(), mine[0].hint.as_str(), mine[0].used, mine[0].email.as_deref()), (1, "Bot", "ct-ab…yz", None, None));
    let all = s.api_keys(None, 0).await.unwrap();
    assert_eq!(all.iter().map(|k| (k.id, k.email.as_deref().unwrap())).collect::<Vec<_>>(), [(theirs, "u@x"), (k, "a@x")]);
    assert_eq!(s.key_user("h1", 1000).await.unwrap(), Some(User { id: me, email: "a@x".into(), admin: true }));
    assert_eq!(s.api_keys(Some(me), 0).await.unwrap()[0].used, Some(1000));
    s.key_user("h1", 1030).await.unwrap();
    assert_eq!(s.api_keys(Some(me), 0).await.unwrap()[0].used, Some(1000), "only once a minute");
    assert_eq!(s.key_user("nope", 1).await.unwrap(), None);
    assert!(!s.delete_api_key(Some(me), theirs).await.unwrap(), "only one's own");
    assert!(s.update_user(other, false, true, None, &[]).await.unwrap());
    assert_eq!(s.key_user("h2", 1).await.unwrap(), None, "a disabled user's keys don't work");
    assert!(s.delete_api_key(None, theirs).await.unwrap(), "admins can");
    assert!(s.delete_api_key(Some(me), k).await.unwrap());
    assert_eq!(s.key_user("h1", 2000).await.unwrap(), None);
    for i in 0..KEYS { assert!(s.add_api_key(me, "k", &format!("many{i}"), "").await.unwrap().is_some()) }
    assert_eq!(s.add_api_key(me, "k", "one more", "").await.unwrap(), None, "there is a limit");
});

both!(wrong_passwords_close_for_longer_each_time, s, _me, {
    let at = crate::api::now();
    assert!(s.password_wait("a").await.unwrap() <= at);
    // Two are free, then 10 seconds, twice as long each time, at most 25.
    assert_eq!(s.password_failed("a", 2, 10, 25).await.unwrap(), 0);
    let waits = [s.password_failed("a", 2, 10, 25).await.unwrap(), s.password_failed("a", 2, 10, 25).await.unwrap(), s.password_failed("a", 2, 10, 25).await.unwrap(), s.password_failed("a", 2, 10, 25).await.unwrap()];
    for (w, after) in waits.iter().zip([10, 20, 25, 25]) { assert!((at + after..=at + after + 2).contains(w), "{waits:?}") }
    assert_eq!(s.password_wait("a").await.unwrap(), waits[3]);
    // Each address counts for itself.
    assert_eq!((s.password_wait("b").await.unwrap(), s.password_failed("b", 2, 10, 25).await.unwrap()), (0, 0));
    s.password_passed("a").await.unwrap();
    assert_eq!((s.password_wait("a").await.unwrap(), s.password_failed("a", 2, 10, 25).await.unwrap()), (0, 0));
    assert!(s.password_failed("b", 2, 10, 25).await.unwrap() > at);
});

both!(a_new_password_forgets_what_strangers_left, s, me, {
    // Somebody signed up with the address of another person, without confirming it, and left ways back in.
    let squat = async |email: &str| {
        let id = s.sign_up(email, "h", false).await.unwrap();
        s.add_api_key(id, "k", &format!("key-{email}"), "k…k").await.unwrap().unwrap();
        s.add_passkey(id, &format!("cred-{email}"), "00", 0, "p").await.unwrap().unwrap();
        let server = s.add_sso_server(&SsoServer { name: email.into(), kind: "oidc".into(), ..SsoServer::default() }).await.unwrap();
        s.connect_sso(server, &format!("sub-{email}"), id).await.unwrap();
        s.set_totp_new(id, "abcd").await.unwrap();
        assert!(s.totp_on(id, "abcd", 1, &["c1".into()]).await.unwrap());
        id
    };
    let left = async |id: i64| (s.api_keys(Some(id), 0).await.unwrap().len(), s.passkeys(id).await.unwrap().len(), s.ways_in(id).await.unwrap().1.len(), s.auth_of(id).await.unwrap().unwrap().totp.is_empty(), s.backup_codes_left(id).await.unwrap());
    // The owner gets a link by email: all of it goes, and the address is now certainly theirs.
    let a = squat("pat@x").await;
    assert_eq!(left(a).await, (1, 1, 1, false, 1));
    assert!(s.reset_password(a, "new").await.unwrap());
    assert_eq!((left(a).await, s.owner("pat@x").await.unwrap()), ((0, 0, 0, true, 0), Some((a, true))));
    // What they make after that stays at the next reset.
    s.add_api_key(a, "mine", "key-mine", "k…e").await.unwrap().unwrap();
    assert!(s.reset_password(a, "newer").await.unwrap());
    assert_eq!(left(a).await.0, 1);
    // An admin sets the password.
    let b = squat("sam@x").await;
    assert!(s.set_password(b, "new", true).await.unwrap());
    assert_eq!(left(b).await, (0, 0, 0, true, 0));
    // The user changes it, knowing the old one: nothing goes.
    let c = squat("kim@x").await;
    assert!(s.set_password(c, "new", false).await.unwrap());
    assert_eq!(left(c).await, (1, 1, 1, false, 1));
    // An address that was confirmed keeps everything, also when an admin sets the password.
    s.add_api_key(me, "k", "key-me", "k…e").await.unwrap().unwrap();
    assert!(s.set_password(me, "new", true).await.unwrap() && s.reset_password(me, "newer").await.unwrap());
    assert_eq!(s.api_keys(Some(me), 0).await.unwrap().len(), 1);
    // Disabled users get no new password by email, and lose nothing.
    let d = squat("lee@x").await;
    assert!(s.update_user(d, false, true, None, &[]).await.unwrap());
    assert!(!s.reset_password(d, "new").await.unwrap());
    assert_eq!((s.api_keys(Some(d), 0).await.unwrap().len(), s.passkeys(d).await.unwrap().len()), (1, 1));
});
