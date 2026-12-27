//! Speaks ACP for an agent that does not (ADR-092).
//!
//! `octopus chat-for` is started like any agent that talks in the app. For
//! each message it runs the agent's own non-interactive mode, and tells what
//! that prints as it comes. Only options that the agent documents are used,
//! and its sessions are its own: they go on in its terminal as well.
//!
//! Such a run cannot ask while it works. So what a message may do is asked
//! before it, and what the agent was refused is asked after it: when the
//! user allows that, it goes on.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use super::wire::{Ear, Fault, INVALID_PARAMS, METHOD_NOT_FOUND, Peer};
use super::{AUTH_REQUIRED, PROTOCOL, cut, seconds};
use crate::headless::{Extra, run_until};
use crate::mcp::Registry;
use crate::registry::{AgentSpec, OutputDialect};
use crate::settings::Mode;
use crate::{AgentInvocation, AgentLine, AgentOutcome, AgentPermissions, can_resume, choices};

/// How much of the conversation an agent is told that keeps none itself. It
/// goes on a command line, which has 32 KiB on Windows.
pub(super) const SAID: usize = 12 * 1024;
/// The most a command line may hold beside it.
const LINE: usize = 28 * 1024;
/// The user stops one that takes too long.
const LONGEST: Duration = Duration::from_secs(24 * 3600);
const CATALOGUE: Duration = Duration::from_secs(15);
/// How often one message goes on after the user allowed something.
const ROUNDS: usize = 20;
/// The most questions at once.
const ASKED: usize = 5;
/// The name of a session the agent has not begun yet.
const NEW: &str = "new";
const USUAL: &str = "usual";
const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// Which agent to speak for, and with what.
pub struct Given {
    pub spec: &'static AgentSpec,
    pub exe: PathBuf,
    pub servers: Registry,
    /// The model the user chose for this agent everywhere.
    pub model: Option<String>,
    /// And the effort.
    pub effort: Option<String>,
}

struct Model {
    id: String,
    name: String,
    about: Option<String>,
    efforts: Vec<String>,
}

#[derive(Clone, Default)]
struct State {
    /// The agent's own, once it said it.
    session: Option<String>,
    /// The next message goes to a copy of it.
    fork: bool,
    model: Option<String>,
    effort: Option<String>,
    plan: bool,
    /// The user let it change files in this chat.
    trusted: bool,
    /// What else it may use in this chat.
    allowed: Vec<String>,
    /// Folders of files the user gave it that are not of its own.
    beside: BTreeSet<PathBuf>,
    /// How many runs there were.
    runs: u64,
}

struct Bridge {
    given: Given,
    models: tokio::sync::OnceCell<Vec<Model>>,
    state: Mutex<State>,
    stop: watch::Sender<u64>,
    /// Keeps the ids of this program's runs apart from those before it.
    began: u64,
}

struct Hears {
    bridge: Arc<Bridge>,
    /// Gone with the pipe.
    _open: oneshot::Sender<()>,
}

impl Ear for Hears {
    fn told(&self, method: &str, _: &Value) {
        if method == "session/cancel" {
            self.bridge.stop.send_modify(|n| *n += 1);
        }
    }

    fn asked(&self, peer: &Peer, id: Value, method: &str, params: &Value) {
        let (bridge, peer) = (Arc::clone(&self.bridge), peer.clone());
        let (method, params) = (method.to_owned(), params.clone());
        // From here on it can be stopped, also before it has begun.
        let mut stop = bridge.stop.subscribe();
        stop.borrow_and_update();
        tokio::spawn(async move {
            match bridge.serve(&peer, &method, &params, stop).await {
                Ok(v) => peer.answer(&id, v),
                Err(f) => peer.refuse(&id, f.code, &f.message),
            }
        });
    }
}

/// Speaks over stdin and stdout until stdin ends.
pub async fn serve(given: Given) {
    let (open, ended) = oneshot::channel();
    let bridge = Arc::new(Bridge {
        given,
        models: tokio::sync::OnceCell::new(),
        state: Mutex::default(),
        stop: watch::Sender::new(0),
        began: seconds(),
    });
    let ear = Hears {
        bridge: Arc::clone(&bridge),
        _open: open,
    };
    let _peer = Peer::new(tokio::io::stdin(), tokio::io::stdout(), ear);
    let _ = ended.await;
    // Nobody is there to see the rest.
    bridge.stop.send_modify(|n| *n += 1);
    tokio::time::sleep(Duration::from_millis(500)).await;
}

fn bad(m: impl Into<String>) -> Fault {
    Fault {
        code: INVALID_PARAMS,
        message: m.into(),
    }
}

/// What a run may do.
struct May {
    permissions: AgentPermissions,
    args: Option<Vec<String>>,
    /// What the user allowed for this message alone.
    once: Vec<String>,
}

impl May {
    const fn of(permissions: AgentPermissions) -> Self {
        Self {
            permissions,
            args: None,
            once: Vec::new(),
        }
    }
}

impl Bridge {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn dialect(&self) -> OutputDialect {
        let h = self.given.spec.headless;
        h.map_or(OutputDialect::Text, |h| h.output)
    }

    fn is_claude(&self) -> bool {
        self.dialect() == OutputDialect::ClaudeStreamJson
    }

    async fn serve(
        &self,
        peer: &Peer,
        method: &str,
        p: &Value,
        stop: watch::Receiver<u64>,
    ) -> Result<Value, Fault> {
        let goes_on = can_resume(self.given.spec.id);
        match method {
            "initialize" => {
                // Every one goes on: those that keep nothing are told it.
                let mut can = json!({"resume": {}});
                if goes_on {
                    can["fork"] = json!({});
                }
                Ok(json!({"protocolVersion": PROTOCOL, "agentCapabilities": {
                    "loadSession": false, "promptCapabilities": {"image": goes_on},
                    "sessionCapabilities": can}}))
            }
            "session/new" => Ok(self.opened(NEW).await),
            "session/resume" | "session/fork" => {
                let id = p["sessionId"].as_str().filter(|i| crate::valid_session(i));
                let id = id.ok_or_else(|| bad("that is not a session"))?;
                let fork = method == "session/fork";
                {
                    let mut s = self.state();
                    s.session = Some(id.to_owned());
                    s.fork = fork;
                }
                Ok(self.opened(if fork { NEW } else { id }).await)
            }
            "session/set_config_option" => {
                self.set(&p["configId"], &p["value"])?;
                Ok(json!({"configOptions": self.options().await}))
            }
            "session/prompt" => self.turn(peer, p, stop).await,
            other => Err(Fault {
                code: METHOD_NOT_FOUND,
                message: format!("{} cannot do that ({other})", self.given.spec.name),
            }),
        }
    }

