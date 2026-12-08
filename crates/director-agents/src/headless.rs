//! Runs an external agent CLI non-interactively and streams its output.

use std::{path::Path, process::Stdio, time::Duration};

use director_contracts::Usage;
use serde::Serialize;
use serde_json::Value;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    sync::mpsc,
};

use crate::{
    AgentError,
    registry::{AgentSpec, OutputDialect},
};

/// How much the external agent may do without asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentPermissions {
    /// Edit files in the workspace; anything else follows the CLI's defaults.
    #[default]
    Edits,
    /// Bypass the CLI's approval prompts entirely.
    Full,
}

#[derive(Debug, Clone)]
pub struct AgentInvocation<'a> {
    pub prompt: &'a str,
    pub model: Option<&'a str>,
    pub permissions: AgentPermissions,
    pub timeout: Duration,
}

/// One line of agent output, parsed when it is JSON.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AgentLine {
    pub raw: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub json: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AgentOutcome {
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    /// The agent's final answer, best effort.
    pub final_text: String,
    pub usage: Usage,
    /// Tail of stderr, for diagnosing failures.
    pub stderr_tail: String,
}

/// Builds the argument list for a headless run.
pub fn build_args(spec: &AgentSpec, inv: &AgentInvocation<'_>) -> Result<Vec<String>, AgentError> {
    let h = spec.headless.ok_or(AgentError::NoHeadless(spec.id))?;
    let fill = |a: &&str| {
        a.replace("{prompt}", inv.prompt)
            .replace("{model}", inv.model.unwrap_or_default())
    };
    let mut args: Vec<String> = h.args.iter().map(fill).collect();
    if inv.model.is_some() {
        if h.model_args.is_empty() {
            return Err(AgentError::NoModelFlag(spec.id));
        }
        args.extend(h.model_args.iter().map(fill));
    }
    let perm = match inv.permissions {
        AgentPermissions::Edits => h.edit_args,
        AgentPermissions::Full => h.full_args,
    };
    args.extend(perm.iter().map(|s| (*s).to_owned()));
    Ok(args)
}

/// Runs the agent in `cwd`, sending each stdout line to `lines`.
/// The process tree is killed on timeout.
pub async fn run(
    spec: &AgentSpec,
    exe: &Path,
    cwd: &Path,
    inv: &AgentInvocation<'_>,
    lines: mpsc::UnboundedSender<AgentLine>,
) -> Result<AgentOutcome, AgentError> {
    let args = build_args(spec, inv)?;
    let output = spec.headless.map_or(OutputDialect::Text, |h| h.output);
    // npm installs agents on Windows as .cmd wrappers; start what they wrap.
    let mut cmd = crate::shim::command(exe, &args);
    // Agents keep their own logins and API keys: env is passed through as-is.
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd
        .spawn()
        .map_err(|e| AgentError::Spawn(spec.id, e.to_string()))?;
    let pid = child.id();
    let stdout = child.stdout.take();
    let mut stderr = child.stderr.take();

    let mut acc = Accumulator::new(output);
    let work = async {
        let read_err = async {
            let mut buf = Vec::new();
            if let Some(s) = stderr.as_mut() {
                let _ = s.read_to_end(&mut buf).await;
            }
            buf
        };
        let read_out = async {
            if let Some(out) = stdout {
                let mut reader = BufReader::new(out).lines();
                while let Ok(Some(raw)) = reader.next_line().await {
                    let json = serde_json::from_str::<Value>(&raw)
                        .ok()
                        .filter(Value::is_object);
                    acc.feed(&raw, json.as_ref());
                    let _ = lines.send(AgentLine { raw, json });
                }
            }
        };
        let (err, ()) = tokio::join!(read_err, read_out);
        let status = child.wait().await;
        (status, err)
    };

    match tokio::time::timeout(inv.timeout, work).await {
        Ok((status, err)) => {
            let status = status.map_err(|e| AgentError::Spawn(spec.id, e.to_string()))?;
            Ok(acc.finish(status.code(), false, &err))
        }
        Err(_) => {
            if let Some(pid) = pid {
                director_tools::kill_tree(pid).await;
            }
            Ok(acc.finish(None, true, &[]))
        }
    }
}

/// Pulls the final text and usage out of the output stream.
struct Accumulator {
    dialect: OutputDialect,
    last_text: String,
    plain: String,
    usage: Usage,
}

impl Accumulator {
    const fn new(dialect: OutputDialect) -> Self {
        Self {
            dialect,
            last_text: String::new(),
            plain: String::new(),
            usage: Usage {
                model_calls: 0,
                tokens_in: 0,
                tokens_out: 0,
                tokens_cached: 0,
                cost_usd_estimate: 0.0,
                wall_ms: 0,
            },
        }
    }

