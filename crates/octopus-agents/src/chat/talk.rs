//! What was said in a chat, and how it stands. Nothing here talks to the
//! agent: it takes what the agent said and keeps it in order.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::limited::{self, Limited};
use crate::settings::Mode;

/// The most entries that are kept, and how many go when there are more.
const ENTRIES: usize = 3000;
const OLDEST: usize = 500;
/// The most of one text, and of what a tool wrote or changed.
const TEXT: usize = 400_000;
const OUTPUT: usize = 40_000;
const DIFF: usize = 120_000;

/// The start of `s` that fits into `max` bytes.
pub(super) fn cut(s: &str, max: usize) -> Cow<'_, str> {
    if s.len() <= max {
        return Cow::Borrowed(s);
    }
    let end = (0..=max)
        .rev()
        .find(|i| s.is_char_boundary(*i))
        .unwrap_or(0);
    Cow::Owned(format!("{}…", &s[..end]))
}

fn text(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Its program begins.
    Starting,
    /// It has nothing to do.
    Idle,
    Working,
    /// Another chat works in the same folder, and it comes after that.
    Waiting,
    /// Its program was ended; it goes on with the next message.
    #[default]
    Asleep,
    NeedsSignIn,
    /// It could not be started.
    Failed,
}

impl Status {
    #[must_use]
    pub const fn is_busy(self) -> bool {
        matches!(self, Self::Starting | Self::Working | Self::Waiting)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diff {
    pub path: String,
    /// Nothing for a new file.
    pub old: Option<String>,
    pub new: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Entry {
    User {
        text: String,
        #[serde(default)]
        files: Vec<String>,
        #[serde(default)]
        images: usize,
    },
    Agent {
        text: String,
    },
    Thought {
        text: String,
    },
    Tool {
        id: String,
        title: String,
        /// `read`, `edit`, `execute` and so on.
        does: String,
        /// `pending`, `in_progress`, `completed`, `failed` or `stopped`.
        status: String,
        paths: Vec<String>,
        command: Option<String>,
        diffs: Vec<Diff>,
        output: String,
    },
    /// Something Octopus or the agent says about the chat itself.
    Notice {
        text: String,
        bad: bool,
    },
    /// What an MCP server shows beside an answer, by the name it is kept
    /// under.
    View {
        id: String,
        server: String,
        title: String,
    },
    /// What it asked, and what the user said to that.
    Asked {
        title: String,
        answer: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub n: u64,
    pub rev: u64,
    #[serde(flatten)]
    pub entry: Entry,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Value1 {
    pub value: String,
    pub name: String,
    #[serde(default)]
    pub about: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
}

/// Something of the agent's that the user can set, such as its model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Setting {
    pub id: String,
    pub name: String,
    pub about: Option<String>,
    /// `mode`, `model`, `thought_level` or another; the agent's word.
    pub category: Option<String>,
    /// A text, or whether it is on.
    pub now: Value,
    /// None of them for one that is on or off.
    pub values: Vec<Value1>,
    /// It is a mode of the session, which is set in another way.
    #[serde(default)]
    pub by_mode: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub name: String,
    pub about: String,
    pub hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub text: String,
    pub status: String,
}

/// A way to sign in that the agent offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    pub id: String,
    pub name: String,
    pub about: Option<String>,
    /// It is done in the agent's own interface, in a terminal.
    pub terminal: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub id: String,
    pub name: String,
    /// `allow_once`, `allow_always`, `reject_once` or `reject_always`.
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    pub title: String,
    pub about: Option<String>,
    /// `text`, `number`, `integer`, `boolean`, `one` or `many`.
    pub kind: String,
    pub choices: Vec<Value1>,
    pub required: bool,
    pub now: Value,
}

/// What the agent waits for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    pub id: u64,
    /// Seconds since 1970.
    pub at: u64,
    pub title: String,
    pub text: String,
    /// What it wants to do, when it asks whether it may.
    pub does: Option<String>,
    pub paths: Vec<String>,
    pub command: Option<String>,
    pub diffs: Vec<Diff>,
    pub answers: Vec<Answer>,
    pub fields: Vec<Field>,
    /// A page the user is to open.
    pub url: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Can {
    pub images: bool,
    /// Go on with a conversation after its program ended.
    pub resume: bool,
    pub fork: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    pub mime: String,
    /// In base64.
    pub data: String,
}

/// A message on its way to the agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    #[serde(default)]
    pub id: u64,
    pub text: String,
    /// Files of the folder the text names.
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub images: Vec<Image>,
    /// It was said before, and the agent could not take it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub again: bool,
}

/// Which agent talks, where and for whom.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct About {
    pub id: String,
    pub agent: String,
    pub name: String,
    /// The project it is of.
    pub owner: String,
    /// The workspace it works in; without one, the project's folder.
    pub place: Option<String>,
    pub folder: PathBuf,
    pub permissions: Mode,
    /// The folder of the account it runs as, with its variable: another one
    /// does not have the conversation.
    #[serde(default)]
    pub account: Option<(String, PathBuf)>,
    /// Seconds since 1970.
    pub started_at: u64,
}

/// How a chat stands, apart from what was said.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Head {
    #[serde(flatten)]
    pub about: About,
    pub title: Option<String>,
    #[serde(default)]
    pub status: Status,
    /// It was told to stop and has not yet.
    #[serde(skip_deserializing)]
    pub stopping: bool,
    pub problem: Option<String>,
    pub logins: Vec<Login>,
    pub settings: Vec<Setting>,
    pub commands: Vec<Command>,
    pub plan: Vec<Step>,
    /// Nothing more of the queue is sent until the user says so.
    pub paused: bool,
    pub used: Option<u64>,
    pub size: Option<u64>,
    /// In US dollars, when the agent says so.
    pub cost: Option<f64>,
    pub can: Can,
    #[serde(skip_deserializing)]
    pub asks: Vec<Ask>,
    /// The agent's own name of the conversation.
    pub session: Option<String>,
    /// When something last happened, in seconds since 1970.
    pub at: u64,
    /// When it last ended a turn, or could not begin one; nothing while it
    /// has something to do.
    #[serde(default)]
    pub done_at: Option<u64>,
    /// Its account has nothing left of its plan.
    #[serde(default)]
    pub limited: Option<Limited>,
}

