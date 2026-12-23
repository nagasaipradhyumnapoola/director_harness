//! Bringing the work of agents in their own workspaces into the project,
//! one after another, without ever leaving a conflict in it (ADR-054).
//!
//! Whether two pieces of work collide is found out with `git merge-tree`,
//! which merges in git's store and touches no file. Work lands only when it
//! merges cleanly and the project's checks pass on the result; the project
//! then moves forward to exactly what was checked. What collides goes back
//! to its own agent, in its own workspace.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use director_core::worktrees;
use director_tools::{SecretEnv, is_secret_path, run_check};
use futures_util::{StreamExt, stream};
use serde::Serialize;

use crate::Programs;
use crate::git::Git;
use crate::trouble::{Kind, Trouble};

const CHECK: Duration = Duration::from_secs(1800);
/// The last lines of a failed check that are kept.
const SAID: usize = 4_000;

/// One agent's workspace beside the others.
#[derive(Debug, Clone, Serialize)]
pub struct Lane {
    pub name: String,
    pub path: PathBuf,
    pub branch: Option<String>,
    /// Commits the project does not have.
    pub ahead: u32,
    /// Commits of the project it does not have.
    pub behind: u32,
    /// Everything it changed, committed or not.
    pub files: Vec<String>,
    /// Some of that is not committed yet.
    pub unsaved: bool,
    /// Files whose changes collide with the project as it is now.
    pub clash: Vec<String>,
    /// Others that change the same files.
    pub meets: Vec<Meets>,
    /// Why it could not be looked at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Meets {
    pub with: String,
    pub files: Vec<String>,
    /// Those of them that would not merge by themselves.
    pub clash: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Landing {
    Landed {
        commit: String,
        branch: String,
        files: Vec<String>,
        /// The project's checks were not trusted, so none ran.
        checks_skipped: bool,
    },
    /// It holds nothing the project does not have.
    Nothing,
    /// Both changed the same places. The project is as it was.
    Clash {
        files: Vec<String>,
        /// For its agent: how to bring the work up to date.
        prompt: String,
    },
    /// A check failed on the merged result. The project is as it was; the
    /// workspace holds the merged result, for its agent to repair.
    Failed {
        check: String,
        output: String,
        prompt: String,
    },
}

/// How many workspaces are looked at at the same time.
const AT_ONCE: usize = 8;

pub struct Lanes<'a> {
    pub programs: &'a Programs,
    pub home: &'a Path,
    pub repo: &'a Path,
}

fn other(m: impl Into<String>) -> Trouble {
    Trouble::new(Kind::Other, "git", m)
}

/// What an agent is told whose work meets work that landed before.
fn bring_up_to_date(branch: &str, files: &[String]) -> String {
    format!(
        "Other work landed in {branch} first and changed the same places as you in: {}. Bring your \
         work up to date: run `git merge {branch}` in this folder, settle every conflict so that \
         both changes keep working (never drop the other one), check that it works, and commit \
         the merge. Change nothing else.",
        files.join(", ")
    )
}

fn repair(branch: &str, check: &str, output: &str) -> String {
    format!(
        "Your work now holds the newest {branch} as well, and together they fail `{check}`. Find \
         out why, repair it here so that both keep working, and commit. It ended with:\n{output}"
    )
}

/// The end of `s`, from a line's start.
fn tail(s: &str) -> String {
    let s = s.trim_end();
    let from = s.len().saturating_sub(SAID);
    let from = (from..=s.len())
        .find(|i| s.is_char_boundary(*i))
        .unwrap_or(s.len());
    s[from..].to_owned()
}

