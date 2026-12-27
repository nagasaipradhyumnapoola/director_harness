//! Per-agent settings the user chooses once (parity rows O-A03 and O-A05,
//! ADR-044): how much an agent may do without asking, and which of the
//! user's accounts it runs as.
//!
//! An account is a folder of the agent CLI's own configuration, passed
//! with the CLI's own variable (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`). The
//! user signs in inside it with the CLI itself; Director never opens what
//! the CLI keeps there. Two accounts can run side by side, and switching
//! is choosing another folder for the next launch.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::headless::AgentPermissions;

pub const FILE: &str = "agents.toml";

/// The variable each CLI reads its configuration folder from. Only those
/// documented by the vendor; an agent missing here has no accounts.
pub fn account_var(agent: &str) -> Option<&'static str> {
    match agent {
        "claude" => Some("CLAUDE_CONFIG_DIR"),
        "codex" => Some("CODEX_HOME"),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// As the CLI does it by itself. Where nobody can be asked, `Edits`.
    Ask,
    /// Edit files in the workspace; anything else as the CLI asks.
    Edits,
    /// Skip the CLI's approval prompts.
    Full,
}

impl From<Mode> for AgentPermissions {
    fn from(m: Mode) -> Self {
        match m {
            Mode::Ask | Mode::Edits => Self::Edits,
            Mode::Full => Self::Full,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Mode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Passed to the CLI's own model flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// How long it thinks, in the CLI's own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Those in terminals use one background server together, where the CLI
    /// has such. Without it each has its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared_server: bool,
    /// Chats go on as the user's next account when this one's plan has
    /// nothing left (ADR-094).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub switch_at_limit: bool,
}

pub type Settings = BTreeMap<String, AgentSettings>;

pub fn load(home: &Path) -> Result<Settings, String> {
    match std::fs::read_to_string(home.join(FILE)) {
        Ok(t) => toml::from_str(&t).map_err(|e| format!("{FILE}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::new()),
        Err(e) => Err(format!("{FILE}: {e}")),
    }
}

pub fn save(home: &Path, s: &Settings) -> Result<(), String> {
    std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
    let text = toml::to_string_pretty(s).map_err(|e| e.to_string())?;
    let tmp = home.join(format!("{FILE}.tmp"));
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, home.join(FILE)).map_err(|e| e.to_string())
}

pub fn check_account(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 40
        && !name.starts_with(['.', '-'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{name:?}: an account name is letters, digits, . _ and -"
        ))
    }
}

/// Where an account's configuration lives.
pub fn account_dir(home: &Path, agent: &str, account: &str) -> Result<PathBuf, String> {
    check_account(account)?;
    if account_var(agent).is_none() {
        return Err(format!("{agent} has no way to choose an account folder"));
    }
    Ok(home.join("accounts").join(agent).join(account))
}

/// The accounts made for `agent`.
pub fn accounts(home: &Path, agent: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(home.join("accounts").join(agent))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| check_account(n).is_ok())
        .collect();
    v.sort();
    v
}

/// Makes the account's folder, readable by this user only.
pub fn make_account(home: &Path, agent: &str, account: &str) -> Result<PathBuf, String> {
    let d = account_dir(home, agent, account)?;
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    Ok(d)
}

/// What a launch of `agent` gets in its environment: its account's folder,
/// when one is chosen. An account chosen but not made is an error, not a
/// silent launch as the default account.
pub fn launch_env(home: &Path, agent: &str) -> Result<Vec<(String, OsString)>, String> {
    let s = load(home)?;
    env_as(home, agent, s.get(agent).and_then(|a| a.account.as_deref()))
}

/// The same for this account, whichever is chosen.
pub fn env_as(
    home: &Path,
    agent: &str,
    account: Option<&str>,
) -> Result<Vec<(String, OsString)>, String> {
    let Some(name) = account else {
        return Ok(Vec::new());
    };
    let var = account_var(agent).ok_or_else(|| format!("{agent} has no accounts"))?;
    let d = account_dir(home, agent, name)?;
    if !d.is_dir() {
        return Err(format!(
            "the {agent} account {name} is not set up; run `director agents login {agent} --account {name}`"
        ));
    }
    Ok(vec![(var.to_owned(), d.into_os_string())])
}

/// The user's own folder.
#[must_use]
pub fn user_folder() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// The folder `agent` will keep its configuration in when that is not the
/// usual one: of its account, or as its own variable says.
#[must_use]
pub fn own_folder(home: &Path, agent: &str) -> Option<PathBuf> {
    let set = |v: &str| {
        std::env::var_os(v)
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
    };
    if agent == "gemini" {
        // Its variable names the folder that `.gemini` is in.
        return set("GEMINI_CLI_HOME").map(|d| d.join(".gemini"));
    }
    let chosen = launch_env(home, agent).ok()?.into_iter().next();
    chosen
        .map(|(_, d)| d.into())
        .or_else(|| set(account_var(agent)?))
}

/// The model the user chose for `agent`, if any.
pub fn model(home: &Path, agent: &str) -> Result<Option<String>, String> {
    Ok(load(home)?.remove(agent).and_then(|a| a.model))
}

/// The effort the user chose for `agent`, if any.
pub fn effort(home: &Path, agent: &str) -> Result<Option<String>, String> {
    Ok(load(home)?.remove(agent).and_then(|a| a.effort))
}

/// The permission mode the user chose for `agent`, if any.
pub fn permissions(home: &Path, agent: &str) -> Result<Option<AgentPermissions>, String> {
    Ok(load(home)?
        .get(agent)
        .and_then(|a| a.permissions)
        .map(AgentPermissions::from))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_is_a_folder_passed_by_the_cli_s_own_variable() {
        let t = tempfile::tempdir().expect("tmp");
        let home = t.path();
        assert!(launch_env(home, "claude").expect("none").is_empty());
        let mut s = Settings::new();
        s.insert(
            "claude".into(),
            AgentSettings {
                permissions: Some(Mode::Full),
                account: Some("work".into()),
                ..Default::default()
            },
        );
        save(home, &s).expect("save");
        assert_eq!(load(home).expect("load"), s);
        // Chosen but not made: refused, not launched as someone else.
        assert!(launch_env(home, "claude").is_err());
        let d = make_account(home, "claude", "work").expect("make");
        let env = launch_env(home, "claude").expect("env");
        assert_eq!(
            env,
            vec![("CLAUDE_CONFIG_DIR".to_owned(), d.into_os_string())]
        );
        assert_eq!(
            permissions(home, "claude").expect("p"),
            Some(AgentPermissions::Full)
        );
        assert_eq!(permissions(home, "codex").expect("p"), None);
        make_account(home, "claude", "personal").expect("make");
        assert_eq!(accounts(home, "claude"), ["personal", "work"]);
        for bad in ["", "../x", "-x", "a b", ".x"] {
            assert!(account_dir(home, "claude", bad).is_err(), "{bad}");
        }
        assert!(
            account_dir(home, "aider", "work").is_err(),
            "no variable for it"
        );
    }
}
