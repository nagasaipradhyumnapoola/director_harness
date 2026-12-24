//! Comments on lines of a change, sent to an agent as one task (parity row
//! O-F02).
//!
//! A comment remembers the lines it is about, so it still points at them
//! after others above it changed. They are kept in the project's state
//! folder until they are sent or removed.

use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

const FILE: &str = "review-comments.json";
const MAX_BODY: usize = 8_000;
const MAX_QUOTE: usize = 4_000;
/// More than this is a task of its own, not a round of review.
const MAX_COMMENTS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub id: u64,
    pub path: String,
    /// The first and last line, counted from 1.
    pub line: usize,
    pub end: usize,
    /// Those lines when the comment was written.
    #[serde(default)]
    pub quote: String,
    pub body: String,
    pub at: DateTime<Utc>,
}

pub fn load(state: &Path) -> Result<Vec<Comment>, String> {
    match std::fs::read(state.join(FILE)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{FILE}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{FILE}: {e}")),
    }
}

fn save(state: &Path, all: &[Comment]) -> Result<(), String> {
    std::fs::create_dir_all(state).map_err(|e| e.to_string())?;
    let tmp = state.join(format!("{FILE}.new"));
    let bytes = serde_json::to_vec_pretty(all).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, bytes)
        .and_then(|()| std::fs::rename(&tmp, state.join(FILE)))
        .map_err(|e| format!("{FILE}: {e}"))
}

fn text_of(repo: &Path, path: &str) -> Result<String, String> {
    let bytes = director_tools::project_files::read(repo, path, 8_000_000)
        .map_err(|e| format!("{path}: {e}"))?;
    String::from_utf8(bytes).map_err(|_| format!("{path} is not text"))
}

/// Adds a comment on lines `line` to `end` of `path` as it is now.
pub fn add(
    state: &Path,
    repo: &Path,
    path: &str,
    line: usize,
    end: Option<usize>,
    body: &str,
) -> Result<Comment, String> {
    let body = body.trim();
    if body.is_empty() || body.len() > MAX_BODY {
        return Err(format!("a comment is 1 to {MAX_BODY} bytes of text"));
    }
    let end = end.unwrap_or(line);
    let text = text_of(repo, path)?;
    let lines: Vec<&str> = text.lines().collect();
    if line == 0 || end < line || end > lines.len() {
        return Err(format!(
            "{path} has {} lines; {line}-{end} is not in it",
            lines.len()
        ));
    }
    let mut all = load(state)?;
    if all.len() >= MAX_COMMENTS {
        return Err(format!(
            "there are {MAX_COMMENTS} comments already; send or remove some"
        ));
    }
    let c = Comment {
        id: all.iter().map(|c| c.id).max().unwrap_or(0) + 1,
        path: path.replace('\\', "/"),
        line,
        end,
        quote: director_tools::bound(&lines[line - 1..end].join("\n"), MAX_QUOTE).0,
        body: body.to_owned(),
        at: Utc::now(),
    };
    all.push(c.clone());
    save(state, &all)?;
    Ok(c)
}

/// Removes these comments, or with none named every one. Returns how many.
pub fn remove(state: &Path, ids: &[u64]) -> Result<usize, String> {
    let mut all = load(state)?;
    let before = all.len();
    all.retain(|c| !ids.is_empty() && !ids.contains(&c.id));
    save(state, &all)?;
    Ok(before - all.len())
}

/// Where the comment's lines are now: the nearest place that still reads
/// the same, or `None` when they are gone.
fn now_at(c: &Comment, text: &str) -> Option<usize> {
    let lines: Vec<&str> = text.lines().collect();
    let quote: Vec<&str> = c.quote.lines().collect();
    let n = quote.len().max(1);
    if quote.is_empty() {
        return (c.line <= lines.len()).then_some(c.line);
    }
    lines
        .windows(n)
        .enumerate()
        .filter(|(_, w)| *w == quote.as_slice())
        .map(|(i, _)| i + 1)
        .min_by_key(|l| l.abs_diff(c.line))
}

