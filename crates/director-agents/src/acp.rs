//! Agent Client Protocol (ACP) client: drives an agent CLI that runs as an
//! ACP server over stdio (newline-delimited JSON-RPC 2.0).
//!
//! Director is the ACP *client*. It starts the agent, opens a session in the
//! workspace, sends the task as one prompt turn, and serves the agent's
//! requests: permission prompts and file reads and writes. File access goes
//! through [`Workspace::resolve`], so the agent cannot touch anything outside
//! the workspace through ACP. As with headless runs, the agent's own "done"
//! is never trusted; the Completion Gate verifies the result afterwards.

use director_contracts::managed;
use std::{collections::HashMap, path::Path, process::Stdio};

use director_contracts::Usage;
use director_tools::Workspace;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, Lines},
    sync::mpsc,
};

use crate::{
    AgentError,
    headless::{AgentInvocation, AgentLine, AgentOutcome, AgentPermissions},
    registry::AgentSpec,
};

/// The ACP major version this client speaks.
const PROTOCOL_VERSION: u64 = 1;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const AUTH_REQUIRED: i64 = -32000;
const STDERR_TAIL: usize = 4096;

/// Tool kinds an agent may run without asking when permissions are `Edits`:
/// reading and changing files inside the workspace. Commands (`execute`),
/// network access (`fetch`), mode switches (`switch_mode`, which could leave
/// the agent's own safe mode) and anything unclassified (`other`) are refused.
const EDIT_KINDS: &[&str] = &["read", "edit", "delete", "move", "search", "think"];
/// What a read-only (review) session may do.
const READ_KINDS: &[&str] = &["read", "search", "think"];

/// The only kind that may come without locations. Every other kind touches
/// files, so under `Edits` it must name its paths (all inside the workspace);
/// a read or search with no locations could reach anywhere and is refused.
const PATHLESS_KINDS: &[&str] = &["think"];

#[derive(Debug, thiserror::Error)]
enum AcpError {
    #[error("agent closed the connection")]
    Closed,
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("agent speaks ACP version {0}; Director speaks {PROTOCOL_VERSION}")]
    Version(u64),
    #[error("agent needs a login first (run it once interactively): {0}")]
    AuthRequired(String),
    #[error("{method} failed: {message}")]
    Rpc {
        method: &'static str,
        message: String,
    },
    #[error("bad reply to {0}")]
    BadReply(&'static str),
}

/// How a prompt turn ended, plus what was gathered along the way.
#[derive(Debug, Default)]
struct TurnEnd {
    stop_reason: String,
    final_text: String,
    usage: Usage,
}

