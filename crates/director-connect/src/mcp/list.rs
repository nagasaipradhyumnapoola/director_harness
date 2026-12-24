//! The list of MCP servers as the user manages it, from the command line
//! and from the app.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use director_agents::mcp::{self, McpServer, Registry, To};
use director_agents::mcp_from::{self, Found, Read};
use director_agents::{detect, settings};
use director_providers::keys::KeyStore;
use serde::{Deserialize, Serialize};

use super::{forget, seen, vault};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Ready,
    NeedsSignIn,
    NeedsValue,
    /// Its command is not on this computer.
    NotFound,
    /// It did not work when it was last used.
    Failed,
}

/// One server, and whether agents can use it now.
#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub name: String,
    #[serde(flatten)]
    pub server: McpServer,
    pub state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// How many tools it had when it was last asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<usize>,
    /// Those of its private names that have no value.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

/// Who gets a server. All of it is given each time.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Who {
    #[serde(default)]
    pub not_for: Vec<String>,
    #[serde(default)]
    pub not_in: Vec<String>,
    #[serde(default)]
    pub only_in: Option<Vec<String>>,
}

pub struct Servers<'a> {
    pub home: &'a Path,
    /// The user's folder, for agents that read only a file of their own.
    pub user: Option<PathBuf>,
    /// Director itself, for the bridges.
    pub exe: PathBuf,
    pub keys: &'a dyn KeyStore,
}

