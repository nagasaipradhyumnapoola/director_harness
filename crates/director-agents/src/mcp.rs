//! MCP servers the user adds once, for every agent (parity row O-A13,
//! ADR-045).
//!
//! `mcp.toml` in Director's home lists them: a command to start, or a URL.
//! A server's environment is given by name only (`env = ["GITHUB_TOKEN"]`):
//! values are never written to the file, and reach the server from
//! Director's own environment when an agent starts it.
//!
//! A server with values of its own, or one the user signs in to, is not
//! given to agents as it is (ADR-070). They get `director mcp bridge NAME`
//! in its place, which takes what it needs from the OS keychain: no agent
//! ever holds the value or the token, and all of them share one sign-in.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const FILE: &str = "mcp.toml";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServer {
    /// Started by the agent, talking over stdio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Names of variables passed through from Director's environment.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
    /// Reached over HTTP instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// What the keychain holds a value of: a command's variables, or the
    /// headers sent to a URL.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub private: Vec<String>,
    /// The user signs in to it in a browser.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sign_in: bool,
    /// The app Director signs in as, where the server registers none by
    /// itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// Agents that do not get it, by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_for: Vec<String>,
    /// Projects whose agents do not get it, by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_in: Vec<String>,
    /// Only agents of these projects get it, so none of a later one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_in: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    /// Agents whose own file keeps the servers, as they read no other: which
    /// names Director wrote there.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kept: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub servers: BTreeMap<String, McpServer>,
}

/// Whom servers are given to.
#[derive(Debug, Clone, Copy)]
pub struct To<'a> {
    pub agent: &'a str,
    /// A project's id. Without one, only what every project gets.
    pub project: Option<&'a str>,
}

/// The chat that servers are given in.
#[derive(Clone, Copy)]
struct InChat<'a> {
    /// Where a bridge writes what its server shows.
    views: &'a Path,
    /// Whether a server was reached with what Director has for it.
    reached: &'a dyn Fn(&str) -> bool,
}

impl Registry {
    /// What an agent is given: its servers, and a bridge for each that needs
    /// something private.
    #[must_use]
    pub fn given(&self, exe: &Path, home: &Path, to: To<'_>) -> Self {
        self.given_with(exe, home, to, None)
    }

    /// The same in a chat, which shows what a server has to show: the bridge
    /// writes that to `views`. A server by its address that needs nothing
    /// private stays as it is until it was reached without, as the agent may
    /// have a sign-in of its own there; `reached` tells.
    #[must_use]
    pub fn given_in_chat(
        &self,
        exe: &Path,
        home: &Path,
        to: To<'_>,
        views: &Path,
        reached: &dyn Fn(&str) -> bool,
    ) -> Self {
        self.given_with(exe, home, to, Some(InChat { views, reached }))
    }

    fn given_with(&self, exe: &Path, home: &Path, to: To<'_>, chat: Option<InChat<'_>>) -> Self {
        let servers = self
            .servers
            .iter()
            .filter(|(_, s)| s.is_for(to))
            .map(|(n, s)| {
                let shows = chat.filter(|c| s.bridged() || s.url.is_none() || (c.reached)(n));
                let mut of = if s.bridged() || shows.is_some() {
                    bridge(exe, home, n, s)
                } else {
                    s.clone()
                };
                if let Some(InChat { views, .. }) = shows {
                    let at = of.args.len() - 1;
                    let more = ["--views".to_owned(), views.display().to_string()];
                    of.args.splice(at..at, more);
                }
                (n.clone(), of)
            })
            .collect();
        Self {
            kept: BTreeMap::new(),
            servers,
        }
    }
}

/// The variable that holds a value instead of the keychain, for computers
/// without one: `DIRECTOR_MCP_GITHUB_TOKEN`.
#[must_use]
pub fn variable(server: &str, name: &str) -> String {
    let up = |x: &str| x.to_ascii_uppercase().replace('-', "_");
    format!("DIRECTOR_MCP_{}_{}", up(server), up(name))
}

fn bridge(exe: &Path, home: &Path, name: &str, of: &McpServer) -> McpServer {
    // Some agents start servers with few variables. These it may need, and
    // some computers have no keychain without the last two.
    let mut env = of.env.clone();
    env.extend(of.private.iter().map(|p| variable(name, p)));
    if of.sign_in {
        env.push(variable(name, "TOKEN"));
    }
    if cfg!(target_os = "linux") {
        env.extend(["DBUS_SESSION_BUS_ADDRESS".into(), "XDG_RUNTIME_DIR".into()]);
    }
    env.retain(|v| std::env::var_os(v).is_some());
    McpServer {
        env,
        command: Some(exe.display().to_string()),
        args: vec![
            "mcp".into(),
            "bridge".into(),
            "--home".into(),
            home.display().to_string(),
            name.to_owned(),
        ],
        ..McpServer::default()
    }
}