impl Lanes<'_> {
    const fn git<'b>(&'b self, repo: &'b Path) -> Git<'b> {
        Git {
            programs: self.programs,
            repo,
        }
    }

    async fn workspaces(&self) -> Result<Vec<worktrees::Info>, Trouble> {
        worktrees::list(self.home, self.repo).await.map_err(other)
    }

    /// Every workspace: what it changed, and whom it meets.
    pub async fn look(&self) -> Result<Vec<Lane>, Trouble> {
        let main = self.git(self.repo);
        let head = main.commit_of("HEAD").await?;
        // With what is not committed there: it is where the work must go.
        let project = main.snapshot(&[]).await?;
        let but = self.brought()?;
        // Side by side: each is a handful of git runs, and there may be many.
        let looks = self.workspaces().await?.into_iter().map(async |w| {
            let mut lane = Lane {
                name: w.name,
                path: w.path.clone(),
                branch: w.branch,
                ahead: 0,
                behind: 0,
                files: Vec::new(),
                unsaved: false,
                clash: Vec::new(),
                meets: Vec::new(),
                trouble: None,
            };
            let r = self
                .look_at(&w.path, &but, [&head, &project], &mut lane)
                .await;
            let snap = match r {
                Ok(s) => Some(s),
                Err(t) => {
                    lane.trouble = Some(t.to_string());
                    None
                }
            };
            (lane, snap)
        });
        let (mut out, snaps): (Vec<Lane>, Vec<Option<String>>) = stream::iter(looks)
            .buffered(AT_ONCE)
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .unzip();
        for a in 0..out.len() {
            for b in a + 1..out.len() {
                let (Some(x), Some(y)) = (&snaps[a], &snaps[b]) else {
                    continue;
                };
                let theirs: BTreeSet<&String> = out[b].files.iter().collect();
                let files: Vec<String> = out[a]
                    .files
                    .iter()
                    .filter(|f| theirs.contains(f))
                    .cloned()
                    .collect();
                if files.is_empty() {
                    continue;
                }
                let clash = main.merged(x, y).await?.err().unwrap_or_default();
                for (one, two) in [(a, b), (b, a)] {
                    let with = out[two].name.clone();
                    out[one].meets.push(Meets {
                        with,
                        files: files.clone(),
                        clash: clash.clone(),
                    });
                }
            }
        }
        Ok(out)
    }

    async fn look_at(
        &self,
        path: &Path,
        but: &[String],
        [head, project]: [&str; 2],
        lane: &mut Lane,
    ) -> Result<String, Trouble> {
        // Paths are named as the project's folder sees them.
        let (main, git) = (self.git(self.repo), self.git(path));
        let mine = git.commit_of("HEAD").await?;
        let snap = git.snapshot(but).await?;
        (lane.behind, lane.ahead) = git.apart(head, &mine).await?;
        lane.files = main.changed_since(head, &snap).await?;
        lane.unsaved = snap != mine;
        if !lane.files.is_empty() {
            lane.clash = main.merged(project, &snap).await?.err().unwrap_or_default();
        }
        Ok(snap)
    }

    /// The last commit of workspace `name`.
    pub async fn head(&self, name: &str) -> Result<String, Trouble> {
        let w = self.workspace(name).await?;
        self.git(&w.path).commit_of("HEAD").await
    }

    /// The project's last commit.
    pub async fn newest(&self) -> Result<String, Trouble> {
        self.git(self.repo).commit_of("HEAD").await
    }

    /// The last commit of workspace `name`, when it merges with `project`
    /// and no merge of its own is under way. `project` is what its agent was
    /// asked to merge: others may have landed since, which is not its fault.
    pub async fn ready(&self, name: &str, project: &str) -> Result<Option<String>, Trouble> {
        let w = self.workspace(name).await?;
        let git = self.git(&w.path);
        if git.status().await?.operation.is_some() {
            return Ok(None);
        }
        let mine = git.commit_of("HEAD").await?;
        Ok(git.merged(project, &mine).await?.is_ok().then_some(mine))
    }

    async fn workspace(&self, name: &str) -> Result<worktrees::Info, Trouble> {
        self.workspaces()
            .await?
            .into_iter()
            .find(|w| w.name == name)
            .ok_or_else(|| {
                Trouble::new(
                    Kind::NotFound,
                    "git",
                    format!("There is no workspace called {name}."),
                )
            })
    }

    /// Lands the work of workspace `name`. `message` is for what it did not
    /// commit itself.
    pub async fn land(&self, name: &str, message: Option<&str>) -> Result<Landing, Trouble> {
        let _turn = self.turn().await?;
        let w = self.workspace(name).await?;
        let (main, git) = (self.git(self.repo), self.git(&w.path));
        let target = main.status().await?;
        let branch = target.branch.ok_or_else(|| {
            other("The project is not on a branch, so there is nothing to land on.")
        })?;
        if let Some(op) = target.operation {
            return Err(other(format!(
                "The project is in the middle of a {op}. Finish it first."
            )));
        }
        self.save(&git, name, message).await?;
        let (cfg, text) = worktrees::load(self.repo).map_err(other)?;
        let trusted = worktrees::trusted(self.home, self.repo, &text);
        // The project may move while the checks run.
        for _ in 0..3 {
            let ours = main.commit_of("HEAD").await?;
            let theirs = git.commit_of("HEAD").await?;
            let (behind, ahead) = git.apart(&ours, &theirs).await?;
            if ahead == 0 {
                return Ok(Landing::Nothing);
            }
            let files = main.changed_since(&ours, &theirs).await?;
            self.not_in_the_way(&main, &files).await?;
            if behind > 0 {
                let tree = match git.merged(&ours, &theirs).await? {
                    Ok(tree) => tree,
                    Err(files) => {
                        let prompt = bring_up_to_date(&branch, &files);
                        return Ok(Landing::Clash { files, prompt });
                    }
                };
                // In the workspace first: that is where its checks can run,
                // with the packages it was set up with.
                let m = git
                    .commit_tree(
                        &tree,
                        &[&theirs, &ours],
                        &format!("Merge {branch} into {name}"),
                    )
                    .await?;
                git.forward(&m).await?;
            }
            let checked = git.commit_of("HEAD").await?;
            if trusted {
                for c in &cfg.checks {
                    let r = run_check(c, &w.path, CHECK, &SecretEnv::default())
                        .await
                        .map_err(|e| other(format!("`{c}` could not run: {e}")))?;
                    if r.timed_out || r.exit_code != Some(0) {
                        let output = tail(&r.output);
                        return Ok(Landing::Failed {
                            prompt: repair(&branch, c, &output),
                            check: c.clone(),
                            output,
                        });
                    }
                }
                let now = git.status().await?;
                if now.head.as_deref() != Some(checked.as_str())
                    || now
                        .changes
                        .iter()
                        .any(|c| c.unstaged != Some("untracked") || c.staged.is_some())
                {
                    return Err(other(format!(
                        "{name} changed while it was checked. Land it again once its agent is done."
                    )));
                }
            }
            if main.commit_of("HEAD").await? != ours {
                continue;
            }
            main.forward(&checked).await?;
            return Ok(Landing::Landed {
                commit: checked,
                branch,
                files,
                checks_skipped: !trusted && !cfg.checks.is_empty(),
            });
        }
        Err(other(
            "The project kept changing while the work was checked. Try again in a moment.",
        ))
    }

    /// What a workspace got from the project besides its commits, such as
    /// installed packages: not the agent's work.
    fn brought(&self) -> Result<Vec<String>, Trouble> {
        let (c, _) = worktrees::load(self.repo).map_err(other)?;
        Ok(c.copy.into_iter().chain(c.share).collect())
    }

    /// Commits what the agent left uncommitted.
    async fn save(&self, git: &Git<'_>, name: &str, message: Option<&str>) -> Result<(), Trouble> {
        let s = git.status().await?;
        if let Some(op) = s.operation {
            return Err(Trouble::new(
                Kind::Conflict,
                "git",
                format!("{name} is in the middle of a {op}. Its agent has to finish it first."),
            ));
        }
        let paths = git.unsaved(&self.brought()?).await?;
        if paths.is_empty() {
            return Ok(());
        }
        // Never taken along by the way: once committed it is in the history.
        if let Some(c) = s.changes.iter().find(|c| {
            c.unstaged == Some("untracked") && paths.contains(&c.path) && is_secret_path(&c.path)
        }) {
            return Err(other(format!(
                "{} looks like it holds a secret. Have git ignore it, or commit it yourself.",
                c.path
            )));
        }
        git.stage(&paths).await?;
        let words = name.replace(['-', '_'], " ");
        let m = message
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or(&words);
        git.commit(m).await.map(drop)
    }

    /// The user's own unfinished changes are never written over.
    async fn not_in_the_way(&self, main: &Git<'_>, files: &[String]) -> Result<(), Trouble> {
        let mine: Vec<String> = main
            .status()
            .await?
            .changes
            .into_iter()
            .map(|c| c.path)
            .filter(|p| files.contains(p))
            .collect();
        if mine.is_empty() {
            return Ok(());
        }
        Err(Trouble::new(
            Kind::Conflict,
            "git",
            format!(
                "You have changes of your own that are not committed in {}, which this work \
                 changes too.",
                mine.join(", ")
            ),
        )
        .fix("Commit them, and land it again: Director then merges the two."))
    }

    /// One landing at a time for a project, whoever asks.
    async fn turn(&self) -> Result<std::fs::File, Trouble> {
        let io = |e: std::io::Error| other(e.to_string());
        let root = worktrees::root(self.home, self.repo).map_err(other)?;
        std::fs::create_dir_all(&root).map_err(io)?;
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.with_extension("landing"))
            .map_err(io)?;
        for _ in 0..3_000 {
            match f.try_lock() {
                Ok(()) => return Ok(f),
                Err(std::fs::TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                Err(std::fs::TryLockError::Error(e)) => return Err(io(e)),
            }
        }
        Err(other("Another piece of work is still landing."))
    }
}