/// Runs one ACP prompt turn with the agent at `exe`, inside `ws`.
pub async fn run_acp(
    spec: &AgentSpec,
    exe: &Path,
    ws: &Workspace,
    inv: &AgentInvocation<'_>,
    lines: mpsc::UnboundedSender<AgentLine>,
) -> Result<AgentOutcome, AgentError> {
    managed::check_agent(spec.id, inv.permissions == AgentPermissions::Full)
        .map_err(AgentError::Managed)?;
    let acp_args = spec.acp_args.ok_or(AgentError::NoAcp(spec.id))?;
    let mut args: Vec<String> = acp_args.iter().map(|s| (*s).to_owned()).collect();
    if let Some(model) = inv.model {
        // ACP has no standard model parameter; reuse the CLI's own flag.
        let flag = spec
            .headless
            .map(|h| h.model_args)
            .filter(|a| !a.is_empty())
            .ok_or(AgentError::NoModelFlag(spec.id))?;
        args.extend(flag.iter().map(|a| a.replace("{model}", model)));
    }
    if inv.effort.is_some() {
        return Err(AgentError::NoEffort(spec.id));
    }

    // npm installs agents on Windows as .cmd wrappers; start what they wrap.
    let mut cmd = crate::shim::command(exe, &args);
    cmd.envs(inv.env.iter().map(|(k, v)| (k, v)));
    // Agents keep their own logins and API keys: env is passed through as-is.
    cmd.current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd
        .spawn()
        .map_err(|e| AgentError::Spawn(spec.id, e.to_string()))?;
    let pid = child.id();
    let (Some(stdin), Some(stdout), Some(mut stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(AgentError::Spawn(spec.id, "no stdio pipes".into()));
    };

    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        buf
    });

    let mut driver = Driver::new(ws, inv.permissions, lines);
    if let Some(s) = inv.servers() {
        driver.mcp = crate::mcp::acp_servers(s);
    }
    let turn = tokio::time::timeout(inv.timeout, driver.drive(stdout, stdin, inv.prompt)).await;

    // An ACP server keeps running after the turn; stop it and its children.
    if let Some(pid) = pid {
        director_tools::kill_tree(pid).await;
    }
    let _ = child.wait().await;
    let err = stderr_task.await.unwrap_or_default();
    let stderr_tail = tail(&err);

    let outcome = |exit_code, timed_out, end: TurnEnd| AgentOutcome {
        exit_code,
        timed_out,
        final_text: end.final_text,
        usage: end.usage,
        stderr_tail: stderr_tail.clone(),
        session: None,
    };
    match turn {
        Err(_) => Ok(outcome(None, true, driver.take_partial())),
        Ok(Err(e)) => Err(AgentError::Acp(
            spec.id,
            format!("{e}; {}", stderr_tail.trim()),
        )),
        Ok(Ok(end)) => {
            let code = match end.stop_reason.as_str() {
                "end_turn" | "max_tokens" | "max_turn_requests" => 0,
                "cancelled" => 130,
                _ => 1, // "refusal" or anything unknown
            };
            Ok(outcome(Some(code), false, end))
        }
    }
}

fn tail(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    let start = s.len().saturating_sub(STDERR_TAIL);
    let start = (start..s.len())
        .find(|&i| s.is_char_boundary(i))
        .unwrap_or(s.len());
    s[start..].to_owned()
}

/// Protocol state for one session. Generic over the transport so tests can
/// run it against an in-process fake agent.
struct Driver<'a> {
    ws: &'a Workspace,
    /// MCP servers for `session/new`, as ACP takes them (ADR-045).
    mcp: Value,
    permissions: AgentPermissions,
    lines: mpsc::UnboundedSender<AgentLine>,
    next_id: u64,
    /// What each tool call is, from `tool_call` updates: kind and paths.
    calls: HashMap<String, (String, Vec<String>)>,
    message: String,
    message_id: Option<String>,
    /// Set by a tool call: the next agent text starts a new message.
    fresh: bool,
    usage: Usage,
}

impl<'a> Driver<'a> {
    fn new(
        ws: &'a Workspace,
        permissions: AgentPermissions,
        lines: mpsc::UnboundedSender<AgentLine>,
    ) -> Self {
        Self {
            ws,
            mcp: Value::Array(Vec::new()),
            permissions,
            lines,
            next_id: 0,
            calls: HashMap::new(),
            message: String::new(),
            message_id: None,
            fresh: false,
            usage: Usage {
                model_calls: 1,
                ..Usage::default()
            },
        }
    }

    fn take_partial(&mut self) -> TurnEnd {
        TurnEnd {
            stop_reason: String::new(),
            final_text: std::mem::take(&mut self.message),
            usage: self.usage,
        }
    }