pub fn check_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 40
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{name:?}: a server name is letters, digits, _ and -"
        ))
    }
}

fn check_var(v: &str) -> Result<(), String> {
    let ok = !v.is_empty()
        && !v.starts_with(|c: char| c.is_ascii_digit())
        && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if ok {
        Ok(())
    } else {
        Err(format!("{v:?} is not the name of an environment variable"))
    }
}

impl McpServer {
    pub fn check(&self) -> Result<(), String> {
        match (&self.command, &self.url) {
            (Some(c), None) if !c.trim().is_empty() => {}
            (None, Some(u))
                if u.starts_with("https://")
                    || u.starts_with("http://127.0.0.1")
                    || u.starts_with("http://localhost") => {}
            (None, Some(_)) => {
                return Err("a server's URL is https, or http on this computer".into());
            }
            _ => return Err("a server has a command or a URL, not both".into()),
        }
        if self.url.is_none() {
            if self.sign_in || self.client.is_some() {
                return Err("only a server with a URL is signed in to".into());
            }
            return self
                .env
                .iter()
                .chain(&self.private)
                .try_for_each(|v| check_var(v));
        }
        if self.sign_in && self.private.iter().any(|h| is_auth(h)) {
            return Err("it is signed in to, or sent a header for that: not both".into());
        }
        self.private.iter().try_for_each(|h| check_header(h))
    }

    /// Whether agents get a bridge to it instead of itself.
    #[must_use]
    pub fn bridged(&self) -> bool {
        self.sign_in || !self.private.is_empty()
    }

    fn is_for(&self, to: To<'_>) -> bool {
        let there = |l: &[String]| to.project.is_some_and(|p| l.iter().any(|x| x == p));
        !self.not_for.iter().any(|a| a == to.agent)
            && !there(&self.not_in)
            && self.only_in.as_deref().is_none_or(there)
    }
}

fn is_auth(header: &str) -> bool {
    header.eq_ignore_ascii_case("authorization")
}

fn check_header(h: &str) -> Result<(), String> {
    let ok = !h.is_empty()
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c));
    // These are the protocol's own.
    let taken = [
        "host",
        "content-length",
        "content-type",
        "accept",
        "mcp-session-id",
    ]
    .iter()
    .any(|t| h.eq_ignore_ascii_case(t));
    if ok && !taken {
        Ok(())
    } else {
        Err(format!("{h:?} is not a header a server can be given"))
    }
}

/// What an agent is started with so that it has the servers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Handed {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Agents that are given servers with their start, each in a way its vendor
/// documents. The others read only a file of their own.
pub const AT_START: &[&str] = &[
    "claude", "codex", "gemini", "qwen", "opencode", "copilot", "auggie",
];

/// How `agent` is given `servers` (from [`Registry::given`]) when it starts
/// in a terminal. Files go into `dir`, and name variables, not values.
/// `batch`: `cmd.exe` reads its command line, so only what is safe there is
/// put on it. `also`: more settings, or null; only for those that read their
/// servers from a file of settings ([`by_defaults`]). `Ok(None)`: this agent
/// cannot be given any.
pub fn hand(
    agent: &str,
    servers: &BTreeMap<String, McpServer>,
    also: &Value,
    dir: &Path,
    batch: bool,
) -> Result<Option<Handed>, String> {
    if !AT_START.contains(&agent) {
        return Ok(None);
    }
    if servers.is_empty() && (also.is_null() || !by_defaults(agent)) {
        return Ok(Some(Handed::default()));
    }
    let mut to = Handed::default();
    match agent {
        "codex" if batch => return Ok(None),
        "codex" => to.args = codex_args(servers),
        "opencode" => to.env.push((
            "OPENCODE_CONFIG_CONTENT".into(),
            opencode_config(servers).to_string(),
        )),
        "gemini" | "qwen" => {
            let (var, usual) = system_defaults(agent);
            // The one an administrator made stays the one it reads.
            if std::env::var_os(var).is_some() || usual.exists() {
                return Ok(None);
            }
            let mut v = if also.is_object() {
                also.clone()
            } else {
                json!({})
            };
            if !servers.is_empty() {
                v["mcpServers"] = named(servers, |v| format!("${{{v}}}"));
            }
            let f = keep(dir, agent, &v)?;
            to.env.push((var.into(), f));
        }
        _ => {
            let f = keep(dir, agent, &claude_config(servers))?;
            if batch && !plain_word(&f) {
                return Ok(None);
            }
            to.args = match agent {
                "copilot" => vec![format!("--additional-mcp-config=@{f}")],
                // In one word: Claude Code would take what follows, the
                // prompt too, for more of these files.
                _ => vec![format!("--mcp-config={f}")],
            };
        }
    }
    Ok(Some(to))
}