/// One task from all of `comments`, by file and line.
pub fn task(repo: &Path, comments: &[Comment]) -> Result<String, String> {
    task_over(&[("", repo, comments)])
}

/// The same over several repositories, each with the folder it is in for
/// whoever does the task.
pub fn task_over(all: &[(&str, &Path, &[Comment])]) -> Result<String, String> {
    let mut placed: Vec<(String, &Comment, Option<usize>)> = Vec::new();
    for (folder, repo, comments) in all {
        placed.extend(comments.iter().map(|c| {
            let path = match *folder {
                "" => c.path.clone(),
                f => format!("{f}/{}", c.path),
            };
            let at = text_of(repo, &c.path).ok().and_then(|t| now_at(c, &t));
            (path, c, at)
        }));
    }
    if placed.is_empty() {
        return Err("there are no comments to send".into());
    }
    placed.sort_by_key(|(path, c, l)| (path.clone(), l.unwrap_or(c.line), c.id));
    let mut out = format!(
        "Address these {} review comments. Each names the lines it is about. Make the changes they \
         ask for and nothing else; where a comment asks a question, answer it in your summary.\n",
        placed.len()
    );
    for (i, (path, c, at)) in placed.iter().enumerate() {
        let place = match at {
            Some(l) if c.end > c.line => format!("lines {l}-{}", l + c.end - c.line),
            Some(l) => format!("line {l}"),
            None => format!(
                "was line {}; those lines have changed since, find what they became",
                c.line
            ),
        };
        out.push_str(&format!("\n{}. {path} ({place})\n", i + 1));
        for l in c.quote.lines() {
            out.push_str(&format!("   | {l}\n"));
        }
        for l in c.body.lines() {
            out.push_str(&format!("   {l}\n"));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_comments_become_one_task_that_follows_its_lines() {
        let t = tempfile::tempdir().expect("tmp");
        let (state, repo) = (t.path().join("state"), t.path().join("repo"));
        std::fs::create_dir_all(repo.join("src")).expect("mkdir");
        std::fs::write(repo.join("src/a.rs"), "one\ntwo\nthree\nfour\n").expect("w");
        std::fs::write(repo.join("b.txt"), "x\ny\n").expect("w");
        add(&state, &repo, "src/a.rs", 3, None, "rename this").expect("add");
        add(&state, &repo, "b.txt", 1, Some(2), "why two lines?").expect("add");
        add(&state, &repo, "b.txt", 2, None, "gone soon").expect("add");
        let all = load(&state).expect("load");
        let over = [
            ("one", repo.as_path(), &all[..1]),
            ("two", &repo, &all[1..2]),
        ];
        let both = task_over(&over).expect("over two");
        assert!(both.contains("1. one/src/a.rs (line 3)"), "{both}");
        assert!(both.contains("2. two/b.txt (lines 1-2)"), "{both}");
        assert!(add(&state, &repo, "b.txt", 3, None, "past the end").is_err());
        assert!(add(&state, &repo, "../x", 1, None, "outside").is_err());
        assert!(add(&state, &repo, "b.txt", 1, None, "  ").is_err());

        // Lines above moved it; the comment still names the right one.
        std::fs::write(repo.join("src/a.rs"), "zero\none\ntwo\nthree\nfour\n").expect("w");
        assert_eq!(remove(&state, &[3]).expect("remove"), 1);
        let all = load(&state).expect("load");
        assert_eq!(all.len(), 2);
        let p = task(&repo, &all).expect("task");
        assert!(
            p.contains("1. b.txt (lines 1-2)\n   | x\n   | y\n   why two lines?"),
            "{p}"
        );
        assert!(
            p.contains("2. src/a.rs (line 4)\n   | three\n   rename this"),
            "{p}"
        );

        std::fs::write(repo.join("src/a.rs"), "all new\n").expect("w");
        assert!(task(&repo, &all).expect("task").contains("was line 3"));
        assert_eq!(remove(&state, &[]).expect("clear"), 2);
        assert!(task(&repo, &load(&state).expect("load")).is_err());
    }
}
