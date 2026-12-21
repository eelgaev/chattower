//! How models look into the git repositories of a project: find, search and read files in any branch or tag, compare two
//! of them, and move repositories to another one for the user.

use super::own::Own;
use crate::{client::{self, Error}, repos::{self, Said, Storage, To}, store::{Chat, Error as Broken, Repo, User}, App};
use serde::Deserialize;
use serde_json::{json, Value};

/// Most bytes of one answer.
const MOST: usize = 16 * 1024;
/// How long a model waits until a branch is loaded. The user sees that it works on it.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(8 * 60);

#[derive(Deserialize, Default)]
#[serde(default)]
struct Args { repo: Option<String>, path: Option<String>, name: Option<String>, query: Option<String>, file: Option<String>, from_line: Option<u64>, branch: Option<String>, from: Option<String>, to: Option<String> }

/// The text for the model, and what it can cite. An error is for the model too.
pub type Answer = Result<(String, Vec<Value>), String>;

/// The repositories that the model can look into in this chat.
pub async fn here(app: &App, user: &User, chat: &Chat) -> Result<Vec<Repo>, Broken> {
    let Some(h) = &chat.home else { return Ok(Vec::new()) };
    if !(user.admin || app.store.may(user.id, repos::GIT).await?) || repos::storage(app).await?.is_none() { return Ok(Vec::new()) }
    app.store.repos(h.owner, h.project).await
}

/// Whose limit counts.
fn owner(chat: &Chat) -> i64 { chat.home.as_ref().map_or(0, |h| h.owner) }

/// Where a repository is, for models and people.
pub fn place(r: &Repo) -> String { match r.at.split_once("/tags/") { Some((_, t)) => format!("tag {t}"), None => format!("branch {}", repos::short(&r.at)) } }

fn why(e: &Error) -> String {
    match e.code {
        "server_timeout" => "It took too long. Ask for less, like one folder or one repository.".into(),
        c => format!("This doesn't work right now: {c}."),
    }
}

