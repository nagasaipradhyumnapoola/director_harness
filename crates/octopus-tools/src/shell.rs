//! Shell command execution with timeout, output capture and secret scrubbing.

use std::{path::Path, process::Stdio, time::Duration};

use serde_json::Value;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

use crate::{Output, SecretEnv, ToolError, ToolLimits, Workspace, arg_opt_u64, arg_str};
use octopus_contracts::ToolStatus;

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

/// Whether a variable is named like a credential.
pub fn is_secret_env(name: &str) -> bool {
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
/// On Unix the process must have been started with `process_group(0)`: it is
/// its group that is killed, and without one nothing is.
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
    run_with(command, cwd, timeout, &[]).await
}

/// As [`run_shell`], for a command the user chose to check work with: it
/// gets the secrets, and its output comes back without their values.
pub async fn run_check(
    command: &str,
    cwd: &Path,
    timeout: Duration,
    secrets: &SecretEnv,
) -> std::io::Result<CommandOutput> {
    let mut r = run_with(command, cwd, timeout, secrets.vars()).await?;
    r.output = secrets.redact(&r.output);
    Ok(r)
}

/// As [`run_shell`], with these variables as well. They are no secrets.
pub async fn run_script(
    command: &str,
    cwd: &Path,
    timeout: Duration,
    vars: &[(String, String)],
) -> std::io::Result<CommandOutput> {
    run_with(command, cwd, timeout, vars).await
}