/// What the file of a chat holds, and the app is told.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Talk {
    #[serde(flatten)]
    pub head: Head,
    pub queue: Vec<Message>,
    /// What the user set, to set it again in a new program.
    #[serde(default)]
    pub chosen: BTreeMap<String, Value>,
    /// The conversation this one is to branch off.
    #[serde(default)]
    pub from: Option<String>,
    /// The agent does not know what was said, and is told with the next
    /// message.
    #[serde(default)]
    pub retell: bool,
    pub entries: Vec<Kept>,
    #[serde(skip)]
    pub rev: u64,
    /// The revision the user last went back to an earlier message at.
    #[serde(skip)]
    cut: u64,
    next: u64,
    /// The entry that the next piece of a text belongs to.
    #[serde(skip)]
    open: Option<(u64, Option<String>)>,
}

impl Talk {
    #[must_use]
    pub fn new(about: About) -> Self {
        let at = about.started_at;
        Self {
            head: Head {
                about,
                title: None,
                status: Status::Asleep,
                stopping: false,
                problem: None,
                logins: Vec::new(),
                settings: Vec::new(),
                commands: Vec::new(),
                plan: Vec::new(),
                paused: false,
                used: None,
                size: None,
                cost: None,
                can: Can::default(),
                asks: Vec::new(),
                session: None,
                at,
                done_at: None,
                limited: None,
            },
            queue: Vec::new(),
            chosen: BTreeMap::new(),
            from: None,
            retell: false,
            entries: Vec::new(),
            rev: 1,
            cut: 0,
            next: 1,
            open: None,
        }
    }

    /// As it is after its file was read: nothing runs any more.
    pub(super) fn woken_up(&mut self) {
        self.rev = self.entries.iter().map(|e| e.rev).max().unwrap_or(0) + 1;
        if self.head.status.is_busy() || self.head.status == Status::Idle {
            self.head.status = Status::Asleep;
        }
        self.head.paused |= !self.queue.is_empty();
        self.settle();
    }

    /// Goes on as another chat, after the agent had the conversation in its
    /// own terminal. An agent that `retells` it says itself what was said.
    #[must_use]
    pub fn back(mut self, about: About, retells: bool) -> Self {
        if retells {
            let mut t = Self::new(about);
            t.head.title = self.head.title;
            t.head.session = self.head.session;
            t.chosen = self.chosen;
            t.queue = self.queue;
            return t;
        }
        self.head.at = about.started_at;
        self.head.about = about;
        self.head.asks.clear();
        self.settle();
        self.notice(
            "It was in its terminal in between, and remembers what was said there. That is not shown here.",
            false,
        );
        self
    }

