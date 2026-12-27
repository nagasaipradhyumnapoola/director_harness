//! What a project's work connects to outside Director: its Git repository,
//! its pull requests on GitHub or GitLab, and its issues on GitHub, GitLab,
//! Linear or Jira (parity rows O-F04 to O-F08, ADR-051).
//!
//! - `git`, `gh` and `glab` are the user's own, with the user's own logins.
//!   Director keeps no GitHub or GitLab token and reads none.
//! - Linear and Jira keys are the user's, in the OS keychain or the
//!   environment, never in a file.
//! - Google is signed in to with the user's own app there, for the bots they
//!   switch it on for. Director reads and drafts; it sends no mail.
//! - Everything here that reaches other people (push, open, merge, comment,
//!   move) happens only when the user asks for exactly that. A bot answers
//!   on its own, but only people its owner listed, and only where they asked.
//! - What comes back (titles, descriptions, comments) was written by other
//!   people. It is shown, and handed to an agent only marked as such.

pub mod accounts;
pub mod channels;
pub mod draft;
pub mod forge;
pub mod git;
pub mod google;
mod imessage;
pub mod issues;
mod jira;
pub mod landing;
mod lark;
mod linear;
pub mod links;
pub mod look;
pub mod mcp;
mod program;
pub mod schemas;
pub mod trouble;

pub use program::Programs;
pub use trouble::{Kind as TroubleKind, Trouble};

/// `s` cut to `max` characters.
pub(crate) fn cut(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}