async fn run_with(
    command: &str,
    cwd: &Path,
    timeout: Duration,
    extra: &[(String, String)],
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
    cmd.envs(extra.iter().map(|(k, v)| (k, v)));
    let mut child = cmd.spawn()?;
    let pid = child.id();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();

    let collect = async {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let read_out = async {
            if let Some(s) = stdout.as_mut() {
                out = both_ends(s, KEPT_OF_EACH_END).await;
            }
        };
        let read_err = async {
            if let Some(s) = stderr.as_mut() {
                err = both_ends(s, KEPT_OF_EACH_END).await;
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

/// What is kept of the start and of the end of what a command prints. It is
/// far more than anybody is shown, and keeps a command that never stops
/// printing from filling the memory.
const KEPT_OF_EACH_END: usize = 4 * 1024 * 1024;

/// Reads to the end, and keeps `each` bytes of the start and of the end, cut
/// where a line ends: half a line can be half a secret, which nothing would
/// recognise and take out.
async fn both_ends(from: &mut (impl AsyncRead + Unpin), each: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let _ = from.take(each as u64).read_to_end(&mut out).await;
    let mut end = Vec::new();
    let mut piece = vec![0; 64 * 1024];
    let mut left_out = 0;
    while let Ok(n @ 1..) = from.read(&mut piece).await {
        // Dropped a whole `each` at a time, so little is moved.
        if end.len() + n > 2 * each {
            let over = end.len().saturating_sub(each);
            end.drain(..over);
            left_out += over;
        }
        end.extend_from_slice(&piece[..n]);
    }
    let over = end.len().saturating_sub(each);
    if left_out + over > 0 {
        let line = |b: &u8| *b == b'\n';
        let start = out.iter().rposition(line).map_or(0, |i| i + 1);
        let rest = end[over..].iter().position(line);
        let rest = rest.map_or(end.len(), |i| over + i + 1);
        left_out += rest + out.len() - start;
        out.truncate(start);
        end.drain(..rest);
        out.extend_from_slice(format!("[... {left_out} bytes left out ...]\n").as_bytes());
    }
    out.append(&mut end);
    out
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
            cmd.replace('<', " < ")
                .split(|c: char| c.is_whitespace() || c == '>')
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

/// Whether a would-be script names stdin or an already open file, in any
/// spelling: `.//dev/stdin`, `dev/fd/0` run from `/`, or a Windows device
/// such as `..\CON` (whose separators `unescaped` has dropped, so its file
/// name is checked in `program`).
/// A path the shell expands (`/d?v/stdin`, `~x`) or a URL / `data:` specifier
/// is not a script file Octopus can name, so it counts as one too.
fn is_stream(w: &Word) -> bool {
    let p = w.unescaped.as_str();
    p == "-"
        || ["dev/", "proc/", "fd/", "stdin", "://", "data:"]
            .iter()
            .any(|s| p.contains(s))
        || p.contains(['*', '?', '[', ']', '~'])
        || matches!(w.program.as_str(), "con" | "con:" | "conin$")
}

/// Options Python may get before its file or `-m module`. Words are
/// lowercased, so each must take no value and carry no code in either case
/// and in Python 2 (`-u`/`-U`, `-b`/`-B`, `-s`/`-S`, `-O`, `-OO`; not `-q`,
/// whose `-Q` took a value). Other interpreters get none: their
/// single-letter options overlap with ones that take values.
const SAFE_PYTHON_OPTIONS: &[&str] = &["-u", "-b", "-s", "-o", "-oo"];

/// Runtimes that take a subcommand (`deno eval`, `bun x`): only these
/// subcommands, followed by a file, are allowed.
const RUNTIME_SUBCOMMANDS: &[(&str, &[&str])] =
    &[("deno", &["run", "test"]), ("bun", &["run", "test"])];

/// Options PowerShell may get before `-File`.
const SAFE_POWERSHELL_OPTIONS: &[&str] = &["-noprofile", "-nop", "-noninteractive", "-nologo"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Runner {
    Shell,
    PowerShell,
    Interpreter,
}

/// Whether the shell or interpreter at `cmd[i]` runs something the matcher
/// cannot read. Fail closed: it must be given a script file (or, for an
/// interpreter, `-m module`) with nothing before it but options known to
/// take no value and carry no code; `--version` and `--help` alone are fine.
/// Anything else (an inline-code flag, an option whose value could be taken
/// for the script, stdin, a redirect) is refused.
fn runs_hidden_code(cmd: &[Word], i: usize, runner: Runner) -> bool {
    let args = &cmd[i + 1..];
    if args.iter().any(|a| a.unescaped.starts_with('<')) {
        return true; // input redirected into it: code from a file or here-string
    }
    if !args.is_empty()
        && args.iter().all(|a| {
            matches!(
                a.unescaped.as_str(),
                "--version" | "-v" | "--help" | "-h" | "/?"
            )
        })
    {
        return false;
    }
    let mut rest = args.iter();
    match runner {
        Runner::Shell => !rest.next().is_some_and(|first| {
            let f = first.unescaped.as_str();
            !f.starts_with('-') && !f.starts_with('+') && !is_stream(first)
        }),
        Runner::PowerShell => {
            let mut next = rest.next();
            while next.is_some_and(|a| SAFE_POWERSHELL_OPTIONS.contains(&a.unescaped.as_str())) {
                next = rest.next();
            }
            let script = next
                .filter(|a| matches!(a.unescaped.as_str(), "-file" | "-f"))
                .and_then(|_| rest.next());
            !script.is_some_and(|p| p.unescaped.ends_with(".ps1") && !is_stream(p))
        }
        Runner::Interpreter => {
            let python = is_one_of(&cmd[i], &["python", "py", "pypy"]);
            if let Some((_, allowed)) = RUNTIME_SUBCOMMANDS
                .iter()
                .find(|(n, _)| is_one_of(&cmd[i], &[n]))
            {
                let sub = rest.next().map(|w| w.unescaped.as_str());
                if !sub.is_some_and(|s| allowed.contains(&s)) {
                    return true; // eval, repl, x, a bare file: fail closed
                }
                if rest.clone().next().is_none() {
                    return false; // `bun test`, `deno run` from config
                }
            }
            for w in rest.by_ref() {
                let a = w.unescaped.as_str();
                if python && a == "-m" {
                    return false; // the next word is a module name
                }
                if python && SAFE_PYTHON_OPTIONS.contains(&a) {
                    continue;
                }
                return a.starts_with('-') || a.starts_with('/') && a.len() <= 3 || is_stream(w);
            }
            true // nothing to run but stdin
        }
    }
}

/// Whether a simple command hides what it runs: an evaluator, `env` with an
/// option (`-S` splits a string into a command), an awk, `cmd`, or a shell or
/// interpreter not given a file to run.
fn hides_command(cmd: &[Word]) -> bool {
    cmd.iter().enumerate().any(|(i, w)| {
        if is_one_of(w, EVALUATORS) || w.program.ends_with("awk") {
            return true;
        }
        if w.is("env") && cmd[i + 1..].iter().any(|a| a.unescaped.starts_with('-')) {
            return true;
        }
        if w.is("cmd") {
            // cmd.exe runs only commands given as text (/c, /k) or stdin.
            return true;
        }
        if is_one_of(w, &["powershell", "pwsh"]) {
            return runs_hidden_code(cmd, i, Runner::PowerShell);
        }
        if is_one_of(w, SHELLS) {
            return runs_hidden_code(cmd, i, Runner::Shell);
        }
        if is_one_of(w, INTERPRETERS) {
            return runs_hidden_code(cmd, i, Runner::Interpreter);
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
    // `{`/`}` too: brace expansion (`/d{e,}v/stdin`) rewrites words.
    let opaque = command.contains(['$', '`', '%', '{', '}']);
    if opaque || commands.iter().any(|c| hides_command(c)) {
        return Some(
            "commands are restricted in this project, so commands Octopus cannot read \
             (variables, `$(...)`, backticks, `%VAR%`, braces, `eval`, `xargs`, a shell given a command \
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
        // An option's value is never taken for the script.
        assert!(opaque("echo x | bash -o posix"));
        assert!(opaque("bash --rcfile evil.sh"));
        assert!(opaque("python -X importtime"));
        // Stdin in disguise, and redirects into a shell.
        assert!(opaque("bash /dev/stdin"));
        assert!(opaque("python /proc/self/fd/0"));
        assert!(opaque("bash < cmds.txt"));
        assert!(opaque("bash <<< x"));
        // env with any option; PowerShell only with -File script.ps1.
        assert!(opaque("env -vS x"));
        assert!(opaque("env --split-str=x"));
        assert!(opaque("powershell \"x\""));
        assert!(opaque("pwsh -NoProfile x"));
        assert_eq!(
            denied_by("pwsh -NoProfile -File scripts/check.ps1", &deny),
            None
        );
        // cmd always; every awk.
        assert!(opaque("cmd script.bat"));
        assert!(opaque("mawk x"));
        assert!(opaque("nawk x"));
        assert_eq!(denied_by("python -u -m pytest", &deny), None);
        assert!(opaque("cmd"));
        assert!(opaque("python -W x -i"));
        assert!(opaque("python -X x -i"));
        assert!(opaque("php -B code -R x f"));
        assert!(opaque("perl -i -e x"));
        assert!(opaque("bash .//dev/stdin"));
        assert!(opaque("python ./dev/fd/0"));
        assert!(opaque("bash ..\\..\\CON"));
        assert!(opaque("bash /dev/stdin"));
        assert!(opaque("bash /d?v/stdin"));
        assert!(opaque("bash /*/stdin"));
        assert!(opaque("deno eval x"));
        assert!(opaque("deno1.40 eval x"));
        assert!(opaque("bash /d{e,}v/stdin"));
        assert!(opaque("bun x pkg"));
        assert!(opaque("deno run https://example.com/x.ts"));
        assert!(opaque("python -q"));
        assert_eq!(denied_by("bun test", &deny), None);
        assert_eq!(denied_by("deno run scripts/build.ts", &deny), None);
        assert_eq!(denied_by("bash scripts/check.sh > /dev/null", &deny), None);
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
    async fn of_endless_output_the_start_and_the_end_are_kept() {
        let text: String = (0..1000).map(|n| format!("line {n}\n")).collect();
        let of = |each| {
            let text = &text;
            async move {
                let kept = both_ends(&mut text.as_bytes(), each).await;
                String::from_utf8(kept).expect("text")
            }
        };
        // What fits is as it was, also where the two ends just meet.
        assert_eq!(of(text.len()).await, text);
        assert_eq!(of(text.len().div_ceil(2)).await, text);
        let short = of(100).await;
        assert!(short.starts_with("line 0\nline 1\n"), "{short}");
        assert!(short.ends_with("line 998\nline 999\n"), "{short}");
        // Whole lines only, and what is missing is said to the byte.
        let gap = short.lines().find(|l| !l.starts_with("line")).expect("gap");
        let left: usize = gap
            .split(' ')
            .nth(1)
            .and_then(|n| n.parse().ok())
            .expect("n");
        assert_eq!(short.len() - gap.len() - 1 + left, text.len(), "{short}");
        assert!(
            short.len() < 300
                && short
                    .lines()
                    .all(|l| l == gap || text.contains(&format!("{l}\n")))
        );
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
