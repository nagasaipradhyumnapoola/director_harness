//! Shell command execution with timeout, output capture and secret scrubbing.

use std::{path::Path, process::Stdio, time::Duration};

use serde_json::Value;
use tokio::{io::AsyncReadExt, process::Command};

use crate::{Output, ToolError, ToolLimits, Workspace, arg_opt_u64, arg_str};
use director_contracts::ToolStatus;

/// Result of one shell command.
#[derive(Debug, Clone)]
pub struct CommandOutput {
    /// `None` when the process was killed (timeout) or ended by a signal.
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    /// stdout and stderr, interleaved as stdout then stderr.
    pub output: String,
}

/// Env var names that look like credentials. Dropped even when an allowlisted
/// prefix would otherwise let them through (e.g. `NPM_CONFIG_TOKEN`).
fn is_secret_env(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    n.ends_with("_API_KEY")
        || n.ends_with("_KEY")
        || n.ends_with("_TOKEN")
        || n.ends_with("_SECRET")
        || n.contains("SECRET")
        || n.contains("PASSWORD")
        || n.contains("CREDENTIAL")
        || n == "DIRECTOR_API_TOKEN"
}

/// Exact names passed to model-run commands. Everything else is withheld, so
/// a prompt-injected command cannot read keys or tokens from the environment.
const ENV_ALLOW: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "LANG",
    "LANGUAGE",
    "TZ",
    "TMPDIR",
    "TMP",
    "TEMP",
    "PWD",
    "EDITOR",
    "PAGER",
    "CI",
    // Windows essentials: many tools fail without these.
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
    "USERPROFILE",
    "USERNAME",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMW6432",
    "COMMONPROGRAMFILES",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "OS",
    "HOMEDRIVE",
    "HOMEPATH",
    // Toolchains.
    "JAVA_HOME",
    "GOPATH",
    "GOROOT",
    "GOCACHE",
    "GOMODCACHE",
    "VIRTUAL_ENV",
    "PYTHONPATH",
    "NVM_DIR",
];

/// Prefixes passed through (toolchain and locale settings), minus secrets.
const ENV_ALLOW_PREFIX: &[&str] = &[
    "LC_",
    "XDG_",
    "CARGO_",
    "RUSTUP_",
    "RUST",
    "PYTHON",
    "CONDA_",
    "PIP_",
    "UV_",
    "NODE_",
    "NPM_CONFIG_",
    "PNPM_",
    "GRADLE_",
    "MAVEN_",
];

fn env_allowed(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    !is_secret_env(&n)
        && (ENV_ALLOW.contains(&n.as_str()) || ENV_ALLOW_PREFIX.iter().any(|p| n.starts_with(p)))
}

fn shell_command(command: &str) -> Command {
    #[cfg(windows)]
    {
        // Pass the command line verbatim: Rust's default quoting uses `\"`,
        // which cmd.exe does not understand. `/S /C "..."` strips exactly the
        // outer quotes and runs the rest as typed.
        let mut c = Command::new("cmd");
        c.raw_arg(format!("/S /C \"{command}\""));
        c
    }
    #[cfg(not(windows))]
    {
        let shell = if Path::new("/bin/bash").exists() {
            "/bin/bash"
        } else {
            "/bin/sh"
        };
        let mut c = Command::new(shell);
        // Own process group, so a timeout can kill everything the command spawned.
        c.arg("-c").arg(command).process_group(0);
        c
    }
}

/// Kills a process and all of its descendants. Killing only the shell would
/// leave grandchildren (test runners, servers) alive and holding the pipes.
pub async fn kill_tree(pid: u32) {
    #[cfg(windows)]
    let mut killer = {
        let mut c = Command::new("taskkill");
        c.args(["/T", "/F", "/PID", &pid.to_string()]);
        c
    };
    #[cfg(not(windows))]
    let mut killer = {
        let mut c = Command::new("kill");
        c.args(["-KILL", "--", &format!("-{pid}")]);
        c
    };
    killer.stdout(Stdio::null()).stderr(Stdio::null());
    let _ = killer.status().await;
}