/// Whether `agent` is told at its start where a file with the lowest of its
/// settings is: what the user set comes before it.
pub fn by_defaults(agent: &str) -> bool {
    matches!(agent, "gemini" | "qwen")
}

/// Whether `cmd.exe` reads this as one word and nothing else.
pub fn plain_word(s: &str) -> bool {
    s.chars()
        .all(|c| c.is_alphanumeric() || "._-/\\:~".contains(c))
}

/// Writes what one agent reads, under a name that says what is in it: one
/// that runs keeps its own while the list changes.
fn keep(dir: &Path, agent: &str, v: &Value) -> Result<String, String> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let text = v.to_string();
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    let f = dir.join(format!("{agent}-{:016x}.json", h.finish()));
    if std::fs::read_to_string(&f).is_ok_and(|t| t == text) {
        return Ok(f.display().to_string());
    }
    std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&f, &text))
        .map_err(|e| format!("{}: {e}", f.display()))?;
    Ok(f.display().to_string())
}

fn system_defaults(agent: &str) -> (&'static str, PathBuf) {
    let (var, linux, other, mac) = if agent == "qwen" {
        (
            "QWEN_CODE_SYSTEM_DEFAULTS_PATH",
            "qwen-code",
            "qwen-code",
            "QwenCode",
        )
    } else {
        (
            "GEMINI_CLI_SYSTEM_DEFAULTS_PATH",
            "gemini-cli",
            "gemini-cli",
            "GeminiCli",
        )
    };
    let dir = if cfg!(windows) {
        Path::new("C:\\ProgramData").join(other)
    } else if cfg!(target_os = "macos") {
        Path::new("/Library/Application Support").join(mac)
    } else {
        Path::new("/etc").join(linux)
    };
    (var, dir.join("system-defaults.json"))
}

/// TOML's basic strings are written as JSON's.
fn codex_args(servers: &BTreeMap<String, McpServer>) -> Vec<String> {
    let mut out = Vec::new();
    let mut set = |name: &str, key: &str, v: Value| {
        out.push("-c".to_owned());
        out.push(format!("mcp_servers.{name}.{key}={v}"));
    };
    for (name, s) in servers {
        if let Some(u) = &s.url {
            set(name, "url", json!(u));
            continue;
        }
        set(
            name,
            "command",
            json!(s.command.clone().unwrap_or_default()),
        );
        if !s.args.is_empty() {
            set(name, "args", json!(s.args));
        }
        if !s.env.is_empty() {
            set(name, "env_vars", json!(s.env));
        }
    }
    out
}

fn opencode_config(servers: &BTreeMap<String, McpServer>) -> Value {
    let one = |s: &McpServer| match &s.url {
        Some(u) => json!({ "type": "remote", "url": u, "enabled": true }),
        None => {
            let mut line = vec![s.command.clone().unwrap_or_default()];
            line.extend(s.args.iter().cloned());
            let env: serde_json::Map<_, _> = s
                .env
                .iter()
                .map(|v| (v.clone(), json!(format!("{{env:{v}}}"))))
                .collect();
            json!({ "type": "local", "command": line, "environment": env, "enabled": true })
        }
    };
    let m: serde_json::Map<_, _> = servers.iter().map(|(n, s)| (n.clone(), one(s))).collect();
    json!({ "mcp": m })
}

