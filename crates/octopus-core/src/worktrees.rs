//! Workspaces as git worktrees (parity rows O-B01 to O-B03, ADR-043).
//!
//! A workspace is a git worktree of the project on its own branch, kept in
//! Octopus's home. `.octopus/workspace.toml` says what a new one gets:
//! files that git ignores copied over (`.env`), folders shared with the
//! main checkout (`node_modules`), and commands run in it on creation and
//! before removal. Those commands are the project's code: they run only
//! once the user has trusted that exact file, and again only after it
//! changes and is trusted again.

use std::path::{Path, PathBuf};
use std::time::Duration;

use octopus_tools::{CommandOutput, Workspace, diff::git_output, run_script, sha256_hex};
use serde::{Deserialize, Serialize};

pub const FILE: &str = ".octopus/workspace.toml";
/// Orca's and others' list of ignored files to copy: a path a line, or a
/// pattern as `.gitignore` has them.
pub const INCLUDE: &str = ".worktreeinclude";
/// More than this is no list that somebody wrote.
const INCLUDE_BYTES: u64 = 256 * 1024;
const MOST_PATHS: usize = 1000;
const MOST_MATCHES: usize = 10_000;
const GIT: Duration = Duration::from_secs(120);
const SCRIPT: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Default, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Run in a new workspace, in order; the first that fails stops them.
    #[serde(default)]
    pub setup: Vec<String>,
    /// Run in a workspace before it is removed.
    #[serde(default)]
    pub archive: Vec<String>,
    /// Files or folders git ignores, copied from the main checkout.
    #[serde(default)]
    pub copy: Vec<String>,
    /// Patterns of [`INCLUDE`], for ignored files anywhere in the project.
    #[serde(skip)]
    pub patterns: Vec<String>,
    /// Folders linked to the main checkout's, not copied.
    #[serde(default)]
    pub share: Vec<String>,
    /// Run in a workspace before its work lands in the project: each must
    /// pass on the merged result.
    #[serde(default)]
    pub checks: Vec<String>,
    /// Opened in each new workspace, beside its agent.
    #[serde(default)]
    pub terminals: Vec<Tab>,
    /// Machines a workspace can get for itself, made by these commands.
    #[serde(default)]
    pub machines: Vec<crate::workspace_machines::Recipe>,
    /// Said to an agent that starts on an issue, before the issue itself.
    /// `{{url}}` and `{{key}}` are the issue's.
    #[serde(default)]
    pub issue_task: Option<String>,
    /// Put before the workspace's name to make its branch.
    #[serde(default)]
    pub branch_prefix: Option<String>,
}

/// A terminal of a workspace: a shell in it that runs one command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tab {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub command: String,
}

/// Each is a tile next to the agents.
const MOST_TABS: usize = 6;
const MOST_MACHINES: usize = 16;

impl Config {
    /// Whether it says anything that waits for the user's trust.
    pub fn acts(&self) -> bool {
        !(self.setup.is_empty()
            && self.archive.is_empty()
            && self.checks.is_empty()
            && self.terminals.is_empty()
            && self.machines.is_empty()
            && self.issue_task.is_none())
    }

    fn check(&self) -> Result<(), String> {
        if self.terminals.len() > MOST_TABS {
            return Err(format!("{FILE}: at most {MOST_TABS} terminals"));
        }
        for t in &self.terminals {
            let title = t.title.as_deref().unwrap_or("x");
            let odd = |s: &str| s.trim().is_empty() || s.chars().any(char::is_control);
            if odd(&t.command) || odd(title) || title.chars().count() > 60 {
                return Err(format!(
                    "{FILE}: a terminal has a command of one line, and a title of at most 60 characters"
                ));
            }
        }
        if self.machines.len() > MOST_MACHINES {
            return Err(format!("{FILE}: at most {MOST_MACHINES} machines"));
        }
        for (n, m) in self.machines.iter().enumerate() {
            m.check()?;
            if self.machines[..n].iter().any(|o| o.name == m.name) {
                return Err(format!("{FILE}: two machines are called {}", m.name));
            }
        }
        // The title of an issue is anybody's, so it is not put among what
        // the project itself says.
        let said = self.issue_task.as_deref().unwrap_or_default();
        if said
            .replace("{{url}}", "")
            .replace("{{key}}", "")
            .contains("{{")
        {
            return Err(format!(
                "{FILE}: issue_task knows {{{{url}}}} and {{{{key}}}} only"
            ));
        }
        Ok(())
    }

    fn prefix(&self) -> &str {
        self.branch_prefix.as_deref().unwrap_or("octopus/")
    }
}

/// The project's workspace file, and its text (empty when there is none).
pub fn load(repo: &Path) -> Result<(Config, String), String> {
    let file = repo.join(octopus_contracts::before::in_project(
        repo,
        "workspace.toml",
    ));
    let (mut c, text) = match std::fs::read_to_string(file) {
        Ok(t) => {
            let c: Config = toml::from_str(&t).map_err(|e| format!("{FILE}: {e}"))?;
            (c, t)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => others(repo)?.unwrap_or_default(),
        Err(e) => return Err(format!("reading {FILE}: {e}")),
    };
    include(repo, &mut c)?;
    if c.prefix()
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control() || "~^:?*[\\".contains(ch))
    {
        return Err(format!("{FILE}: branch_prefix is not a branch name"));
    }
    c.check()?;
    Ok((c, text))
}