    /// The same conversation once more, which goes its own way from here.
    pub(super) fn branch(&self, about: About) -> Self {
        let mut t = self.clone();
        let at = about.started_at;
        t.head.about = about;
        t.head.status = Status::Asleep;
        t.head.stopping = false;
        t.head.asks.clear();
        t.head.at = at;
        t.head.done_at = None;
        t.from = t.head.session.take();
        t.queue.clear();
        t.head.paused = false;
        t.head.limited = None;
        t.settle();
        t
    }

    /// As it was before the user said `entry`. The agent's own record goes
    /// on after that, so it begins anew and is told what is left.
    pub(super) fn before(&mut self, entry: u64) {
        self.entries.retain(|e| e.n < entry);
        let said = |e: &Kept| matches!(e.entry, Entry::User { .. });
        self.retell = self.entries.iter().any(said);
        self.from = None;
        let h = &mut self.head;
        h.session = None;
        h.limited = None;
        h.problem = None;
        h.done_at = None;
        h.used = None;
        h.plan.clear();
        self.settle();
        self.cut = self.rev;
        self.notice(
            "You went back to here. Files stay as they are; what was said after this is among what was closed.",
            false,
        );
    }

    /// What came since the user's last message.
    fn since(&self) -> impl Iterator<Item = &Entry> {
        let all = self.entries.iter().rev().map(|e| &e.entry);
        all.take_while(|e| !matches!(e, Entry::User { .. }))
    }

    /// Whether the turn ended because the plan has nothing left, by its
    /// `fault` or its last words; and when that ends.
    pub(super) fn limit(&self, fault: Option<&str>) -> Option<Option<u64>> {
        fault.and_then(limited::said).or_else(|| {
            let last = self.since().find_map(|e| match e {
                Entry::Agent { text } => Some(text),
                _ => None,
            });
            limited::said(last?)
        })
    }

    /// Whether the agent did or said something for the last message, apart
    /// from that its plan has nothing left.
    pub(super) fn began(&self) -> bool {
        self.since().any(|e| match e {
            Entry::Agent { text } => limited::said(text).is_none(),
            Entry::Tool { .. } | Entry::Asked { .. } => true,
            _ => false,
        })
    }

    pub(super) fn id(&mut self) -> u64 {
        let n = self.next;
        self.next += 1;
        n
    }

    pub(super) fn push(&mut self, entry: Entry) {
        let n = self.id();
        self.rev += 1;
        self.entries.push(Kept {
            n,
            rev: self.rev,
            entry,
        });
        self.open = None;
        if self.entries.len() > ENTRIES {
            self.entries.drain(..OLDEST);
        }
    }

    /// Shows something without breaking the text off that is being written.
    pub(super) fn show(&mut self, id: String, server: String, title: String) {
        let open = self.open.take();
        self.push(Entry::View { id, server, title });
        self.open = open;
    }

    pub(super) fn notice(&mut self, text: impl Into<String>, bad: bool) {
        let text = text.into();
        self.push(Entry::Notice { text, bad });
    }

    /// Changes the last entry `is` says yes to.
    fn change(&mut self, is: impl Fn(&Kept) -> bool, f: impl FnOnce(&mut Entry)) -> bool {
        self.rev += 1;
        let rev = self.rev;
        let Some(e) = self.entries.iter_mut().rev().find(|e| is(e)) else {
            return false;
        };
        f(&mut e.entry);
        e.rev = rev;
        true
    }

    /// Nothing more comes of what was going on.
    pub(super) fn settle(&mut self) {
        self.open = None;
        self.rev += 1;
        for e in &mut self.entries {
            if let Entry::Tool { status, .. } = &mut e.entry
                && matches!(status.as_str(), "pending" | "in_progress")
            {
                "stopped".clone_into(status);
                e.rev = self.rev;
            }
        }
    }

    /// What is new after `since`, as the app takes it.
    #[must_use]
    pub fn view(&self, since: u64) -> Value {
        let mut v = json!(self.head);
        v["rev"] = json!(self.rev);
        v["first"] = json!(self.entries.first().map_or(self.next, |e| e.n));
        // Whoever saw what is gone since takes all of it anew.
        let whole = since < self.cut;
        let since = if whole { 0 } else { since };
        v["whole"] = json!(whole);
        v["queue"] = self
            .queue
            .iter()
            .map(
                |m| json!({"id": m.id, "text": m.text, "files": m.files, "images": m.images.len()}),
            )
            .collect();
        v["entries"] = self
            .entries
            .iter()
            .filter(|e| e.rev > since)
            .map(|e| json!(e))
            .collect();
        v
    }

