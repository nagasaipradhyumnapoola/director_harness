//! Project Advisor (spec §44, §143): a conversation of its own, on a model
//! the user picks, that can read the project but cannot change it.
//!
//! The Advisor reads files, project memory, recent tasks and, for a side
//! chat, the conversation it is attached to. It has no tool that writes,
//! runs a command or starts a task; a call to one is refused and recorded.
//! What it wants done becomes a handoff (copy a prompt, save a draft,
//! create a proposal, send to an agent) that stays proposed until the user
//! applies it. Applying is a separate step, outside the conversation.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use octopus_contracts::{InvocationId, ToolCall, ToolSpec, Usage};
use octopus_providers::{Block, Message, ModelProvider, ModelRequest, Role};
use octopus_tools::{ToolLimits, Toolbox, Workspace};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::prompt::clip;
use crate::skill_assist::printable;

/// Characters that may not show as what they are in a terminal, yet reach
/// the agent. This is an allowlist: a character passes only if it is a
/// newline, a tab, or in a visible general category (letters, marks,
/// numbers, punctuation, symbols, space separators). That leaves out
/// controls, format characters, line and paragraph separators, private-use
/// and unassigned code points. Visible-category characters that still
/// render as nothing are refused by name: variation selectors, the
/// combining grapheme joiner, Hangul and Khmer fillers, Mongolian
/// variation selectors and the blank Braille pattern.
pub fn hidden_chars(s: &str) -> Vec<char> {
    use unicode_properties::{GeneralCategory, GeneralCategoryGroup as G, UnicodeGeneralCategory};
    let blank = |c: char| {
        matches!(c,
            '\u{034F}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}'
            | '\u{180B}'..='\u{180F}' | '\u{2800}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}'
            | '\u{FFA0}' | '\u{E0100}'..='\u{E01EF}')
    };
    let visible = |c: char| {
        c == '\n'
            || c == '\t'
            || (!blank(c)
                && match c.general_category_group() {
                    G::Letter | G::Mark | G::Number | G::Punctuation | G::Symbol => true,
                    // Only space separators: line and paragraph separators
                    // break lines the user does not see.
                    G::Separator => c.general_category() == GeneralCategory::SpaceSeparator,
                    G::Other => false,
                })
    };
    let mut out: Vec<char> = s.chars().filter(|c| !visible(*c)).collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn describe_hidden(cs: &[char]) -> String {
    cs.iter()
        .take(8)
        .map(|c| format!("U+{:04X}", u32::from(*c)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A suggested agent id or `[account@]preset/model`: it becomes a command
/// argument, so nothing that could read as a flag or carry terminal
/// control characters gets through.
pub fn valid_target(t: &str) -> bool {
    !t.is_empty()
        && t.len() <= 120
        && t.starts_with(|c: char| c.is_ascii_alphanumeric())
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '@' | ':'))
}

/// Longest slice of an attached conversation one tool call returns.
const ATTACHED_PAGE: usize = 12_000;

/// What the Advisor may read, gathered by the caller before it starts.
#[derive(Debug, Clone, Default)]
pub struct AdvisorEnv {
    pub repo: PathBuf,
    /// Project memory statements, `[category] statement`.
    pub memory: Vec<String>,
    /// Recent tasks: id, objective, state, updated at.
    pub tasks: Vec<(String, String, String, String)>,
    /// For a side chat: the conversation it is attached to.
    pub attached: Option<Attached>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attached {
    /// `claude:<id>`, `codex:<id>` or `task:<id>`.
    pub reference: String,
    /// The conversation as text.
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffKind {
    /// A prompt for the user to copy.
    CopyPrompt,
    /// A note kept in the Advisor's drafts.
    SaveDraft,
    /// An editable plan kept in the Advisor's proposals.
    Proposal,
    /// A task for an agent or model, started only when the user applies it.
    SendToAgent,
}

impl HandoffKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "copy_prompt" => Some(Self::CopyPrompt),
            "save_draft" => Some(Self::SaveDraft),
            "proposal" => Some(Self::Proposal),
            "send_to_agent" => Some(Self::SendToAgent),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::CopyPrompt => "copy prompt",
            Self::SaveDraft => "save draft",
            Self::Proposal => "proposal",
            Self::SendToAgent => "send to agent",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handoff {
    pub kind: HandoffKind,
    pub title: String,
    pub content: String,
    /// For `send_to_agent`: the agent id or `preset/model` it suggests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub proposed_at: DateTime<Utc>,
    /// Set when the user applies it; `None` means nothing happened yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_to: Option<String>,
}

/// One Advisor conversation, kept between turns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// The model it talks to, as the user picked it.
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// For a side chat: what it is attached to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached: Option<String>,
    pub messages: Vec<Message>,
    #[serde(default)]
    pub handoffs: Vec<Handoff>,
    /// Write tools the model asked for and was refused.
    #[serde(default)]
    pub refused: Vec<String>,
    #[serde(default)]
    pub usage: Usage,
}

impl Thread {
    pub fn new(model: impl Into<String>, attached: Option<String>) -> Self {
        let now = Utc::now();
        Self {
            id: format!("adv-{}", now.format("%Y%m%d-%H%M%S-%3f")),
            created_at: now,
            updated_at: now,
            model: model.into(),
            title: None,
            attached,
            messages: Vec::new(),
            handoffs: Vec::new(),
            refused: Vec::new(),
            usage: Usage::default(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AdvisorBudget {
    pub max_turns: u32,
    pub max_output_tokens: u32,
    /// Input plus output tokens for this user message.
    pub max_total_tokens: u64,
}

impl Default for AdvisorBudget {
    fn default() -> Self {
        Self {
            max_turns: 16,
            max_output_tokens: 4096,
            max_total_tokens: 300_000,
        }
    }
}

/// What one user message produced.
#[derive(Debug, Clone, Default)]
pub struct Reply {
    pub text: String,
    /// Indexes into `Thread::handoffs` proposed during this message.
    pub new_handoffs: Vec<usize>,
    pub refused: Vec<String>,
    pub usage: Usage,
    pub stopped: Option<String>,
}

const SYSTEM: &str = "You are Octopus's Project Advisor: an independent, project-aware adviser. \
You help the user think: brainstorm, plan features and architecture, review implementations and agent \
plans, explore alternatives, debug by reasoning, and write or refine prompts for coding agents.\n\
\n\
You are read-only. You can read the project's files (`read_file`, `list_dir`, `search`; secret-looking \
files are hidden), its memory (`project_memory`), its recent tasks (`recent_tasks`) and, in a side chat, \
the conversation you are attached to (`attached_conversation`). You cannot edit files, run commands, \
start tasks, redirect agents or change policies, and you must not claim to have done so.\n\
\n\
When something should happen, propose it with `propose_handoff`:\n\
- copy_prompt: a prompt the user can paste into an agent.\n\
- save_draft: a note to keep.\n\
- proposal: an editable plan.\n\
- send_to_agent: a task for an agent or model (name it in `target` if you have a suggestion).\n\
A handoff does nothing until the user applies it. Say so; never present a proposal as decided, and do \
not turn discussion into requirements on your own.\n\
\n\
Ground what you say in what you read: cite files and lines. Say when you have not checked something.";

fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema: json!({"type": "object", "properties": props, "required": required}),
    }
}

/// The Advisor's tools: the read-only file tools and its own.
pub fn tools(attached: bool) -> Vec<ToolSpec> {
    let mut out: Vec<ToolSpec> = Toolbox::specs()
        .into_iter()
        .filter(|s| matches!(s.name.as_str(), "read_file" | "list_dir" | "search"))
        .collect();
    out.push(tool(
        "project_memory",
        "The project's memory: decisions, constraints, conventions and lessons. Optionally filtered.",
        json!({"query": {"type": "string", "description": "Only statements containing this text."}}),
        &[],
    ));
    out.push(tool(
        "recent_tasks",
        "The project's latest tasks with their objective and state.",
        json!({"limit": {"type": "integer", "minimum": 1}}),
        &[],
    ));
    if attached {
        out.push(tool(
            "attached_conversation",
            "The conversation this side chat is attached to, a page at a time.",
            json!({"offset": {"type": "integer", "minimum": 0, "description": "Character offset."}}),
            &[],
        ));
    }
    out.push(tool(
        "propose_handoff",
        "Propose an action for the user to apply. Nothing happens until they apply it.",
        json!({
            "kind": {"type": "string", "enum": ["copy_prompt", "save_draft", "proposal", "send_to_agent"]},
            "title": {"type": "string"},
            "content": {"type": "string", "description": "The prompt, note or plan, complete."},
            "target": {"type": "string", "description": "For send_to_agent: an agent id or preset/model."}
        }),
        &["kind", "title", "content"],
    ));
    out
}

fn page(text: &str, offset: usize) -> String {
    let start = (offset.min(text.len())..=text.len())
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(text.len());
    let end = ((start + ATTACHED_PAGE).min(text.len())..=text.len())
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(text.len());
    let mut out = text[start..end].to_owned();
    if end < text.len() {
        out.push_str(&format!(
            "\n[{} more characters; call again with offset {end}]",
            text.len() - end
        ));
    }
    out
}

async fn run_tool(
    env: &AdvisorEnv,
    box_: Option<&Toolbox>,
    name: &str,
    args: &Value,
) -> (String, bool) {
    match name {
        "read_file" | "list_dir" | "search" => {
            let Some(tb) = box_ else {
                return ("the project folder could not be opened".into(), true);
            };
            let call = ToolCall {
                id: InvocationId::new(),
                provider_call_id: String::new(),
                name: name.into(),
                args: args.clone(),
            };
            let obs = tb.execute(&call).await;
            let failed = !matches!(obs.status, octopus_contracts::ToolStatus::Ok);
            (obs.summary, failed)
        }
        "project_memory" => {
            let q = args["query"].as_str().map(str::to_lowercase);
            let hits: Vec<&String> = env
                .memory
                .iter()
                .filter(|m| q.as_ref().is_none_or(|q| m.to_lowercase().contains(q)))
                .collect();
            if hits.is_empty() {
                ("no matching memory".into(), false)
            } else {
                let text = hits
                    .iter()
                    .map(|m| format!("- {m}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                (clip(&text, 16_000), false)
            }
        }
        "recent_tasks" => {
            let n = args["limit"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(20);
            if env.tasks.is_empty() {
                return ("no tasks yet".into(), false);
            }
            let text = env
                .tasks
                .iter()
                .take(n)
                .map(|(id, obj, state, at)| format!("{id} [{state}] {at}: {obj}"))
                .collect::<Vec<_>>()
                .join("\n");
            (clip(&text, 16_000), false)
        }
        "attached_conversation" => match &env.attached {
            Some(a) => {
                let off = args["offset"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .unwrap_or(0);
                (format!("{}:\n{}", a.reference, page(&a.text, off)), false)
            }
            None => ("this chat is not attached to a conversation".into(), true),
        },
        other => (
            format!(
                "`{other}` is not available: the Advisor is read-only. It cannot edit files, run \
                 commands or start tasks. Put what should happen in a handoff (propose_handoff); \
                 the user decides whether to apply it"
            ),
            true,
        ),
    }
}

fn handoff_from(args: &Value) -> Result<Handoff, String> {
    let kind = args["kind"]
        .as_str()
        .and_then(HandoffKind::parse)
        .ok_or("kind must be copy_prompt, save_draft, proposal or send_to_agent")?;
    // The title is shown on one line next to a prompt the user answers, so
    // it may not carry control characters, newlines or bidi overrides.
    let title = printable(args["title"].as_str().unwrap_or(""), false);
    let title = title.trim();
    let content = args["content"].as_str().unwrap_or("").trim();
    if title.is_empty() || content.is_empty() {
        return Err("a handoff needs a title and its full content".into());
    }
    let hidden = hidden_chars(content);
    if !hidden.is_empty() {
        return Err(format!(
            "the content holds characters that do not show on screen ({}); write it as plain \
             text so the user sees exactly what it says",
            describe_hidden(&hidden)
        ));
    }
    let target = match args["target"]
        .as_str()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        None => None,
        Some(t) if valid_target(t) => Some(t.to_owned()),
        Some(_) => {
            return Err(
                "target must be an agent id or preset/model (letters, digits, - _ . / @ :)".into(),
            );
        }
    };
    Ok(Handoff {
        kind,
        title: clip(title, 200),
        content: content.to_owned(),
        target,
        proposed_at: Utc::now(),
        applied_at: None,
        applied_to: None,
    })
}

/// Sends one user message and runs the Advisor until it answers.
pub async fn converse(
    provider: &dyn ModelProvider,
    thread: &mut Thread,
    message: &str,
    env: &AdvisorEnv,
    budget: AdvisorBudget,
) -> Reply {
    let tools = tools(env.attached.is_some());
    let toolbox = Workspace::new(&env.repo)
        .ok()
        .map(|ws| Toolbox::new(ws, ToolLimits::default()).hiding_secrets());
    let mut out = Reply::default();
    if thread.title.is_none() {
        let first = message.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        thread.title = Some(clip(first.trim(), 80));
    }
    thread.messages.push(Message::user_text(message));
    for turn in 0.. {
        if turn >= budget.max_turns {
            out.stopped = Some(format!("stopped after {} turns", budget.max_turns));
            break;
        }
        if out.usage.tokens_in + out.usage.tokens_out >= budget.max_total_tokens {
            out.stopped = Some(format!(
                "stopped at the {}-token budget",
                budget.max_total_tokens
            ));
            break;
        }
        let req = ModelRequest {
            system: SYSTEM.into(),
            messages: thread.messages.clone(),
            tools: tools.clone(),
            max_output_tokens: budget.max_output_tokens,
        };
        let resp = match provider.complete(&req).await {
            Ok(r) => r,
            Err(e) => {
                out.stopped = Some(format!("model call failed: {e}"));
                break;
            }
        };
        out.usage.add(&resp.usage);
        thread.messages.push(resp.to_message());
        if resp.tool_calls.is_empty() {
            out.text = resp.text;
            break;
        }
        let mut results = Vec::new();
        for tc in &resp.tool_calls {
            let (content, is_error) = if resp.cut(tc) {
                (octopus_providers::CUT.into(), true)
            } else if tc.name == "propose_handoff" {
                match handoff_from(&tc.args) {
                    Ok(h) => {
                        let what = format!("proposed ({}): {}", h.kind.label(), h.title);
                        thread.handoffs.push(h);
                        out.new_handoffs.push(thread.handoffs.len() - 1);
                        (
                            format!("{what}. It is waiting for the user; nothing has happened."),
                            false,
                        )
                    }
                    Err(e) => (e, true),
                }
            } else {
                let r = run_tool(env, toolbox.as_ref(), &tc.name, &tc.args).await;
                if !tools.iter().any(|t| t.name == tc.name) {
                    let name = clip(&printable(&tc.name, false), 64);
                    out.refused.push(name.clone());
                    thread.refused.push(name);
                }
                r
            };
            results.push(Block::ToolResult {
                id: tc.id.clone(),
                name: tc.name.clone(),
                content,
                is_error,
            });
        }
        thread.messages.push(Message {
            role: Role::User,
            content: results,
        });
    }
    // A conversation must not end on unanswered tool calls, or the next
    // message would be rejected by the provider.
    if out.stopped.is_some()
        && thread.messages.last().is_some_and(|m| {
            m.role == Role::User
                && m.content
                    .iter()
                    .any(|b| matches!(b, Block::ToolResult { .. }))
        })
    {
        thread.messages.push(Message {
            role: Role::Assistant,
            content: vec![Block::Text {
                text: "(stopped before answering)".into(),
            }],
        });
    }
    thread.usage.add(&out.usage);
    thread.updated_at = Utc::now();
    out
}

/// Gathers what the Advisor may read for the project at `repo`, whose state
/// is in `state_dir`. `attach` makes a side chat: `task:<id>` for a
/// Octopus task, else a session reference (`claude:<id>`, `codex:<id>`),
/// looked up with Octopus's imported copies under `home`.
pub async fn gather(
    repo: &Path,
    state_dir: &Path,
    attach: Option<&str>,
    home: Option<&Path>,
) -> Result<AdvisorEnv, String> {
    let memory = match crate::memory::MemoryStore::open(&state_dir.join("memory.db")).await {
        Ok(m) => m
            .list(&crate::memory::Filter::default())
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|r| format!("[{:?}] {}", r.category, r.statement))
            .collect(),
        Err(_) => Vec::new(),
    };
    let journal = crate::Journal::open(&octopus_contracts::before::journal(state_dir))
        .await
        .map_err(|e| e.to_string())?;
    let tasks = journal.recent_tasks(50).await.unwrap_or_default();
    let attached = match attach {
        None => None,
        Some(r) if r.starts_with("task:") => {
            let id = r.trim_start_matches("task:");
            let tid: octopus_contracts::TaskId =
                id.parse().map_err(|_| format!("bad task id `{id}`"))?;
            let goal = journal
                .task_goal(tid)
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("no task {id}"))?;
            let state = journal
                .task_state(tid)
                .await
                .ok()
                .flatten()
                .unwrap_or_default();
            let evidence = journal.task_evidence(tid).await.unwrap_or_default();
            Some(Attached {
                reference: r.to_owned(),
                text: format!(
                    "Task {id} [{state}]\nGoal:\n{}\nEvidence:\n{}",
                    serde_json::to_string_pretty(&goal).unwrap_or_default(),
                    serde_json::to_string_pretty(&evidence).unwrap_or_default()
                ),
            })
        }
        Some(r) => {
            let s = octopus_agents::sessions::find(r, home)?;
            Some(Attached {
                reference: s.summary.reference(),
                text: octopus_agents::sessions::to_markdown(&s),
            })
        }
    };
    Ok(AdvisorEnv {
        repo: repo.to_owned(),
        memory,
        tasks,
        attached,
    })
}

/// `<state>/advisor`.
pub fn root(state_dir: &Path) -> PathBuf {
    state_dir.join("advisor")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

pub fn save(state_dir: &Path, t: &Thread) -> std::io::Result<PathBuf> {
    if !valid_id(&t.id) {
        return Err(std::io::Error::other("invalid thread id"));
    }
    let p = root(state_dir)
        .join("threads")
        .join(format!("{}.json", t.id));
    write_atomic(&p, &serde_json::to_vec_pretty(t)?)?;
    Ok(p)
}

pub fn load(state_dir: &Path, id: &str) -> std::io::Result<Thread> {
    if !valid_id(id) {
        return Err(std::io::Error::other("invalid thread id"));
    }
    let b = std::fs::read(root(state_dir).join("threads").join(format!("{id}.json")))?;
    serde_json::from_slice(&b).map_err(std::io::Error::other)
}

/// Every thread, newest first.
pub fn list(state_dir: &Path) -> Vec<Thread> {
    let Ok(rd) = std::fs::read_dir(root(state_dir).join("threads")) else {
        return Vec::new();
    };
    let mut out: Vec<Thread> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| std::fs::read(e.path()).ok())
        .filter_map(|b| serde_json::from_slice(&b).ok())
        .collect();
    out.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
    out
}

/// What applying a handoff did, or what the caller must now do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    /// Show or copy this text.
    Prompt(String),
    /// Written to this file in Octopus's state, not the project.
    Saved(PathBuf),
    /// Start this task; the caller runs it and records where.
    Send {
        target: Option<String>,
        prompt: String,
    },
}

/// Applies handoff `index` of `thread`, which the user chose explicitly.
/// Drafts and proposals go to Octopus's state folder, never the project.
/// Sending returns the task for the caller to start; [`mark_sent`] then
/// records where it went.
pub fn apply(state_dir: &Path, thread: &mut Thread, index: usize) -> std::io::Result<Applied> {
    let h = thread
        .handoffs
        .get(index)
        .cloned()
        .ok_or_else(|| std::io::Error::other(format!("no handoff {index}")))?;
    // Checked again here: the thread file is on disk, and what the user is
    // shown must be exactly what is used.
    let hidden = hidden_chars(&h.content);
    if !hidden.is_empty() {
        return Err(std::io::Error::other(format!(
            "handoff {} holds characters that do not show on screen ({}); not applied",
            index + 1,
            describe_hidden(&hidden)
        )));
    }
    let applied = match h.kind {
        HandoffKind::CopyPrompt => Applied::Prompt(h.content.clone()),
        HandoffKind::SaveDraft | HandoffKind::Proposal => {
            let dir = if h.kind == HandoffKind::SaveDraft {
                "drafts"
            } else {
                "proposals"
            };
            let p = root(state_dir)
                .join(dir)
                .join(format!("{}-{}.md", thread.id, index + 1));
            let status = if h.kind == HandoffKind::Proposal {
                "Status: proposed (edit freely; nothing runs from this file)\n"
            } else {
                ""
            };
            let body = format!(
                "# {}\n\nFrom Advisor thread `{}` ({}).\n{status}\n{}\n",
                h.title,
                thread.id,
                h.proposed_at.format("%Y-%m-%d %H:%M"),
                h.content
            );
            write_atomic(&p, body.as_bytes())?;
            Applied::Saved(p)
        }
        HandoffKind::SendToAgent => {
            return Ok(Applied::Send {
                target: h.target.clone(),
                prompt: h.content.clone(),
            });
        }
    };
    let slot = &mut thread.handoffs[index];
    slot.applied_at = Some(Utc::now());
    slot.applied_to = Some(match &applied {
        Applied::Prompt(_) => "shown".into(),
        Applied::Saved(p) => p.display().to_string(),
        Applied::Send { .. } => unreachable!("returned above"),
    });
    Ok(applied)
}

/// Records that a `send_to_agent` handoff was started, and where.
pub fn mark_sent(thread: &mut Thread, index: usize, to: impl Into<String>) {
    if let Some(h) = thread.handoffs.get_mut(index) {
        h.applied_at = Some(Utc::now());
        h.applied_to = Some(to.into());
    }
}

/// A git worktree on a new branch `octopus/side-<name>`, for a side agent,
/// under `<state>/worktrees`. The caller has the turn (`worktrees::turn`).
pub fn side_worktree(
    repo: &Path,
    state_dir: &Path,
    name: &str,
) -> Result<(PathBuf, String), String> {
    if !valid_id(name) {
        return Err("invalid worktree name".into());
    }
    let path = state_dir.join("worktrees").join(name);
    let branch = format!("octopus/side-{name}");
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["worktree", "add", "-b", &branch])
        .arg(&path)
        .output()
        .map_err(|e| format!("running git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git worktree add failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok((path, branch))
}

/// The thread as text, for display and export.
pub fn transcript(t: &Thread) -> String {
    let mut out = String::new();
    for m in &t.messages {
        for b in &m.content {
            match (m.role, b) {
                (Role::User, Block::Text { text }) => {
                    out.push_str(&format!("you: {}\n\n", text.trim()))
                }
                (Role::Assistant, Block::Text { text }) => {
                    out.push_str(&format!("advisor: {}\n\n", text.trim()));
                }
                (_, Block::ToolUse { name, .. }) => out.push_str(&format!("  (read: {name})\n")),
                _ => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoffs_need_a_known_kind_and_content() {
        assert!(handoff_from(&json!({"kind": "deploy", "title": "x", "content": "y"})).is_err());
        assert!(handoff_from(&json!({"kind": "proposal", "title": "x", "content": " "})).is_err());
        let h = handoff_from(&json!({"kind": "send_to_agent", "title": "Fix", "content": "do it", "target": "codex"}))
            .expect("valid");
        assert_eq!(h.kind, HandoffKind::SendToAgent);
        assert_eq!(h.target.as_deref(), Some("codex"));
        assert!(h.applied_at.is_none());
        for bad in ["--full", "codex; rm -rf /", "a\u{1b}[2Jb", ""] {
            let r = handoff_from(
                &json!({"kind": "send_to_agent", "title": "x", "content": "y", "target": bad}),
            );
            assert!(bad.is_empty() == r.is_ok(), "{bad:?}");
        }
        let h = handoff_from(
            &json!({"kind": "proposal", "title": "a\u{1b}[2J\nb\u{202e}c", "content": "y"}),
        )
        .expect("valid");
        assert!(
            !h.title.chars().any(|c| c.is_control() || c == '\u{202e}'),
            "{:?}",
            h.title
        );
    }

    #[test]
    fn content_with_invisible_characters_is_never_shown_or_sent() {
        for hidden in [
            "a\u{200B}b",
            "rm\u{E0072}",
            "x\u{202E}y",
            "a\u{2028}b",
            "a\rb",
            "\u{FEFF}go",
            "a\u{034F}b",
            "\u{3164}",
            "\u{115F}x",
            "\u{FFA0}",
            "\u{2800}",
            "x\u{FE0F}",
            "x\u{E0100}",
            "\u{E000}",
            "\u{F0000}",
            "\u{0378}",
        ] {
            let r =
                handoff_from(&json!({"kind": "send_to_agent", "title": "x", "content": hidden}));
            assert!(r.is_err(), "{hidden:?}");
        }
        assert!(
            hidden_chars("line one\n\tindented, café, 日本, naïve (e\u{0301}), ½ → ✓ $€")
                .is_empty()
        );
        // A thread edited on disk is caught when applied.
        let tmp = tempfile::tempdir().expect("tmp");
        let mut t = Thread::new("mock/x", None);
        let mut h = handoff_from(&json!({"kind": "copy_prompt", "title": "x", "content": "ok"}))
            .expect("valid");
        h.content = "ok\u{200B}".into();
        t.handoffs.push(h);
        assert!(apply(tmp.path(), &mut t, 0).is_err());
        assert!(t.handoffs[0].applied_at.is_none());
    }

    #[test]
    fn the_advisor_offers_no_tool_that_changes_anything() {
        let names: Vec<String> = tools(true).into_iter().map(|t| t.name).collect();
        for w in ["edit_file", "write_file", "run_command"] {
            assert!(!names.iter().any(|n| n == w), "{w} offered");
        }
        assert!(names.iter().any(|n| n == "attached_conversation"));
        assert!(
            !tools(false)
                .iter()
                .any(|t| t.name == "attached_conversation")
        );
    }

    #[test]
    fn attached_pages_step_through_the_text() {
        let text = "é".repeat(ATTACHED_PAGE);
        let first = page(&text, 0);
        assert!(first.contains("call again with offset"));
        let rest = page(&text, ATTACHED_PAGE + 1);
        assert!(!rest.is_empty());
        assert!(page(&text, usize::MAX).is_empty());
    }

    #[test]
    fn thread_ids_cannot_escape_the_store() {
        let tmp = tempfile::tempdir().expect("tmp");
        assert!(load(tmp.path(), "../x").is_err());
        let mut t = Thread::new("mock/x", None);
        t.id = "../../evil".into();
        assert!(save(tmp.path(), &t).is_err());
    }
}
