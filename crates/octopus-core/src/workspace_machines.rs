//! A machine for one workspace, made when the workspace is and gone with it
//! (ADR-089). `.octopus/workspace.toml` names the commands that make it
//! at whichever provider the user has, and Octopus knows none of them: a
//! command prints how to reach the machine, and that is all it has to do.
//!
//! The commands are the project's code. They run on this computer, once the
//! user trusted that exact file, like its setup commands do.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{turn::Held, worktrees};

/// Holds the machines of a project's workspaces, in the project's state.
pub const FILE: &str = "workspace-machines.json";

/// One kind of machine, as the workspace file describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub name: String,
    /// Makes a machine, and ends with a line of JSON: an [`Answer`].
    pub create: String,
    /// Ends the machine and what it costs. Without it one could be made that
    /// nothing here can stop.
    pub destroy: String,
    /// Stops it for a while. It has to keep its disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspend: Option<String>,
    /// Starts it again. It may print a new [`Answer`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<String>,
}

impl Recipe {
    pub(crate) fn check(&self) -> Result<(), String> {
        let named = (1..=40).contains(&self.name.len())
            && !self.name.starts_with('-')
            && self
                .name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !named {
            return Err(format!(
                "{}: a machine is named with lowercase letters, digits and -",
                worktrees::FILE
            ));
        }
        let commands = [
            Some(&self.create),
            Some(&self.destroy),
            self.suspend.as_ref(),
            self.resume.as_ref(),
        ];
        if commands
            .into_iter()
            .flatten()
            .any(|c| c.trim().is_empty() || c.chars().any(char::is_control))
        {
            return Err(format!(
                "{}: each command of machine {} is one line",
                worktrees::FILE,
                self.name
            ));
        }
        if self.suspend.is_some() != self.resume.is_some() {
            return Err(format!(
                "{}: machine {} needs both suspend and resume, or neither",
                worktrees::FILE,
                self.name
            ));
        }
        Ok(())
    }
}

/// The machine `name` of the project's workspace file, once the user trusts
/// that file.
pub fn recipe(home: &Path, repo: &Path, name: &str) -> Result<Recipe, String> {
    let (c, text) = worktrees::load(repo)?;
    let r = c
        .machines
        .into_iter()
        .find(|m| m.name == name)
        .ok_or_else(|| format!("{} names no machine {name}", worktrees::FILE))?;
    if !worktrees::trusted(home, repo, &text) {
        return Err(format!(
            "{} is not trusted, so its commands do not run. Read it, then run `octopus workspace \
             trust --yes`",
            worktrees::FILE
        ));
    }
    Ok(r)
}

/// How to reach a machine, as the last line its command printed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Answer {
    /// `user@address`, or an alias from the user's SSH configuration.
    pub ssh: Option<String>,
    pub port: Option<u16>,
    /// The private key to use, a path from the workspace's folder.
    pub identity: Option<PathBuf>,
    /// The machine's public host key, as `ssh-ed25519 AAAA…`. Without it
    /// the user is asked about the key, as `ssh` does.
    pub host_key: Option<String>,
    pub windows: bool,
    /// A WSL distribution of this computer, instead of `ssh`.
    pub wsl: Option<String>,
    /// Where the project goes there; Octopus chooses without it.
    pub folder: Option<String>,
    /// What the provider calls it. The other commands get it back.
    pub id: Option<String>,
}

/// The last line of `output` that is an answer.
pub fn answer(output: &str) -> Result<Option<Answer>, String> {
    let Some(line) = output
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| l.starts_with('{') && l.ends_with('}'))
    else {
        return Ok(None);
    };
    let a: Answer = serde_json::from_str(line)
        .map_err(|e| format!("its last line of JSON does not say how to reach the machine: {e}"))?;
    if a.ssh.is_some() == a.wsl.is_some() {
        return Err("its last line of JSON needs either `ssh` or `wsl`".into());
    }
    let odd = |s: &Option<String>| {
        s.as_ref()
            .is_some_and(|s| s.trim().is_empty() || s.chars().any(char::is_control))
    };
    if odd(&a.folder) || odd(&a.id) || odd(&a.host_key) {
        return Err("its last line of JSON has an empty value in it".into());
    }
    Ok(Some(a))
}

