//! The Orchestrator's reasoning (spec §45, §46): a model loop called only
//! on events that need judgement.
//!
//! Its tools read the project and manage work. None writes a file or runs
//! a command: the project is read through a read-only toolbox, and every
//! change reaches it through a worker's verified, integrated work. A call
//! to any other tool is refused and logged as a policy violation, and work
//! it plans is checked by [`crate::guard`] so it cannot point a worker or a
//! check at production files either.

use std::path::{Path, PathBuf};

use octopus_contracts::{InvocationId, ToolCall, ToolSpec, Usage};
use octopus_core::prompt::clip;
use octopus_providers::{Block, Message, ModelProvider, ModelRequest, Role};
use octopus_tools::{ToolLimits, Toolbox, Workspace};
use octopus_vcs::Vcs;
use serde_json::{Value, json};

use crate::{
    board::{Board, NewItem, Status},
    guard,
    settings::Settings,
};

pub const SYSTEM: &str = "You are the Orchestrator of a software project in Octopus: its \
operational head. You understand the goal, plan the work, delegate it to workers, supervise them \
and decide what happens when something goes wrong. The user keeps final authority.\n\n\
You never change the project yourself. You have no tool that writes files or runs commands, and \
you must not try to obtain one. Workers do the implementation, each in an isolated copy of the \
project; Octopus checks each worker's result, merges it with the project, runs the integration \
checks on the merged result and only then applies it.\n\n\
How to work:\n\
- Read what you need (read_file, list_dir, search, board) before planning.\n\
- plan_work creates work items. Each needs a title, a complete self-contained objective, and \
checks that pass only when the item is done. Checks are chosen from the commands the user \
allowed (listed with the goal), word for word: you cannot write new commands. When the user \
allowed none, leave checks out: the user then looks at each result before it is brought in. \
Split independent work into separate items so workers can run in parallel; use depends_on when \
one item needs another's result. Name in touches every file or folder an item will change: \
items that share one take turns, and the rest run at the same time. So give each item files \
of its own where you can, and put shared ones (a list, an index, a manifest) in one item.\n\
- When the user allows several kinds of worker, they are listed with the goal. Name one in who, \
word for word, where it suits an item better than the usual one; leave who out otherwise. \
One that is an agent cannot ask you while it works, so its objective must say everything.\n\
- When work still meets other work, Octopus does it again from the newest project by itself. \
You see a conflict only when two items want things that cannot both be true: decide which \
one holds.\n\
- Deterministic software schedules, starts and replaces workers. You are called when something \
needs judgement: the start, failures, conflicts, rejected integrations, questions, and when all \
work has ended.\n\
- When work fails, inspect it (inspect_work, read_worker_file), find the root cause, then \
retry_work with concrete guidance, or cancel_work and plan a different approach.\n\
- Answer workers' questions with message. Escalate decisions only the user can make with \
escalate, and only those: decide the rest yourself and say what you decided.\n\
- The user reads what you say at the end of a turn. Keep it to a sentence or two in plain \
words: what happens now, or what you need. The user may write at any time, also after you \
finished; that is a part of the same conversation.\n\
- When RSI, the improvement strategist, is on, it sends you recommendations (kind \
recommendation): a candidate change it kept, with its measurements against the baseline and the \
files it changed. You decide. Adopt one by planning a work item that makes that change (workers \
and the integration checks apply it as usual), pass it to the user with escalate (they can apply \
it as measured with `octopus rsi promote <candidate>`), or decline it with message to `rsi` \
saying why, which RSI learns from. RSI never plans or applies work itself.\n\
- Call finish with a summary once the goal is met and nothing is pending or running.";

/// What the Orchestrator reads and acts on.
pub struct AgentEnv<'a> {
    pub board: &'a Board,
    pub repo: &'a Path,
    pub state_dir: &'a Path,
    pub vcs: &'a Vcs,
    pub settings: &'a Settings,
}

/// The result of one invocation.
#[derive(Debug, Default)]
pub struct Turn {
    pub text: String,
    pub usage: Usage,
    /// Tools it called that do not exist for it.
    pub refused: Vec<String>,
    pub finished: Option<String>,
    pub stopped: Option<String>,
    /// The model could not be asked, and why.
    pub failed: Option<String>,
    /// Asking again later may help.
    pub again: bool,
    /// Something was done before it failed.
    pub did: bool,
}

