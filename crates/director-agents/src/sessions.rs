//! Universal session import and resume (§58, §142): find the sessions other
//! harnesses left on disk, read what is accessible, and continue them with
//! the original harness and model.
//!
//! What is read: the native id, model, harness version, project folder, git
//! branch, title, timestamps, the visible messages, tool calls and the
//! files they touched. What is never read or kept: credentials, account
//! routing, encrypted reasoning, the vendor's own system prompt.
//!
//! Continuation prefers the harness's own resume with the original model.
//! When that is impossible Director says why, keeps the original, and
//! offers a continuation rebuilt from the transcript, labelled
//! reconstructed, on a model the user picks. It never substitutes one.

use std::collections::BTreeSet;
use std::io::BufRead;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::detect::locate;
use crate::registry::find as find_agent;

/// Longest tool input or output kept per call.
pub(crate) const MAX_TOOL_TEXT: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Harness {
    ClaudeCode,
    Codex,
    Gemini,
}

impl Harness {
    pub const ALL: [Self; 3] = [Self::ClaudeCode, Self::Codex, Self::Gemini];

    /// The prefix in a session ref, `claude:<id>`.
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Gemini => "Gemini CLI",
        }
    }

    /// The agent registry id of the CLI that owns these sessions.
    pub const fn agent_id(self) -> &'static str {
        self.prefix()
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "claude" | "claude-code" | "claude_code" => Some(Self::ClaudeCode),
            "codex" => Some(Self::Codex),
            "gemini" => Some(Self::Gemini),
            _ => None,
        }
    }

    /// Where this harness keeps its sessions.
    pub fn root(self) -> Option<PathBuf> {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .filter(|h| !h.is_empty())
            .map(PathBuf::from);
        if self == Self::Gemini {
            // Its variable names the folder that `.gemini` is in.
            return std::env::var_os("GEMINI_CLI_HOME")
                .filter(|h| !h.is_empty())
                .map(PathBuf::from)
                .or(home)
                .map(|d| self.root_in(&d.join(".gemini")));
        }
        let (var, usual) = match self {
            Self::ClaudeCode => ("CLAUDE_CONFIG_DIR", ".claude"),
            _ => ("CODEX_HOME", ".codex"),
        };
        std::env::var_os(var)
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .or_else(|| home.map(|h| h.join(usual)))
            .map(|d| self.root_in(&d))
    }

    /// The same, below its configuration folder `dir`.
    pub fn root_in(self, dir: &Path) -> PathBuf {
        dir.join(match self {
            Self::ClaudeCode => "projects",
            Self::Codex => "sessions",
            Self::Gemini => "tmp",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
    /// A tool call by the assistant.
    Tool,
    /// What a tool returned.
    ToolResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub role: Role,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub harness: Option<Harness>,
    pub native_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_branch: Option<String>,
    /// The model of the last assistant turn: what continuation must keep.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    pub messages: usize,
    /// The session whose agent started this one, for a part of its work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// What that agent called it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The native session file.
    pub path: PathBuf,
}

impl Summary {
    /// `claude:<id>`, and `claude:<id of its parent>/<id>` for a subagent.
    pub fn reference(&self) -> String {
        let h = self.harness.map_or("?", Harness::prefix);
        match &self.parent {
            Some(p) => format!("{h}:{p}/{}", self.native_id),
            None => format!("{h}:{}", self.native_id),
        }
    }
}

/// A session as Director keeps it after import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub summary: Summary,
    pub turns: Vec<Turn>,
    /// Files the session's tools read or changed.
    pub files: Vec<String>,
}

/// A native id is a file name in Director's store, so only ids that cannot
/// climb out of a folder are accepted.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub(crate) fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let cut = (0..=max)
        .rev()
        .find(|i| s.is_char_boundary(*i))
        .unwrap_or(0);
    format!("{}… [{} more bytes]", &s[..cut], s.len() - cut)
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(|i| i["text"].as_str().or_else(|| i.as_str()).map(str::to_owned))
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub(crate) fn note_files(input: &Value, files: &mut BTreeSet<String>) {
    for k in ["file_path", "path", "notebook_path"] {
        if let Some(p) = input[k].as_str() {
            files.insert(p.to_owned());
        }
    }
    // Codex patches name their files inside the patch text.
    let patch = input
        .as_str()
        .or_else(|| input["input"].as_str())
        .unwrap_or("");
    for line in patch.lines() {
        for marker in ["*** Update File: ", "*** Add File: ", "*** Delete File: "] {
            if let Some(p) = line.strip_prefix(marker) {
                files.insert(p.trim().to_owned());
            }
        }
    }
}

/// The messages among `turns`.
pub(crate) fn count(turns: &[Turn]) -> usize {
    let said = |t: &&Turn| matches!(t.role, Role::User | Role::Assistant);
    turns.iter().filter(said).count()
}

pub(crate) fn title_from(turns: &[Turn]) -> Option<String> {
    turns
        .iter()
        .find(|t| t.role == Role::User && !t.text.trim().is_empty())
        .map(|t| {
            let line = t.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
            clip(line.trim(), 80)
        })
}

/// Reads a Claude Code session file.
pub fn parse_claude(path: &Path, lines: impl Iterator<Item = String>) -> Session {
    claude_lines(path, lines, false)
}

/// `sub`: a subagent's own file, where every line is beside the main one.
fn claude_lines(path: &Path, lines: impl Iterator<Item = String>, sub: bool) -> Session {
    let mut s = Summary {
        harness: Some(Harness::ClaudeCode),
        path: path.to_owned(),
        native_id: path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        ..Summary::default()
    };
    let mut turns = Vec::new();
    let mut files = BTreeSet::new();
    let mut custom_title = None;
    for line in lines {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let at = v["timestamp"].as_str().map(str::to_owned);
        if let Some(t) = &at {
            s.started_at.get_or_insert_with(|| t.clone());
            s.updated_at = Some(t.clone());
        }
        if let Some(id) = v["sessionId"].as_str().filter(|i| valid_id(i)) {
            if sub {
                s.parent = Some(id.to_owned());
            } else {
                s.native_id = id.to_owned();
            }
        }
        match v["type"].as_str() {
            Some("custom-title") => custom_title = v["customTitle"].as_str().map(str::to_owned),
            Some("summary") => {
                if custom_title.is_none() {
                    custom_title = v["summary"].as_str().map(str::to_owned);
                }
            }
            Some(kind @ ("user" | "assistant")) => {
                // Subagent turns and the harness's own notes are not the
                // conversation.
                if (!sub && v["isSidechain"].as_bool() == Some(true))
                    || v["isMeta"].as_bool() == Some(true)
                {
                    continue;
                }
                if let Some(c) = v["cwd"].as_str() {
                    s.cwd = Some(PathBuf::from(c));
                }
                if let Some(b) = v["gitBranch"].as_str().filter(|b| !b.is_empty()) {
                    s.git_branch = Some(b.to_owned());
                }
                if let Some(ver) = v["version"].as_str() {
                    s.harness_version = Some(ver.to_owned());
                }
                let msg = &v["message"];
                if kind == "assistant"
                    && let Some(m) = msg["model"].as_str().filter(|m| !m.starts_with('<'))
                {
                    s.model = Some(m.to_owned());
                }
                let role = if kind == "user" {
                    Role::User
                } else {
                    Role::Assistant
                };
                match &msg["content"] {
                    Value::String(t) => turns.push(Turn {
                        role,
                        text: t.clone(),
                        tool: None,
                        at: at.clone(),
                    }),
                    Value::Array(blocks) => {
                        for b in blocks {
                            match b["type"].as_str() {
                                Some("text") => turns.push(Turn {
                                    role,
                                    text: b["text"].as_str().unwrap_or("").to_owned(),
                                    tool: None,
                                    at: at.clone(),
                                }),
                                Some("tool_use") => {
                                    note_files(&b["input"], &mut files);
                                    turns.push(Turn {
                                        role: Role::Tool,
                                        text: clip(&b["input"].to_string(), MAX_TOOL_TEXT),
                                        tool: b["name"].as_str().map(str::to_owned),
                                        at: at.clone(),
                                    });
                                }
                                Some("tool_result") => turns.push(Turn {
                                    role: Role::ToolResult,
                                    text: clip(&text_of(&b["content"]), MAX_TOOL_TEXT),
                                    tool: None,
                                    at: at.clone(),
                                }),
                                // Thinking, images and anything new are not
                                // carried over.
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            // Request records, routing, credentials, costs and file
            // backups are never read.
            _ => {}
        }
    }
    s.messages = count(&turns);
    s.title = custom_title.or_else(|| title_from(&turns));
    Session {
        summary: s,
        turns,
        files: files.into_iter().collect(),
    }
}

/// Codex wraps its own context in tags; those are not the user's words.
fn codex_context(text: &str) -> bool {
    let t = text.trim_start();
    [
        "<environment_context>",
        "<user_instructions>",
        "<permissions",
        "# AGENTS.md",
    ]
    .iter()
    .any(|p| t.starts_with(p))
}

/// Reads a Codex rollout file.
pub fn parse_codex(path: &Path, lines: impl Iterator<Item = String>) -> Session {
    let mut s = Summary {
        harness: Some(Harness::Codex),
        path: path.to_owned(),
        ..Summary::default()
    };
    let mut turns = Vec::new();
    let mut files = BTreeSet::new();
    for line in lines {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let at = v["timestamp"].as_str().map(str::to_owned);
        if let Some(t) = &at {
            s.started_at.get_or_insert_with(|| t.clone());
            s.updated_at = Some(t.clone());
        }
        let p = &v["payload"];
        match v["type"].as_str() {
            Some("session_meta") => {
                if let Some(id) = p["id"].as_str().filter(|i| valid_id(i)) {
                    s.native_id = id.to_owned();
                }
                s.cwd = p["cwd"].as_str().map(PathBuf::from).or(s.cwd.take());
                s.harness_version = p["cli_version"].as_str().map(str::to_owned);
                s.provider = p["model_provider"].as_str().map(str::to_owned);
                let by = &p["source"]["subagent"]["thread_spawn"];
                s.parent = by["parent_thread_id"].as_str().map(str::to_owned);
                s.agent = by["agent_nickname"]
                    .as_str()
                    .or(by["agent_role"].as_str())
                    .map(str::to_owned);
            }
            Some("turn_context") => {
                if let Some(m) = p["model"].as_str() {
                    s.model = Some(m.to_owned());
                }
                if let Some(e) = p["effort"].as_str() {
                    s.reasoning = Some(e.to_owned());
                }
                if let Some(c) = p["cwd"].as_str() {
                    s.cwd = Some(PathBuf::from(c));
                }
            }
            Some("response_item") => match p["type"].as_str() {
                Some("message") => {
                    let role = match p["role"].as_str() {
                        Some("user") => Role::User,
                        Some("assistant") => Role::Assistant,
                        // Developer and system messages are the harness's.
                        _ => continue,
                    };
                    let text = text_of(&p["content"]);
                    if role == Role::User && codex_context(&text) {
                        continue;
                    }
                    turns.push(Turn {
                        role,
                        text,
                        tool: None,
                        at,
                    });
                }
                Some(kind @ ("function_call" | "custom_tool_call")) => {
                    let input = if kind == "function_call" {
                        p["arguments"].clone()
                    } else {
                        p["input"].clone()
                    };
                    let parsed = input
                        .as_str()
                        .and_then(|a| serde_json::from_str::<Value>(a).ok())
                        .unwrap_or_else(|| input.clone());
                    note_files(&parsed, &mut files);
                    turns.push(Turn {
                        role: Role::Tool,
                        text: clip(&text_of(&input), MAX_TOOL_TEXT),
                        tool: p["name"].as_str().map(str::to_owned),
                        at,
                    });
                }
                Some("function_call_output" | "custom_tool_call_output") => turns.push(Turn {
                    role: Role::ToolResult,
                    text: clip(&text_of(&p["output"]), MAX_TOOL_TEXT),
                    tool: None,
                    at,
                }),
                // Encrypted reasoning and tool lists are not carried over.
                _ => {}
            },
            _ => {}
        }
    }
    if s.native_id.is_empty()
        && let Some(stem) = path.file_stem().map(|n| n.to_string_lossy().into_owned())
    {
        // rollout-<date>-<uuid>: the uuid is the last five dash groups.
        let parts: Vec<_> = stem.split('-').collect();
        if parts.len() > 5 {
            s.native_id = parts[parts.len() - 5..].join("-");
        }
    }
    s.messages = count(&turns);
    s.title = title_from(&turns);
    Session {
        summary: s,
        turns,
        files: files.into_iter().collect(),
    }
}

pub fn read_session(harness: Harness, path: &Path) -> std::io::Result<Session> {
    if harness == Harness::Gemini {
        return Ok(crate::gemini::parse(path, &std::fs::read_to_string(path)?));
    }
    let f = std::fs::File::open(path)?;
    let lines = std::io::BufReader::new(f).lines().map_while(Result::ok);
    Ok(match harness {
        Harness::ClaudeCode => parse_claude(path, lines),
        _ => parse_codex(path, lines),
    })
}

/// The files of the agents that the session in `file` started. Codex keeps
/// them among all others, so only [`subagents`] finds those.
pub(crate) fn subagent_files(harness: Harness, file: &Path) -> Vec<PathBuf> {
    let dir = match harness {
        Harness::ClaudeCode => file.with_extension("").join("subagents"),
        Harness::Gemini => {
            // Named by the whole id, of which the file has the beginning.
            let short = file
                .file_stem()
                .and_then(|n| n.to_str()?.rsplit('-').next().map(str::to_owned));
            let (Some(short), Some(up)) = (short.filter(|s| s.len() >= 8), file.parent()) else {
                return Vec::new();
            };
            let its = std::fs::read_dir(up)
                .into_iter()
                .flatten()
                .flatten()
                .find(|e| e.file_name().to_string_lossy().starts_with(&short) && e.path().is_dir());
            match its {
                Some(d) => d.path(),
                None => return Vec::new(),
            }
        }
        Harness::Codex => return Vec::new(),
    };
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    v.sort();
    v
}

/// The agents that the agent of `s` started, oldest first.
pub fn subagents(s: &Session) -> Vec<Session> {
    let m = &s.summary;
    let mut out: Vec<Session> = match m.harness {
        Some(h @ Harness::ClaudeCode) => subagent_files(h, &m.path)
            .into_iter()
            .filter_map(|p| {
                let f = std::fs::File::open(&p).ok()?;
                let lines = std::io::BufReader::new(f).lines().map_while(Result::ok);
                let mut x = claude_lines(&p, lines, true);
                x.summary.parent = Some(m.native_id.clone());
                // Beside it, where this version of Claude Code writes one.
                let about = std::fs::read(p.with_extension("meta.json")).unwrap_or_default();
                let about: Value = serde_json::from_slice(&about).unwrap_or_default();
                x.summary.agent = about["agentType"].as_str().map(str::to_owned);
                if let Some(d) = about["description"].as_str() {
                    x.summary.title = Some(d.to_owned());
                }
                Some(x)
            })
            .collect(),
        Some(h @ Harness::Gemini) => subagent_files(h, &m.path)
            .into_iter()
            .filter_map(|p| read_session(h, &p).ok())
            .map(|mut x| {
                x.summary.parent = Some(m.native_id.clone());
                x
            })
            .collect(),
        Some(h @ Harness::Codex) => {
            // In the folders of the days since, `sessions/yyyy/mm/dd`.
            let Some(day) = m.path.parent() else {
                return Vec::new();
            };
            let Some(root) = day.ancestors().nth(3) else {
                return Vec::new();
            };
            session_files(h, root)
                .into_iter()
                .filter(|p| {
                    p.parent() >= Some(day) && p != &m.path && codex_parent(p, &m.native_id)
                })
                .filter_map(|p| read_session(h, &p).ok())
                .collect()
        }
        None => Vec::new(),
    };
    out.retain(|x| x.summary.messages > 0 && valid_id(&x.summary.native_id));
    out.sort_by(|a, b| a.summary.started_at.cmp(&b.summary.started_at));
    out
}

/// Whether the first line of `file` says that `id` started it.
fn codex_parent(file: &Path, id: &str) -> bool {
    let mut line = String::new();
    std::fs::File::open(file)
        .and_then(|f| std::io::BufReader::new(f).read_line(&mut line))
        .is_ok()
        && serde_json::from_str::<Value>(&line).is_ok_and(|v| {
            v["payload"]["source"]["subagent"]["thread_spawn"]["parent_thread_id"] == id
        })
}

/// Session files under a harness's root, newest first.
pub fn session_files(harness: Harness, root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<(std::time::SystemTime, PathBuf)>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let p = e.path();
            if ft.is_dir() && depth > 0 {
                walk(&p, depth - 1, out);
            } else if ft.is_file() && p.extension().is_some_and(|x| x == "jsonl" || x == "json") {
                let mtime = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                out.push((mtime, p));
            }
        }
    }
    let mut out = Vec::new();
    // Claude: projects/<slug>/<id>.jsonl (subagent files sit deeper).
    // Codex: sessions/<yyyy>/<mm>/<dd>/rollout-*.jsonl.
    // Gemini: tmp/<project>/chats/session-*.jsonl, once .json.
    let depth = match harness {
        Harness::ClaudeCode => 1,
        Harness::Codex => 3,
        Harness::Gemini => 2,
    };
    walk(root, depth, &mut out);
    if harness == Harness::Gemini {
        out.retain(|(_, p)| {
            p.parent().is_some_and(|d| d.ends_with("chats"))
                && p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("session-"))
        });
    } else {
        out.retain(|(_, p)| p.extension().is_some_and(|x| x == "jsonl"));
    }
    if harness == Harness::ClaudeCode {
        // Only the top level of each project folder holds sessions.
        out.retain(|(_, p)| p.parent().and_then(Path::parent) == Some(root));
    }
    out.sort_by_key(|e| std::cmp::Reverse(e.0));
    out.into_iter().map(|(_, p)| p).collect()
}

/// The most recent sessions of each harness, newest first.
pub fn discover(harnesses: &[Harness], limit: usize) -> Vec<Session> {
    let mut all = Vec::new();
    for &h in harnesses {
        let Some(root) = h.root() else { continue };
        for p in session_files(h, &root).into_iter().take(limit) {
            if let Ok(s) = read_session(h, &p)
                && s.summary.messages > 0
                // Shown with the session that started it.
                && s.summary.parent.is_none()
                && valid_id(&s.summary.native_id)
            {
                all.push(s);
            }
        }
    }
    all.sort_by(|a, b| b.summary.updated_at.cmp(&a.summary.updated_at));
    all.truncate(limit);
    all
}

/// The conversation last had in `folder`, of those that went on after
/// `since`. Older files are not opened.
pub fn latest_in(
    harness: Harness,
    root: &Path,
    folder: &Path,
    since: std::time::SystemTime,
) -> Option<Session> {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
    let folder = real(folder);
    session_files(harness, root)
        .into_iter()
        .take_while(|p| {
            let at = p.metadata().and_then(|m| m.modified());
            at.is_ok_and(|t| t >= since)
        })
        .filter_map(|p| read_session(harness, &p).ok())
        .find(|s| {
            s.summary.messages > 0 && s.summary.cwd.as_deref().is_some_and(|c| real(c) == folder)
        })
}

/// Discovered sessions, with Director's imported copies (under `home`)
/// filling in any whose native file is gone. The flag says imported.
pub fn all_sessions(
    harnesses: &[Harness],
    limit: usize,
    home: Option<&Path>,
) -> Vec<(Session, bool)> {
    let imported = home.map(imported).unwrap_or_default();
    let mut out: Vec<(Session, bool)> = discover(harnesses, limit)
        .into_iter()
        .map(|s| {
            let is_imported = imported
                .iter()
                .any(|i| i.summary.reference() == s.summary.reference());
            (s, is_imported)
        })
        .collect();
    for i in imported {
        let wanted = i.summary.harness.is_some_and(|h| harnesses.contains(&h));
        if wanted
            && !out
                .iter()
                .any(|(s, _)| s.summary.reference() == i.summary.reference())
        {
            out.push((i, true));
        }
    }
    out.sort_by(|a, b| b.0.summary.updated_at.cmp(&a.0.summary.updated_at));
    out
}

/// One session by `claude:<id>`, `codex:<id>` or a unique id prefix.
pub fn find(reference: &str, home: Option<&Path>) -> Result<Session, String> {
    let (h, id) = match reference.split_once(':') {
        Some((h, id)) => (
            Some(Harness::parse(h).ok_or_else(|| format!("unknown harness `{h}`"))?),
            id,
        ),
        None => (None, reference),
    };
    if id.is_empty() {
        return Err("give a session id".into());
    }
    if let (Some(h), Some((parent, sub))) = (h, id.split_once('/')) {
        let parent = find(&format!("{}:{parent}", h.prefix()), home)?;
        return subagents(&parent)
            .into_iter()
            .find(|s| s.summary.native_id == sub)
            .ok_or_else(|| format!("no subagent `{reference}`"));
    }
    let hs = match h {
        Some(h) => vec![h],
        None => Harness::ALL.to_vec(),
    };
    let mut hits: Vec<Session> = all_sessions(&hs, 2000, home)
        .into_iter()
        .map(|(s, _)| s)
        .filter(|s| s.summary.native_id.starts_with(id))
        .collect();
    match hits.len() {
        0 => Err(format!("no session `{reference}`")),
        1 => Ok(hits.remove(0)),
        n => Err(format!(
            "`{reference}` matches {n} sessions; give more of the id"
        )),
    }
}

/// Case-insensitive match on the title, the folder and every turn.
pub fn matches(s: &Session, query: &str) -> bool {
    let q = query.to_lowercase();
    s.summary
        .title
        .as_deref()
        .is_some_and(|t| t.to_lowercase().contains(&q))
        || s.summary
            .cwd
            .as_deref()
            .is_some_and(|c| c.to_string_lossy().to_lowercase().contains(&q))
        || s.turns.iter().any(|t| t.text.to_lowercase().contains(&q))
}

/// Director's own copy: `<home>/sessions/<harness>-<id>.json`.
pub fn store_path(home: &Path, s: &Summary) -> Option<PathBuf> {
    let h = s.harness?;
    valid_id(&s.native_id).then(|| {
        home.join("sessions")
            .join(format!("{}-{}.json", h.prefix(), s.native_id))
    })
}

pub fn import(home: &Path, s: &Session) -> std::io::Result<PathBuf> {
    let p = store_path(home, &s.summary)
        .ok_or_else(|| std::io::Error::other("session has no valid id"))?;
    std::fs::create_dir_all(p.parent().unwrap_or(home))?;
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(s)?)?;
    std::fs::rename(&tmp, &p)?;
    Ok(p)
}

pub fn imported(home: &Path) -> Vec<Session> {
    let Ok(rd) = std::fs::read_dir(home.join("sessions")) else {
        return Vec::new();
    };
    let mut out: Vec<Session> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| std::fs::read(e.path()).ok())
        .filter_map(|b| serde_json::from_slice(&b).ok())
        .collect();
    out.sort_by(|a, b| b.summary.updated_at.cmp(&a.summary.updated_at));
    out
}

/// How a session can go on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Continuation {
    /// The original harness resumes its own session.
    Native {
        exe: PathBuf,
        args: Vec<String>,
        cwd: Option<PathBuf>,
        /// The model is pinned to the original one.
        model_pinned: bool,
        notes: Vec<String>,
    },
    /// Exact continuation is impossible; only a rebuilt one is possible.
    Reconstructed { reason: String },
}