    async fn opened(&self, id: &str) -> Value {
        json!({"sessionId": id, "configOptions": self.options().await})
    }

    fn set(&self, id: &Value, value: &Value) -> Result<(), Fault> {
        let v = value.as_str().ok_or_else(|| bad("that is no value"))?;
        let chosen = (v != USUAL).then(|| v.to_owned());
        let mut s = self.state();
        match id.as_str() {
            Some("model") => {
                if let Some(m) = &chosen {
                    choices::check_model(m).map_err(bad)?;
                }
                s.model = chosen;
            }
            Some("effort") => {
                if !v.bytes().all(|c| c.is_ascii_lowercase()) {
                    return Err(bad("that is no effort"));
                }
                s.effort = chosen;
            }
            Some("mode") => s.plan = v == "plan",
            _ => return Err(bad("there is no such setting")),
        }
        Ok(())
    }

    /// What the chat can choose from.
    async fn options(&self) -> Value {
        let models = self
            .models
            .get_or_init(|| models(self.given.spec, &self.given.exe))
            .await;
        let s = self.state().clone();
        let usual = |name: &str| json!({"value": USUAL, "name": name});
        let mut out = Vec::new();
        if self.is_claude() {
            out.push(json!({"id": "mode", "name": "Mode", "category": "mode", "type": "select",
                "currentValue": if s.plan { "plan" } else { "work" }, "options": [
                    {"value": "work", "name": "Work"},
                    {"value": "plan", "name": "Plan", "description": "It makes a plan and changes nothing"}]}));
        }
        let has_model = self
            .given
            .spec
            .headless
            .is_some_and(|h| !h.model_args.is_empty());
        if has_model && (!models.is_empty() || s.model.is_some()) {
            let mut all = vec![match &self.given.model {
                Some(m) => usual(&format!("Usual model ({m})")),
                None => usual("Usual model"),
            }];
            if let Some(m) = &s.model
                && !models.iter().any(|x| x.id == *m)
            {
                all.push(json!({"value": m, "name": m}));
            }
            all.extend(
                models
                    .iter()
                    .map(|m| json!({"value": m.id, "name": m.name, "description": m.about})),
            );
            out.push(
                json!({"id": "model", "name": "Model", "category": "model", "type": "select",
                "currentValue": s.model.as_deref().unwrap_or(USUAL), "options": all}),
            );
        }
        if can_resume(self.given.spec.id) {
            let its = models.iter().find(|m| Some(&m.id) == s.model.as_ref());
            let its: Vec<&str> = match its {
                Some(m) if !m.efforts.is_empty() => m.efforts.iter().map(String::as_str).collect(),
                _ => EFFORTS.to_vec(),
            };
            let mut all = vec![match &self.given.effort {
                Some(e) => usual(&format!("Usual effort ({e})")),
                None => usual("Usual effort"),
            }];
            // Another model may not have the one that is chosen.
            if let Some(e) = s.effort.as_deref().filter(|e| !its.contains(e)) {
                all.push(json!({"value": e, "name": e}));
            }
            all.extend(its.iter().map(|e| json!({"value": e, "name": e})));
            out.push(json!({"id": "effort", "name": "Effort", "category": "thought_level",
                "type": "select", "currentValue": s.effort.as_deref().unwrap_or(USUAL), "options": all}));
        }
        json!(out)
    }

    /// Does what one message says.
    async fn turn(
        &self,
        peer: &Peer,
        p: &Value,
        stop: watch::Receiver<u64>,
    ) -> Result<Value, Fault> {
        let cancelled = || Ok(json!({"stopReason": "cancelled"}));
        let session = &p["sessionId"];
        let its = &p["_meta"]["octopus"];
        let mode: Mode = serde_json::from_value(its["permissions"].clone()).unwrap_or(Mode::Ask);
        let Some(mut may) = self.may(peer, session, mode).await else {
            return cancelled();
        };
        if stop.has_changed().unwrap_or(true) {
            return cancelled();
        }
        let (mut text, pictures) = message(p);
        self.state().beside.extend(beside(p));
        if !can_resume(self.given.spec.id) {
            text = with_said(its["said"].as_str().unwrap_or_default(), &text)?;
        } else if its["retell"] == true && text.len() <= LINE {
            // Its conversation was another account's, or is lost.
            text = with_said(its["said"].as_str().unwrap_or_default(), &text)?;
        }
        let mut pictures = Pictures::keep(self.dialect(), pictures).map_err(bad)?;
        let mut asked: HashSet<String> = HashSet::new();
        for _ in 0..ROUNDS {
            let mut halt = stop.clone();
            let halted = async move {
                let _ = halt.changed().await;
            };
            let (told, out) = self
                .run(peer, session, &text, &pictures, &may, halted)
                .await?;
            if stop.has_changed().unwrap_or(true) {
                return cancelled();
            }
            if let Some(why) = told.why(&out) {
                let code = if signed_out(&why) {
                    AUTH_REQUIRED
                } else {
                    -32603
                };
                return Err(Fault { code, message: why });
            }
            pictures = Pictures::None;
            if told.planned {
                if !self.carry_out(peer, session).await {
                    break;
                }
                may = May::of(if mode == Mode::Full {
                    AgentPermissions::Full
                } else {
                    AgentPermissions::Edits
                });
                text = "The user agrees to the plan. Carry it out.".into();
                continue;
            }
            let new: Vec<Denied> = told
                .denied
                .into_iter()
                .filter(|d| asked.insert(d.rule()))
                .take(ASKED)
                .collect();
            let mut yes = Vec::new();
            for d in &new {
                match self.ask(peer, session, d).await.as_deref() {
                    Some("once") => may.once.push(d.rule()),
                    Some("always") => self.state().allowed.push(d.tool.clone()),
                    _ => continue,
                }
                yes.push(d.title());
            }
            if stop.has_changed().unwrap_or(true) {
                return cancelled();
            }
            if yes.is_empty() {
                break;
            }
            text = format!(
                "The user allowed what you were refused: {}. Do it now, and go on.",
                yes.join("; ")
            );
        }
        Ok(json!({"stopReason": "end_turn"}))
    }