/// `space` is how many bytes the answer may have.
pub async fn run(app: &'static App, user: &User, chat: &Chat, what: Own, args: &str, space: usize) -> Result<Answer, Broken> {
    let Ok(a) = serde_json::from_str::<Args>(args) else { return Ok(Err("The arguments have a wrong type.".into())) };
    let (all, Some(st)) = (here(app, user, chat).await?, repos::storage(app).await?) else { return Ok(Err("The repositories can't be read right now.".into())) };
    let one = |n: &str| all.iter().find(|r| r.name.eq_ignore_ascii_case(n.trim()));
    let picked: Vec<&Repo> = match a.repo.as_deref().filter(|n| !n.trim().is_empty()) {
        None => all.iter().collect(),
        Some(n) => match one(n) { Some(r) => vec![r], None => return Ok(Err(format!("There is no repository with this name. There are: {}.", all.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ")))) },
    };
    let space = space.min(MOST).saturating_sub(700);
    let text = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);

    match what {
        Own::Branches => { let _turn = app.room.acquire_many(64).await; Ok(Ok((branches(app, &st, &picked, &text(&a.query).unwrap_or_default(), space).await, Vec::new()))) }
        Own::SwitchBranch => {
            if !chat.home.as_ref().is_some_and(|h| h.changes) { return Ok(Err("The user may not change this project.".into())) }
            let Some(to) = text(&a.to) else { return Ok(Err("Say in `to` which branch or tag it should be.".into())) };
            switch(app, user, chat, &st, picked, &to).await
        }
        _ => {
            // A branch that isn't here yet is loaded first, next to the one where the repository is.
            let mut places = Vec::new();
            let wanted: Vec<String> = if what == Own::CompareBranches { match (text(&a.from), text(&a.to)) { (Some(f), Some(t)) => vec![f, t], _ => return Ok(Err("Say in `from` and `to` which two branches or tags to compare.".into())) } } else { text(&a.branch).into_iter().collect() };
            for r in &picked {
                let mut at = Vec::new();
                for w in &wanted { if let Some(full) = repos::find(&st, r, w).await { at.push(full) } }
                if at.len() < wanted.len() || r.at.is_empty() { continue }
                if wanted.is_empty() { at.push(r.at.clone()) }
                let mut missing = false;
                for full in &at { if *full != r.at { missing |= !load(app, chat, &st, r, full).await } }
                if !missing { places.push((*r, at)) }
            }
            if places.is_empty() { return Ok(Err(if wanted.is_empty() { "The repositories aren't loaded yet. Their state is shown to the user in the project." } else { "No repository has this branch or tag, or it could not be loaded. Look for it with repo_branches." }.into())) }
            let _turn = app.turn(user.id).await;
            let _room = app.room.acquire_many(64).await;
            match what {
                Own::RepoFiles => files(&st, &places, &text(&a.path).unwrap_or_default(), &text(&a.name).unwrap_or_default(), space).await.map_or_else(|e| Ok(Err(why(&e))), Ok),
                Own::SearchRepos => search(app, chat.id, &st, &places, &a, space).await,
                Own::ReadRepoFile => read(app, chat.id, &st, &places, &a, space).await,
                Own::CompareBranches => compare(&st, &places, &text(&a.path).unwrap_or_default(), space).await.map_or_else(|e| Ok(Err(why(&e))), Ok),
                _ => Ok(Err("This can't run here.".into())),
            }
        }
    }
}

/// Makes sure that a branch or tag is here.
async fn load(app: &'static App, chat: &Chat, st: &Storage, r: &Repo, full: &str) -> bool {
    let has = async || repos::tell(st, r, &["rev-parse", "--verify", "-q", "--end-of-options", full], 100).await.is_ok_and(|s| s.code == 0);
    if has().await { return true }
    repos::begin(app, owner(chat), &r.id, To::Also(full.into()));
    let _ = tokio::time::timeout(PATIENCE, app.repos.idle(std::slice::from_ref(&r.id))).await;
    has().await
}

async fn branches(app: &App, st: &Storage, all: &[&Repo], query: &str, space: usize) -> String {
    let mut out = String::new();
    for (i, r) in all.iter().enumerate() {
        let state = if app.repos.loading(&r.id).is_some() { ", being loaded right now" } else if r.at.is_empty() { ", not loaded" } else { "" };
        out += &format!("{}, now at {}{state}:\n", r.name, place(r));
        // Each gets a fair part.
        let most = out.len() + space.saturating_sub(out.len()) / (all.len() - i);
        let mut left = 0;
        let query = query.to_lowercase();
        repos::names(st, r, |n| {
            if !query.is_empty() && !repos::short(n).to_lowercase().contains(&query) { return true }
            let line = format!("- {}{}\n", repos::short(n), if n.starts_with("refs/tags/") { " (tag)" } else { "" });
            if out.len() + line.len() + 40 > most { left += 1 } else { out += &line }
            true
        }).await;
        if left > 0 { out += &format!("- and {left} more\n") }
    }
    out
}

async fn switch(app: &'static App, user: &User, chat: &Chat, st: &Storage, picked: Vec<&Repo>, to: &str) -> Result<Answer, Broken> {
    // `there` is how many are where they should be.
    let (mut moving, mut out, mut there) = (Vec::new(), String::new(), 0);
    for r in picked {
        match repos::find(st, r, to).await {
            None => out += &format!("{} has no {to}, and stays at {}.\n", r.name, place(r)),
            Some(full) if full == r.at => { there += 1; out += &format!("{} is there already.\n", r.name) }
            Some(full) => { if repos::begin(app, owner(chat), &r.id, To::Switch(full)) { moving.push(r.id.clone()) } else { out += &format!("{} is being loaded right now, so it can't move.\n", r.name) } }
        }
    }
    let late = tokio::time::timeout(PATIENCE, app.repos.idle(&moving)).await.is_err();
    for r in here(app, user, chat).await?.iter().filter(|r| moving.contains(&r.id)) {
        if r.error.is_empty() { there += 1 }
        out += &if !r.error.is_empty() { format!("{} could not move: {}. It stays at {}.\n", r.name, r.error.split(' ').next().unwrap_or(""), place(r)) } else if late { format!("{} is still being loaded.\n", r.name) } else { format!("{} is now at {}.\n", r.name, place(r)) };
    }
    Ok(if there == 0 { Err(out) } else { Ok((out, Vec::new())) })
}

type Places<'a> = [(&'a Repo, Vec<String>)];

/// The names in one folder, or everywhere if a part of the name is given.
async fn files(st: &Storage, places: &Places<'_>, path: &str, name: &str, space: usize) -> client::Result<Answer> {
    let (mut out, path) = (String::new(), path.trim_matches('/'));
    let (inside, name) = (if path.is_empty() || path == "." { String::new() } else { format!("{path}/") }, name.to_lowercase());
    for (i, (r, at)) in places.iter().enumerate() {
        let most = out.len() + space.saturating_sub(out.len()) / (places.len() - i);
        let mut args = vec!["ls-tree", "-l"];
        if !name.is_empty() { args.push("-r") }
        args.extend([at[0].as_str(), "--"]);
        if !inside.is_empty() { args.push(&inside) }
        let (mut rest, mut lines, mut left) = (Vec::new(), String::new(), 0);
        let said = repos::each(repos::ask(st, r, &args)?, |b| {
            rest.extend_from_slice(b);
            while let Some(n) = rest.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = rest.drain(..=n).collect();
                let line = String::from_utf8_lossy(&line);
                let Some((about, file)) = line.trim_end().split_once('\t') else { continue };
                if !name.is_empty() && !file.to_lowercase().contains(&name) { continue }
                let mut w = about.split_whitespace().skip(1);
                let line = match (w.next(), w.nth(1)) { (Some("tree"), _) => format!("{file}/\n"), (Some("commit"), _) => format!("{file} (another repository, not loaded)\n"), (_, size) => format!("{file} ({} bytes)\n", size.unwrap_or("?")) };
                if out.len() + lines.len() + line.len() + 120 > most { left += 1 } else { lines += &line }
            }
            rest.len() < 64 * 1024
        }).await?;
        if said.code != 0 { continue }
        if lines.is_empty() && places.len() > 1 { continue }
        out += &format!("{} ({}):\n{}", r.name, repos::short(&at[0]), if lines.is_empty() { "Nothing here.\n" } else { &lines });
        if left > 0 { out += &format!("and {left} more; look into a folder, or give a part of the name\n") }
    }
    Ok(if out.is_empty() { Err("Nothing was found.".into()) } else { Ok((out, Vec::new())) })
}

