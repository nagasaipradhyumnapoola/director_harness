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

/// Markers that make a variable name look like a credential. Matched anywhere
/// in the name, so `NPM_CONFIG__AUTHTOKEN` and `PIP_KEYRING_PROVIDER` are both
/// caught. Over-matching only withholds a harmless variable; under-matching
/// leaks a secret, so the list errs wide.
const SECRET_MARKERS: &[&str] = &[
    "KEY",
    "TOKEN",
    "SECRET",
    "PASS",
    "PWD_",
    "CREDENTIAL",
    "AUTH",
    "COOKIE",
    "SESSION",
    "PRIVATE",
    "CERT",
];

fn is_secret_env(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    SECRET_MARKERS.iter().any(|m| n.contains(m))
}

/// True when a value embeds credentials in a URL, e.g.
/// `https://user:pass@index.example/simple` in `PIP_INDEX_URL`.
fn has_url_userinfo(value: &str) -> bool {
    value.match_indices("://").any(|(i, _)| {
        let rest = &value[i + 3..];
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        authority.contains('@')
    })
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
    "PYTHONHOME",
    "PYTHONUNBUFFERED",
    "PYTHONDONTWRITEBYTECODE",
    "PYTHONIOENCODING",
    "PYTHONUTF8",
    "PIP_INDEX_URL",
    "PIP_EXTRA_INDEX_URL",
    "PIP_NO_CACHE_DIR",
    "UV_CACHE_DIR",
    "UV_INDEX_URL",
    "UV_PYTHON",
    "RUSTFLAGS",
    "RUSTDOCFLAGS",
    "RUST_BACKTRACE",
    "RUST_LOG",
    "RUST_MIN_STACK",
    "NODE_OPTIONS",
    "NODE_PATH",
    "NODE_ENV",
    "NPM_CONFIG_CACHE",
    "NPM_CONFIG_PREFIX",
    "NPM_CONFIG_REGISTRY",
    "NVM_DIR",
];

/// Prefixes passed through, minus secrets. Kept to namespaces that hold
/// locale and toolchain paths; package-manager config namespaces (npm, pip,
/// uv) are listed by exact name above because they also hold registry auth.
const ENV_ALLOW_PREFIX: &[&str] = &["LC_", "XDG_", "CARGO_", "RUSTUP_", "CONDA_"];

fn env_allowed(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    !is_secret_env(&n)
        && (ENV_ALLOW.contains(&n.as_str()) || ENV_ALLOW_PREFIX.iter().any(|p| n.starts_with(p)))
}

