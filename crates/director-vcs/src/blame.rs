//! Who wrote each line (parity row O-F03): a blame over native versions.
//!
//! A version records who made it (`user`, `director`, `agent:<name>`), so
//! following each line back to the version that brought it in says whether
//! a person or an agent wrote it. Lines changed since the last version are
//! not in any version yet, and no author is claimed for them.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Utc};
use director_tools::Workspace;
use serde::Serialize;
use similar::{Algorithm, DiffOp, capture_diff_slices};

use crate::{ObjectId, ProjectVersion, Vcs, VcsError};

/// Files with more lines than this are not blamed: the walk compares the
/// whole file at every version that changed it.
pub const MAX_LINES: usize = 50_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BlameLine {
    /// Counted from 1.
    pub line: usize,
    pub text: String,
    /// The version that brought the line in; `None` when it is only in the
    /// working tree.
    pub version: Option<String>,
    /// `user`, `director`, `agent:<name>`, or `None` with no version.
    pub by: Option<String>,
    pub at: Option<DateTime<Utc>>,
    pub description: Option<String>,
}

impl BlameLine {
    /// Whether an agent wrote it; `None` when nobody recorded who did.
    pub fn agent(&self) -> Option<bool> {
        self.by.as_deref().map(|b| b.starts_with("agent:"))
    }
}

/// For each line of `new`, the line of `old` it is the same as.
fn same_lines(old: &[&str], new: &[&str]) -> Vec<Option<usize>> {
    let mut out = vec![None; new.len()];
    for op in capture_diff_slices(Algorithm::Myers, old, new) {
        if let DiffOp::Equal {
            old_index,
            new_index,
            len,
        } = op
        {
            for i in 0..len {
                out[new_index + i] = Some(old_index + i);
            }
        }
    }
    out
}

