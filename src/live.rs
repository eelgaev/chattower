//! Replies run by themselves, apart from the browser that asked for one. Any browser of the user can follow a
//! reply, leave it and come back to it, also from another device. Only the stop button ends it early.

use crate::http::{Conn, Fail, Quiet};
use serde::Serialize;
use serde_json::{Map, Value};
use std::{collections::{HashMap, VecDeque}, future::Future, ops::Deref, sync::{atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering}, Arc, Mutex}, time::Duration};
use tokio::sync::{mpsc, Notify};

/// Where the events of a reply go: a browser that waits for them, or everyone who follows a reply that runs by itself.
pub trait Sink: Send {
    fn event<T: Serialize + Sync>(&mut self, v: &T) -> impl Future<Output = Result<(), Fail>> + Send;
    /// Keeps proxies from closing a quiet stream.
    fn ping(&mut self) -> impl Future<Output = Result<(), Fail>> + Send;
    /// Finishes when nobody wants the answer any more.
    fn gone(&self) -> impl Future<Output = ()> + Send;
    /// Asks a browser that has all these files for them. `false` if none has them.
    fn ask_for(&mut self, v: &Value, files: &[u64]) -> impl Future<Output = Result<bool, Fail>> + Send;
}

impl Sink for Conn {
    fn event<T: Serialize + Sync>(&mut self, v: &T) -> impl Future<Output = Result<(), Fail>> + Send { Conn::event(self, v) }
    fn ping(&mut self) -> impl Future<Output = Result<(), Fail>> + Send { Conn::ping(self) }
    fn gone(&self) -> impl Future<Output = ()> + Send { Conn::gone(self) }
    async fn ask_for(&mut self, v: &Value, _: &[u64]) -> Result<bool, Fail> { Conn::event(self, v).await.map(|_| true) }
}

/// Events that keep their newest value, for a browser that comes in the middle.
const STICKY: [&str; 13] = ["model", "server_id", "shortened", "tools_cut", "waiting", "loading", "speed", "writer", "unread", "gone", "no_files", "no_tools", "no_effort"];
/// How many events wait for a slow browser before it is let go. It can come back.
const BEHIND: usize = 256;
/// Bytes of events that the browsers of a reply have yet to take. Above this, the reply waits for them, as it waits
/// for a connection when it writes there: pieces of a picture come faster than a slow browser takes them, and would pile up.
const QUEUED: usize = 8 * 1024;
/// How long a reply waits for browsers that take nothing. Then those that are behind are let go; they can come back.
const PATIENCE: Duration = Duration::from_secs(30);
/// Messages that the user can send into a running reply before it reads them.
pub const INBOX: usize = 4;
/// Browsers of one user that follow replies at once. Each keeps one of the few connections for as long as its reply
/// runs, so one user mustn't be able to take them all.
const FOLLOWING: usize = 8;