    /// What this message may do, asked where the user wants to be asked.
    /// `None`: it is not to be sent.
    async fn may(&self, peer: &Peer, session: &Value, mode: Mode) -> Option<May> {
        let (plan, trusted) = {
            let s = self.state();
            (s.plan, s.trusted)
        };
        if plan {
            let args = ["--permission-mode", "plan"].map(str::to_owned);
            return Some(May {
                permissions: AgentPermissions::Edits,
                args: Some(args.to_vec()),
                once: Vec::new(),
            });
        }
        let h = self.given.spec.headless?;
        // Without one of its own for that, it does more than change files.
        let bounded = !h.edit_args.is_empty();
        match mode {
            Mode::Full => return Some(May::of(AgentPermissions::Full)),
            Mode::Edits if bounded => return Some(May::of(AgentPermissions::Edits)),
            _ if trusted => return Some(May::of(AgentPermissions::Edits)),
            _ => {}
        }
        let name = self.given.spec.name;
        let reads = !h.review_args.is_empty();
        let (title, about, kind) = if bounded {
            (
                format!("May {name} change files for this message?"),
                "It cannot ask while it works, so you are asked before. What else it needs is asked after.",
                "edit",
            )
        } else {
            (
                format!("May {name} work on this message?"),
                "It does not ask while it works: it may change files and run commands.",
                "execute",
            )
        };
        let options = json!([
            {"optionId": "once", "name": "Allow", "kind": "allow_once"},
            {"optionId": "always", "name": "Allow in this chat", "kind": "allow_always"},
            {"optionId": "no", "name": if reads { "Only read" } else { "Do not send it" },
             "kind": "reject_once"}]);
        let call = json!({"toolCallId": self.id("may"), "title": title, "kind": kind,
            "content": [{"type": "content", "content": {"type": "text", "text": about}}]});
        match pick(peer, session, &call, &options).await.as_deref() {
            Some("once") => Some(May::of(AgentPermissions::Edits)),
            Some("always") => {
                self.state().trusted = true;
                Some(May::of(AgentPermissions::Edits))
            }
            Some("no") if reads => Some(May::of(AgentPermissions::ReadOnly)),
            _ => None,
        }
    }

    /// Whether the plan it made is to be carried out.
    async fn carry_out(&self, peer: &Peer, session: &Value) -> bool {
        let call = json!({"toolCallId": self.id("plan"), "title": "Carry out this plan?",
            "kind": "switch_mode"});
        let options = json!([
            {"optionId": "once", "name": "Yes, change files", "kind": "allow_once"},
            {"optionId": "no", "name": "Go on planning", "kind": "reject_once"}]);
        if pick(peer, session, &call, &options).await.as_deref() != Some("once") {
            return false;
        }
        self.state().plan = false;
        let options = self.options().await;
        tell(
            peer,
            session,
            json!({"sessionUpdate": "config_option_update", "configOptions": options}),
        );
        true
    }

    async fn ask(&self, peer: &Peer, session: &Value, d: &Denied) -> Option<String> {
        let mut call = d.call();
        call["toolCallId"] = json!(self.id(&d.id));
        let options = json!([
            {"optionId": "once", "name": d.once(), "kind": "allow_once"},
            {"optionId": "always", "name": format!("Allow {} in this chat", d.tool),
             "kind": "allow_always"},
            {"optionId": "no", "name": "Do not allow", "kind": "reject_once"}]);
        pick(peer, session, &call, &options).await
    }

    fn id(&self, of: &str) -> String {
        format!("{}-{}-{of}", self.began, self.state().runs)
    }

    async fn run(
        &self,
        peer: &Peer,
        session: &Value,
        text: &str,
        pictures: &Pictures,
        may: &May,
        stop: impl Future<Output = ()>,
    ) -> Result<(Told, AgentOutcome), Fault> {
        let s = {
            let mut s = self.state();
            s.runs += 1;
            s.clone()
        };
        let mut extra = Extra {
            permissions: may.args.clone(),
            fork: s.fork,
            ..Extra::default()
        };
        if self.is_claude() {
            extra.args.push("--include-partial-messages".into());
            let beside = s
                .beside
                .iter()
                .map(|d| format!("--add-dir={}", d.display()));
            extra.args.extend(beside);
            // In one word each: it takes what follows for more of them.
            let rules = s.allowed.iter().chain(&may.once);
            if may.permissions == AgentPermissions::Edits && may.args.is_none() {
                extra
                    .args
                    .extend(rules.map(|r| format!("--allowedTools={r}")));
            }
        }
        pictures.give(text, &mut extra);
        let resume = s
            .session
            .as_deref()
            .filter(|_| can_resume(self.given.spec.id));
        let inv = AgentInvocation {
            prompt: text,
            model: s.model.as_deref().or(self.given.model.as_deref()),
            effort: s.effort.as_deref().or(self.given.effort.as_deref()),
            permissions: may.permissions,
            timeout: LONGEST,
            env: &[],
            mcp: Some(&self.given.servers),
            resume,
        };
        let cwd = std::env::current_dir().map_err(|e| bad(e.to_string()))?;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut told = Told::new(self.dialect(), self.id(""));
        let run = run_until(
            self.given.spec,
            &self.given.exe,
            &cwd,
            &inv,
            &extra,
            tx,
            stop,
        );
        let hear = async {
            while let Some(l) = rx.recv().await {
                for u in told.line(&l) {
                    if let Some(id) = u["_meta"]["octopus"]["session"].as_str() {
                        let mut s = self.state();
                        s.session = Some(id.to_owned());
                        s.fork = false;
                    }
                    tell(peer, session, u);
                }
            }
        };
        let (out, ()) = tokio::join!(run, hear);
        let out = out.map_err(|e| Fault {
            code: -32603,
            message: e.to_string(),
        })?;
        Ok((told, out))
    }
}

fn tell(peer: &Peer, session: &Value, update: Value) {
    peer.tell(
        "session/update",
        json!({"sessionId": session, "update": update}),
    );
}

