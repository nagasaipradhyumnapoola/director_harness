//! Runs an external agent CLI non-interactively and streams its output.

use octopus_contracts::managed;
use std::{ffi::OsString, path::Path, process::Stdio, time::Duration};

use octopus_contracts::Usage;
use serde::Serialize;
use serde_json::Value;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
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
    /// Read and think only: used for code review.
    ReadOnly,
}

#[derive(Debug, Clone)]
pub struct AgentInvocation<'a> {
    pub prompt: &'a str,
    pub model: Option<&'a str>,
    /// How long it thinks, in the agent's own words.
    pub effort: Option<&'a str>,
    pub permissions: AgentPermissions,
    pub timeout: Duration,
    /// Added to the agent's environment: the folder of the account it runs
    /// as (ADR-044).
    pub env: &'a [(String, OsString)],
    /// MCP servers the user added for every agent (ADR-045). Never given to
    /// a read-only (review) run: the repository it reads is untrusted.
    pub mcp: Option<&'a crate::mcp::Registry>,
    /// Goes on with this earlier session of the agent instead of a new
    /// one; see [`can_resume`].
    pub resume: Option<&'a str>,
}

/// Whether Octopus knows how to go on with a session of this agent.
pub fn can_resume(id: &str) -> bool {
    matches!(id, "claude" | "codex")
}

/// A session's id as an argument: it can be nothing else.
pub fn valid_session(id: &str) -> bool {
    (8..=80).contains(&id.len())
        && !id.starts_with('-')
        && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

impl AgentInvocation<'_> {
    /// The servers this run gets: none for a review.
    pub fn servers(&self) -> Option<&std::collections::BTreeMap<String, crate::mcp::McpServer>> {
        self.mcp
            .map(|r| &r.servers)
            .filter(|s| !s.is_empty() && self.permissions != AgentPermissions::ReadOnly)
    }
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
    /// The agent's own id of this session, when it says one.
    pub session: Option<String>,
}

/// What a chat wants of a run beyond what any other does.
#[derive(Debug, Clone, Default)]
pub struct Extra {
    /// More options. Where the agent goes on with a session by a command of
    /// its own, they are that command's.
    pub args: Vec<String>,
    /// Instead of the arguments for the permissions.
    pub permissions: Option<Vec<String>>,
    /// Starts a new session with all of the one that is gone on with.
    pub fork: bool,
    /// What goes to its stdin instead of the prompt.
    pub stdin: Option<String>,
}

/// Builds the argument list for a headless run.
pub fn build_args(spec: &AgentSpec, inv: &AgentInvocation<'_>) -> Result<Vec<String>, AgentError> {
    build_with(spec, inv, &Extra::default())
}

pub(crate) fn build_with(
    spec: &AgentSpec,
    inv: &AgentInvocation<'_>,
    extra: &Extra,
) -> Result<Vec<String>, AgentError> {
    let h = spec.headless.ok_or(AgentError::NoHeadless(spec.id))?;
    let fill = |a: &&str| {
        a.replace("{prompt}", inv.prompt)
            .replace("{model}", inv.model.unwrap_or_default())
    };
    let mut args: Vec<String> = Vec::new();
    for a in h.args {
        match (*a, h.stdin_prompt) {
            ("{prompt}", Some(instead)) => args.extend(instead.iter().map(|s| (*s).to_owned())),
            _ => args.push(fill(a)),
        }
    }
    if inv.model.is_some() {
        if h.model_args.is_empty() {
            return Err(AgentError::NoModelFlag(spec.id));
        }
        args.extend(h.model_args.iter().map(fill));
    }
    if let Some(e) = inv.effort {
        args.extend(
            crate::choices::effort_args(spec, e).map_err(|_| AgentError::NoEffort(spec.id))?,
        );
    }
    let perm = match inv.permissions {
        AgentPermissions::Edits => h.edit_args,
        AgentPermissions::Full => h.full_args,
        AgentPermissions::ReadOnly if h.review_args.is_empty() => {
            return Err(AgentError::NoReadOnly(spec.id));
        }
        AgentPermissions::ReadOnly => h.review_args,
    };
    match &extra.permissions {
        Some(instead) => args.extend(instead.iter().cloned()),
        None => args.extend(perm.iter().map(|s| (*s).to_owned())),
    }
    let mut more = extra.args.clone();
    if let Some(id) = inv.resume {
        if !can_resume(spec.id) || !valid_session(id) {
            return Err(AgentError::NoResume(spec.id));
        }
        if spec.id == "codex" {
            // A subcommand after the options of `exec`, which keep the
            // sandbox; its own `-` reads the prompt from stdin.
            args.retain(|a| a != "-");
            args.push(if extra.fork { "fork" } else { "resume" }.to_owned());
            args.append(&mut more);
            args.extend([id, "-"].map(str::to_owned));
        } else {
            args.extend(["--resume", id].map(str::to_owned));
            if extra.fork {
                args.push("--fork-session".to_owned());
            }
        }
    }
    args.append(&mut more);
    Ok(args)
}