/// A message that the user sent while the reply was running. The model reads it after its next step.
pub struct Steer { pub text: String, pub files: Vec<crate::files::Attached>, pub has: Vec<u64>, /// The memory its text takes.
    pub _room: Option<tokio::sync::SemaphorePermit<'static>> }

/// One browser that follows a reply, with the files of the chat it has, and the folder it has open.
struct Follower { to: mpsc::Sender<Arc<Line>>, has: Arc<[u64]>, folder: Option<String> }

/// What a browser gets from a reply, one event after the other.
pub type Lines = mpsc::Receiver<Arc<Line>>;

/// An event on its way to the browsers. Until the last of them has taken it, it counts for its reply.
pub struct Line { text: Box<str>, queue: Arc<Queue> }

impl Line {
    fn new(v: &Value, queue: &Arc<Queue>) -> Arc<Line> {
        let text: Box<str> = format!("data: {v}\n\n").into();
        queue.bytes.fetch_add(text.len(), Ordering::Relaxed);
        Arc::new(Line { text, queue: queue.clone() })
    }
}
impl Deref for Line { type Target = str; fn deref(&self) -> &str { &self.text } }
impl Drop for Line {
    fn drop(&mut self) {
        self.queue.bytes.fetch_sub(self.text.len(), Ordering::Relaxed);
        self.queue.taken.notify_waiters();
    }
}

/// The events of a reply that browsers haven't taken yet.
#[derive(Default)]
struct Queue { bytes: AtomicUsize, taken: Notify }

/// The part of a message that is written but not saved yet. A browser that comes back saves it first, so that the
/// database and the events after that fit together without a gap.
pub struct Pending { pub chat: i64, pub server: i64, pub model: String, pub message: Option<i64>, pub kind: &'static str, pub meta: Option<String>, pub text: String, /** The kind of block for what the model says. */ pub words: &'static str }

pub type Shared = Arc<tokio::sync::Mutex<Pending>>;

/// One running reply.
pub struct Hub {
    pub chat: i64,
    pub user: i64,
    /// The question that is being answered. The reply's messages come after it.
    question: AtomicI64,
    followers: Mutex<Vec<Follower>>,
    sticky: Mutex<Map<String, Value>>,
    stopped: AtomicBool,
    stop: Notify,
    inbox: Mutex<(VecDeque<Steer>, bool)>,
    /// What the user sees being written.
    shown: Mutex<Option<Shared>>,
    queue: Arc<Queue>,
}

/// The running replies, by chat, and how many browsers of each user follow one.
#[derive(Default)]
pub struct Replies(Mutex<HashMap<i64, Arc<Hub>>>, Mutex<HashMap<i64, usize>>);

/// A place of one user for following a reply, until it is dropped.
pub struct Watching<'a>(&'a Replies, i64);
impl Drop for Watching<'_> {
    fn drop(&mut self) {
        let mut all = (self.0).1.lock().unwrap();
        if let Some(n) = all.get_mut(&self.1) { *n -= 1; if *n == 0 { all.remove(&self.1); } }
    }
}

impl Replies {
    /// Starts a reply. `None` if the chat already has one.
    pub fn start(&self, chat: i64, user: i64, question: i64) -> Option<Arc<Hub>> {
        let mut all = self.0.lock().unwrap();
        if all.contains_key(&chat) { return None }
        let hub = Arc::new(Hub { chat, user, question: question.into(), followers: Mutex::default(), sticky: Mutex::default(), stopped: false.into(), stop: Notify::new(), inbox: Mutex::default(), shown: Mutex::default(), queue: Arc::default() });
        all.insert(chat, hub.clone());
        Some(hub)
    }
    pub fn get(&self, chat: i64) -> Option<Arc<Hub>> { self.0.lock().unwrap().get(&chat).cloned() }
    /// A place for one more browser of the user to follow a reply. `None` if they have enough.
    pub fn watch(&self, user: i64) -> Option<Watching<'_>> {
        let mut all = self.1.lock().unwrap();
        let n = all.entry(user).or_default();
        if *n >= FOLLOWING { return None }
        *n += 1;
        Some(Watching(self, user))
    }
    /// The chats of a user that have a reply running.
    pub fn of(&self, user: i64) -> Vec<i64> { self.0.lock().unwrap().values().filter(|h| h.user == user).map(|h| h.chat).collect() }
    /// The reply is over: whoever follows it gets the rest of the events and then the end of the stream.
    pub fn end(&self, hub: &Hub) {
        let mut all = self.0.lock().unwrap();
        if all.get(&hub.chat).is_some_and(|h| std::ptr::eq(&**h, hub)) { all.remove(&hub.chat); }
        hub.followers.lock().unwrap().clear();
    }
}

impl Hub {
    pub fn question(&self) -> i64 { self.question.load(Ordering::Relaxed) }
    pub fn stop(&self) { self.stopped.store(true, Ordering::Relaxed); self.stop.notify_waiters() }
    pub fn stopped(&self) -> bool { self.stopped.load(Ordering::Relaxed) }
    pub fn followed(&self) -> bool { !self.followers.lock().unwrap().is_empty() }
    pub fn shown(&self) -> Option<Shared> { self.shown.lock().unwrap().clone() }

