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

/// Shells. While commands are restricted, one may only run a script file it
/// is given (`bash scripts/check.sh`): a command as text (`sh -c`, `cmd /c`,
/// `powershell -Command`) or commands from stdin (`... | sh`) are refused.
const SHELLS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "mksh",
    "fish",
    "csh",
    "tcsh",
    "cmd",
    "powershell",
    "pwsh",
];

/// Inline-code flag letters for shells: `-c`, `-s` (stdin), PowerShell's
/// `-Command`, `-EncodedCommand` and `-ExecutionPolicy` (fail closed).
const SHELL_CODE_LETTERS: &[char] = &['c', 's', 'e'];

/// Interpreters. Allowed only when they run a file or module they are given
/// (`python -m pytest`, `node build.js`), never with inline code (`python
/// -c`, `node -e`, `perl -pe`) or code from stdin.
const INTERPRETERS: &[&str] = &[
    "python",
    "py",
    "pypy",
    "node",
    "nodejs",
    "deno",
    "bun",
    "perl",
    "ruby",
    "php",
    "lua",
    "luajit",
    "tclsh",
    "osascript",
];

/// Inline-code flag letters for interpreters: `-c`, `-e`, `-p`, `-r`
/// (preloads), in any cluster (`-pe`, `-ce`).
const INTERPRETER_CODE_LETTERS: &[char] = &['c', 'e', 'p', 'r'];

/// Always refused while commands are restricted: they run text or another
/// command whose words the matcher may not see.
const EVALUATORS: &[&str] = &[
    "eval",
    "xargs",
    "parallel",
    "invoke-expression",
    "iex",
    "wsl",
    "source",
    "start-process",
    "awk",
    "gawk",
    "busybox",
];

/// One word of a command, in the two forms it may take: with quotes and
/// escape characters dropped (`g\it` is `git` in sh), and as the file name
/// of a path (`C:\Git\bin\git.exe` and `/usr/bin/git` are `git`).
struct Word {
    unescaped: String,
    program: String,
}

impl Word {
    fn is(&self, w: &str) -> bool {
        self.unescaped == w || self.program == w
    }
}

fn program_name(path: &str) -> String {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let lower = base.to_ascii_lowercase();
    for ext in [".exe", ".cmd", ".bat", ".com", ".ps1"] {
        if let Some(stem) = lower.strip_suffix(ext) {
            return stem.to_owned();
        }
    }
    lower
}

/// The simple commands in `s` (split at `;`, `|`, `&`, parentheses,
/// newlines and backticks), each as its words.
fn simple_commands(s: &str) -> Vec<Vec<Word>> {
    s.to_lowercase()
        .split(['\n', ';', '|', '&', '(', ')', '`', '{', '}'])
        .map(|cmd| {
            cmd.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>'))
                .map(|w| w.replace(['"', '\'', '^'], ""))
                .filter(|w| !w.is_empty())
                .map(|w| Word {
                    unescaped: w.replace('\\', ""),
                    program: program_name(&w),
                })
                .collect::<Vec<_>>()
        })
        .filter(|c| !c.is_empty())
        .collect()
}

/// Whether `cmd` runs `pattern`: its first word appears as a word of the
/// command, and its other words follow in order, with anything between
/// (options, wrappers such as `env` or `sudo`). Broad on purpose: a deny
/// rule refusing a harmless command is better than one that misses.
fn runs(cmd: &[Word], pattern: &[String]) -> bool {
    let Some((first, rest)) = pattern.split_first() else {
        return false;
    };
    cmd.iter().enumerate().any(|(i, w)| {
        if !w.is(first) {
            return false;
        }
        let mut need = rest.iter();
        let mut next = need.next();
        for later in &cmd[i + 1..] {
            match next {
                Some(n) if later.is(n) => next = need.next(),
                Some(_) => {}
                None => break,
            }
        }
        next.is_none()
    })
}

/// Whether `w` is one of `names`, allowing a version suffix
/// (`python3.12`, `bash5`).
fn is_one_of(w: &Word, names: &[&str]) -> bool {
    [&w.unescaped, &w.program].iter().any(|form| {
        names.iter().any(|n| {
            form.strip_prefix(n)
                .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit() || c == '.'))
        })
    })
}

/// Whether a shell or interpreter at `cmd[i]` runs something the matcher
/// cannot read. Fail closed: it must name a file or module to run, and no
/// flag may carry inline code; a bare `--version` or `--help` is fine.
fn runs_hidden_code(cmd: &[Word], i: usize, code_letters: &[char]) -> bool {
    let args = &cmd[i + 1..];
    let only_info = !args.is_empty()
        && args.iter().all(|a| {
            matches!(
                a.unescaped.as_str(),
                "--version" | "-v" | "-V" | "--help" | "-h" | "/?"
            )
        });
    if only_info {
        return false;
    }
    let mut names_a_file = false;
    for a in args {
        let a = a.unescaped.as_str();
        if a == "-" || a == "--" {
            return true; // stdin, or "the rest is code"
        }
        if let Some(long) = a.strip_prefix("--") {
            if ["eval", "print", "command", "exec", "stdin", "input-type"]
                .iter()
                .any(|f| long.starts_with(f))
            {
                return true;
            }
            continue;
        }
        if let Some(cluster) = a.strip_prefix('-').or_else(|| a.strip_prefix('/')) {
            if cluster.chars().any(|c| code_letters.contains(&c)) || cluster == "k" {
                return true;
            }
            continue;
        }
        names_a_file = true;
        break;
    }
    !names_a_file
}

