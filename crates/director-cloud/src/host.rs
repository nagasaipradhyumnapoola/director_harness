//! Other machines as hosts (spec §67, §79, §155): a Linux or macOS machine
//! over SSH, or a WSL distribution on this one. Director installs its own
//! binary there, starts the headless runtime, and reads files, runs
//! commands and opens previews.
//!
//! SSH goes through the system `ssh`, so the user's aliases, keys, agent,
//! hardware keys and jump hosts work as they do in a terminal. An unknown
//! or changed host key is an error here: what Director sends next can
//! include the project's key, so the first contact is the user's to confirm,
//! by signing in ([`crate::signin`]). The user's SSH agent is never forwarded, since commands a model
//! chose run on the other side.
//!
//! Nothing secret is put on a command line, where other users of the
//! machine could read it: secrets travel on standard input and are kept in
//! a file only the owner can read.

use director_contracts::managed::{self, Ability};
use std::{
    io::IsTerminal as _,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("{0}")]
    Invalid(String),
    #[error("cannot reach {host}: {why}")]
    Unreachable { host: String, why: String },
    #[error(
        "this computer does not know the host key of {host}. Sign in to compare its fingerprint \
         with the machine's own: on its card in the app, or with `director host sign-in {host}`"
    )]
    UnknownHostKey { host: String },
    #[error(
        "the host key of {target} has changed. Someone may be between you and it; find out why \
         before removing the old key from known_hosts"
    )]
    ChangedHostKey { target: String },
    #[error("on {host}: {why} (exit code {code})")]
    Failed {
        host: String,
        code: i32,
        why: String,
    },
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// How a host is reached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reach {
    Ssh {
        /// `user@host`, or an alias from the user's SSH configuration.
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<u16>,
        /// A private key to use instead of the user's own choice: machines
        /// Director provisioned have one each.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        identity: Option<PathBuf>,
        /// The host keys to accept instead of the user's `known_hosts`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        known_hosts: Option<PathBuf>,
        /// It runs Windows, whose SSH server starts no POSIX shell.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        windows: bool,
    },
    Wsl {
        distro: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    pub name: String,
    #[serde(flatten)]
    pub reach: Reach,
}

/// What a host is, as [`Host::probe`] found it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Probe {
    /// `Linux` or `Darwin`.
    pub os: String,
    /// `x86_64`, `aarch64`, ...
    pub arch: String,
    pub user: String,
    pub home: String,
    pub cpus: u32,
    pub memory_mb: u64,
    pub disk_free_mb: u64,
    /// Development tools found on PATH.
    pub tools: Vec<String>,
    /// SHA-256 of the installed `director`, when there is one.
    pub director: Option<String>,
    /// A systemd user session is available, so the runtime can start at
    /// boot and restart after a failure.
    pub systemd: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteFile {
    pub name: String,
    /// `file`, `dir`, `link` or `other`.
    pub kind: String,
    pub size: u64,
    /// What git says about it, when that was asked and is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<director_tools::GitState>,
}

impl director_tools::project_files::Named for RemoteFile {
    fn name(&self) -> &str {
        &self.name
    }
    fn is_dir(&self) -> bool {
        self.kind == "dir"
    }
}

/// A TCP port something listens on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Port {
    pub address: String,
    pub port: u16,
}

/// Lists listening TCP sockets, one a line, the local address fourth.
/// macOS's `netstat` has no `-l` or `-t`: all TCP sockets, kept when the
/// state (sixth) is LISTEN. That of Windows says the state in the user's
/// language: one that listens has no port at the other end. It comes first,
/// as an `ss` there is somebody's own program.
pub const LISTENING: &str = "if command -v cygpath >/dev/null 2>&1; then \
netstat.exe -ano </dev/null | awk '$1 == \"TCP\" && $3 ~ /:0$/ {print 0, 0, 0, $2}'; \
elif command -v ss >/dev/null 2>&1; then ss -ltnH; \
elif [ \"$(uname)\" = Darwin ]; then netstat -anp tcp | awk '$6 == \"LISTEN\"'; \
else netstat -ltn 2>/dev/null | tail -n +3; fi";

/// What [`LISTENING`] printed: `ss` and `netstat` both put the local
/// address fourth, as `127.0.0.1:8080` or, on macOS, `127.0.0.1.8080`.
pub fn listening(text: &str) -> Vec<Port> {
    let mut v: Vec<Port> = text
        .lines()
        .filter_map(|l| {
            let local = l.split_whitespace().nth(3)?;
            [':', '.'].iter().find_map(|sep| {
                let (address, port) = local.rsplit_once(*sep)?;
                Some(Port {
                    address: address.to_owned(),
                    port: port.parse().ok()?,
                })
            })
        })
        .collect();
    v.sort_by(|a, b| (a.port, &a.address).cmp(&(b.port, &b.address)));
    v.dedup();
    v
}

/// What a command on a host gave back.
#[derive(Debug, Clone, Default)]
pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// Where Director keeps its binary on a host, under the user's home.
const BIN: &str = ".director/bin/director";
const BIN_WINDOWS: &str = ".director/bin/director.exe";
/// Runtimes on a host: one folder per project copy, with its settings,
/// secrets, log and process id.
const RUNTIMES: &str = ".director/runtimes";
/// Tools a probe looks for.
const TOOLS: &str =
    "git docker node npm python3 uv cargo go java gcc make tmux claude codex gemini";

pub(crate) fn ssh_program() -> String {
    std::env::var("DIRECTOR_SSH")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "ssh".to_owned())
}

/// The most that `cmd`, which the SSH server of Windows starts, takes in
/// one line.
const LONGEST_LINE: usize = 8000;
const UNPACK: &str =
    "git -c alias.d=!/usr/bin/perl.ex[e] d -MMIME::Base64 -e exec+decode_base64+shift ";