/// The answer the user picked.
async fn pick(peer: &Peer, session: &Value, call: &Value, options: &Value) -> Option<String> {
    let p = json!({"sessionId": session, "toolCall": call, "options": options});
    let r = peer.call("session/request_permission", p).await.ok()?;
    r["outcome"]["optionId"].as_str().map(str::to_owned)
}

fn signed_out(why: &str) -> bool {
    let why = why.to_ascii_lowercase();
    ["/login", "not logged in", "codex login", "401 unauthorized"]
        .iter()
        .any(|w| why.contains(w))
}

/// The words of a message, with the files its text does not name, and its
/// pictures.
fn message(p: &Value) -> (String, Vec<Value>) {
    let mut text = String::new();
    let (mut files, mut pictures) = (Vec::new(), Vec::new());
    for b in p["prompt"].as_array().into_iter().flatten() {
        match b["type"].as_str() {
            Some("text") => text.push_str(b["text"].as_str().unwrap_or_default()),
            Some("resource_link") => files.extend(b["name"].as_str()),
            Some("image") => pictures.push(b.clone()),
            _ => {}
        }
    }
    files.retain(|f| !text.contains(f));
    if !files.is_empty() {
        text = format!("{text}\n\nFiles: {}", files.join(", "));
    }
    (text, pictures)
}

/// The folders of the files in a message that Octopus keeps for the chat.
fn beside(p: &Value) -> Vec<PathBuf> {
    let blocks = p["prompt"].as_array().into_iter().flatten();
    blocks
        .filter(|b| b["type"] == "resource_link")
        .filter_map(|b| Some(Path::new(b["name"].as_str()?)))
        .filter(|f| f.is_absolute())
        .filter_map(|f| Some(f.parent()?.to_owned()))
        .collect()
}

/// A message to an agent that keeps no conversation.
fn with_said(said: &str, text: &str) -> Result<String, Fault> {
    if text.len() > LINE {
        return Err(bad(
            "the message is too long for this agent: put it into a file and name that",
        ));
    }
    let room = LINE - text.len();
    // The newest matters most.
    let from = said.len().saturating_sub(room);
    let from = (from..=said.len()).find(|i| said.is_char_boundary(*i));
    let said = &said[from.unwrap_or(said.len())..];
    Ok(if said.trim().is_empty() {
        text.to_owned()
    } else {
        after(said, text)
    })
}

/// `text` for an agent that has to be told what was said before it.
pub(super) fn after(said: &str, text: &str) -> String {
    format!("What was said before:\n\n{said}\n--- Now the user says\n{text}")
}

/// The pictures of a message, as the agent takes them.
enum Pictures {
    None,
    /// In what it reads from stdin.
    Said(Vec<Value>),
    /// As files, gone with this.
    Files(Vec<PathBuf>),
}

impl Pictures {
    fn keep(dialect: OutputDialect, all: Vec<Value>) -> Result<Self, String> {
        if all.is_empty() {
            return Ok(Self::None);
        }
        match dialect {
            OutputDialect::ClaudeStreamJson => Ok(Self::Said(all)),
            OutputDialect::CodexJsonl => {
                let mut files = Self::Files(Vec::new());
                let Self::Files(to) = &mut files else {
                    return Ok(files);
                };
                for (i, p) in all.iter().enumerate() {
                    let end = match p["mimeType"].as_str() {
                        Some("image/jpeg") => "jpg",
                        Some("image/gif") => "gif",
                        Some("image/webp") => "webp",
                        _ => "png",
                    };
                    let bytes = from_base64(p["data"].as_str().unwrap_or_default());
                    let bytes = bytes.ok_or("a picture cannot be read")?;
                    let f = std::env::temp_dir().join(format!(
                        "octopus-picture-{}-{}-{i}.{end}",
                        std::process::id(),
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_nanos())
                    ));
                    to.push(f.clone());
                    std::fs::write(&f, bytes).map_err(|e| e.to_string())?;
                }
                Ok(files)
            }
            _ => Err("this agent takes no pictures".into()),
        }
    }

    fn give(&self, text: &str, to: &mut Extra) {
        match self {
            Self::None => {}
            Self::Said(all) => {
                to.args
                    .extend(["--input-format", "stream-json"].map(str::to_owned));
                let mut content = vec![json!({"type": "text", "text": text})];
                content.extend(all.iter().map(|p| {
                    json!({"type": "image", "source": {"type": "base64",
                        "media_type": p["mimeType"], "data": p["data"]}})
                }));
                let m = json!({"type": "user", "message": {"role": "user", "content": content}});
                to.stdin = Some(format!("{m}\n"));
            }
            Self::Files(all) => to
                .args
                .extend(all.iter().map(|f| format!("--image={}", f.display()))),
        }
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        if let Self::Files(all) = self {
            for f in all {
                let _ = std::fs::remove_file(f);
            }
        }
    }
}

fn from_base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut bits, mut n) = (0u32, 0);
    for c in s.bytes().filter(|c| *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(v);
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push(u8::try_from((bits >> n) & 0xff).ok()?);
        }
    }
    Some(out)
}

/// The models the user can choose from in a chat.
async fn models(spec: &AgentSpec, exe: &Path) -> Vec<Model> {
    if spec.headless.map(|h| h.output) == Some(OutputDialect::CodexJsonl) {
        let args = ["debug", "models", "--bundled"].map(str::to_owned);
        let mut c = crate::shim::command(exe, &args);
        c.stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let out = tokio::time::timeout(CATALOGUE, c.output()).await;
        return match out {
            Ok(Ok(o)) => catalogue(&o.stdout),
            _ => Vec::new(),
        };
    }
    let known = choices::choices(spec.id).usual;
    known
        .iter()
        .map(|m| {
            let mut name = (*m).to_owned();
            if let Some(first) = name.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            Model {
                id: (*m).to_owned(),
                name,
                about: None,
                efforts: Vec::new(),
            }
        })
        .collect()
}

/// The models Codex shows in its own list.
fn catalogue(json: &[u8]) -> Vec<Model> {
    let v: Value = serde_json::from_slice(json).unwrap_or_default();
    let all = v["models"].as_array().cloned().unwrap_or_default();
    all.iter()
        .filter(|m| m["visibility"] == "list")
        .filter_map(|m| {
            let id = m["slug"].as_str()?;
            choices::check_model(id).ok()?;
            let efforts = m["supported_reasoning_levels"].as_array();
            Some(Model {
                id: id.to_owned(),
                name: m["display_name"].as_str().unwrap_or(id).to_owned(),
                about: m["description"].as_str().map(str::to_owned),
                efforts: efforts
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e["effort"].as_str())
                    .map(str::to_owned)
                    .collect(),
            })
        })
        .collect()
}

