//! Repositories that a task is often over, saved by name (parity row
//! O-B04). They are the user's, so they are in Director's home and not in
//! one of the projects.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::together::{MOST, same};

pub const FILE: &str = "groups.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub name: String,
    pub repos: Vec<PathBuf>,
}

impl Group {
    /// The others of the group, for a task that `repo` leads; nothing when
    /// `repo` is not in it.
    pub fn beside(&self, repo: &Path) -> Option<Vec<PathBuf>> {
        let others: Vec<PathBuf> = self
            .repos
            .iter()
            .filter(|r| !same(r, repo))
            .cloned()
            .collect();
        (others.len() < self.repos.len()).then_some(others)
    }
}

pub fn load(home: &Path) -> Result<Vec<Group>, String> {
    match std::fs::read(home.join(FILE)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{FILE}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{FILE}: {e}")),
    }
}

fn save(home: &Path, all: &[Group]) -> Result<(), String> {
    std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
    let part = home.join(format!("{FILE}.part"));
    let text = serde_json::to_vec_pretty(all).map_err(|e| e.to_string())?;
    std::fs::write(&part, text)
        .and_then(|()| std::fs::rename(&part, home.join(FILE)))
        .map_err(|e| format!("{FILE}: {e}"))
}

/// Saves a group, in the place of one of that name.
pub fn put(home: &Path, name: &str, repos: &[PathBuf]) -> Result<Group, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
        return Err("a name is 1 to 60 characters, none of them control characters".into());
    }
    let mut its: Vec<PathBuf> = Vec::new();
    for r in repos {
        // As they are found from anywhere.
        let r = std::path::absolute(r).map_err(|e| format!("{}: {e}", r.display()))?;
        if !r.is_dir() {
            return Err(format!("{} is not a folder", r.display()));
        }
        if !its.iter().any(|i| same(i, &r)) {
            its.push(r);
        }
    }
    if !(2..=MOST).contains(&its.len()) {
        return Err(format!("a group has 2 to {MOST} repositories"));
    }
    let g = Group {
        name: name.into(),
        repos: its,
    };
    let mut all = load(home)?;
    all.retain(|x| x.name != g.name);
    all.push(g.clone());
    all.sort_by_key(|x| x.name.to_lowercase());
    save(home, &all)?;
    Ok(g)
}

/// Whether there was one of that name.
pub fn remove(home: &Path, name: &str) -> Result<bool, String> {
    let mut all = load(home)?;
    let before = all.len();
    all.retain(|x| x.name != name);
    let had = all.len() < before;
    if had {
        save(home, &all)?;
    }
    Ok(had)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_is_saved_once_by_name_and_led_by_any_of_it() {
        let t = tempfile::tempdir().expect("tmp");
        let home = t.path().join("home");
        let dirs: Vec<PathBuf> = ["app", "api", "docs"]
            .iter()
            .map(|n| t.path().join(n))
            .collect();
        for d in &dirs {
            std::fs::create_dir_all(d).expect("mkdir");
        }
        assert!(load(&home).expect("none").is_empty());
        put(&home, " Shop ", &dirs).expect("put");
        // The same folder said twice is one.
        let twice = [dirs[0].clone(), t.path().join("docs/../app")];
        assert!(put(&home, "one", &twice).is_err());
        assert!(put(&home, "gone", &[dirs[0].clone(), t.path().join("no")]).is_err());
        assert!(put(&home, "", &dirs).is_err());
        put(&home, "Shop", &dirs[..2]).expect("again");
        let all = load(&home).expect("load");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].repos.len(), 2);
        let beside = all[0].beside(&dirs[1]).expect("in it");
        assert_eq!(beside, [std::path::absolute(&dirs[0]).expect("abs")]);
        assert_eq!(all[0].beside(&dirs[2]), None);
        assert!(remove(&home, "Shop").expect("remove"));
        assert!(!remove(&home, "Shop").expect("remove"));
    }
}
