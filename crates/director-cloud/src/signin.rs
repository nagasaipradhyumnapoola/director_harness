//! Signing in to a machine whose `ssh` asks something: a passphrase, a
//! password, a code, a touch of a key, or whether an unknown host key is the
//! right one (ADR-087).
//!
//! `ssh` asks through the program `SSH_ASKPASS` names, which is Director
//! itself. It only asks while the user signs in; every other connection
//! fails where `ssh` would have to ask.
//!
//! Where `ssh` can share a connection, signing in opens one that the later
//! ones go through, and nothing is kept. On Windows it cannot. There the
//! app's server keeps passphrases and passwords in memory and gives them to
//! the commands it started itself.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use director_contracts::managed::{self, Ability};
use tokio::process::Command;

use crate::host::{Host, HostError, Reach, hash, ssh_program};

/// The machine `ssh` asks for. Where it is set, `director` was started by
/// `ssh` to ask one thing.
pub const ASK_FOR: &str = "DIRECTOR_SSH_ASK_FOR";
/// Which run of `ssh` asks: one that asks the same thing twice was given a
/// wrong answer.
pub const ASK_RUN: &str = "DIRECTOR_SSH_ASK_RUN";
/// Set where only what is known already may be answered.
pub const ASK_QUIETLY: &str = "DIRECTOR_SSH_ASK_QUIETLY";
/// What the app's server gives the commands it starts, so that it answers
/// those and nobody else.
pub const ASK_TOKEN: &str = "DIRECTOR_SSH_ASK_TOKEN";
/// The machines whose answers the app's server keeps, with commas between.
pub const KEPT: &str = "DIRECTOR_SSH_KEPT";

/// How long a connection that nothing uses stays open. The app closes those
/// it opened when it ends.
const IDLE: &str = "12h";
/// How long the user has for everything `ssh` asks.
const PATIENCE: Duration = Duration::from_secs(600);
/// The longest path a socket can have on macOS, less what `ssh` puts behind
/// it while it makes one.
const LONGEST_SOCKET: usize = 104 - 18;

/// How the user answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asking {
    /// In the terminal this runs in.
    Here,
    /// In the app, whose server started this.
    App,
}

impl Host {
    /// Where the connection that is shared would be. Its name says how the
    /// machine is reached, not what it is called: another machine that gets
    /// this one's name must not get its connection.
    fn shared(&self) -> Option<PathBuf> {
        if cfg!(windows) || !matches!(self.reach, Reach::Ssh { .. }) {
            return None;
        }
        let id = hash(serde_json::to_string(&self.reach).ok()?.as_bytes());
        let home = director_core::home::director_home()?;
        Some(home.join("ssh").join(id.get(..16)?))
    }

    /// The connection the user opened by signing in, while it is open.
    pub fn connection(&self) -> Option<PathBuf> {
        self.shared().filter(|p| open(p))
    }

    /// The user signed in and does not have to again.
    pub fn signed_in(&self) -> bool {
        self.connection().is_some() || self.is_kept()
    }

    fn is_kept(&self) -> bool {
        std::env::var_os(ASK_TOKEN).is_some()
            && std::env::var(KEPT).is_ok_and(|all| all.split(',').any(|n| n == self.name))
    }

    /// Lets `ssh` ask through this program.
    fn asks(&self, c: &mut Command, quietly: bool) -> Result<(), HostError> {
        static RUNS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let run = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let me = director_core::home::plain(&std::env::current_exe()?);
        c.env("SSH_ASKPASS", me)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env(ASK_FOR, &self.name)
            .env(ASK_RUN, format!("{}-{run}", std::process::id()));
        if std::env::var_os("DISPLAY").is_none() {
            // Older versions ask only where there is one.
            c.env("DISPLAY", ":0");
        }
        if quietly {
            c.env(ASK_QUIETLY, "1");
        }
        Ok(())
    }

    /// Gets a connection in that nobody looks at: through the one that is
    /// open, with the answers that are kept, or without asking anything.
    pub(crate) fn unattended(&self, c: &mut Command) -> Result<(), HostError> {
        if !self.known(c)? {
            c.arg("-oBatchMode=yes");
        }
        Ok(())
    }

