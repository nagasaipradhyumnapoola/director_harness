//! Running the user's own `git`, `gh` and `glab`, as the user would.
//!
//! Unlike the git an agent's work is measured with, these need the user's
//! configuration, credential helpers and SSH agent. They still get no
//! variable named like a credential except the ones each of them documents,
//! so a repository's hook never sees a model key Director was started with.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::trouble::Trouble;

/// Named like credentials, and needed to reach a remote.
const GIT_NEEDS: &[&str] = &["SSH_AUTH_SOCK", "SSH_ASKPASS", "GIT_ASKPASS"];
const GH_NEEDS: &[&str] = &[
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
];
const GLAB_NEEDS: &[&str] = &["GITLAB_TOKEN", "GITLAB_ACCESS_TOKEN", "OAUTH_TOKEN"];

/// Where the programs are. Found on PATH; tests name their own.
#[derive(Debug, Clone, Default)]
pub struct Programs {
    pub git: Option<PathBuf>,
    /// Both come with a Mac: Messages is read and told through them.
    pub sqlite3: Option<PathBuf>,
    pub osascript: Option<PathBuf>,
    pub gh: Option<PathBuf>,
    pub glab: Option<PathBuf>,
}

impl Programs {
    pub fn on_path() -> Self {
        Self {
            git: director_agents::which("git"),
            sqlite3: director_agents::which("sqlite3"),
            osascript: director_agents::which("osascript"),
            gh: director_agents::which("gh"),
            glab: director_agents::which("glab"),
        }
    }
}

pub(crate) struct Ran {
    pub ok: bool,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Ran {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Which {
    Git,
    Gh,
    Glab,
    Sqlite3,
    Osascript,
}

impl Which {
    pub fn name(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::Gh => "gh",
            Self::Glab => "glab",
            Self::Sqlite3 => "sqlite3",
            Self::Osascript => "osascript",
        }
    }
    fn needs(self) -> &'static [&'static str] {
        match self {
            Self::Git => GIT_NEEDS,
            Self::Gh => GH_NEEDS,
            Self::Glab => GLAB_NEEDS,
            Self::Sqlite3 | Self::Osascript => &[],
        }
    }
}

/// Runs one program in `repo`. An exit code other than 0 is not an error
/// here: some of these programs answer with one.
pub(crate) async fn run(
    programs: &Programs,
    which: Which,
    repo: &Path,
    args: &[&str],
    input: Option<&str>,
    limit: Duration,
) -> Result<Ran, Trouble> {
    run_with(programs, which, repo, args, input, limit, &[]).await
}

/// The same with more in its environment.
pub(crate) async fn run_with(
    programs: &Programs,
    which: Which,
    repo: &Path,
    args: &[&str],
    input: Option<&str>,
    limit: Duration,
    env: &[(&str, &str)],
) -> Result<Ran, Trouble> {
    let exe = match which {
        Which::Git => &programs.git,
        Which::Gh => &programs.gh,
        Which::Glab => &programs.glab,
        Which::Sqlite3 => &programs.sqlite3,
        Which::Osascript => &programs.osascript,
    };
    let exe = exe
        .as_ref()
        .ok_or_else(|| Trouble::not_installed(which.name()))?;
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .current_dir(repo)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (name, _) in std::env::vars_os() {
        let n = name.to_string_lossy().to_ascii_uppercase();
        if director_tools::is_secret_env(&n) && !which.needs().contains(&n.as_str()) {
            cmd.env_remove(&name);
        }
    }
    // Nobody is there to answer a question or read a coloured page.
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_PAGER", "")
        .env("GLAB_CHECK_UPDATE", "false")
        .env("NO_PROMPT", "1")
        .env("PAGER", "")
        .env("NO_COLOR", "1")
        .env("LC_ALL", "C.UTF-8")
        .envs(env.iter().copied());
    if which == Which::Git {
        // Paths are the names of files, never patterns.
        cmd.env("GIT_LITERAL_PATHSPECS", "1");
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let work = async {
        let mut child = cmd
            .spawn()
            .map_err(|e| Trouble::other(which.name(), format!("did not start: {e}")))?;
        let feed = child.stdin.take().zip(input);
        let write = async {
            if let Some((mut stdin, text)) = feed {
                // A program that ends without reading it all is judged by
                // its exit code.
                let _ = stdin.write_all(text.as_bytes()).await;
                let _ = stdin.shutdown().await;
            }
        };
        let (out, ()) = tokio::join!(child.wait_with_output(), write);
        out.map_err(|e| Trouble::other(which.name(), e.to_string()))
    };
    let out = tokio::time::timeout(limit, work)
        .await
        .map_err(|_| Trouble::timed_out(which.name(), limit))??;
    Ok(Ran {
        ok: out.status.success(),
        stdout: out.stdout,
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}