    /// Adds a message for the model. `false` if there are enough already.
    pub fn steer(&self, s: Steer) -> bool {
        let mut inbox = self.inbox.lock().unwrap();
        if inbox.0.len() >= INBOX || inbox.1 || self.stopped() { return false }
        inbox.0.push_back(s);
        true
    }
    pub fn steered(&self) -> Option<Steer> { self.inbox.lock().unwrap().0.pop_front() }
    pub fn has_steer(&self) -> bool { !self.inbox.lock().unwrap().0.is_empty() }
    /// Takes no more messages. Returns those that came too late to be answered.
    pub fn close(&self) -> Vec<Steer> { let mut inbox = self.inbox.lock().unwrap(); inbox.1 = true; inbox.0.drain(..).collect() }

    /// Adds a browser. From now on it gets every event, starting with the newest of those that keep their value.
    pub fn follow(&self, has: Arc<[u64]>, folder: Option<String>) -> Lines {
        let (to, from) = mpsc::channel(BEHIND);
        let sticky = self.sticky.lock().unwrap();
        if !sticky.is_empty() { let _ = to.try_send(Line::new(&Value::Object(sticky.clone()), &self.queue)); }
        self.followers.lock().unwrap().push(Follower { to, has, folder });
        from
    }

    /// Sends an event to the browsers for which `fits` holds. Those that fell too far behind are let go.
    fn send(&self, v: &Value, fits: impl Fn(&Follower) -> bool) -> usize {
        if let Value::Object(m) = v {
            let mut sticky = self.sticky.lock().unwrap();
            for (k, x) in m { if STICKY.contains(&k.as_str()) { sticky.insert(k.clone(), x.clone()); } }
        }
        let l = Line::new(v, &self.queue);
        let mut sent = 0;
        self.followers.lock().unwrap().retain(|f| {
            if !fits(f) { return !f.to.is_closed() }
            let ok = f.to.try_send(l.clone()).is_ok();
            sent += ok as usize;
            ok
        });
        sent
    }

    /// The files that the browsers following the reply have.
    fn has(&self) -> Vec<u64> { self.followers.lock().unwrap().iter().flat_map(|f| f.has.iter().copied()).collect() }
    fn folder(&self) -> Option<String> { self.followers.lock().unwrap().iter().find_map(|f| f.folder.clone()) }

    /// Whether a browser has events that it hasn't taken yet.
    fn behind(&self) -> bool { self.followers.lock().unwrap().iter().any(|f| f.to.capacity() < f.to.max_capacity()) }

    /// Waits until the browsers have taken enough of what is queued for them, so that a reply needs the same memory
    /// however fast its events come. Browsers that take nothing for a while are let go. Stop ends the wait.
    async fn drain(&self) {
        loop {
            let (taken, stop) = (self.queue.taken.notified(), self.stop.notified());
            tokio::pin!(taken, stop);
            taken.as_mut().enable();
            stop.as_mut().enable();
            if self.queue.bytes.load(Ordering::Relaxed) <= QUEUED || self.stopped() || !self.behind() { return }
            tokio::select! {
                _ = taken => {}
                _ = stop => return,
                _ = tokio::time::sleep(PATIENCE) => self.followers.lock().unwrap().retain(|f| f.to.capacity() == f.to.max_capacity()),
            }
        }
    }
}

/// What a running reply works with, in place of the browser's connection.
pub struct Live {
    pub hub: Arc<Hub>,
    /// Events are kept from the browsers while a helper of the model works.
    pub quiet: Option<Quiet>,
    /// Ids of the files in the chat that the browsers have.
    pub has: Arc<[u64]>,
    /// The name of the folder on the user's computer that is open next to the chat.
    pub folder: Option<String>,
    /// The names of the tools that searches loaded during the reply.
    pub loaded: Vec<String>,
    own: Vec<u64>,
}