    /// The same for a terminal, where `ssh` asks the user itself. Tells
    /// whether kept answers are used.
    pub(crate) fn known(&self, c: &mut Command) -> Result<bool, HostError> {
        if let Some(p) = self.connection() {
            c.args(through(&p));
        }
        let kept = self.is_kept();
        if kept {
            // Twice, since the second time tells that the first was wrong.
            c.arg("-oNumberOfPasswordPrompts=2");
            self.asks(c, true)?;
        }
        Ok(kept)
    }

    /// One connection to `to` (`host:port`) as the machine sees it, over
    /// the open one, on the standard input and output. `None` without one.
    pub fn carry(&self, to: &str) -> Result<Option<Command>, HostError> {
        self.check()?;
        let (Some(p), Reach::Ssh { target, .. }) = (self.connection(), &self.reach) else {
            return Ok(None);
        };
        let mut c = Command::new(ssh_program());
        c.args(through(&p))
            .args(self.ssh_options("yes"))
            .args(["-T", "-oBatchMode=yes", "-W", to, "--", target])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        Ok(Some(c))
    }

    /// Connects once with everything `ssh` wants to ask.
    pub async fn sign_in(&self, asking: Asking) -> Result<(), HostError> {
        self.check()?;
        managed::check(Ability::Hosts).map_err(HostError::Invalid)?;
        let Reach::Ssh {
            target,
            known_hosts,
            ..
        } = &self.reach
        else {
            return Err(HostError::Invalid(format!(
                "{} is on this computer, and there is nothing to sign in to",
                self.name
            )));
        };
        if self.connection().is_some() {
            return Ok(());
        }
        let mut c = Command::new(ssh_program());
        // The keys of a machine Director made are known. For any other the
        // user compares the fingerprint, here as in a terminal. A key that
        // changed is an error in both.
        let unknown = if known_hosts.is_some() { "yes" } else { "ask" };
        c.args(self.ssh_options(unknown))
            .arg("-oClearAllForwardings=yes");
        match self.shared() {
            Some(p) => {
                private(&p)?;
                c.args(["-M", "-N", "-f"])
                    .arg(format!("-oControlPath={}", as_option(&p)))
                    .arg(format!("-oControlPersist={IDLE}"))
                    .arg("--")
                    .arg(target);
            }
            // Every shell there has it.
            None => {
                c.args(["-T", "--"]).arg(target).arg("exit");
            }
        }
        c.stdin(Stdio::null()).stdout(Stdio::null());
        if asking == Asking::App {
            self.asks(&mut c, false)?;
            c.stderr(Stdio::piped());
        }
        let mut child = c.kill_on_drop(true).spawn().map_err(|e| self.lost(&e))?;
        let err = child.stderr.take();
        let end = tokio::time::timeout(PATIENCE, child.wait())
            .await
            .map_err(|_| HostError::Unreachable {
                host: self.name.clone(),
                why: "nobody answered what ssh asked".into(),
            })??;
        if end.success() {
            return Ok(());
        }
        let mut said = Vec::new();
        if let Some(mut e) = err {
            let read = tokio::io::AsyncReadExt::read_to_end(&mut e, &mut said);
            let _ = tokio::time::timeout(Duration::from_secs(2), read).await;
        }
        let said = String::from_utf8_lossy(&said).trim().to_owned();
        Err(self.refusal(&said).unwrap_or_else(|| {
            let why = match said.lines().last() {
                Some(l) => l.trim().to_owned(),
                None => format!("ssh ended ({end})"),
            };
            HostError::Unreachable {
                host: self.name.clone(),
                why,
            }
        }))
    }

    /// Closes the connection. Tells whether there was one.
    pub async fn sign_out(&self) -> Result<bool, HostError> {
        let (Some(p), Reach::Ssh { target, .. }) = (self.connection(), &self.reach) else {
            return Ok(false);
        };
        let end = Command::new(ssh_program())
            .arg(format!("-oControlPath={}", as_option(&p)))
            .args(["-O", "exit", "--"])
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status();
        let end = tokio::time::timeout(Duration::from_secs(10), end)
            .await
            .map_err(|_| std::io::Error::other("ssh did not end the connection"))??;
        if !end.success() {
            return Err(std::io::Error::other("ssh could not end the connection").into());
        }
        Ok(true)
    }
}

