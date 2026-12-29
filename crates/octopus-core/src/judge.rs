//! Independent judges (spec §20): a model through Octopus's own read-only
//! loop, or an agent CLI the user already has, in its read-only mode. Used by
//! the code review stage and by the requirement evaluator.
//!
//! A judge sees what it is asked about and the repository, never the
//! implementer's conversation. It answers with one JSON object, either
//! through a submit tool (models) or at the end of its text (agent CLIs).

use std::{path::PathBuf, time::Duration};

use octopus_agents::{AgentInvocation, AgentPermissions, AgentSpec};
use octopus_contracts::{InvocationId, Pricing, ToolCall, ToolSpec, ToolStatus, Usage};
use octopus_providers::{Block, Message, ModelProvider, ModelRequest, Role};
use octopus_tools::{Toolbox, digest_async};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::kernel::Kernel;

/// Model calls one judgement may use (reads plus the final submission).
const MAX_ROUNDS: usize = 10;
const READ_ONLY_TOOLS: &[&str] = &["read_file", "list_dir", "search"];

/// Who judges: a model through Octopus's own loop, or an agent CLI the
/// user already has (in its read-only mode).
pub enum Reviewer<'a> {
    Model(&'a dyn ModelProvider),
    Agent(AgentReviewer),
}

pub struct AgentReviewer {
    pub spec: &'static AgentSpec,
    pub exe: PathBuf,
    pub model: Option<String>,
    /// Upper bound for one judgement; the run's wall-time budget can lower it.
    pub timeout: Duration,
}

impl Reviewer<'_> {
    pub fn name(&self) -> String {
        match self {
            Self::Model(p) => p.model_ref().to_owned(),
            Self::Agent(a) => match &a.model {
                Some(m) => format!("agent/{}/{m}", a.spec.id),
                None => format!("agent/{}", a.spec.id),
            },
        }
    }
}

/// Model settings for one judgement.
#[derive(Debug, Clone, Copy)]
pub struct ReviewSettings {
    pub max_output_tokens: u32,
    pub pricing: Option<Pricing>,
}

/// One question for a judge.
pub(crate) struct Ask<'a> {
    /// System prompt for the model path.
    pub system: &'a str,
    /// Prefix for agent CLIs: read-only rule and the JSON answer format.
    pub agent_preamble: &'a str,
    pub prompt: String,
    /// Tool the model calls with its answer.
    pub submit: ToolSpec,
    /// The answer object must hold an array under this key.
    pub key: &'a str,
    /// Used in error messages, e.g. "reviewer".
    pub role: &'a str,
}

/// What a judge said, what it cost, and whether it touched the workspace.
pub(crate) struct Answer {
    pub value: Result<Value, String>,
    pub usage: Usage,
    /// The agent changed files despite its read-only mode. Its answer is
    /// discarded, and the run must treat its evidence as stale.
    pub workspace_changed: bool,
}

pub(crate) async fn ask(
    kernel: &Kernel,
    toolbox: &Toolbox,
    who: &Reviewer<'_>,
    q: &Ask<'_>,
    settings: ReviewSettings,
    cancel: &CancellationToken,
) -> Answer {
    match who {
        Reviewer::Model(p) => {
            let mut usage = Usage::default();
            let value = ask_model(kernel, toolbox, *p, q, settings, cancel, &mut usage).await;
            Answer {
                value,
                usage,
                workspace_changed: false,
            }
        }
        Reviewer::Agent(a) => ask_agent(kernel, toolbox, a, q, cancel).await,
    }
}