impl Live {
    pub fn new(hub: Arc<Hub>, has: Arc<[u64]>, folder: Option<String>) -> Self { Live { hub, quiet: None, has, folder, loaded: Vec::new(), own: Vec::new() } }

    /// Looks again which browsers follow the reply, and what they have. Without any, the files are gone for now.
    pub fn refresh(&mut self) {
        let mut has: Vec<u64> = self.hub.has();
        if !has.is_empty() || self.hub.followed() { has.extend(&self.own) }
        has.sort_unstable();
        has.dedup();
        self.has = has.into();
        self.folder = self.hub.folder();
    }

    /// A file that came to the browsers during the reply: a picture that a model made, or one sent along with a message.
    pub fn keep(&mut self, ids: impl IntoIterator<Item = u64>) {
        let ids: Vec<u64> = ids.into_iter().collect();
        self.has = self.has.iter().chain(&ids).copied().collect();
        self.own.extend(ids);
    }

    /// Shows this text being written to the user, and lets browsers that come back save it first.
    pub fn show(&self, p: &Shared) { if self.quiet.is_none() { *self.hub.shown.lock().unwrap() = Some(p.clone()) } }

    /// Sends to the browsers that have all these files. `false` if none has them.
    pub fn ask_for_files(&self, v: &Value, files: &[u64]) -> bool { self.hub.send(v, |f| files.iter().all(|id| f.has.contains(id))) > 0 }
    /// Sends to the browsers that have the folder open. `false` if none has.
    pub fn ask_folder(&self, v: &Value) -> bool { let name = self.folder.clone(); self.hub.send(v, |f| f.folder.is_some() && f.folder == name) > 0 }

    /// The user pressed stop.
    pub fn stopped(&self) -> bool { self.hub.stopped() }
}

impl Sink for Live {
    fn event<T: Serialize + Sync>(&mut self, v: &T) -> impl Future<Output = Result<(), Fail>> + Send {
        let r = if self.quiet.is_some() { Ok(false) } else {
            serde_json::to_value(v).map(|v| self.hub.send(&v, |_| true) > 0).map_err(|e| Fail::Internal(e.to_string()))
        };
        let hub = self.hub.clone();
        async move { if r? { hub.drain().await } Ok(()) }
    }
    /// Every browser pings its own stream.
    fn ping(&mut self) -> impl Future<Output = Result<(), Fail>> + Send { std::future::ready(Ok(())) }
    fn ask_for(&mut self, v: &Value, files: &[u64]) -> impl Future<Output = Result<bool, Fail>> + Send { std::future::ready(Ok(self.ask_for_files(v, files))) }
    fn gone(&self) -> impl Future<Output = ()> + Send {
        let hub = self.hub.clone();
        async move {
            loop {
                let n = hub.stop.notified();
                tokio::pin!(n);
                n.as_mut().enable();
                if hub.stopped() { return }
                n.await;
            }
        }
    }
}

