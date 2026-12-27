//! Quick Commands (parity row O-C02, ADR-047): commands and agent launches
//! saved by project, opened in a terminal in the project's folder.
//!
//! They live in the project's state folder, like automations: a cloned
//! repository cannot add a command that runs when a button is pressed.

use std::path::Path;

use serde::{Deserialize, Serialize};

pub const FILE: &str = "commands.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickCommand {
    pub name: String,
    /// Typed into a shell and run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Or an agent started in a terminal...
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// ...with this first prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

impl QuickCommand {
    pub fn check(&self) -> Result<(), String> {
        let n = &self.name;
        if n.trim().is_empty() || n.len() > 60 || n.chars().any(char::is_control) {
            return Err("a name is 1 to 60 characters, none of them control characters".into());
        }
        match (&self.command, &self.agent) {
            (Some(c), None) if !c.trim().is_empty() => {
                if c.chars().any(|ch| ch.is_control() && ch != '\t') {
                    return Err("a command is one line".into());
                }
                if self.prompt.is_some() {
                    return Err("a prompt goes with an agent, not a command".into());
                }
                Ok(())
            }
            (None, Some(a)) if !a.trim().is_empty() => Ok(()),
            _ => Err("a quick command has a command or an agent, not both".into()),
        }
    }
}

pub fn load(state: &Path) -> Result<Vec<QuickCommand>, String> {
    match std::fs::read(state.join(FILE)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{FILE}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{FILE}: {e}")),
    }
}

pub fn save(state: &Path, all: &[QuickCommand]) -> Result<(), String> {
    std::fs::create_dir_all(state).map_err(|e| e.to_string())?;
    let tmp = state.join(format!("{FILE}.tmp"));
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(all).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, state.join(FILE)).map_err(|e| e.to_string())
}

/// Adds it, or replaces the one of that name.
pub fn put(state: &Path, q: QuickCommand) -> Result<(), String> {
    q.check()?;
    let mut all = load(state)?;
    match all.iter_mut().find(|x| x.name == q.name) {
        Some(x) => *x = q,
        None => all.push(q),
    }
    save(state, &all)
}

/// Whether there was one of that name.
pub fn remove(state: &Path, name: &str) -> Result<bool, String> {
    let mut all = load(state)?;
    let before = all.len();
    all.retain(|x| x.name != name);
    if all.len() == before {
        return Ok(false);
    }
    save(state, &all).map(|()| true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_commands_are_kept_by_name_and_checked() {
        let t = tempfile::tempdir().expect("tmp");
        let cmd = |name: &str, c: &str| QuickCommand {
            name: name.into(),
            command: Some(c.into()),
            agent: None,
            prompt: None,
        };
        put(t.path(), cmd("test", "cargo test")).expect("put");
        put(
            t.path(),
            QuickCommand {
                name: "review".into(),
                command: None,
                agent: Some("claude".into()),
                prompt: Some("review the last commit".into()),
            },
        )
        .expect("put");
        put(t.path(), cmd("test", "cargo test -q")).expect("replace");
        let all = load(t.path()).expect("load");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].command.as_deref(), Some("cargo test -q"));
        assert!(remove(t.path(), "review").expect("rm"));
        assert!(!remove(t.path(), "review").expect("rm"));
        for bad in [
            cmd("x", "echo a\necho b"),
            cmd("", "ls"),
            QuickCommand {
                name: "y".into(),
                command: Some("ls".into()),
                agent: Some("claude".into()),
                prompt: None,
            },
            QuickCommand {
                name: "z".into(),
                command: Some("ls".into()),
                agent: None,
                prompt: Some("p".into()),
            },
        ] {
            assert!(put(t.path(), bad.clone()).is_err(), "{bad:?}");
        }
    }
}
