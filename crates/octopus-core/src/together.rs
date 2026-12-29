//! One task over several repositories (ADR-059): a folder that holds a
//! workspace of each, which the agent works in as a whole.
//!
//! `together/<name>/<folder>` is a real git worktree of one repository. Which
//! ones belong together is noted beside that folder, in
//! `together/<name>.json`, where the agent has no business.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::worktrees::{self, Created, Removed};

/// More would be a monorepo by other means, and each is a whole checkout.
pub const MOST: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub repo: PathBuf,
    /// Its folder in the task's.
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub name: String,
    /// The first leads: the task was started from its project.
    pub members: Vec<Member>,
}

pub(crate) fn base(home: &Path) -> PathBuf {
    home.join("together")
}

pub(crate) fn same(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

impl Task {
    /// The folder the agent works in.
    pub fn folder(&self, home: &Path) -> PathBuf {
        base(home).join(&self.name)
    }

    pub fn path(&self, home: &Path, m: &Member) -> PathBuf {
        self.folder(home).join(&m.folder)
    }

    pub fn leads(&self, repo: &Path) -> bool {
        self.members.first().is_some_and(|m| same(&m.repo, repo))
    }

    pub fn of(&self, repo: &Path) -> Option<&Member> {
        self.members.iter().find(|m| same(&m.repo, repo))
    }

    /// For the agent: what lies where.
    pub fn brief(&self) -> String {
        let folders: Vec<String> = self
            .members
            .iter()
            .map(|m| format!("`{}`", m.folder))
            .collect();
        format!(
            "This task is over several repositories. Each is a folder here: {}. They are separate \
             git repositories: run git in the folder it is about, and commit in each one you \
             change. What you do lands in all of them together.",
            folders.join(", ")
        )
    }

    /// What lies beside the repositories, which no git keeps.
    pub fn loose(&self, home: &Path) -> Vec<String> {
        let Ok(all) = std::fs::read_dir(self.folder(home)) else {
            return Vec::new();
        };
        let mut v: Vec<String> = all
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| self.members.iter().all(|m| m.folder != *n))
            .collect();
        v.sort();
        v
    }

    fn save(&self, home: &Path) -> Result<(), String> {
        let f = base(home).join(format!("{}.json", self.name));
        let part = f.with_extension("part");
        let text = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&part, text)
            .and_then(|()| std::fs::rename(&part, &f))
            .map_err(|e| format!("{}: {e}", f.display()))
    }
}

/// The task workspace `name` of `repo` is a part of, if it is.
pub fn find(home: &Path, repo: &Path, name: &str) -> Result<Option<Task>, String> {
    if worktrees::check_name(name).is_err() {
        return Ok(None);
    }
    let f = base(home).join(format!("{name}.json"));
    let text = match std::fs::read(&f) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", f.display())),
    };
    let t: Task = serde_json::from_slice(&text).map_err(|e| format!("{}: {e}", f.display()))?;
    // Used as paths from here on.
    if t.name != name || t.members.iter().any(|m| !is_name(&m.folder)) {
        return Err(format!("{} is not what Octopus wrote", f.display()));
    }
    Ok(t.of(repo).is_some().then_some(t))
}

fn is_name(folder: &str) -> bool {
    !folder.is_empty() && !folder.starts_with('.') && !folder.contains(['/', '\\', ':'])
}

/// Whether a task of that name is there, whatever it is over.
pub fn taken(home: &Path, name: &str) -> bool {
    base(home).join(name).exists() || base(home).join(format!("{name}.json")).exists()
}

/// A folder's name for each, no two the same.
fn members(repos: &[PathBuf]) -> Result<Vec<Member>, String> {
    let mut out: Vec<Member> = Vec::new();
    for r in repos {
        let repo = r
            .canonicalize()
            .map_err(|e| format!("{}: {e}", r.display()))?;
        let repo = crate::home::plain(&repo);
        if out.iter().any(|m| m.repo == repo) {
            return Err(format!("{} is named twice", r.display()));
        }
        let mut like: String = repo
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || "._-".contains(c) {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        like = like.trim_start_matches('.').to_owned();
        if like.is_empty() {
            like = "project".into();
        }
        // Two folders whose names differ in case are one on some disks.
        let used = |n: &str| {
            out.iter()
                .any(|m| m.folder.to_lowercase() == n.to_lowercase())
        };
        let folder = if used(&like) {
            (2..)
                .map(|n| format!("{like}-{n}"))
                .find(|n| !used(n))
                .unwrap_or_default()
        } else {
            like
        };
        out.push(Member { repo, folder });
    }
    if !(2..=MOST).contains(&out.len()) {
        return Err(format!("a task is over 2 to {MOST} repositories"));
    }
    Ok(out)
}

/// A workspace `name` of each of `repos`, in one folder. The first leads.
/// Either all of them are made or none.
pub async fn create(
    home: &Path,
    name: &str,
    repos: &[PathBuf],
) -> Result<(Task, Vec<Created>), String> {
    worktrees::check_name(name)?;
    if taken(home, name) {
        return Err(format!("there is already a workspace called {name}"));
    }
    let task = Task {
        name: name.into(),
        members: members(repos)?,
    };
    // Before anything is made: what is undone below is only what was made.
    for m in &task.members {
        if worktrees::root(home, &m.repo)?.join(name).exists() {
            return Err(format!(
                "there is already a workspace called {name} of {}",
                m.folder
            ));
        }
    }
    std::fs::create_dir_all(task.folder(home)).map_err(|e| e.to_string())?;
    let mut made: Vec<Created> = Vec::new();
    let mut went = task.save(home);
    if went.is_ok() {
        for m in &task.members {
            match worktrees::create_at(
                home,
                &m.repo,
                name,
                worktrees::Begin::New(None),
                &task.path(home, m),
            )
            .await
            {
                Ok(c) => made.push(c),
                Err(e) => {
                    went = Err(format!("{}: {e}", m.folder));
                    break;
                }
            }
        }
    }
    let Err(e) = went else {
        return Ok((task, made));
    };
    // Also the one that failed: it may have come half way.
    for m in task.members.iter().take(made.len() + 1) {
        let _ = worktrees::remove_one(home, &m.repo, name, false, true).await;
    }
    let _ = forget(home, &task);
    Err(e)
}

fn forget(home: &Path, task: &Task) -> Result<(), String> {
    match std::fs::remove_dir(task.folder(home)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("{}: {e}", task.folder(home).display()));
        }
        _ => {}
    }
    std::fs::remove_file(base(home).join(format!("{}.json", task.name))).map_err(|e| e.to_string())
}