/// What `agent`'s own interface is started with to go on with its
/// conversation `id`; `None` when it has no such thing.
pub fn resume_args(agent: &str, id: &str) -> Option<Vec<String>> {
    if !valid_id(id) || id.starts_with('-') {
        return None;
    }
    let word = match agent {
        "claude" | "gemini" | "qwen" | "droid" => "--resume",
        "codex" => "resume",
        "opencode" | "pi" => "--session",
        // Its value is optional, so it has to be in the same word.
        "copilot" => return Some(vec![format!("--resume={id}")]),
        _ => return None,
    };
    Some(vec![word.to_owned(), id.to_owned()])
}

/// The same for a conversation of its own that begins with all that was said
/// in `id`.
pub fn fork_args(agent: &str, id: &str) -> Option<Vec<String>> {
    let mut args = resume_args(agent, id)?;
    match agent {
        "claude" => args.push("--fork-session".to_owned()),
        "codex" => "fork".clone_into(&mut args[0]),
        _ => return None,
    }
    Some(args)
}

/// Plans a continuation. `exe` is where the harness's CLI is, if installed;
/// `prompt` makes it a one-shot headless turn instead of an interactive one.
pub fn plan(s: &Summary, exe: Option<PathBuf>, prompt: Option<&str>) -> Continuation {
    let Some(h) = s.harness else {
        return Continuation::Reconstructed {
            reason: "the session's harness is unknown".into(),
        };
    };
    if s.parent.is_some() {
        return Continuation::Reconstructed {
            reason: "a subagent goes on only in the session that started it".into(),
        };
    }
    let Some(exe) = exe else {
        return Continuation::Reconstructed {
            reason: format!(
                "{} is not installed, so its own resume is not available",
                h.label()
            ),
        };
    };
    if !s.path.is_file() {
        return Continuation::Reconstructed {
            reason: format!(
                "the original session file is gone ({}); {} cannot resume it",
                s.path.display(),
                h.label()
            ),
        };
    }
    if !valid_id(&s.native_id) {
        return Continuation::Reconstructed {
            reason: "the session id is not one Director can pass on".into(),
        };
    }
    // Claude Code looks a session up by the folder it was started in.
    if let Some(c) = &s.cwd
        && !c.is_dir()
    {
        return Continuation::Reconstructed {
            reason: format!("the session's folder {} no longer exists", c.display()),
        };
    }
    let mut notes = Vec::new();
    let model = s.model.clone();
    if model.is_none() {
        notes.push(format!(
            "the session does not record its model, so {} will use its current default",
            h.label()
        ));
    }
    let id = s.native_id.clone();
    let args: Vec<String> = match h {
        Harness::ClaudeCode => {
            let mut a = Vec::new();
            if let Some(p) = prompt {
                a.extend(["-p".into(), p.to_owned()]);
            }
            a.extend(["--resume".into(), id]);
            if let Some(m) = &model {
                a.extend(["--model".into(), m.clone()]);
            }
            a
        }
        Harness::Gemini => {
            let mut a = Vec::new();
            if let Some(m) = &model {
                a.extend(["-m".into(), m.clone()]);
            }
            a.extend(["--resume".into(), id]);
            if let Some(p) = prompt {
                a.extend(["-p".into(), p.to_owned()]);
            }
            a
        }
        Harness::Codex => {
            let mut a = Vec::new();
            if let Some(m) = &model {
                // A config override applies to every subcommand.
                a.extend(["-c".into(), format!("model={m}")]);
            }
            if let Some(e) = &s.reasoning {
                a.extend(["-c".into(), format!("model_reasoning_effort={e}")]);
            }
            if let Some(p) = prompt {
                a.extend(["exec".into(), "resume".into(), id, p.to_owned()]);
            } else {
                a.extend(["resume".into(), id]);
            }
            a
        }
    };
    Continuation::Native {
        exe,
        args,
        cwd: s.cwd.clone(),
        model_pinned: model.is_some(),
        notes,
    }
}