/// The servers as most agents write them, with a variable's reference as
/// `var` writes it.
fn named(servers: &BTreeMap<String, McpServer>, var: fn(&str) -> String) -> Value {
    let one = |s: &McpServer| match &s.url {
        Some(u) => json!({ "httpUrl": u }),
        None => json!({
            "command": s.command.clone().unwrap_or_default(),
            "args": s.args,
            "env": s.env.iter().map(|v| (v.clone(), json!(var(v)))).collect::<serde_json::Map<_, _>>(),
        }),
    };
    servers
        .iter()
        .map(|(n, s)| (n.clone(), one(s)))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// The file of its own that an agent reads its servers from, below the
/// user's folder, for the agents that can be given them no other way.
#[must_use]
pub fn own_file(agent: &str) -> Option<&'static str> {
    match agent {
        "cursor" => Some(".cursor/mcp.json"),
        "droid" => Some(".factory/mcp.json"),
        _ => None,
    }
}

/// Puts `servers` into an agent's own file and takes away those of `before`
/// that are gone. What the user wrote there stays as it is, also where it
/// has the name of one of them; the names that were written come back. The
/// file as it was before the first time is kept beside it.
pub fn keep_in_own_file(
    user: &Path,
    agent: &str,
    servers: &BTreeMap<String, McpServer>,
    before: &[String],
) -> Result<Vec<String>, String> {
    let file = user.join(own_file(agent).ok_or_else(|| format!("{agent} has no such file"))?);
    let at = |e: std::io::Error| format!("{}: {e}", file.display());
    let old = match std::fs::read_to_string(&file) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(at(e)),
    };
    if old.is_none() && servers.is_empty() {
        return Ok(Vec::new());
    }
    let mut v: Value = match old.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => serde_json::from_str(t)
            .map_err(|e| format!("{} is left as it is: {e}", file.display()))?,
        None => json!({}),
    };
    let all = v
        .as_object_mut()
        .and_then(|o| {
            o.entry("mcpServers")
                .or_insert_with(|| json!({}))
                .as_object_mut()
        })
        .ok_or_else(|| format!("{} is left as it is: not a list of servers", file.display()))?;
    for n in before {
        all.remove(n);
    }
    let var: fn(&str) -> String = if agent == "cursor" {
        |v| format!("${{env:{v}}}")
    } else {
        |v| format!("${{{v}}}")
    };
    let mut wrote = Vec::new();
    for (n, s) in servers {
        if all.contains_key(n) {
            continue;
        }
        let one = match &s.url {
            Some(u) => json!({ "type": "http", "url": u }),
            None => json!({
                "command": s.command.clone().unwrap_or_default(),
                "args": s.args,
                "env": s.env.iter().map(|v| (v.clone(), json!(var(v)))).collect::<serde_json::Map<_, _>>(),
            }),
        };
        all.insert(n.clone(), one);
        wrote.push(n.clone());
    }
    let text = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())? + "\n";
    if old.as_deref() == Some(text.as_str()) {
        return Ok(wrote);
    }
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d).map_err(at)?;
    }
    let first = file.with_extension("json.before-director");
    if let Some(old) = old.filter(|_| !first.exists()) {
        std::fs::write(&first, old).map_err(at)?;
    }
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, &file))
        .map_err(at)?;
    Ok(wrote)
}

