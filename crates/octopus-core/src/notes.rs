//! A line an agent leaves for the user about where it is, shown on its tile
//! (row O-B09): `octopus note "tests pass, now the docs"`. One per
//! workspace, or per terminal for who works in the project itself. A new one
//! takes the place of the old.
//!
//! Beside the line there are values with a name, `octopus note --set
//! tests=12/40 --for 10m`. Each is replaced by itself, and one that is not
//! renewed in its time is no longer shown, since nobody stands behind it.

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

/// They stand beside each other in one row.
const MOST_VALUES: usize = 8;
const LONGEST_NAME: usize = 24;
const LONGEST_VALUE: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// Empty when there are values alone.
    pub text: String,
    pub at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Value {
    pub name: String,
    pub value: String,
    /// Not shown any more from then on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<DateTime<Utc>>,
}

impl Note {
    /// What the row of an agent has room for: the line, or else the values.
    pub fn brief(&self) -> String {
        if !self.text.is_empty() {
            return self.text.clone();
        }
        let all: Vec<String> = self
            .values
            .iter()
            .map(|v| format!("{} {}", v.name, v.value))
            .collect();
        all.join(", ")
    }
}

/// `text` as one line that moves nothing on a screen.
fn line(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let all = words.join(" ");
    all.chars().filter(|c| !c.is_control()).collect()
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

/// Leaves `text` beside the values that are there; nothing takes the whole
/// note away.
pub fn write(home: &Path, on: &On, text: &str) -> Result<Option<Note>, String> {
    let line = line(text);
    if line.is_empty() {
        on.file(home).ok_or("that is no workspace or terminal")?;
        clear(home, on);
        return Ok(None);
    }
    let text = match line.char_indices().nth(LONGEST) {
        Some((i, _)) => format!("{}…", line[..i].trim_end()),
        None => line,
    };
    change(home, on, |n| {
        n.text = text;
        Ok(())
    })
}

/// Sets values by name, for as long as `lasts`; an empty one goes. The line
/// that is there stays.
pub fn set(
    home: &Path,
    on: &On,
    values: &[(String, String)],
    lasts: Option<Duration>,
) -> Result<Option<Note>, String> {
    let until = lasts
        .map(|d| chrono::TimeDelta::from_std(d).ok())
        .map(|d| d.and_then(|d| Utc::now().checked_add_signed(d)))
        .map(|at| at.ok_or("that is too long"))
        .transpose()?;
    change(home, on, |n| {
        for (name, value) in values {
            let (name, value) = (line(name), line(value));
            if name.is_empty() || name.chars().count() > LONGEST_NAME {
                return Err(format!("a name has 1 to {LONGEST_NAME} characters"));
            }
            if value.chars().count() > LONGEST_VALUE {
                return Err(format!(
                    "{name}: a value has at most {LONGEST_VALUE} characters"
                ));
            }
            let there = n.values.iter().position(|v| v.name == name);
            match (there, value.is_empty()) {
                (Some(i), true) => {
                    n.values.remove(i);
                }
                (None, true) => {}
                // It keeps its place, so that the row does not jump.
                (Some(i), false) => n.values[i] = Value { name, value, until },
                (None, false) => n.values.push(Value { name, value, until }),
            }
        }
        if n.values.len() > MOST_VALUES {
            return Err(format!("there is room for {MOST_VALUES} values"));
        }
        Ok(())
    })
}

/// Changes the note as it is now, while nobody else does.
fn change(
    home: &Path,
    on: &On,
    f: impl FnOnce(&mut Note) -> Result<(), String>,
) -> Result<Option<Note>, String> {
    let file = on.file(home).ok_or("that is no workspace or terminal")?;
    let dir = file.parent().ok_or("no folder")?;
    let locks = home.join("notes");
    std::fs::create_dir_all(&locks).map_err(|e| format!("{}: {e}", locks.display()))?;
    let turn = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(locks.join(".lock"))
        .map_err(|e| e.to_string())?;
    turn.lock().map_err(|e| e.to_string())?;
    let mut note = read(home, on).unwrap_or_else(|| Note {
        text: String::new(),
        at: Utc::now(),
        values: Vec::new(),
    });
    f(&mut note)?;
    note.at = Utc::now();
    if note.text.is_empty() && note.values.is_empty() {
        clear(home, on);
        return Ok(None);
    }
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

/// The note as it holds now, without values whose time is over.
pub fn read(home: &Path, on: &On) -> Option<Note> {
    let b = std::fs::read(on.file(home)?).ok()?;
    let mut n: Note = serde_json::from_slice(&b).ok()?;
    let now = Utc::now();
    n.values.retain(|v| v.until.is_none_or(|t| t > now));
    (!n.text.is_empty() || !n.values.is_empty()).then_some(n)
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
        let one = |k: &str, v: &str| [(k.to_owned(), v.to_owned())];
        write(home, &t, "testing").unwrap();
        set(home, &t, &one("tests", "1/9"), None).unwrap();
        set(home, &t, &one("cost", "$2"), Some(Duration::ZERO)).unwrap();
        let n = set(home, &t, &one("tests", "2/9"), None).unwrap().unwrap();
        assert_eq!(
            (n.text.as_str(), n.brief().as_str()),
            ("testing", "testing")
        );
        let n = read(home, &t).unwrap();
        assert_eq!(n.values.len(), 1, "the time of the other is over");
        assert_eq!((&*n.values[0].name, &*n.values[0].value), ("tests", "2/9"));
        // A new line leaves the values, and an empty value goes.
        let n = write(home, &t, "still testing").unwrap().unwrap();
        assert_eq!(n.values.len(), 1);
        assert!(set(home, &t, &one("", "x"), None).is_err());
        assert!(set(home, &t, &one("x", &"y".repeat(41)), None).is_err());
        let many: Vec<_> = (0..9).map(|i| (format!("v{i}"), "1".to_owned())).collect();
        assert!(set(home, &t, &many, None).is_err());
        assert_eq!(read(home, &t).unwrap().values.len(), 1, "nothing half done");
        let n = set(home, &t, &one("tests", ""), None).unwrap().unwrap();
        assert!(n.values.is_empty());
        write(home, &t, "").unwrap();
        let n = set(home, &t, &one("tests", "3/9"), None).unwrap().unwrap();
        assert_eq!(n.brief(), "tests 3/9");
        set(home, &t, &one("tests", ""), None).unwrap();
        assert_eq!(read(home, &t), None);
        assert_eq!(On::here(home, tmp.path(), None), None);
        for bad in ["../x", "", ".hidden", "a/b"] {
            assert!(
                write(home, &On::Terminal(bad.into()), "x").is_err(),
                "{bad}"
            );
        }
    }
}