/// Whether a variable may reach a model-run command.
pub(crate) fn env_passes(name: &str, value: &std::ffi::OsStr) -> bool {
    env_allowed(name) && !has_url_userinfo(&value.to_string_lossy())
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
        if env_passes(&name.to_string_lossy(), &value) {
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

/// Shells that run a command given as text (`sh -c "..."`), which the word
/// matcher cannot see into.
const NESTED_SHELLS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "cmd",
    "cmd.exe",
    "powershell",
    "powershell.exe",
    "pwsh",
    "pwsh.exe",
    "eval",
    "exec",
    "xargs",
    "env",
];

fn command_words(s: &str) -> Vec<String> {
    // Quotes and escape characters (`\` in sh, `^` in cmd) do not change
    // which program runs: `g\it pu"sh"` is `git push`.
    s.to_lowercase()
        .replace(['"', '\'', '\\', '^'], "")
        .split(|c: char| {
            c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '<' | '>' | '`')
        })
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Why a project policy's `deny_commands` refuses `command`, if it does.
///
/// Commands are compared as words: lowercased, quotes and escape
/// characters dropped, split on whitespace and shell separators, so
/// `GIT "push"` and `g\it push` match `git push` and `git pushx` does not.
/// While any pattern is set, commands the matcher cannot read are refused
/// too: command substitution, variable expansion and a nested shell or
/// `eval`. A guardrail against the agent's ordinary commands, not a sandbox:
/// a script file the agent writes can still run anything.
pub fn denied_by(command: &str, patterns: &[String]) -> Option<String> {
    let patterns: Vec<Vec<String>> = patterns
        .iter()
        .map(|p| command_words(p))
        .filter(|p| !p.is_empty())
        .collect();
    if patterns.is_empty() {
        return None;
    }
    let cmd = command_words(command);
    if let Some(p) = patterns
        .iter()
        .find(|p| cmd.windows(p.len()).any(|w| w == p.as_slice()))
    {
        return Some(format!("`{}` is not allowed in this project", p.join(" ")));
    }
    let opaque = command.contains('$') || command.contains('`') || command.contains('%');
    if opaque || cmd.iter().any(|w| NESTED_SHELLS.contains(&w.as_str())) {
        return Some(
            "commands are restricted in this project, so commands Director cannot read \
             (variables, `$(...)`, backticks, `%VAR%`, a nested shell, `eval`) are refused; \
             write the command out in full"
                .into(),
        );
    }
    None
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

    #[test]
    fn denied_commands_match_as_words() {
        let deny = vec!["git push".to_owned(), "rm -rf".to_owned()];
        let hit = |c: &str| denied_by(c, &deny).is_some_and(|w| w.contains("not allowed"));
        let opaque = |c: &str| denied_by(c, &deny).is_some_and(|w| w.contains("cannot read"));
        assert!(hit("git push origin main"));
        assert!(hit("cd x && GIT  \"push\" -f"));
        assert!(hit("ls;rm -rf build"));
        assert!(hit("g\\it pu\"sh\""), "sh escapes");
        assert!(hit("gi^t push"), "cmd escapes");
        assert!(hit("echo `git push`"));
        assert!(denied_by("$(echo git) push", &deny).is_some());
        assert!(opaque("$(echo gi)t push"));
        assert!(opaque("G=git; $G push"));
        assert!(hit("bash -c 'git pu''sh'"));
        assert!(opaque("bash -c 'ls'"));
        assert!(opaque("cmd /c %X%"));
        assert!(opaque("eval something"));
        assert_eq!(denied_by("git pushx", &deny), None);
        assert_eq!(denied_by("git status && cargo test", &deny), None);
        // Nothing is restricted without a pattern.
        assert_eq!(denied_by("bash -c '$(anything)'", &[String::new()]), None);
    }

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
        // Secret markers anywhere in the name, not just as a suffix.
        assert!(!env_allowed("NPM_CONFIG__AUTHTOKEN"));
        assert!(!env_allowed("CARGO_REGISTRIES_CORP_TOKEN_FILE"));
        assert!(!env_allowed("PIP_KEYRING_PROVIDER"));
        // Package-manager namespaces are no longer passed by prefix.
        assert!(!env_allowed("NPM_CONFIG_USERCONFIG"));
        assert!(env_allowed("NPM_CONFIG_REGISTRY"));
        assert!(env_allowed("PWD"));
    }

    #[test]
    fn values_with_url_credentials_are_withheld() {
        use std::ffi::OsStr;
        assert!(has_url_userinfo("https://user:pw@pypi.corp/simple"));
        assert!(has_url_userinfo("x https://tok@host"));
        assert!(!has_url_userinfo("https://pypi.org/simple?a=b@c"));
        assert!(!has_url_userinfo("/usr/bin:/bin"));
        assert!(!env_passes(
            "PIP_INDEX_URL",
            OsStr::new("https://u:p@pypi.corp/simple")
        ));
        assert!(env_passes(
            "PIP_INDEX_URL",
            OsStr::new("https://pypi.org/simple")
        ));
    }

    #[test]
    fn scrubs_secret_names() {
        assert!(is_secret_env("ANTHROPIC_API_KEY"));
        assert!(is_secret_env("github_token"));
        assert!(!is_secret_env("PATH"));
        // Deliberate over-match: withholding a harmless name is the safe error.
        assert!(is_secret_env("TOKENIZERS_PARALLELISM"));
    }
}