/// Something the agent wanted to use and was refused.
#[derive(Debug, Clone, PartialEq)]
struct Denied {
    id: String,
    tool: String,
    input: Value,
}

impl Denied {
    /// Its command, when a rule can name that and nothing beside it: `*`
    /// stands for anything there, and the others end the rule.
    fn exact(&self) -> Option<&str> {
        let c = self.input["command"].as_str()?;
        let plain = |c: char| !c.is_control() && !matches!(c, '*' | '(' | ')' | ',' | ':' | '\\');
        (!c.is_empty() && c.trim() == c && c.chars().all(plain)).then_some(c)
    }

    /// How Claude Code is told that this is allowed.
    fn rule(&self) -> String {
        match self.exact() {
            Some(c) => format!("{}({c})", self.tool),
            None => self.tool.clone(),
        }
    }

    /// What the user allows with it, where that is more than this one thing.
    fn once(&self) -> String {
        match self.exact() {
            Some(_) => "Allow".into(),
            None => format!("Allow {} for this message", self.tool),
        }
    }

    fn title(&self) -> String {
        title(&self.tool, &self.input)
    }

    fn call(&self) -> Value {
        tool_call(&self.id, &self.tool, &self.input)
    }
}

/// The lines of a run, as updates of a session.
struct Told {
    dialect: OutputDialect,
    /// Before every id, as each run counts from the start.
    run: String,
    /// The message that comes in pieces, and all that did.
    now: String,
    streamed: HashSet<String>,
    /// The calls that are shown, with the changes shown for them.
    calls: HashMap<String, Vec<Value>>,
    denied: Vec<Denied>,
    planned: bool,
    /// Why it ended early.
    problem: Option<String>,
    session: Option<String>,
}

fn chunk(kind: &str, message: &str, text: &str) -> Value {
    json!({"sessionUpdate": kind, "messageId": message, "content": {"type": "text", "text": text}})
}

fn says(text: &str) -> Value {
    json!({"type": "content", "content": {"type": "text", "text": text}})
}

/// The one thing in its input that says what a tool is used on.
fn title(tool: &str, i: &Value) -> String {
    let main = [
        "command",
        "file_path",
        "notebook_path",
        "pattern",
        "path",
        "url",
        "query",
        "description",
        "skill",
    ];
    let on = main.iter().find_map(|k| i[*k].as_str());
    let on = on.and_then(|t| t.lines().find(|l| !l.trim().is_empty()));
    match (tool, on) {
        ("Bash" | "PowerShell", Some(on)) => on.to_owned(),
        (_, Some(on)) => format!("{tool} {on}"),
        _ => tool.to_owned(),
    }
}

fn tool_call(id: &str, tool: &str, i: &Value) -> Value {
    let kind = match tool {
        "Read" | "NotebookRead" => "read",
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => "edit",
        "Bash" | "PowerShell" => "execute",
        "Grep" | "Glob" | "LS" | "ToolSearch" => "search",
        "WebFetch" | "WebSearch" => "fetch",
        _ => "other",
    };
    let mut v = json!({"toolCallId": id, "title": title(tool, i), "kind": kind,
        "status": "in_progress"});
    let path = i["file_path"].as_str().or(i["notebook_path"].as_str());
    if let Some(p) = path {
        v["locations"] = json!([{"path": p}]);
    }
    if i["command"].is_string() {
        v["rawInput"] = json!({"command": i["command"]});
    }
    let diff = |old: &Value, new: &Value| json!({"type": "diff", "path": path, "oldText": old, "newText": new});
    let diffs: Vec<Value> = match tool {
        "Edit" => vec![diff(&i["old_string"], &i["new_string"])],
        "Write" => vec![diff(&Value::Null, &i["content"])],
        "MultiEdit" => i["edits"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| diff(&e["old_string"], &e["new_string"]))
            .collect(),
        _ => Vec::new(),
    };
    if !diffs.is_empty() {
        v["content"] = json!(diffs);
    }
    v
}

impl Told {
    fn new(dialect: OutputDialect, run: String) -> Self {
        Self {
            dialect,
            run,
            now: String::new(),
            streamed: HashSet::new(),
            calls: HashMap::new(),
            denied: Vec::new(),
            planned: false,
            problem: None,
            session: None,
        }
    }

    fn line(&mut self, l: &AgentLine) -> Vec<Value> {
        match (self.dialect, &l.json) {
            (OutputDialect::ClaudeStreamJson, Some(v)) => self.claude(v),
            (OutputDialect::CodexJsonl, Some(v)) => self.codex(v),
            (OutputDialect::Text | OutputDialect::GenericJsonl, _) => {
                let text = format!("{}\n", plain(&l.raw));
                vec![chunk("agent_message_chunk", &self.run, &text)]
            }
            _ => Vec::new(),
        }
    }

    /// Why the run failed, if it did.
    fn why(&self, out: &AgentOutcome) -> Option<String> {
        if out.timed_out {
            return Some("it took too long".into());
        }
        if out.exit_code == Some(0) {
            // Codex tells of what it got over as well.
            let is_claude = self.dialect == OutputDialect::ClaudeStreamJson;
            return self.problem.clone().filter(|_| is_claude);
        }
        let last = || {
            let mut lines = out.stderr_tail.lines().rev();
            let l = lines.find(|l| !l.trim().is_empty())?;
            Some(cut(plain(l).trim(), 1000).into_owned())
        };
        let code = out.exit_code.map_or("?".into(), |c| c.to_string());
        let why = self.problem.clone().or_else(last);
        Some(why.unwrap_or_else(|| format!("it ended with code {code}")))
    }

    fn began(&mut self, id: &Value, out: &mut Vec<Value>) {
        if let Some(id) = id.as_str().filter(|i| crate::valid_session(i))
            && self.session.as_deref() != Some(id)
        {
            self.session = Some(id.to_owned());
            out.push(json!({"sessionUpdate": "session_info_update",
                "_meta": {"octopus": {"session": id}}}));
        }
    }

