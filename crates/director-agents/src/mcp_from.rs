//! MCP servers as people have them: an address, a command, another tool's
//! settings, or the line its documentation says to run (ADR-070).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::mcp::{McpServer, check_name};

/// One that was read. Its values are for the keychain, and are not shown.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Read {
    pub name: String,
    #[serde(flatten)]
    pub server: McpServer,
    #[serde(skip)]
    pub values: BTreeMap<String, String>,
}

/// One an agent already has in its own settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Found {
    /// The agent's id.
    pub agent: &'static str,
    pub file: PathBuf,
    /// The project it has it for only, by id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(flatten)]
    pub read: Read,
}

/// Reads what somebody pasted.
pub fn pasted(text: &str) -> Result<Vec<Read>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("paste a server's address, the command that starts it, or its settings".into());
    }
    let all = if text.starts_with('{') || text.starts_with('"') {
        // A part of a file is often copied without its outer braces.
        let v: Value = serde_json::from_str(text)
            .or_else(|e| serde_json::from_str(&format!("{{{text}}}")).map_err(|_| e))
            .map_err(|e| format!("that is not JSON: {e}"))?;
        settings(&v)?
    } else {
        let whole = text.replace("\\\r\n", " ").replace("\\\n", " ");
        whole
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(line)
            .collect::<Result<_, _>>()?
    };
    for r in &all {
        check_name(&r.name)?;
        r.server.check().map_err(|e| format!("{}: {e}", r.name))?;
    }
    Ok(all)
}

/// The servers in an `mcpServers` block, or in what other tools call it.
fn settings(v: &Value) -> Result<Vec<Read>, String> {
    let list = ["mcpServers", "mcp_servers", "servers", "mcp"]
        .iter()
        .find_map(|k| v[*k].as_object())
        .or_else(|| v.as_object())
        .filter(|m| !m.is_empty())
        .ok_or("there is no server in it")?;
    // One server alone, without a name.
    if list.contains_key("command") || list.contains_key("url") {
        let one = server("", &Value::Object(list.clone())).ok_or("there is no server in it")?;
        let name = name_of(&one.server);
        return Ok(vec![Read { name, ..one }]);
    }
    let all: Vec<Read> = list.iter().filter_map(|(n, s)| server(n, s)).collect();
    if all.is_empty() {
        return Err("there is no server in it".into());
    }
    Ok(all)
}

/// The variable a value stands for: `${X}`, `${env:X}`, `{env:X}` or `$X`.
fn stands_for(v: &str) -> Option<&str> {
    let x = v.strip_prefix('$').unwrap_or(v);
    let x = match x.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
        Some(x) => x.strip_prefix("env:").unwrap_or(x),
        None if v.starts_with('$') => x,
        None => return None,
    };
    let ok = !x.is_empty() && x.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    ok.then_some(x)
}

impl Read {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ..Self::default()
        }
    }

    /// A variable or header with its value, or with the variable it is in.
    fn give(&mut self, name: &str, value: &str) {
        let header = self.server.url.is_some();
        match stands_for(value) {
            Some(v) if v == name && !header => self.server.env.push(name.to_owned()),
            Some(v) => {
                self.server.private.push(name.to_owned());
                if let Ok(is) = std::env::var(v) {
                    self.values.insert(name.to_owned(), is);
                }
            }
            None => {
                self.server.private.push(name.to_owned());
                if !value.is_empty() {
                    self.values.insert(name.to_owned(), value.to_owned());
                }
            }
        }
    }
}

fn server(name: &str, v: &Value) -> Option<Read> {
    let mut r = Read::new(name);
    let text = |k: &str| v[k].as_str().map(str::to_owned);
    r.server.url = text("url")
        .or_else(|| text("httpUrl"))
        .or_else(|| text("serverUrl"));
    if r.server.url.is_none() {
        // OpenCode writes the command and its arguments as one list.
        let mut words = match &v["command"] {
            Value::String(c) => vec![c.clone()],
            Value::Array(a) => a
                .iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect(),
            _ => return None,
        };
        let args = v["args"].as_array().into_iter().flatten();
        words.extend(args.filter_map(|x| x.as_str().map(str::to_owned)));
        let mut words = words.into_iter();
        r.server.command = words.next();
        r.server.args = words.collect();
    }
    let values: &[&str] = if r.server.url.is_some() {
        &["headers", "http_headers", "requestInit"]
    } else {
        &["env", "environment"]
    };
    for (k, x) in values.iter().filter_map(|k| v[*k].as_object()).flatten() {
        if let Some(x) = x.as_str() {
            r.give(k, x);
        }
    }
    for x in v["env_vars"].as_array().into_iter().flatten() {
        r.server.env.extend(x.as_str().map(str::to_owned));
    }
    Some(r)
}