    /// Takes one `session/update`. `replays` is set while the agent tells an
    /// earlier conversation again, `known` when that one is here already.
    pub(super) fn update(&mut self, u: &Value, replays: bool, known: bool) {
        self.rev += 1;
        let what = u["sessionUpdate"].as_str().unwrap_or_default();
        if known && !what.ends_with("_update") || known && what == "tool_call_update" {
            return;
        }
        match what {
            "user_message_chunk" if replays => self.piece(u, Said::User),
            "agent_message_chunk" => self.piece(u, Said::Agent),
            "agent_thought_chunk" => self.piece(u, Said::Thought),
            "tool_call" | "tool_call_update" => self.tool(u),
            "plan" => {
                self.head.plan = list(&u["entries"])
                    .map(|e| Step {
                        text: cut(e["content"].as_str().unwrap_or_default(), 2000).into_owned(),
                        status: text(&e["status"]).unwrap_or_else(|| "pending".into()),
                    })
                    .collect();
            }
            "available_commands_update" => {
                self.head.commands = list(&u["availableCommands"])
                    .filter_map(|c| {
                        Some(Command {
                            name: text(&c["name"])?,
                            about: text(&c["description"]).unwrap_or_default(),
                            hint: text(&c["input"]["hint"]),
                        })
                    })
                    .collect();
            }
            "current_mode_update" => {
                for s in self.head.settings.iter_mut().filter(|s| s.by_mode) {
                    s.now = u["currentModeId"].clone();
                }
            }
            "config_option_update" => {
                self.settings_from(u);
                // It left a mode by itself, such as its planning.
                for s in &self.head.settings {
                    if s.category.as_deref() == Some("mode")
                        && let Some(v) = self.chosen.get_mut(&s.id)
                    {
                        v.clone_from(&s.now);
                    }
                }
            }
            "session_info_update" => {
                if let Some(t) = text(&u["title"]) {
                    self.head.title = Some(cut(&t, 200).into_owned());
                }
            }
            "usage_update" => {
                self.head.used = u["used"].as_u64().or(self.head.used);
                self.head.size = u["size"].as_u64().or(self.head.size);
                if u["cost"]["currency"] == "USD" {
                    self.head.cost = u["cost"]["amount"].as_f64().or(self.head.cost);
                }
            }
            "notice" => {
                let t = [text(&u["title"]), text(&u["description"])];
                let t: Vec<String> = t.into_iter().flatten().collect();
                self.notice(t.join(": "), u["severity"] == "error");
            }
            _ => {}
        }
    }

    /// Takes the modes and settings of a session's first answer. An agent
    /// that has both means the same with them, and the settings are newer.
    pub(super) fn settings_from(&mut self, v: &Value) {
        if v["configOptions"].is_array() {
            self.head.settings = list(&v["configOptions"]).filter_map(setting).collect();
        } else if v["modes"]["availableModes"].is_array() {
            self.head.settings = vec![Setting {
                id: "mode".into(),
                name: "Mode".into(),
                about: None,
                category: Some("mode".into()),
                now: v["modes"]["currentModeId"].clone(),
                values: list(&v["modes"]["availableModes"])
                    .filter_map(|m| value(m, "id", None))
                    .collect(),
                by_mode: true,
            }];
        }
    }

    fn piece(&mut self, u: &Value, who: Said) {
        let c = &u["content"];
        let new = match c["type"].as_str() {
            Some("text") => c["text"].as_str().unwrap_or_default().to_owned(),
            Some("resource_link") => format!("`{}`", c["uri"].as_str().unwrap_or_default()),
            Some(other) => format!("[{other}]"),
            None => return,
        };
        let of = text(&u["messageId"]);
        if let Some((n, id)) = &self.open {
            let (n, same) = (*n, *id == of);
            let mut fits = false;
            if same {
                self.change(
                    |e| e.n == n,
                    |e| {
                        if let Some(t) = who.text_of(e) {
                            fits = true;
                            if t.len() < TEXT {
                                t.push_str(&new);
                            }
                        }
                    },
                );
            }
            if fits {
                return;
            }
        }
        if new.trim().is_empty() {
            return;
        }
        self.push(who.entry(cut(new.trim_start(), TEXT).into_owned()));
        self.open = self.entries.last().map(|e| (e.n, of));
    }