/// Goes before each script on a Windows machine. The scripts run in the
/// shell that Git for Windows brings; this gives it what differs there: the
/// paths that Windows programs understand, arguments and variables passed on
/// as they are, and the programs of Windows itself.
const ON_WINDOWS: &str = r#"
unset GIT_PREFIX GIT_EXEC_PATH GIT_CONFIG_PARAMETERS
export MSYS_NO_PATHCONV=1 MSYS2_ENV_CONV_EXCL='*'
HOME=$(cygpath -m "$HOME") TMP=$(cygpath -m "${TMP:-/tmp}")
TEMP=$TMP
export HOME TMP TEMP
windows=1
pwd() { command pwd -W; }
ps() {
  q='Get-CimInstance Win32_Process'
  while [ $# -gt 0 ]; do
    [ "$1" != -p ] || q="$q -Filter 'ProcessId=$(($2))'"
    shift
  done
  powershell.exe -NoProfile -NonInteractive -Command "$q | ForEach-Object CommandLine" </dev/null | tr -d '"\r' | tr '\\' /
}
kill() {
  for p; do :; done
  taskkill.exe /T /F /PID "$p" >/dev/null 2>&1
}
cd || exit 1
"#;

/// The line that runs `script` on a Windows machine. Its SSH server hands
/// it to `cmd` or PowerShell, whichever the owner chose. Git is on the PATH
/// there, and an alias of it that begins with `!` runs in its shell, which
/// starts the Perl that Git brings. Its path is a pattern, as Git starts by
/// itself what needs no shell, and does not know the shell's folders. The
/// line needs no quotes: with a terminal, the server loses them on the way
/// to PowerShell. Packed as base64, nothing in the script means anything to
/// anyone, and the standard input stays free. PowerShell passes on only
/// whether a command failed, not its exit code.
fn windows_line(script: &str, args: &[&str]) -> Result<String, HostError> {
    use base64::Engine as _;
    let mut all = ON_WINDOWS.to_owned();
    if !args.is_empty() {
        all.push_str("set --");
        for a in args {
            all.push(' ');
            all.push_str(&quote(a));
        }
        all.push('\n');
    }
    all.push_str(script);
    let packed = base64::engine::general_purpose::STANDARD.encode(all);
    let line = format!("{UNPACK}{packed}");
    if line.len() > LONGEST_LINE {
        return Err(HostError::Invalid(
            "that is longer than a Windows machine takes over SSH; put it in a file there".into(),
        ));
    }
    Ok(line)
}

/// Lists the folder `$1`. NUL between fields: names may hold anything else.
const LIST: &str = r#"
cd -- "$1" || exit 1
if [ -n "${windows:-}" ]; then
  find . -mindepth 1 -maxdepth 1 \( -type f -printf 'file\0%s\0%f\0' \
    -o -type d -printf 'dir\0000\0%f\0' -o -type l -printf 'link\0000\0%f\0' \
    -o -printf 'other\0000\0%f\0' \)
  exit 0
fi
for f in .* *; do
  [ "$f" = . ] || [ "$f" = .. ] && continue
  if [ -L "$f" ]; then k=link; s=0
  elif [ -d "$f" ]; then k=dir; s=0
  elif [ -f "$f" ]; then k=file; s=$(stat -c %s -- "$f" 2>/dev/null || stat -f %z -- "$f")
  elif [ -e "$f" ]; then k=other; s=0
  else continue; fi
  printf '%s\0%s\0%s\0' "$k" "$s" "$f"
done
"#;

/// Prints the file `$1` unless it is larger than `$2`.
const READ: &str = r#"
[ -f "$1" ] || { echo "$1 is not a file" >&2; exit 1; }
n=$(wc -c < "$1")
[ "$n" -le "$2" ] || { echo "$1 is larger than $2 bytes" >&2; exit 1; }
cat -- "$1"
"#;

/// Writes `$2` bytes of input to the file `$1`, which keeps its mode.
/// Refuses one that exists when `$3` is `new`.
const WRITE: &str = r#"
set -eu
[ ! -d "$1" ] || { echo "$1 is a folder" >&2; exit 1; }
[ "$3" != new ] || [ ! -e "$1" ] || { echo "$1 already exists" >&2; exit 1; }
d=$(dirname -- "$1")
mkdir -p -- "$d"
# A new file with a name nobody can guess: a link waiting under a known one
# would lead the upload somewhere else.
t=$(mktemp "$d/.director-upload.XXXXXXXXXX")
trap 'rm -f -- "$t"' EXIT
if [ -f "$1" ]; then cp -p -- "$1" "$t"
else chmod "$(printf %o $((0666 & ~$(umask))))" "$t"; fi
cat > "$t"
[ "$(wc -c < "$t")" -eq "$2" ] || { echo "the upload was cut short" >&2; exit 1; }
mv -f -- "$t" "$1"
d=$(cd -- "$d" && pwd)
printf '%s' "${d%/}/$(basename -- "$1")"
"#;

/// Goes before one of the above to keep it inside the folder `$1`: turns
/// `$1` and the path `$2` in it into one absolute path. It is checked on the
/// host, with links followed, because only the host knows where they lead.
const INSIDE: &str = r#"
no() { echo "there is no folder $1" >&2; exit 1; }
root=$(cd -P -- "$1" 2>/dev/null && pwd -P) || no "$1"
out() { echo "$1 is outside the project's folder" >&2; exit 1; }
# Windows takes a backslash for a slash, and what follows a colon for a part
# of the file that nothing shows.
odd() { [ -n "${windows:-}" ] && case "$1" in *[\\:]*) return 0 ;; esac; return 1; }
case "/$2/" in */../*) out "$2" ;; esac
! odd "$2" || out "$2"
within() { case "$2/" in "${root%/}"/*) ;; *) out "$1" ;; esac; }
"#;
const INSIDE_FOLDER: &str = r#"
p=$(cd -P -- "$root/$2" 2>/dev/null && pwd -P) || no "$2"
within "$2" "$p"
shift 2; set -- "$p" "$@"
"#;
const INSIDE_FILE: &str = r#"
p=$(cd -P -- "$(dirname -- "$root/$2")" 2>/dev/null && pwd -P) || no "$(dirname -- "$2")"
within "$2" "$p"
p="$p/$(basename -- "$2")"
[ ! -L "$p" ] || { echo "$2 is a link" >&2; exit 1; }
shift 2; set -- "$p" "$@"
"#;

/// As [`INSIDE_FILE`], making the folders the file is in where they are not
/// there yet. The deepest one that is there must be inside; the rest are new.
const INSIDE_NEW_FILE: &str = r#"
a=$(dirname -- "$2")
while [ "$a" != . ] && [ "$a" != / ] && [ ! -e "$root/$a" ] && [ ! -L "$root/$a" ]; do
  a=$(dirname -- "$a")
done
q=$(cd -P -- "$root/$a" 2>/dev/null && pwd -P) || no "$a"
within "$2" "$q"
mkdir -p -- "$root/$(dirname -- "$2")" 2>/dev/null || { echo "$(dirname -- "$2") is not a folder" >&2; exit 1; }
"#;

/// As [`INSIDE_FILE`], for an entry that is moved or removed: a link is
/// itself the entry, and is not followed. Never the folder itself.
const INSIDE_ENTRY: &str = r#"
p=$(cd -P -- "$(dirname -- "$root/$2")" 2>/dev/null && pwd -P) || no "$(dirname -- "$2")"
within "$2" "$p"
b=$(basename -- "$2")
case "$b" in .|..|"") out "$2" ;; esac
p="$p/$b"
[ "$p" != "$root" ] || out "$2"
shift 2; set -- "$p" "$@"
"#;

/// Paths of the files in the folder `$1`, NUL after each: those git would
/// not ignore, or all but `.git` where there is no repository. Links are not
/// followed.
const NAMES: &str = r#"
cd -- "$1" || exit 1
if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  git ls-files -co --exclude-standard -z
else
  find . -name .git -prune -o \( -type f -o -type l \) -exec printf '%s\0' {} +
fi
"#;

/// Lines in the folder `$1` that hold `$2`, ignoring case: the path, NUL,
/// then the line number and the line. `$3` is `F` for a text, and `P` for a
/// pattern, which a grep without Perl's takes as its own kind.
const TEXT: &str = r#"
cd -- "$1" || exit 1
if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  g() { git grep -I -n -i "-$1" -z --untracked -e "$2" -- . 2>/dev/null; }
else
  g() { grep -r -n -I -i "-$1" --null --exclude-dir=.git -e "$2" . 2>/dev/null; }
fi
{ g "$3" "$2" || { [ "$?" -gt 1 ] && [ "$3" = P ] && g E "$2"; }; } | head -n 400 | head -c 4000000
exit 0
"#;

/// What git says about the folder `$1`, as `director_tools::git_status`
/// asks it here: a marker, where the folder is in its repository, then the
/// status. Nothing where git could run a program the repository names.
const GIT_STATUS: &str = r#"
cd -- "$1" || exit 0
export GIT_OPTIONAL_LOCKS=0 GIT_TERMINAL_PROMPT=0
e=$(git config --system --get core.autocrlf 2>/dev/null)
export GIT_CONFIG_NOSYSTEM=1
o=$(git config --get core.autocrlf 2>/dev/null)
e=${o:-${e:-false}}
g() { git -c core.fsmonitor=false -c core.untrackedCache=false -c core.autocrlf="$e" "$@"; }
p=$(g rev-parse --show-prefix 2>/dev/null) || exit 0
c=$(g config --show-scope --name-only --get-regexp '^filter\.' 2>/dev/null)
r=$?
[ "$r" -eq 0 ] || { [ "$r" -eq 1 ] && [ -z "$c" ]; } || exit 0
printf '%s\n' "$c" | grep -Eq '^(local|worktree)[[:space:]]' && exit 0
printf 'director-git\0%s\0' "$p"
g status --porcelain=v1 -z --untracked-files=normal --ignored=matching 2>/dev/null
exit 0
"#;

/// Moves the entry `$1` to `$2`, a path in the project that is not there.
const RENAME: &str = r#"
case "/$2/" in */../*) out "$2" ;; esac
! odd "$2" || out "$2"
d=$(cd -P -- "$(dirname -- "$root/$2")" 2>/dev/null && pwd -P) || no "$(dirname -- "$2")"
within "$2" "$d"
b=$(basename -- "$2")
case "$b" in .|..|"") out "$2" ;; esac
{ [ -e "$1" ] || [ -L "$1" ]; } || { echo "there is nothing called $(basename -- "$1")" >&2; exit 1; }
{ [ -e "$d/$b" ] || [ -L "$d/$b" ]; } && { echo "$2 already exists" >&2; exit 1; }
mv -- "$1" "$d/$b"
"#;

/// Removes the entry `$1`; a folder with all in it only when `$2` is `all`.
const REMOVE: &str = r#"
{ [ -e "$1" ] || [ -L "$1" ]; } || { echo "there is nothing called $(basename -- "$1")" >&2; exit 1; }
if [ -d "$1" ] && [ ! -L "$1" ] && [ "$2" != all ]; then
  echo "$(basename -- "$1") is a folder" >&2; exit 1
fi
rm -rf -- "$1"
"#;

/// `s` as one word for a POSIX shell.
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `vars` as a file a POSIX shell reads with `.`; a value may have several
/// lines, as keys do.
fn assignments(vars: &[(String, String)]) -> Result<String, HostError> {
    let mut text = String::new();
    for (k, v) in vars {
        if !valid_env(k) {
            return Err(HostError::Invalid(format!("{k:?} is not a variable name")));
        }
        if v.contains('\0') {
            return Err(HostError::Invalid(format!("{k} holds a null character")));
        }
        text.push_str(&format!("{k}={}\n", quote(v)));
    }
    Ok(text)
}

/// A name for a host, a runtime or a machine: it becomes part of file and
/// unit names.
pub fn valid_name(n: &str) -> bool {
    (1..=40).contains(&n.len())
        && n.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !n.starts_with('-')
        && !n.ends_with('-')
}

/// A name an environment file may set.
pub fn valid_env(n: &str) -> bool {
    !n.is_empty()
        && !n.starts_with(|c: char| c.is_ascii_digit())
        && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

impl Host {
    pub fn new(name: &str, reach: Reach) -> Result<Self, HostError> {
        let h = Self {
            name: name.to_owned(),
            reach,
        };
        h.check()?;
        Ok(h)
    }

    /// Refuses what could be read as an option of `ssh` or `wsl.exe`. A
    /// record read from disk is checked again before each use.
    pub(crate) fn check(&self) -> Result<(), HostError> {
        managed::check(Ability::Hosts).map_err(HostError::Invalid)?;
        let bad = |why: String| Err(HostError::Invalid(why));
        if !valid_name(&self.name) {
            return bad(format!(
                "{:?} is not a host name: use lowercase letters, digits and -",
                self.name
            ));
        }
        match &self.reach {
            Reach::Ssh { target, .. } => {
                let ok = !target.is_empty()
                    && !target.starts_with('-')
                    && target.bytes().all(|b| {
                        b.is_ascii_alphanumeric()
                            || matches!(b, b'.' | b'_' | b'@' | b'-' | b':' | b'[' | b']' | b'%')
                    });
                if !ok {
                    return bad(format!("{target:?} is not user@host or an SSH alias"));
                }
            }
            Reach::Wsl { distro } => {
                let ok = !distro.is_empty()
                    && !distro.starts_with('-')
                    && distro
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
                if !ok {
                    return bad(format!("{distro:?} is not a WSL distribution"));
                }
            }
        }
        Ok(())
    }

    /// A Windows machine with an SSH server. WSL on one is not.
    pub fn is_windows(&self) -> bool {
        matches!(self.reach, Reach::Ssh { windows: true, .. })
    }

    fn bin(&self) -> &'static str {
        if self.is_windows() { BIN_WINDOWS } else { BIN }
    }

    /// How the host is reached, for people.
    pub fn describe(&self) -> String {
        match &self.reach {
            Reach::Ssh {
                target,
                port: Some(p),
                ..
            } => format!("ssh {target} (port {p})"),
            Reach::Ssh { target, .. } => format!("ssh {target}"),
            Reach::Wsl { distro } => format!("WSL {distro}"),
        }
    }

    /// `unknown` is what `ssh` does with a host key it does not know.
    pub(crate) fn ssh_options(&self, unknown: &str) -> Vec<String> {
        let Reach::Ssh {
            port,
            identity,
            known_hosts,
            ..
        } = &self.reach
        else {
            return Vec::new();
        };
        // Set here so a permissive user setting cannot turn it off.
        let mut a = vec![format!("-oStrictHostKeyChecking={unknown}")];
        let more = [
            "-oConnectTimeout=15",
            "-oServerAliveInterval=15",
            "-oServerAliveCountMax=3",
            // No agent and no display for what runs over there.
            "-a",
            "-x",
        ];
        a.extend(more.map(str::to_owned));
        if let Some(p) = port {
            a.extend(["-p".to_owned(), p.to_string()]);
        }
        if let Some(i) = identity {
            a.extend([
                "-i".to_owned(),
                i.display().to_string(),
                "-oIdentitiesOnly=yes".to_owned(),
            ]);
        }
        if let Some(k) = known_hosts {
            a.push(format!("-oUserKnownHostsFile={}", one_word(k)));
        }
        a
    }

    /// The local command that runs `script` with `args` in a POSIX shell on
    /// the host. `terminal` leaves prompts to the user, and asks for a
    /// terminal there when there is one here; otherwise a prompt is an error.
    fn command(
        &self,
        script: &str,
        args: &[&str],
        terminal: bool,
    ) -> Result<tokio::process::Command, HostError> {
        self.check()?;
        Ok(match &self.reach {
            Reach::Ssh { target, .. } => {
                let mut c = tokio::process::Command::new(ssh_program());
                c.args(self.ssh_options("yes"));
                if terminal {
                    self.known(&mut c)?;
                    // One that nobody looks at would only change what a
                    // command prints, and Windows loses its exit code.
                    let here = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
                    c.arg(if here { "-t" } else { "-T" });
                } else {
                    c.args(["-T", "-oClearAllForwardings=yes"]);
                    self.unattended(&mut c)?;
                }
                // ssh joins its arguments with spaces and hands them to the
                // user's login shell, so every word is quoted here.
                let line = if self.is_windows() {
                    windows_line(script, args)?
                } else {
                    let mut line = format!("sh -c {} sh", quote(script));
                    for a in args {
                        line.push(' ');
                        line.push_str(&quote(a));
                    }
                    line
                };
                c.arg("--").arg(target).arg(line);
                c
            }
            Reach::Wsl { distro } => {
                let mut c = tokio::process::Command::new("wsl.exe");
                // `--exec` starts the program without a shell in between,
                // so the arguments arrive as given.
                c.env("WSL_UTF8", "1")
                    .args([
                        "-d", distro, "--cd", "~", "--exec", "sh", "-c", script, "sh",
                    ])
                    .args(args);
                c
            }
        })
    }

    /// Runs `script` (POSIX sh) with `args` on the host, with `stdin` as its
    /// input, and returns whatever it ended with. An error means the host
    /// was not reached.
    pub async fn run(
        &self,
        script: &str,
        args: &[&str],
        stdin: &[u8],
        limit: Duration,
    ) -> Result<Output, HostError> {
        let mut cmd = self.command(script, args, false)?;
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| self.lost(&e))?;
        let (mut i, mut o, mut e) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let mut out = Output::default();
        let mut err = Vec::new();
        let talk = async {
            // All three at once: a command that answers before it has read
            // its input must not block either side.
            let feed = async {
                if let Some(mut s) = i.take() {
                    // A command that stops reading early is not a failure.
                    let _ = s.write_all(stdin).await;
                    let _ = s.shutdown().await;
                }
            };
            let read_out = async {
                if let Some(s) = o.as_mut() {
                    let _ = s.read_to_end(&mut out.stdout).await;
                }
            };
            let read_err = async {
                if let Some(s) = e.as_mut() {
                    let _ = s.read_to_end(&mut err).await;
                }
            };
            tokio::join!(feed, read_out, read_err);
            child.wait().await
        };
        let status =
            tokio::time::timeout(limit, talk)
                .await
                .map_err(|_| HostError::Unreachable {
                    host: self.name.clone(),
                    why: format!("no answer within {} s", limit.as_secs()),
                })??;
        out.code = status.code().unwrap_or(-1);
        out.stderr = String::from_utf8_lossy(&err).trim().to_owned();
        self.transport_error(&out)?;
        Ok(out)
    }

    pub(crate) fn lost(&self, e: &std::io::Error) -> HostError {
        HostError::Unreachable {
            host: self.name.clone(),
            why: match &self.reach {
                Reach::Ssh { .. } => format!("cannot start {}: {e}", ssh_program()),
                Reach::Wsl { .. } => format!("cannot start wsl.exe: {e}"),
            },
        }
    }

    /// Why the host's key was not accepted, when that is what `ssh` said.
    pub(crate) fn refusal(&self, stderr: &str) -> Option<HostError> {
        let Reach::Ssh { target, .. } = &self.reach else {
            return None;
        };
        if stderr.contains("IDENTIFICATION HAS CHANGED") {
            let target = target.clone();
            return Some(HostError::ChangedHostKey { target });
        }
        // It goes on without the key, and then says only that nobody was let in.
        if stderr.contains("are too open") {
            return Some(HostError::Unreachable {
                host: self.name.clone(),
                why: "ssh does not use the key, because other accounts of this computer can read \
                      its file. Let only your own account read it"
                    .into(),
            });
        }
        (stderr.contains("Host key verification failed") || stderr.contains("host key is known"))
            .then(|| HostError::UnknownHostKey {
                host: self.name.clone(),
            })
    }

    /// Tells a failure to reach the host from a failure of the command.
    fn transport_error(&self, out: &Output) -> Result<(), HostError> {
        match &self.reach {
            Reach::Ssh { .. } if out.code == 255 => {
                if let Some(e) = self.refusal(&out.stderr) {
                    return Err(e);
                }
                let why = out.stderr.lines().last().unwrap_or("ssh failed");
                let mut why = why.trim_end_matches('.').to_owned();
                if out.stderr.contains("Permission denied") {
                    why.push_str(&format!(
                        ". If ssh has to ask you something, sign in first: on the machine's card \
                         in the app, or with `director host sign-in {}`. A key in ssh-agent works \
                         too",
                        self.name
                    ));
                }
                Err(HostError::Unreachable {
                    host: self.name.clone(),
                    why,
                })
            }
            // wsl.exe reports its own failures as -1, on standard output.
            Reach::Wsl { .. } if out.code == -1 => Err(HostError::Unreachable {
                host: self.name.clone(),
                why: String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .next()
                    .unwrap_or("WSL could not start the distribution")
                    .trim()
                    .to_owned(),
            }),
            _ => Ok(()),
        }
    }

    /// [`Host::run`], where any exit code but 0 is an error.
    pub async fn ok(
        &self,
        script: &str,
        args: &[&str],
        stdin: &[u8],
        limit: Duration,
    ) -> Result<Vec<u8>, HostError> {
        let out = self.run(script, args, stdin, limit).await?;
        if out.code != 0 {
            let why = if out.stderr.is_empty() {
                String::from_utf8_lossy(&out.stdout).trim().to_owned()
            } else {
                out.stderr
            };
            return Err(HostError::Failed {
                host: self.name.clone(),
                code: out.code,
                why,
            });
        }
        Ok(out.stdout)
    }

    /// Puts variables on the host for the next [`Self::terminal`], which
    /// deletes them as it starts. They arrive on standard input: an
    /// argument could be read by everybody on either side. `None` when
    /// there are none.
    pub async fn lend(&self, vars: &[(String, String)]) -> Result<Option<String>, HostError> {
        // One that was never picked up is gone with the next.
        const SCRIPT: &str = r#"
set -eu
umask 077
d="$HOME/.director/lent"
mkdir -p "$d"
find "$d" -type f -mmin +10 -exec rm -f {} + 2>/dev/null || true
f=$(mktemp "$d/XXXXXXXXXX")
cat > "$f"
printf '%s' "$f"
"#;
        if vars.is_empty() {
            return Ok(None);
        }
        let text = assignments(vars)?;
        let out = self
            .ok(SCRIPT, &[], text.as_bytes(), Duration::from_secs(60))
            .await?;
        Ok(Some(String::from_utf8_lossy(&out).into_owned()))
    }

    /// A command on the host that uses this terminal: a shell, or an agent's
    /// own interface. `lent` is what [`Self::lend`] returned, and `mark`
    /// the id of the terminal here, by which [`Self::load`] knows what runs
    /// in it.
    pub fn terminal(
        &self,
        dir: Option<&str>,
        argv: &[String],
        lent: Option<&str>,
        memory: Option<u64>,
        mark: Option<&str>,
    ) -> Result<tokio::process::Command, HostError> {
        // A memory limit is a systemd scope of the user's: the kernel holds
        // what runs in it to the limit. Where that cannot be had, or the
        // scope has no limit after all, nothing runs.
        const SCRIPT: &str = r#"
[ -z "$1" ] || cd -- "$1" || exit 1
if [ -n "$2" ]; then
  [ -r "$2" ] || { echo "the secrets for this terminal are gone; open it again" >&2; exit 1; }
  set -a; . "$2"; set +a
  rm -f -- "$2"
fi
m=$3 k=$4
[ -z "$k" ] || export DIRECTOR_TERMINAL="$k"
shift 4
[ $# -gt 0 ] || [ -z "$windows" ] || set -- powershell.exe -NoLogo
[ $# -gt 0 ] || set -- "${SHELL:-/bin/sh}" -l
if [ -n "${windows:-}" ] && [ -z "$m" ]; then
  # Nobody can ask a program there for its variables, so the number of this
  # shell, which all that runs here comes from, is kept under the mark.
  case "$k" in *[!0-9a-zA-Z-]*) k= ;; esac
  f="$HOME/.director/terminals/$k"
  [ -z "$k" ] || { mkdir -p "${f%/*}"; cat /proc/$$/winpid > "$f"; }
  "$@"; c=$?
  [ -z "$k" ] || rm -f "$f"
  exit $c
fi
[ -n "$m" ] || exec "$@"
cannot() { echo "this machine cannot limit a terminal's memory: $1" >&2; exit 1; }
command -v systemd-run >/dev/null 2>&1 || cannot "it has no systemd-run"
scope() { systemd-run --user --scope --quiet -p MemoryMax="$m" -p MemorySwapMax=0 -- "$@"; }
got=$(scope sh -c 'cat "/sys/fs/cgroup$(sed -n "s/^0:://p" /proc/self/cgroup)/memory.max"' 2>&1) ||
  cannot "$got"
[ "$got" = "$m" ] || cannot "its memory limit did not hold ($got)"
exec systemd-run --user --scope --quiet -p MemoryMax="$m" -p MemorySwapMax=0 -- "$@"
"#;
        let memory = memory.map(|m| m.to_string()).unwrap_or_default();
        let mark = mark.unwrap_or("");
        let mut args = vec![dir.unwrap_or(""), lent.unwrap_or(""), &memory, mark];
        args.extend(argv.iter().map(String::as_str));
        self.command(SCRIPT, &args, true)
    }

    /// What the terminals opened there use, and the machine's memory. It
    /// looks twice, a second apart, for the processor.
    pub async fn load(&self) -> Result<crate::load::Load, HostError> {
        let look = if self.is_windows() {
            crate::load::LOOK_ON_WINDOWS
        } else {
            crate::load::LOOK
        };
        let out = self.ok(look, &[], b"", Duration::from_secs(60)).await?;
        Ok(crate::load::parse(&String::from_utf8_lossy(&out)))
    }

    /// Makes `port` of the host's loopback reachable at `local` on this
    /// machine, for previews (spec §155). WSL shares the loopback already.
    pub fn forward(
        &self,
        port: u16,
        local: u16,
    ) -> Result<Option<tokio::process::Command>, HostError> {
        self.check()?;
        let Reach::Ssh { target, .. } = &self.reach else {
            return Ok(None);
        };
        let mut c = tokio::process::Command::new(ssh_program());
        c.args(self.ssh_options("yes"))
            .args(["-N", "-oExitOnForwardFailure=yes"]);
        self.unattended(&mut c)?;
        // Bound to loopback here too: a preview is for this machine.
        c.arg("-L")
            .arg(format!("127.0.0.1:{local}:127.0.0.1:{port}"))
            .arg("--")
            .arg(target)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        Ok(Some(c))
    }

    /// A SOCKS proxy at `local` on this machine whose far end is the host:
    /// what goes through it sees the host's network, and its loopback. For
    /// WSL, which shares the loopback, there is nothing to run.
    pub fn proxy(&self, local: u16) -> Result<Option<tokio::process::Command>, HostError> {
        self.check()?;
        let Reach::Ssh { target, .. } = &self.reach else {
            return Ok(None);
        };
        let mut c = tokio::process::Command::new(ssh_program());
        c.args(self.ssh_options("yes"))
            .args(["-N", "-oExitOnForwardFailure=yes"]);
        self.unattended(&mut c)?;
        c.arg("-D")
            .arg(format!("127.0.0.1:{local}"))
            .arg("--")
            .arg(target)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        Ok(Some(c))
    }

    pub async fn probe(&self) -> Result<Probe, HostError> {
        const SCRIPT: &str = r#"
echo "os=$(uname -s)"
echo "arch=$(uname -m)"
echo "user=$(id -un)"
echo "home=$HOME"
echo "cpus=$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 0)"
if [ -r /proc/meminfo ]; then
  echo "memory_kb=$(sed -n 's/^MemTotal: *\([0-9]*\).*/\1/p' /proc/meminfo)"