/// Passes the events of a reply to one browser until the reply ends or the browser leaves.
pub async fn pass(c: &mut Conn, mut from: Lines) -> Result<(), Fail> {
    loop {
        tokio::select! {
            e = from.recv() => match e { Some(l) => c.write(l.as_bytes()).await?, None => return Ok(()) },
            _ = c.gone() => return Ok(()),
            _ = tokio::time::sleep(std::time::Duration::from_secs(15)) => c.ping().await?,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn followers_get_events_and_can_come_late() {
        let all = Replies::default();
        let hub = all.start(7, 1, 10).unwrap();
        assert!(all.start(7, 1, 11).is_none());
        let mut first = hub.follow(Arc::from([1u64, 2]), None);
        let mut live = Live::new(hub.clone(), Arc::default(), None);
        live.event(&serde_json::json!({ "model": "m", "server_id": 3 })).await.unwrap();
        live.event(&serde_json::json!({ "text": "Hi" })).await.unwrap();
        assert_eq!(&**first.recv().await.unwrap(), "data: {\"model\":\"m\",\"server_id\":3}\n\n");
        assert_eq!(&**first.recv().await.unwrap(), "data: {\"text\":\"Hi\"}\n\n");
        // A late browser gets what keeps its value, not the words.
        let mut late = hub.follow(Arc::from([2u64]), Some("code".into()));
        assert_eq!(&**late.recv().await.unwrap(), "data: {\"model\":\"m\",\"server_id\":3}\n\n");
        // Files go only to who has them, the folder only to who has it open.
        live.refresh();
        assert_eq!(&*live.has, &[1, 2]);
        assert_eq!(live.folder.as_deref(), Some("code"));
        assert!(live.ask_for_files(&serde_json::json!({ "need": 1 }), &[1]));
        assert_eq!(&**first.recv().await.unwrap(), "data: {\"need\":1}\n\n");
        assert!(late.try_recv().is_err());
        assert!(live.ask_folder(&serde_json::json!({ "do": 1 })));
        assert!(first.try_recv().is_err());
        assert!(!live.ask_for_files(&serde_json::json!({ "need": 2 }), &[3]));
        // Stop wakes whoever waits, and the end closes every stream.
        let gone = live.gone();
        hub.stop();
        gone.await;
        assert!(!hub.steer(Steer { text: "x".into(), files: Vec::new(), has: Vec::new(), _room: None }));
        all.end(&hub);
        assert!(all.get(7).is_none() && first.recv().await.is_none());
    }

    #[tokio::test]
    async fn a_slow_browser_is_let_go() {
        let all = Replies::default();
        let hub = all.start(1, 1, 1).unwrap();
        let _slow = hub.follow(Arc::default(), None);
        let mut live = Live::new(hub.clone(), Arc::default(), None);
        for _ in 0..BEHIND { live.event(&serde_json::json!({ "text": "x" })).await.unwrap() }
        assert!(hub.followed());
        live.event(&serde_json::json!({ "text": "x" })).await.unwrap();
        assert!(!hub.followed());
    }

    #[tokio::test]
    async fn a_reply_waits_for_a_slow_browser() {
        let hub = Replies::default().start(1, 1, 1).unwrap();
        let mut slow = hub.follow(Arc::default(), None);
        let mut live = Live::new(hub.clone(), Arc::default(), None);
        let piece = serde_json::json!({ "piece": "x".repeat(QUEUED / 2) });
        live.event(&piece).await.unwrap();
        // Two pieces are more than may wait.
        let mut next = Box::pin(live.event(&piece));
        assert!(tokio::time::timeout(Duration::from_millis(100), &mut next).await.is_err());
        slow.recv().await.unwrap();
        next.await.unwrap();
        assert!(hub.queue.bytes.load(Ordering::Relaxed) <= QUEUED);
        // Stop doesn't wait for anybody.
        let mut last = Box::pin(live.event(&piece));
        assert!(tokio::time::timeout(Duration::from_millis(100), &mut last).await.is_err());
        hub.stop();
        last.await.unwrap();
        drop(slow);
        assert_eq!(hub.queue.bytes.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_user_follows_only_a_few() {
        let all = Replies::default();
        let mut mine: Vec<_> = (0..FOLLOWING).map(|_| all.watch(1).unwrap()).collect();
        assert!(all.watch(1).is_none() && all.watch(2).is_some());
        mine.pop();
        assert!(all.watch(1).is_some());
        drop(mine);
        assert!(all.1.lock().unwrap().is_empty());
    }

    #[test]
    fn the_inbox_is_small() {
        let hub = Replies::default().start(1, 1, 1).unwrap();
        for i in 0..INBOX { assert!(hub.steer(Steer { text: i.to_string(), files: Vec::new(), has: Vec::new(), _room: None })) }
        assert!(!hub.steer(Steer { text: "more".into(), files: Vec::new(), has: Vec::new(), _room: None }));
        assert_eq!(hub.steered().unwrap().text, "0");
    }
}