/// A public host key as a line of a `known_hosts` that is for this machine
/// alone, so any address of it will do.
pub fn known_hosts(key: &str) -> Result<String, String> {
    let mut w = key.split_whitespace();
    let (Some(kind), Some(k)) = (w.next(), w.next()) else {
        return Err("host_key is `ssh-ed25519 AAAA…`".into());
    };
    let kind_ok = ["ssh-", "ecdsa-", "sk-"]
        .iter()
        .any(|p| kind.starts_with(p))
        && kind
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'@' | b'.'));
    let key_ok = k
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
    if !kind_ok || !key_ok {
        return Err("host_key is `ssh-ed25519 AAAA…`".into());
    }
    Ok(format!("* {kind} {k}\n"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Creating,
    Ready,
    Suspending,
    Suspended,
    Resuming,
    Destroying,
    /// Something went wrong; the machine may still be there and cost money.
    Failed,
}

impl Phase {
    /// Something is being done, by a process that may have died since.
    pub fn passing(self) -> bool {
        matches!(
            self,
            Self::Creating | Self::Suspending | Self::Resuming | Self::Destroying
        )
    }
}

/// The machine of one workspace.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rented {
    pub workspace: String,
    /// As it was when the machine was made: a file that changed since
    /// neither leaves it running nor has other commands end it.
    pub recipe: Recipe,
    /// Its name among the user's machines.
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The project's folder there, once the work is in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub phase: Phase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub at: DateTime<Utc>,
    /// The files as they last were on both sides, as a tree of git.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same: Option<String>,
}

/// All of a project, as they were written down.
pub fn load(state: &Path) -> Result<Vec<Rented>, String> {
    match std::fs::read(state.join(FILE)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{FILE}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{FILE}: {e}")),
    }
}

/// All of a project as they are: what a process that is gone was doing did
/// not come to its end.
pub fn seen(state: &Path) -> Result<Vec<Rented>, String> {
    let mut all = load(state)?;
    for r in &mut all {
        if !r.phase.passing() {
            continue;
        }
        let Ok(_held) = hold(state, &r.workspace) else {
            continue;
        };
        // It may have come to its end since the list was read.
        let now = load(state)?;
        if let Some(now) = now.into_iter().find(|n| n.workspace == r.workspace) {
            *r = now;
        }
        if r.phase.passing() {
            r.phase = Phase::Failed;
            r.detail = Some("It was interrupted".into());
        }
    }
    Ok(all)
}

/// Where a project is on `host`, when that is a workspace's machine.
pub fn folder_on(state: &Path, host: &str) -> Option<String> {
    let all = load(state).ok()?;
    all.into_iter().find(|r| r.host == host)?.folder
}

fn locks(state: &Path) -> Result<PathBuf, String> {
    let d = state.join("workspace-machines");
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    Ok(d)
}

fn lock(path: &Path) -> Result<std::fs::File, String> {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The right to do something with a workspace's machine, until it is
/// dropped. Fails while somebody else does.
pub fn hold(state: &Path, workspace: &str) -> Result<Held, String> {
    worktrees::check_name(workspace)?;
    let f = lock(&locks(state)?.join(format!("{workspace}.lock")))?;
    f.try_lock()
        .map_err(|_| format!("something is being done with the machine of {workspace}"))?;
    Ok(Held::of(f))
}

/// The file with the one host key that is accepted from a workspace's
/// machine.
pub fn known_hosts_file(state: &Path, workspace: &str) -> Result<PathBuf, String> {
    worktrees::check_name(workspace)?;
    Ok(locks(state)?.join(format!("{workspace}.known_hosts")))
}

/// Changes the list as it is now, while nobody else does.
pub fn update<T>(state: &Path, f: impl FnOnce(&mut Vec<Rented>) -> T) -> Result<T, String> {
    let turn = lock(&locks(state)?.join("list.lock"))?;
    turn.lock().map_err(|e| e.to_string())?;
    let mut all = load(state)?;
    let out = f(&mut all);
    let path = state.join(FILE);
    let tmp = state.join(format!("{FILE}.tmp"));
    let text = serde_json::to_vec_pretty(&all).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, &path))
        .map_err(|e| format!("{FILE}: {e}"))?;
    Ok(out)
}