    fn claude(&mut self, v: &Value) -> Vec<Value> {
        let mut out = Vec::new();
        // What a helper of its own does is in the call that started it.
        if v["parent_tool_use_id"].is_string() {
            return out;
        }
        match v["type"].as_str() {
            Some("system") if v["subtype"] == "init" => {
                self.began(&v["session_id"], &mut out);
                let all = v["slash_commands"].as_array().into_iter().flatten();
                let all: Vec<Value> = all.map(|c| json!({"name": c, "description": ""})).collect();
                if !all.is_empty() {
                    out.push(json!({"sessionUpdate": "available_commands_update",
                        "availableCommands": all}));
                }
            }
            Some("stream_event") => self.piece(&v["event"], &mut out),
            Some("assistant") => self.answer(&v["message"], &mut out),
            Some("user") => {
                for b in v["message"]["content"].as_array().into_iter().flatten() {
                    if b["type"] == "tool_result" {
                        out.extend(self.result(b));
                    }
                }
            }
            Some("result") => {
                for d in v["permission_denials"].as_array().into_iter().flatten() {
                    let Some(tool) = d["tool_name"].as_str() else {
                        continue;
                    };
                    let d = Denied {
                        id: d["tool_use_id"].as_str().unwrap_or("denied").to_owned(),
                        tool: tool.to_owned(),
                        input: d["tool_input"].clone(),
                    };
                    let known = self.denied.iter().any(|x| x.rule() == d.rule());
                    if !known && !matches!(tool, "ExitPlanMode" | "AskUserQuestion") {
                        self.denied.push(d);
                    }
                }
                if v["is_error"] == true {
                    let why = v["result"].as_str().filter(|t| !t.is_empty());
                    let why = why.or_else(|| v["errors"][0].as_str());
                    let why = why.unwrap_or("it stopped before it was done");
                    self.problem = Some(cut(why, 1000).into_owned());
                }
                let sizes = v["modelUsage"].as_object().into_iter().flatten();
                let size = sizes.filter_map(|(_, m)| m["contextWindow"].as_u64()).max();
                if let Some(size) = size {
                    out.push(json!({"sessionUpdate": "usage_update", "size": size}));
                }
            }
            _ => {}
        }
        out
    }

    /// A piece of an answer that is being written.
    fn piece(&mut self, e: &Value, out: &mut Vec<Value>) {
        match e["type"].as_str() {
            Some("message_start") => {
                self.now = e["message"]["id"].as_str().unwrap_or_default().to_owned();
            }
            Some("content_block_delta") => {
                let d = &e["delta"];
                let (kind, text) = match d["type"].as_str() {
                    Some("text_delta") => ("agent_message_chunk", &d["text"]),
                    Some("thinking_delta") => ("agent_thought_chunk", &d["thinking"]),
                    _ => return,
                };
                if let Some(t) = text.as_str().filter(|t| !t.is_empty()) {
                    self.streamed.insert(self.now.clone());
                    let of = format!("{}{}:{}", self.run, self.now, e["index"]);
                    out.push(chunk(kind, &of, t));
                }
            }
            _ => {}
        }
    }

    fn answer(&mut self, m: &Value, out: &mut Vec<Value>) {
        // What went wrong is in the result as well.
        if m["model"] == "<synthetic>" {
            return;
        }
        let id = m["id"].as_str().unwrap_or_default();
        let whole = !self.streamed.contains(id);
        for b in m["content"].as_array().into_iter().flatten() {
            match b["type"].as_str() {
                Some("text") if whole => {
                    let t = b["text"].as_str().unwrap_or_default();
                    out.push(chunk(
                        "agent_message_chunk",
                        &format!("{}{id}", self.run),
                        t,
                    ));
                }
                Some("thinking") if whole => {
                    let t = b["thinking"].as_str().unwrap_or_default();
                    out.push(chunk(
                        "agent_thought_chunk",
                        &format!("{}{id}", self.run),
                        t,
                    ));
                }
                Some("tool_use") => self.uses(b, out),
                _ => {}
            }
        }
        let u = &m["usage"];
        let used: u64 = [
            "input_tokens",
            "cache_read_input_tokens",
            "cache_creation_input_tokens",
        ]
        .iter()
        .filter_map(|k| u[*k].as_u64())
        .sum();
        if used > 0 {
            out.push(json!({"sessionUpdate": "usage_update", "used": used}));
        }
    }

    fn uses(&mut self, b: &Value, out: &mut Vec<Value>) {
        let (tool, i) = (b["name"].as_str().unwrap_or("Tool"), &b["input"]);
        let id = b["id"].as_str().unwrap_or_default();
        match tool {
            "TodoWrite" => {
                let steps = i["todos"].as_array().into_iter().flatten();
                let steps: Vec<Value> = steps
                    .map(|t| json!({"content": t["content"], "status": t["status"]}))
                    .collect();
                out.push(json!({"sessionUpdate": "plan", "entries": steps}));
            }
            "ExitPlanMode" => {
                self.planned = true;
                if let Some(p) = i["plan"].as_str() {
                    out.push(chunk(
                        "agent_message_chunk",
                        &format!("{}{id}", self.run),
                        p,
                    ));
                }
            }
            _ => {
                let mut c = tool_call(&format!("{}{id}", self.run), tool, i);
                c["sessionUpdate"] = json!("tool_call");
                let diffs = c["content"].as_array().cloned().unwrap_or_default();
                self.calls.insert(id.to_owned(), diffs);
                out.push(c);
            }
        }
    }