pub fn load(home: &Path) -> Result<Registry, String> {
    let r: Registry = match std::fs::read_to_string(home.join(FILE)) {
        Ok(t) => toml::from_str(&t).map_err(|e| format!("{FILE}: {e}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Registry::default(),
        Err(e) => return Err(format!("{FILE}: {e}")),
    };
    for (n, s) in &r.servers {
        check_name(n)?;
        s.check().map_err(|e| format!("{FILE}: {n}: {e}"))?;
    }
    Ok(r)
}

pub fn save(home: &Path, r: &Registry) -> Result<(), String> {
    std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
    let tmp = home.join(format!("{FILE}.tmp"));
    std::fs::write(&tmp, toml::to_string_pretty(r).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, home.join(FILE)).map_err(|e| e.to_string())
}

/// The servers as ACP's `session/new` takes them. Values of the named
/// variables are read here, and travel only over the agent's pipe.
pub fn acp_servers(servers: &BTreeMap<String, McpServer>) -> Value {
    Value::Array(
        servers
            .iter()
            .map(|(name, s)| match (&s.command, &s.url) {
                (_, Some(url)) => json!({ "type": "http", "name": name, "url": url, "headers": [] }),
                (cmd, None) => json!({
                    "name": name,
                    "command": cmd.clone().unwrap_or_default(),
                    "args": s.args,
                    "env": s.env.iter().filter_map(|v| std::env::var(v).ok().map(|val| json!({"name": v, "value": val}))).collect::<Vec<_>>(),
                }),
            })
            .collect(),
    )
}

/// The servers as Claude Code's `--mcp-config` takes them. Variables are
/// written as `${NAME}`, which Claude Code expands from its environment:
/// no value is in the file.
pub fn claude_config(servers: &BTreeMap<String, McpServer>) -> Value {
    let mut m = serde_json::Map::new();
    for (name, s) in servers {
        let v = match (&s.command, &s.url) {
            (_, Some(url)) => json!({ "type": "http", "url": url }),
            (cmd, None) => json!({
                "command": cmd.clone().unwrap_or_default(),
                "args": s.args,
                "env": s.env.iter().map(|v| (v.clone(), Value::String(format!("${{{v}}}")))).collect::<serde_json::Map<_, _>>(),
            }),
        };
        m.insert(name.clone(), v);
    }
    json!({ "mcpServers": m })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_list_reaches_every_agent_without_values_on_disk() {
        let t = tempfile::tempdir().expect("tmp");
        let mut r = Registry::default();
        r.servers.insert(
            "github".into(),
            McpServer {
                command: Some("npx".into()),
                args: vec!["-y".into(), "server-github".into()],
                env: vec!["DIRECTOR_TEST_MCP_TOKEN".into()],
                ..McpServer::default()
            },
        );
        r.servers.insert(
            "docs".into(),
            McpServer {
                url: Some("https://mcp.example.com/sse".into()),
                ..McpServer::default()
            },
        );
        save(t.path(), &r).expect("save");
        assert_eq!(load(t.path()).expect("load"), r);
        let file = std::fs::read_to_string(t.path().join(FILE)).expect("read");
        assert!(file.contains("DIRECTOR_TEST_MCP_TOKEN"));

        // Claude Code's file names the variable; ACP gets nothing unset.
        let c = claude_config(&r.servers);
        assert_eq!(
            c["mcpServers"]["github"]["env"]["DIRECTOR_TEST_MCP_TOKEN"],
            "${DIRECTOR_TEST_MCP_TOKEN}"
        );
        assert_eq!(c["mcpServers"]["docs"]["type"], "http");
        let a = acp_servers(&r.servers);
        let gh = a
            .as_array()
            .expect("array")
            .iter()
            .find(|s| s["name"] == "github")
            .expect("github");
        assert_eq!(gh["env"], json!([]));
        assert_eq!(gh["args"], json!(["-y", "server-github"]));

        for bad in [
            McpServer {
                url: Some("http://example.com".into()),
                ..McpServer::default()
            },
            McpServer {
                command: Some("x".into()),
                url: Some("https://e.com".into()),
                ..McpServer::default()
            },
            McpServer {
                command: Some("x".into()),
                env: vec!["A B".into()],
                ..McpServer::default()
            },
            McpServer {
                command: Some("x".into()),
                sign_in: true,
                ..McpServer::default()
            },
            McpServer {
                url: Some("https://e.com".into()),
                private: vec!["Host".into()],
                ..McpServer::default()
            },
        ] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
        assert!(check_name("a b").is_err() && check_name("-x").is_err());
    }

    fn some() -> Registry {
        let mut r = Registry::default();
        let mut add = |n: &str, s: McpServer| r.servers.insert(n.into(), s);
        add(
            "files",
            McpServer {
                command: Some("npx".into()),
                args: vec!["-y".into(), "a \"b\"".into()],
                env: vec!["ROOT".into()],
                not_for: vec!["codex".into()],
                ..McpServer::default()
            },
        );
        add(
            "linear",
            McpServer {
                url: Some("https://mcp.linear.app/mcp".into()),
                sign_in: true,
                only_in: Some(vec!["shop".into()]),
                ..McpServer::default()
            },
        );
        add(
            "docs",
            McpServer {
                url: Some("https://docs.example.com/mcp".into()),
                not_in: vec!["shop".into()],
                ..McpServer::default()
            },
        );
        r
    }

    #[test]
    fn each_agent_and_project_gets_its_servers_and_no_secret() {
        let r = some();
        let (exe, home) = (Path::new("director"), Path::new("home"));
        let names = |agent, project| {
            let g = r.given(exe, home, To { agent, project });
            g.servers.keys().cloned().collect::<Vec<_>>()
        };
        assert_eq!(names("claude", Some("shop")), ["files", "linear"]);
        assert_eq!(names("codex", Some("shop")), ["linear"]);
        assert_eq!(names("claude", Some("blog")), ["docs", "files"]);
        assert_eq!(names("claude", None), ["docs", "files"]);

        let to = To {
            agent: "claude",
            project: Some("shop"),
        };
        let g = r.given(exe, home, to).servers;
        assert!(g["linear"].url.is_none(), "the agent never talks to it");
        assert_eq!(
            g["linear"].args,
            ["mcp", "bridge", "--home", "home", "linear"]
        );

        // In a chat the bridge is between, but not where an agent may have a
        // sign-in of its own.
        let to = To {
            agent: "claude",
            project: Some("blog"),
        };
        let chat = |known| {
            let reached = move |_: &str| known;
            r.given_in_chat(exe, home, to, Path::new("v"), &reached)
                .servers
        };
        assert_eq!(
            chat(false)["files"].args,
            ["mcp", "bridge", "--home", "home", "--views", "v", "files"]
        );
        assert!(chat(false)["docs"].url.is_some());
        assert!(chat(true)["docs"].url.is_none());

        let t = tempfile::tempdir().expect("tmp");
        let give = |agent, batch| hand(agent, &g, &Value::Null, t.path(), batch).expect("hand");
        let c = give("claude", false).expect("claude");
        let f = c.args[0].strip_prefix("--mcp-config=").expect("one word");
        let v: Value =
            serde_json::from_str(&std::fs::read_to_string(f).expect("file")).expect("json");
        assert_eq!(v["mcpServers"]["files"]["env"]["ROOT"], "${ROOT}");
        assert_eq!(give("claude", false).expect("again"), c, "the same file");

        let c = give("codex", false).expect("codex").args;
        assert!(
            c.contains(&r#"mcp_servers.files.args=["-y","a \"b\""]"#.to_owned()),
            "{c:?}"
        );
        assert!(
            c.contains(&r#"mcp_servers.files.env_vars=["ROOT"]"#.to_owned()),
            "{c:?}"
        );
        assert!(
            give("codex", true).is_none(),
            "cmd.exe would read the quotes"
        );
        let o = give("opencode", true).expect("opencode");
        assert!(
            o.args.is_empty() && o.env[0].1.contains(r#""{env:ROOT}""#),
            "{o:?}"
        );
        assert!(
            give("cursor", false).is_none(),
            "it reads only its own file"
        );
        let also = json!({"hooks": {"Stop": []}});
        let none = BTreeMap::new();
        let more = |agent, servers| hand(agent, servers, &also, t.path(), true).expect("hand");
        assert_eq!(more("claude", &none), Some(Handed::default()));
        // Unless an administrator of this computer made the file.
        for h in more("qwen", &none).into_iter().chain(more("qwen", &g)) {
            let text = std::fs::read_to_string(&h.env[0].1).expect("file");
            assert!(text.contains(r#""hooks":{"Stop":[]}"#), "{text}");
        }
    }

    #[test]
    fn what_the_user_wrote_in_an_agent_s_file_stays() {
        let t = tempfile::tempdir().expect("tmp");
        let f = t.path().join(".cursor").join("mcp.json");
        let g = some().servers;
        let first = keep_in_own_file(t.path(), "cursor", &BTreeMap::new(), &[]).expect("none");
        assert!(first.is_empty() && !f.exists(), "nothing to write");

        std::fs::create_dir_all(t.path().join(".cursor")).expect("mkdir");
        let own = r#"{"mcpServers":{"docs":{"command":"mine"}},"other":1}"#;
        std::fs::write(&f, own).expect("write");
        let wrote = keep_in_own_file(t.path(), "cursor", &g, &[]).expect("keep");
        assert_eq!(wrote, ["files", "linear"]);
        let read = || -> Value {
            serde_json::from_str(&std::fs::read_to_string(&f).expect("read")).expect("json")
        };
        let v = read();
        assert_eq!(
            (&v["mcpServers"]["docs"]["command"], &v["other"]),
            (&json!("mine"), &json!(1))
        );
        assert_eq!(v["mcpServers"]["files"]["env"]["ROOT"], "${env:ROOT}");
        let kept = std::fs::read_to_string(f.with_extension("json.before-director"));
        assert_eq!(kept.expect("the one before"), own);

        let none = keep_in_own_file(t.path(), "cursor", &BTreeMap::new(), &wrote).expect("take");
        assert!(none.is_empty());
        assert_eq!(read()["mcpServers"], json!({"docs": {"command": "mine"}}));

        std::fs::write(&f, "{ // mine").expect("write");
        assert!(keep_in_own_file(t.path(), "cursor", &g, &[]).is_err());
        assert_eq!(std::fs::read_to_string(&f).expect("read"), "{ // mine");
    }
}