else
  echo "memory_b=$(sysctl -n hw.memsize 2>/dev/null || echo 0)"
fi
echo "disk_kb=$(df -Pk "$HOME" | awk 'NR==2 {print $4}')"
# WSL adds Windows' PATH to its own. Those are Windows programs, and
# looking through them takes many seconds.
p=; set -f; IFS=:
for d in $PATH; do case "$d" in /mnt/[a-z]|/mnt/[a-z]/*) ;; *) p="$p:$d" ;; esac; done
unset IFS; set +f
PATH="${p#:}"
for t in $1; do command -v "$t" >/dev/null 2>&1 && echo "tool=$t"; done
b="$HOME/$2"
if [ -x "$b" ]; then
  echo "director=$( (sha256sum "$b" 2>/dev/null || shasum -a 256 "$b") | cut -d' ' -f1)"
fi
if systemctl --user show-environment >/dev/null 2>&1; then echo systemd=1; fi
exit 0
"#;
        let asked = self
            .ok(SCRIPT, &[TOOLS, self.bin()], b"", Duration::from_secs(60))
            .await;
        let mut said = String::new();
        let out = match asked {
            // It answered, and had no such shell.
            Err(HostError::Failed { why, .. })
                if matches!(self.reach, Reach::Ssh { windows: false, .. }) =>
            {
                if let Some(l) = why.lines().next() {
                    said = format!(" It said: {l}");
                }
                Vec::new()
            }
            Err(HostError::Failed { .. }) if self.is_windows() => {
                return Err(HostError::Invalid(format!(
                    "{} answers, but Git for Windows is not on its PATH; Director works through \
                     the shell that comes with it",
                    self.name
                )));
            }
            o => o?,
        };
        let mut p = Probe::default();
        for (k, v) in String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|l| l.split_once('='))
        {
            let n = || v.trim().parse::<u64>().unwrap_or(0);
            match k {
                "os" if v.starts_with("MINGW") || v.starts_with("MSYS") => {
                    p.os = "Windows".to_owned();
                }
                "os" => p.os = v.to_owned(),
                "arch" => p.arch = normal_arch(v).to_owned(),
                "user" => p.user = v.to_owned(),
                "home" => p.home = v.to_owned(),
                "cpus" => p.cpus = u32::try_from(n()).unwrap_or(0),
                "memory_kb" => p.memory_mb = n() / 1024,
                "memory_b" => p.memory_mb = n() / (1024 * 1024),
                "disk_kb" => p.disk_free_mb = n() / 1024,
                "tool" => p.tools.push(v.to_owned()),
                "director" => p.director = Some(v.trim().to_owned()),
                "systemd" => p.systemd = true,
                _ => {}
            }
        }
        let other = p.os == "Windows" && !self.is_windows();
        if p.os.is_empty() || p.home.is_empty() || other {
            return Err(HostError::Invalid(format!(
                "{0} did not answer like a Linux or macOS machine. If it runs Windows, add it \
                 again with `director host add {0} ssh <user@host> --windows`.{said}",
                self.name
            )));
        }
        Ok(p)
    }

    /// Whether the host has an NVIDIA GPU, and which of `names` are on its
    /// PATH, each with what it says about its version. Only the tools in
    /// `asked` are run, with the argument given there.
    pub async fn tools(
        &self,
        names: &[&str],
        asked: &[(&str, &str)],
    ) -> Result<(bool, std::collections::BTreeMap<String, String>), HostError> {
        // Windows' PATH is left out, as in `probe`.
        const SCRIPT: &str = r#"
p=; set -f; IFS=:
for d in $PATH; do case "$d" in /mnt/[a-z]|/mnt/[a-z]/*) ;; *) p="$p:$d" ;; esac; done
unset IFS; set +f
PATH="${p#:}"
command -v nvidia-smi >/dev/null 2>&1 && nvidia-smi -L 2>/dev/null | grep -q 'GPU ' && printf 'gpu\0\0'
while [ $# -ge 2 ]; do
  if command -v "$1" >/dev/null 2>&1; then
    v=; [ -z "$2" ] || v=$("$1" "$2" 2>&1 </dev/null | head -c 2000)
    printf 'tool:%s\0%s\0' "$1" "$v"
  fi
  shift 2
done
exit 0
"#;
        let args: Vec<&str> = names
            .iter()
            .flat_map(|n| {
                let how = asked.iter().find(|(t, _)| t == n).map_or("", |(_, a)| a);
                [*n, how]
            })
            .collect();
        let out = self
            .ok(SCRIPT, &args, b"", Duration::from_secs(120))
            .await?;
        let text = String::from_utf8_lossy(&out);
        let f: Vec<&str> = text.split('\0').collect();
        let mut found = std::collections::BTreeMap::new();
        let mut gpu = false;
        for c in f.chunks_exact(2) {
            match c[0].strip_prefix("tool:") {
                Some(t) => drop(found.insert(t.to_owned(), c[1].to_owned())),
                None => gpu = true,
            }
        }
        Ok((gpu, found))
    }

    /// Puts `binary` on the host as its `director`, unless the same one is
    /// there. The upload is checked before it replaces anything, so an
    /// interrupted one leaves the old binary. Returns whether it changed.
    pub async fn install(&self, binary: &[u8], probe: &Probe) -> Result<bool, HostError> {
        check_binary(binary, probe)?;
        let sum = hex(&Sha256::digest(binary));
        if probe.director.as_deref() == Some(sum.as_str()) {
            return Ok(false);
        }
        const SCRIPT: &str = r#"
set -eu
b="$HOME/$1"
mkdir -p "$(dirname "$b")"
t="$b.new.$$"
trap 'rm -f "$t"' EXIT
cat > "$t"
got=$( (sha256sum "$t" 2>/dev/null || shasum -a 256 "$t") | cut -d' ' -f1)
[ "$got" = "$2" ] || { echo "the upload arrived damaged" >&2; exit 1; }
chmod 755 "$t"
"$t" --version >/dev/null || { echo "this director does not run here" >&2; exit 1; }
if [ -n "${windows:-}" ] && [ -e "$b" ]; then
  # Windows replaces no program that runs, but lets it be renamed.
  rm -f "$b".old.* 2>/dev/null || true
  mv -f "$b" "$b.old.$$"
fi
mv -f "$t" "$b"
"#;
        self.ok(
            SCRIPT,
            &[self.bin(), &sum],
            binary,
            Duration::from_secs(900),
        )
        .await?;
        Ok(true)
    }

    /// Runs one of the file scripts, kept inside the folder `root` when
    /// there is one.
    async fn files(
        &self,
        (body, locate): (&str, &str),
        root: Option<&str>,
        args: &[&str],
        stdin: &[u8],
    ) -> Result<Vec<u8>, HostError> {
        let limit = Duration::from_secs(600);
        let Some(root) = root else {
            return self.ok(body, args, stdin, limit).await;
        };
        let script = format!("{INSIDE}{locate}{body}");
        let args: Vec<&str> = std::iter::once(root).chain(args.iter().copied()).collect();
        self.ok(&script, &args, stdin, limit).await
    }

    /// Entries of a folder on the host. A relative path starts at the
    /// user's home, or at `root`, which it then cannot leave.
    pub async fn list(&self, root: Option<&str>, path: &str) -> Result<Vec<RemoteFile>, HostError> {
        let out = self
            .files((LIST, INSIDE_FOLDER), root, &[path], b"")
            .await?;
        let text = String::from_utf8_lossy(&out);
        let f: Vec<&str> = text.split('\0').collect();
        let mut all: Vec<RemoteFile> = f
            .chunks_exact(3)
            .map(|c| RemoteFile {
                kind: c[0].to_owned(),
                size: c[1].parse().unwrap_or(0),
                name: c[2].to_owned(),
                git: None,
            })
            .collect();
        if self.is_windows() {
            all.sort_by(|a, b| a.name.cmp(&b.name));
        }
        Ok(all)
    }

    /// The contents of a file on the host, refused when larger than `max`.
    /// `root` is as in [`Host::list`].
    pub async fn read(
        &self,
        root: Option<&str>,
        path: &str,
        max: u64,
    ) -> Result<Vec<u8>, HostError> {
        let max = max.to_string();
        self.files((READ, INSIDE_FILE), root, &[path, &max], b"")
            .await
    }

    /// Writes a file on the host, only when all of it arrived, and returns
    /// its whole path. One that
    /// exists is replaced whole, or refused without `replace`. `root` is as
    /// in [`Host::list`].
    pub async fn write(
        &self,
        root: Option<&str>,
        path: &str,
        bytes: &[u8],
        replace: bool,
    ) -> Result<String, HostError> {
        let size = bytes.len().to_string();
        let how = if replace { "replace" } else { "new" };
        // Without a project folder, `WRITE` makes the folders itself.
        let locate = format!("{INSIDE_NEW_FILE}{INSIDE_FILE}");
        let locate = if root.is_some() {
            locate.as_str()
        } else {
            INSIDE_FILE
        };
        let at = self
            .files((WRITE, locate), root, &[path, &size, how], bytes)
            .await?;
        Ok(String::from_utf8_lossy(&at).into_owned())
    }

    /// Files in the folder `root` whose path holds what is wanted, or with
    /// `in_text` lines that do, as [`director_tools::find_files`] finds them
    /// here. `query` is what `wanted` was made of.
    pub async fn find(
        &self,
        root: &str,
        query: &str,
        wanted: &director_tools::Wanted,
        in_text: bool,
    ) -> Result<Vec<director_tools::Found>, HostError> {
        let kind = match wanted {
            director_tools::Wanted::Text(_) => "F",
            director_tools::Wanted::Pattern(_) => "P",
        };
        let script = if in_text { TEXT } else { NAMES };
        let out = self
            .files(
                (script, INSIDE_FOLDER),
                Some(root),
                &[".", query, kind],
                b"",
            )
            .await?;
        let text = String::from_utf8_lossy(&out);
        let plain = |p: &str| p.strip_prefix("./").unwrap_or(p).to_owned();
        let found = if in_text {
            text.lines()
                .filter_map(|l| {
                    let (path, rest) = l.split_once('\0')?;
                    // git separates the number with NUL, grep with a colon.
                    let (n, line) = rest.split_once('\0').or_else(|| rest.split_once(':'))?;
                    Some(director_tools::Found {
                        path: plain(path),
                        line: n.parse().ok(),
                        text: Some(director_tools::shown_line(line)),
                    })
                })
                .take(director_tools::MAX_FOUND + 1)
                .collect()
        } else {
            text.split('\0')
                .filter(|p| !p.is_empty() && wanted.is_in(&plain(p)))
                .map(|p| director_tools::Found {
                    path: plain(p),
                    line: None,
                    text: None,
                })
                .take(director_tools::MAX_FOUND + 1)
                .collect()
        };
        Ok(found)
    }

    /// What git says about the files of the folder `root`; nothing where
    /// there is no repository, or git could run a program it names.
    pub async fn git_status(
        &self,
        root: &str,
    ) -> Result<Option<director_tools::GitStatus>, HostError> {
        let out = self
            .files((GIT_STATUS, INSIDE_FOLDER), Some(root), &["."], b"")
            .await?;
        let Some(rest) = out.strip_prefix(b"director-git\0") else {
            return Ok(None);
        };
        let Some(at) = rest.iter().position(|b| *b == 0) else {
            return Ok(None);
        };
        let prefix = String::from_utf8_lossy(&rest[..at]);
        Ok(Some(director_tools::GitStatus::parse(
            prefix.trim_end(),
            &rest[at + 1..],
        )))
    }

    /// TCP ports something on the host listens on.
    pub async fn ports(&self) -> Result<Vec<Port>, HostError> {
        let out = self
            .ok(LISTENING, &[], b"", Duration::from_secs(30))
            .await?;
        Ok(listening(&String::from_utf8_lossy(&out)))
    }

    /// Moves an entry in the folder `root` to a new path there, which must
    /// not be taken.
    pub async fn rename(&self, root: &str, from: &str, to: &str) -> Result<(), HostError> {
        self.files((RENAME, INSIDE_ENTRY), Some(root), &[from, to], b"")
            .await?;
        Ok(())
    }

    /// Removes an entry in the folder `root`; a folder only with `folder`,
    /// and then with all it holds. A link goes, not what it leads to.
    pub async fn remove(&self, root: &str, path: &str, folder: bool) -> Result<(), HostError> {
        let how = if folder { "all" } else { "one" };
        self.files((REMOVE, INSIDE_ENTRY), Some(root), &[path, how], b"")
            .await?;
        Ok(())
    }
}

/// The runtime of one project copy on a host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Service {
    /// Names its folder and unit; see [`valid_name`].
    pub id: String,
    /// The project copy on the host.
    pub dir: String,
    /// Arguments after `director runtime serve --repo <dir>`.
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub running: bool,
    /// systemd keeps it: it starts at boot and after a failure.
    pub managed: bool,
    /// The end of its log.
    pub log: String,
}

impl Host {
    /// What the installed `director` prints for `args`, for what is on the
    /// machine itself and in no project copy.
    pub async fn ask(&self, args: &[&str], limit: Duration) -> Result<Vec<u8>, HostError> {
        const SCRIPT: &str = r#"
b="$HOME/$1"
shift
[ -x "$b" ] || { echo "Director is not installed there (director host install)" >&2; exit 127; }
exec "$b" "$@"
"#;
        let mut a = vec![self.bin()];
        a.extend(args);
        self.ok(SCRIPT, &a, b"", limit).await
    }

    /// Runs the installed `director` in a project copy, with the secrets
    /// kept for `id` in its environment.
    pub async fn director(
        &self,
        id: &str,
        args: &[&str],
        stdin: &[u8],
        limit: Duration,
    ) -> Result<Output, HostError> {
        service_id(id)?;
        const SCRIPT: &str = r#"
e="$HOME/$1/$2/env"; b="$HOME/$3"
shift 3
[ ! -f "$e" ] || { set -a; . "$e"; set +a; }
exec "$b" "$@"
"#;
        let mut a = vec![RUNTIMES, id, self.bin()];
        a.extend(args);
        self.run(SCRIPT, &a, stdin, limit).await
    }

    /// Work that is going on there now, in words: a task of a runtime, an
    /// Orchestrator's worker, somebody's terminal. A program started by
    /// hand and left behind is not noticed.
    pub async fn going_on(&self) -> Result<Vec<String>, HostError> {
        // The brackets keep this script's own command line, which `ps`
        // lists too, from matching. Without `ps` there is no answer, which
        // is not the answer "nothing".
        const SCRIPT: &str = r#"
set -eu
command -v ps >/dev/null || { echo "ps is not there" >&2; exit 1; }
b="/$1"; h=$(cd && pwd -P)
all=$(ps -u "$(id -u)" -o args=)
printf '%s\n' "$all" | while IFS= read -r a; do
  case "$a" in
    "$HOME$b "[w]orker*|"$h$b "[w]orker*) echo worker ;;
    "$HOME$b run "[-]-task-file*|"$h$b run "[-]-task-file*) echo task ;;
  esac
done
# Logins from elsewhere have where from in brackets at the end.
{ who 2>/dev/null || true; } | while IFS= read -r a; do
  case "$a" in *"(:"*) ;; *"("*")") echo terminal ;; esac
done
"#;
        let out = self
            .ok(SCRIPT, &[self.bin()], b"", Duration::from_secs(60))
            .await?;
        let text = String::from_utf8_lossy(&out);
        let n = |w: &str| text.lines().filter(|l| l.trim() == w).count();
        Ok([
            ("task", "a runtime's task is running there"),
            ("worker", "an Orchestrator's worker is working there"),
            ("terminal", "somebody has a terminal open there"),
        ]
        .into_iter()
        .filter(|(w, _)| n(w) > 0)
        .map(|(_, t)| t.to_owned())
        .collect())
    }

    /// Starts `director worker` there, which talks on its standard streams.
    /// Dropping the child ends the connection, and with it the worker.
    pub fn worker(&self) -> Result<tokio::process::Child, HostError> {
        // Windows' PATH is left out, as in `probe`.
        const SCRIPT: &str = r#"
b="$HOME/$1"
[ -x "$b" ] || { echo "Director is not installed there (director host install)" >&2; exit 127; }
p=; set -f; IFS=:
for d in $PATH; do case "$d" in /mnt/[a-z]|/mnt/[a-z]/*) ;; *) p="$p:$d" ;; esac; done
unset IFS; set +f
PATH="${p#:}"
exec "$b" worker
"#;
        let mut c = self.command(SCRIPT, &[self.bin()], false)?;
        c.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        Ok(c.spawn()?)
    }

    /// Keeps secrets for `id` on the host: a file only its owner can read,
    /// outside the project. They replace the ones kept before. They arrive
    /// on standard input, never as arguments.
    pub async fn set_env(&self, id: &str, vars: &[(String, String)]) -> Result<(), HostError> {
        service_id(id)?;
        let text = assignments(vars)?;
        const SCRIPT: &str = r#"
set -eu
umask 077
d="$HOME/$1/$2"
mkdir -p "$d"
cat > "$d/env.new"
mv -f "$d/env.new" "$d/env"
"#;
        self.ok(
            SCRIPT,
            &[RUNTIMES, id],
            text.as_bytes(),
            Duration::from_secs(60),
        )
        .await?;
        Ok(())
    }

    /// Starts the runtime, replacing a running one for the same copy. Where
    /// the host has systemd and lets the user's services linger, it also
    /// starts at boot and after a failure. Elsewhere it is a background
    /// process that outlives this connection but not a restart. In WSL it
    /// lasts while the Windows user is signed in.
    pub async fn start(&self, s: &Service) -> Result<ServiceStatus, HostError> {
        service_id(&s.id)?;
        self.stop(&s.id).await?;
        let mut line = format!(
            "exec \"$HOME/{}\" runtime serve --repo {}",
            self.bin(),
            quote(&s.dir)
        );
        for a in &s.args {
            line.push(' ');
            line.push_str(&quote(a));
        }
        let wsl = matches!(self.reach, Reach::Wsl { .. });
        let run = format!(
            "#!/bin/sh\n\
             # Written by `director host deploy`; deploying again replaces it.\n\
             {home}\
             d=\"$HOME/{RUNTIMES}/{id}\"\n\
             {pid}\
             [ ! -f \"$d/env\" ] || {{ set -a; . \"$d/env\"; set +a; }}\n\
             cd \"$HOME\" || exit 1\n\
             {line} >> \"$d/log\" 2>&1\n",
            id = s.id,
            // Windows starts it with an environment that has no home.
            home = if self.is_windows() {
                "PATH=\"/usr/bin:$PATH\"\n\
                 HOME=$(cd \"$(dirname \"$0\")/../../..\" && pwd -W)\n\
                 export PATH HOME MSYS_NO_PATHCONV=1 MSYS2_ENV_CONV_EXCL='*'\n"
            } else {
                ""
            },
            // Nothing there starts it, so nothing else knows its number.
            pid = if wsl { "echo $$ > \"$d/pid\"\n" } else { "" },
        );
        const SCRIPT: &str = r#"
set -eu
d="$HOME/$1/$2"; u="director-runtime-$2"
mkdir -p "$d"
cat > "$d/run.sh"
chmod 700 "$d/run.sh"
if [ "$3" = windows ]; then
  # What the SSH server started ends with the connection, so another part of
  # Windows starts it. The last words are how `ps` finds it again.
  RUN="\"$(cygpath -w /usr/bin/sh.exe)\" \"$d/run.sh\" runtime serve"
  export RUN
  powershell.exe -NoProfile -NonInteractive -Command '
    $ErrorActionPreference = "Stop"
    $s = New-CimInstance -ClientOnly -ClassName Win32_ProcessStartup -Property @{ ShowWindow = [uint16]0 }
    $r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = $env:RUN; ProcessStartupInformation = $s }
    if ($r.ReturnValue) { throw "Windows did not start it ($($r.ReturnValue))" }
    $r.ProcessId' </dev/null | tr -d '\r' > "$d/pid"
  [ -s "$d/pid" ]
  exit
fi
[ "$3" = detach ] || exit 0
# A user service ends with the user's last session unless lingering is on.
if systemctl --user show-environment >/dev/null 2>&1; then
  loginctl enable-linger >/dev/null 2>&1 || true
fi
if [ -e "/var/lib/systemd/linger/$(id -un)" ] \
  && systemctl --user show-environment >/dev/null 2>&1; then
  mkdir -p "$HOME/.config/systemd/user"
  cat > "$HOME/.config/systemd/user/$u.service" <<UNIT
[Unit]
Description=Director runtime $2

[Service]
ExecStart=/bin/sh "$d/run.sh"
Restart=on-failure
RestartSec=10

[Install]
WantedBy=default.target
UNIT
  systemctl --user daemon-reload
  systemctl --user enable --now "$u" >/dev/null
else
  if command -v setsid >/dev/null 2>&1; then
    setsid nohup /bin/sh "$d/run.sh" </dev/null >/dev/null 2>&1 &
  else
    nohup /bin/sh "$d/run.sh" </dev/null >/dev/null 2>&1 &
  fi
  echo $! > "$d/pid"
fi
"#;
        self.ok(
            SCRIPT,
            &[
                RUNTIMES,
                &s.id,
                match () {
                    () if wsl => "hold",
                    () if self.is_windows() => "windows",
                    () => "detach",
                },
            ],
            run.as_bytes(),
            Duration::from_secs(90),
        )
        .await?;
        if let Reach::Wsl { distro } = &self.reach {
            hold(distro, &s.id).await?;
        }
        tokio::time::sleep(Duration::from_millis(1500)).await;
        self.status(&s.id).await
    }

    /// Stops the runtime. Work it was doing goes back to the queue when its
    /// lease runs out.
    pub async fn stop(&self, id: &str) -> Result<(), HostError> {
        service_id(id)?;
        const SCRIPT: &str = r#"
d="$HOME/$1/$2"; u="director-runtime-$2"
if [ -f "$HOME/.config/systemd/user/$u.service" ]; then
  systemctl --user disable --now "$u" >/dev/null 2>&1
  rm -f "$HOME/.config/systemd/user/$u.service"
  systemctl --user daemon-reload >/dev/null 2>&1
fi
if [ -f "$d/pid" ]; then
  p=$(cat "$d/pid")
  # Only a process that is still this runtime: ids are reused.
  alive() { ps -o args= -p "$p" 2>/dev/null | grep -F "runtime serve" >/dev/null; }
  if alive; then
    kill "$p" 2>/dev/null
    i=0; while [ $i -lt 50 ] && alive; do sleep 0.2; i=$((i+1)); done
    alive && kill -9 "$p" 2>/dev/null
  fi
  rm -f "$d/pid"
fi
exit 0
"#;
        self.ok(SCRIPT, &[RUNTIMES, id], b"", Duration::from_secs(60))
            .await?;
        Ok(())
    }

    pub async fn status(&self, id: &str) -> Result<ServiceStatus, HostError> {
        service_id(id)?;
        const SCRIPT: &str = r#"
d="$HOME/$1/$2"; u="director-runtime-$2"
r=0; m=0
if [ -f "$HOME/.config/systemd/user/$u.service" ]; then
  [ -e "/var/lib/systemd/linger/$(id -un)" ] && m=1
  systemctl --user is-active --quiet "$u" && r=1
elif [ -f "$d/pid" ]; then
  ps -o args= -p "$(cat "$d/pid")" 2>/dev/null | grep -F "runtime serve" >/dev/null && r=1
fi
echo "$r $m"
[ ! -f "$d/log" ] || tail -n 40 "$d/log"
exit 0
"#;
        let out = self
            .ok(SCRIPT, &[RUNTIMES, id], b"", Duration::from_secs(60))
            .await?;
        let text = String::from_utf8_lossy(&out);
        let (flags, log) = text.split_once('\n').unwrap_or((&text, ""));
        Ok(ServiceStatus {
            running: flags.starts_with('1'),
            managed: flags.ends_with('1'),
            log: log.to_owned(),
        })
    }

    /// Stops the runtime and removes its settings, secrets and log. The
    /// project copy stays.
    pub async fn forget(&self, id: &str) -> Result<(), HostError> {
        self.stop(id).await?;
        self.ok(
            r#"rm -rf -- "$HOME/$1/$2""#,
            &[RUNTIMES, id],
            b"",
            Duration::from_secs(60),
        )
        .await?;
        Ok(())
    }
}

/// `id` reaches `rm -rf` and unit names on the host.
/// Runs a WSL runtime under a `wsl.exe` of this machine that outlives this
/// program. WSL stops a distribution seconds after the last one ends,
/// whatever services run inside it. Both names were checked.
async fn hold(distro: &str, id: &str) -> Result<(), HostError> {
    let args = format!("-d {distro} --cd ~ --exec /bin/sh {RUNTIMES}/{id}/run.sh");
    start_detached("wsl.exe", &args).await
}

/// Starts a program that outlives this one, without a window. A child
/// started directly would inherit this program's own output, and whoever
/// reads that, such as the desktop app, would wait until the child ended.
/// `Start-Process` goes through the Windows shell, which passes nothing on.
#[cfg(windows)]
async fn start_detached(program: &str, args: &str) -> Result<(), HostError> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const SCRIPT: &str = "$ErrorActionPreference = 'Stop'; Start-Process -WindowStyle Hidden \
         -FilePath $env:DIRECTOR_START -ArgumentList $env:DIRECTOR_START_ARGS";
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let shell = Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut c = tokio::process::Command::new(shell);
    c.args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("DIRECTOR_START", program)
        .env("DIRECTOR_START_ARGS", args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .creation_flags(CREATE_NO_WINDOW);
    let failed = |why: String| HostError::Invalid(format!("cannot start {program}: {why}"));
    let out = tokio::time::timeout(Duration::from_secs(60), c.output())
        .await
        .map_err(|_| failed("no answer from PowerShell".into()))??;
    if !out.status.success() {
        return Err(failed(
            String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
async fn start_detached(program: &str, args: &str) -> Result<(), HostError> {
    tokio::process::Command::new(program)
        .args(args.split(' '))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

fn service_id(id: &str) -> Result<(), HostError> {
    if valid_name(id) {
        Ok(())
    } else {
        Err(HostError::Invalid(format!("{id:?} is not a runtime name")))
    }
}

/// A path as the value of an option. OpenSSH splits such a value at spaces
/// unless it is quoted; the `ssh` of Git for Windows gets quotes wrong in an
/// argument without a space, so they are only where they are needed.
fn one_word(p: &Path) -> String {
    let p = p.display().to_string().replace('\\', "/");
    if p.contains([' ', '\'']) {
        format!("\"{p}\"")
    } else {
        p
    }
}

pub(crate) fn hash(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// One name for each processor family, as Rust names them.
pub fn normal_arch(a: &str) -> &str {
    match a.trim() {
        "arm64" | "aarch64" => "aarch64",
        "amd64" | "x86_64" => "x86_64",
        other => other,
    }
}

/// Refuses a binary the host cannot run, before sending megabytes to it.
fn check_binary(b: &[u8], p: &Probe) -> Result<(), HostError> {
    let (os, arch) = match b {
        [0x7f, b'E', b'L', b'F', ..] if b.len() > 20 => (
            "Linux",
            match u16::from_le_bytes([b[18], b[19]]) {
                0x3e => "x86_64",
                0xb7 => "aarch64",
                _ => "another processor",
            },
        ),
        [0xcf, 0xfa, 0xed, 0xfe, ..] if b.len() > 8 => (
            "Darwin",
            match u32::from_le_bytes([b[4], b[5], b[6], b[7]]) {
                0x0100_0007 => "x86_64",
                0x0100_000c => "aarch64",
                _ => "another processor",
            },
        ),
        [b'M', b'Z', ..] if b.len() > 64 => {
            let at = u32::from_le_bytes([b[60], b[61], b[62], b[63]]) as usize;
            let machine = match b.get(at + 4..at + 6) {
                Some([0x64, 0x86]) => "x86_64",
                Some([0x64, 0xaa]) => "aarch64",
                _ => "another processor",
            };
            ("Windows", machine)
        }
        _ => return Err(HostError::Invalid("that file is not a program".into())),
    };
    if os != p.os || arch != p.arch {
        return Err(HostError::Invalid(format!(
            "this director is for {os} {arch}, the host is {} {}",
            p.os, p.arch
        )));
    }
    Ok(())
}

/// WSL distributions on this machine, the default one first. Empty when
/// there is no WSL.
pub async fn wsl_distros() -> Vec<String> {
    if !cfg!(windows) {
        return Vec::new();
    }
    let out = tokio::process::Command::new("wsl.exe")
        .env("WSL_UTF8", "1")
        .args(["-l", "-q"])
        .stdin(Stdio::null())
        .output()
        .await;
    out.ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|l| l.trim().to_owned())
                // Docker's own distribution has no shell worth using.
                .filter(|l| !l.is_empty() && !l.starts_with("docker-desktop"))
                .collect()
        })
        .unwrap_or_default()
}

/// Host aliases named in the user's SSH configuration (patterns and
/// included files are left out).
pub fn ssh_aliases(config: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(config) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for l in text.lines() {
        let mut w = l.split([' ', '\t', '=']).filter(|w| !w.is_empty());
        if !w.next().is_some_and(|k| k.eq_ignore_ascii_case("host")) {
            continue;
        }
        for a in w {
            if !a.contains(['*', '?', '!', '"']) && !out.iter().any(|x| x == a) {
                out.push(a.to_owned());
            }
        }
    }
    out
}

/// The hosts this machine knows, in `<Director home>/hosts.json`. It holds
/// no secrets.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Hosts {
    pub hosts: Vec<Host>,
}

impl Hosts {
    fn path(home: &Path) -> PathBuf {
        home.join("hosts.json")
    }

    pub fn load(home: &Path) -> Result<Self, HostError> {
        match std::fs::read(Self::path(home)) {
            Ok(b) => serde_json::from_slice(&b)
                .map_err(|e| HostError::Invalid(format!("hosts.json: {e}"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Changes the list as it is now, while nothing else changes it.
    pub fn update<T>(home: &Path, f: impl FnOnce(&mut Self) -> T) -> Result<T, HostError> {
        crate::alone(home, "hosts", || {
            let mut all = Self::load(home)?;
            let out = f(&mut all);
            all.save(home)?;
            Ok(out)
        })?
    }

    fn save(&self, home: &Path) -> Result<(), HostError> {
        std::fs::create_dir_all(home)?;
        let tmp = home.join("hosts.json.tmp");
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).map_err(|e| HostError::Invalid(e.to_string()))?,
        )?;
        std::fs::rename(&tmp, Self::path(home))?;
        Ok(())
    }

    pub fn get(&self, name: &str) -> Result<&Host, HostError> {
        self.hosts
            .iter()
            .find(|h| h.name == name)
            .ok_or_else(|| HostError::Invalid(format!("no host {name}; see `director host list`")))
    }

    /// Adds a host, replacing one of the same name.
    pub fn put(&mut self, h: Host) {
        self.hosts.retain(|x| x.name != h.name);
        self.hosts.push(h);
        self.hosts.sort_by(|a, b| a.name.cmp(&b.name));
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let n = self.hosts.len();
        self.hosts.retain(|h| h.name != name);
        self.hosts.len() != n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whoever reads the output of a command that started a runtime gets
    /// its end when the command ends, not when the runtime does.
    #[cfg(windows)]
    #[tokio::test]
    async fn what_is_started_does_not_hold_our_output() {
        const CHILD: &str = "DIRECTOR_TEST_STARTS_DETACHED";
        if std::env::var_os(CHILD).is_some() {
            start_detached("ping.exe", "-n 40 127.0.0.1")
                .await
                .expect("start");
            return;
        }
        let began = std::time::Instant::now();
        let out = tokio::process::Command::new(std::env::current_exe().expect("exe"))
            .args([
                "--exact",
                "host::tests::what_is_started_does_not_hold_our_output",
            ])
            .env(CHILD, "1")
            .output()
            .await
            .expect("run");
        assert!(out.status.success(), "{out:?}");
        assert!(began.elapsed() < Duration::from_secs(30), "waited for it");
    }

    fn ssh(target: &str) -> Reach {
        Reach::Ssh {
            target: target.into(),
            port: None,
            identity: None,
            known_hosts: None,
            windows: false,
        }
    }

    fn argv(c: &tokio::process::Command) -> Vec<String> {
        c.as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn nothing_given_becomes_an_option_of_ssh_or_wsl() {
        for bad in [
            "",
            "-oProxyCommand=calc",
            "a b",
            "host;id",
            "$(id)",
            "h\nost",
        ] {
            assert!(Host::new("box", ssh(bad)).is_err(), "{bad:?}");
            assert!(
                Host::new("box", Reach::Wsl { distro: bad.into() }).is_err(),
                "{bad:?}"
            );
        }
        for bad in ["", "-x", "Box", "a/b", "..", "x-"] {
            assert!(Host::new(bad, ssh("me@host")).is_err(), "{bad:?}");
        }
        assert!(Host::new("box", ssh("me@10.0.0.2")).is_ok());
        // A record edited on disk is checked again when it is used.
        let edited = Host {
            name: "box".into(),
            reach: ssh("-oProxyCommand=calc"),
        };
        assert!(edited.command("true", &[], false).is_err());
        assert!(edited.forward(80, 80).is_err());
    }

    #[test]
    fn ssh_always_checks_the_host_key_and_never_lends_the_agent() {
        let h = Host::new("box", ssh("me@host")).expect("host");
        let a = argv(&h.command("echo \"$1\"", &["it's"], false).expect("cmd"));
        assert!(a.contains(&"-oStrictHostKeyChecking=yes".into()), "{a:?}");
        assert!(a.contains(&"-a".into()) && a.contains(&"-oBatchMode=yes".into()));
        let i = a.iter().position(|x| x == "--").expect("--");
        assert_eq!(a[i + 1], "me@host");
        assert_eq!(a[i + 2], r#"sh -c 'echo "$1"' sh 'it'\''s'"#);
        assert_eq!(a.len(), i + 3);
        let a = argv(&h.forward(3000, 4000).expect("ok").expect("cmd"));
        assert!(a.contains(&"127.0.0.1:4000:127.0.0.1:3000".into()), "{a:?}");
    }

    #[test]
    fn ssh_failures_say_what_to_do() {
        let h = Host::new("box", ssh("me@host")).expect("host");
        let err = |code, stderr: &str| {
            h.transport_error(&Output {
                code,
                stdout: Vec::new(),
                stderr: stderr.into(),
            })
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default()
        };
        assert!(err(255, "Host key verification failed.").contains("fingerprint"));
        assert!(
            err(
                255,
                "WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!\nHost key verification failed."
            )
            .contains("has changed")
        );
        assert!(err(255, "me@host: Permission denied (publickey).").contains("ssh-agent"));
        let open = err(
            255,
            "Permissions for 'C:/keys/id' are too open.\nme@host: Permission denied (publickey).",
        );
        assert!(open.contains("other accounts") && !open.contains("sign-in"));
        assert_eq!(one_word(Path::new("/k/known")), "/k/known");
        assert_eq!(one_word(Path::new("/my keys/known")), "\"/my keys/known\"");
        assert_eq!(err(1, "anything"), "");
    }

    #[test]
    fn only_a_program_for_the_host_is_sent() {
        let p = Probe {
            os: "Linux".into(),
            arch: "x86_64".into(),
            ..Probe::default()
        };
        let mut elf = vec![0x7f, b'E', b'L', b'F'];
        elf.resize(64, 0);
        elf[18] = 0x3e;
        assert!(check_binary(&elf, &p).is_ok());
        elf[18] = 0xb7;
        assert!(check_binary(&elf, &p).is_err());
        assert!(check_binary(b"MZ......", &p).is_err());
        assert!(check_binary(b"#!/bin/sh", &p).is_err());

        let mut exe = vec![0; 256];
        exe[..2].copy_from_slice(b"MZ");
        exe[60] = 128;
        exe[128..134].copy_from_slice(b"PE\0\0\x64\x86");
        assert!(check_binary(&exe, &p).is_err());
        let w = Probe {
            os: "Windows".into(),
            ..p
        };
        assert!(check_binary(&exe, &w).is_ok());
        exe[133] = 0xaa;
        assert!(check_binary(&exe, &w).is_err(), "for another processor");
    }

    /// Whichever shell the SSH server of Windows starts, it sees nothing of
    /// the script: the line holds no character that means something there.
    #[test]
    fn a_line_for_windows_hides_what_it_carries() {
        let args = ["it's 100% \"mine\" & $HOME\nand `more`"];
        let l = windows_line("printf %s \"$1\"", &args).expect("line");
        let packed = l.strip_prefix(UNPACK).expect("the line");
        assert!(!UNPACK.contains(['"', '\'', '(', '<', '|', '&', '%', '$', '{', ',']));
        assert!(
            packed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
        );
        use base64::Engine as _;
        let script = base64::engine::general_purpose::STANDARD
            .decode(packed)
            .expect("base64");
        let script = String::from_utf8(script).expect("text");
        assert!(script.ends_with(&format!("set -- {}\nprintf %s \"$1\"", quote(args[0]))));
        // More than `cmd` takes is refused here and not cut off there.
        assert!(windows_line("true", &["x".repeat(7000).as_str()]).is_err());

        let h = Host::new(
            "pc",
            Reach::Ssh {
                target: "me@pc".into(),
                port: None,
                identity: None,
                known_hosts: None,
                windows: true,
            },
        )
        .expect("host");
        for s in [
            crate::load::LOOK_ON_WINDOWS,
            &format!("{INSIDE}{INSIDE_NEW_FILE}{INSIDE_FILE}{WRITE}"),
        ] {
            assert!(
                h.command(s, &["C:/Users/me/a project", "a/file"], false)
                    .is_ok()
            );
        }
    }

    #[test]
    fn aliases_come_from_the_ssh_config() {
        let d = tempfile::tempdir().expect("tmp");
        let f = d.path().join("config");
        std::fs::write(
            &f,
            "Host build  gpu\n  HostName 10.0.0.1\nhost=nas\nHost *\n  User me\nHost *.corp !x\n",
        )
        .expect("write");
        assert_eq!(ssh_aliases(&f), ["build", "gpu", "nas"]);
        assert!(ssh_aliases(&d.path().join("none")).is_empty());
    }

    #[test]
    fn hosts_are_kept_by_name() {
        let d = tempfile::tempdir().expect("tmp");
        let mut h = Hosts::load(d.path()).expect("load");
        h.put(Host::new("box", ssh("a@b")).expect("host"));
        h.put(Host::new("box", ssh("c@d")).expect("host"));
        h.save(d.path()).expect("save");
        let h = Hosts::load(d.path()).expect("load");
        assert_eq!(h.hosts.len(), 1);
        assert_eq!(h.get("box").expect("box").describe(), "ssh c@d");
        assert!(h.get("other").is_err());
    }
    #[test]
    fn listening_sockets_are_read_from_ss_and_both_netstats() {
        let ss = "LISTEN 0 4096 127.0.0.1:8080 0.0.0.0:*\nLISTEN 0 128 [::]:22 [::]:*\n";
        let mac = "tcp4 0 0 127.0.0.1.49187 *.* LISTEN\ntcp6 0 0 ::1.5173 *.* LISTEN\ntcp46 0 0 *.3000 *.* LISTEN\n";
        let got = |t: &str| {
            listening(t)
                .into_iter()
                .map(|p| format!("{} {}", p.address, p.port))
                .collect::<Vec<_>>()
        };
        assert_eq!(got(ss), ["[::] 22", "127.0.0.1 8080"]);
        assert_eq!(got(mac), ["* 3000", "::1 5173", "127.0.0.1 49187"]);
    }
}
