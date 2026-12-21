//! Tools that are part of the app: plans, memory, skills, tasks, helpers and files.

use crate::{store::{Chat, Error as Broken, Task, Tool, User, PAGE}, App};
use serde::Deserialize;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Own { Plan, Remember, Forget, Note, DropNote, Skill, Tasks, SaveTask, Agent, ReadFile, SearchFiles, MakeImage, EditImage, MakeVideo, Events, SaveEvent, DeleteEvent, RunPython, RunJavaScript, RunLua, RepoFiles, SearchRepos, ReadRepoFile, Branches, SwitchBranch, CompareBranches, ListFolder, SearchFolder, ReadFolderFile, EditFolderFile, WriteFolderFile, DeleteFolderFile, AskUser, ToolSearch }
use Own::*;

/// What the tools that run programs take.
const CODE_INPUT: &str = r#"{"type":"object","properties":{"title":{"type":"string","description":"What it finds out, in a few words, in the user's language"},"code":{"type":"string"}},"required":["title","code"]}"#;

/// Longest arguments these tools read. Plans have their own check.
pub const MAX_ARGS: usize = 8 * 1024;
/// In bytes, like everything here: one memory, and the title and the notes of a task.
pub const MEMORY: usize = 600;
pub const TITLE: usize = 200;
pub const NOTES: usize = 500;

impl Own {
    pub const ALL: [Own; 34] = [Plan, Remember, Forget, Note, DropNote, Skill, Tasks, SaveTask, Agent, ReadFile, SearchFiles, MakeImage, EditImage, MakeVideo, Events, SaveEvent, DeleteEvent, RunPython, RunJavaScript, RunLua, RepoFiles, SearchRepos, ReadRepoFile, Branches, SwitchBranch, CompareBranches, ListFolder, SearchFolder, ReadFolderFile, EditFolderFile, WriteFolderFile, DeleteFolderFile, AskUser, ToolSearch];
    /// Run by the image server.
    pub const PICTURES: [Own; 3] = [MakeImage, EditImage, MakeVideo];

    /// For the git repositories of a project.
    pub const REPOS: [Own; 6] = [SearchRepos, ReadRepoFile, RepoFiles, Branches, SwitchBranch, CompareBranches];

    /// For a folder on the user's computer. The browser runs these, and the user decides about every change.
    pub const FOLDER: [Own; 6] = [SearchFolder, ListFolder, ReadFolderFile, EditFolderFile, WriteFolderFile, DeleteFolderFile];

    pub const CALENDAR: [Own; 3] = [Events, SaveEvent, DeleteEvent];

    pub fn name(self) -> &'static str { match self { Plan => "plan", Remember => "remember", Forget => "forget", Note => "remember_for_project", DropNote => "forget_for_project", Skill => "skill", Tasks => "tasks", SaveTask => "save_task", Agent => "agent", ReadFile => "read_file", SearchFiles => "search_files", MakeImage => "make_image", EditImage => "edit_image", MakeVideo => "make_video", Events => "events", SaveEvent => "save_event", DeleteEvent => "delete_event", RunPython => "run_python", RunJavaScript => "run_javascript", RunLua => "run_lua", RepoFiles => "repo_files", SearchRepos => "search_repos", ReadRepoFile => "read_repo_file", Branches => "repo_branches", SwitchBranch => "switch_branch", CompareBranches => "compare_branches", ListFolder => "list_folder", SearchFolder => "search_folder", ReadFolderFile => "read_folder_file", EditFolderFile => "edit_folder_file", WriteFolderFile => "write_folder_file", DeleteFolderFile => "delete_folder_file", AskUser => "ask_user", ToolSearch => "tool_search" } }