/// A name for the machine of `workspace` that none of `taken` has, among
/// names a machine can have.
pub fn host_name(project: &str, workspace: &str, taken: &[String]) -> String {
    let plain: String = format!("{project}-{workspace}")
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let words: Vec<&str> = plain.split('-').filter(|w| !w.is_empty()).collect();
    let mut base = words.join("-");
    // The end tells workspaces apart; the project's name gives way.
    let over = base.len().saturating_sub(34);
    base = base[over..].trim_matches('-').to_owned();
    if base.is_empty() {
        base = "workspace".into();
    }
    if !taken.contains(&base) {
        return base;
    }
    let mut n = 2;
    loop {
        let name = format!("{base}-{n}");
        if !taken.contains(&name) {
            return name;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe() -> Recipe {
        Recipe {
            name: "sandbox".into(),
            create: "sh vm.sh create".into(),
            destroy: "sh vm.sh destroy".into(),
            suspend: None,
            resume: None,
        }
    }

    #[test]
    fn a_recipe_can_always_end_what_it_makes() {
        assert!(recipe().check().is_ok());
        for bad in [
            Recipe {
                name: "My VM".into(),
                ..recipe()
            },
            Recipe {
                destroy: " ".into(),
                ..recipe()
            },
            Recipe {
                create: "a\nb".into(),
                ..recipe()
            },
            Recipe {
                suspend: Some("x".into()),
                ..recipe()
            },
        ] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_last_line_says_how_to_reach_it() {
        let said = "making it…\n{\"ssh\":\"old@10.0.0.1\"}\n\
                    {\"ssh\":\"me@10.0.0.7\",\"port\":2222,\"id\":\"vm-7\"}\nready\n";
        let a = answer(said).expect("answer").expect("one");
        assert_eq!(a.ssh.as_deref(), Some("me@10.0.0.7"));
        assert_eq!((a.port, a.id.as_deref()), (Some(2222), Some("vm-7")));
        assert_eq!(answer("nothing here").expect("none"), None);
        for bad in [
            "{}",
            "{\"ssh\":\"a@b\",\"wsl\":\"c\"}",
            "{\"ssh\":\"a@b\",\"sudo\":true}",
            "{\"ssh\":\"a@b\",\"id\":\"\"}",
        ] {
            assert!(answer(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_host_key_is_one_key() {
        assert_eq!(
            known_hosts("ssh-ed25519 AAAA+/= root@vm").expect("key"),
            "* ssh-ed25519 AAAA+/=\n"
        );
        for bad in ["", "ssh-ed25519", "@cert-authority * x", "ssh-rsa A\"B"] {
            assert!(known_hosts(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn names_are_those_of_machines() {
        assert_eq!(host_name("Shop", "claude-1", &[]), "shop-claude-1");
        let taken = ["shop-a".to_owned(), "shop-a-2".to_owned()];
        assert_eq!(host_name("shop", "a", &taken), "shop-a-3");
        let long = host_name(&"p".repeat(60), "fix_the.cart", &[]);
        assert!(long.len() <= 40 && long.ends_with("fix-the-cart"), "{long}");
        assert_eq!(host_name("", "_", &[]), "workspace");
    }

    #[test]
    fn what_was_interrupted_is_said() {
        let tmp = tempfile::tempdir().expect("tmp");
        let state = tmp.path();
        let r = Rented {
            workspace: "a".into(),
            recipe: recipe(),
            host: "shop-a".into(),
            id: None,
            folder: Some("/work".into()),
            phase: Phase::Creating,
            detail: None,
            at: Utc::now(),
            same: None,
        };
        update(state, |all| all.push(r)).expect("write");
        assert_eq!(folder_on(state, "shop-a").as_deref(), Some("/work"));
        assert_eq!(folder_on(state, "other"), None);
        let held = hold(state, "a").expect("hold");
        assert!(hold(state, "a").is_err());
        assert_eq!(seen(state).expect("seen")[0].phase, Phase::Creating);
        drop(held);
        assert_eq!(seen(state).expect("seen")[0].phase, Phase::Failed);
        assert!(hold(state, "../a").is_err());
    }
}