/// Adds what [`INCLUDE`] lists.
fn include(repo: &Path, c: &mut Config) -> Result<(), String> {
    let at = repo.join(INCLUDE);
    let Ok(m) = std::fs::symlink_metadata(&at) else {
        return Ok(());
    };
    if !m.is_file() || m.len() > INCLUDE_BYTES {
        return Err(format!(
            "{INCLUDE} has to be a file of at most {} KB",
            INCLUDE_BYTES / 1024
        ));
    }
    let Ok(text) = std::fs::read_to_string(&at) else {
        return Ok(());
    };
    let lines = text.lines().map(str::trim);
    let lines = lines.filter(|l| !l.is_empty() && !l.starts_with('#'));
    for l in lines.take(MOST_PATHS) {
        if l.starts_with('!') || l.contains(['*', '?', '[']) {
            c.patterns.push(l.to_owned());
        } else {
            c.copy.push(l.to_owned());
        }
    }
    Ok(())
}

/// The setup of a project that was made for another program: Conductor's
/// `conductor.json` or Superset's `.superset/config.json`. Its commands wait
/// for the user's trust like Octopus's own.
fn others(repo: &Path) -> Result<Option<(Config, String)>, String> {
    #[derive(Default, Deserialize)]
    #[serde(untagged)]
    enum Said {
        #[default]
        Nothing,
        One(String),
        Many(Vec<String>),
    }
    impl Said {
        fn commands(self) -> Vec<String> {
            let all = match self {
                Self::Nothing => Vec::new(),
                Self::One(c) => vec![c],
                Self::Many(c) => c,
            };
            all.into_iter().filter(|c| !c.trim().is_empty()).collect()
        }
    }
    #[derive(Default, Deserialize)]
    struct Scripts {
        #[serde(default)]
        setup: Said,
        #[serde(default, alias = "teardown")]
        archive: Said,
    }
    #[derive(Deserialize)]
    struct Conductor {
        #[serde(default)]
        scripts: Scripts,
    }
    for name in ["conductor.json", ".superset/config.json"] {
        let Ok(text) = std::fs::read_to_string(repo.join(name)) else {
            continue;
        };
        let bad = |e: serde_json::Error| format!("{name}: {e}");
        let s = if name == "conductor.json" {
            let c: Conductor = serde_json::from_str(&text).map_err(bad)?;
            c.scripts
        } else {
            serde_json::from_str(&text).map_err(bad)?
        };
        let c = Config {
            setup: s.setup.commands(),
            archive: s.archive.commands(),
            ..Config::default()
        };
        return Ok(Some((c, text)));
    }
    Ok(None)
}

/// Where a workspace is, for its setup and archive commands. The other
/// names are those that scripts written for other programs go by.
fn told(repo: &Path, path: &Path, name: &str) -> Vec<(String, String)> {
    let (root, at) = (repo.to_string_lossy(), path.to_string_lossy());
    let mut out = Vec::new();
    for (who, place) in [
        ("OCTOPUS", "WORKSPACE_PATH"),
        ("CONDUCTOR", "WORKSPACE_PATH"),
        ("SUPERSET", "WORKSPACE_PATH"),
        ("ORCA", "WORKTREE_PATH"),
    ] {
        out.push((format!("{who}_ROOT_PATH"), root.clone().into_owned()));
        out.push((format!("{who}_{place}"), at.clone().into_owned()));
        out.push((format!("{who}_WORKSPACE_NAME"), name.to_owned()));
    }
    out
}

/// The files of the project that git ignores and that match a pattern of
/// [`INCLUDE`].
async fn matching(repo: &Path, patterns: &[String]) -> Result<Vec<String>, String> {
    if patterns.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec!["ls-files", "-z", "--others", "--ignored"];
    for p in patterns {
        args.extend(["-x", p]);
    }
    let found = git(repo, &args).await?;
    let new = git(repo, &["ls-files", "-z", "--others", "--exclude-standard"]).await?;
    let new: std::collections::HashSet<&str> = new.split('\0').collect();
    let files = found.split('\0').filter(|f| !f.is_empty());
    let files = files.filter(|f| !new.contains(f)).map(str::to_owned);
    Ok(files.take(MOST_MATCHES).collect())
}

/// What the project says to an agent that starts on an issue, once the user
/// trusts its workspace file.
pub fn issue_task(home: &Path, repo: &Path, key: &str, url: &str) -> Result<String, String> {
    let (c, text) = load(repo)?;
    Ok(match c.issue_task {
        Some(t) if trusted(home, repo, &text) => {
            format!(
                "{}\n\n",
                t.replace("{{url}}", url).replace("{{key}}", key).trim()
            )
        }
        _ => String::new(),
    })
}

fn project_key(repo: &Path) -> Result<String, String> {
    let canon = repo
        .canonicalize()
        .map_err(|e| format!("{}: {e}", repo.display()))?;
    Ok(sha256_hex(&canon.to_string_lossy())[..16].to_owned())
}

fn trust_file(home: &Path, repo: &Path) -> Result<PathBuf, String> {
    Ok(home
        .join("trust")
        .join("workspace")
        .join(project_key(repo)?))
}

/// Whether the user trusted this exact workspace file for this project.
pub fn trusted(home: &Path, repo: &Path, text: &str) -> bool {
    trust_file(home, repo)
        .ok()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .is_some_and(|d| d.trim() == sha256_hex(text))
}