/// A folder removed when the run ends, however it ends.
struct RemoveOnDrop(std::path::PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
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
    let never = std::future::pending();
    run_until(spec, exe, cwd, inv, &Extra::default(), lines, never).await
}

/// Like [`run`], and its process tree is killed as well once `stop` is
/// ready: the outcome is that of one that took too long.
pub async fn run_until(
    spec: &AgentSpec,
    exe: &Path,
    cwd: &Path,
    inv: &AgentInvocation<'_>,
    extra: &Extra,
    lines: mpsc::UnboundedSender<AgentLine>,
    stop: impl Future<Output = ()>,
) -> Result<AgentOutcome, AgentError> {
    managed::check_agent(spec.id, inv.permissions == AgentPermissions::Full)
        .map_err(AgentError::Managed)?;
    let mut args = build_with(spec, inv, extra)?;
    // Some read the servers from a file. It names variables, holds no
    // values, and the guard removes it when the run ends.
    let mut given = crate::mcp::Handed::default();
    let _mcp_files = match inv.servers() {
        Some(s) => {
            let dir = std::env::temp_dir().join(format!(
                "octopus-mcp-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos())
            ));
            let batch = crate::shim::launch(exe).batch;
            given = crate::mcp::hand(spec.id, s, &serde_json::Value::Null, &dir, batch)
                .map_err(|e| AgentError::Spawn(spec.id, e))?
                .unwrap_or_default();
            Some(RemoveOnDrop(dir))
        }
        None => None,
    };
    if !given.args.is_empty() {
        // Codex takes settings in front of its command as well as behind.
        let at = if spec.id == "codex" { 0 } else { args.len() };
        args.splice(at..at, given.args);
    }
    let output = spec.headless.map_or(OutputDialect::Text, |h| h.output);
    let via_stdin = spec.headless.is_some_and(|h| h.stdin_prompt.is_some());
    // npm installs agents on Windows as .cmd wrappers; start what they wrap.
    let mut cmd = crate::shim::command(exe, &args);
    cmd.envs(inv.env.iter().map(|(k, v)| (k, v)));
    cmd.envs(given.env);
    // Agents keep their own logins and API keys: env is passed through as-is.
    cmd.current_dir(cwd)
        .stdin(if via_stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        })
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
    let stdin = child.stdin.take();
    let prompt = extra.stdin.as_deref().unwrap_or(inv.prompt);
    let prompt = prompt.as_bytes().to_vec();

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
        // Written alongside the reads, so a large prompt cannot deadlock
        // against a full stdout pipe. Dropping stdin sends end-of-file.
        let write_in = async move {
            if let Some(mut w) = stdin {
                let _ = w.write_all(&prompt).await;
                let _ = w.shutdown().await;
            }
        };
        let (err, (), ()) = tokio::join!(read_err, read_out, write_in);
        let status = child.wait().await;
        (status, err)
    };

    let ended = tokio::select! {
        r = tokio::time::timeout(inv.timeout, work) => r.ok(),
        () = stop => None,
    };
    match ended {
        Some((status, err)) => {
            let status = status.map_err(|e| AgentError::Spawn(spec.id, e.to_string()))?;
            Ok(acc.finish(status.code(), false, &err))
        }
        None => {
            if let Some(pid) = pid {
                octopus_tools::kill_tree(pid).await;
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
    session: Option<String>,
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
                tokens_written: 0,
                cost_usd_estimate: 0.0,
                wall_ms: 0,
            },
            session: None,
        }
    }

    fn feed(&mut self, raw: &str, json: Option<&Value>) {
        // Plain-text agents may print a JSON line as their answer: keep it.
        let Some(v) = json.filter(|_| self.dialect != OutputDialect::Text) else {
            self.plain.push_str(raw);
            self.plain.push('\n');
            return;
        };
        let n = |u: &Value, k: &str| u[k].as_u64().unwrap_or(0);
        let named = match self.dialect {
            OutputDialect::ClaudeStreamJson => v["session_id"].as_str(),
            OutputDialect::CodexJsonl if v["type"] == "thread.started" => v["thread_id"].as_str(),
            _ => None,
        };
        if let Some(id) = named.filter(|id| valid_session(id)) {
            self.session = Some(id.to_owned());
        }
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
                self.usage.tokens_written = n(u, "cache_creation_input_tokens");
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
        let (stderr_tail, _) = octopus_tools::bound(&err, 4000);
        let final_text = if self.last_text.is_empty() {
            octopus_tools::bound(&self.plain, 8000).0
        } else {
            self.last_text
        };
        AgentOutcome {
            exit_code,
            timed_out,
            final_text,
            usage: self.usage,
            stderr_tail,
            session: self.session,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use crate::registry::{Headless, find};

    #[test]
    fn builds_claude_args_with_model_and_edit_permissions() {
        let spec = find("claude").expect("claude");
        let inv = AgentInvocation {
            env: &[],
            mcp: None,
            resume: None,
            effort: None,
            prompt: "fix the bug",
            model: Some("sonnet"),
            permissions: AgentPermissions::Edits,
            timeout: Duration::from_secs(1),
        };
        let args = build_args(spec, &inv).expect("args");
        // The prompt goes on stdin, not on the command line.
        assert_eq!(args[..2], ["-p".to_owned(), "--output-format".to_owned()]);
        assert!(!args.iter().any(|a| a.contains("fix the bug")));
        assert!(args.windows(2).any(|w| w == ["--model", "sonnet"]));
        assert!(
            args.windows(2)
                .any(|w| w == ["--permission-mode", "acceptEdits"])
        );
        assert!(!args.iter().any(|a| a.contains("dangerously")));
    }

    #[test]
    fn read_only_runs_use_the_review_flags() {
        let inv = AgentInvocation {
            env: &[],
            mcp: None,
            resume: None,
            effort: None,
            prompt: "review this",
            model: None,
            permissions: AgentPermissions::ReadOnly,
            timeout: Duration::from_secs(1),
        };
        let codex = build_args(find("codex").expect("codex"), &inv).expect("args");
        assert_eq!(
            codex,
            [
                "exec",
                "--json",
                "--skip-git-repo-check",
                "-",
                "--sandbox",
                "read-only",
                "--ignore-rules"
            ]
        );
        // Claude: an allowlist of read tools, and nothing from the repo's
        // own settings or MCP config.
        let claude = build_args(find("claude").expect("claude"), &inv).expect("args");
        let after = |flag: &str| {
            let i = claude.iter().position(|a| a == flag).expect(flag);
            claude[i + 1].clone()
        };
        assert_eq!(after("--tools"), "Read,Grep,Glob");
        assert_eq!(after("--setting-sources"), "user");
        assert!(claude.iter().any(|a| a == "--strict-mcp-config"));
        assert!(!claude.iter().any(|a| a == "acceptEdits"));
        // An agent with no read-only mode cannot review.
        let gemini = build_args(find("gemini").expect("gemini"), &inv);
        assert!(matches!(gemini, Err(AgentError::NoReadOnly("gemini"))));
    }

    #[test]
    fn a_session_goes_on_with_the_same_permissions() {
        let id = "0199a213-81c0-7800-8aa1-bbab2a035a53";
        let mut inv = AgentInvocation {
            env: &[],
            mcp: None,
            resume: Some(id),
            effort: None,
            prompt: "again",
            model: None,
            permissions: AgentPermissions::ReadOnly,
            timeout: Duration::from_secs(1),
        };
        let codex = build_args(find("codex").expect("codex"), &inv).expect("args");
        assert_eq!(
            codex,
            [
                "exec",
                "--json",
                "--skip-git-repo-check",
                "--sandbox",
                "read-only",
                "--ignore-rules",
                "resume",
                id,
                "-"
            ]
        );
        let claude = build_args(find("claude").expect("claude"), &inv).expect("args");
        assert!(claude.windows(2).any(|w| w == ["--resume", id]));
        for (agent, id) in [
            ("gemini", id),
            ("claude", "--yolo-mode"),
            ("codex", "a b c d e"),
        ] {
            inv.resume = Some(id);
            inv.permissions = AgentPermissions::Edits;
            assert!(
                build_args(find(agent).expect(agent), &inv).is_err(),
                "{agent} {id}"
            );
        }
        let mut acc = Accumulator::new(OutputDialect::CodexJsonl);
        let line = serde_json::json!({"type": "thread.started", "thread_id": id});
        acc.feed("", Some(&line));
        assert_eq!(acc.finish(Some(0), false, &[]).session.as_deref(), Some(id));
    }

    /// The prompt reaches the agent on stdin, newlines and all.
    #[tokio::test]
    async fn prompts_go_through_stdin() {
        let (exe, dialect_note) = if cfg!(windows) {
            let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
            (PathBuf::from(root).join(r"System32\sort.exe"), "sort")
        } else {
            (PathBuf::from("/bin/cat"), "cat")
        };
        let spec: &'static AgentSpec = Box::leak(Box::new(AgentSpec {
            id: "echo",
            name: "stdin echo",
            vendor: "test",
            docs: "",
            binaries: &[],
            headless: Some(Headless {
                args: &["{prompt}"],
                model_args: &[],
                edit_args: &[],
                full_args: &[],
                review_args: &[],
                stdin_prompt: Some(&[]),
                output: OutputDialect::Text,
            }),
            acp_args: None,
            tui: None,
            verified: true,
        }));
        let dir = tempfile::tempdir().expect("tmp");
        // Sorted order and unsorted order are the same here, so `sort` echoes.
        // Over 32 KiB in all (too long for a Windows command line), in short
        // lines because `sort.exe` limits line length.
        let long = format!("c {}\n", "x".repeat(40)).repeat(1000);
        let prompt = format!("a line\nb \"quoted\" & %PATH%\n{long}");
        let inv = AgentInvocation {
            env: &[],
            mcp: None,
            resume: None,
            effort: None,
            prompt: &prompt,
            model: None,
            permissions: AgentPermissions::Edits,
            timeout: Duration::from_secs(30),
        };
        let (tx, _rx) = mpsc::unbounded_channel();
        let out = run(spec, &exe, dir.path(), &inv, tx)
            .await
            .expect(dialect_note);
        assert_eq!(out.exit_code, Some(0), "{}", out.stderr_tail);
        assert!(
            out.final_text.contains("b \"quoted\" & %PATH%"),
            "{}",
            out.final_text
        );
    }

    #[test]
    fn detect_only_agents_cannot_run_headless() {
        let spec = find("trae").expect("trae");
        let inv = AgentInvocation {
            env: &[],
            mcp: None,
            resume: None,
            effort: None,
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