/// What the conversation may hold, in characters. Each call sends all of
/// it, so an orchestration of hours would otherwise pay for its first hour
/// again and again, and then no longer fit the model.
const ROOM: usize = 320_000;

fn size(m: &Message) -> usize {
    m.content.iter().map(Block::size).sum()
}

/// Cuts the conversation when it is larger than `room`: first what tools
/// answered long ago, which can be read again, then its oldest part. It is
/// cut well below `room`, so that it does not change at every call.
fn fit(conversation: &mut Vec<Message>, room: usize) {
    let mut total: usize = conversation.iter().map(size).sum();
    if total <= room {
        return;
    }
    let aim = room / 2;
    let old = conversation.len().saturating_sub(8);
    // Thinking is good only behind what it followed, and nearly all of it is
    // behind what is changed here.
    for m in conversation.iter_mut() {
        m.content.retain(|b| {
            let thinking = matches!(b, Block::Thinking { .. });
            if thinking {
                total -= b.size();
            }
            !thinking
        });
    }
    for m in &mut conversation[..old] {
        for b in &mut m.content {
            if let Block::ToolResult { content, .. } = b
                && content.len() > 300
                && total > aim
            {
                let note = format!("({} characters left out; ask again for it)", content.len());
                total = total + note.len() - content.len();
                *content = note;
            }
        }
    }
    // A conversation starts with what somebody said, never with the answer
    // to a call that is gone.
    let starts = |m: &Message| {
        m.role == Role::User && m.content.iter().any(|b| matches!(b, Block::Text { .. }))
    };
    let mut gone = 0;
    let mut cut = 0;
    for (i, m) in conversation.iter().enumerate().take(old) {
        if total.saturating_sub(gone) <= aim {
            break;
        }
        gone += size(m);
        if conversation.get(i + 1).is_some_and(starts) {
            cut = i + 1;
        }
    }
    if cut > 0 {
        conversation.drain(..cut);
        if let Some(Block::Text { text }) =
            conversation.first_mut().and_then(|m| m.content.first_mut())
        {
            *text = format!(
                "(What was said before is left out. Call board for the work so far.)\n\n{text}"
            );
        }
    }
}

/// Whether asking again later may help: the network or the provider, not a
/// key or a name that is wrong.
fn may_pass(e: &octopus_providers::ProviderError) -> bool {
    use octopus_providers::ProviderError as E;
    match e {
        E::Http(_) | E::Agent(_) | E::Decode(_) => true,
        E::Status { status, .. } => !matches!(status, 400..=407 | 422),
        _ => false,
    }
}

fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema: json!({"type": "object", "properties": props, "required": required}),
    }
}

