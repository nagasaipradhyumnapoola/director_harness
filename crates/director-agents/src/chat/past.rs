//! The conversations an agent has had, as it lists them itself (row O-A15).
//! Its files are not read: each agent keeps them in a way of its own.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use super::wire::{Ear, METHOD_NOT_FOUND, Peer};
use super::{AUTH_REQUIRED, Launch, PROTOCOL, cut, hello, within};
use crate::sessions::valid_id;

/// The most that are listed, and the most pages they are asked for in.
const MOST: usize = 500;
const PAGES: usize = 20;
const ANSWER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Past {
    pub id: String,
    pub title: Option<String>,
    pub folder: PathBuf,
    /// When it last went on, as the agent writes it.
    pub at: Option<String>,
}

/// Nobody is there to answer the agent while it only makes a list.
struct Deaf;

impl Ear for Deaf {
    fn told(&self, _: &str, _: &Value) {}
    fn asked(&self, peer: &Peer, id: Value, _: &str, _: &Value) {
        peer.refuse(&id, METHOD_NOT_FOUND, "only a list is made");
    }
}

fn read(v: &Value) -> Option<Past> {
    let id = v["sessionId"].as_str().filter(|i| valid_id(i))?;
    let folder = PathBuf::from(v["cwd"].as_str()?);
    let line = |k: &str, most: usize| {
        let t = v[k].as_str()?.lines().find(|l| !l.trim().is_empty())?;
        Some(cut(t.trim(), most).into_owned())
    };
    folder.is_absolute().then(|| Past {
        id: id.to_owned(),
        title: line("title", 200),
        folder,
        at: line("updatedAt", 40),
    })
}

/// Asks the agent that `l` starts, in `folder`, for all it had anywhere.
pub async fn past(l: &Launch, folder: &Path) -> Result<Vec<Past>, String> {
    let mut c = crate::shim::command(&l.exe, &l.args);
    c.envs(l.env.iter().map(|(k, v)| (k, v)))
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    c.process_group(0);
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    let (Some(i), Some(o)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("it was not started".into());
    };
    let peer = Peer::new(o, i, Deaf);
    let r = tokio::time::timeout(ANSWER * 2, ask(&peer)).await;
    if let Some(pid) = child.id() {
        director_tools::kill_tree(pid).await;
    }
    peer.close();
    r.unwrap_or_else(|_| Err("it takes too long to make its list".into()))
}

async fn ask(peer: &Peer) -> Result<Vec<Past>, String> {
    let hi = within(ANSWER, peer.call("initialize", hello()))
        .await
        .map_err(|f| f.message)?;
    if hi["protocolVersion"].as_u64() != Some(PROTOCOL) {
        return Err("it speaks another version of ACP".into());
    }
    if hi["agentCapabilities"]["sessionCapabilities"]["list"].is_null() {
        return Err("it does not tell which conversations it had".into());
    }
    let mut out: Vec<Past> = Vec::new();
    let mut params = json!({});
    for _ in 0..PAGES {
        let v = within(ANSWER, peer.call("session/list", params))
            .await
            .map_err(|f| {
                if f.code == AUTH_REQUIRED {
                    "you have to sign in to it first".to_owned()
                } else {
                    f.message
                }
            })?;
        let all = v["sessions"].as_array().into_iter().flatten();
        out.extend(all.filter_map(read));
        match v["nextCursor"].as_str() {
            Some(c) if out.len() < MOST => params = json!({ "cursor": c }),
            _ => break,
        }
    }
    out.truncate(MOST);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_can_be_gone_on_with_is_listed() {
        let here = std::env::temp_dir();
        let one = |id: &str, cwd: &Value| {
            read(
                &json!({"sessionId": id, "cwd": cwd, "title": "\n Fix it \nnow", "updatedAt": "2026-12-24T10:00:00Z"}),
            )
        };
        let p = one("sess_1", &json!(here)).expect("one");
        assert_eq!(
            (p.title.as_deref(), p.at.as_deref()),
            (Some("Fix it"), Some("2026-12-24T10:00:00Z"))
        );
        assert_eq!(one("../up", &json!(here)), None);
        assert_eq!(one("a", &json!("rel/ative")), None);
        assert_eq!(one("a", &json!(null)), None);
        let bare = read(&json!({"sessionId": "b", "cwd": here})).expect("bare");
        assert!(bare.title.is_none() && bare.at.is_none());
    }
}
