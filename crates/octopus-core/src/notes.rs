//! A line an agent leaves for the user about where it is, shown on its tile
//! (row O-B09): `octopus note "tests pass, now the docs"`. One per
//! workspace, or per terminal for who works in the project itself. A new one
//! takes the place of the old.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Set in every terminal Octopus opens: which one it is.
pub const TERMINAL: &str = "OCTOPUS_TERMINAL";
/// Set for the agent of a chat: which one it is.
pub const CHAT: &str = "OCTOPUS_CHAT";
/// Set in a terminal that was opened for an agent.
pub const AGENT: &str = "OCTOPUS_AGENT";
/// It has to be read at a glance.
const LONGEST: usize = 160;
/// Of a terminal nobody has any more.
const FORGOTTEN: Duration = Duration::from_secs(7 * 24 * 60 * 60);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub text: String,
    pub at: DateTime<Utc>,
}

/// Whose tile a note is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum On {
    /// A workspace, by the folder all of its project's are in.
    Workspace {
        project: String,
        name: String,
    },
    Terminal(String),
}

fn plain(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

impl On {
    /// Workspace `name` of the project whose workspaces are in `root`.
    pub fn workspace(root: &Path, name: &str) -> Option<Self> {
        Some(Self::Workspace {
            project: root.file_name()?.to_str()?.to_owned(),
            name: name.to_owned(),
        })
    }

    /// Who works in `folder`: the workspace it is in, or else the terminal
    /// or chat.
    pub fn here(home: &Path, folder: &Path, terminal: Option<&str>) -> Option<Self> {
        let within = || {
            let base = home.join("worktrees").canonicalize().ok()?;
            let at = folder.canonicalize().ok()?;
            let mut parts = at.strip_prefix(base).ok()?.components();
            let mut next = || Some(parts.next()?.as_os_str().to_str()?.to_owned());
            Some(Self::Workspace {
                project: next()?,
                name: next()?,
            })
        };
        within().or_else(|| terminal.map(|t| Self::Terminal(t.to_owned())))
    }

    fn file(&self, home: &Path) -> Option<PathBuf> {
        let (dir, name) = match self {
            Self::Workspace { project, name } => (project.as_str(), name),
            Self::Terminal(id) => ("terminals", id),
        };
        (plain(dir) && plain(name)).then(|| {
            let mut p = home.join("notes").join(dir).join(name);
            p.as_mut_os_string().push(".json");
            p
        })
    }
}

/// Leaves `text`; nothing takes the note away.
pub fn write(home: &Path, on: &On, text: &str) -> Result<Option<Note>, String> {
    let file = on.file(home).ok_or("that is no workspace or terminal")?;
    let words: Vec<&str> = text.split_whitespace().collect();
    let line: String = words
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    if line.is_empty() {
        clear(home, on);
        return Ok(None);
    }
    let text = match line.char_indices().nth(LONGEST) {
        Some((i, _)) => format!("{}…", line[..i].trim_end()),
        None => line,
    };
    let note = Note {
        text,
        at: Utc::now(),
    };
    let dir = file.parent().ok_or("no folder")?;
    let err = |e: std::io::Error| format!("{}: {e}", file.display());
    std::fs::create_dir_all(dir).map_err(err)?;
    if matches!(on, On::Terminal(_)) {
        sweep(dir);
    }
    // Its own name: two may write at the same moment.
    let new = file.with_extension(format!("{}.new", std::process::id()));
    let body = serde_json::to_vec(&note).map_err(|e| e.to_string())?;
    std::fs::write(&new, body).map_err(err)?;
    std::fs::rename(&new, &file).map_err(err)?;
    Ok(Some(note))
}

fn sweep(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let age = e.metadata().and_then(|m| m.modified()).map(|t| t.elapsed());
        if matches!(age, Ok(Ok(a)) if a > FORGOTTEN) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

pub fn read(home: &Path, on: &On) -> Option<Note> {
    let b = std::fs::read(on.file(home)?).ok()?;
    serde_json::from_slice(&b).ok()
}

pub fn clear(home: &Path, on: &On) {
    if let Some(f) = on.file(home) {
        let _ = std::fs::remove_file(f);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_note_is_one_short_line_on_the_tile_of_who_wrote_it() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let deep = home.join("worktrees/abc/claude-1/src");
        std::fs::create_dir_all(&deep).unwrap();
        let mine = On::here(home, &deep, Some("t1")).unwrap();
        assert_eq!(
            Some(&mine),
            On::workspace(&home.join("worktrees/abc"), "claude-1").as_ref()
        );
        let n = write(home, &mine, " tests\n\x1b[31m pass ").unwrap();
        assert_eq!(n.as_ref().map(|n| n.text.as_str()), Some("tests [31m pass"));
        assert_eq!(read(home, &mine), n);
        let long = write(home, &mine, &"é".repeat(500)).unwrap().unwrap();
        assert_eq!(long.text.chars().count(), LONGEST + 1);
        assert_eq!(write(home, &mine, "  ").unwrap(), None);
        assert_eq!(read(home, &mine), None);

        let t = On::here(home, tmp.path(), Some("t1")).unwrap();
        assert_eq!(t, On::Terminal("t1".into()));
        assert_eq!(On::here(home, tmp.path(), None), None);
        for bad in ["../x", "", ".hidden", "a/b"] {
            assert!(
                write(home, &On::Terminal(bad.into()), "x").is_err(),
                "{bad}"
            );
        }
    }
}