/// The Orchestrator's tools: reading and managing work, nothing that writes.
pub fn tools() -> Vec<ToolSpec> {
    let mut out: Vec<ToolSpec> = Toolbox::specs()
        .into_iter()
        .filter(|s| matches!(s.name.as_str(), "read_file" | "list_dir" | "search"))
        .collect();
    let item_props = json!({
        "key": {"type": "string", "description": "A name other items of this plan use in depends_on."},
        "title": {"type": "string"},
        "objective": {"type": "string"},
        "checks": {"type": "array", "items": {"type": "string"}},
        "depends_on": {"type": "array", "items": {"type": "string"}},
        "touches": {"type": "array", "items": {"type": "string"},
                    "description": "Every file or folder it will change, such as src/api or README.md."},
        "who": {"type": "string",
                "description": "One of the kinds of worker the user allows; the usual one without it."}
    });
    out.extend([
        tool(
            "board",
            "Every work item with its status, attempts, workers and notes, and recent messages.",
            json!({}),
            &[],
        ),
        tool(
            "plan_work",
            "Create work items for workers. Nothing is created unless the whole plan is valid.",
            json!({"items": {"type": "array", "items": {"type": "object", "properties": item_props,
                     "required": ["title", "objective", "checks"]}}}),
            &["items"],
        ),
        tool(
            "inspect_work",
            "A work item's attempts, evidence and the files its last worker changed, with diffs.",
            json!({"item": {"type": "string"}}),
            &["item"],
        ),
        tool(
            "read_worker_file",
            "Read a file in the copy of the work item's last worker.",
            json!({"item": {"type": "string"}, "path": {"type": "string"}}),
            &["item", "path"],
        ),
        tool(
            "message",
            "Send a message to a work item's worker (read in its run), to `user`, or to `rsi` \
             (your decision on its recommendations).",
            json!({"to": {"type": "string"}, "body": {"type": "string"}}),
            &["to", "body"],
        ),
        tool(
            "retry_work",
            "Give a failed, conflicting, rejected, blocked or cancelled item another attempt by a \
             new worker, with guidance. A running item is redirected: its worker is replaced. \
             `who` gives it to another kind of worker the user allows.",
            json!({"item": {"type": "string"}, "guidance": {"type": "string"}, "who": {"type": "string"}}),
            &["item", "guidance"],
        ),
        tool(
            "cancel_work",
            "Cancel a pending or running item.",
            json!({"item": {"type": "string"}}),
            &["item"],
        ),
        tool(
            "escalate",
            "Ask the user to decide something only they can decide. Work continues meanwhile.",
            json!({"question": {"type": "string"}}),
            &["question"],
        ),
        tool(
            "finish",
            "End the orchestration once the goal is met and nothing is pending or running.",
            json!({"summary": {"type": "string"}}),
            &["summary"],
        ),
    ]);
    out
}

/// Folders work may not name.
pub fn protected(repo: &Path, state_dir: &Path) -> Vec<PathBuf> {
    let mut v = vec![repo.to_path_buf(), state_dir.to_path_buf()];
    for p in [repo, state_dir] {
        if let Ok(c) = p.canonicalize()
            && !v.contains(&c)
        {
            v.push(c);
        }
    }
    v
}