/// Whether a simple command hides what it runs: an evaluator, `env -S`, or a
/// shell or interpreter not given a file to run.
fn hides_command(cmd: &[Word]) -> bool {
    cmd.iter().enumerate().any(|(i, w)| {
        if is_one_of(w, EVALUATORS) {
            return true;
        }
        if w.is("env")
            && cmd[i + 1..].iter().any(|a| {
                a.unescaped.starts_with("-s")
                    || a.unescaped.starts_with("--split-string")
                    || a.unescaped.starts_with("-i") && a.unescaped.contains('s')
            })
        {
            return true;
        }
        if is_one_of(w, SHELLS) {
            return runs_hidden_code(cmd, i, SHELL_CODE_LETTERS);
        }
        if is_one_of(w, INTERPRETERS) {
            return runs_hidden_code(cmd, i, INTERPRETER_CODE_LETTERS);
        }
        false
    })
}

/// Why a project policy's `deny_commands` refuses `command`, if it does.
///
/// Each pattern is matched against every simple command: program names are
/// compared by file name (`/usr/bin/git`, `git.exe`), quotes and escape
/// characters do not count (`g\it pu"sh"`), and options or wrappers between
/// the pattern's words do not hide it (`sudo git -C dir push`). While any
/// pattern is set, commands the matcher cannot read are refused too:
/// variable expansion, `$(...)`, backticks, `%VAR%`, `eval`, `xargs`, a shell
/// given a command as text, an interpreter given inline code.
///
/// A guardrail against the agent's ordinary commands, not a sandbox: a
/// script file the agent writes can still run anything.
pub fn denied_by(command: &str, patterns: &[String]) -> Option<String> {
    let patterns: Vec<Vec<String>> = patterns
        .iter()
        .map(|p| {
            p.to_lowercase()
                .split_whitespace()
                .map(|w| program_name(&w.replace(['"', '\''], "")))
                .collect::<Vec<_>>()
        })
        .filter(|p| !p.is_empty())
        .collect();
    if patterns.is_empty() {
        return None;
    }
    let commands = simple_commands(command);
    for p in &patterns {
        if commands.iter().any(|c| runs(c, p)) {
            return Some(format!("`{}` is not allowed in this project", p.join(" ")));
        }
    }
    let opaque = command.contains('$') || command.contains('`') || command.contains('%');
    if opaque || commands.iter().any(|c| hides_command(c)) {
        return Some(
            "commands are restricted in this project, so commands Director cannot read \
             (variables, `$(...)`, backticks, `%VAR%`, `eval`, `xargs`, a shell given a command \
             as text, an interpreter given inline code) are refused; write the command out in \
             full or put it in a script file"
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
        // Paths, options and wrappers between the words do not hide it.
        assert!(hit("/usr/bin/git push"));
        assert!(hit("C:\\Program Files\\Git\\bin\\git.exe push"));
        assert!(hit("sudo env A=1 git -C repo -c x=y push origin"));
        assert!(hit("nohup timeout 5 git push"));
        // Shells and interpreters given code as text.
        assert!(opaque("bash -lc 'ls'"));
        assert!(opaque("cmd /c dir"));
        assert!(opaque("powershell -EncodedCommand ZQBjAGgAbwA="));
        assert!(opaque("pwsh -c ls"));
        assert!(opaque("python3 -c 'import os'"));
        assert!(opaque("/usr/bin/node -e 'x'"));
        assert!(opaque("echo push | xargs git"));
        // Ordinary use of the same programs is fine.
        assert_eq!(denied_by("python -m pytest -q", &deny), None);
        assert_eq!(denied_by("bash scripts/check.sh", &deny), None);
        assert_eq!(denied_by("node --version", &deny), None);
        assert_eq!(denied_by("git log --oneline", &deny), None);
        // Fail closed: a shell or interpreter must be given a file to run.
        assert!(opaque("echo Z2l0IHB1c2g= | base64 -d | sh"));
        assert!(opaque("bash"));
        assert!(opaque("bash -s < cmds.txt"));
        assert!(opaque("bash - "));
        assert!(opaque("perl -pe 1 f"));
        assert!(opaque("python3.12 -ce 'x'"));
        assert!(opaque("node --eval=1"));
        assert!(opaque("env -S\"gi t\""));
        assert!(opaque("busybox sh"));
        assert!(opaque("awk 'BEGIN{x}'"));
        assert!(opaque("powershell -ExecutionPolicy Bypass -Command x"));
        assert_eq!(denied_by("python3.12 -m pytest -q", &deny), None);
        assert_eq!(denied_by("python -V", &deny), None);
        assert_eq!(denied_by("sh ./configure", &deny), None);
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