/// Records that the user read `text` and lets its commands run.
pub fn trust(home: &Path, repo: &Path, text: &str) -> Result<(), String> {
    let f = trust_file(home, repo)?;
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(&f, sha256_hex(text)).map_err(|e| e.to_string())
}

/// Where this project's workspaces are.
pub fn root(home: &Path, repo: &Path) -> Result<PathBuf, String> {
    Ok(home.join("worktrees").join(project_key(repo)?))
}

/// The project a workspace is of, and the workspace's name.
pub fn owner(home: &Path, repo: &Path) -> Option<(crate::home::Project, String)> {
    let base = home.join("worktrees").canonicalize().ok()?;
    let repo = repo.canonicalize().ok()?;
    let mut parts = repo.strip_prefix(&base).ok()?.components();
    let key = parts.next()?.as_os_str().to_owned();
    let name = parts.next()?.as_os_str().to_string_lossy().into_owned();
    let of = crate::home::projects(home)
        .into_iter()
        .find(|p| root(home, &p.repo).is_ok_and(|r| r.file_name() == Some(key.as_os_str())))?;
    Some((of, name))
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Info {
    pub name: String,
    pub path: PathBuf,
    pub branch: Option<String>,
    pub head: String,
}

#[derive(Debug, Serialize)]
pub struct Created {
    pub workspace: Info,
    pub copied: Vec<String>,
    pub shared: Vec<String>,
    /// What each setup command printed, in order.
    pub setup: Vec<Ran>,
    /// There were setup commands, and the file was not trusted.
    pub setup_skipped: bool,
    /// To be opened in it; none while the file is not trusted.
    pub terminals: Vec<Tab>,
}

#[derive(Debug, Serialize)]
pub struct Ran {
    pub command: String,
    pub ok: bool,
    pub output: String,
}

pub fn check_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && !name.starts_with(['-', '.'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{name:?}: a workspace name is letters, digits, . _ and -"
        ))
    }
}

async fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = git_output(dir, None, args, GIT).await?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The right to add or remove a worktree of `repo`, one at a time whoever
/// asks: git reads what it notes about the others, and fails on a note that
/// is half written. Held until it is dropped.
pub async fn turn(home: &Path, repo: &Path) -> Result<std::fs::File, String> {
    let root = root(home, repo)?;
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.with_extension("worktrees"))
        .map_err(|e| e.to_string())?;
    let until = tokio::time::Instant::now() + GIT * 2;
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(f),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.to_string()),
            Err(std::fs::TryLockError::WouldBlock) if tokio::time::Instant::now() > until => {
                return Err("another workspace is still being made".into());
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        }
    }
}

/// What git says of all worktrees. One that is being made at this moment
/// can make it fail; then it is asked again.
async fn listed(repo: &Path) -> Result<String, String> {
    let args = ["worktree", "list", "--porcelain"];
    for _ in 0..20 {
        match git(repo, &args).await {
            Err(e) if e.contains("commondir") => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            done => return done,
        }
    }
    git(repo, &args).await
}

/// A path the workspace file names, inside the main checkout.
fn inside(repo: &Path, path: &str) -> Result<(PathBuf, String), String> {
    let rel = path.trim_matches('/').to_owned();
    if rel.is_empty() || rel.split('/').any(|p| p == ".." || p == ".") || rel.starts_with(".git") {
        return Err(format!("{FILE}: {path:?} is not a path in the project"));
    }
    let full = Workspace::new(repo)
        .and_then(|w| w.resolve(&rel))
        .map_err(|e| format!("{FILE}: {path:?}: {e}"))?;
    Ok((full, rel))
}

fn copy_all(from: &Path, to: &Path) -> std::io::Result<()> {
    let m = std::fs::symlink_metadata(from)?;
    if m.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_all(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else if m.file_type().is_symlink() {
        // Links are not followed: they could lead anywhere.
        Ok(())
    } else {
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::copy(from, to).map(|_| ())
    }
}

/// A folder in the workspace that is the main checkout's own.
fn link_dir(target: &Path, link: &Path) -> Result<(), String> {
    if let Some(d) = link.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).map_err(|e| e.to_string())
    }
    #[cfg(windows)]
    {
        // A junction needs no special right, unlike a symbolic link.
        // `mklink` takes no forward slashes, which a home set with them has.
        let win = |p: &Path| p.to_string_lossy().replace('/', "\\");
        let ok = std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(win(link))
            .arg(win(target))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|e| e.to_string())?
            .success();
        if !ok {
            return Err(format!("could not link {}", link.display()));
        }
        // Some programs, sandboxes among them, may not follow links that a
        // user made, nor may what they start (Redirection Guard).
        const UNTRUSTED: i32 = 448;
        match std::fs::read_dir(link) {
            Err(e) if e.raw_os_error() == Some(UNTRUSTED) => {
                let _ = unlink(link);
                Err(
                    "the program that started Octopus does not let it follow links between \
                     folders. Start Octopus by itself"
                        .into(),
                )
            }
            _ => Ok(()),
        }
    }
}

/// Removes a link the workspace was given, never what it leads to.
fn unlink(link: &Path) -> std::io::Result<()> {
    let m = match std::fs::symlink_metadata(link) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if is_link(&m) {
        // On Windows a junction is a folder to remove; elsewhere a file.
        std::fs::remove_dir(link).or_else(|_| std::fs::remove_file(link))
    } else {
        Ok(())
    }
}