    fn tool(&mut self, u: &Value) {
        let Some(id) = text(&u["toolCallId"]) else {
            return;
        };
        let is = |e: &Kept| matches!(&e.entry, Entry::Tool { id: x, .. } if *x == id);
        if !self.entries.iter().any(is) {
            self.push(Entry::Tool {
                id: id.clone(),
                title: String::new(),
                does: "other".into(),
                status: "pending".into(),
                paths: Vec::new(),
                command: None,
                diffs: Vec::new(),
                output: String::new(),
            });
        }
        self.open = None;
        self.change(is, |e| {
            let Entry::Tool {
                title,
                does,
                status,
                paths,
                command,
                diffs,
                output,
                ..
            } = e
            else {
                return;
            };
            if let Some(t) = text(&u["title"]) {
                *title = cut(&t, 500).into_owned();
            }
            if let Some(k) = text(&u["kind"]) {
                *does = k;
            }
            if let Some(s) = text(&u["status"]) {
                *status = s;
            }
            if u["locations"].is_array() {
                *paths = crate::acp::location_paths(u);
            }
            if let Some(c) = command_of(u) {
                *command = Some(c);
            }
            if u["content"].is_array() {
                (*diffs, *output) = content(&u["content"]);
            }
        });
    }

    /// The last thing the agent said, in one line.
    #[must_use]
    pub fn last_words(&self) -> Option<String> {
        let last = self.entries.iter().rev().find_map(|e| match &e.entry {
            Entry::Agent { text } => Some(text),
            _ => None,
        })?;
        let line = last.lines().rev().find(|l| !l.trim().is_empty())?;
        Some(cut(line.trim(), 200).into_owned())
    }

    /// All the agent said since the user's last message.
    #[must_use]
    pub fn answer(&self) -> String {
        let since = self.entries.iter().rev();
        let since = since.take_while(|e| !matches!(e.entry, Entry::User { .. }));
        let mut said: Vec<&str> = since
            .filter_map(|e| match &e.entry {
                Entry::Agent { text } => Some(text.trim()),
                _ => None,
            })
            .collect();
        said.reverse();
        said.join("\n\n")
    }

    /// What was said, for another agent to go on with: the newest that fits.
    #[must_use]
    pub fn told(&self, budget: usize) -> String {
        let (mut picked, mut used) = (Vec::new(), 0);
        for e in self.entries.iter().rev() {
            let (who, text) = match &e.entry {
                Entry::User { text, .. } => ("User", text.clone()),
                Entry::Agent { text } => ("Assistant", text.clone()),
                Entry::Tool { title, status, .. } => ("Tool", format!("{title} ({status})")),
                Entry::Asked { title, answer } => ("Question", format!("{title}: {answer}")),
                Entry::Thought { .. } | Entry::Notice { .. } | Entry::View { .. } => continue,
            };
            let piece = format!("--- {who}\n{}\n", cut(text.trim(), budget / 4));
            used += piece.len();
            if used > budget {
                break;
            }
            picked.push(piece);
        }
        picked.reverse();
        picked.concat()
    }

    /// How many messages went back and forth.
    #[must_use]
    pub fn messages(&self) -> usize {
        let is = |e: &&Kept| matches!(e.entry, Entry::User { .. } | Entry::Agent { .. });
        self.entries.iter().filter(is).count()
    }

    /// What a tool call the agent asks about is, with what it said before.
    pub(super) fn call(&self, id: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .rev()
            .map(|e| &e.entry)
            .find(|e| matches!(e, Entry::Tool { id: x, .. } if x == id))
    }
}

#[derive(Clone, Copy)]
enum Said {
    User,
    Agent,
    Thought,
}

impl Said {
    fn text_of(self, e: &mut Entry) -> Option<&mut String> {
        match (self, e) {
            (Self::User, Entry::User { text, .. })
            | (Self::Agent, Entry::Agent { text })
            | (Self::Thought, Entry::Thought { text }) => Some(text),
            _ => None,
        }
    }

