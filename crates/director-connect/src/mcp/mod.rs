//! MCP servers that need something of the user's: a value kept in the OS
//! keychain, or a sign-in (ADR-070). Agents talk to `director mcp bridge`,
//! which has it; they do not.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub mod bridge;
pub mod list;
pub mod sign_in;
pub mod vault;
pub mod views;

/// How a server did when it was last used, for the user to see.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub at: chrono::DateTime<chrono::Utc>,
    /// Why it cannot be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<usize>,
}

fn seen_file(home: &Path, name: &str) -> PathBuf {
    home.join("mcp").join("seen").join(format!("{name}.json"))
}

pub fn seen(home: &Path, name: &str) -> Option<Seen> {
    let b = std::fs::read(seen_file(home, name)).ok()?;
    serde_json::from_slice(&b).ok()
}

/// Notes how it went. Nothing depends on it, so it may fail.
pub fn note(home: &Path, name: &str, r: &Result<Option<usize>, String>) {
    let s = Seen {
        at: chrono::Utc::now(),
        problem: r.as_ref().err().map(|e| crate::cut(e, 400).to_string()),
        // An agent that only used it did not count them.
        tools: r
            .as_ref()
            .ok()
            .and_then(|n| n.or_else(|| seen(home, name)?.tools)),
    };
    let f = seen_file(home, name);
    if let (Some(d), Ok(b)) = (f.parent(), serde_json::to_vec(&s)) {
        let _ = std::fs::create_dir_all(d).and_then(|()| std::fs::write(&f, b));
    }
}

pub fn forget(home: &Path, name: &str) {
    let _ = std::fs::remove_file(seen_file(home, name));
}

/// For these servers: no redirects, as a token is for the one it was made
/// for, and no limit on an answer, as a tool may take long.
fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("director")
        .build()
        .map_err(|e| e.to_string())
}

/// What is said of a server that could not be reached.
fn unreachable(e: reqwest::Error) -> String {
    let what = if e.is_timeout() {
        "it did not answer in time"
    } else {
        "it cannot be reached"
    };
    let mut why = String::new();
    let mut at: Option<&dyn std::error::Error> = std::error::Error::source(&e);
    while let Some(x) = at {
        why = x.to_string();
        at = x.source();
    }
    if why.is_empty() {
        what.into()
    } else {
        format!("{what}: {why}")
    }
}
