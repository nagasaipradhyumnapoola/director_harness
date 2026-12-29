//! A conversation with an agent over the Agent Client Protocol, as long as
//! the user wants it (row O-A14, ADR-071).
//!
//! The agent runs while there is something to do, and may be ended in
//! between: it goes on with its own record of the conversation. Messages
//! wait in a queue while it works. What it wants to do beyond what the user
//! allowed is asked, and it waits for the answer.

pub mod bridge;
mod past;
mod start;
mod talk;
mod wire;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use octopus_tools::Workspace;
use serde_json::{Map, Value, json};
use tokio::io::AsyncReadExt;
use tokio::sync::{Notify, watch};

pub use past::{Past, past};
pub use start::{Speaks, Way, speaks, talks, way};
pub use talk::{
    About, Answer, Ask, Can, Command, Diff, Entry, Field, Head, Image, Kept, Login, Message,
    Setting, Status, Step, Talk,
};

use crate::limited::Limited;
use crate::mcp::McpServer;
use crate::settings::Mode;
use crate::{AgentPermissions, acp};
use talk::cut;
use wire::{Ear, Fault, INVALID_PARAMS, METHOD_NOT_FOUND, Peer};

const PROTOCOL: u64 = 1;
const AUTH_REQUIRED: i64 = -32000;
/// Some start a service of their own first.
const START: Duration = Duration::from_secs(180);
/// The user is in a browser.
const SIGN_IN: Duration = Duration::from_secs(600);
const SHORT: Duration = Duration::from_secs(30);
const LAST_WORDS: usize = 4096;
/// The most messages that wait.
const QUEUE: usize = 50;

/// What a program is started with, made anew each time.
#[derive(Debug, Clone, Default)]
pub struct Launch {
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, OsString)>,
    pub servers: BTreeMap<String, McpServer>,
    /// It is Octopus's own [`bridge`], which is told more than others and
    /// says which session the agent has.
    pub bridged: bool,
}

pub type Launcher = Box<dyn Fn(&About) -> Result<Launch, String> + Send + Sync>;

/// What the user says to a question.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    /// One of its answers, by id.
    Pick(String),
    /// A form, filled in; or an empty one, for a page that was opened.
    Fill(Map<String, Value>),
    Decline,
}

/// A program that runs, and the session in it.
#[derive(Clone)]
struct Link {
    peer: Peer,
    pid: Option<u32>,
    session: String,
    bridged: bool,
}

#[derive(Default)]
struct Now {
    link: Option<Link>,
    /// Start its program also when there is nothing to say.
    begin: bool,
    /// The way to sign in the user chose.
    login: Option<String>,
    /// Go on after the turn was stopped, as it was for the next message.
    steer: bool,
    closed: bool,
    /// The agent tells an earlier conversation again; `true` when it is
    /// here already.
    replays: Option<bool>,
    /// Questions without an answer: the id of its call, by ours.
    calls: BTreeMap<u64, (Value, bool)>,
    /// What views say of themselves, told with the next message.
    seen: BTreeMap<String, String>,
}

struct State {
    talk: Talk,
    now: Now,
}

pub struct Chat {
    me: Weak<Chat>,
    state: Mutex<State>,
    changed: watch::Sender<u64>,
    todo: Notify,
    halt: Notify,
    launch: Launcher,
    /// Held while a chat works in this folder, so that no two do.
    turn: Arc<tokio::sync::Mutex<()>>,
}

enum Trouble {
    SignIn(String, Vec<Login>),
    Other(String),
}

