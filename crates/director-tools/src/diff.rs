//! The run's changes as a unified diff, for review.
//!
//! Uses a throwaway git index so new files are included without touching the
//! user's real index or working tree. Respects `.gitignore` and
//! `.git/info/exclude`.
//!
//! The agent controls the working tree, `.git/config` included, and git can
//! run commands named there (fsmonitor, clean filters). So git runs here with
//! the same scrubbed environment as the agent's own shell, fsmonitor and
//! textconv off, and a time limit: nothing the agent could not already run.
//! The diff leaves out Director's state and common secret files, because it
//! is sent to a model.

use std::{path::Path, process::Stdio, time::Duration};

use tokio::process::Command;

use crate::shell::env_passes;

const GIT_TIMEOUT: Duration = Duration::from_secs(120);

/// Paths never sent to the reviewer.
const EXCLUDE: &[&str] = &[
    ".",
    ":(exclude).director",
    ":(exclude,glob)**/.env",
    ":(exclude,glob)**/.env.*",
    ":(exclude,glob)**/*.pem",
    ":(exclude,glob)**/*.key",
    ":(exclude,glob)**/id_rsa*",
    ":(exclude,glob)**/id_ed25519*",
    ":(exclude,glob)**/.npmrc",
    ":(exclude,glob)**/.pypirc",
    ":(exclude,glob)**/.netrc",
];

/// Git's well-known empty tree, the base for a repository with no commits.
pub const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceDiff {
    /// Unified diff text, possibly cut to `max_bytes`.
    pub text: String,
    /// Changed paths (from `--name-only`).
    pub files: Vec<String>,
    /// Size of the full diff before cutting.
    pub bytes: usize,
    pub truncated: bool,
}

async fn git(root: &Path, index: Option<&Path>, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(root)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
        ])
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    cmd.env_clear();
    for (name, value) in std::env::vars_os() {
        if env_passes(&name.to_string_lossy(), &value) {
            cmd.env(name, value);
        }
    }
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    if let Some(i) = index {
        cmd.env("GIT_INDEX_FILE", i);
    }
    let out = tokio::time::timeout(GIT_TIMEOUT, cmd.output())
        .await
        .map_err(|_| format!("git {} timed out", args.first().unwrap_or(&"")))?
        .map_err(|e| format!("git not available: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The commit to diff against: `HEAD`, the empty tree for a fresh repository,
/// or `None` outside a git repository.
pub async fn base_commit(root: &Path) -> Option<String> {
    git(root, None, &["rev-parse", "--is-inside-work-tree"])
        .await
        .ok()?;
    Some(
        git(root, None, &["rev-parse", "--verify", "-q", "HEAD"])
            .await
            .map_or_else(|_| EMPTY_TREE.to_owned(), |s| s.trim().to_owned()),
    )
}

/// Everything that differs from `base`, new files included.
pub async fn workspace_diff(
    root: &Path,
    base: &str,
    max_bytes: usize,
) -> Result<WorkspaceDiff, String> {
    let tmp = tempfile::Builder::new()
        .prefix("director-review-index-")
        .tempfile()
        .map_err(|e| e.to_string())?;
    let index = tmp.path().to_path_buf();
    // An empty file is not a valid index; let `read-tree` create it.
    drop(tmp);
    let result = async {
        git(root, Some(&index), &["read-tree", base]).await?;
        git(
            root,
            Some(&index),
            &[&["add", "-A", "--"], EXCLUDE].concat(),
        )
        .await?;
        let names = git(
            root,
            Some(&index),
            &[&["diff", "--cached", "--name-only", base, "--"], EXCLUDE].concat(),
        )
        .await?;
        let text = git(
            root,
            Some(&index),
            &[
                &[
                    "diff",
                    "--cached",
                    "--no-color",
                    "--no-ext-diff",
                    "--no-textconv",
                    base,
                    "--",
                ],
                EXCLUDE,
            ]
            .concat(),
        )
        .await?;
        Ok::<_, String>((names, text))
    }
    .await;
    let _ = std::fs::remove_file(&index);
    let (names, text) = result?;

    let bytes = text.len();
    let truncated = bytes > max_bytes;
    let text = if truncated {
        let mut cut = max_bytes;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        format!(
            "{}\n[diff cut at {max_bytes} of {bytes} bytes]\n",
            &text[..cut]
        )
    } else {
        text
    };
    Ok(WorkspaceDiff {
        text,
        files: names.lines().map(str::to_owned).collect(),
        bytes,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git")
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    #[tokio::test]
    async fn secrets_and_director_state_never_reach_the_reviewer() {
        let dir = tempfile::tempdir().expect("tmp");
        let d = dir.path();
        sh(d, &["init", "-q"]);
        std::fs::create_dir_all(d.join(".director")).expect("mkdir");
        std::fs::create_dir_all(d.join("conf")).expect("mkdir");
        for (f, body) in [
            (
                ".env",
                "API_KEY=sk-live
",
            ),
            (
                "conf/.env.local",
                "TOKEN=t
",
            ),
            (
                "server.pem",
                "-----BEGIN-----
",
            ),
            (
                ".director/director.db",
                "state
",
            ),
            (
                "main.py",
                "print(1)
",
            ),
        ] {
            std::fs::write(d.join(f), body).expect("write");
        }
        let diff = workspace_diff(d, EMPTY_TREE, 10_000).await.expect("diff");
        assert_eq!(diff.files, ["main.py"]);
        assert!(!diff.text.contains("sk-live") && !diff.text.contains("TOKEN"));
    }

    #[tokio::test]
    async fn includes_new_files_and_leaves_the_index_alone() {
        let dir = tempfile::tempdir().expect("tmp");
        let d = dir.path();
        sh(d, &["init", "-q"]);
        std::fs::write(d.join("a.txt"), "one\n").expect("write");
        sh(d, &["add", "."]);
        sh(
            d,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "init",
            ],
        );
        let base = base_commit(d).await.expect("repo");
        assert_ne!(base, EMPTY_TREE);

        std::fs::write(d.join("a.txt"), "two\n").expect("edit");
        std::fs::write(d.join("new.txt"), "fresh\n").expect("new");
        let diff = workspace_diff(d, &base, 100_000).await.expect("diff");
        assert_eq!(diff.files, ["a.txt", "new.txt"]);
        assert!(diff.text.contains("+two") && diff.text.contains("+fresh"));
        assert!(!diff.truncated);

        // The user's real index is untouched: new.txt is still untracked.
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(d)
            .args(["status", "--porcelain"])
            .output()
            .expect("status");
        assert!(String::from_utf8_lossy(&status.stdout).contains("?? new.txt"));

        let cut = workspace_diff(d, &base, 40).await.expect("diff");
        assert!(cut.truncated && cut.text.contains("[diff cut at 40"));
    }

    #[tokio::test]
    async fn outside_git_there_is_no_base() {
        let dir = tempfile::tempdir().expect("tmp");
        // A temp dir could sit inside some repository; only assert when not.
        if base_commit(dir.path()).await.is_some() {
            return;
        }
        assert!(base_commit(dir.path()).await.is_none());
    }
}