/// Runs `command` in `cwd` with a timeout. The child is killed on timeout.
pub async fn run_shell(
    command: &str,
    cwd: &Path,
    timeout: Duration,
) -> std::io::Result<CommandOutput> {
    let mut cmd = shell_command(command);
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Allowlist, not denylist: start empty and add back only what tools need.
    cmd.env_clear();
    for (name, value) in std::env::vars_os() {
        if env_allowed(&name.to_string_lossy()) {
            cmd.env(name, value);
        }
    }
    let mut child = cmd.spawn()?;
    let pid = child.id();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();

    let collect = async {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let read_out = async {
            if let Some(s) = stdout.as_mut() {
                let _ = s.read_to_end(&mut out).await;
            }
        };
        let read_err = async {
            if let Some(s) = stderr.as_mut() {
                let _ = s.read_to_end(&mut err).await;
            }
        };
        tokio::join!(read_out, read_err);
        let status = child.wait().await;
        (status, out, err)
    };

    match tokio::time::timeout(timeout, collect).await {
        Ok((status, out, err)) => {
            let status = status?;
            Ok(CommandOutput {
                exit_code: status.code(),
                timed_out: false,
                output: join_output(&out, &err),
            })
        }
        Err(_) => {
            if let Some(pid) = pid {
                kill_tree(pid).await;
            }
            Ok(CommandOutput {
                exit_code: None,
                timed_out: true,
                output: String::new(),
            })
        }
    }
}

fn join_output(out: &[u8], err: &[u8]) -> String {
    let mut s = String::from_utf8_lossy(out).into_owned();
    if !err.is_empty() {
        if !s.is_empty() && !s.ends_with('\n') {
            s.push('\n');
        }
        s.push_str(&String::from_utf8_lossy(err));
    }
    s
}

pub(crate) async fn run_command(
    ws: &Workspace,
    args: &Value,
    limits: &ToolLimits,
) -> Result<Output, ToolError> {
    let command = arg_str(args, "command")?;
    let secs = arg_opt_u64(args, "timeout_secs")
        .unwrap_or(limits.default_command_timeout_secs)
        .clamp(1, limits.max_command_timeout_secs);
    let r = run_shell(command, ws.root(), Duration::from_secs(secs)).await?;
    let (status, header) = if r.timed_out {
        (
            ToolStatus::TimedOut,
            format!("timed out after {secs}s (process killed)"),
        )
    } else {
        let code = r
            .exit_code
            .map_or_else(|| "signal".to_owned(), |c| c.to_string());
        (ToolStatus::Ok, format!("exit code: {code}"))
    };
    let body = if r.output.is_empty() {
        "(no output)".to_owned()
    } else {
        r.output
    };
    // Commands may change files: the kernel bumps the workspace version.
    Ok(Output {
        text: format!("{header}\n{body}"),
        mutated: true,
        status,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn captures_exit_code_and_output() {
        let dir = tempfile::tempdir().expect("tmp");
        let r = run_shell("echo hello && exit 3", dir.path(), Duration::from_secs(20))
            .await
            .expect("run");
        assert_eq!(r.exit_code, Some(3));
        assert!(r.output.contains("hello"));
    }

    #[tokio::test]
    async fn quoted_arguments_survive_the_shell() {
        let dir = tempfile::tempdir().expect("tmp");
        std::fs::write(
            dir.path().join("f.txt"),
            "hello world
",
        )
        .expect("seed");
        let cmd = if cfg!(windows) {
            r#"findstr /C:"hello world" f.txt"#
        } else {
            r#"grep -q "hello world" f.txt"#
        };
        let r = run_shell(cmd, dir.path(), Duration::from_secs(20))
            .await
            .expect("run");
        assert_eq!(r.exit_code, Some(0), "{}", r.output);
    }

    #[tokio::test]
    async fn times_out() {
        let dir = tempfile::tempdir().expect("tmp");
        let slow = if cfg!(windows) {
            "ping -n 30 127.0.0.1 > nul"
        } else {
            "sleep 30"
        };
        let r = run_shell(slow, dir.path(), Duration::from_millis(300))
            .await
            .expect("run");
        assert!(r.timed_out);
    }

    #[test]
    fn env_is_an_allowlist() {
        assert!(env_allowed("PATH"));
        assert!(env_allowed("CARGO_HOME"));
        assert!(env_allowed("SystemRoot"));
        assert!(!env_allowed("ANTHROPIC_API_KEY"));
        assert!(!env_allowed("NPM_CONFIG__AUTH_TOKEN"));
        assert!(!env_allowed("CARGO_REGISTRY_TOKEN"));
        assert!(!env_allowed("AWS_SESSION_TOKEN"));
        assert!(!env_allowed("SOME_RANDOM_VAR"));
    }

    #[test]
    fn scrubs_secret_names() {
        assert!(is_secret_env("ANTHROPIC_API_KEY"));
        assert!(is_secret_env("github_token"));
        assert!(!is_secret_env("PATH"));
        assert!(!is_secret_env("TOKENIZERS_PARALLELISM"));
    }
}