fn is_link(m: &std::fs::Metadata) -> bool {
    if m.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        m.file_attributes() & REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

async fn run_all(commands: &[String], dir: &Path, vars: &[(String, String)]) -> Vec<Ran> {
    let mut out = Vec::new();
    for c in commands {
        let r = run_script(c, dir, SCRIPT, vars).await;
        let (ok, output) = match r {
            Ok(CommandOutput {
                exit_code,
                timed_out,
                output,
            }) => (exit_code == Some(0) && !timed_out, output),
            Err(e) => (false, e.to_string()),
        };
        out.push(Ran {
            command: c.clone(),
            ok,
            output: output
                .chars()
                .rev()
                .take(4000)
                .collect::<String>()
                .chars()
                .rev()
                .collect(),
        });
        if !ok {
            break;
        }
    }
    out
}

/// What a copy of the project was given beside the files Octopus keeps.
#[derive(Debug, Default)]
pub struct Outfit {
    /// Folders that are the project's own, linked. They are no part of what
    /// is done in the copy.
    pub shared: Vec<String>,
    /// The setup commands, when the user trusts them.
    pub setup: Vec<Ran>,
}

/// Folders of installed packages next to the file that asks for them, and
/// a Python environment: ignored by git, too large to copy, and without
/// them no check of such a project passes.
fn packages(repo: &Path) -> Vec<String> {
    const MOST: usize = 40;
    let Ok(ws) = Workspace::new(repo) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for f in octopus_tools::scoped_files(&ws) {
        let (dir, name) = f.rel.rsplit_once('/').unwrap_or(("", f.rel.as_str()));
        let folder = match name {
            "package.json" => "node_modules",
            "composer.json" => "vendor",
            _ => continue,
        };
        let rel = if dir.is_empty() {
            folder.to_owned()
        } else {
            format!("{dir}/{folder}")
        };
        if repo.join(&rel).is_dir() && out.len() < MOST {
            out.push(rel);
        }
    }
    for v in [".venv", "venv"] {
        if repo.join(v).join("pyvenv.cfg").is_file() {
            out.push(v.to_owned());
        }
    }
    out
}

/// Gives `path`, a copy of the files of `repo`, what a workspace gets: the
/// ignored files and shared folders the workspace file names, and its setup
/// commands once the user trusts them. Installed packages are shared
/// whether it names them or not.
pub async fn outfit(home: Option<&Path>, repo: &Path, path: &Path) -> Result<Outfit, String> {
    let (c, text) = load(repo)?;
    let mut out = Outfit::default();
    // A project without git has no list of ignored files.
    let more = matching(repo, &c.patterns).await.unwrap_or_default();
    for item in c.copy.iter().chain(&more) {
        let Ok((src, rel)) = inside(repo, item) else {
            continue;
        };
        let dst = path.join(&rel);
        if src.exists() && std::fs::symlink_metadata(&dst).is_err() {
            copy_all(&src, &dst).map_err(|e| format!("copying {rel}: {e}"))?;
        }
    }
    let found = packages(repo);
    for item in c.share.iter().chain(&found) {
        let Ok((src, rel)) = inside(repo, item) else {
            continue;
        };
        let dst = path.join(&rel);
        if src.is_dir() && std::fs::symlink_metadata(&dst).is_err() {
            link_dir(&src, &dst).map_err(|e| format!("sharing {rel}: {e}"))?;
            out.shared.push(rel);
        }
    }
    if !c.setup.is_empty() && home.is_some_and(|h| trusted(h, repo, &text)) {
        out.setup = run_all(&c.setup, path, &told(repo, path, "worker")).await;
    }
    Ok(out)
}

/// What the branch of a new workspace is.
#[derive(Debug, Clone, Copy)]
pub enum Begin<'a> {
    /// A new one, from this branch, tag or commit (the checkout's current
    /// commit without one).
    New(Option<&'a str>),
    /// One that is there, here or only on a remote: work on it goes on.
    On(&'a str),
}

/// A new workspace `name`, on a new branch from `from` (the checkout's
/// current commit by default).
pub async fn create(
    home: &Path,
    repo: &Path,
    name: &str,
    from: Option<&str>,
) -> Result<Created, String> {
    begin(home, repo, name, Begin::New(from)).await
}

/// A new workspace `name`, on the branch that `how` says.
pub async fn begin(
    home: &Path,
    repo: &Path,
    name: &str,
    how: Begin<'_>,
) -> Result<Created, String> {
    check_name(name)?;
    let path = root(home, repo)?.join(name);
    if path.exists() || crate::together::taken(home, name) {
        return Err(format!("there is already a workspace called {name}"));
    }
    create_at(home, repo, name, how, &path).await
}

/// Set for a branch that was there before a workspace was on it: it is the
/// user's, and does not go with the workspace.
fn theirs(branch: &str) -> String {
    format!("branch.{branch}.octopus-theirs")
}

/// The branches a workspace can go on with, those worked on last first: ones
/// that are checked out nowhere, and ones that only a remote has.
pub async fn free_branches(repo: &Path) -> Result<Vec<String>, String> {
    const MOST: usize = 500;
    let format = "--format=%(refname)%09%(symref)%09%(worktreepath)";
    let sort = "--sort=-committerdate";
    let text = git(
        repo,
        &["for-each-ref", sort, format, "refs/heads", "refs/remotes"],
    )
    .await?;
    let all: Vec<[&str; 3]> = text
        .lines()
        .filter_map(|l| {
            let mut p = l.splitn(3, '\t');
            Some([p.next()?, p.next()?, p.next()?])
        })
        .collect();
    let here: Vec<&str> = all
        .iter()
        .filter_map(|[name, ..]| name.strip_prefix("refs/heads/"))
        .collect();
    let free = all.iter().filter_map(|[name, link, at]| {
        if let Some(b) = name.strip_prefix("refs/heads/") {
            return at.is_empty().then_some(b);
        }
        let b = name.strip_prefix("refs/remotes/")?;
        let short = b.split_once('/')?.1;
        // `origin/HEAD` only points to another.
        (link.is_empty() && !here.contains(&short)).then_some(b)
    });
    Ok(free.take(MOST).map(str::to_owned).collect())
}

/// Whether git has `name` in full.
async fn has_ref(repo: &Path, name: &str) -> bool {
    git(repo, &["show-ref", "--verify", "--quiet", name])
        .await
        .is_ok()
}

/// The arguments that put a worktree at `path` on branch `b`, and the branch
/// when it was there before.
async fn on_branch<'a>(
    repo: &Path,
    b: &'a str,
    path: &str,
) -> Result<(Vec<String>, Option<&'a str>), String> {
    let add = |more: &[&str]| -> Vec<String> {
        let all = ["worktree", "add"].iter().chain(more);
        all.map(|a| (*a).to_owned()).collect()
    };
    if has_ref(repo, &format!("refs/heads/{b}")).await {
        return Ok((add(&["--", path, b]), Some(b)));
    }
    // One of a remote gets a branch here that follows it.
    let remotes = git(repo, &["remote"]).await?;
    let mut found = Vec::new();
    for r in remotes.lines().map(str::trim).filter(|r| !r.is_empty()) {
        let short = b.strip_prefix(&format!("{r}/")).unwrap_or(b);
        if has_ref(repo, &format!("refs/remotes/{r}/{short}")).await {
            found.push((short.to_owned(), format!("{r}/{short}")));
        }
    }
    match found.as_slice() {
        [(short, _)] if has_ref(repo, &format!("refs/heads/{short}")).await => Err(format!(
            "there is a branch {short} here as well as {b}; name the one you mean"
        )),
        [(short, full)] => Ok((add(&["--track", "-b", short, "--", path, full]), None)),
        [] => Err(format!(
            "there is no branch {b}. One that is new on a remote is there after `git fetch`"
        )),
        _ => Err(format!(
            "{b} is on several remotes: {}. Name one of these",
            found
                .iter()
                .map(|(_, f)| f.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// Makes it in the folder `path`, which is not there yet.
pub(crate) async fn create_at(
    home: &Path,
    repo: &Path,
    name: &str,
    how: Begin<'_>,
    path: &Path,
) -> Result<Created, String> {
    let (c, text) = load(repo)?;
    let said = match how {
        Begin::New(from) => from,
        Begin::On(branch) => Some(branch),
    };
    if let Some(f) = said
        && (f.starts_with('-') || f.chars().any(char::is_control))
    {
        return Err(format!("{f:?} is not something to start from"));
    }
    if list(home, repo).await?.iter().any(|w| w.name == name) {
        return Err(format!("there is already a workspace called {name}"));
    }
    std::fs::create_dir_all(path.parent().unwrap_or(path)).map_err(|e| e.to_string())?;
    let branch = format!("{}{name}", c.prefix());
    let p = path.to_string_lossy().into_owned();
    let mine = turn(home, repo).await?;
    let (args, before) = match how {
        Begin::New(from) => {
            let from = from.unwrap_or("HEAD");
            let all = ["worktree", "add", "-b", &branch, "--", &p, from];
            (all.map(str::to_owned).to_vec(), None)
        }
        Begin::On(b) => on_branch(repo, b, &p).await?,
    };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    git(repo, &args).await?;
    if let Some(b) = before {
        git(repo, &["config", "--local", &theirs(b), "true"]).await?;
    }
    drop(mine);
    forget_note(home, repo, name);
    let mut copied = Vec::new();
    for item in &c.copy {
        let (src, rel) = inside(repo, item)?;
        let dst = path.join(&rel);
        if src.exists() && !dst.exists() {
            copy_all(&src, &dst).map_err(|e| format!("copying {rel}: {e}"))?;
            copied.push(rel);
        }
    }
    for rel in matching(repo, &c.patterns).await? {
        let Ok((src, rel)) = inside(repo, &rel) else {
            continue;
        };
        let dst = path.join(&rel);
        if !dst.exists() {
            copy_all(&src, &dst).map_err(|e| format!("copying {rel}: {e}"))?;
            copied.push(rel);
        }
    }
    let mut shared = Vec::new();
    let mut setup = Vec::new();
    for item in &c.share {
        let (src, rel) = inside(repo, item)?;
        let dst = path.join(&rel);
        if src.is_dir() && std::fs::symlink_metadata(&dst).is_err() {
            match link_dir(&src, &dst) {
                Ok(()) => shared.push(rel),
                // Without it the workspace is still of use, and it is said.
                Err(output) => setup.push(Ran {
                    command: format!("share {rel}"),
                    ok: false,
                    output,
                }),
            }
        }
    }
    let ok = trusted(home, repo, &text);
    if ok {
        setup.extend(run_all(&c.setup, path, &told(repo, path, name)).await);
    }
    let workspace = list(home, repo)
        .await?
        .into_iter()
        .find(|w| w.name == name)
        .ok_or("git made no worktree")?;
    Ok(Created {
        workspace,
        copied,
        shared,
        setup,
        setup_skipped: !ok && !c.setup.is_empty(),
        terminals: if ok { c.terminals } else { Vec::new() },
    })
}

/// The project's workspaces.
pub async fn list(home: &Path, repo: &Path) -> Result<Vec<Info>, String> {
    let r = root(home, repo)?;
    let r = r.canonicalize().unwrap_or(r);
    // Those of a task over several repositories lie together (ADR-059).
    let shared = crate::together::base(home);
    let shared = shared.canonicalize().unwrap_or(shared);
    let text = listed(repo).await?;
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let mut path = None;
        let mut head = String::new();
        let mut branch = None;
        for l in block.lines() {
            if let Some(p) = l.strip_prefix("worktree ") {
                path = Some(PathBuf::from(p));
            } else if let Some(h) = l.strip_prefix("HEAD ") {
                head = h.to_owned();
            } else if let Some(b) = l.strip_prefix("branch ") {
                branch = Some(b.trim_start_matches("refs/heads/").to_owned());
            }
        }
        let Some(p) = path else { continue };
        let canon = p.canonicalize().unwrap_or_else(|_| p.clone());
        let up = canon.parent();
        let named = if up == Some(r.as_path()) {
            Some(canon.as_path())
        } else if up.and_then(Path::parent) == Some(shared.as_path()) {
            up
        } else {
            None
        };
        if let Some(named) = named {
            out.push(Info {
                name: named
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path: p,
                branch,
                head,
            });
        }
    }
    Ok(out)
}

#[derive(Debug, Serialize)]
pub struct Removed {
    pub archive: Vec<Ran>,
    /// The branch was deleted: it was merged, or the user said so.
    pub branch_deleted: bool,
    pub branch: Option<String>,
}

/// What the last agent in a workspace of that name said of itself.
fn forget_note(home: &Path, repo: &Path, name: &str) {
    if let Some(on) = root(home, repo)
        .ok()
        .and_then(|r| crate::notes::On::workspace(&r, name))
    {
        crate::notes::clear(home, &on);
    }
}

/// Whether workspace `name` holds something no commit has, other than what
/// it was given.
pub async fn unsaved(home: &Path, repo: &Path, name: &str) -> Result<bool, String> {
    let (c, _) = load(repo)?;
    let Some(w) = list(home, repo).await?.into_iter().find(|w| w.name == name) else {
        return Ok(false);
    };
    let text = git(&w.path, &["status", "--porcelain", "-z"]).await?;
    Ok(text.split('\0').filter(|l| l.len() > 3).any(|l| {
        let path = l[3..].trim_end_matches('/');
        !(l.starts_with("??") && c.share.iter().any(|s| s.trim_matches('/') == path))
    }))
}

/// Removes workspace `name`: archive commands (when trusted), then its
/// shared links, then the worktree. Its branch goes too when it is merged
/// and `keep_branch` is not set; unmerged work is kept on it. One that is
/// part of a task over several repositories goes with all the others.
pub async fn remove(
    home: &Path,
    repo: &Path,
    name: &str,
    keep_branch: bool,
    force: bool,
) -> Result<Removed, String> {
    check_name(name)?;
    let Some(task) = crate::together::find(home, repo, name)? else {
        return remove_one(home, repo, name, keep_branch, force).await;
    };
    let mut its = None;
    let mut archive = Vec::new();
    for (m, mut r) in crate::together::remove(home, &task, keep_branch, force).await? {
        archive.append(&mut r.archive);
        if task.of(repo) == Some(&m) {
            its = Some(r);
        }
    }
    let r = its.ok_or("it was not removed")?;
    Ok(Removed { archive, ..r })
}

pub(crate) async fn remove_one(
    home: &Path,
    repo: &Path,
    name: &str,
    keep_branch: bool,
    force: bool,
) -> Result<Removed, String> {
    check_name(name)?;
    if let Some(b) = crate::bots::owner_of(&crate::home::project_state_dir(home, repo), name) {
        return Err(format!(
            "{name} is the workspace of the bot {b}; remove the bot first"
        ));
    }
    let (c, text) = load(repo)?;
    let w = list(home, repo)
        .await?
        .into_iter()
        .find(|w| w.name == name)
        .ok_or_else(|| format!("there is no workspace called {name}"))?;
    let archive = if trusted(home, repo, &text) {
        run_all(&c.archive, &w.path, &told(repo, &w.path, name)).await
    } else {
        Vec::new()
    };
    if archive.iter().any(|r| !r.ok) && !force {
        return Err(format!(
            "an archive command failed; {name} was kept (--force removes it anyway)"
        ));
    }
    // Before git deletes the folder: deleting through a link would empty
    // the main checkout's own folder.
    for item in &c.share {
        if let Ok((_, rel)) = inside(repo, item) {
            unlink(&w.path.join(rel)).map_err(|e| format!("unlinking {item}: {e}"))?;
        }
    }
    let p = w.path.to_string_lossy().into_owned();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.extend(["--", p.as_str()]);
    let _mine = turn(home, repo).await?;
    git(repo, &args).await?;
    forget_note(home, repo, name);
    let mut branch_deleted = false;
    if let Some(b) = w.branch.as_deref().filter(|_| !keep_branch) {
        let kept = git(repo, &["config", "--local", "--get", &theirs(b)]).await;
        if kept.is_err() {
            branch_deleted = git(repo, &["branch", "-d", "--", b]).await.is_ok();
        }
    }
    Ok(Removed {
        archive,
        branch_deleted,
        branch: w.branch,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;

    #[tokio::test]
    async fn a_copy_has_the_packages_and_loses_only_the_link() {
        let tmp = tempfile::tempdir().expect("tmp");
        let (repo, copy) = (tmp.path().join("repo"), tmp.path().join("copy"));
        for d in ["node_modules/pkg", "web/node_modules/two", "docs"] {
            std::fs::create_dir_all(repo.join(d)).expect("dir");
        }
        std::fs::create_dir_all(copy.join("web")).expect("dir");
        for f in ["package.json", "web/package.json", "docs/package.json"] {
            std::fs::write(repo.join(f), "{}").expect("write");
        }
        std::fs::write(repo.join(".gitignore"), "node_modules/\n").expect("write");
        std::fs::write(repo.join("node_modules/pkg/index.js"), "x").expect("write");
        let o = match outfit(None, &repo, &copy).await {
            // See `link_dir`: what runs this does not allow links.
            Err(e) if e.contains("Start Octopus by itself") => return,
            o => o.expect("outfit"),
        };
        assert_eq!(o.shared, ["node_modules", "web/node_modules"]);
        assert!(copy.join("node_modules/pkg/index.js").is_file());
        std::fs::remove_dir_all(&copy).expect("remove");
        assert!(repo.join("node_modules/pkg/index.js").is_file(), "kept");
    }

    #[test]
    fn terminals_and_what_is_said_of_an_issue_wait_for_trust() {
        let tmp = tempfile::tempdir().unwrap();
        let (home, repo) = (tmp.path().join("home"), tmp.path().join("repo"));
        std::fs::create_dir_all(repo.join(".octopus")).unwrap();
        let write = |t: &str| std::fs::write(repo.join(FILE), t).unwrap();
        let text = "issue_task = 'Read CONTRIBUTING.md, then {{key}}: {{url}}'\n\
                    [[terminals]]\ntitle = 'Server'\ncommand = 'npm run dev'\n";
        write(text);
        let (c, _) = load(&repo).unwrap();
        assert!(c.acts());
        assert_eq!(c.terminals[0].command, "npm run dev");
        let said = || issue_task(&home, &repo, "7", "https://example.com/7").unwrap();
        assert_eq!(said(), "");
        trust(&home, &repo, text).unwrap();
        assert_eq!(
            said(),
            "Read CONTRIBUTING.md, then 7: https://example.com/7\n\n"
        );
        for bad in [
            "issue_task = '{{title}}'",
            "[[terminals]]\ncommand = ' '",
            "[[terminals]]\ncommand = \"a\\nb\"",
            "[[terminals]]\ntitle = 'x'",
        ] {
            write(bad);
            assert!(load(&repo).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn a_workspace_goes_on_with_a_branch_that_is_there() {
        let t = tempfile::tempdir().unwrap();
        let (home, repo, far) = (
            t.path().join("home"),
            t.path().join("repo"),
            t.path().join("far"),
        );
        std::fs::create_dir_all(&far).unwrap();
        sh(&far, &["init", "-q", "-b", "main"]);
        std::fs::write(far.join("a.txt"), "a\n").unwrap();
        sh(&far, &["add", "-A"]);
        sh(&far, &["commit", "-q", "-m", "one"]);
        sh(&far, &["branch", "theirs"]);
        let from = far.to_string_lossy().into_owned();
        let to = repo.to_string_lossy().into_owned();
        sh(t.path(), &["clone", "-q", &from, &to]);
        sh(&repo, &["branch", "fix/login"]);
        let mut free = free_branches(&repo).await.unwrap();
        free.sort();
        assert_eq!(free, ["fix/login", "origin/theirs"]);

        let on = |b| Begin::On(b);
        let a = begin(&home, &repo, "one", on("fix/login")).await.unwrap();
        assert_eq!(a.workspace.branch.as_deref(), Some("fix/login"));
        // In one place at a time, and by its name.
        assert!(begin(&home, &repo, "two", on("fix/login")).await.is_err());
        let no = begin(&home, &repo, "two", on("nothing")).await.unwrap_err();
        assert!(no.contains("git fetch"), "{no}");
        assert!(begin(&home, &repo, "two", on("--force")).await.is_err());
        assert_eq!(free_branches(&repo).await.unwrap(), ["origin/theirs"]);
        let b = begin(&home, &repo, "two", on("theirs")).await.unwrap();
        assert_eq!(b.workspace.branch.as_deref(), Some("theirs"));

        // The user's own stays, though it is merged; Octopus's goes.
        let r = remove(&home, &repo, "one", false, false).await.unwrap();
        assert!(!r.branch_deleted);
        let r = remove(&home, &repo, "two", false, false).await.unwrap();
        assert!(r.branch_deleted);
        let mut free = free_branches(&repo).await.unwrap();
        free.sort();
        assert_eq!(free, ["fix/login", "origin/theirs"]);
        let a = begin(&home, &repo, "one", on("origin/theirs")).await;
        assert_eq!(a.unwrap().workspace.branch.as_deref(), Some("theirs"));
    }

    pub(crate) fn sh(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("git")
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    #[tokio::test]
    async fn workspaces_get_copies_links_and_trusted_setup() {
        let t = tempfile::tempdir().expect("tmp");
        let home = t.path().join("home");
        let repo = t.path().join("repo");
        std::fs::create_dir_all(repo.join(".octopus")).expect("dirs");
        sh(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join(".gitignore"), ".env\nnode_modules/\nmade.txt\n").expect("w");
        std::fs::write(
            repo.join(FILE),
            "setup = [\"echo hi> made.txt\"]\ncopy = [\".env\"]\nshare = [\"node_modules\"]\n",
        )
        .expect("w");
        std::fs::write(repo.join("a.txt"), "a\n").expect("w");
        sh(&repo, &["add", "-A"]);
        sh(&repo, &["commit", "-q", "-m", "one"]);
        std::fs::write(repo.join(".env"), "X=1\n").expect("w");
        std::fs::create_dir_all(repo.join("node_modules/pkg")).expect("w");
        std::fs::write(repo.join("node_modules/pkg/index.js"), "x").expect("w");

        // Not trusted yet: the setup does not run.
        let a = create(&home, &repo, "one", None).await.expect("create");
        assert!(a.setup_skipped);
        assert_eq!(a.copied, [".env"]);
        // A test that was started in a sandbox may follow no links; then
        // that is said, and the rest holds.
        let links = !a.setup.iter().any(|r| r.output.contains("follow links"));
        assert_eq!(a.setup.is_empty(), links);
        assert_eq!(a.shared.len(), usize::from(links));
        let ws = &a.workspace.path;
        assert_eq!(
            std::fs::read_to_string(ws.join(".env")).expect("env"),
            "X=1\n"
        );
        assert_eq!(
            ws.join("node_modules/pkg/index.js").is_file(),
            links,
            "shared"
        );
        assert!(!ws.join("made.txt").exists());
        assert_eq!(a.workspace.branch.as_deref(), Some("octopus/one"));

        // Trusted: it runs. Changed afterwards: it does not.
        let (_, text) = load(&repo).expect("load");
        trust(&home, &repo, &text).expect("trust");
        let b = create(&home, &repo, "two", None).await.expect("create");
        assert!(
            b.setup.iter().all(|r| r.ok || !links) && !b.setup_skipped,
            "{:?}",
            b.setup
        );
        assert!(b.workspace.path.join("made.txt").is_file());
        std::fs::write(repo.join(FILE), "setup = [\"echo changed> made.txt\"]\n").expect("w");
        let c = create(&home, &repo, "three", None).await.expect("create");
        assert!(c.setup_skipped);

        let mut names: Vec<String> = list(&home, &repo)
            .await
            .expect("list")
            .into_iter()
            .map(|w| w.name)
            .collect();
        names.sort();
        assert_eq!(names, ["one", "three", "two"]);

        // Removing one leaves the main checkout's shared folder whole, and
        // deletes the branch, which holds nothing new.
        std::fs::write(repo.join(FILE), "share = [\"node_modules\"]\n").expect("w");
        let r = remove(&home, &repo, "one", false, false)
            .await
            .expect("remove");
        assert!(r.branch_deleted);
        assert!(
            repo.join("node_modules/pkg/index.js").is_file(),
            "the main checkout keeps it"
        );
        assert!(!ws.exists());

        // Names and starting points that are not one are refused.
        for bad in ["", "-x", "../x", "a b", ".hidden"] {
            assert!(create(&home, &repo, bad, None).await.is_err(), "{bad}");
        }
        assert!(
            create(&home, &repo, "four", Some("--orphan"))
                .await
                .is_err()
        );
        assert!(create(&home, &repo, "two", None).await.is_err(), "taken");
    }

    #[tokio::test]
    async fn what_was_written_for_other_programs_works_here() {
        let tmp = tempfile::tempdir().expect("tmp");
        let (home, repo) = (tmp.path().join("home"), tmp.path().join("repo"));
        std::fs::create_dir_all(repo.join("app/deep")).expect("mkdir");
        let write = |name: &str, text: &str| std::fs::write(repo.join(name), text).expect("write");
        write(".gitignore", "*.local\nbuild/\n");
        write(
            ".worktreeinclude",
            "# secrets\n**/*.local\n!app/deep/not.local\n",
        );
        let setup = if cfg!(windows) {
            "echo %CONDUCTOR_WORKSPACE_NAME%> name.txt"
        } else {
            "echo $CONDUCTOR_WORKSPACE_NAME > name.txt"
        };
        write(
            "conductor.json",
            &serde_json::json!({"scripts": {"setup": setup, "run": "x"}}).to_string(),
        );
        for args in [
            &["init", "-q"][..],
            &["add", "-A"],
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-qm",
                "a",
            ],
        ] {
            git(&repo, args).await.expect("git");
        }
        write("env.local", "a");
        write("app/deep/b.local", "b");
        write("app/deep/not.local", "c");
        write("new.txt", "not ignored");

        let (c, text) = load(&repo).expect("load");
        assert!(c.acts() && c.setup == [setup]);
        let made = create(&home, &repo, "one", None).await.expect("create");
        assert!(made.setup_skipped, "it waits for trust");
        let mut copied = made.copied.clone();
        copied.sort();
        assert_eq!(copied, ["app/deep/b.local", "env.local"]);

        trust(&home, &repo, &text).expect("trust");
        let made = create(&home, &repo, "two", None).await.expect("create");
        assert!(made.setup.iter().all(|r| r.ok), "{:?}", made.setup);
        let name = std::fs::read_to_string(made.workspace.path.join("name.txt")).expect("name");
        assert_eq!(name.trim(), "two");
    }
}