/// The words of a command line, as a shell reads them.
fn words(line: &str) -> Result<Vec<String>, String> {
    let (mut out, mut word, mut quote) = (Vec::new(), None::<String>, None);
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            // A path of Windows has them too, in front of other things.
            (Some('"') | None, '\\') if it.peek().is_some_and(|n| "\"\\' ".contains(*n)) => {
                word.get_or_insert_default().extend(it.next());
            }
            (None, c) if c.is_whitespace() => out.extend(word.take()),
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err("a quote in that line does not end".into());
    }
    out.extend(word);
    Ok(out)
}

fn is_url(w: &str) -> bool {
    w.starts_with("https://") || w.starts_with("http://")
}

fn line(l: &str) -> Result<Read, String> {
    let mut w = words(l.strip_prefix("$ ").unwrap_or(l))?;
    let adds = w.len() > 2 && w[1] == "mcp" && w[2] == "add";
    if adds && ["claude", "codex", "gemini", "director", "droid"].contains(&w[0].as_str()) {
        return added(&w.split_off(3));
    }
    let mut r = Read::default();
    // Variables in front of a command, as a shell takes them.
    while w.len() > 1
        && let Some((k, v)) = w[0].split_once('=')
        && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        r.give(k, v);
        w.remove(0);
    }
    set(&mut r, w)?;
    r.name = name_of(&r.server);
    Ok(r)
}

/// An address, or a command with its arguments.
fn set(r: &mut Read, w: Vec<String>) -> Result<(), String> {
    let mut w = w.into_iter();
    let first = w.next().ok_or("there is no address and no command in it")?;
    if is_url(&first) {
        r.server.url = Some(first);
    } else {
        r.server.command = Some(first);
        r.server.args = w.collect();
    }
    Ok(())
}

/// What follows `mcp add` in the line for one of the agents.
fn added(w: &[String]) -> Result<Read, String> {
    let (mut free, mut pairs, mut url) = (Vec::new(), Vec::new(), None);
    let mut it = w.iter().cloned();
    while let Some(x) = it.next() {
        let (flag, mut inline) = match x.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_owned(), Some(v.to_owned())),
            _ => (x.clone(), None),
        };
        let mut value = || {
            let v = inline.take().or_else(|| it.next());
            v.ok_or_else(|| format!("{flag} says nothing"))
        };
        match flag.as_str() {
            "--" => {
                free.extend(it);
                break;
            }
            "-e" | "--env" => {
                let v = value()?;
                pairs.push(match v.split_once('=') {
                    Some((k, v)) => (k.to_owned(), v.to_owned()),
                    // Alone, it names a variable that is there.
                    None => (v.clone(), format!("${{{v}}}")),
                });
            }
            "-H" | "--header" => {
                let v = value()?;
                let (k, v) = v.split_once(':').ok_or("a header is `Name: value`")?;
                pairs.push((k.trim().to_owned(), v.trim().to_owned()));
            }
            "--bearer-token-env-var" => {
                let v = value()?;
                let is = std::env::var(&v).map(|t| format!("Bearer {t}"));
                pairs.push(("Authorization".into(), is.unwrap_or_default()));
            }
            "--url" => url = Some(value()?),
            "-t" | "--transport" | "-s" | "--scope" => drop(value()?),
            // What comes after the command is the command's.
            f if f.starts_with('-') && free.len() < 2 => {
                return Err(format!("{f} is not known here: add the server by hand"));
            }
            _ => free.push(x),
        }
    }
    if free.is_empty() {
        return Err("that line names no server".into());
    }
    let mut r = Read::new(&free.remove(0));
    set(&mut r, url.map_or(free, |u| vec![u]))?;
    for (k, v) in pairs {
        r.give(&k, &v);
    }
    Ok(r)
}