    fn feed(&mut self, raw: &str, json: Option<&Value>) {
        let Some(v) = json else {
            self.plain.push_str(raw);
            self.plain.push('\n');
            return;
        };
        let n = |u: &Value, k: &str| u[k].as_u64().unwrap_or(0);
        match self.dialect {
            OutputDialect::ClaudeStreamJson if v["type"] == "result" => {
                if let Some(t) = v["result"].as_str() {
                    self.last_text = t.to_owned();
                }
                let u = &v["usage"];
                self.usage.tokens_in = n(u, "input_tokens")
                    + n(u, "cache_read_input_tokens")
                    + n(u, "cache_creation_input_tokens");
                self.usage.tokens_out = n(u, "output_tokens");
                self.usage.tokens_cached = n(u, "cache_read_input_tokens");
                self.usage.model_calls = u32::try_from(n(v, "num_turns")).unwrap_or(0);
                self.usage.cost_usd_estimate = v["total_cost_usd"].as_f64().unwrap_or(0.0);
            }
            OutputDialect::CodexJsonl
                if v["type"] == "item.completed" && v["item"]["type"] == "agent_message" =>
            {
                self.last_text = v["item"]["text"].as_str().unwrap_or_default().to_owned();
            }
            OutputDialect::CodexJsonl if v["type"] == "turn.completed" => {
                let u = &v["usage"];
                self.usage.tokens_in += n(u, "input_tokens");
                self.usage.tokens_out += n(u, "output_tokens");
                self.usage.tokens_cached += n(u, "cached_input_tokens");
                self.usage.model_calls += 1;
            }
            OutputDialect::GenericJsonl => {
                // Best effort: remember the last string that looks like an answer.
                for key in ["result", "response", "text", "content"] {
                    if let Some(t) = v[key].as_str().filter(|t| !t.is_empty()) {
                        self.last_text = t.to_owned();
                        break;
                    }
                }
            }
            _ => {}
        }
    }

    fn finish(self, exit_code: Option<i32>, timed_out: bool, stderr: &[u8]) -> AgentOutcome {
        let err = String::from_utf8_lossy(stderr);
        let (stderr_tail, _) = director_tools::bound(&err, 4000);
        let final_text = if self.last_text.is_empty() {
            director_tools::bound(&self.plain, 8000).0
        } else {
            self.last_text
        };
        AgentOutcome {
            exit_code,
            timed_out,
            final_text,
            usage: self.usage,
            stderr_tail,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::find;

    #[test]
    fn builds_claude_args_with_model_and_edit_permissions() {
        let spec = find("claude").expect("claude");
        let inv = AgentInvocation {
            prompt: "fix the bug",
            model: Some("sonnet"),
            permissions: AgentPermissions::Edits,
            timeout: Duration::from_secs(1),
        };
        let args = build_args(spec, &inv).expect("args");
        assert_eq!(args[..2], ["-p".to_owned(), "fix the bug".to_owned()]);
        assert!(args.windows(2).any(|w| w == ["--model", "sonnet"]));
        assert!(
            args.windows(2)
                .any(|w| w == ["--permission-mode", "acceptEdits"])
        );
        assert!(!args.iter().any(|a| a.contains("dangerously")));
    }

    #[test]
    fn detect_only_agents_cannot_run_headless() {
        let spec = find("trae").expect("trae");
        let inv = AgentInvocation {
            prompt: "x",
            model: None,
            permissions: AgentPermissions::Edits,
            timeout: Duration::from_secs(1),
        };
        assert!(matches!(
            build_args(spec, &inv),
            Err(AgentError::NoHeadless(_))
        ));
    }

    #[test]
    fn reads_claude_result_and_codex_usage() {
        let mut a = Accumulator::new(OutputDialect::ClaudeStreamJson);
        let v = serde_json::json!({"type":"result","result":"done","num_turns":3,"total_cost_usd":0.12,"usage":{"input_tokens":10,"output_tokens":4,"cache_read_input_tokens":90}});
        a.feed("", Some(&v));
        let o = a.finish(Some(0), false, b"");
        assert_eq!(
            (
                o.final_text.as_str(),
                o.usage.tokens_in,
                o.usage.model_calls
            ),
            ("done", 100, 3)
        );

        let mut c = Accumulator::new(OutputDialect::CodexJsonl);
        c.feed("", Some(&serde_json::json!({"type":"item.completed","item":{"type":"agent_message","text":"patched"}})));
        c.feed("", Some(&serde_json::json!({"type":"turn.completed","usage":{"input_tokens":50,"cached_input_tokens":20,"output_tokens":5}})));
        let o = c.finish(Some(0), false, b"");
        assert_eq!(
            (o.final_text.as_str(), o.usage.tokens_cached),
            ("patched", 20)
        );
    }
}