/// Plans with the harness's CLI found on PATH.
pub fn plan_installed(s: &Summary, prompt: Option<&str>) -> Continuation {
    let exe = s
        .harness
        .and_then(|h| find_agent(h.agent_id()))
        .and_then(locate);
    plan(s, exe, prompt)
}

/// The command for a native continuation, in the session's own folder.
pub fn command(c: &Continuation) -> Option<tokio::process::Command> {
    let Continuation::Native { exe, args, cwd, .. } = c else {
        return None;
    };
    let mut cmd = crate::shim::command(exe, args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    Some(cmd)
}

/// The label every reconstructed continuation starts with.
pub const RECONSTRUCTED: &str = "[RECONSTRUCTED CONTINUATION]";

/// A prompt that continues `s` on another model, from its visible
/// transcript only: newest turns first fill `budget` characters.
pub fn reconstruct(s: &Session, next: &str, budget: usize) -> String {
    let header = format!(
        "{RECONSTRUCTED}\nThis continues a {} session ({}) rebuilt from its visible transcript.\n\
         Original model: {}. Folder: {}.\n\
         Not available: the original harness's hidden state, reasoning, tool caches and \
         anything outside this transcript. Do not assume you saw more than is quoted here.\n",
        s.summary.harness.map_or("?", Harness::label),
        s.summary.reference(),
        s.summary.model.as_deref().unwrap_or("unknown"),
        s.summary
            .cwd
            .as_deref()
            .map_or_else(|| "unknown".into(), |c| c.display().to_string()),
    );
    let mut picked = Vec::new();
    let mut used = 0;
    for t in s.turns.iter().rev() {
        let who = match t.role {
            Role::User => "User".to_owned(),
            Role::Assistant => "Assistant".to_owned(),
            Role::Tool => format!("Tool call {}", t.tool.as_deref().unwrap_or("")),
            Role::ToolResult => "Tool result".to_owned(),
        };
        // One long piece, such as a file that was read, does not push out
        // all the rest.
        let text = t.text.trim();
        let most = (budget / 4).max(1);
        let entry = match text.char_indices().nth(most) {
            Some((i, _)) => format!("--- {who}\n{} [cut]\n", &text[..i]),
            None => format!("--- {who}\n{text}\n"),
        };
        if used + entry.len() > budget {
            break;
        }
        used += entry.len();
        picked.push(entry);
    }
    picked.reverse();
    let omitted = s.turns.len() - picked.len();
    let mut out = header;
    if !s.files.is_empty() {
        out.push_str(&format!(
            "Files the session touched: {}\n",
            s.files.join(", ")
        ));
    }
    if omitted > 0 {
        out.push_str(&format!("({omitted} earlier turn(s) omitted for length)\n"));
    }
    out.push_str("\nTranscript:\n");
    out.extend(picked);
    out.push_str(&format!("\n--- Next request\n{next}\n"));
    out
}

/// Markdown for export and preview.
pub fn to_markdown(s: &Session) -> String {
    let mut out = format!(
        "# {}\n\n- Session: `{}`\n- Model: {}\n- Folder: {}\n- Updated: {}\n\n",
        s.summary.title.as_deref().unwrap_or("(untitled)"),
        s.summary.reference(),
        s.summary.model.as_deref().unwrap_or("unknown"),
        s.summary
            .cwd
            .as_deref()
            .map_or_else(|| "unknown".into(), |c| c.display().to_string()),
        s.summary.updated_at.as_deref().unwrap_or("?")
    );
    for t in &s.turns {
        let head = match t.role {
            Role::User => "**User**".to_owned(),
            Role::Assistant => "**Assistant**".to_owned(),
            Role::Tool => format!("*tool `{}`*", t.tool.as_deref().unwrap_or("?")),
            Role::ToolResult => "*tool result*".to_owned(),
        };
        let fence = matches!(t.role, Role::Tool | Role::ToolResult);
        if fence {
            out.push_str(&format!("{head}\n\n```\n{}\n```\n\n", t.text.trim()));
        } else {
            out.push_str(&format!("{head}\n\n{}\n\n", t.text.trim()));
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    pub(crate) const CLAUDE: &str = r#"{"type":"queue-operation","operation":"enqueue","timestamp":"2026-12-01T10:00:00Z","sessionId":"0f3c2a10-1111-4222-8333-944455556666"}
{"type":"user","isSidechain":false,"message":{"role":"user","content":"Fix the login redirect"},"uuid":"u1","timestamp":"2026-12-01T10:00:01Z","cwd":"/work/app","sessionId":"0f3c2a10-1111-4222-8333-944455556666","version":"2.1.0","gitBranch":"main"}
{"type":"api-request-route","provider":"anthropic","credential":"SECRET-TOKEN","sessionId":"0f3c2a10-1111-4222-8333-944455556666"}
{"type":"assistant","isSidechain":false,"message":{"model":"claude-opus-5-5","role":"assistant","content":[{"type":"thinking","thinking":"hidden"},{"type":"text","text":"Looking at it."},{"type":"tool_use","name":"Edit","input":{"file_path":"src/login.ts","old_string":"a","new_string":"b"}}]},"timestamp":"2026-12-01T10:00:05Z","cwd":"/work/app","sessionId":"0f3c2a10-1111-4222-8333-944455556666"}
{"type":"user","isSidechain":false,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]},"timestamp":"2026-12-01T10:00:06Z","sessionId":"0f3c2a10-1111-4222-8333-944455556666"}
{"type":"assistant","isSidechain":true,"message":{"model":"claude-haiku-5-5","role":"assistant","content":[{"type":"text","text":"subagent"}]},"timestamp":"2026-12-01T10:00:07Z","sessionId":"0f3c2a10-1111-4222-8333-944455556666"}
{"type":"custom-title","customTitle":"Login redirect","sessionId":"0f3c2a10-1111-4222-8333-944455556666"}"#;

    pub(crate) const CODEX: &str = r#"{"timestamp":"2026-12-02T09:00:00Z","type":"session_meta","payload":{"id":"019a1b2c-3d4e-7f00-8111-222233334444","cwd":"/work/api","cli_version":"0.90.0","model_provider":"openai","base_instructions":{"text":"vendor prompt"},"creator_account_id":"acct-secret"}}
{"timestamp":"2026-12-02T09:00:01Z","type":"turn_context","payload":{"model":"gpt-5.5-codex","effort":"high","cwd":"/work/api"}}
{"timestamp":"2026-12-02T09:00:02Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>cwd</environment_context>"}]}}
{"timestamp":"2026-12-02T09:00:03Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Add pagination to /users"}]}}
{"timestamp":"2026-12-02T09:00:04Z","type":"response_item","payload":{"type":"reasoning","encrypted_content":"ENCRYPTED"}}
{"timestamp":"2026-12-02T09:00:05Z","type":"response_item","payload":{"type":"custom_tool_call","name":"apply_patch","input":"*** Begin Patch\n*** Update File: src/users.rs\n@@\n*** End Patch"}}
{"timestamp":"2026-12-02T09:00:06Z","type":"response_item","payload":{"type":"function_call_output","output":"Success"}}
{"timestamp":"2026-12-02T09:00:07Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Added limit and cursor."}]}}"#;

    fn lines(s: &str) -> impl Iterator<Item = String> + '_ {
        s.lines().map(str::to_owned)
    }

    #[test]
    fn claude_sessions_keep_the_conversation_and_drop_credentials() {
        let s = parse_claude(Path::new("/x/0f3c.jsonl"), lines(CLAUDE));
        let m = &s.summary;
        assert_eq!(m.native_id, "0f3c2a10-1111-4222-8333-944455556666");
        assert_eq!(m.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(m.title.as_deref(), Some("Login redirect"));
        assert_eq!(m.cwd.as_deref(), Some(Path::new("/work/app")));
        assert_eq!(m.git_branch.as_deref(), Some("main"));
        assert_eq!(m.messages, 2);
        assert_eq!(s.files, ["src/login.ts"]);
        let all = serde_json::to_string(&s).expect("json");
        for secret in ["SECRET-TOKEN", "hidden", "subagent", "claude-haiku"] {
            assert!(!all.contains(secret), "{secret} leaked into the import");
        }
    }

    #[test]
    fn codex_sessions_keep_model_and_effort_and_drop_hidden_state() {
        let s = parse_codex(Path::new("/x/rollout.jsonl"), lines(CODEX));
        let m = &s.summary;
        assert_eq!(m.native_id, "019a1b2c-3d4e-7f00-8111-222233334444");
        assert_eq!(m.model.as_deref(), Some("gpt-5.5-codex"));
        assert_eq!(m.reasoning.as_deref(), Some("high"));
        assert_eq!(m.title.as_deref(), Some("Add pagination to /users"));
        assert_eq!(m.messages, 2);
        assert_eq!(s.files, ["src/users.rs"]);
        let all = serde_json::to_string(&s).expect("json");
        for secret in [
            "ENCRYPTED",
            "acct-secret",
            "vendor prompt",
            "environment_context",
        ] {
            assert!(!all.contains(secret), "{secret} leaked into the import");
        }
    }

    #[test]
    fn ids_that_could_climb_out_of_the_store_are_refused() {
        assert!(valid_id("019a1b2c-3d4e"));
        for bad in ["", "../x", "a/b", "a\\b", "a.json", "x y"] {
            assert!(!valid_id(bad), "{bad}");
        }
        let s = Summary {
            harness: Some(Harness::Codex),
            native_id: "../../etc".into(),
            ..Summary::default()
        };
        assert!(store_path(Path::new("/h"), &s).is_none());
    }

    #[test]
    fn the_last_conversation_in_a_folder_is_found() {
        let tmp = tempfile::tempdir().unwrap();
        let (here, root) = (tmp.path().join("app"), tmp.path().join("projects"));
        std::fs::create_dir_all(&here).unwrap();
        std::fs::create_dir_all(root.join("x")).unwrap();
        let at = here.to_string_lossy().replace('\\', "\\\\");
        std::fs::write(root.join("x/a.jsonl"), CLAUDE.replace("/work/app", &at)).unwrap();
        std::fs::write(root.join("x/b.jsonl"), CLAUDE).unwrap();
        let long_ago = std::time::UNIX_EPOCH;
        let s = latest_in(Harness::ClaudeCode, &root, &here, long_ago).unwrap();
        assert_eq!(s.summary.title.as_deref(), Some("Login redirect"));
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        assert!(latest_in(Harness::ClaudeCode, &root, &here, later).is_none());
        assert!(latest_in(Harness::ClaudeCode, &root, tmp.path(), long_ago).is_none());
    }

    #[test]
    fn a_reconstructed_prompt_is_labelled_and_fits_its_budget() {
        let s = parse_codex(Path::new("/x/r.jsonl"), lines(CODEX));
        let p = reconstruct(&s, "Now add tests", 10_000);
        assert!(p.starts_with(RECONSTRUCTED));
        assert!(p.contains("gpt-5.5-codex") && p.contains("Now add tests"));
        assert!(p.contains("Add pagination"));
        let mut long = s.clone();
        if let Some(t) = long.turns.last_mut() {
            t.text = "é".repeat(50_000);
        }
        let p = reconstruct(&long, "x", 8_000);
        assert!(p.contains("[cut]") && p.contains("Add pagination"), "{p}");
        let short = reconstruct(&s, "x", 40);
        assert!(short.contains("omitted"), "{short}");
    }
}
