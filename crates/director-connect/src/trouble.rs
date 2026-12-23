//! What went wrong with `git`, `gh`, `glab` or a tracker, and what to do
//! about it (parity row O-F08).

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::cut;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    NotInstalled,
    NotSignedIn,
    /// Signed in, without a permission this needs.
    MissingScope,
    /// The organisation wants single sign-on for this login.
    SingleSignOn,
    RateLimited,
    /// No such repository, pull request or issue, or no right to see it.
    NotFound,
    /// The branch has no pull request.
    NoPullRequest,
    /// The remote has work this branch does not.
    Behind,
    /// A branch rule or a required check forbids it.
    Protected,
    Conflict,
    Network,
    TimedOut,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Trouble {
    pub kind: Kind,
    pub program: String,
    /// In plain words.
    pub message: String,
    /// What the user can do, when Director knows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    /// When a limit resets.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<DateTime<Utc>>,
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)?;
        if let Some(t) = self.resets_at {
            write!(
                f,
                " It resets at {}.",
                t.with_timezone(&chrono::Local).format("%H:%M")
            )?;
        }
        if let Some(x) = &self.fix {
            write!(f, " {x}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Trouble {}

impl Trouble {
    pub(crate) fn new(kind: Kind, program: &str, message: impl Into<String>) -> Self {
        Self {
            kind,
            program: program.to_owned(),
            message: message.into(),
            fix: None,
            resets_at: None,
        }
    }

    pub(crate) fn fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }

    pub(crate) fn other(program: &str, message: impl Into<String>) -> Self {
        Self::new(Kind::Other, program, message)
    }

    pub(crate) fn not_installed(program: &str) -> Self {
        let t = Self::new(
            Kind::NotInstalled,
            program,
            format!("`{program}` is not installed, or not on PATH."),
        );
        match program {
            "gh" => t.fix("Install it from https://cli.github.com, then run `gh auth login`."),
            "glab" => t.fix(
                "Install it from https://gitlab.com/gitlab-org/cli, then run `glab auth login`.",
            ),
            _ => t.fix("Install it from https://git-scm.com."),
        }
    }

    pub(crate) fn timed_out(program: &str, limit: Duration) -> Self {
        Self::new(
            Kind::TimedOut,
            program,
            format!("`{program}` did not answer in {} seconds.", limit.as_secs()),
        )
    }

    /// Reads what a program printed as it failed.
    pub(crate) fn read(program: &str, stderr: &str) -> Self {
        let low = stderr.to_ascii_lowercase();
        let has = |any: &[&str]| any.iter().any(|p| low.contains(p));
        let login = match program {
            "glab" => "Run `glab auth login`.",
            "git" => "Sign in as you do in a terminal (a credential helper or an SSH key).",
            _ => "Run `gh auth login`.",
        };
        let said = cut(
            stderr
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with("hint:"))
                .unwrap_or("it failed without saying why"),
            300,
        );
        // The most particular first: a scope error also says "HTTP 403".
        if has(&[
            "rate limit",
            "http 429",
            "too many requests",
            "abuse detection",
        ]) {
            Self::new(
                Kind::RateLimited,
                program,
                if has(&["secondary", "abuse detection"]) {
                    "Too many requests in a short time; the server asks for a pause."
                } else {
                    "The hourly API allowance is used up."
                },
            )
        } else if has(&["saml", "single sign-on", "sso authorization"]) {
            Self::new(
                Kind::SingleSignOn,
                program,
                "The organisation requires single sign-on for this login.",
            )
            .fix("Authorise the login for the organisation, then try again.")
        } else if has(&[
            "required scopes",
            "missing required scope",
            "insufficient_scope",
        ]) {
            let scope = low
                .split("required scopes")
                .nth(1)
                .and_then(|r| r.split('[').nth(1))
                .and_then(|r| r.split(']').next())
                .map(|s| s.replace(['\'', '"'], ""))
                .filter(|s| {
                    !s.is_empty()
                        && s.chars()
                            .all(|c| c.is_ascii_alphanumeric() || ":_, ".contains(c))
                });
            let t = Self::new(
                Kind::MissingScope,
                program,
                "The login lacks a permission this needs.",
            );
            match (program, scope) {
                ("gh", Some(s)) => t.fix(format!(
                    "Run `gh auth refresh -s {}`.",
                    s.replace(", ", ",")
                )),
                _ => t.fix(login),
            }
        } else if has(&[
            "not logged in",
            "gh auth login",
            "glab auth login",
            "http 401",
            "401 unauthorized",
            "bad credentials",
            "authentication failed",
            "could not read username",
            "terminal prompts disabled",
            "permission denied (publickey",
        ]) {
            Self::new(
                Kind::NotSignedIn,
                program,
                format!("`{program}` is not signed in here."),
            )
            .fix(login)
        } else if has(&[
            "no pull requests found",
            "no open merge request",
            "no merge request",
        ]) {
            Self::new(
                Kind::NoPullRequest,
                program,
                "This branch has no pull request yet.",
            )
        } else if has(&["protected branch", "gh006", "gh013", "not allowed to push"]) {
            Self::new(
                Kind::Protected,
                program,
                format!("A rule of the repository forbids it: {said}"),
            )
        } else if has(&["stale info", "non-fast-forward", "fetch first"]) {
            Self::new(
                Kind::Behind,
                program,
                "The remote branch has commits this one does not.",
            )
            .fix("Fetch and look at them first.")
        } else if has(&["conflict"]) {
            Self::new(Kind::Conflict, program, said)
        } else if has(&[
            "could not resolve host",
            "error connecting to",
            "connection refused",
            "no such host",
            "network is unreachable",
        ]) {
            Self::new(Kind::Network, program, "The server could not be reached.")
                .fix("Check the connection, then try again.")
        } else if has(&[
            "http 404",
            "404 not found",
            "could not resolve to a",
            "repository not found",
        ]) {
            Self::new(
                Kind::NotFound,
                program,
                "It does not exist, or this login may not see it.",
            )
        } else {
            Self::other(program, said)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_explained_with_what_to_do() {
        let k = |p: &str, s: &str| Trouble::read(p, s);
        let t = k(
            "gh",
            "GraphQL: API rate limit exceeded for user ID 1. (HTTP 403)",
        );
        assert_eq!(t.kind, Kind::RateLimited);
        assert!(t.message.contains("allowance"));
        let t = k("gh", "HTTP 403: You have exceeded a secondary rate limit");
        assert!(t.message.contains("pause"), "{t}");
        let t = k(
            "gh",
            "error: your authentication token is missing required scopes [read:project]\nTo request it, run:  gh auth refresh -s read:project",
        );
        assert_eq!(t.kind, Kind::MissingScope);
        assert_eq!(
            t.fix.as_deref(),
            Some("Run `gh auth refresh -s read:project`.")
        );
        // Text from a server never becomes a command to run.
        let t = k("gh", "missing required scopes [x; rm -rf ~]");
        assert_eq!(t.fix.as_deref(), Some("Run `gh auth login`."));
        for (p, s, want) in [
            (
                "gh",
                "To get started with GitHub CLI, please run:  gh auth login",
                Kind::NotSignedIn,
            ),
            (
                "git",
                "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
                Kind::NotSignedIn,
            ),
            (
                "gh",
                "no pull requests found for branch \"x\"",
                Kind::NoPullRequest,
            ),
            (
                "git",
                " ! [rejected] a -> a (stale info)\nerror: failed to push some refs",
                Kind::Behind,
            ),
            (
                "git",
                "remote: error: GH006: Protected branch update failed",
                Kind::Protected,
            ),
            (
                "gh",
                "GraphQL: Could not resolve to a Repository with the name 'a/b'.",
                Kind::NotFound,
            ),
            ("gh", "error connecting to api.github.com", Kind::Network),
            (
                "gh",
                "Resource protected by organization SAML enforcement. (HTTP 403)",
                Kind::SingleSignOn,
            ),
            ("git", "", Kind::Other),
        ] {
            assert_eq!(k(p, s).kind, want, "{s}");
        }
    }
}