/// Where people can look at a file. Servers have different addresses for it, and for unknown ones the repository has to do.
fn link(r: &Repo, commit: &str, file: &str, line: u64) -> String {
    let base = r.url.trim_end_matches(".git");
    let host = client::Url::parse(&r.url).map(|u| u.host().to_ascii_lowercase()).unwrap_or_default();
    let file: String = file.split('/').map(client::percent).collect::<Vec<_>>().join("/");
    if host == "github.com" { format!("{base}/blob/{commit}/{file}#L{line}") }
    else if host.contains("gitlab") { format!("{base}/-/blob/{commit}/{file}#L{line}") }
    else if host == "bitbucket.org" { format!("{base}/src/{commit}/{file}#lines-{line}") }
    else if host == "codeberg.org" || host.contains("gitea") || host.contains("forgejo") { format!("{base}/src/commit/{commit}/{file}#L{line}") }
    else { base.into() }
}

fn source(n: i64, r: &Repo, at: &str, file: &str, line: u64, text: &str) -> Value {
    let commit = if at == r.at { r.head.as_str() } else { repos::short(at) };
    json!({ "n": n, "code": true, "title": format!("{}/{file}", r.name), "url": link(r, commit, file, line), "text": text.trim().chars().take(240).collect::<String>() })
}

async fn search(app: &App, chat: i64, st: &Storage, places: &Places<'_>, a: &Args, space: usize) -> Result<Answer, Broken> {
    let query = a.query.as_deref().unwrap_or("").trim();
    if query.is_empty() || query.contains('\0') { return Ok(Err("The query is missing.".into())) }
    let path = a.path.as_deref().unwrap_or("").trim().trim_matches('/');
    let (mut out, mut sources, mut problem) = (String::new(), Vec::new(), None);
    for (i, (r, at)) in places.iter().enumerate() {
        let most = space.saturating_sub(out.len()) / (places.len() - i);
        let ask = async |how: &str| {
            let mut args = vec!["grep", "-I", "-i", "-n", "--no-color", "--heading", "--break", "-C", "1", "-m", "6", how, "-e", query, "--end-of-options", at[0].as_str(), "--"];
            if !path.is_empty() && path != "." { args.push(path) }
            repos::tell(st, r, &args, most).await
        };
        // Looking for something that was found before can take forever.
        let again = query.as_bytes().windows(2).any(|w| w[0] == b'\\' && w[1].is_ascii_digit());
        let said = match ask(if again { "-F" } else { "-E" }).await { Ok(Said { code, .. }) if code > 1 => ask("-F").await, s => s };
        let said = match said { Ok(s) => s, Err(e) => { problem = Some(why(&e)); continue } };
        // Files are apart by empty lines, and each begins with its name.
        for block in said.text.split("\n\n") {
            let Some((name, lines)) = block.trim_start_matches('\n').split_once('\n') else { continue };
            let Some(file) = name.strip_prefix(at[0].as_str()).and_then(|n| n.strip_prefix(':')) else { continue };
            let n = app.store.number_sources(chat, 1).await?;
            out += &format!("[{n}] {}/{file}\n{}\n\n", r.name, lines.trim_end());
            let line = lines.lines().find_map(|l| l.split_once(':').and_then(|l| l.0.parse().ok())).unwrap_or(1);
            sources.push(source(n, r, &at[0], file, line, lines));
        }
        if said.more { out += &format!("There is more in {}. Search for something rarer, or in one folder.\n\n", r.name) }
    }
    if out.is_empty() { return Ok(match problem { Some(p) => Err(p), None => Ok(("Nothing was found. Try another word, or look at the files.".into(), sources)) }) }
    if let Some(p) = problem { out += &p }
    Ok(Ok((out, sources)))
}