    pub fn tool(self) -> Tool {
        let (description, input) = match self {
            Plan => ("Shows the user your plan for a task that needs several tool calls. Call it before you start, and again with the whole list when steps are done, together with your next tool call. Not for questions that you can answer in one or two steps.",
                r#"{"type":"object","properties":{"title":{"type":"string","description":"The goal, in a few words"},"description":{"type":"string","description":"How you want to reach it, in one or two sentences"},"steps":{"type":"array","items":{"type":"object","properties":{"title":{"type":"string"},"status":{"type":"string","enum":["pending","running","done"]}},"required":["title","status"]}}},"required":["title","steps"]}"#),
            Remember => ("Saves one lasting fact about the user for all later chats.", r#"{"type":"object","properties":{"text":{"type":"string","description":"The fact, in one short sentence"}},"required":["text"]}"#),
            Forget => ("Deletes one of your memories about the user.", r#"{"type":"object","properties":{"id":{"type":"integer","description":"The number of the memory"}},"required":["id"]}"#),
            Note => ("Saves one lasting fact about the project, which all of its chats will know.", r#"{"type":"object","properties":{"text":{"type":"string","description":"The fact, in one short sentence"}},"required":["text"]}"#),
            DropNote => ("Deletes something from the memory of the project.", r#"{"type":"object","properties":{"id":{"type":"integer","description":"Its number"}},"required":["id"]}"#),
            Skill => ("Reads the instructions of a skill.", r#"{"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}"#),
            Tasks => ("Lists the user's tasks with their numbers.", r#"{"type":"object","properties":{"done":{"type":"boolean","description":"Also list finished ones"}}}"#),
            SaveTask => ("Adds a task to the user's list, or with an id, changes one. Only what you give is changed. Use it when the user wants to keep track of something.",
                r#"{"type":"object","properties":{"id":{"type":"integer","description":"The number of the task to change"},"title":{"type":"string"},"notes":{"type":"string"},"due":{"type":"string","description":"A day like 2026-12-31, or empty for none"},"done":{"type":"boolean"}}}"#),
            ReadFile => ("Reads one of the files. A long one comes in parts.", r#"{"type":"object","properties":{"file":{"type":"string","description":"Its exact name"},"from":{"type":"integer","description":"The byte to start from; leave it out for the beginning"}},"required":["file"]}"#),
            SearchFiles => ("Searches all files and returns the passages that fit best.", r#"{"type":"object","properties":{"query":{"type":"string","description":"A few words that are likely in the text, in its language"}},"required":["query"]}"#),
            MakeImage => ("Makes a picture from a description. The app shows it to the user right away, so don't add a link or an image to your text.",
                r#"{"type":"object","properties":{"title":{"type":"string","description":"What it shows, in a few words, in the user's language"},"prompt":{"type":"string","description":"A detailed description in English: what is in it, the style, the light and the composition"},"shape":{"type":"string","enum":["1:1","4:3","3:4","3:2","2:3","16:9","9:16"],"description":"Width to height"}},"required":["title","prompt"]}"#),
            EditImage => ("Makes a new picture from one or more pictures in this chat, which the user attached or you made. The app shows it to the user right away.",
                r#"{"type":"object","properties":{"title":{"type":"string","description":"What it shows, in a few words, in the user's language"},"images":{"type":"array","items":{"type":"integer"},"description":"The numbers of the pictures"},"prompt":{"type":"string","description":"What to change, in English, and what has to stay as it is"},"shape":{"type":"string","enum":["1:1","4:3","3:4","3:2","2:3","16:9","9:16"],"description":"Width to height; leave it out to keep the shape"}},"required":["title","images","prompt"]}"#),
            MakeVideo => ("Makes a short video from a description, and if you want, from a picture in this chat that it begins with. It can take many minutes. The app shows it to the user right away.",
                r#"{"type":"object","properties":{"title":{"type":"string","description":"What it shows, in a few words, in the user's language"},"prompt":{"type":"string","description":"A detailed description in English: what is in it, what moves and how, and the style"},"image":{"type":"integer","description":"The number of the picture to begin with"},"seconds":{"type":"number","description":"How long it is; leave it out unless the user wants a certain length"},"shape":{"type":"string","enum":["1:1","4:3","3:4","16:9","9:16"],"description":"Width to height"}},"required":["title","prompt"]}"#),
            Events => ("Lists the events in the user's calendars between two days, with their ids, and says what time it is for the user. With an id, returns everything about that event, like its notes.",
                r#"{"type":"object","properties":{"from":{"type":"string","description":"A day like 2026-12-31; today if left out"},"to":{"type":"string","description":"The last day; a week later if left out"},"id":{"type":"string"}}}"#),
            SaveEvent => ("Adds an event to the user's calendar, or with an id, changes one. Only what you give is changed. An id like 12/20261231T100000 is one time of an event that repeats, and 12 is all of them. To add one, give at least a title and a start.",
                r#"{"type":"object","properties":{"id":{"type":"string","description":"The event to change"},"title":{"type":"string"},"start":{"type":"string","description":"Like 2026-12-31T10:00 in the user's time zone, or 2026-12-31 for whole days"},"end":{"type":"string","description":"Like the start; for whole days, the last day"},"place":{"type":"string"},"notes":{"type":"string"},"repeat":{"type":"string","enum":["never","day","week","month","year"]},"interval":{"type":"integer","description":"2 is every second day, week and so on"},"days":{"type":"array","items":{"type":"string","enum":["MO","TU","WE","TH","FR","SA","SU"]},"description":"For weeks"},"until":{"type":"string","description":"The last day it may repeat"},"calendar":{"type":"integer","description":"For a new event; leave it out for the usual one"}}}"#),
            DeleteEvent => ("Deletes an event, or with an id like 12/20261231T100000, only this one of its times.", r#"{"type":"object","properties":{"id":{"type":"string"}},"required":["id"]}"#),
            RunPython => ("Runs a Python program and returns what it prints, and the value of its last line. Use it for exact results: arithmetic, dates, statistics, counting, or checking code. It has no network, can't see the files of this chat, can't start other programs, and forgets everything afterwards. Only text comes back.",
                CODE_INPUT),
            RunJavaScript => ("Runs a JavaScript program with Node.js and returns what it prints, and the value of its last line. Use it for exact results, or to check JavaScript. It has Node's own modules but no others, no network, can't see the files of this chat, can't start other programs, and forgets everything afterwards. Only text comes back.", CODE_INPUT),
            RunLua => ("Runs a Lua program and returns what it prints, and the value of its last line. Use it for exact results, or to check Lua. It has Lua's own libraries, no network, can't see the files of this chat, can't start other programs, and forgets everything afterwards. Only text comes back.", CODE_INPUT),
            RepoFiles => ("Lists the files in a folder of the project's git repositories, or with a part of a name, finds files anywhere below it.",
                r#"{"type":"object","properties":{"repo":{"type":"string","description":"The name of one repository; all if left out"},"path":{"type":"string","description":"A folder; the top if left out"},"name":{"type":"string","description":"A part of the path of the files to find"},"branch":{"type":"string","description":"Another branch or tag than the current one"}}}"#),
            SearchRepos => ("Searches the files of the project's git repositories for text, and returns the lines with their numbers.",
                r#"{"type":"object","properties":{"query":{"type":"string","description":"Text or an extended regular expression, like the name of a function. Upper and lower case are the same"},"repo":{"type":"string","description":"The name of one repository; all if left out"},"path":{"type":"string","description":"Only in this folder or file"},"branch":{"type":"string","description":"Another branch or tag than the current one"}},"required":["query"]}"#),
            ReadRepoFile => ("Reads a file of a git repository. A long one comes in parts.",
                r#"{"type":"object","properties":{"repo":{"type":"string"},"file":{"type":"string","description":"Its path in the repository"},"from_line":{"type":"integer","description":"The line to start from; leave it out for the beginning"},"branch":{"type":"string","description":"Another branch or tag than the current one"}},"required":["repo","file"]}"#),
            Branches => ("Lists branches and tags of the project's git repositories, and says which one each repository is at.",
                r#"{"type":"object","properties":{"query":{"type":"string","description":"A part of the name"},"repo":{"type":"string","description":"The name of one repository; all if left out"}}}"#),
            SwitchBranch => ("Moves the project's git repositories to another branch or tag, for all chats of the project. Without a repo, all that have it. Use it only when the user wants that; to just look at another branch, give it to the other tools.",
                r#"{"type":"object","properties":{"to":{"type":"string","description":"The exact name of the branch or tag"},"repo":{"type":"string","description":"The name of one repository"}},"required":["to"]}"#),
            CompareBranches => ("Compares two branches or tags of the git repositories. Without a path it lists the changed files, and with one it shows the changes there.",
                r#"{"type":"object","properties":{"from":{"type":"string","description":"The older branch or tag"},"to":{"type":"string","description":"The newer one"},"repo":{"type":"string","description":"The name of one repository; all if left out"},"path":{"type":"string","description":"A folder or file"}},"required":["from","to"]}"#),
            ListFolder => ("Lists what is in the user's folder, or with a part of a name, finds files anywhere below it. Files that git ignores are left out.",
                r#"{"type":"object","properties":{"path":{"type":"string","description":"A folder in it; the top if left out"},"name":{"type":"string","description":"A part of the path of the files to find"}}}"#),
            SearchFolder => ("Searches the files in the user's folder for text, and returns the lines with their numbers.",
                r#"{"type":"object","properties":{"query":{"type":"string","description":"Text or a JavaScript regular expression, like the name of a function. Upper and lower case are the same"},"path":{"type":"string","description":"Only in this folder or file"}},"required":["query"]}"#),
            ReadFolderFile => ("Reads a file in the user's folder. A long one comes in parts.",
                r#"{"type":"object","properties":{"file":{"type":"string","description":"Its path in the folder"},"from_line":{"type":"integer","description":"The line to start from; leave it out for the beginning"}},"required":["file"]}"#),
            EditFolderFile => ("Changes a part of a file in the user's folder. Read the file first. For several parts, call it several times.",
                r#"{"type":"object","properties":{"file":{"type":"string","description":"Its path in the folder"},"old_text":{"type":"string","description":"The lines to replace, exactly as they are in the file, with enough of them to be there only once"},"new_text":{"type":"string","description":"What to put there"},"all":{"type":"boolean","description":"Replace it everywhere in the file"}},"required":["file","old_text","new_text"]}"#),
            WriteFolderFile => ("Writes a new file in the user's folder, or replaces all of one. To change a part of a file, use edit_folder_file.",
                r#"{"type":"object","properties":{"file":{"type":"string","description":"Its path in the folder"},"content":{"type":"string","description":"The whole text of the file"}},"required":["file","content"]}"#),
            DeleteFolderFile => ("Deletes a file in the user's folder.", r#"{"type":"object","properties":{"file":{"type":"string","description":"Its path in the folder"}},"required":["file"]}"#),
            AskUser => ("Asks the user one to four questions and waits for the answers. Each question has two to four answers to choose from, and the user can also write their own. Use it when you need the user's decision or preference to go on, not for what you can find out yourself, and not for a simple yes or no.",
                r#"{"type":"object","properties":{"questions":{"type":"array","description":"One to four questions","items":{"type":"object","properties":{"question":{"type":"string","description":"The whole question, in the user's language"},"header":{"type":"string","description":"A label of one to three words"},"options":{"type":"array","description":"Two to four answers to choose from","items":{"type":"object","properties":{"label":{"type":"string","description":"The answer, in a few words"},"description":{"type":"string","description":"What it means, if that isn't clear"}},"required":["label"]}},"multiple":{"type":"boolean","description":"The user may choose more than one"}},"required":["question","options"]}}},"required":["questions"]}"#),
            ToolSearch => ("Finds tools that aren't loaded yet by words of what they do, and loads them, so that you can call them from then on.",
                r#"{"type":"object","properties":{"query":{"type":"string","description":"A few words, like the name of a tool or what it should do"}},"required":["query"]}"#),
            Agent => ("Gives a self-contained job to a helper, who has your web search and tools and reports back. Good for research with many steps whose details you don't need. The helper can't see this chat or ask questions, so say everything it has to know and what it should report.",
                r#"{"type":"object","properties":{"title":{"type":"string","description":"The job in a few words, for the user"},"task":{"type":"string","description":"The whole job"}},"required":["title","task"]}"#),
        };
        Tool { id: 0, server_id: 0, name: self.name().into(), alias: self.name().into(), description: description.into(), input: input.into(), reads: !matches!(self, Remember | Forget | Note | DropNote | SaveTask | SaveEvent | DeleteEvent | SwitchBranch | EditFolderFile | WriteFolderFile | DeleteFolderFile) }
    }

    /// What a web page or a tool says must not get into the memory or delete something there unseen. Git servers
    /// also choose the names of branches, which models always see.
    pub fn careful(self) -> bool { matches!(self, Remember | Forget | Note | DropNote | SaveEvent | DeleteEvent) }

    /// Others would notice it in a project that is shared.
    pub fn touches_others(self) -> bool { matches!(self, Note | DropNote | SwitchBranch) }
    /// Whether an admin can decide if users are asked before it runs. The user sees every change in the folder anyway,
    /// and the others only show something or ask the user themselves.
    pub fn ruled(self) -> bool { !Own::FOLDER.contains(&self) && !matches!(self, Plan | AskUser | ToolSearch) }
}

/// Runs everything that only needs the database. An error is for the model, which can then do better.
pub async fn run(app: &App, user: &User, chat: &Chat, what: Own, args: &str) -> Result<Result<String, &'static str>, Broken> {
    #[derive(Deserialize)]
    struct Args { id: Option<i64>, text: Option<String>, name: Option<String>, title: Option<String>, notes: Option<String>, due: Option<String>, done: Option<bool> }
    let Some(a) = Some(args).filter(|a| a.len() <= MAX_ARGS).and_then(|a| serde_json::from_str::<Args>(a).ok()) else { return Ok(Err("The arguments have a wrong type, or are too long.")) };
    let store = &app.store;
    Ok(match what {
        Plan | Agent | AskUser | ToolSearch | ReadFile | SearchFiles | MakeImage | EditImage | MakeVideo | Events | SaveEvent | DeleteEvent | RunPython | RunJavaScript | RunLua | RepoFiles | SearchRepos | ReadRepoFile | Branches | SwitchBranch | CompareBranches | ListFolder | SearchFolder | ReadFolderFile | EditFolderFile | WriteFolderFile | DeleteFolderFile => Err("This can't run here."),
        Remember | Note => {
            let Some((owner, project)) = whose(user, chat, what) else { return Ok(Err(NOT_YOURS)) };
            let Some(t) = a.text.as_deref().map(str::trim).filter(|t| !t.is_empty() && t.len() <= MEMORY) else { return Ok(Err("The text is missing or too long. One short sentence is enough.")) };
            let old = store.memories(owner, project).await?;
            if let Some(m) = old.iter().find(|m| m.text == t) { return Ok(Ok(format!("You know this already, as #{}.", m.id))) }
            if old.len() >= PAGE { return Ok(Err("The memory is full. Forget something that matters less first.")) }
            Ok(format!("Saved as #{}.", store.add_memory(owner, project, t).await?))
        }
        Forget | DropNote => match (a.id, whose(user, chat, what)) { (Some(i), Some((owner, project))) if store.forget(owner, project, Some(i)).await? => Ok("Forgotten.".into()), _ => Err("There is no memory with this number.") },
        Skill => match store.skill(user.id, a.name.as_deref().unwrap_or("")).await? { Some(t) => Ok(t), None => Err("There is no skill with this name.") },
        Tasks => {
            let all = store.tasks(user.id, a.done == Some(true)).await?;
            let line = |t: &Task| format!("#{} {}{}{}{}\n", t.id, if t.done { "(done) " } else { "" }, t.title, t.due.as_ref().map_or(String::new(), |d| format!(", due {d}")), if t.notes.is_empty() { String::new() } else { format!("\n  {}", t.notes.replace('\n', "\n  ")) });
            Ok(if all.is_empty() { "There are no tasks.".into() } else { all.iter().map(line).collect() })
        }
        SaveTask => {
            let mut t = match a.id {
                Some(i) => match store.task(user.id, i).await? { Some(t) => t, None => return Ok(Err("There is no task with this number.")) },
                None => Task { id: 0, title: String::new(), notes: String::new(), due: None, done: false },
            };
            if let Some(v) = a.title { t.title = v }
            if let Some(v) = a.notes { t.notes = v }
            if let Some(v) = a.due { t.due = Some(v) }
            if let Some(v) = a.done { t.done = v }
            match save(app, user, t).await? { Ok(id) => Ok(format!("Saved as #{id}.")), Err(Refused(_, why)) => Err(why) }
        }
    })
}

/// Whose memory a tool is for: that of the user, or the one of the project, which they may have to leave alone.
fn whose(user: &User, chat: &Chat, what: Own) -> Option<(i64, Option<i64>)> {
    if matches!(what, Remember | Forget) { return Some((user.id, None)) }
    chat.home.as_ref().filter(|h| h.changes).map(|h| (h.owner, Some(h.project)))
}
const NOT_YOURS: &str = "The user may not change this project.";

/// What a call is about, where the model only says a number: the memory that goes, the title of the task, or the event.
pub async fn about(app: &App, user: &User, chat: &Chat, what: Own, args: &str) -> Result<Option<String>, Broken> {
    if matches!(what, SaveEvent | DeleteEvent) { return super::calendar::about(app, user, args).await }
    #[derive(Deserialize)]
    struct Args { id: i64 }
    let Some(a) = Some(args).filter(|a| a.len() <= MAX_ARGS).and_then(|a| serde_json::from_str::<Args>(a).ok()) else { return Ok(None) };
    Ok(match what {
        Forget | DropNote => match whose(user, chat, what) { Some((owner, project)) => app.store.memories(owner, project).await?, None => Vec::new() }.into_iter().find(|m| m.id == a.id).map(|m| m.text),
        SaveTask => app.store.task(user.id, a.id).await?.map(|t| t.title),
        _ => None,
    })
}

/// Why a task wasn't saved: a code for the browser, and words for the model.
pub struct Refused(pub &'static str, pub &'static str);

/// Checks a task and saves it.
pub async fn save(app: &App, user: &User, mut t: Task) -> Result<Result<i64, Refused>, Broken> {
    t.title = t.title.trim().into();
    t.notes = t.notes.trim().into();
    t.due = t.due.map(|d| d.trim().to_owned()).filter(|d| !d.is_empty());
    Ok(Err(
        if t.title.is_empty() { Refused("empty", "A task needs a title.") }
        else if t.title.len() > TITLE || t.notes.len() > NOTES { Refused("too_large", "The title or the notes are too long.") }
        else if t.due.as_deref().is_some_and(|d| !is_day(d)) { Refused("bad_setting", "The day has to look like 2026-12-31.") }
        else if t.id == 0 && app.store.tasks(user.id, false).await?.len() >= PAGE { Refused("too_many", "The list is full. Some tasks have to be finished first.") }
        else { match app.store.save_task(user.id, &t).await? { Some(id) => return Ok(Ok(id)), None => Refused("not_found", "There is no task with this number.") } }
    ))
}

fn is_day(s: &str) -> bool {
    let mut n = s.split('-').map(|p| if p.bytes().all(|b| b.is_ascii_digit()) { p.parse::<u32>().unwrap_or(0) } else { 0 });
    let (y, m, d) = (n.next().unwrap_or(0), n.next().unwrap_or(0), n.next().unwrap_or(0));
    let days = match m { 2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29, 2 => 28, 4 | 6 | 9 | 11 => 30, 1..=12 => 31, _ => 0 };
    s.len() == 10 && y >= 1000 && (1..=days).contains(&d)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn days() {
        for d in ["2026-12-31", "2028-02-29", "2000-02-29"] { assert!(is_day(d), "{d}") }
        for d in ["2026-02-29", "2100-02-29", "2026-13-01", "2026-00-10", "2026-04-31", "31-12-2026", "2026-1-01", "tomorrow", "", "2026-12-3x", "2026-12-31-"] { assert!(!is_day(d), "{d}") }
    }
    #[test]
    fn schemas_are_valid() { for t in Own::ALL.map(Own::tool) { assert_eq!(serde_json::from_str::<serde_json::Value>(&t.input).unwrap()["type"], "object", "{}", t.name); } }
}
