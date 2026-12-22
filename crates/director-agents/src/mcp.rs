//! MCP servers the user adds once, for every agent (parity row O-A13,
//! ADR-045).
//!
//! `mcp.toml` in Director's home lists them: a command to start, or a URL.
//! A server's environment is given by name only (`env = ["GITHUB_TOKEN"]`):
//! values are never written to the file, and reach the server from
//! Director's own environment when an agent starts it.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const FILE: &str = "mcp.toml";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    #[serde(default)]
    pub servers: BTreeMap<String, McpServer>,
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
        self.env.iter().try_for_each(|v| check_var(v))
    }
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
                url: None,
            },
        );
        r.servers.insert(
            "docs".into(),
            McpServer {
                command: None,
                args: vec![],
                env: vec![],
                url: Some("https://mcp.example.com/sse".into()),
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
                command: None,
                args: vec![],
                env: vec![],
                url: Some("http://example.com".into()),
            },
            McpServer {
                command: Some("x".into()),
                args: vec![],
                env: vec![],
                url: Some("https://e.com".into()),
            },
            McpServer {
                command: Some("x".into()),
                args: vec![],
                env: vec!["A B".into()],
                url: None,
            },
        ] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
        assert!(check_name("a b").is_err() && check_name("-x").is_err());
    }
}