/// The checks the Orchestrator may use, for its prompt and errors.
pub fn allowed_list(s: &Settings) -> String {
    let all: Vec<&String> = s
        .allowed_checks
        .iter()
        .chain(&s.integration_checks)
        .collect();
    if all.is_empty() {
        "none. Leave checks out; the user looks at each result before it is brought in".into()
    } else {
        all.iter()
            .map(|c| format!("`{c}`"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Who may work, for its prompt and errors.
pub fn workers_list(s: &Settings) -> String {
    let list = s
        .other_workers
        .iter()
        .map(|w| format!("`{w}`"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Workers: `{}` does what names nobody; in who you may also name {}",
        s.worker_model().unwrap_or("nobody"),
        if list.is_empty() {
            "nobody else".into()
        } else {
            list
        }
    )
}

fn check_who(s: &Settings, who: &str) -> Result<(), String> {
    if s.worker_allowed(who) {
        Ok(())
    } else {
        Err(format!(
            "`{who}` is not a worker the user allowed. {}",
            workers_list(s)
        ))
    }
}

async fn board_text(board: &Board) -> Result<String, String> {
    let since = board.goal_at().await.map_err(|e| e.to_string())?;
    let (earlier, items): (Vec<_>, Vec<_>) = board
        .items()
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .partition(|i| i.is_earlier(since));
    let mut out = String::new();
    if items.is_empty() {
        out.push_str("no work items for this goal yet\n");
    }
    if !earlier.is_empty() {
        out.push_str("from earlier goals:\n");
        for i in earlier.iter().rev().take(20).rev() {
            out.push_str(&format!("  {} [{}] {}\n", i.id, i.status, i.title));
        }
    }
    for i in &items {
        out.push_str(&format!(
            "{} [{}] {} (attempts {}, depends on: {}, touches: {})\n",
            i.id,
            i.status,
            i.title,
            i.attempts,
            if i.depends_on.is_empty() {
                "nothing".to_owned()
            } else {
                i.depends_on.join(", ")
            },
            if i.touches.is_empty() {
                "not said".to_owned()
            } else {
                i.touches.join(", ")
            }
        ));
        if let Some(n) = &i.note {
            out.push_str(&format!("    note: {}\n", clip(n, 400)));
        }
        if let Some(p) = &i.parent {
            out.push_str(&format!("    delegated by {p}\n"));
        }
    }
    let msgs = board.messages(10).await.map_err(|e| e.to_string())?;
    if !msgs.is_empty() {
        out.push_str("\nrecent messages:\n");
        for m in msgs {
            out.push_str(&format!(
                "  {} -> {} [{}]: {}\n",
                m.from,
                m.to,
                m.kind,
                clip(&m.body, 300)
            ));
        }
    }
    Ok(out)
}

pub(crate) fn worker_dir(state_dir: &Path, worker: &str) -> PathBuf {
    crate::dir(state_dir).join("work").join(worker)
}

/// Where a worker's copy is.
pub fn copy_of(state_dir: &Path, worker: &str) -> PathBuf {
    worker_dir(state_dir, worker).join("copy")
}

async fn inspect(env: &AgentEnv<'_>, id: &str) -> Result<String, String> {
    let item = env
        .board
        .item(id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no work item `{id}`"))?;
    let mut out = format!(
        "{} [{}] {}\nobjective: {}\nchecks: {}\nattempts: {}\n",
        item.id,
        item.status,
        item.title,
        clip(&item.objective, 2_000),
        item.checks.join(" ; "),
        item.attempts
    );
    if let Some(n) = &item.note {
        out.push_str(&format!("note: {}\n", clip(n, 2_000)));
    }
    if let Some(v) = &item.version {
        out.push_str(&format!("integrated as version {v}\n"));
    }
    for w in env
        .board
        .workers()
        .await
        .map_err(|e| e.to_string())?
        .iter()
        .filter(|w| w.item == item.id)
    {
        out.push_str(&format!(
            "worker {} [{}]: {}\n",
            w.id,
            w.status,
            clip(w.summary.as_deref().unwrap_or(""), 600)
        ));
    }
    let (Some(worker), Some(base)) = (&item.worker, &item.base_version) else {
        return Ok(out);
    };
    let copy = copy_of(env.state_dir, worker);
    let Ok(ws) = Workspace::new(&copy) else {
        out.push_str("the worker's copy is gone\n");
        return Ok(out);
    };
    let now = crate::integrate::files_of(env.vcs, &ws, &copy)?;
    let base_id = env.vcs.resolve(base).map_err(|e| e.to_string())?;
    let before = env.vcs.files(&base_id).map_err(|e| e.to_string())?;
    let changes = octopus_vcs::tree::changes(&before, &now);
    if changes.is_empty() {
        out.push_str("the worker changed no files\n");
        return Ok(out);
    }
    let mut budget = 12_000usize;
    for (label, paths) in [
        ("added", &changes.added),
        ("modified", &changes.modified),
        ("removed", &changes.removed),
    ] {
        for p in paths {
            out.push_str(&format!("{label}: {p}\n"));
            if budget > 0 && octopus_tools::is_secret_path(p) {
                out.push_str("  (content hidden: secret file)\n");
                continue;
            }
            if budget > 0 {
                let d = env
                    .vcs
                    .file_diff(&ws, Some(base), None, p)
                    .unwrap_or_default();
                let d = clip(&d, budget.min(4_000));
                budget = budget.saturating_sub(d.len());
                out.push_str(&d);
            }
        }
    }
    Ok(out)
}

async fn read_worker_file(env: &AgentEnv<'_>, args: &Value) -> Result<String, String> {
    let id = args["item"].as_str().unwrap_or("");
    let item = env
        .board
        .item(id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no work item `{id}`"))?;
    let worker = item
        .worker
        .ok_or_else(|| format!("`{id}` has had no worker yet"))?;
    let ws = Workspace::new(copy_of(env.state_dir, &worker)).map_err(|e| e.to_string())?;
    let tb = Toolbox::new(ws, ToolLimits::default()).hiding_secrets();
    let call = ToolCall {
        id: InvocationId::new(),
        provider_call_id: String::new(),
        name: "read_file".into(),
        args: json!({"path": args["path"]}),
    };
    let obs = tb.execute(&call).await;
    if matches!(obs.status, octopus_contracts::ToolStatus::Ok) {
        Ok(obs.summary)
    } else {
        Err(obs.summary)
    }
}

async fn plan(env: &AgentEnv<'_>, args: &Value) -> Result<String, String> {
    let batch: Vec<NewItem> = serde_json::from_value(args["items"].clone())
        .map_err(|e| format!("items must be a list of work items: {e}"))?;
    let protected = protected(env.repo, env.state_dir);
    let protected: Vec<&Path> = protected.iter().map(PathBuf::as_path).collect();
    for n in &batch {
        for t in [&n.title, &n.objective] {
            if let Some(why) = guard::text_refused(t, &protected) {
                return Err(format!("`{}`: {why}", n.title));
            }
        }
        if let Some(w) = n.who.as_deref().map(str::trim).filter(|w| !w.is_empty()) {
            check_who(env.settings, w)?;
        }
        // Where the user allows no command, the user looks at the result.
        let none =
            env.settings.allowed_checks.is_empty() && env.settings.integration_checks.is_empty();
        if n.checks.is_empty() && !none {
            return Err(format!(
                "`{}` has no checks: give each item commands that pass only when it is done",
                n.title
            ));
        }
        for c in &n.checks {
            // Nothing the Orchestrator writes runs as a command: a check is
            // one the user allowed, word for word.
            if !env.settings.check_allowed(c) {
                return Err(format!(
                    "`{}`: check `{c}` is not one the user allowed. Use exactly one of: {}",
                    n.title,
                    allowed_list(env.settings)
                ));
            }
            if let Some(why) =
                guard::check_refused(c).or_else(|| guard::text_refused(c, &protected))
            {
                return Err(format!("`{}`: check `{c}`: {why}", n.title));
            }
        }
    }
    let made = env
        .board
        .add_items(&batch, "orchestrator", None, 0, env.settings.max_items)
        .await
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "created {}. Workers start as dependencies and worker slots allow; you will be called \
         when something needs you.",
        made.iter()
            .map(|i| format!("{} ({})", i.id, i.title))
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

async fn run_tool(
    env: &AgentEnv<'_>,
    project: Option<&Toolbox>,
    name: &str,
    args: &Value,
    turn: &mut Turn,
) -> Result<String, String> {
    let board = env.board;
    match name {
        "read_file" | "list_dir" | "search" => {
            let tb = project.ok_or("the project folder could not be opened")?;
            let call = ToolCall {
                id: InvocationId::new(),
                provider_call_id: String::new(),
                name: name.into(),
                args: args.clone(),
            };
            let obs = tb.execute(&call).await;
            if matches!(obs.status, octopus_contracts::ToolStatus::Ok) {
                Ok(obs.summary)
            } else {
                Err(obs.summary)
            }
        }
        "board" => board_text(board).await,
        "plan_work" => plan(env, args).await,
        "inspect_work" => inspect(env, args["item"].as_str().unwrap_or("")).await,
        "read_worker_file" => read_worker_file(env, args).await,
        "message" => {
            let to = args["to"].as_str().unwrap_or("").trim();
            let body = args["body"].as_str().unwrap_or("").trim();
            if body.is_empty() {
                return Err("a message needs a body".into());
            }
            let other = to == "user" || to == "rsi";
            if !other && board.item(to).await.map_err(|e| e.to_string())?.is_none() {
                return Err(format!(
                    "`{to}` is not a work item; address a work item id, `user` or `rsi`"
                ));
            }
            let kind = match to {
                "user" => "escalation",
                "rsi" => "decision",
                _ => "direction",
            };
            board
                .send("orchestrator", to, kind, body, (!other).then_some(to))
                .await
                .map_err(|e| e.to_string())?;
            Ok(format!("sent to {to}"))
        }
        "retry_work" => {
            let id = args["item"].as_str().unwrap_or("").trim();
            let guidance = args["guidance"].as_str().unwrap_or("").trim();
            let protected = protected(env.repo, env.state_dir);
            let protected: Vec<&Path> = protected.iter().map(PathBuf::as_path).collect();
            if let Some(why) = guard::text_refused(guidance, &protected) {
                return Err(why);
            }
            let item = board
                .item(id)
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("no work item `{id}`"))?;
            let who = args["who"].as_str().map(str::trim).unwrap_or_default();
            if !who.is_empty() {
                check_who(env.settings, who)?;
                if item.status.is_terminal() || item.status == Status::Running {
                    board.assign(id, who).await.map_err(|e| e.to_string())?;
                }
            }
            let cap = env.settings.max_attempts + 2;
            if item.status == Status::Running {
                // A redirect: the worker is replaced with one that has the
                // new direction. The supervisor stops the old one.
                board
                    .update(id, Some(Some(guidance)), None)
                    .await
                    .map_err(|e| e.to_string())?;
                board
                    .event("redirect", Some(id), json!({"guidance": guidance}))
                    .await
                    .map_err(|e| e.to_string())?;
                return Ok(format!(
                    "{id} will be redirected: its worker is stopped and a new one starts with \
                     the guidance"
                ));
            }
            if board
                .retry(id, Some(guidance), cap)
                .await
                .map_err(|e| e.to_string())?
            {
                board
                    .event("retry", Some(id), json!({"guidance": guidance}))
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(format!("{id} is queued for a new worker"))
            } else {
                Err(format!("{id} is {}, which cannot be retried", item.status))
            }
        }
        "cancel_work" => {
            let id = args["item"].as_str().unwrap_or("").trim();
            if board
                .transition(
                    id,
                    &[Status::Pending, Status::Running, Status::AwaitingApproval],
                    Status::Cancelled,
                    Some("cancelled by the Orchestrator"),
                )
                .await
                .map_err(|e| e.to_string())?
            {
                board
                    .event("cancelled", Some(id), json!({"by": "orchestrator"}))
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(format!("{id} is cancelled"))
            } else {
                Err(format!("{id} is not pending, running or awaiting approval"))
            }
        }
        "escalate" => {
            let q = args["question"].as_str().unwrap_or("").trim();
            if q.is_empty() {
                return Err("an escalation needs a question".into());
            }
            board
                .send("orchestrator", "user", "escalation", q, None)
                .await
                .map_err(|e| e.to_string())?;
            board
                .event("escalation", None, json!({"question": q}))
                .await
                .map_err(|e| e.to_string())?;
            Ok("the user has been asked; continue with what does not depend on the answer".into())
        }
        "finish" => {
            let busy: Vec<String> = board
                .items()
                .await
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter(|i| !i.status.is_terminal())
                .map(|i| format!("{} [{}]", i.id, i.status))
                .collect();
            if !busy.is_empty() {
                return Err(format!(
                    "work is still open: {}. Wait for it, or cancel it first",
                    busy.join(", ")
                ));
            }
            let s = args["summary"].as_str().unwrap_or("").trim().to_owned();
            turn.finished = Some(if s.is_empty() { "finished".into() } else { s });
            Ok("recorded".into())
        }
        other => {
            let shown = clip(&octopus_core::skill_assist::printable(other, false), 64);
            turn.refused.push(shown.clone());
            board
                .event(
                    "policy_violation",
                    None,
                    json!({"agent": "orchestrator", "tool": shown}),
                )
                .await
                .map_err(|e| e.to_string())?;
            Err(format!(
                "`{shown}` is not available: the Orchestrator never changes the project itself. \
                 Plan the change as work (plan_work); a worker makes it in its own copy and \
                 Octopus integrates it once verified"
            ))
        }
    }
}

/// One invocation: `prompt` is what happened since the last one. The
/// conversation carries over between invocations.
pub async fn invoke(
    provider: &dyn ModelProvider,
    conversation: &mut Vec<Message>,
    prompt: &str,
    env: &AgentEnv<'_>,
    tokens_left: u64,
) -> Turn {
    let tools = tools();
    let project = Workspace::new(env.repo)
        .ok()
        .map(|ws| Toolbox::new(ws, ToolLimits::default()).hiding_secrets());
    let mut turn = Turn::default();
    conversation.push(Message::user_text(prompt));
    for n in 0.. {
        fit(conversation, ROOM);
        if n >= env.settings.max_turns {
            turn.stopped = Some(format!("stopped after {} turns", env.settings.max_turns));
            break;
        }
        if turn.usage.tokens_in + turn.usage.tokens_out >= tokens_left {
            turn.stopped = Some("the Orchestrator's token budget is spent".into());
            break;
        }
        let req = ModelRequest {
            system: SYSTEM.into(),
            messages: conversation.clone(),
            tools: tools.clone(),
            max_output_tokens: env.settings.max_output_tokens,
        };
        let resp = match provider.complete(&req).await {
            Ok(r) => r,
            Err(e) => {
                let why = format!("model call failed: {e}");
                turn.again = may_pass(&e);
                turn.did = n > 0;
                turn.stopped = Some(why.clone());
                turn.failed = Some(why);
                break;
            }
        };
        turn.usage.add(&resp.usage);
        conversation.push(resp.to_message());
        if resp.tool_calls.is_empty() {
            turn.text = resp.text;
            break;
        }
        // What it says while it hands work out is for the user; what it
        // says while it only looks is not worth their time, and what it
        // says as it finishes is in the summary.
        let does = |name: &str| {
            !matches!(
                name,
                "read_file" | "list_dir" | "search" | "board" | "inspect_work" | "read_worker_file"
            )
        };
        let text = resp.text.trim();
        if !text.is_empty()
            && resp
                .tool_calls
                .iter()
                .any(|c| does(&c.name) && !resp.cut(c))
            && !resp.tool_calls.iter().any(|c| c.name == "finish")
        {
            // The work itself matters more than the word about it.
            let _ = env
                .board
                .send("orchestrator", "user", "said", text, None)
                .await;
        }
        let mut results = Vec::new();
        for tc in &resp.tool_calls {
            let (content, is_error) = if resp.cut(tc) {
                (octopus_providers::CUT.into(), true)
            } else {
                match run_tool(env, project.as_ref(), &tc.name, &tc.args, &mut turn).await {
                    Ok(s) => (clip(&s, 24_000), false),
                    Err(e) => (clip(&e, 8_000), true),
                }
            };
            results.push(Block::ToolResult {
                id: tc.id.clone(),
                name: tc.name.clone(),
                content,
                is_error,
            });
        }
        conversation.push(Message {
            role: Role::User,
            content: results,
        });
        if turn.finished.is_some() {
            break;
        }
    }
    // A conversation may not end on unanswered tool results.
    if conversation.last().is_some_and(|m| m.role == Role::User) && turn.text.is_empty() {
        conversation.push(Message {
            role: Role::Assistant,
            content: vec![Block::Text {
                text: "(waiting for events)".into(),
            }],
        });
    }
    turn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_conversation_loses_what_can_be_read_again_first() {
        let user = |t: &str| Message::user_text(t);
        let answer = |n: usize| Message {
            role: Role::User,
            content: vec![Block::ToolResult {
                id: n.to_string(),
                name: "read_file".into(),
                content: "x".repeat(1_000),
                is_error: false,
            }],
        };
        let asks = |n: usize| Message {
            role: Role::Assistant,
            content: vec![Block::ToolUse {
                id: n.to_string(),
                name: "read_file".into(),
                input: json!({"path": "a"}),
                meta: None,
            }],
        };
        let mut talk = Vec::new();
        for n in 0..20 {
            talk.extend([user(&format!("event {n}")), asks(n), answer(n)]);
        }
        let mut same = talk.clone();
        fit(&mut same, 100_000);
        assert_eq!(same, talk, "it fits");

        // Old answers go, what was said stays.
        let mut some = talk.clone();
        fit(&mut some, 15_000);
        assert_eq!(some.len(), talk.len());
        assert_eq!(some[0], talk[0]);
        assert_eq!(some.last(), talk.last(), "the newest is whole");
        assert!(some.iter().map(size).sum::<usize>() <= 7_500);

        // Then the oldest part, and it still starts with what was said.
        let mut few = talk.clone();
        fit(&mut few, 3_000);
        assert!(few.len() < talk.len());
        let Block::Text { text } = &few[0].content[0] else {
            panic!("starts with {:?}", few[0]);
        };
        assert!(text.contains("left out") && text.contains("event"));
    }
}