/// Removes the workspace of every repository of the task, the leading one
/// last. Without `force` nothing goes while any holds something unsaved.
pub async fn remove(
    home: &Path,
    task: &Task,
    keep_branch: bool,
    force: bool,
) -> Result<Vec<(Member, Removed)>, String> {
    let loose = task.loose(home);
    if !force {
        for m in &task.members {
            if worktrees::unsaved(home, &m.repo, &task.name).await? {
                return Err(format!(
                    "{} in {} holds changes that are not committed",
                    m.folder, task.name
                ));
            }
        }
        if !loose.is_empty() {
            return Err(format!(
                "{} holds files beside its repositories, which no git keeps: {}",
                task.name,
                loose.join(", ")
            ));
        }
    }
    let mut left = task.clone();
    let mut out = Vec::new();
    while let Some(m) = left.members.last().cloned() {
        let r = worktrees::remove_one(home, &m.repo, &task.name, keep_branch, force)
            .await
            .map_err(|e| format!("{}: {e}", m.folder))?;
        left.members.pop();
        // What is left is told right if the next one fails.
        if !left.members.is_empty() {
            left.save(home)?;
        }
        out.push((m, r));
    }
    out.reverse();
    for l in loose {
        let p = task.folder(home).join(l);
        let r = if std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()) {
            std::fs::remove_dir_all(&p)
        } else {
            std::fs::remove_file(&p)
        };
        r.map_err(|e| format!("{}: {e}", p.display()))?;
    }
    forget(home, task)?;
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::worktrees::tests::sh;

    fn repo(at: &Path) -> PathBuf {
        std::fs::create_dir_all(at).unwrap();
        sh(at, &["init", "-q", "-b", "main"]);
        std::fs::write(at.join("a.txt"), "a\n").unwrap();
        sh(at, &["add", "-A"]);
        sh(at, &["commit", "-q", "-m", "one"]);
        at.to_owned()
    }

    #[tokio::test]
    async fn one_task_has_a_workspace_of_each_repository_or_none() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        let (app, api) = (repo(&t.path().join("app")), repo(&t.path().join("api")));
        let twin = repo(&t.path().join("other/api"));
        let all = [app.clone(), api.clone(), twin.clone()];
        let (task, made) = create(&home, "pay-1", &all).await.unwrap();
        let folders: Vec<&str> = task.members.iter().map(|m| m.folder.as_str()).collect();
        assert_eq!(folders, ["app", "api", "api-2"]);
        assert!(made.iter().all(|c| c.workspace.name == "pay-1"));
        for r in &all {
            let w = worktrees::list(&home, r).await.unwrap();
            assert_eq!(w.len(), 1, "{w:?}");
            assert_eq!(find(&home, r, "pay-1").unwrap(), Some(task.clone()));
        }
        assert!(task.leads(&app) && !task.leads(&api));
        assert!(worktrees::create(&home, &api, "pay-1", None).await.is_err());

        // One that cannot be made takes the others with it.
        sh(&api, &["branch", "octopus/pay-2"]);
        assert!(create(&home, "pay-2", &all).await.is_err());
        assert!(!taken(&home, "pay-2"));
        sh(&api, &["rev-parse", "--verify", "-q", "octopus/pay-2"]);
        // Nor does it touch one that was there before.
        worktrees::create(&home, &api, "old", None).await.unwrap();
        assert!(create(&home, "old", &all).await.is_err());
        assert_eq!(worktrees::list(&home, &api).await.unwrap().len(), 2);
        worktrees::remove(&home, &api, "old", false, false)
            .await
            .unwrap();
        assert_eq!(worktrees::list(&home, &app).await.unwrap().len(), 1);
        assert!(
            create(&home, "pay-3", &[app.clone(), app.clone()])
                .await
                .is_err()
        );

        // Work in any of them keeps all of them.
        let new = task.path(&home, &task.members[1]).join("new.txt");
        std::fs::write(&new, "x").unwrap();
        let from_another = worktrees::remove(&home, &twin, "pay-1", false, false).await;
        assert!(from_another.unwrap_err().contains("api"));
        assert_eq!(worktrees::list(&home, &twin).await.unwrap().len(), 1);
        std::fs::remove_file(&new).unwrap();
        std::fs::write(task.folder(&home).join("plan.md"), "x").unwrap();
        let e = worktrees::remove(&home, &app, "pay-1", false, false).await;
        assert!(e.unwrap_err().contains("plan.md"));
        worktrees::remove(&home, &app, "pay-1", false, true)
            .await
            .unwrap();
        for r in &all {
            assert!(worktrees::list(&home, r).await.unwrap().is_empty());
        }
        assert!(!taken(&home, "pay-1"));
    }
}