impl Vcs {
    /// The text of `path` in version `id`, if it is there and is text.
    fn text_in(&self, id: &ObjectId, path: &str) -> Result<Option<String>, VcsError> {
        match self.file_at(&id.to_string(), path) {
            Ok(b) => Ok(String::from_utf8(b).ok()),
            Err(VcsError::Unknown(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Every version reachable from `head`, each after all its children.
    /// By parents, not by time: two computers' clocks may disagree.
    fn children_first(&self, head: ObjectId) -> Result<Vec<(ObjectId, ProjectVersion)>, VcsError> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        // The second time a version is met, its ancestors are all out.
        let mut stack = vec![(head, None)];
        while let Some((id, done)) = stack.pop() {
            if let Some(v) = done {
                out.push((id, v));
                continue;
            }
            if !seen.insert(id) {
                continue;
            }
            let v = self.version(&id)?;
            let parents = v.parents.clone();
            stack.push((id, Some(v)));
            stack.extend(
                parents
                    .into_iter()
                    .filter(|p| !seen.contains(p))
                    .map(|p| (p, None)),
            );
        }
        out.reverse();
        Ok(out)
    }

    /// Who wrote each line of `path` as it is in the working tree now.
    pub fn blame(&self, ws: &Workspace, path: &str) -> Result<Vec<BlameLine>, VcsError> {
        let path = director_tools::normalize_protected(path);
        let bytes = self
            .bytes_of(ws, None, &path)?
            .ok_or_else(|| VcsError::Unknown(path.clone()))?;
        let text = String::from_utf8(bytes)
            .map_err(|_| VcsError::Unknown(format!("{path} is not text")))?;
        let now: Vec<&str> = text.lines().collect();
        if now.len() > MAX_LINES {
            return Err(VcsError::Unknown(format!(
                "{path} has more than {MAX_LINES} lines"
            )));
        }
        let mut found: Vec<Option<ObjectId>> = vec![None; now.len()];

        // Per version still to look at: which of its lines are which of
        // ours. A version is looked at once, after every version it is a
        // parent of.
        type Pending = HashMap<ObjectId, BTreeMap<usize, Vec<usize>>>;
        let mut pending: Pending = HashMap::new();
        if let Some(head) = self.head()?
            && let Some(old) = self.text_in(&head, &path)?
        {
            let old: Vec<&str> = old.lines().collect();
            let mut wanted: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
            for (i, from) in same_lines(&old, &now).into_iter().enumerate() {
                if let Some(o) = from {
                    wanted.entry(o).or_default().push(i);
                }
            }
            if !wanted.is_empty() {
                pending.insert(head, wanted);
            }
            for (id, v) in self.children_first(head)? {
                let Some(mut wanted) = pending.remove(&id) else {
                    if pending.is_empty() {
                        break;
                    }
                    continue;
                };
                let here = self.text_in(&id, &path)?.unwrap_or_default();
                let here: Vec<&str> = here.lines().collect();
                for parent in &v.parents {
                    if wanted.is_empty() {
                        break;
                    }
                    let Some(before) = self.text_in(parent, &path)? else {
                        continue;
                    };
                    let before: Vec<&str> = before.lines().collect();
                    let same = same_lines(&before, &here);
                    let of_parent = pending.entry(*parent).or_default();
                    // A line a parent already had was not written here.
                    wanted.retain(|line, ours| match same.get(*line).copied().flatten() {
                        Some(b) => {
                            of_parent.entry(b).or_default().append(ours);
                            false
                        }
                        None => true,
                    });
                }
                for ours in wanted.into_values().flatten() {
                    found[ours] = Some(id);
                }
                pending.retain(|_, w| !w.is_empty());
            }
        }

        let mut versions = HashMap::new();
        for id in found.iter().flatten() {
            if !versions.contains_key(id) {
                versions.insert(*id, self.version(id)?);
            }
        }
        Ok(now
            .iter()
            .zip(found)
            .enumerate()
            .map(|(i, (text, id))| {
                let v = id.and_then(|id| versions.get(&id));
                BlameLine {
                    line: i + 1,
                    text: (*text).to_owned(),
                    version: id.map(|id| id.to_string()),
                    by: v.map(|v| v.created_by.clone()),
                    at: v.map(|v| v.created_at),
                    description: v.map(|v| v.description.clone()),
                }
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Checkpoint, CheckpointKind};

    #[test]
    fn lines_are_followed_to_the_version_and_author_that_wrote_them() {
        let t = tempfile::tempdir().expect("tmp");
        let repo = t.path().join("repo");
        std::fs::create_dir_all(&repo).expect("mkdir");
        let ws = Workspace::new(&repo).expect("ws");
        let vcs = Vcs::init(&t.path().join("vcs")).expect("init");
        let put = |text: &str, by: &str| {
            std::fs::write(repo.join("a.txt"), text).expect("write");
            let mut cp = Checkpoint::new(CheckpointKind::User, by);
            cp.created_by = by.to_owned();
            vcs.checkpoint(&ws, cp).expect("checkpoint").id
        };
        let one = put("a\nb\nc\n", "user");
        let two = put("a\nB\nc\nd\n", "agent:codex");
        // A line moved down by one written above it keeps its author.
        let three = put("top\na\nB\nc\nd\n", "user");
        std::fs::write(repo.join("a.txt"), "top\na\nB\nc\nd\nnew\n").expect("write");

        let b = vcs.blame(&ws, "a.txt").expect("blame");
        let who: Vec<(&str, Option<&str>)> = b
            .iter()
            .map(|l| (l.text.as_str(), l.by.as_deref()))
            .collect();
        assert_eq!(
            who,
            [
                ("top", Some("user")),
                ("a", Some("user")),
                ("B", Some("agent:codex")),
                ("c", Some("user")),
                ("d", Some("agent:codex")),
                ("new", None),
            ]
        );
        assert_eq!(b[0].version.as_deref(), Some(three.to_string().as_str()));
        assert_eq!(b[1].version.as_deref(), Some(one.to_string().as_str()));
        assert_eq!(b[2].version.as_deref(), Some(two.to_string().as_str()));
        assert_eq!(
            b.iter().map(BlameLine::agent).collect::<Vec<_>>(),
            [
                Some(false),
                Some(false),
                Some(true),
                Some(false),
                Some(true),
                None
            ]
        );
        assert!(vcs.blame(&ws, "missing.txt").is_err());
    }
}