    async fn drive<R, W>(
        &mut self,
        reader: R,
        mut writer: W,
        prompt: &str,
    ) -> Result<TurnEnd, AcpError>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let mut reader = BufReader::new(reader).lines();
        let init = self
            .call(
                &mut reader,
                &mut writer,
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "clientCapabilities": {
                        "fs": {"readTextFile": true, "writeTextFile": true},
                        "terminal": false
                    },
                    "clientInfo": {"name": "director", "version": env!("CARGO_PKG_VERSION")}
                }),
            )
            .await?;
        match init["protocolVersion"].as_u64() {
            Some(PROTOCOL_VERSION) => {}
            Some(v) => return Err(AcpError::Version(v)),
            None => return Err(AcpError::BadReply("initialize")),
        }

        let session = self
            .call(
                &mut reader,
                &mut writer,
                "session/new",
                json!({"cwd": self.ws.root(), "mcpServers": self.mcp}),
            )
            .await?;
        let session_id = session["sessionId"]
            .as_str()
            .ok_or(AcpError::BadReply("session/new"))?
            .to_owned();

        let done = self
            .call(
                &mut reader,
                &mut writer,
                "session/prompt",
                json!({"sessionId": session_id, "prompt": [{"type": "text", "text": prompt}]}),
            )
            .await?;
        let stop_reason = done["stopReason"]
            .as_str()
            .ok_or(AcpError::BadReply("session/prompt"))?
            .to_owned();
        Ok(TurnEnd {
            stop_reason,
            final_text: std::mem::take(&mut self.message),
            usage: self.usage,
        })
    }

    /// Sends a request and serves the agent until its reply arrives.
    async fn call<R, W>(
        &mut self,
        reader: &mut Lines<BufReader<R>>,
        writer: &mut W,
        method: &'static str,
        params: Value,
    ) -> Result<Value, AcpError>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let id = self.next_id;
        self.next_id += 1;
        send(
            writer,
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        )
        .await?;
        loop {
            let raw = reader.next_line().await?.ok_or(AcpError::Closed)?;
            if raw.trim().is_empty() {
                continue;
            }
            let msg = serde_json::from_str::<Value>(&raw)
                .ok()
                .filter(Value::is_object);
            let _ = self.lines.send(AgentLine {
                raw,
                json: msg.clone(),
            });
            let Some(msg) = msg else { continue }; // stray log output
            if let Some(m) = msg["method"].as_str() {
                if msg.get("id").is_some() {
                    let reply = match self.serve(m, &msg["params"]).await {
                        Ok(result) => json!({"jsonrpc": "2.0", "id": msg["id"], "result": result}),
                        Err((code, message)) => json!({
                            "jsonrpc": "2.0", "id": msg["id"],
                            "error": {"code": code, "message": message}
                        }),
                    };
                    send(writer, &reply).await?;
                } else if m == "session/update" {
                    self.on_update(&msg["params"]["update"]);
                }
                continue;
            }
            if msg["id"].as_u64() != Some(id) {
                continue;
            }
            if let Some(err) = msg.get("error") {
                let message = err["message"]
                    .as_str()
                    .unwrap_or("unknown error")
                    .to_owned();
                if err["code"].as_i64() == Some(AUTH_REQUIRED) {
                    return Err(AcpError::AuthRequired(message));
                }
                return Err(AcpError::Rpc { method, message });
            }
            return Ok(msg["result"].clone());
        }
    }

    /// Answers a request the agent sent to Director.
    async fn serve(&mut self, method: &str, p: &Value) -> Result<Value, (i64, String)> {
        let bad = |m: String| (INVALID_PARAMS, m);
        match method {
            "session/request_permission" => Ok(self.decide(p)),
            "fs/read_text_file" => {
                let path = self.ws.resolve(p["path"].as_str().unwrap_or_default());
                let path = path.map_err(|e| bad(e.to_string()))?;
                let text = tokio::fs::read_to_string(&path)
                    .await
                    .map_err(|e| bad(format!("{}: {e}", self.ws.display(&path))))?;
                Ok(json!({"content": slice_lines(&text, p["line"].as_u64(), p["limit"].as_u64())}))
            }
            "fs/write_text_file" if self.permissions == AgentPermissions::ReadOnly => {
                Err(bad("read-only session: writes are refused".into()))
            }
            "fs/write_text_file" => {
                let path = self.ws.resolve(p["path"].as_str().unwrap_or_default());
                let path = path.map_err(|e| bad(e.to_string()))?;
                let content = p["content"]
                    .as_str()
                    .ok_or_else(|| bad("missing content".into()))?;
                if let Some(dir) = path.parent() {
                    tokio::fs::create_dir_all(dir)
                        .await
                        .map_err(|e| bad(e.to_string()))?;
                }
                // Re-check after creating directories, and never write
                // through a link: its target could change between checks.
                let raw = path.to_string_lossy().into_owned();
                let path = self.ws.resolve(&raw).map_err(|e| bad(e.to_string()))?;
                if tokio::fs::symlink_metadata(&path)
                    .await
                    .is_ok_and(|m| m.file_type().is_symlink())
                {
                    return Err(bad(format!("{} is a symlink", self.ws.display(&path))));
                }
                tokio::fs::write(&path, content)
                    .await
                    .map_err(|e| bad(format!("{}: {e}", self.ws.display(&path))))?;
                Ok(json!({}))
            }
            other => Err((
                METHOD_NOT_FOUND,
                format!("Director does not serve `{other}`"),
            )),
        }
    }

    /// Picks an option for a permission prompt according to `permissions`.
    fn decide(&self, p: &Value) -> Value {
        let tc = &p["toolCall"];
        let id = tc["toolCallId"].as_str().unwrap_or_default();
        let known = self.calls.get(id);
        // The recorded `tool_call` and the request may both name a kind; if
        // they disagree, trust neither.
        let kind = match (known.map(|(k, _)| k.as_str()), tc["kind"].as_str()) {
            (Some(a), Some(b)) if a != b => "other",
            (Some(k), _) | (None, Some(k)) => k,
            (None, None) => "other",
        };
        // Check every path either source mentions.
        let mut paths = location_paths(tc);
        paths.extend(known.map(|(_, l)| l.clone()).unwrap_or_default());
        let allow = may(self.permissions, self.ws, kind, &paths);
        // `Edits` approves one call at a time, never "always".
        let wanted: &[&str] = match (allow, self.permissions) {
            (true, AgentPermissions::Full) => &["allow_once", "allow_always"],
            (true, AgentPermissions::Edits | AgentPermissions::ReadOnly) => &["allow_once"],
            (false, _) => &["reject_once", "reject_always"],
        };
        let options = p["options"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let choice = wanted.iter().find_map(|w| {
            options
                .iter()
                .find(|o| o["kind"] == *w)
                .and_then(|o| o["optionId"].as_str())
        });
        match choice {
            Some(option) => json!({"outcome": {"outcome": "selected", "optionId": option}}),
            None => json!({"outcome": {"outcome": "cancelled"}}),
        }
    }

    fn on_update(&mut self, u: &Value) {
        match u["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                let message_id = u["messageId"].as_str().map(str::to_owned);
                if self.fresh || (message_id.is_some() && message_id != self.message_id) {
                    self.message.clear();
                    self.fresh = false;
                }
                self.message_id = message_id;
                if u["content"]["type"] == "text" {
                    self.message
                        .push_str(u["content"]["text"].as_str().unwrap_or_default());
                }
            }
            Some("tool_call") => {
                if let Some(id) = u["toolCallId"].as_str() {
                    let kind = u["kind"].as_str().unwrap_or("other").to_owned();
                    self.calls.insert(id.to_owned(), (kind, location_paths(u)));
                }
                self.fresh = true;
            }
            Some("tool_call_update") => {
                if let Some(entry) = u["toolCallId"]
                    .as_str()
                    .and_then(|id| self.calls.get_mut(id))
                {
                    if let Some(k) = u["kind"].as_str() {
                        k.clone_into(&mut entry.0);
                    }
                    let paths = location_paths(u);
                    if !paths.is_empty() {
                        entry.1 = paths;
                    }
                }
            }
            Some("usage_update") => {
                // `cost` is the session's running total.
                let cost = &u["cost"];
                if cost["currency"] == "USD"
                    && let Some(amount) = cost["amount"].as_f64()
                {
                    self.usage.cost_usd_estimate = amount;
                }
            }
            _ => {}
        }
    }
}