/// What to call a server that came without a name.
fn name_of(s: &McpServer) -> String {
    const COMMON: &[&str] = &[
        "mcp", "www", "api", "server", "com", "io", "dev", "app", "ai",
    ];
    let clean = |x: &str| -> String {
        let x: String = x
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let parts: Vec<&str> = x
            .split('-')
            .filter(|p| !p.is_empty() && !["mcp", "server"].contains(p))
            .collect();
        parts.join("-").chars().take(40).collect()
    };
    let name = if let Some(u) = &s.url {
        let host = u.split("://").nth(1).unwrap_or(u);
        let host = host.split(['/', ':', '?']).next().unwrap_or(host);
        clean(
            host.split('.')
                .find(|l| !COMMON.contains(l))
                .unwrap_or(host),
        )
    } else {
        // `npx -y @scope/server-name@1.2 path`: the package names it.
        let runs = [
            "npx", "uvx", "bunx", "pnpm", "npm", "docker", "node", "python", "uv", "cmd",
        ];
        let c = s.command.as_deref().unwrap_or_default();
        let c = c.rsplit(['/', '\\']).next().unwrap_or(c);
        let c = c.split('.').next().unwrap_or(c);
        let skip = ["run", "exec", "dlx", "tool", "/c"];
        let of = s
            .args
            .iter()
            .find(|a| !a.starts_with('-') && !skip.contains(&a.as_str()))
            .filter(|_| runs.contains(&c));
        let of = of.map_or(c, String::as_str);
        let last = of.trim_start_matches('@').rsplit('/').next().unwrap_or(of);
        clean(last.split('@').next().unwrap_or(last))
    };
    if name.is_empty() {
        "server".into()
    } else {
        name
    }
}