async fn ask_model(
    kernel: &Kernel,
    toolbox: &Toolbox,
    provider: &dyn ModelProvider,
    q: &Ask<'_>,
    settings: ReviewSettings,
    cancel: &CancellationToken,
    usage: &mut Usage,
) -> Result<Value, String> {
    // Reads go through a toolbox that refuses secret-looking files.
    let reader = toolbox.hiding_secrets();
    let mut tools: Vec<ToolSpec> = Toolbox::specs()
        .into_iter()
        .filter(|t| READ_ONLY_TOOLS.contains(&t.name.as_str()))
        .collect();
    tools.push(q.submit.clone());
    let submit = q.submit.name.as_str();
    let mut conversation = vec![Message::user_text(q.prompt.clone())];

    for round in 0..MAX_ROUNDS {
        if cancel.is_cancelled() {
            return Err("cancelled".into());
        }
        if out_of_budget(kernel, usage) {
            return Err(format!("budget exhausted before the {} finished", q.role));
        }
        if round == MAX_ROUNDS - 1 {
            conversation.push(Message::user_text(format!(
                "Out of reading rounds. Call {submit} now with what you have."
            )));
        }
        let req = ModelRequest {
            system: q.system.to_owned(),
            messages: conversation.clone(),
            tools: tools.clone(),
            max_output_tokens: settings.max_output_tokens,
        };
        let resp = tokio::select! {
            r = provider.complete(&req) => r,
            () = cancel.cancelled() => return Err("cancelled".into()),
        };
        let resp = resp.map_err(|e| format!("{} call failed: {e}", q.role))?;
        let mut u = resp.usage;
        if let Some(p) = settings.pricing {
            u.cost_usd_estimate = p.cost(&u);
        }
        usage.add(&u);
        conversation.push(resp.to_message());

        if let Some(tc) = resp
            .tool_calls
            .iter()
            .find(|t| t.name == submit && !resp.cut(t))
        {
            return Ok(tc.args.clone());
        }
        if resp.tool_calls.is_empty() {
            // Some models answer in text; accept a JSON object if there is one.
            if let Some(v) = json_in_text(&resp.text, q.key) {
                return Ok(v);
            }
            conversation.push(Message::user_text(format!(
                "Call {submit} with your answer."
            )));
            continue;
        }

        let mut results = Vec::with_capacity(resp.tool_calls.len());
        for tc in &resp.tool_calls {
            let (content, is_error) = if resp.cut(tc) {
                (octopus_providers::CUT.into(), true)
            } else if READ_ONLY_TOOLS.contains(&tc.name.as_str()) {
                let call = ToolCall {
                    id: InvocationId::new(),
                    provider_call_id: tc.id.clone(),
                    name: tc.name.clone(),
                    args: tc.args.clone(),
                };
                let obs = reader.execute(&call).await;
                (obs.summary, obs.status != ToolStatus::Ok)
            } else {
                (
                    format!("`{}` is not available to the {}", tc.name, q.role),
                    true,
                )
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
    }
    Err(format!("the {} never submitted an answer", q.role))
}

/// An agent CLI in its read-only mode. Its own "read-only" is not trusted:
/// the workspace contents are hashed before and after.
async fn ask_agent(
    kernel: &Kernel,
    toolbox: &Toolbox,
    a: &AgentReviewer,
    q: &Ask<'_>,
    cancel: &CancellationToken,
) -> Answer {
    let ws = toolbox.workspace();
    let before = digest_async(ws).await;
    let prompt = format!("{}\n\n{}", q.agent_preamble, q.prompt);
    let timeout = kernel
        .budget()
        .remaining()
        .max_wall_ms
        .map_or(a.timeout, |ms| a.timeout.min(Duration::from_millis(ms)));
    let inv = AgentInvocation {
        env: &[],
        mcp: None,
        resume: None,
        effort: None,
        prompt: &prompt,
        model: a.model.as_deref(),
        permissions: AgentPermissions::ReadOnly,
        timeout,
    };
    let (lines, _ignored) = mpsc::unbounded_channel();
    let run = octopus_agents::run(a.spec, &a.exe, ws.root(), &inv, lines);
    let outcome = tokio::select! {
        r = run => r,
        () = cancel.cancelled() => Err(octopus_agents::AgentError::Spawn(a.spec.id, "cancelled".into())),
    };
    let workspace_changed = digest_async(ws).await.root != before.root;
    let mut answer = Answer {
        value: Err(String::new()),
        usage: Usage::default(),
        workspace_changed,
    };
    let out = match outcome {
        Ok(o) => o,
        Err(e) => {
            answer.value = Err(e.to_string());
            return answer;
        }
    };
    answer.usage = out.usage;
    answer.value = if workspace_changed {
        Err(format!(
            "the {} changed the workspace in read-only mode; its answer is not used",
            q.role
        ))
    } else if out.timed_out {
        Err(format!("the {} timed out", q.role))
    } else if out.exit_code != Some(0) {
        let (tail, _) = octopus_tools::bound(out.stderr_tail.trim(), 300);
        Err(format!(
            "the {} exited with {:?}: {tail}",
            q.role, out.exit_code
        ))
    } else {
        json_in_text(&out.final_text, q.key).ok_or_else(|| {
            format!(
                "the {}'s answer had no JSON object with `{}`",
                q.role, q.key
            )
        })
    };
    answer
}

/// A judgement is charged to the run only once it ends; until then its
/// spending is counted here so it cannot run past the run's limits.
fn out_of_budget(kernel: &Kernel, spent: &Usage) -> bool {
    if kernel.budget().exhausted().is_some() {
        return true;
    }
    let left = kernel.budget().remaining();
    left.max_model_calls.is_some_and(|n| spent.model_calls >= n)
        || left.max_tokens.is_some_and(|n| spent.total_tokens() >= n)
        || left
            .max_cost_usd
            .is_some_and(|c| spent.cost_usd_estimate >= c)
}

/// Finds the answer object in a text reply: the first `{` from which the
/// rest of the text, up to the last `}`, parses as an object holding an
/// array under `key`. Braces in prose or code before it are skipped.
pub(crate) fn json_in_text(text: &str, key: &str) -> Option<Value> {
    let end = text.rfind('}')?;
    text.char_indices()
        .filter(|&(i, c)| c == '{' && i < end)
        .find_map(|(i, _)| {
            serde_json::from_str::<Value>(&text[i..=end])
                .ok()
                .filter(|v| v.get(key).is_some_and(Value::is_array))
        })
}
