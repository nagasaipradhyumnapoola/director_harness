//! The message bus as a worker sees it (spec §51, §52): tools added to the
//! worker's run to message other agents of the plan, read what was sent to
//! it, and delegate part of its work to a subagent.
//!
//! Messages are real board entries another agent reads in its own run; a
//! worker never answers for another. The bus is permission-aware: a worker
//! may address the Orchestrator and the items of its own plan, never
//! itself, and only up to a message limit, so two agents cannot keep each
//! other going (loop protection).

use std::path::PathBuf;

use director_contracts::ToolSpec;
use director_core::context::HostTools;
use serde_json::{Value, json};

use crate::{board::Board, board::NewItem, guard, settings::Settings};

const KINDS: &[&str] = &[
    "question", "answer", "status", "handoff", "artifact", "report",
];

#[derive(Debug)]
pub struct WorkerBus {
    pub board: Board,
    /// The item this worker works on; its address on the bus.
    pub item: String,
    pub worker: String,
    pub depth: u32,
    pub settings: Settings,
    /// Folders work may not name (see [`guard::text_refused`]).
    pub protected: Vec<PathBuf>,
}

fn spec(name: &str, description: &str, props: Value, required: &[&str]) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema: json!({"type": "object", "properties": props, "required": required}),
    }
}

impl WorkerBus {
    async fn send(&self, args: &Value) -> Result<String, String> {
        let to = args["to"].as_str().unwrap_or("").trim();
        let kind = args["kind"].as_str().unwrap_or("status").trim();
        let body = args["body"].as_str().unwrap_or("").trim();
        if body.is_empty() {
            return Err("a message needs a body".into());
        }
        if body.len() > 8_000 {
            return Err("a message is limited to 8000 characters".into());
        }
        if !KINDS.contains(&kind) {
            return Err(format!("kind must be one of {}", KINDS.join(", ")));
        }
        if to == self.item || to == self.worker {
            return Err("a worker cannot message itself".into());
        }
        let known = to == "orchestrator"
            || self
                .board
                .item(to)
                .await
                .map_err(|e| e.to_string())?
                .is_some();
        if !known {
            return Err(format!(
                "`{to}` is not on this plan; address `orchestrator` or a work item id"
            ));
        }
        let sent = self
            .board
            .sent_by(&self.item)
            .await
            .map_err(|e| e.to_string())?;
        if sent >= self.settings.max_messages_per_worker {
            return Err(format!(
                "this work item has sent {sent} messages, the limit; finish the work or report \
                 what blocks it when you finish"
            ));
        }
        self.board
            .send(&self.item, to, kind, body, Some(&self.item))
            .await
            .map_err(|e| e.to_string())?;
        if to == "orchestrator" && kind == "question" {
            self.board
                .event("agent_question", Some(&self.item), json!({"body": body}))
                .await
                .map_err(|e| e.to_string())?;
        }
        Ok(format!(
            "sent to {to}. Its answer, if any, arrives as a message: call read_messages later."
        ))
    }

    async fn read(&self) -> Result<String, String> {
        let msgs = self
            .board
            .take_inbox(&self.item)
            .await
            .map_err(|e| e.to_string())?;
        if msgs.is_empty() {
            return Ok("no new messages".into());
        }
        Ok(msgs
            .iter()
            .map(|m| format!("[{}] from {}: {}", m.kind, m.from, m.body))
            .collect::<Vec<_>>()
            .join("\n"))
    }

    async fn delegate(&self, args: &Value) -> Result<String, String> {
        if self.depth >= self.settings.max_depth {
            return Err(format!(
                "delegation is limited to depth {}; do this part yourself",
                self.settings.max_depth
            ));
        }
        let new: NewItem = serde_json::from_value(json!({
            "title": args["title"], "objective": args["objective"],
            "checks": args.get("checks").cloned().unwrap_or(json!([])),
            "touches": args.get("touches").cloned().unwrap_or(json!([])),
        }))
        .map_err(|e| format!("delegate needs title, objective and checks: {e}"))?;
        let protected: Vec<&std::path::Path> =
            self.protected.iter().map(PathBuf::as_path).collect();
        for t in [&new.title, &new.objective] {
            if let Some(why) = guard::text_refused(t, &protected) {
                return Err(why);
            }
        }
        if new.checks.is_empty() {
            return Err("give the delegated item checks that pass only when it is done".into());
        }
        for c in &new.checks {
            // A worker's text is a model's text: as for the Orchestrator,
            // a check is one the user allowed, word for word.
            if !self.settings.check_allowed(c) {
                return Err(format!(
                    "check `{c}` is not one the user allowed. Use exactly one of: {}",
                    crate::agent::allowed_list(&self.settings)
                ));
            }
            if let Some(why) =
                guard::check_refused(c).or_else(|| guard::text_refused(c, &protected))
            {
                return Err(why);
            }
        }
        let made = self
            .board
            .add_items(
                std::slice::from_ref(&new),
                &self.worker,
                Some(&self.item),
                self.depth + 1,
                self.settings.max_items,
            )
            .await
            .map_err(|e| e.to_string())?;
        let id = &made[0].id;
        Ok(format!(
            "delegated as {id}. A subagent works on it in its own copy; its completion report \
             arrives as a message to {}. Do not wait for it: finish your own part.",
            self.item
        ))
    }
}

#[director_providers::async_trait]
impl HostTools for WorkerBus {
    fn specs(&self) -> Vec<ToolSpec> {
        let mut v = vec![
            spec(
                "send_message",
                "Send a structured message to another agent of this plan: `orchestrator`, or a \
                 work item id such as t3. The recipient reads it in its own run.",
                json!({
                    "to": {"type": "string"},
                    "kind": {"type": "string", "enum": KINDS},
                    "body": {"type": "string"}
                }),
                &["to", "kind", "body"],
            ),
            spec(
                "read_messages",
                "Read messages sent to this work item since the last call.",
                json!({}),
                &[],
            ),
        ];
        if self.depth < self.settings.max_depth {
            v.push(spec(
                "delegate",
                "Hand a separable part of this work to a subagent, which works in its own copy \
                 and is integrated on its own once verified.",
                json!({
                    "title": {"type": "string"},
                    "objective": {"type": "string", "description": "Complete, self-contained instructions."},
                    "checks": {"type": "array", "items": {"type": "string"},
                               "description": "Commands that must pass, relative to the project root."},
                    "touches": {"type": "array", "items": {"type": "string"},
                                "description": "Files and folders it will change."}
                }),
                &["title", "objective"],
            ));
        }
        v
    }

    async fn call(&self, name: &str, args: &Value) -> (String, bool) {
        let r = match name {
            "send_message" => self.send(args).await,
            "read_messages" => self.read().await,
            "delegate" => self.delegate(args).await,
            other => Err(format!("`{other}` is not a bus tool")),
        };
        match r {
            Ok(s) => (s, false),
            Err(e) => (e, true),
        }
    }
}
