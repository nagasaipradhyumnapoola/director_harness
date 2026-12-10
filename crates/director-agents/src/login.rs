//! Existing subscriptions (§56): is the user signed in to an agent CLI?
//!
//! Director asks the CLI itself, through its own status command, and reads
//! only the exit code and whether the output says "not logged in". It never
//! opens the CLI's credential files or keychain entries, and it never shows
//! or stores what the CLI printed, which may name the account.

use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;

use crate::detect::locate;
use crate::registry::AgentSpec;
use crate::shim;

/// The status command of each CLI that has one. Probed, not verified
/// against every release: an unknown command reads as `Unknown`.
pub const STATUS_COMMANDS: &[(&str, &[&str])] = &[
    ("claude", &["auth", "status"]),
    ("codex", &["login", "status"]),
    ("cursor", &["status"]),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Login {
    SignedIn,
    SignedOut,
    /// The CLI has no status command Director knows, or its answer was not
    /// clear.
    Unknown,
    NotInstalled,
}

impl Login {
    pub const fn describe(self) -> &'static str {
        match self {
            Self::SignedIn => "signed in",
            Self::SignedOut => "signed out",
            Self::Unknown => "unknown",
            Self::NotInstalled => "not installed",
        }
    }
}

pub fn status_args(id: &str) -> Option<&'static [&'static str]> {
    STATUS_COMMANDS
        .iter()
        .find(|(a, _)| *a == id)
        .map(|(_, args)| *args)
}

/// Reads a status command's result. Only the words that say "signed out"
/// matter; the rest of the text is discarded.
pub fn classify(exit_ok: bool, output: &str) -> Login {
    let o = output.to_ascii_lowercase();
    let out_words = [
        "not logged in",
        "not signed in",
        "logged out",
        "not authenticated",
        "no credentials",
        "please log in",
        "please login",
        "run `codex login`",
    ];
    let unknown_words = [
        "unknown command",
        "unrecognized",
        "unexpected argument",
        "usage:",
    ];
    if out_words.iter().any(|w| o.contains(w)) {
        Login::SignedOut
    } else if unknown_words.iter().any(|w| o.contains(w)) {
        Login::Unknown
    } else if exit_ok {
        Login::SignedIn
    } else {
        Login::Unknown
    }
}

/// Asks the CLI. Times out after ten seconds, so a CLI that opens a
/// browser or waits for input cannot hang Director.
pub async fn status(spec: &AgentSpec) -> Login {
    let Some(exe) = locate(spec) else {
        return Login::NotInstalled;
    };
    let Some(args) = status_args(spec.id) else {
        return Login::Unknown;
    };
    let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    let mut cmd = shim::command(&exe, &args);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(10), cmd.output()).await {
        Ok(Ok(o)) => {
            let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&o.stderr));
            classify(o.status.success(), &text)
        }
        _ => Login::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_text_is_read_for_its_verdict_only() {
        assert_eq!(classify(true, "Logged in using ChatGPT"), Login::SignedIn);
        assert_eq!(classify(false, "Not logged in"), Login::SignedOut);
        assert_eq!(classify(true, "You are not signed in."), Login::SignedOut);
        assert_eq!(
            classify(false, "error: unrecognized subcommand 'auth'"),
            Login::Unknown
        );
        assert_eq!(classify(false, "boom"), Login::Unknown);
        assert!(status_args("codex").is_some());
        assert!(status_args("aider").is_none());
    }
}