impl Servers<'_> {
    pub fn load(&self) -> Result<Registry, String> {
        mcp::load(self.home)
    }

    pub fn get(&self, name: &str) -> Result<McpServer, String> {
        let mut r = self.load()?;
        r.servers
            .remove(name)
            .ok_or_else(|| format!("there is no server called {name}"))
    }

    pub fn rows(&self) -> Result<Vec<Row>, String> {
        let r = self.load()?;
        Ok(r.servers
            .into_iter()
            .map(|(name, server)| self.row(name, server))
            .collect())
    }

    fn row(&self, name: String, server: McpServer) -> Row {
        let last = seen(self.home, &name).unwrap_or_default();
        let mut trouble = None;
        let mut missing = Vec::new();
        for p in &server.private {
            match vault::value(self.keys, &name, p) {
                Ok(Some(_)) => {}
                Ok(None) => missing.push(p.clone()),
                Err(e) => trouble = Some(e),
            }
        }
        let signed_in = || {
            std::env::var_os(mcp::variable(&name, "TOKEN")).is_some()
                || vault::session(self.keys, &name)
                    .is_ok_and(|s| s.is_some_and(|s| s.is_for(server.url.as_deref().unwrap_or(""))))
        };
        let there = |c: &str| Path::new(c).is_file() || detect::which(c).is_some();
        let (state, why) = if !missing.is_empty() {
            (
                State::NeedsValue,
                Some(format!("no value for {}", missing.join(", "))),
            )
        } else if server.sign_in && !signed_in() {
            (State::NeedsSignIn, last.problem)
        } else if let Some(c) = server.command.as_deref().filter(|c| !there(c)) {
            (
                State::NotFound,
                Some(format!("{c} is not on this computer")),
            )
        } else if let Some(e) = trouble.or(last.problem) {
            (State::Failed, Some(e))
        } else {
            (State::Ready, None)
        };
        Row {
            tools: last.tools.filter(|_| state == State::Ready),
            name,
            server,
            state,
            why,
            missing,
        }
    }

    /// Adds what was read. All of them or none.
    pub fn add(&self, all: Vec<Read>, replace: bool) -> Result<Vec<String>, String> {
        let mut r = self.load()?;
        for x in &all {
            mcp::check_name(&x.name)?;
            x.server.check().map_err(|e| format!("{}: {e}", x.name))?;
            if r.servers.contains_key(&x.name) && !replace {
                return Err(format!("there is already a server called {}", x.name));
            }
        }
        let mut names = Vec::new();
        for mut x in all {
            if let Some(old) = r.servers.get(&x.name) {
                // A value or a sign-in was for the server it was given to.
                if old.bridged() {
                    vault::clear(self.keys, &x.name, old)?;
                }
                x.server.not_for.clone_from(&old.not_for);
                x.server.not_in.clone_from(&old.not_in);
                x.server.only_in.clone_from(&old.only_in);
            }
            for (n, v) in &x.values {
                vault::set_value(self.keys, &x.name, n, v)?;
            }
            forget(self.home, &x.name);
            names.push(x.name.clone());
            r.servers.insert(x.name, x.server);
        }
        self.save(r)?;
        Ok(names)
    }

    pub fn remove(&self, name: &str) -> Result<(), String> {
        let old = self.get(name)?;
        if old.bridged() {
            vault::clear(self.keys, name, &old)?;
        }
        forget(self.home, name);
        self.change(|r| drop(r.servers.remove(name)))
    }

    /// Gives a private name of a server its value.
    pub fn set_value(&self, name: &str, of: &str, value: &str) -> Result<(), String> {
        let s = self.get(name)?;
        if !s.private.iter().any(|p| p == of) {
            return Err(format!("{name} has no private value called {of}"));
        }
        if value.is_empty() || value.contains(['\r', '\n', '\0']) {
            return Err("a value is one line that is not empty".into());
        }
        vault::set_value(self.keys, name, of, value)?;
        forget(self.home, name);
        Ok(())
    }

    /// From now on it is signed in to; it asked for that.
    pub fn signs_in(&self, name: &str) -> Result<McpServer, String> {
        let mut s = self.get(name)?;
        if !s.sign_in {
            s.sign_in = true;
            s.check()?;
            self.change(|r| drop(r.servers.insert(name.to_owned(), s.clone())))?;
        }
        Ok(s)
    }

    pub fn sign_out(&self, name: &str) -> Result<(), String> {
        self.get(name)?;
        vault::end_session(self.keys, name)?;
        forget(self.home, name);
        Ok(())
    }

    pub fn who(&self, name: &str, who: Who) -> Result<(), String> {
        self.get(name)?;
        self.change(|r| {
            if let Some(s) = r.servers.get_mut(name) {
                (s.not_for, s.not_in, s.only_in) = (who.not_for, who.not_in, who.only_in);
            }
        })
    }

    /// Whether Director keeps the servers in the file `agent` reads.
    pub fn keep(&self, agent: &str, on: bool) -> Result<(), String> {
        if mcp::own_file(agent).is_none() {
            return Err(format!("{agent} is not given servers in a file of its own"));
        }
        if on {
            return self.change(|r| {
                r.kept.entry(agent.to_owned()).or_default();
            });
        }
        let Some(wrote) = self.load()?.kept.remove(agent) else {
            return Ok(());
        };
        mcp::keep_in_own_file(self.user()?, agent, &BTreeMap::new(), &wrote)?;
        self.change(|r| drop(r.kept.remove(agent)))
    }

    /// The servers the user's agents have of their own.
    pub fn found(&self, projects: &[(String, PathBuf)]) -> Result<Vec<Found>, String> {
        let r = self.load()?;
        let same = |a: &Path, b: &Path| a == b || a.canonicalize().ok() == b.canonicalize().ok();
        let of = |f: &Path| {
            let p = projects.iter().find(|(_, repo)| same(f, repo));
            p.map(|(id, _)| id.clone())
        };
        let mut all = mcp_from::in_agents(self.user()?, |a| settings::own_folder(self.home, a), of);
        // Not what Director wrote there itself.
        all.retain(|f| {
            !r.kept
                .get(f.agent)
                .is_some_and(|k| k.contains(&f.read.name))
        });
        Ok(all)
    }

    /// Takes one of these into the list, for the project it was for.
    pub fn copy(
        &self,
        agent: &str,
        name: &str,
        project: Option<&str>,
        projects: &[(String, PathBuf)],
    ) -> Result<(), String> {
        let mut one = self
            .found(projects)?
            .into_iter()
            .find(|f| f.agent == agent && f.read.name == name && f.project.as_deref() == project)
            .ok_or_else(|| format!("{agent} has no server called {name}"))?
            .read;
        one.server.only_in = project.map(|p| vec![p.to_owned()]);
        self.add(vec![one], false).map(drop)
    }

    fn user(&self) -> Result<&Path, String> {
        self.user
            .as_deref()
            .ok_or_else(|| "the user's folder is not known".into())
    }

    fn change(&self, f: impl FnOnce(&mut Registry)) -> Result<(), String> {
        let mut r = self.load()?;
        f(&mut r);
        self.save(r)
    }

    /// Saves the list, and brings the agents' own files up to date.
    fn save(&self, mut r: Registry) -> Result<(), String> {
        mcp::save(self.home, &r)?;
        let mut wrong = Vec::new();
        for (agent, wrote) in &mut r.kept {
            // Such a file is read in every project.
            let mut g = r.servers.clone();
            g.retain(|_, s| s.not_in.is_empty());
            let g = Registry {
                servers: g,
                ..Registry::default()
            };
            let to = To {
                agent,
                project: None,
            };
            let g = g.given(&self.exe, self.home, to).servers;
            match self
                .user()
                .and_then(|u| mcp::keep_in_own_file(u, agent, &g, wrote))
            {
                Ok(now) => *wrote = now,
                Err(e) => wrong.push(e),
            }
        }
        if !r.kept.is_empty() {
            mcp::save(self.home, &r)?;
        }
        if wrong.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "saved, but not for every agent: {}",
                wrong.join("; ")
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use director_providers::keys::MemoryKeys;

    #[test]
    fn the_list_is_managed_and_values_stay_in_the_keychain() {
        let t = tempfile::tempdir().expect("tmp");
        let keys = MemoryKeys::default();
        let (home, user) = (t.path().join("home"), t.path().join("user"));
        std::fs::create_dir_all(&home).expect("mkdir");
        let m = Servers {
            home: &home,
            user: Some(user.clone()),
            exe: "director".into(),
            keys: &keys,
        };
        let read = |t: &str| mcp_from::pasted(t).expect(t);
        m.add(read("claude mcp add -e KEY=value-7 db -- git db"), false)
            .expect("add");
        assert!(
            m.add(read("claude mcp add db -- git"), false).is_err(),
            "it is there"
        );
        let text = std::fs::read_to_string(home.join("mcp.toml"))
            .or_else(|_| std::fs::read_to_string(home.join("mcp.json")))
            .expect("the list");
        assert!(text.contains("KEY") && !text.contains("value-7"), "{text}");
        assert_eq!(m.rows().expect("rows")[0].state, State::Ready);

        // In Cursor's own file it is a bridge as well.
        m.keep("cursor", true).expect("keep");
        let cursor = || std::fs::read_to_string(user.join(".cursor/mcp.json")).expect("file");
        assert!(cursor().contains("bridge") && !cursor().contains("value-7"));
        assert!(
            m.found(&[]).expect("found").is_empty(),
            "that one is Director's"
        );
        let who = Who {
            not_in: vec!["shop".into()],
            ..Who::default()
        };
        m.who("db", who).expect("who");
        assert!(
            !cursor().contains("bridge"),
            "it would be read in that project too"
        );
        m.who("db", Who::default()).expect("who");

        // Another server under the name does not get the old one's value.
        m.add(read("claude mcp add -e KEY= db -- git"), true)
            .expect("replace");
        assert_eq!(m.rows().expect("rows")[0].state, State::NeedsValue);
        m.set_value("db", "KEY", "v").expect("value");
        assert!(m.set_value("db", "OTHER", "v").is_err());
        m.keep("cursor", false).expect("off");
        assert!(!cursor().contains("bridge"));

        std::fs::write(
            user.join(".claude.json"),
            r#"{"projects": {"/p": {"mcpServers": {"x": {"command": "x"}}}}}"#,
        )
        .expect("write");
        let projects = [("p".to_owned(), PathBuf::from("/p"))];
        m.copy("claude", "x", Some("p"), &projects).expect("copy");
        let x = m.get("x").expect("x");
        assert_eq!(x.only_in, Some(vec!["p".to_owned()]));
        assert_eq!(m.rows().expect("rows")[1].state, State::NotFound);
        m.remove("db").expect("remove");
        assert!(m.get("db").is_err() && vault::value(&keys, "db", "KEY").expect("get").is_none());
    }
}