    fn entry(self, text: String) -> Entry {
        match self {
            Self::User => Entry::User {
                text,
                files: Vec::new(),
                images: 0,
            },
            Self::Agent => Entry::Agent { text },
            Self::Thought => Entry::Thought { text },
        }
    }
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

fn value(v: &Value, id: &str, group: Option<&str>) -> Option<Value1> {
    let value = text(&v[id])?;
    Some(Value1 {
        name: text(&v["name"])
            .or_else(|| text(&v["title"]))
            .unwrap_or_else(|| value.clone()),
        value,
        about: text(&v["description"]),
        group: group.map(str::to_owned),
    })
}

fn setting(o: &Value) -> Option<Setting> {
    let on_or_off = o["type"] == "boolean";
    if !on_or_off && o["type"] != "select" {
        return None;
    }
    let mut values = Vec::new();
    for v in list(&o["options"]) {
        if v["options"].is_array() {
            let group = text(&v["name"]).or_else(|| text(&v["group"]));
            values.extend(list(&v["options"]).filter_map(|x| value(x, "value", group.as_deref())));
        } else {
            values.extend(value(v, "value", None));
        }
    }
    Some(Setting {
        id: text(&o["id"])?,
        name: text(&o["name"])?,
        about: text(&o["description"]),
        category: text(&o["category"]),
        now: o["currentValue"].clone(),
        values: if on_or_off { Vec::new() } else { values },
        by_mode: false,
    })
}

/// The command line a tool call would run, where the agent says it.
fn command_of(u: &Value) -> Option<String> {
    let c = &u["rawInput"]["command"];
    let c = match c.as_array() {
        Some(a) => a
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        None => c.as_str()?.to_owned(),
    };
    (!c.trim().is_empty()).then(|| cut(&c, 4000).into_owned())
}

fn content(v: &Value) -> (Vec<Diff>, String) {
    let (mut diffs, mut out) = (Vec::new(), String::new());
    for c in list(v) {
        match c["type"].as_str() {
            Some("diff") => diffs.push(Diff {
                path: c["path"].as_str().unwrap_or_default().to_owned(),
                old: c["oldText"].as_str().map(|t| cut(t, DIFF).into_owned()),
                new: cut(c["newText"].as_str().unwrap_or_default(), DIFF).into_owned(),
            }),
            Some("content") => {
                if let Some(t) = c["content"]["text"].as_str() {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(t);
                }
            }
            _ => {}
        }
    }
    (diffs, cut(&out, OUTPUT).into_owned())
}

/// What the agent asks with `session/request_permission`.
pub(super) fn permission(id: u64, p: &Value, known: Option<&Entry>) -> Ask {
    let tc = &p["toolCall"];
    let (mut diffs, mut said) = content(&tc["content"]);
    let mut paths = crate::acp::location_paths(tc);
    let (mut title, mut does) = (text(&tc["title"]), text(&tc["kind"]));
    let mut command = command_of(tc);
    if let Some(Entry::Tool {
        title: t,
        does: d,
        paths: ps,
        command: c,
        diffs: ds,
        output: o,
        ..
    }) = known
    {
        title = title.or_else(|| Some(t.clone()));
        does = does.or_else(|| Some(d.clone()));
        command = command.or_else(|| c.clone());
        if paths.is_empty() {
            paths.clone_from(ps);
        }
        if diffs.is_empty() {
            diffs.clone_from(ds);
        }
        if said.is_empty() {
            said.clone_from(o);
        }
    }
    let title = title.filter(|t| !t.is_empty());
    Ask {
        id,
        at: super::seconds(),
        title: cut(
            &title.unwrap_or_else(|| "It asks whether it may go on".into()),
            500,
        )
        .into_owned(),
        text: said,
        does,
        paths,
        command,
        diffs,
        answers: list(&p["options"])
            .filter_map(|o| {
                let id = text(&o["optionId"])?;
                Some(Answer {
                    name: text(&o["name"]).unwrap_or_else(|| id.clone()),
                    kind: text(&o["kind"]).unwrap_or_default(),
                    id,
                })
            })
            .collect(),
        fields: Vec::new(),
        url: None,
    }
}

/// What it asks with `elicitation/create`; nothing for what is not known.
pub(super) fn question(id: u64, p: &Value) -> Option<Ask> {
    let mut ask = Ask {
        id,
        at: super::seconds(),
        title: cut(p["message"].as_str().unwrap_or("It has a question"), 4000).into_owned(),
        text: String::new(),
        does: None,
        paths: Vec::new(),
        command: None,
        diffs: Vec::new(),
        answers: Vec::new(),
        fields: Vec::new(),
        url: None,
    };
    match p["mode"].as_str() {
        Some("url") => {
            // The user reads it before it is opened, and it is a page.
            let u = p["url"].as_str()?;
            let plain = u.len() <= 4000 && !u.chars().any(|c| c.is_control() || c.is_whitespace());
            if !plain || !(u.starts_with("https://") || u.starts_with("http://")) {
                return None;
            }
            ask.url = Some(u.to_owned());
        }
        Some("form") | None => {
            let s = &p["requestedSchema"];
            let must: Vec<&str> = list(&s["required"]).filter_map(Value::as_str).collect();
            let asked: Vec<&str> = list(&p[super::wire::IN_ORDER])
                .filter_map(Value::as_str)
                .collect();
            let mut all: Vec<_> = s["properties"].as_object()?.iter().collect();
            all.sort_by_key(|(name, _)| {
                let at = asked.iter().position(|a| a == name);
                at.unwrap_or(usize::MAX)
            });
            for (name, f) in all {
                ask.fields
                    .push(field(name, f, must.contains(&name.as_str()))?);
            }
        }
        Some(_) => return None,
    }
    Some(ask)
}

fn field(name: &str, f: &Value, required: bool) -> Option<Field> {
    let one_of = |v: &Value| -> Vec<Value1> {
        let titled = v["oneOf"].as_array().or_else(|| v["anyOf"].as_array());
        match titled {
            Some(a) => a.iter().filter_map(|x| value(x, "const", None)).collect(),
            None => list(&v["enum"])
                .filter_map(Value::as_str)
                .map(|x| Value1 {
                    value: x.to_owned(),
                    name: x.to_owned(),
                    about: None,
                    group: None,
                })
                .collect(),
        }
    };
    let (kind, choices) = match f["type"].as_str()? {
        "string" => match one_of(f) {
            c if c.is_empty() => ("text", c),
            c => ("one", c),
        },
        "array" => ("many", one_of(&f["items"])),
        k @ ("number" | "integer" | "boolean") => (k, Vec::new()),
        _ => return None,
    };
    Some(Field {
        name: name.to_owned(),
        title: text(&f["title"]).unwrap_or_else(|| name.to_owned()),
        about: text(&f["description"]),
        kind: kind.to_owned(),
        choices,
        required,
        now: f["default"].clone(),
    })
}

/// The ways to sign in of an `initialize` answer.
pub(super) fn logins(v: &Value) -> Vec<Login> {
    list(&v["authMethods"])
        .filter_map(|m| {
            let id = text(&m["id"])?;
            Some(Login {
                name: text(&m["name"]).unwrap_or_else(|| id.clone()),
                about: text(&m["description"]),
                terminal: m["type"] == "terminal",
                id,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk() -> Talk {
        Talk::new(About {
            id: "c1".into(),
            agent: "claude".into(),
            name: "Claude Code".into(),
            owner: "p".into(),
            place: None,
            folder: PathBuf::from("."),
            permissions: Mode::Ask,
            account: None,
            started_at: 5,
        })
    }

    fn say(t: &mut Talk, kind: &str, id: &str, text: &str) {
        let u = json!({"sessionUpdate": kind, "messageId": id,
            "content": {"type": "text", "text": text}});
        t.update(&u, false, false);
    }

    #[test]
    fn pieces_become_messages_and_only_what_is_new_is_told() {
        let mut t = talk();
        say(&mut t, "agent_thought_chunk", "a", "Hm");
        say(&mut t, "agent_message_chunk", "b", "Hel");
        let since = t.rev;
        say(&mut t, "agent_message_chunk", "b", "lo");
        let v = t.view(since);
        assert_eq!(v["entries"].as_array().map(Vec::len), Some(1));
        assert_eq!(v["entries"][0]["text"], "Hello");
        // Another message, and one after a tool call, begin anew.
        say(&mut t, "agent_message_chunk", "c", "Second");
        t.update(
            &json!({"sessionUpdate": "tool_call", "toolCallId": "t", "title": "Run", "kind": "execute",
                "rawInput": {"command": ["cargo", "test"]}}),
            false,
            false,
        );
        say(&mut t, "agent_message_chunk", "c", "Third");
        // The user's own words come back while it works, and are here.
        say(&mut t, "user_message_chunk", "u", "again");
        assert_eq!(t.entries.len(), 5);
        t.update(
            &json!({"sessionUpdate": "tool_call_update", "toolCallId": "t", "content": [
                {"type": "content", "content": {"type": "text", "text": "ok"}},
                {"type": "diff", "path": "a.rs", "oldText": null, "newText": "x"}]}),
            false,
            false,
        );
        t.settle();
        let Some(Entry::Tool {
            status,
            command,
            diffs,
            output,
            title,
            ..
        }) = t.call("t")
        else {
            panic!("no tool");
        };
        assert_eq!((status.as_str(), output.as_str()), ("stopped", "ok"));
        assert_eq!(
            (title.as_str(), command.as_deref()),
            ("Run", Some("cargo test"))
        );
        assert_eq!(diffs[0].old, None);
        assert_eq!(t.last_words().as_deref(), Some("Third"));
        assert_eq!(t.messages(), 3);
        let all = t.told(1000);
        assert!(all.starts_with("--- Assistant\nHello") && all.contains("Run (stopped)"));
        assert_eq!(t.told(30), "--- Assistant\nThird\n", "the newest");
    }

    #[test]
    fn an_earlier_conversation_is_read_once() {
        let mut t = talk();
        let u = |t: &mut Talk, known| {
            for (k, s) in [("user_message_chunk", "Hi"), ("agent_message_chunk", "Yes")] {
                let u = json!({"sessionUpdate": k, "content": {"type": "text", "text": s}});
                t.update(&u, true, known);
            }
            t.update(
                &json!({"sessionUpdate": "tool_call", "toolCallId": "x"}),
                true,
                known,
            );
            t.update(
                &json!({"sessionUpdate": "tool_call_update", "toolCallId": "y"}),
                true,
                known,
            );
            t.update(
                &json!({"sessionUpdate": "usage_update", "used": 7, "size": 9}),
                true,
                known,
            );
        };
        u(&mut t, false);
        assert_eq!(t.entries.len(), 4);
        u(&mut t, true);
        assert_eq!(t.entries.len(), 4);
        assert_eq!(t.head.used, Some(7));
    }

    #[test]
    fn settings_come_in_groups_or_as_modes() {
        let mut t = talk();
        t.settings_from(
            &json!({"modes": {"currentModeId": "ask", "availableModes": [
            {"id": "ask", "name": "Ask"}, {"id": "plan", "name": "Plan"}]}}),
        );
        t.update(
            &json!({"sessionUpdate": "current_mode_update", "currentModeId": "plan"}),
            false,
            false,
        );
        assert!(t.head.settings[0].by_mode);
        assert_eq!(t.head.settings[0].now, "plan");
        t.settings_from(&json!({"configOptions": [
            {"id": "m", "name": "Model", "category": "model", "type": "select", "currentValue": "b",
             "options": [{"group": "g", "name": "Best", "options": [{"value": "b", "name": "B"}]}]},
            {"id": "f", "name": "Fast", "type": "boolean", "currentValue": true},
            {"id": "z", "name": "New", "type": "slider"}]}));
        let s = &t.head.settings;
        assert_eq!(s.len(), 2, "one of a kind not known is left out");
        assert_eq!(s[0].values[0].group.as_deref(), Some("Best"));
        assert!(s[1].values.is_empty() && s[1].now == true);
    }

    #[test]
    fn a_question_is_a_form_or_a_page_and_nothing_else() {
        let form = json!({"mode": "form", "message": "How?", "requestedSchema": {"type": "object",
            "properties": {
                "how": {"type": "string", "oneOf": [{"const": "a", "title": "Slowly"}]},
                "many": {"type": "array", "items": {"enum": ["x", "y"]}},
                "n": {"type": "integer", "default": 3}},
            "required": ["how"]}});
        let a = question(1, &form).expect("form");
        let by = |n: &str| a.fields.iter().find(|f| f.name == n).expect("field");
        assert_eq!(by("how").choices[0].name, "Slowly");
        assert!(by("how").required && !by("n").required);
        assert_eq!(
            (by("many").kind.as_str(), by("many").choices.len()),
            ("many", 2)
        );
        assert_eq!(by("n").now, 3);
        let page = |u: &str| question(1, &json!({"mode": "url", "message": "", "url": u}));
        assert!(page("https://a.example/x").is_some_and(|a| a.url.is_some()));
        for bad in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https://a b",
            "",
        ] {
            assert!(page(bad).is_none(), "{bad}");
        }
        assert!(question(1, &json!({"mode": "video"})).is_none());
    }

    #[test]
    fn a_text_is_cut_between_letters() {
        assert_eq!(cut("äöü", 3), "ä…");
        assert_eq!(cut("abc", 3), "abc");
    }
}