/// The servers the user has in their agents' own settings. `dir` says where
/// an agent keeps its own, when that is not below the user's folder;
/// `project`, which of the user's projects a folder is.
pub fn in_agents(
    user: &Path,
    dir: impl Fn(&str) -> Option<PathBuf>,
    project: impl Fn(&Path) -> Option<String>,
) -> Vec<Found> {
    let at = |agent: &'static str, usual: &str, name: &str| {
        let d = dir(agent).unwrap_or_else(|| user.join(usual));
        (agent, d.join(name))
    };
    let files = [
        at("claude", "", ".claude.json"),
        at("codex", ".codex", "config.toml"),
        at("gemini", ".gemini", "settings.json"),
        ("cursor", user.join(".cursor").join("mcp.json")),
        ("droid", user.join(".factory").join("mcp.json")),
    ];
    let mut out = Vec::new();
    for (agent, file) in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let v: Option<Value> = if agent == "codex" {
            toml::from_str(&text).ok()
        } else {
            serde_json::from_str(&text).ok()
        };
        // Only this part is looked at: some of them hold a sign-in as well.
        let key = if agent == "codex" {
            "mcp_servers"
        } else {
            "mcpServers"
        };
        let mut all = Vec::new();
        for (n, s) in v
            .as_ref()
            .and_then(|v| v[key].as_object())
            .into_iter()
            .flatten()
        {
            all.push((None, n, s));
        }
        // `claude mcp add` keeps one for the folder it was run in.
        let own = v.as_ref().and_then(|v| v["projects"].as_object());
        for (folder, p) in own.into_iter().flatten().filter(|_| agent == "claude") {
            let Some(id) = project(Path::new(folder)) else {
                continue;
            };
            for (n, s) in p[key].as_object().into_iter().flatten() {
                all.push((Some(id.clone()), n, s));
            }
        }
        for (project, n, s) in all {
            if let Some(read) = server(n, s)
                && check_name(n).is_ok()
                && read.server.check().is_ok()
            {
                let file = file.clone();
                out.push(Found {
                    agent,
                    file,
                    project,
                    read,
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str) -> Read {
        let mut v = pasted(text).unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!(v.len(), 1, "{v:?}");
        v.remove(0)
    }

    #[test]
    fn what_people_paste_is_understood() {
        let r = one("https://mcp.linear.app/mcp");
        assert_eq!((r.name.as_str(), r.server.url.is_some()), ("linear", true));
        let r = one("npx -y @modelcontextprotocol/server-postgres postgresql://localhost/db");
        assert_eq!((r.name.as_str(), r.server.args.len()), ("postgres", 3));
        let r = one("KEY=abc uvx mcp-server-fetch");
        assert_eq!(
            (r.name.as_str(), r.server.command.as_deref()),
            ("fetch", Some("uvx"))
        );
        assert_eq!(r.values["KEY"], "abc");
        assert!(!serde_json::to_string(&r).expect("json").contains("abc"));

        let r = one(
            "claude mcp add --transport http sentry https://mcp.sentry.dev/mcp \\\n  --header \"X-Key: a b\"",
        );
        assert_eq!(
            (r.name.as_str(), &r.server.private),
            ("sentry", &vec!["X-Key".to_owned()])
        );
        assert_eq!(r.values["X-Key"], "a b");
        let r = one("claude mcp add -e TOKEN=t gh -- npx -y server-github --read-only");
        assert_eq!(r.server.args, ["-y", "server-github", "--read-only"]);
        assert_eq!((r.name.as_str(), r.values["TOKEN"].as_str()), ("gh", "t"));
        let r = one("codex mcp add docs --env DOCS_KEY -- docs-mcp");
        assert_eq!(
            (r.server.env, r.server.private.len()),
            (vec!["DOCS_KEY".to_owned()], 0)
        );
        let r = one("codex mcp add figma --url https://mcp.figma.com/mcp");
        assert_eq!(r.server.url.as_deref(), Some("https://mcp.figma.com/mcp"));

        let v = pasted(
            r#"{"mcpServers": {"a": {"command": "x", "env": {"K": "v", "HOME_X": "${HOME_X}"}},
            "b": {"type": "http", "url": "https://b.example/mcp"}}}"#,
        )
        .expect("json");
        assert_eq!(v.len(), 2);
        assert_eq!(
            (&v[0].server.private, &v[0].server.env),
            (&vec!["K".to_owned()], &vec!["HOME_X".to_owned()])
        );
        // As one copies it out of the middle of a file.
        assert_eq!(one(r#""c": {"command": "x"}"#).name, "c");

        for bad in [
            "",
            "{}",
            "claude mcp add",
            "a 'b",
            "http://example.com/mcp",
            "{\"mcpServers\": 3}",
        ] {
            assert!(pasted(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn servers_in_the_agents_settings_are_found_without_their_values() {
        let t = tempfile::tempdir().expect("tmp");
        let put = |f: &str, text: &str| {
            let f = t.path().join(f);
            std::fs::create_dir_all(f.parent().expect("dir")).expect("mkdir");
            std::fs::write(f, text).expect("write");
        };
        put(
            ".claude.json",
            r#"{"account": {"x": "hidden"}, "mcpServers": {"gh": {"command": "gh-mcp", "env": {"T": "value-1"}}},
                "projects": {"/shop": {"mcpServers": {"db": {"command": "db"}}}, "/else": {"mcpServers": {"no": {"command": "no"}}}}}"#,
        );
        put(
            "cx/config.toml",
            "[mcp_servers.docs]\ncommand = \"docs\"\nenv_vars = [\"D\"]\n",
        );
        put(".cursor/mcp.json", "{ broken");
        let all = in_agents(
            t.path(),
            |a| (a == "codex").then(|| t.path().join("cx")),
            |p| (p == Path::new("/shop")).then(|| "shop".to_owned()),
        );
        let names: Vec<_> = all
            .iter()
            .map(|f| (f.agent, f.read.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [("claude", "gh"), ("claude", "db"), ("codex", "docs")]
        );
        assert_eq!(all[1].project.as_deref(), Some("shop"));
        assert_eq!(all[0].read.values["T"], "value-1");
        let shown = serde_json::to_string(&all).expect("json");
        assert!(
            !shown.contains("value-1") && !shown.contains("hidden"),
            "{shown}"
        );
    }
}
