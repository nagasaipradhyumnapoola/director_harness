//! The run's changes as a unified diff, for review.
//!
//! Uses a throwaway git index so new files are included without touching the
//! user's real index or working tree. Respects `.gitignore` and
//! `.git/info/exclude`.
//!
//! The agent controls the working tree, `.git/config` included, and git can
//! run commands named there. So git runs here with the same scrubbed
//! environment as the agent's own shell, a time limit, fsmonitor and textconv
//! off, and Octopus refuses to diff a repository whose own config defines
//! filter drivers (a sandboxed agent could otherwise get a command run
//! outside its sandbox).
//!
//! The diff leaves out Octopus's state and secret-looking files, because it
//! is sent to a model; their names are reported in `hidden`.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use tokio::process::Command;

use crate::shell::env_passes;

const GIT_TIMEOUT: Duration = Duration::from_secs(120);

/// A file-name rule for secret-looking files, matched case-insensitively.
#[derive(Clone, Copy)]
enum Name {
    Is(&'static str),
    StartsWith(&'static str),
    EndsWith(&'static str),
}

/// Files whose content is never sent to the reviewer. One list feeds both
/// the git pathspecs and [`is_secret_path`], so the two cannot drift apart.
const SECRET_NAMES: &[Name] = &[
    Name::Is(".env"),
    Name::StartsWith(".env."),
    Name::EndsWith(".pem"),
    Name::EndsWith(".key"),
    Name::StartsWith("id_rsa"),
    Name::StartsWith("id_ed25519"),
    Name::Is(".npmrc"),
    Name::Is(".pypirc"),
    Name::Is(".netrc"),
];

fn glob(n: Name) -> String {
    match n {
        Name::Is(s) => format!("**/{s}"),
        Name::StartsWith(s) => format!("**/{s}*"),
        Name::EndsWith(s) => format!("**/*{s}"),
    }
}

/// Whether a path names a secret-looking file. Windows aliases are folded
/// first: case, trailing dots and spaces, and `:stream` suffixes.
pub fn is_secret_path(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let name = name.split(':').next().unwrap_or(name);
    let name = name.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    SECRET_NAMES.iter().any(|n| match *n {
        Name::Is(s) => name == s,
        Name::StartsWith(s) => name.starts_with(s),
        Name::EndsWith(s) => name.ends_with(s),
    })
}

/// Everything except Octopus's state and secret-looking files.
fn shown_paths() -> Vec<String> {
    let own = octopus_contracts::before::OWN_FOLDERS;
    std::iter::once(".".to_owned())
        .chain(own.iter().map(|o| format!(":(exclude){o}")))
        .chain(
            SECRET_NAMES
                .iter()
                .map(|n| format!(":(exclude,glob,icase){}", glob(*n))),
        )
        .collect()
}

fn secret_paths() -> Vec<String> {
    SECRET_NAMES
        .iter()
        .map(|n| format!(":(glob,icase){}", glob(*n)))
        .collect()
}

fn with<'a>(args: &[&'a str], paths: &'a [String]) -> Vec<&'a str> {
    args.iter()
        .copied()
        .chain(std::iter::once("--"))
        .chain(paths.iter().map(String::as_str))
        .collect()
}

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
    /// Changed secret-looking files, named but not shown.
    pub hidden: Vec<String>,
}

async fn git(root: &Path, index: Option<&Path>, args: &[&str]) -> Result<String, String> {
    let out = git_output(root, index, args, GIT_TIMEOUT).await?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// How often git is asked again after it met another git, and how long
/// after each time.
pub const GIT_AGAIN: [Duration; 3] = [
    Duration::from_millis(60),
    Duration::from_millis(250),
    Duration::from_millis(900),
];

/// Whether git gave up because another git was writing the same object. On
/// Windows the file cannot be replaced while the other one has it open.
/// Git writes objects before it moves anything to them, so nothing was
/// changed yet, and asked again it finds the object there.
pub fn git_met_another(stderr: &str) -> bool {
    stderr.contains("unable to write")
        && stderr.contains("objects/")
        && stderr.contains("Permission denied")
}

/// Runs git in `root` with the same safe environment as the agent's
/// shell: no fsmonitor, no prompts, no optional locks, a time limit.
pub async fn git_output(
    root: &Path,
    index: Option<&Path>,
    args: &[&str],
    limit: Duration,
) -> Result<std::process::Output, String> {
    for wait in GIT_AGAIN {
        let out = git_once(root, index, args, limit).await?;
        if out.status.success() || !git_met_another(&String::from_utf8_lossy(&out.stderr)) {
            return Ok(out);
        }
        tokio::time::sleep(wait).await;
    }
    git_once(root, index, args, limit).await
}

/// Git in `root` with an environment that names it no programs.
fn plain_git(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(root)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
        ])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    cmd.env_clear();
    for (name, value) in std::env::vars_os() {
        if env_passes(&name.to_string_lossy(), &value) {
            cmd.env(name, value);
        }
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    cmd
}

/// How git changes the ends of lines where only the system says so, as Git
/// for Windows does. The rest of that configuration stays out, since it
/// names programs; without this, files that the user's own git wrote would
/// look changed from the first line to the last.
async fn line_ends(root: &Path, limit: Duration) -> Option<String> {
    static SYSTEM: tokio::sync::OnceCell<Option<String>> = tokio::sync::OnceCell::const_new();
    static OWN: Mutex<Option<HashMap<PathBuf, (Instant, bool)>>> = Mutex::new(None);
    const KEPT: Duration = Duration::from_secs(60);
    let ask = async |mut cmd: Command| {
        cmd.args(["core.autocrlf"]);
        let out = tokio::time::timeout(limit, cmd.output()).await.ok()?.ok()?;
        let how = String::from_utf8_lossy(&out.stdout).trim().to_lowercase();
        ["true", "input", "false"]
            .contains(&how.as_str())
            .then_some(how)
    };
    let system = SYSTEM
        .get_or_init(|| {
            let mut cmd = plain_git(Path::new("."));
            cmd.args(["config", "--system", "--get"]);
            ask(cmd)
        })
        .await
        .clone()?;
    // What the user or the repository says comes before the system.
    let known = {
        let own = OWN.lock().unwrap_or_else(PoisonError::into_inner);
        own.as_ref()
            .and_then(|m| m.get(root))
            .filter(|(at, _)| at.elapsed() < KEPT)
            .map(|(_, own)| *own)
    };
    let own = match known {
        Some(own) => own,
        None => {
            let mut cmd = plain_git(root);
            cmd.env("GIT_CONFIG_NOSYSTEM", "1")
                .args(["config", "--get"]);
            let own = ask(cmd).await.is_some();
            let mut all = OWN.lock().unwrap_or_else(PoisonError::into_inner);
            let all = all.get_or_insert_default();
            all.retain(|_, (at, _)| at.elapsed() < KEPT);
            all.insert(root.to_owned(), (Instant::now(), own));
            own
        }
    };
    (!own).then_some(system)
}

async fn git_once(
    root: &Path,
    index: Option<&Path>,
    args: &[&str],
    limit: Duration,
) -> Result<std::process::Output, String> {
    let ends = line_ends(root, limit).await;
    let mut cmd = plain_git(root);
    if let Some(how) = ends {
        cmd.arg("-c").arg(format!("core.autocrlf={how}"));
    }
    if let Some(i) = index {
        cmd.env("GIT_INDEX_FILE", i);
    }
    cmd.args(args).env("GIT_CONFIG_NOSYSTEM", "1");
    tokio::time::timeout(limit, cmd.output())
        .await
        .map_err(|_| format!("git {} timed out", args.first().unwrap_or(&"")))?
        .map_err(|e| format!("git not available: {e}"))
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

/// Filter drivers defined by the repository itself (not the user's global
/// config). Their commands would run on `git add`.
pub async fn repo_filter_drivers(root: &Path) -> Result<Vec<String>, String> {
    repo_settings(root, r"^filter\.").await
}

/// The same for merge drivers, whose commands run on every merge, one that
/// touches no file included.
pub async fn repo_merge_drivers(root: &Path) -> Result<Vec<String>, String> {
    repo_settings(root, r"^merge\..*\.driver$").await
}

/// Settings of the repository itself whose name matches `pattern`.
async fn repo_settings(root: &Path, pattern: &str) -> Result<Vec<String>, String> {
    let out = git_output(
        root,
        None,
        &[
            "config",
            "--show-scope",
            "--name-only",
            "--get-regexp",
            pattern,
        ],
        GIT_TIMEOUT,
    )
    .await?;
    // Fail closed: only "exit 1, nothing printed" means no filters.
    match out.status.code() {
        Some(0) => {}
        Some(1) if out.stdout.is_empty() => return Ok(Vec::new()),
        _ => {
            return Err(format!(
                "could not read the repository's git config: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (scope, name) = l.split_once('\t')?;
            matches!(scope, "local" | "worktree").then(|| name.to_owned())
        })
        .collect())
}

/// Everything that differs from `base`, new files included.
pub async fn workspace_diff(
    root: &Path,
    base: &str,
    max_bytes: usize,
) -> Result<WorkspaceDiff, String> {
    let filters = repo_filter_drivers(root).await?;
    if !filters.is_empty() {
        return Err(format!(
            "the repository's own git config defines filter drivers ({}); \
             Octopus does not run them",
            filters.join(", ")
        ));
    }
    let shown = shown_paths();
    let secret = secret_paths();
    let tmp = tempfile::Builder::new()
        .prefix("octopus-review-index-")
        .tempfile()
        .map_err(|e| e.to_string())?;
    let index = tmp.path().to_path_buf();
    // An empty file is not a valid index; let `read-tree` create it.
    drop(tmp);
    let result = async {
        git(root, Some(&index), &["read-tree", base]).await?;
        git(root, Some(&index), &with(&["add", "-A"], &shown)).await?;
        let names = git(
            root,
            Some(&index),
            &with(&["diff", "--cached", "--name-only", base], &shown),
        )
        .await?;
        let text = git(
            root,
            Some(&index),
            &with(
                &[
                    "diff",
                    "--cached",
                    "--no-color",
                    "--no-ext-diff",
                    "--no-textconv",
                    base,
                ],
                &shown,
            ),
        )
        .await?;
        Ok::<_, String>((names, text))
    }
    .await;
    let _ = std::fs::remove_file(&index);
    let (names, text) = result?;

    // Names only, from the real index (read, never written): changed tracked
    // files, then new untracked ones.
    let changed = git(
        root,
        None,
        &with(&["diff", "--name-only", "--no-ext-diff", base], &secret),
    )
    .await?;
    let added = git(
        root,
        None,
        &with(&["ls-files", "--others", "--exclude-standard"], &secret),
    )
    .await?;
    let mut hidden: Vec<String> = changed
        .lines()
        .chain(added.lines())
        .map(str::to_owned)
        .collect();
    hidden.sort();
    hidden.dedup();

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
        hidden,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_met_object_is_worth_asking_git_again() {
        assert!(super::git_met_another(
            "error: unable to write file app/.git/objects/7d/f01a: Permission denied"
        ));
        for other in [
            "error: Permission denied",
            "error: unable to write file src/a.rs: Permission denied",
            "error: unable to write file app/.git/objects/7d/f01a: No space left on device",
        ] {
            assert!(!super::git_met_another(other), "{other}");
        }
    }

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
    async fn secrets_and_octopus_state_never_reach_the_reviewer() {
        let dir = tempfile::tempdir().expect("tmp");
        let d = dir.path();
        sh(d, &["init", "-q"]);
        std::fs::create_dir_all(d.join(".octopus")).expect("mkdir");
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
                "CERT.PEM",
                "-----BEGIN-----
",
            ),
            (
                ".octopus/octopus.db",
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
        assert_eq!(
            diff.hidden,
            [".env", "CERT.PEM", "conf/.env.local", "server.pem"]
        );
    }

    #[test]
    fn secret_names_fold_case_and_windows_aliases() {
        for p in [
            ".ENV",
            "a/.env.local",
            "certs\\Server.PEM",
            "id_rsa.pub",
            ".env. ",
            ".env::$DATA",
        ] {
            assert!(is_secret_path(p), "{p}");
        }
        for p in ["src/env.rs", "README.md", "keys.py", ".envrc"] {
            assert!(!is_secret_path(p), "{p}");
        }
    }

    #[tokio::test]
    async fn repository_filter_drivers_are_refused() {
        let dir = tempfile::tempdir().expect("tmp");
        let d = dir.path();
        sh(d, &["init", "-q"]);
        sh(d, &["config", "filter.evil.clean", "touch pwned"]);
        std::fs::write(d.join(".gitattributes"), "* filter=evil\n").expect("write");
        std::fs::write(d.join("a.txt"), "x\n").expect("write");
        let err = workspace_diff(d, EMPTY_TREE, 10_000)
            .await
            .expect_err("refused");
        assert!(err.contains("filter.evil.clean"), "{err}");
        assert!(!d.join("pwned").exists());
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

    /// Git for Windows says in the system's configuration that lines end in
    /// another way in the folder than in the repository.
    #[cfg(windows)]
    #[tokio::test]
    async fn lines_end_as_the_users_own_git_has_them() {
        let dir = tempfile::tempdir().expect("tmp");
        let d = dir.path();
        let own = |args: &[&str]| {
            let o = std::process::Command::new("git")
                .arg("-C")
                .arg(d)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .output()
                .expect("git");
            String::from_utf8_lossy(&o.stdout).trim().to_owned()
        };
        own(&["init", "-q"]);
        std::fs::write(d.join("a.txt"), "one\r\ntwo\r\n").expect("write");
        own(&["add", "-A"]);
        own(&["commit", "-qm", "first"]);
        // Written again, so that git reads it instead of trusting its time.
        std::fs::write(d.join("a.txt"), "one\r\ntwo\r\n").expect("write");
        let ours = async || {
            let args = ["status", "--porcelain"];
            let o = git_output(d, None, &args, GIT_TIMEOUT).await.expect("git");
            String::from_utf8_lossy(&o.stdout).trim().to_owned()
        };
        assert_eq!(ours().await, own(&["status", "--porcelain"]));
        assert_eq!(ours().await, "");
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