async fn read(app: &App, chat: i64, st: &Storage, places: &Places<'_>, a: &Args, space: usize) -> Result<Answer, Broken> {
    let given = a.file.as_deref().unwrap_or("").trim().trim_start_matches('/');
    if given.is_empty() { return Ok(Err("Say in `file` which file to read.".into())) }
    let from = a.from_line.unwrap_or(1).max(1);
    for (r, at) in places {
        // Searches show files as "repository/file".
        let mut names = vec![given];
        if let Some(n) = given.strip_prefix(r.name.as_str()).and_then(|n| n.strip_prefix('/')) { names.insert(0, n) }
        for file in names {
            let (object, mut line, mut text, mut binary) = (format!("{}:{file}", at[0]), 1, Vec::new(), false);
            let run = match repos::ask(st, r, &["cat-file", "blob", &object]) { Ok(c) => c, Err(e) => return Ok(Err(why(&e))) };
            let said = repos::each(run, |b| {
                binary |= line == 1 && b.contains(&0);
                for part in b.split_inclusive(|c| *c == b'\n') {
                    if line >= from { let n = part.len().min(space - text.len()); text.extend_from_slice(&part[..n]); if n < part.len() { return false } }
                    if part.ends_with(b"\n") { line += 1 }
                }
                !binary
            }).await;
            let said = match said { Ok(s) => s, Err(e) => return Ok(Err(why(&e))) };
            if binary { return Ok(Err("This file is not text.".into())) }
            if said.code != 0 { continue }
            if text.is_empty() { return Ok(Err(if line < from { format!("The file has only {line} lines.") } else { "The file is empty.".into() })) }
            // The end may be in the middle of a line.
            if said.more { if let Some(n) = text.iter().rposition(|b| *b == b'\n') { text.truncate(n + 1) } }
            let text = String::from_utf8_lossy(&text);
            let last = from + (text.lines().count() as u64).saturating_sub(1);
            let n = app.store.number_sources(chat, 1).await?;
            let more = if said.more { format!("\n[There is more. To go on, read from line {}.]", last + 1) } else { String::new() };
            return Ok(Ok((format!("[{n}] {}/{file} ({}), lines {from} to {last}\n{text}{more}", r.name, repos::short(&at[0])), vec![source(n, r, &at[0], file, from, &text)])));
        }
    }
    Ok(Err("There is no such file. Give the path from a search or from repo_files, and the repository.".into()))
}

async fn compare(st: &Storage, places: &Places<'_>, path: &str, space: usize) -> client::Result<Answer> {
    let (mut out, path) = (String::new(), path.trim_matches('/'));
    for (i, (r, at)) in places.iter().enumerate() {
        let most = space.saturating_sub(out.len()) / (places.len() - i);
        let mut args = vec!["diff", "--no-color", "--no-ext-diff", "--no-textconv", if path.is_empty() { "--stat=100,80" } else { "--patch" }, "--end-of-options", &at[0], &at[1], "--"];
        if !path.is_empty() { args.push(path) }
        let said = repos::tell(st, r, &args, most.saturating_sub(120)).await?;
        if said.code != 0 { continue }
        out += &format!("{}, from {} to {}:\n{}{}\n", r.name, repos::short(&at[0]), repos::short(&at[1]), if said.text.is_empty() { "No differences.\n" } else { &said.text }, if said.more { "[There is more. Give a path to see less.]\n" } else { "" });
    }
    Ok(if out.is_empty() { Err("They could not be compared.".into()) } else { Ok((out, Vec::new())) })
}