/// Whether a tool call of this kind, on these paths, is allowed beforehand.
pub(crate) fn may(p: AgentPermissions, ws: &Workspace, kind: &str, paths: &[String]) -> bool {
    let kinds = match p {
        AgentPermissions::Full => return true,
        AgentPermissions::Edits => EDIT_KINDS,
        AgentPermissions::ReadOnly => READ_KINDS,
    };
    kinds.contains(&kind)
        && (PATHLESS_KINDS.contains(&kind) || !paths.is_empty())
        && paths.iter().all(|path| ws.resolve(path).is_ok())
}

pub(crate) fn location_paths(v: &Value) -> Vec<String> {
    v["locations"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|l| l["path"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// `line` is 1-based; `limit` counts lines. Both optional.
fn slice_lines(text: &str, line: Option<u64>, limit: Option<u64>) -> String {
    if line.is_none() && limit.is_none() {
        return text.to_owned();
    }
    let skip = usize::try_from(line.unwrap_or(1).saturating_sub(1)).unwrap_or(usize::MAX);
    let take = limit.map_or(usize::MAX, |l| usize::try_from(l).unwrap_or(usize::MAX));
    text.split_inclusive('\n').skip(skip).take(take).collect()
}

async fn send<W: AsyncWrite + Unpin>(w: &mut W, v: &Value) -> Result<(), AcpError> {
    let mut line = serde_json::to_string(v).map_err(std::io::Error::other)?;
    line.push('\n');
    w.write_all(line.as_bytes()).await?;
    w.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{DuplexStream, duplex};

    /// A scripted ACP agent on the other end of an in-memory pipe.
    struct FakeAgent {
        rx: Lines<BufReader<DuplexStream>>,
        tx: DuplexStream,
    }

    impl FakeAgent {
        async fn recv(&mut self) -> Value {
            let line = self.rx.next_line().await.expect("read").expect("line");
            serde_json::from_str(&line).expect("json")
        }
        async fn send(&mut self, v: Value) {
            send(&mut self.tx, &v).await.expect("send");
        }
        async fn reply(&mut self, req: &Value, result: Value) {
            self.send(json!({"jsonrpc":"2.0","id":req["id"],"result":result}))
                .await;
        }
        /// Sends a request to the client and returns its response.
        async fn ask(&mut self, id: u64, method: &str, params: Value) -> Value {
            self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
                .await;
            let r = self.recv().await;
            assert_eq!(r["id"], id);
            r
        }
        async fn notify(&mut self, update: Value) {
            self.send(json!({"jsonrpc":"2.0","method":"session/update",
                "params":{"sessionId":"s1","update":update}}))
                .await;
        }
    }

    fn pipes() -> (FakeAgent, DuplexStream, DuplexStream) {
        let (client_w, agent_r) = duplex(64 * 1024);
        let (agent_w, client_r) = duplex(64 * 1024);
        let agent = FakeAgent {
            rx: BufReader::new(agent_r).lines(),
            tx: agent_w,
        };
        (agent, client_r, client_w)
    }

    fn options() -> Value {
        json!([
            {"optionId":"yes","name":"Allow","kind":"allow_once"},
            {"optionId":"no","name":"Reject","kind":"reject_once"}
        ])
    }

    #[tokio::test]
    async fn full_turn_serves_files_and_gates_permissions() {
        let dir = tempfile::tempdir().expect("tmp");
        let ws = Workspace::new(dir.path()).expect("ws");
        let root = ws.root().to_path_buf();
        let inside = root.join("out.txt").to_string_lossy().into_owned();
        let outside = root
            .parent()
            .expect("parent")
            .join("director-acp-escape.txt")
            .to_string_lossy()
            .into_owned();
        let (mut agent, client_r, client_w) = pipes();
        let (tx, mut lines) = mpsc::unbounded_channel();

        let script = {
            let (inside, outside) = (inside.clone(), outside.clone());
            async move {
                let init = agent.recv().await;
                assert_eq!(init["method"], "initialize");
                assert_eq!(
                    init["params"]["clientCapabilities"]["fs"]["writeTextFile"],
                    true
                );
                agent
                    .reply(
                        &init,
                        json!({"protocolVersion":1,"agentCapabilities":{},"authMethods":[]}),
                    )
                    .await;
                let new = agent.recv().await;
                assert_eq!(new["method"], "session/new");
                agent.reply(&new, json!({"sessionId":"s1"})).await;
                let prompt = agent.recv().await;
                assert_eq!(prompt["params"]["prompt"][0]["text"], "fix it");

                agent
                    .notify(json!({"sessionUpdate":"tool_call","toolCallId":"t1",
                    "title":"Write out.txt","kind":"edit","locations":[{"path":inside}]}))
                    .await;
                let r = agent.ask(100, "session/request_permission",
                    json!({"sessionId":"s1","toolCall":{"toolCallId":"t1"},"options":options()})).await;
                assert_eq!(r["result"]["outcome"]["optionId"], "yes");
                let r = agent
                    .ask(
                        101,
                        "fs/write_text_file",
                        json!({"sessionId":"s1","path":inside,"content":"a\nfixed\nc\n"}),
                    )
                    .await;
                assert!(r.get("error").is_none(), "{r}");
                let r = agent
                    .ask(
                        102,
                        "fs/read_text_file",
                        json!({"sessionId":"s1","path":inside,"line":2,"limit":1}),
                    )
                    .await;
                assert_eq!(r["result"]["content"], "fixed\n");
                let r = agent
                    .ask(
                        103,
                        "fs/write_text_file",
                        json!({"sessionId":"s1","path":outside,"content":"x"}),
                    )
                    .await;
                assert_eq!(r["error"]["code"], INVALID_PARAMS);

                // A shell command is refused under `Edits`.
                agent
                    .notify(json!({"sessionUpdate":"tool_call","toolCallId":"t2",
                    "title":"Run tests","kind":"execute"}))
                    .await;
                let r = agent.ask(104, "session/request_permission",
                    json!({"sessionId":"s1","toolCall":{"toolCallId":"t2"},"options":options()})).await;
                assert_eq!(r["result"]["outcome"]["optionId"], "no");
                let r = agent
                    .ask(105, "terminal/create", json!({"command":"ls"}))
                    .await;
                assert_eq!(r["error"]["code"], METHOD_NOT_FOUND);

                // An edit that names no paths is refused, as is a mode switch.
                agent
                    .notify(json!({"sessionUpdate":"tool_call","toolCallId":"t3",
                    "title":"Edit something","kind":"edit"}))
                    .await;
                let r = agent.ask(106, "session/request_permission",
                    json!({"sessionId":"s1","toolCall":{"toolCallId":"t3"},"options":options()})).await;
                assert_eq!(r["result"]["outcome"]["optionId"], "no");
                let r = agent
                    .ask(
                        107,
                        "session/request_permission",
                        json!({"sessionId":"s1","toolCall":{"toolCallId":"t4","kind":"switch_mode"},
                        "options":options()}),
                    )
                    .await;
                assert_eq!(r["result"]["outcome"]["optionId"], "no");
                // So is a read that names no paths: it could read anywhere.
                let r = agent
                    .ask(
                        110,
                        "session/request_permission",
                        json!({"sessionId":"s1","toolCall":{"toolCallId":"t5","kind":"read"},
                        "options":options()}),
                    )
                    .await;
                assert_eq!(r["result"]["outcome"]["optionId"], "no");
                // A kind that contradicts the recorded tool call is refused.
                let r = agent
                    .ask(
                        108,
                        "session/request_permission",
                        json!({"sessionId":"s1","toolCall":{"toolCallId":"t2","kind":"read"},
                        "options":options()}),
                    )
                    .await;
                assert_eq!(r["result"]["outcome"]["optionId"], "no");
                // `Edits` never picks "always": with only that on offer, cancel.
                let r = agent
                    .ask(
                        109,
                        "session/request_permission",
                        json!({"sessionId":"s1","toolCall":{"toolCallId":"t1"},
                        "options":[{"optionId":"always","name":"Always","kind":"allow_always"}]}),
                    )
                    .await;
                assert_eq!(r["result"]["outcome"]["outcome"], "cancelled");

                agent
                    .notify(json!({"sessionUpdate":"agent_message_chunk",
                    "content":{"type":"text","text":"All "}}))
                    .await;
                agent
                    .notify(json!({"sessionUpdate":"agent_message_chunk",
                    "content":{"type":"text","text":"done."}}))
                    .await;
                agent
                    .notify(json!({"sessionUpdate":"usage_update","used":10,"size":100,
                    "cost":{"amount":0.05,"currency":"USD"}}))
                    .await;
                agent.reply(&prompt, json!({"stopReason":"end_turn"})).await;
            }
        };

        let mut driver = Driver::new(&ws, AgentPermissions::Edits, tx);
        let (end, ()) = tokio::join!(driver.drive(client_r, client_w, "fix it"), script);
        let end = end.expect("turn");
        assert_eq!(end.stop_reason, "end_turn");
        assert_eq!(end.final_text, "All done.");
        assert!((end.usage.cost_usd_estimate - 0.05).abs() < 1e-12);
        assert_eq!(
            std::fs::read_to_string(&inside).expect("written"),
            "a\nfixed\nc\n"
        );
        assert!(!Path::new(&outside).exists());
        drop(driver);
        let mut n = 0;
        while lines.try_recv().is_ok() {
            n += 1;
        }
        assert!(n >= 10, "agent lines are forwarded for the journal");
    }

    #[tokio::test]
    async fn full_permissions_allow_commands_and_auth_errors_are_clear() {
        let dir = tempfile::tempdir().expect("tmp");
        let ws = Workspace::new(dir.path()).expect("ws");

        let (mut agent, r, w) = pipes();
        let (tx, _lines) = mpsc::unbounded_channel();
        let script = async move {
            let init = agent.recv().await;
            agent.reply(&init, json!({"protocolVersion":1})).await;
            let new = agent.recv().await;
            agent.reply(&new, json!({"sessionId":"s1"})).await;
            let prompt = agent.recv().await;
            let r = agent.ask(7, "session/request_permission",
                json!({"sessionId":"s1","toolCall":{"toolCallId":"t","kind":"execute"},"options":options()})).await;
            assert_eq!(r["result"]["outcome"]["optionId"], "yes");
            agent.reply(&prompt, json!({"stopReason":"refusal"})).await;
        };
        let mut d = Driver::new(&ws, AgentPermissions::Full, tx);
        let (end, ()) = tokio::join!(d.drive(r, w, "go"), script);
        assert_eq!(end.expect("turn").stop_reason, "refusal");

        let (mut agent, r, w) = pipes();
        let (tx, _lines) = mpsc::unbounded_channel();
        let script = async move {
            let init = agent.recv().await;
            agent.reply(&init, json!({"protocolVersion":1})).await;
            let new = agent.recv().await;
            agent
                .send(json!({"jsonrpc":"2.0","id":new["id"],
                    "error":{"code":-32000,"message":"Authentication required"}}))
                .await;
        };
        let mut d = Driver::new(&ws, AgentPermissions::Edits, tx);
        let (end, ()) = tokio::join!(d.drive(r, w, "go"), script);
        assert!(matches!(end, Err(AcpError::AuthRequired(_))));
    }

    #[test]
    fn slices_lines_one_based() {
        assert_eq!(slice_lines("a\nb\nc", Some(2), None), "b\nc");
        assert_eq!(slice_lines("a\nb\nc", None, Some(1)), "a\n");
        assert_eq!(slice_lines("a\nb\nc", Some(9), Some(1)), "");
    }
}