    fn result(&mut self, b: &Value) -> Option<Value> {
        let id = b["tool_use_id"].as_str().unwrap_or_default();
        let mut shown = self.calls.remove(id)?;
        let failed = b["is_error"] == true;
        let text = match &b["content"] {
            Value::String(s) => s.clone(),
            Value::Array(a) => a
                .iter()
                .filter_map(|c| c["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        };
        // A change speaks for itself, unless it went wrong.
        if (shown.is_empty() || failed) && !text.is_empty() {
            shown.push(says(&text));
        }
        Some(
            json!({"sessionUpdate": "tool_call_update", "content": shown,
            "toolCallId": format!("{}{id}", self.run),
            "status": if failed { "failed" } else { "completed" }}),
        )
    }

    fn codex(&mut self, v: &Value) -> Vec<Value> {
        let mut out = Vec::new();
        match v["type"].as_str() {
            Some("thread.started") => self.began(&v["thread_id"], &mut out),
            Some("turn.failed") => {
                let why = v["error"]["message"].as_str().unwrap_or("it failed");
                self.problem = Some(cut(why, 1000).into_owned());
            }
            Some("error") => {
                let why = v["message"].as_str().unwrap_or("it failed");
                self.problem = Some(cut(why, 1000).into_owned());
            }
            Some(when @ ("item.started" | "item.updated" | "item.completed")) => {
                self.item(&v["item"], when, &mut out);
            }
            _ => {}
        }
        out
    }

    fn item(&self, i: &Value, when: &str, out: &mut Vec<Value>) {
        let id = format!("{}{}", self.run, i["id"].as_str().unwrap_or_default());
        let done = when == "item.completed";
        let status = match (i["status"].as_str(), done) {
            (Some("failed" | "declined"), _) => "failed",
            (_, true) => "completed",
            _ => "in_progress",
        };
        let call = |title: String, kind: &str| {
            json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": title,
                "kind": kind, "status": status})
        };
        match i["type"].as_str() {
            Some("agent_message") if done => {
                let t = i["text"].as_str().unwrap_or_default();
                out.push(chunk("agent_message_chunk", &id, t));
            }
            Some("reasoning") if done => {
                let t = i["text"].as_str().unwrap_or_default();
                out.push(chunk("agent_thought_chunk", &id, t));
            }
            Some("command_execution") => {
                let c = i["command"].as_str().unwrap_or_default();
                let mut v = call(c.to_owned(), "execute");
                v["rawInput"] = json!({"command": c});
                if let Some(o) = i["aggregated_output"].as_str().filter(|o| !o.is_empty()) {
                    v["content"] = json!([says(o)]);
                }
                out.push(v);
            }
            Some("file_change") => {
                let all = i["changes"].as_array().into_iter().flatten();
                let paths: Vec<&str> = all.filter_map(|c| c["path"].as_str()).collect();
                let mut v = call(format!("Edit {}", paths.join(", ")), "edit");
                let at: Vec<Value> = paths.iter().map(|p| json!({"path": p})).collect();
                v["locations"] = json!(at);
                out.push(v);
            }
            Some("mcp_tool_call") => {
                let word = |k: &str| i[k].as_str().unwrap_or_default().to_owned();
                out.push(call(
                    format!("{} {}", word("server"), word("tool")),
                    "other",
                ));
            }
            Some("web_search") => {
                let q = i["query"].as_str().unwrap_or_default();
                out.push(call(format!("Search the web: {q}"), "fetch"));
            }
            Some("todo_list") => {
                let steps = i["items"].as_array().into_iter().flatten();
                let steps: Vec<Value> = steps
                    .map(|t| {
                        let s = if t["completed"] == true {
                            "completed"
                        } else {
                            "pending"
                        };
                        json!({"content": t["text"], "status": s})
                    })
                    .collect();
                out.push(json!({"sessionUpdate": "plan", "entries": steps}));
            }
            _ => {}
        }
    }
}

/// A line without the colours of a terminal.
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            if it.next_if_eq(&'[').is_some() {
                // Up to the letter that ends it.
                for x in it.by_ref() {
                    if ('@'..='~').contains(&x) {
                        break;
                    }
                }
            }
        } else if c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(dialect: OutputDialect, lines: &[Value]) -> (Told, Vec<Value>) {
        let mut t = Told::new(dialect, "7-1-".into());
        let mut out = Vec::new();
        for l in lines {
            out.extend(t.line(&AgentLine {
                raw: l.to_string(),
                json: Some(l.clone()),
            }));
        }
        (t, out)
    }

    fn ended(code: i32, stderr: &str) -> AgentOutcome {
        AgentOutcome {
            exit_code: Some(code),
            timed_out: false,
            final_text: String::new(),
            usage: octopus_contracts::Usage::default(),
            stderr_tail: stderr.into(),
            session: None,
        }
    }

    #[test]
    fn claude_is_told_as_it_writes_and_nothing_twice() {
        let (t, all) = told(
            OutputDialect::ClaudeStreamJson,
            &[
                json!({"type": "system", "subtype": "init", "session_id": "11111111-aaaa",
                       "slash_commands": ["review"]}),
                json!({"type": "stream_event", "event": {"type": "message_start", "message": {"id": "m1"}}}),
                json!({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0,
                       "delta": {"type": "text_delta", "text": "Hel"}}}),
                json!({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0,
                       "delta": {"type": "text_delta", "text": "lo"}}}),
                json!({"type": "assistant", "message": {"id": "m1", "content": [
                    {"type": "text", "text": "Hello"},
                    {"type": "tool_use", "id": "t1", "name": "Edit", "input":
                        {"file_path": "/a/b.txt", "old_string": "x", "new_string": "y"}}],
                    "usage": {"input_tokens": 3, "cache_read_input_tokens": 4}}}),
                json!({"type": "assistant", "parent_tool_use_id": "t9", "message": {"id": "h",
                    "content": [{"type": "text", "text": "a helper"}]}}),
                json!({"type": "user", "message": {"content": [
                    {"type": "tool_result", "tool_use_id": "t1", "content": "done"}]}}),
                json!({"type": "result", "is_error": false, "permission_denials": [
                    {"tool_name": "Bash", "tool_use_id": "t2", "tool_input": {"command": "npm test"}},
                    {"tool_name": "Bash", "tool_use_id": "t3", "tool_input": {"command": "npm test"}}],
                    "modelUsage": {"x": {"contextWindow": 200_000}}}),
            ],
        );
        let texts: Vec<_> = all
            .iter()
            .filter(|u| u["sessionUpdate"] == "agent_message_chunk")
            .map(|u| u["content"]["text"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(texts, ["Hel", "lo"]);
        assert_eq!(all[0]["_meta"]["octopus"]["session"], "11111111-aaaa");
        let edit = all.iter().find(|u| u["sessionUpdate"] == "tool_call");
        let edit = edit.expect("an edit");
        assert_eq!(edit["toolCallId"], "7-1-t1");
        assert_eq!(edit["content"][0]["newText"], "y");
        let over = all
            .iter()
            .find(|u| u["sessionUpdate"] == "tool_call_update");
        assert_eq!(over.expect("its end")["status"], "completed");
        assert_eq!(t.denied.len(), 1, "one question for the same command");
        assert_eq!(t.denied[0].rule(), "Bash(npm test)");
        assert_eq!(t.why(&ended(0, "")), None);
    }

    #[test]
    fn a_command_is_allowed_as_it_is_and_never_as_a_pattern() {
        let of = |c: &str| Denied {
            id: "t".into(),
            tool: "Bash".into(),
            input: json!({"command": c}),
        };
        assert_eq!(of("npm test").rule(), "Bash(npm test)");
        assert_eq!(of("npm test").once(), "Allow");
        for c in ["rm *", "x), Bash(y", "a, b", "git:x", "a\nb", " a", ""] {
            assert_eq!(of(c).rule(), "Bash", "{c}");
            assert_eq!(of(c).once(), "Allow Bash for this message", "{c}");
        }
    }

    #[test]
    fn a_plan_is_shown_and_asked_about() {
        let (t, all) = told(
            OutputDialect::ClaudeStreamJson,
            &[
                json!({"type": "assistant", "message": {"id": "m", "content": [
                    {"type": "tool_use", "id": "t", "name": "ExitPlanMode",
                     "input": {"plan": "1. Do it"}}]}}),
                json!({"type": "result", "permission_denials": [
                    {"tool_name": "ExitPlanMode", "tool_use_id": "t", "tool_input": {}}]}),
            ],
        );
        assert!(t.planned && t.denied.is_empty());
        assert_eq!(all[0]["content"]["text"], "1. Do it");
    }

    #[test]
    fn codex_is_told_with_ids_of_its_run() {
        let item = |when: &str, i: Value| json!({"type": when, "item": i});
        let (t, all) = told(
            OutputDialect::CodexJsonl,
            &[
                json!({"type": "thread.started", "thread_id": "0199a213-81c0"}),
                item(
                    "item.started",
                    json!({"id": "item_0", "type": "command_execution",
                    "command": "ls", "status": "in_progress"}),
                ),
                item(
                    "item.completed",
                    json!({"id": "item_0", "type": "command_execution",
                    "command": "ls", "aggregated_output": "a", "exit_code": 0, "status": "completed"}),
                ),
                item(
                    "item.completed",
                    json!({"id": "item_1", "type": "file_change",
                    "changes": [{"path": "a.txt", "kind": "update"}], "status": "completed"}),
                ),
                item(
                    "item.completed",
                    json!({"id": "item_2", "type": "agent_message", "text": "Done"}),
                ),
                json!({"type": "error", "message": "Reconnecting... 1/5"}),
            ],
        );
        assert_eq!(all[1]["toolCallId"], "7-1-item_0");
        assert_eq!(all[2]["status"], "completed");
        assert_eq!(all[2]["content"][0]["content"]["text"], "a");
        assert_eq!(all[3]["locations"][0]["path"], "a.txt");
        assert_eq!(all[4]["content"]["text"], "Done");
        assert_eq!(t.why(&ended(0, "")), None, "it got over that");
        assert_eq!(t.why(&ended(1, "")).as_deref(), Some("Reconnecting... 1/5"));
    }

    #[test]
    fn why_it_failed_and_whether_to_sign_in() {
        let (t, _) = told(
            OutputDialect::ClaudeStreamJson,
            &[json!({"type": "result", "is_error": true,
                     "result": "Not logged in · Please run /login"})],
        );
        let why = t.why(&ended(1, "")).expect("why");
        assert!(signed_out(&why), "{why}");
        let t = Told::new(OutputDialect::Text, String::new());
        let why = t.why(&ended(2, "a\n\u{1b}[31mno key\u{1b}[0m\n\n"));
        assert_eq!(why.as_deref(), Some("no key"));
        assert!(!signed_out("no key"));
    }

    #[test]
    fn what_was_said_makes_room_for_the_message() {
        assert_eq!(with_said("", "go").expect("short"), "go");
        let all = with_said(&"ä".repeat(LINE), "go").expect("cut");
        assert!(all.len() <= LINE + 100 && all.ends_with("go"));
        assert!(with_said("", &"x".repeat(LINE + 1)).is_err());
    }

    #[test]
    fn a_message_names_its_files_and_gives_its_pictures() {
        let p = json!({"prompt": [{"type": "text", "text": "see @a.rs"},
            {"type": "resource_link", "name": "a.rs"}, {"type": "resource_link", "name": "b.rs"},
            {"type": "image", "mimeType": "image/png", "data": "aGk="}]});
        let (text, pictures) = message(&p);
        assert_eq!(text, "see @a.rs\n\nFiles: b.rs");
        assert!(beside(&p).is_empty(), "they are in its folder");
        let kept = std::env::temp_dir().join("c1").join("x.csv");
        let p = json!({"prompt": [{"type": "resource_link", "name": kept}]});
        assert_eq!(beside(&p), [kept.parent().expect("folder")]);
        assert_eq!(from_base64("aGk="), Some(b"hi".to_vec()));
        let kept = Pictures::keep(OutputDialect::CodexJsonl, pictures.clone()).expect("files");
        let mut extra = Extra::default();
        kept.give("x", &mut extra);
        let file = extra.args[0].strip_prefix("--image=").expect("a file");
        assert_eq!(std::fs::read(file).expect("read"), b"hi");
        let file = file.to_owned();
        drop(kept);
        assert!(!Path::new(&file).exists());
        let kept = Pictures::keep(OutputDialect::ClaudeStreamJson, pictures).expect("said");
        let mut extra = Extra::default();
        kept.give("x", &mut extra);
        let m: Value = serde_json::from_str(&extra.stdin.expect("stdin")).expect("JSON");
        assert_eq!(m["message"]["content"][1]["source"]["data"], "aGk=");
    }

    #[test]
    fn the_models_codex_lists_are_offered() {
        let v = json!({"models": [
            {"slug": "gpt-x", "display_name": "GPT-X", "visibility": "list",
             "supported_reasoning_levels": [{"effort": "low"}, {"effort": "ultra"}]},
            {"slug": "hidden", "visibility": "hide"}, {"slug": "-x", "visibility": "list"}]});
        let all = catalogue(v.to_string().as_bytes());
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].id.as_str(), all[0].efforts.len()), ("gpt-x", 2));
        assert!(catalogue(b"no").is_empty());
    }
}
