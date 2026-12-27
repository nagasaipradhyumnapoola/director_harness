//! What git says about a project's files, for people looking at them: which
//! are changed, new, in conflict or ignored.
//!
//! `git status` reads the repository's own config, which can name programs
//! to run. It runs as the diff does (`diff.rs`): with a scrubbed
//! environment, fsmonitor off, no optional locks, a time limit, and not at
//! all where the repository's own config names filter drivers.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::diff::{git_output, repo_filter_drivers};

/// From least to most worth seeing: a folder shows the most of what is in
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitState {
    Ignored,
    /// Not known to git yet.
    Untracked,
    /// Staged as new.
    Added,
    /// Changed or deleted since the last commit.
    Modified,
    Conflict,
}

/// What `git status` is asked: new and ignored folders as one entry each,
/// not each file in them.
pub const STATUS_ARGS: &[&str] = &[
    "status",
    "--porcelain=v1",
    "-z",
    "--untracked-files=normal",
    "--ignored=matching",
];

/// A listing is read again every few seconds: a slow repository is shown
/// without colours rather than late.
const QUICK: Duration = Duration::from_secs(5);

/// What git said, about paths in one folder of the repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitStatus {
    /// From that folder, `/` between names; a folder ends with `/`.
    entries: Vec<(String, GitState)>,
}

impl GitStatus {
    /// `prefix` is where the folder is in its repository, as
    /// `git rev-parse --show-prefix` says it; `out` what `git status`
    /// printed with [`STATUS_ARGS`].
    pub fn parse(prefix: &str, out: &[u8]) -> Self {
        let text = String::from_utf8_lossy(out);
        let mut fields = text.split('\0');
        let mut entries = Vec::new();
        while let Some(f) = fields.next() {
            let (Some(xy), Some(path)) = (f.get(..2), f.get(3..)) else {
                continue;
            };
            let (x, y) = (xy.as_bytes()[0], xy.as_bytes()[1]);
            // A rename or copy is followed by where it came from.
            if matches!(x, b'R' | b'C') {
                fields.next();
            }
            let state = match (x, y) {
                (b'!', b'!') => GitState::Ignored,
                (b'?', b'?') => GitState::Untracked,
                (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => GitState::Conflict,
                (b'A' | b'R' | b'C', b' ') => GitState::Added,
                _ => GitState::Modified,
            };
            if let Some(rel) = path.strip_prefix(prefix).filter(|r| !r.is_empty()) {
                entries.push((rel.to_owned(), state));
            }
        }
        Self { entries }
    }

    /// What git says about `path` in the folder; for a folder, the most of
    /// what is in it. Nothing when it is as committed.
    pub fn of(&self, path: &str, dir: bool) -> Option<GitState> {
        let mut most = None;
        for (p, s) in &self.entries {
            match p.strip_suffix('/') {
                // A new or ignored folder: everything in it is too.
                Some(folder) if path == folder || path.starts_with(p.as_str()) => return Some(*s),
                None if p == path => return Some(*s),
                _ => {}
            }
            let inside = dir
                && p.len() > path.len() + 1
                && p.starts_with(path)
                && p.as_bytes()[path.len()] == b'/';
            if inside && *s != GitState::Ignored {
                most = most.max(Some(*s));
            }
        }
        most
    }
}

/// What git says about the files in `root`, or nothing: outside a
/// repository, without git, when it takes too long, or when the
/// repository's own config names filter drivers, which status could run.
pub async fn git_status(root: &Path) -> Option<GitStatus> {
    let prefix = git_output(root, None, &["rev-parse", "--show-prefix"], QUICK)
        .await
        .ok()
        .filter(|o| o.status.success())?;
    if !repo_filter_drivers(root).await.ok()?.is_empty() {
        return None;
    }
    let out = git_output(root, None, STATUS_ARGS, QUICK)
        .await
        .ok()
        .filter(|o| o.status.success())?;
    let prefix = String::from_utf8_lossy(&prefix.stdout);
    Some(GitStatus::parse(prefix.trim_end(), &out.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_come_from_porcelain_and_folders_show_the_most() {
        let out = b" M src/a.rs\0?? src/new.rs\0R  src/b.rs\0src/old.rs\0UU src/c.rs\0\
                    !! build/\0?? fresh/\0A  sub/one.rs\0 M other/x.rs\0!! src/a.log\0";
        let s = GitStatus::parse("", out);
        assert_eq!(s.of("src/a.rs", false), Some(GitState::Modified));
        assert_eq!(s.of("src/new.rs", false), Some(GitState::Untracked));
        assert_eq!(s.of("src/b.rs", false), Some(GitState::Added));
        assert_eq!(s.of("src/old.rs", false), None, "where a rename came from");
        assert_eq!(s.of("src", true), Some(GitState::Conflict));
        assert_eq!(s.of("build", true), Some(GitState::Ignored));
        assert_eq!(s.of("build/deep/x.o", false), Some(GitState::Ignored));
        assert_eq!(s.of("fresh/x.rs", false), Some(GitState::Untracked));
        assert_eq!(s.of("sub", true), Some(GitState::Added));
        assert_eq!(s.of("src/a.log", false), Some(GitState::Ignored));
        assert_eq!(s.of("other", true), Some(GitState::Modified));
        assert_eq!(s.of("oth", true), None, "a name that only starts the same");
        assert_eq!(s.of("README.md", false), None);

        // A project in a subfolder of its repository sees only its own.
        let s = GitStatus::parse("app/", b" M app/main.rs\0 M lib/x.rs\0");
        assert_eq!(s.of("main.rs", false), Some(GitState::Modified));
        assert_eq!(s.entries.len(), 1);
    }
}
