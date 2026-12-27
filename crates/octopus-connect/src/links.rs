//! Which issue a branch is about. Kept in the project's state folder, so a
//! repository cannot claim an issue for itself.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::issues::{Issue, Tracker};

const FILE: &str = "issue-links.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub tracker: Tracker,
    pub key: String,
    pub title: String,
    pub url: String,
}

impl From<&Issue> for Link {
    fn from(i: &Issue) -> Self {
        Self {
            tracker: i.tracker,
            key: i.key.clone(),
            title: i.title.clone(),
            url: i.url.clone(),
        }
    }
}

/// By branch.
pub fn load(state: &Path) -> Result<BTreeMap<String, Link>, String> {
    match std::fs::read(state.join(FILE)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{FILE}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!("{FILE}: {e}")),
    }
}

/// Links `branch` to an issue, or with `None` to nothing.
pub fn set(state: &Path, branch: &str, link: Option<Link>) -> Result<(), String> {
    let mut all = load(state)?;
    match link {
        Some(l) => all.insert(branch.to_owned(), l),
        None => all.remove(branch),
    };
    std::fs::create_dir_all(state).map_err(|e| e.to_string())?;
    let tmp = state.join(format!("{FILE}.new"));
    let bytes = serde_json::to_vec_pretty(&all).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, bytes)
        .and_then(|()| std::fs::rename(&tmp, state.join(FILE)))
        .map_err(|e| format!("{FILE}: {e}"))
}