/// What makes `ssh` go through the open connection.
fn through(p: &std::path::Path) -> [String; 2] {
    [
        format!("-oControlPath={}", as_option(p)),
        "-oControlMaster=no".to_owned(),
    ]
}

/// `ssh` puts something else for `%` and splits at spaces.
fn as_option(p: &std::path::Path) -> String {
    format!("\"{}\"", p.display().to_string().replace('%', "%%"))
}

#[cfg(unix)]
fn open(p: &std::path::Path) -> bool {
    match std::os::unix::net::UnixStream::connect(p) {
        Ok(_) => true,
        Err(e) => {
            // Its `ssh` was killed.
            if e.kind() == std::io::ErrorKind::ConnectionRefused {
                let _ = std::fs::remove_file(p);
            }
            false
        }
    }
}

#[cfg(not(unix))]
fn open(_: &std::path::Path) -> bool {
    false
}

/// Makes the folder of the socket, for this user alone: whoever opens the
/// socket is signed in.
fn private(p: &std::path::Path) -> Result<(), HostError> {
    if p.as_os_str().len() > LONGEST_SOCKET {
        return Err(HostError::Invalid(format!(
            "{} is too long for a socket; give Director a home with a shorter path",
            p.display()
        )));
    }
    let Some(dir) = p.parent() else {
        return Ok(());
    };
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// What `ssh` wants to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Question {
    /// Whether an unknown host key is the machine's.
    Trust,
    /// Yes or no.
    Confirm,
    /// Something to do, such as touching a key. There is nothing to answer.
    Notice,
    /// A passphrase or a password, which is the same the next time.
    Password,
    /// A code, a PIN, or anything else that may be good for once only.
    Once,
}

impl Question {
    /// `hint` is what `ssh` says in `SSH_ASKPASS_PROMPT`.
    pub fn of(prompt: &str, hint: Option<&str>) -> Self {
        let p = prompt.trim_end().to_lowercase();
        match hint {
            Some("none") => Self::Notice,
            Some("confirm") => Self::Confirm,
            _ if p.contains("(yes/no") => Self::Trust,
            _ if ["one-time", "otp", "code", "token", " pin "]
                .iter()
                .any(|w| p.contains(w)) =>
            {
                Self::Once
            }
            _ if p.contains("passphrase") || p.ends_with("password:") => Self::Password,
            _ => Self::Once,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_ssh_asks_is_told_apart() {
        let of = |p| Question::of(p, None);
        assert_eq!(
            of("Enter passphrase for key '/home/me/.ssh/id': "),
            Question::Password
        );
        assert_eq!(of("me@box's password: "), Question::Password);
        assert_eq!(of("(me@box) Password: "), Question::Password);
        assert_eq!(of("(me@box) Verification code: "), Question::Once);
        assert_eq!(of("(me@box) One-time password: "), Question::Once);
        assert_eq!(of("Enter PIN for ED25519-SK key /k: "), Question::Once);
        assert_eq!(of("(me@box) Favourite colour? "), Question::Once);
        assert_eq!(
            of("Are you sure you want to continue connecting (yes/no/[fingerprint])? "),
            Question::Trust
        );
        assert_eq!(
            Question::of("Confirm user presence for key", Some("none")),
            Question::Notice
        );
        assert_eq!(
            Question::of("Allow use of key?", Some("confirm")),
            Question::Confirm
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_connection_belongs_to_how_a_machine_is_reached() {
        let of = |target: &str| {
            let reach = Reach::Ssh {
                target: target.into(),
                port: None,
                identity: None,
                known_hosts: None,
                windows: false,
            };
            Host::new("box", reach).expect("host").shared()
        };
        assert!(of("me@a").is_some());
        assert_eq!(of("me@a"), of("me@a"));
        assert_ne!(of("me@a"), of("me@b"));
    }
}