#[must_use]
pub fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Chat {
    /// A chat with what was said in it so far. `begin` starts its program
    /// at once, to know what can be set.
    pub fn open(
        talk: Talk,
        launch: Launcher,
        turn: Arc<tokio::sync::Mutex<()>>,
        begin: bool,
    ) -> Arc<Self> {
        let mut talk = talk;
        talk.woken_up();
        let rev = talk.rev;
        let chat = Arc::new_cyclic(|me| Self {
            me: me.clone(),
            state: Mutex::new(State {
                talk,
                now: Now {
                    begin,
                    ..Now::default()
                },
            }),
            changed: watch::channel(rev).0,
            todo: Notify::new(),
            halt: Notify::new(),
            launch,
            turn,
        });
        tokio::spawn(Self::work(Arc::clone(&chat)));
        chat
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes something, and has everybody who looks told.
    fn with<T>(&self, f: impl FnOnce(&mut Talk, &mut Now) -> T) -> T {
        let mut s = self.state();
        let State { talk, now } = &mut *s;
        let r = f(talk, now);
        talk.rev += 1;
        talk.head.at = seconds();
        let rev = talk.rev;
        drop(s);
        self.changed.send_replace(rev);
        r
    }

    #[must_use]
    pub fn head(&self) -> Head {
        self.state().talk.head.clone()
    }

    /// How many messages wait.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.state().talk.queue.len()
    }

    /// Everything, to be written down.
    #[must_use]
    pub fn talk(&self) -> Talk {
        self.state().talk.clone()
    }

    /// Its revisions, as they come.
    #[must_use]
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    #[must_use]
    pub fn last_words(&self) -> Option<String> {
        self.state().talk.last_words()
    }

    /// What is new after `since`.
    #[must_use]
    pub fn view(&self, since: u64) -> Value {
        self.state().talk.view(since)
    }

    /// Shows what an MCP server has to show, kept under `id`.
    pub fn show(&self, id: String, server: String, title: String) {
        self.with(|t, _| t.show(id, server, title));
    }

    #[must_use]
    pub fn shows(&self, id: &str) -> bool {
        let is = |e: &talk::Kept| matches!(&e.entry, Entry::View { id: x, .. } if x == id);
        self.state().talk.entries.iter().any(is)
    }

    /// What the user sees or did in a view now. The agent is told with the
    /// next message, and only the newest of each view.
    pub fn context(&self, view: &str, server: &str, tool: &str, text: String) {
        let mut s = self.state();
        if text.trim().is_empty() {
            s.now.seen.remove(view);
        } else {
            let of = format!("The view of the tool {tool} (MCP server {server}) tells");
            s.now.seen.insert(view.to_owned(), format!("{of}:\n{text}"));
        }
    }

    /// Says something to the agent, after what already waits; or now, before
    /// that and instead of what it is doing.
    pub fn say(&self, m: Message, now: bool) -> Result<(), String> {
        if m.text.trim().is_empty() && m.images.is_empty() && m.files.is_empty() {
            return Err("there is nothing to say".into());
        }
        self.with(|t, n| {
            if t.queue.len() >= QUEUE {
                return Err(format!("{QUEUE} messages wait already"));
            }
            let mut m = m;
            m.id = t.id();
            m.again = false;
            if now {
                t.queue.insert(0, m);
                n.steer = t.head.status == Status::Working;
            } else {
                t.queue.push(m);
            }
            // Whoever writes wants it to go on, unless others wait first.
            if now || t.queue.len() == 1 {
                t.head.paused = false;
            }
            Ok(())
        })?;
        self.cancel_to_steer();
        self.todo.notify_one();
        Ok(())
    }

    fn cancel_to_steer(&self) {
        if self.state().now.steer {
            self.cancel();
        }
    }

    /// Sends one that waits next, and stops what it is doing for that.
    pub fn send_now(&self, id: u64) -> Result<(), String> {
        self.with(|t, n| {
            let i = place_of(t, id)?;
            let m = t.queue.remove(i);
            t.queue.insert(0, m);
            t.head.paused = false;
            n.steer = t.head.status == Status::Working;
            Ok::<_, String>(())
        })?;
        self.cancel_to_steer();
        self.todo.notify_one();
        Ok(())
    }

    /// Sends all that wait next as one message, and stops what it is doing for
    /// that.
    pub fn send_all(&self) -> Result<(), String> {
        let first = self.with(|t, _| {
            let mut all = std::mem::take(&mut t.queue).into_iter();
            let mut one = all.next().ok_or("nothing waits")?;
            for m in all {
                one.text = [one.text, m.text]
                    .into_iter()
                    .filter(|x| !x.trim().is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                one.files.extend(m.files);
                one.images.extend(m.images);
            }
            let id = one.id;
            t.queue.push(one);
            Ok::<_, String>(id)
        })?;
        self.send_now(first)
    }

    /// Changes one that waits; takes it out without a text.
    pub fn edit(&self, id: u64, text: Option<String>) -> Result<(), String> {
        self.with(|t, _| {
            let i = place_of(t, id)?;
            match text.filter(|x| !x.trim().is_empty()) {
                Some(x) => t.queue[i].text = x,
                None => drop(t.queue.remove(i)),
            }
            Ok(())
        })
    }

    /// Puts one that waits at another place.
    pub fn move_to(&self, id: u64, to: usize) -> Result<(), String> {
        self.with(|t, _| {
            let i = place_of(t, id)?;
            let m = t.queue.remove(i);
            let to = to.min(t.queue.len());
            t.queue.insert(to, m);
            Ok(())
        })
    }

    /// Goes on after it paused, or starts its program again.
    pub fn go_on(&self) {
        self.with(|t, n| {
            t.head.paused = false;
            n.begin = true;
        });
        self.todo.notify_one();
    }

    /// Goes on as another of the user's accounts, `name` to them. The
    /// agent has no record of the conversation there, so it is told.
    pub async fn go_as(
        &self,
        account: Option<(String, PathBuf)>,
        name: &str,
    ) -> Result<(), String> {
        let ready = self.with(|t, _| {
            let ok = !t.head.status.is_busy();
            if ok {
                t.head.status = Status::Asleep;
            }
            ok
        });
        if !ready {
            return Err("it is at work: stop it first".into());
        }
        self.end().await;
        self.with(|t, _| {
            t.head.about.account = account;
            t.head.session = None;
            t.from = None;
            t.retell = !t.entries.is_empty();
            t.head.limited = None;
            t.head.logins.clear();
            t.head.problem = None;
            t.notice(format!("It goes on as {name}"), false);
        });
        self.go_on();
        Ok(())
    }

    /// Goes back to before the user said `entry`, to say something else
    /// there. What it was until then is given back, to be kept.
    pub async fn back_to(&self, entry: u64) -> Result<Talk, String> {
        let was = self.with(|t, _| {
            if t.head.status.is_busy() {
                return Err("it is at work: stop it first");
            }
            let said = |e: &Kept| e.n == entry && matches!(e.entry, Entry::User { .. });
            if !t.entries.iter().any(said) {
                return Err("that message is not kept any more");
            }
            let was = t.clone();
            t.head.status = Status::Asleep;
            Ok(was)
        })?;
        self.end().await;
        self.with(|t, _| t.before(entry));
        Ok(was)
    }

    /// Whether it goes on by itself once its account begins anew.
    pub fn at_new_limit(&self, goes_on: bool) -> Result<(), String> {
        self.with(|t, _| {
            let l = t.head.limited.as_mut().ok_or("it is at no limit")?;
            if goes_on && l.until.is_none() {
                return Err("nobody said when its limit begins anew".into());
            }
            l.goes_on = goes_on;
            Ok(())
        })
    }

    /// Notes when its limit ends, once that is known.
    pub fn limit_ends(&self, until: Option<u64>) {
        self.with(|t, _| {
            if let Some(l) = &mut t.head.limited {
                l.until = l.until.or(until);
            }
        });
    }

    /// Signs in the way the user chose.
    pub fn sign_in(&self, method: &str) -> Result<(), String> {
        self.with(|t, n| {
            let m = t.head.logins.iter().find(|l| l.id == method);
            let m = m.ok_or("it offers no such sign-in")?;
            if m.terminal {
                return Err("this sign-in is done in the agent's own terminal".into());
            }
            n.login = Some(m.id.clone());
            Ok::<_, String>(())
        })?;
        self.go_on();
        Ok(())
    }

    /// Stops what it is doing; a second time, its program too.
    pub async fn stop(&self) {
        let (status, again) = self.with(|t, n| {
            t.head.paused = !t.queue.is_empty();
            n.steer = false;
            let again = std::mem::replace(&mut t.head.stopping, t.head.status.is_busy());
            (t.head.status, again)
        });
        match status {
            Status::Working if !again => self.cancel(),
            Status::Working | Status::Starting => self.end().await,
            Status::Waiting => self.halt.notify_one(),
            _ => {}
        }
    }

    /// Tells the agent to stop. What it asks has no answer any more.
    fn cancel(&self) {
        let link = self.with(|t, n| {
            for a in std::mem::take(&mut t.head.asks) {
                t.push(Entry::Asked {
                    title: a.title,
                    answer: "Stopped before an answer".into(),
                });
            }
            if let Some(l) = &n.link {
                for (call, form) in std::mem::take(&mut n.calls).into_values() {
                    l.peer.answer(&call, no_answer(form));
                }
            }
            n.link.clone()
        });
        if let Some(l) = link {
            l.peer
                .tell("session/cancel", json!({"sessionId": l.session}));
        }
    }

    /// Answers what it asked.
    pub fn reply(&self, ask: u64, r: Reply) -> Result<(), String> {
        self.with(|t, n| {
            let i = t.head.asks.iter().position(|a| a.id == ask);
            let i = i.ok_or("it no longer asks that")?;
            let a = &t.head.asks[i];
            let form = a.answers.is_empty();
            let (result, said) = match r {
                Reply::Pick(id) => {
                    let o = a.answers.iter().find(|o| o.id == id);
                    let o = o.ok_or("that is none of its answers")?;
                    let r = json!({"outcome": {"outcome": "selected", "optionId": o.id}});
                    (r, o.name.clone())
                }
                Reply::Fill(v) if form => {
                    let missing = a.fields.iter().find(|f| {
                        f.required && v.get(&f.name).is_none_or(|x| x.is_null() || x == "")
                    });
                    if let Some(f) = missing {
                        return Err(format!("{} is missing", f.title));
                    }
                    let said = filled(a, &v);
                    let r = if a.url.is_some() {
                        json!({"action": "accept"})
                    } else {
                        json!({"action": "accept", "content": v})
                    };
                    (r, said)
                }
                Reply::Decline if form => (json!({"action": "decline"}), "Declined".to_owned()),
                Reply::Fill(_) | Reply::Decline => {
                    return Err("one of its answers is needed".into());
                }
            };
            let a = t.head.asks.remove(i);
            if let (Some((call, _)), Some(l)) = (n.calls.remove(&ask), &n.link) {
                l.peer.answer(&call, result);
            }
            t.push(Entry::Asked {
                title: a.title,
                answer: said,
            });
            Ok(())
        })
    }

    /// Changes one of the agent's settings, for now and for its next start.
    pub async fn set(&self, id: &str, value: Value) -> Result<(), String> {
        let link = self.with(|t, n| {
            let s = t.head.settings.iter().find(|s| s.id == id);
            let s = s.ok_or("it has no such setting")?;
            let fits = match s.values.as_slice() {
                [] => value.is_boolean(),
                v => v.iter().any(|x| value == *x.value),
            };
            if !fits {
                return Err("that is none of its values".to_owned());
            }
            t.chosen.insert(id.to_owned(), value.clone());
            Ok(n.link.clone())
        })?;
        match link {
            Some(l) => self.set_in(&l.peer, &l.session, id, &value).await,
            // It is set when its program starts.
            None => {
                self.with(|t, _| {
                    for s in t.head.settings.iter_mut().filter(|s| s.id == id) {
                        s.now = value.clone();
                    }
                });
                Ok(())
            }
        }
    }

    async fn set_in(
        &self,
        peer: &Peer,
        session: &str,
        id: &str,
        value: &Value,
    ) -> Result<(), String> {
        let by_mode = {
            let s = self.state();
            let mut all = s.talk.head.settings.iter();
            all.any(|x| x.id == id && x.by_mode)
        };
        let r = if by_mode {
            let p = json!({"sessionId": session, "modeId": value});
            within(SHORT, peer.call("session/set_mode", p)).await
        } else {
            let mut p = json!({"sessionId": session, "configId": id, "value": value});
            if value.is_boolean() {
                p["type"] = json!("boolean");
            }
            within(SHORT, peer.call("session/set_config_option", p)).await
        };
        let r = r.map_err(|f| f.message)?;
        self.with(|t, _| {
            if by_mode {
                for s in t.head.settings.iter_mut().filter(|s| s.id == id) {
                    s.now = value.clone();
                }
            } else {
                t.settings_from(&r);
            }
        });
        Ok(())
    }

    pub fn set_permissions(&self, m: Mode) {
        self.with(|t, _| t.head.about.permissions = m);
    }

    pub fn rename(&self, title: &str) {
        let title = title.trim();
        self.with(|t, _| {
            t.head.title = (!title.is_empty()).then(|| cut(title, 200).into_owned());
        });
    }

    /// The conversation so far, for a chat of its own.
    pub fn branch(&self, about: About) -> Result<Talk, String> {
        let s = self.state();
        if !s.talk.head.can.fork {
            return Err(format!(
                "{} offers no way to branch off a conversation",
                s.talk.head.about.name
            ));
        }
        if s.talk.head.session.is_none() {
            return Err("nothing was said yet".into());
        }
        Ok(s.talk.branch(about))
    }

    /// Ends its program while it has nothing to do. The next message starts
    /// it again.
    pub async fn sleep(&self) -> Result<(), String> {
        let ready = self.with(|t, _| {
            let ok = t.head.status == Status::Idle && t.head.can.resume;
            if ok {
                t.head.status = Status::Asleep;
            }
            ok
        });
        if !ready {
            return Err("only a chat that waits, and can go on later, sleeps".into());
        }
        self.end().await;
        Ok(())
    }

    /// Ends its program, whatever comes of its conversation.
    pub async fn pause(&self) {
        self.end().await;
        self.with(|t, _| {
            if t.head.status == Status::Idle {
                t.head.status = Status::Asleep;
            }
        });
    }

    /// Ends the chat for good.
    pub async fn close(&self) {
        self.with(|_, n| n.closed = true);
        self.halt.notify_one();
        self.todo.notify_one();
        self.end().await;
    }

    /// Ends its program, if one runs.
    async fn end(&self) {
        let link = self.with(|_, n| n.link.take());
        if let Some(l) = link {
            if let Some(pid) = l.pid {
                octopus_tools::kill_tree(pid).await;
            }
            l.peer.close();
        }
    }

    /// Its program ended by itself.
    fn gone(&self, pid: Option<u32>) {
        let mut s = self.state();
        let its = s.now.link.as_ref().is_some_and(|l| l.pid == pid);
        if !its {
            return;
        }
        let link = s.now.link.take();
        drop(s);
        if let Some(l) = link {
            l.peer.close();
        }
        self.with(|t, _| {
            if t.head.status == Status::Idle {
                t.head.status = Status::Asleep;
            }
        });
    }

    async fn work(chat: Arc<Self>) {
        loop {
            let (closed, next, begin) = {
                let s = chat.state();
                let next = !s.talk.head.paused && !s.talk.queue.is_empty();
                (s.now.closed, next, s.now.begin && s.now.link.is_none())
            };
            if closed {
                return;
            }
            if next {
                let turn = Arc::clone(&chat.turn);
                let held = match Arc::clone(&turn).try_lock_owned() {
                    Ok(h) => Some(h),
                    Err(_) => {
                        chat.with(|t, _| t.head.status = Status::Waiting);
                        tokio::select! {
                            h = turn.lock_owned() => Some(h),
                            () = chat.halt.notified() => None,
                        }
                    }
                };
                if held.is_none() {
                    chat.rest_status();
                    continue;
                }
                if chat.ready().await {
                    chat.one_turn().await;
                }
                drop(held);
            } else if begin {
                chat.ready().await;
            } else {
                chat.todo.notified().await;
            }
        }
    }

    /// How it stands when it does nothing.
    fn rest_status(&self) {
        self.with(|t, n| {
            t.head.stopping = false;
            t.head.status = if n.link.is_some() {
                Status::Idle
            } else {
                Status::Asleep
            };
        });
    }

    /// Whether its program runs and has the conversation, started if needed.
    async fn ready(&self) -> bool {
        self.with(|_, n| n.begin = false);
        let ended = {
            let s = self.state();
            s.now.link.as_ref().map(|l| l.peer.is_closed())
        };
        match ended {
            Some(false) => return true,
            Some(true) => self.end().await,
            None => {}
        }
        self.with(|t, _| {
            t.head.status = Status::Starting;
            t.head.problem = None;
            t.head.done_at = None;
        });
        let r = self.start().await;
        self.with(|t, n| {
            n.replays = None;
            t.settle();
            t.head.stopping = false;
            match r {
                Ok(link) => {
                    t.head.status = Status::Idle;
                    t.head.logins.clear();
                    n.link = Some(link);
                    true
                }
                Err(e) => {
                    t.head.paused = !t.queue.is_empty();
                    let (status, why) = match e {
                        Trouble::SignIn(why, l) => {
                            t.head.logins = l;
                            (Status::NeedsSignIn, why)
                        }
                        Trouble::Other(why) => (Status::Failed, why),
                    };
                    t.head.status = status;
                    t.head.problem = Some(why);
                    t.head.done_at = Some(seconds());
                    false
                }
            }
        })
    }

    async fn start(&self) -> Result<Link, Trouble> {
        let about = self.state().talk.head.about.clone();
        let l = (self.launch)(&about).map_err(Trouble::Other)?;
        let folder = about.folder;
        if !folder.is_dir() {
            let f = folder.display();
            return Err(Trouble::Other(format!("{f} is gone")));
        }
        let mut c = crate::shim::command(&l.exe, &l.args);
        c.envs(l.env.iter().map(|(k, v)| (k, v)))
            .current_dir(&folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        c.process_group(0);
        let mut child = c.spawn().map_err(|e| Trouble::Other(e.to_string()))?;
        let pid = child.id();
        let (Some(i), Some(o), Some(mut e)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(Trouble::Other("it was not started".into()));
        };
        let words = Arc::new(Mutex::new(Vec::<u8>::new()));
        let its = Arc::clone(&words);
        tokio::spawn(async move {
            let mut b = [0u8; 2048];
            while let Ok(n @ 1..) = e.read(&mut b).await {
                let mut w = its.lock().unwrap_or_else(PoisonError::into_inner);
                w.extend_from_slice(&b[..n]);
                let over = w.len().saturating_sub(LAST_WORDS);
                w.drain(..over);
            }
        });
        let peer = Peer::new(o, i, Hearing(self.me.clone()));
        let (me, ended) = (self.me.clone(), peer.clone());
        tokio::spawn(async move {
            let _ = child.wait().await;
            // Its last answer may still be in the pipe.
            tokio::time::sleep(Duration::from_millis(300)).await;
            match me.upgrade() {
                Some(c) => {
                    ended.close();
                    c.gone(pid);
                }
                None => ended.close(),
            }
        });
        // `stop` finds it here while it starts.
        self.with(|_, n| {
            n.link = Some(Link {
                peer: peer.clone(),
                pid,
                session: String::new(),
                bridged: l.bridged,
            });
        });
        let r = self.greet(&peer, &l, &folder).await;
        self.with(|_, n| n.link = None);
        match r {
            Ok(session) => Ok(Link {
                peer,
                pid,
                session,
                bridged: l.bridged,
            }),
            Err(t) => {
                if let Some(pid) = pid {
                    octopus_tools::kill_tree(pid).await;
                }
                peer.close();
                Err(match t {
                    Trouble::Other(why) => {
                        let w = words.lock().unwrap_or_else(PoisonError::into_inner);
                        let w = String::from_utf8_lossy(&w);
                        let last = w.lines().rev().find(|l| !l.trim().is_empty());
                        Trouble::Other(match last {
                            Some(l) => format!("{why}: {}", cut(l.trim(), 400)),
                            None => why,
                        })
                    }
                    sign_in => sign_in,
                })
            }
        }
    }

    /// The first words with a program, up to its session.
    async fn greet(&self, peer: &Peer, l: &Launch, folder: &Path) -> Result<String, Trouble> {
        let other = |f: Fault| Trouble::Other(f.message);
        let hi = within(START, peer.call("initialize", hello()))
            .await
            .map_err(other)?;
        match hi["protocolVersion"].as_u64() {
            Some(PROTOCOL) => {}
            Some(v) => {
                let m = format!("it speaks version {v} of ACP, and Octopus version {PROTOCOL}");
                return Err(Trouble::Other(m));
            }
            None => return Err(Trouble::Other("it does not speak ACP".into())),
        }
        let its = &hi["agentCapabilities"];
        let has = |n: &str| !its["sessionCapabilities"][n].is_null();
        let logins = talk::logins(&hi);
        let (login, earlier, from, known) = self.with(|t, n| {
            t.head.can = Can {
                images: its["promptCapabilities"]["image"] == true,
                resume: its["loadSession"] == true || has("resume"),
                fork: has("fork"),
            };
            let known = !t.entries.is_empty();
            (
                n.login.take(),
                t.head.session.clone(),
                t.from.clone(),
                known,
            )
        });
        if let Some(m) = login {
            within(SIGN_IN, peer.call("authenticate", json!({"methodId": m})))
                .await
                .map_err(|f| Trouble::SignIn(f.message, logins.clone()))?;
        }
        let http = its["mcpCapabilities"]["http"] == true;
        let (servers, out): (BTreeMap<_, _>, BTreeMap<_, _>) = l
            .servers
            .clone()
            .into_iter()
            .partition(|(_, s)| http || s.url.is_none());
        if !out.is_empty() {
            let names: Vec<String> = out.into_keys().collect();
            let m = format!(
                "It takes no MCP servers by their address, so it goes without {}",
                names.join(", ")
            );
            self.with(|t, _| t.notice(m, false));
        }
        let at = json!({"cwd": folder, "mcpServers": crate::mcp::acp_servers(&servers)});
        let with = |id: &str| {
            let mut p = at.clone();
            p["sessionId"] = json!(id);
            p
        };
        let failed = |f: Fault| {
            if f.code == AUTH_REQUIRED {
                Trouble::SignIn(f.message, logins.clone())
            } else {
                Trouble::Other(f.message)
            }
        };
        let mut lost = None;
        let mut open: Option<(String, Value)> = None;
        if let Some(from) = &from {
            match within(START, peer.call("session/fork", with(from))).await {
                Ok(v) => match v["sessionId"].as_str() {
                    Some(id) => open = Some((id.to_owned(), v.clone())),
                    None => lost = Some("it named no session".to_owned()),
                },
                Err(f) if f.code == AUTH_REQUIRED || f.is_gone() => return Err(failed(f)),
                Err(f) => lost = Some(f.message),
            }
        } else if let Some(id) = &earlier {
            let resumes = has("resume");
            let loads = its["loadSession"] == true;
            // One that tells it again is asked to when it is not here yet.
            let method = if loads && (!known || !resumes) {
                self.with(|_, n| n.replays = Some(known));
                Some("session/load")
            } else {
                resumes.then_some("session/resume")
            };
            match method {
                Some(m) => match within(START, peer.call(m, with(id))).await {
                    Ok(v) => open = Some((id.clone(), v)),
                    Err(f) if f.code == AUTH_REQUIRED || f.is_gone() => return Err(failed(f)),
                    Err(f) => lost = Some(f.message),
                },
                None => lost = Some("it cannot go on with a conversation".into()),
            }
            self.with(|_, n| n.replays = None);
        }
        let (session, v) = match open {
            Some(o) => o,
            None => {
                let v = within(START, peer.call("session/new", at.clone()))
                    .await
                    .map_err(failed)?;
                let id = v["sessionId"].as_str().map(str::to_owned);
                let id = id.ok_or_else(|| Trouble::Other("it named no session".into()))?;
                (id, v)
            }
        };
        let chosen = self.with(|t, _| {
            if let Some(why) = lost {
                t.notice(
                    format!(
                        "It does not remember what was said before this ({why}). It is told with \
                         the next message, as far as that fits."
                    ),
                    true,
                );
                t.retell = true;
            } else if (earlier.is_some() || from.is_some()) && t.entries.is_empty() {
                let text = "It goes on from before, and remembers what was said. It does not say it again here.";
                t.notice(text, false);
            }
            if l.bridged {
                // The agent has none before the first message.
                t.head.session.clone_from(&earlier);
            } else {
                t.head.session = Some(session.clone());
                t.from = None;
            }
            t.settings_from(&v);
            t.chosen.clone()
        });
        for (id, value) in chosen {
            let differs = {
                let s = self.state();
                let mut all = s.talk.head.settings.iter();
                all.any(|x| {
                    x.id == id
                        && x.now != value
                        && (x.values.is_empty() || x.values.iter().any(|v| value == *v.value))
                })
            };
            if differs && let Err(why) = self.set_in(peer, &session, &id, &value).await {
                self.with(|t, _| t.notice(format!("Its setting {id} was not taken: {why}"), true));
            }
        }
        Ok(session)
    }

    /// Sends the next message, and waits until the agent is done with it.
    async fn one_turn(&self) {
        let next = self.with(|t, n| {
            let l = n.link.clone()?;
            if t.queue.is_empty() || t.head.paused {
                return None;
            }
            let m = t.queue.remove(0);
            let said = (l.bridged || t.retell).then(|| t.told(bridge::SAID));
            let also = l.bridged.then(|| {
                json!({"octopus": {"permissions": t.head.about.permissions,
                                    "said": said, "retell": t.retell}})
            });
            let before = said.filter(|_| t.retell && !l.bridged);
            if !m.again {
                t.push(Entry::User {
                    text: m.text.clone(),
                    files: m.files.clone(),
                    images: m.images.len(),
                });
            }
            if t.head.title.is_none() {
                let first = m.text.lines().find(|l| !l.trim().is_empty());
                t.head.title = first.map(|l| cut(l.trim(), 80).into_owned());
            }
            t.head.status = Status::Working;
            t.head.done_at = None;
            t.head.stopping = false;
            t.head.problem = None;
            t.head.limited = None;
            t.head.plan.clear();
            n.steer = false;
            let seen = std::mem::take(&mut n.seen)
                .into_values()
                .collect::<Vec<_>>();
            Some((l, m, also, before, seen))
        });
        let Some((l, m, also, before, seen)) = next else {
            return self.rest_status();
        };
        let folder = self.state().talk.head.about.folder.clone();
        let mut text = before.map_or_else(|| m.text.clone(), |b| bridge::after(&b, &m.text));
        for v in seen {
            text = format!("{text}\n\n{v}");
        }
        let mut prompt = vec![json!({"type": "text", "text": text})];
        prompt.extend(m.files.iter().map(
            |f| json!({"type": "resource_link", "name": f, "uri": file_uri(&folder.join(f))}),
        ));
        prompt.extend(
            m.images
                .iter()
                .map(|i| json!({"type": "image", "mimeType": i.mime, "data": i.data})),
        );
        let mut p = json!({"sessionId": l.session, "prompt": prompt});
        if let Some(also) = also {
            p["_meta"] = also;
        }
        let r = l.peer.call("session/prompt", p).await;
        if matches!(&r, Err(f) if f.is_gone()) {
            self.end().await;
        }
        self.with(|t, n| {
            t.settle();
            t.head.asks.clear();
            n.calls.clear();
            let stopped = std::mem::take(&mut t.head.stopping);
            let steer = std::mem::take(&mut n.steer);
            let mut pause = false;
            let fault = r.as_ref().err().map(|f| f.message.as_str());
            let limit = t.limit(fault).filter(|_| !stopped);
            t.retell &= r.is_err() || limit.is_some();
            match &r {
                Ok(v) => match v["stopReason"].as_str().unwrap_or("end_turn") {
                    "end_turn" => {}
                    "cancelled" => {
                        t.notice("Stopped", false);
                        pause = !steer;
                    }
                    "refusal" => {
                        t.notice("It refused to go on", true);
                        pause = true;
                    }
                    "max_tokens" => t.notice("It reached the most it can say at once", false),
                    "max_turn_requests" => {
                        t.notice("It reached the most steps it takes at once", false);
                    }
                    other => t.notice(format!("It ended with {other}"), false),
                },
                Err(f) if stopped && f.is_gone() => {
                    t.notice("Stopped, and its program ended", false);
                    pause = true;
                }
                Err(f) => {
                    let why = crate::limited::plain(&f.message);
                    t.notice(format!("It failed: {why}"), true);
                    pause = true;
                }
            }
            if let Some(until) = limit {
                // It goes on from here, as this account or as another one.
                let mut again = if t.began() {
                    Message {
                        text: "Go on where you stopped.".into(),
                        ..Message::default()
                    }
                } else {
                    Message { again: true, ..m }
                };
                let n = t.id();
                again.id = n;
                t.queue.insert(0, again);
                t.head.limited = Some(Limited {
                    n,
                    at: seconds(),
                    until,
                    goes_on: false,
                });
                pause = true;
            }
            t.head.paused = pause && !t.queue.is_empty();
            // The user knows that it stopped.
            t.head.done_at = (!stopped && !steer).then(seconds);
            let lost_sign_in = matches!(&r, Err(f) if f.code == AUTH_REQUIRED);
            t.head.status = match (&n.link, lost_sign_in) {
                (_, true) => Status::NeedsSignIn,
                (Some(_), _) => Status::Idle,
                (None, _) => Status::Asleep,
            };
        });
        if self.state().talk.head.status == Status::NeedsSignIn {
            // Its next start says how.
            self.end().await;
        }
    }
}

fn place_of(t: &Talk, id: u64) -> Result<usize, String> {
    let i = t.queue.iter().position(|m| m.id == id);
    i.ok_or_else(|| "it was sent already".to_owned())
}

fn no_answer(form: bool) -> Value {
    if form {
        json!({"action": "cancel"})
    } else {
        json!({"outcome": {"outcome": "cancelled"}})
    }
}

/// What the user filled in, for the record.
fn filled(a: &Ask, v: &Map<String, Value>) -> String {
    if a.url.is_some() {
        return "Opened the page".into();
    }
    let word = |f: &Field, x: &Value| match x {
        Value::String(s) => {
            let c = f.choices.iter().find(|c| c.value == *s);
            c.map_or_else(|| s.clone(), |c| c.name.clone())
        }
        Value::Bool(b) => if *b { "yes" } else { "no" }.into(),
        x => x.to_string(),
    };
    let all: Vec<String> = a
        .fields
        .iter()
        .filter_map(|f| {
            let x = v.get(&f.name).filter(|x| !x.is_null())?;
            let said = match x.as_array() {
                Some(l) => l.iter().map(|x| word(f, x)).collect::<Vec<_>>().join(", "),
                None => word(f, x),
            };
            Some(format!("{}: {said}", f.title))
        })
        .collect();
    cut(&all.join("; "), 2000).into_owned()
}

/// Who Octopus says it is, and what it can do for an agent.
fn hello() -> Value {
    json!({
        "protocolVersion": PROTOCOL,
        // It works on the files itself, as it does in a terminal.
        "clientCapabilities": {
            "fs": {"readTextFile": false, "writeTextFile": false},
            "terminal": false,
            "auth": {"terminal": true},
            "elicitation": {"form": {}, "url": {}},
            "session": {"configOptions": {"boolean": {}}, "notices": {}},
        },
        "clientInfo": {"name": "octopus", "title": "Octopus",
                       "version": env!("CARGO_PKG_VERSION")},
    })
}

async fn within(
    most: Duration,
    f: impl Future<Output = Result<Value, Fault>>,
) -> Result<Value, Fault> {
    tokio::time::timeout(most, f).await.unwrap_or_else(|_| {
        Err(Fault {
            code: -1,
            message: format!("it did not answer in {} seconds", most.as_secs()),
        })
    })
}

/// A path as a `file:` address.
fn file_uri(p: &Path) -> String {
    use std::fmt::Write as _;
    let s = p.to_string_lossy().replace('\\', "/");
    let mut out = String::from(if s.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"/:._-~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// The ears of a chat, which do not keep it alive.
struct Hearing(Weak<Chat>);

impl Ear for Hearing {
    fn told(&self, method: &str, p: &Value) {
        let Some(c) = self.0.upgrade() else { return };
        if method == "session/update" {
            c.with(|t, n| {
                // Another session is one that a subagent has.
                let ours = n.link.as_ref().map_or("", |l| l.session.as_str());
                if ours.is_empty() || p["sessionId"] == ours {
                    let its = &p["update"]["_meta"]["octopus"]["session"];
                    if n.link.as_ref().is_some_and(|l| l.bridged)
                        && let Some(id) = its.as_str().filter(|i| crate::valid_session(i))
                    {
                        t.head.session = Some(id.to_owned());
                        t.from = None;
                    }
                    let known = n.replays.unwrap_or(false);
                    t.update(&p["update"], n.replays.is_some(), known);
                }
            });
        }
    }

    fn asked(&self, peer: &Peer, id: Value, method: &str, p: &Value) {
        let Some(c) = self.0.upgrade() else {
            return peer.refuse(&id, METHOD_NOT_FOUND, "the chat was closed");
        };
        match method {
            "session/request_permission" => c.with(|t, n| {
                let its = p["toolCall"]["toolCallId"].as_str().unwrap_or_default();
                let ask = talk::permission(0, p, t.call(its));
                if t.head.stopping {
                    return peer.answer(&id, no_answer(false));
                }
                if let Some(yes) = allowed(&t.head.about, &ask, t.call(its)) {
                    let r = json!({"outcome": {"outcome": "selected", "optionId": yes}});
                    return peer.answer(&id, r);
                }
                if ask.answers.is_empty() {
                    return peer.answer(&id, no_answer(false));
                }
                let n_ask = t.id();
                n.calls.insert(n_ask, (id.clone(), false));
                t.head.asks.push(Ask { id: n_ask, ..ask });
            }),
            "elicitation/create" => c.with(|t, n| {
                let n_ask = t.id();
                match talk::question(n_ask, p) {
                    Some(a) => {
                        n.calls.insert(n_ask, (id.clone(), true));
                        t.head.asks.push(a);
                    }
                    None => peer.refuse(&id, INVALID_PARAMS, "Octopus cannot show this question"),
                }
            }),
            other => {
                let m = format!("Octopus does not serve `{other}`");
                peer.refuse(&id, METHOD_NOT_FOUND, &m);
            }
        }
    }
}

/// The answer that lets it, when the user allowed such things beforehand.
/// Leaving its plan mode is always the user's to say.
fn allowed(a: &About, ask: &Ask, known: Option<&Entry>) -> Option<String> {
    let does = ask.does.as_deref();
    // Every path either of them names, and that a change is shown for.
    let mut paths = ask.paths.clone();
    paths.extend(ask.diffs.iter().map(|d| d.path.clone()));
    let mut same = true;
    if let Some(Entry::Tool {
        does: d,
        paths: ps,
        diffs,
        ..
    }) = known
    {
        same = Some(d.as_str()) == does;
        paths.extend(ps.iter().cloned());
        paths.extend(diffs.iter().map(|d| d.path.clone()));
    }
    if does == Some("switch_mode") {
        return None;
    }
    let yes = match a.permissions {
        Mode::Ask => false,
        Mode::Full => true,
        // What it says now and said before is not the same: ask.
        Mode::Edits if !same => false,
        Mode::Edits => {
            let ws = Workspace::new(&a.folder).ok()?;
            acp::may(
                AgentPermissions::Edits,
                &ws,
                does.unwrap_or("other"),
                &paths,
            )
        }
    };
    if !yes {
        return None;
    }
    let mut once = ask.answers.iter().filter(|o| o.kind == "allow_once");
    once.next().map(|o| o.id.clone())
}

#[cfg(test)]
mod tests;
