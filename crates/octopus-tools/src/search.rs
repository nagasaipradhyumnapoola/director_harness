//! Regex search across the workspace, gitignore-aware.

use std::fmt::Write as _;

use serde_json::Value;

use crate::{Output, ToolError, Workspace, arg_bool, arg_str};

const MAX_MATCHES: usize = 200;
const MAX_LINE_CHARS: usize = 300;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;

pub(crate) async fn search(
    ws: &Workspace,
    args: &Value,
    hide_secrets: bool,
) -> Result<Output, ToolError> {
    let pattern = arg_str(args, "pattern")?.to_owned();
    let root = ws.resolve(args.get("path").and_then(Value::as_str).unwrap_or("."))?;
    let re = regex::RegexBuilder::new(&pattern)
        .case_insensitive(arg_bool(args, "case_insensitive"))
        .build()
        .map_err(|e| ToolError::Args(format!("invalid regex: {e}")))?;
    let ws = ws.clone();

    tokio::task::spawn_blocking(move || {
        let mut out = String::new();
        let mut matches = 0usize;
        let walker = ignore::WalkBuilder::new(&root)
            .hidden(false)
            .filter_entry(|e| e.file_name() != ".git")
            .build();
        'files: for entry in walker.filter_map(Result::ok) {
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            if entry.metadata().is_ok_and(|m| m.len() > MAX_FILE_BYTES) {
                continue;
            }
            if hide_secrets && crate::names_secret(entry.path()) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(entry.path()) else {
                continue;
            }; // binary or not UTF-8
            for (i, line) in text.lines().enumerate() {
                if re.is_match(line) {
                    matches += 1;
                    if matches > MAX_MATCHES {
                        break 'files;
                    }
                    let shown: String = line.trim().chars().take(MAX_LINE_CHARS).collect();
                    let _ = writeln!(out, "{}:{}: {shown}", ws.display(entry.path()), i + 1);
                }
            }
        }
        if matches > MAX_MATCHES {
            let _ = writeln!(
                out,
                "[stopped after {MAX_MATCHES} matches; narrow the pattern or path]"
            );
        }
        if out.is_empty() {
            out = "no matches".into();
        }
        Ok(Output::read(out))
    })
    .await
    .map_err(|e| ToolError::Failed(format!("search task failed: {e}")))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn finds_matches_and_respects_gitignore() {
        let dir = tempfile::tempdir().expect("tmp");
        std::fs::write(dir.path().join("a.rs"), "fn main() {}\nfn helper() {}\n").expect("a");
        std::fs::create_dir(dir.path().join("target")).expect("dir");
        std::fs::write(dir.path().join("target/gen.rs"), "fn main() {}\n").expect("gen");
        std::fs::write(dir.path().join(".gitignore"), "target/\n").expect("ignore");
        // `ignore` only honours .gitignore inside a git repo unless told otherwise.
        std::fs::create_dir(dir.path().join(".git")).expect("git");

        let ws = Workspace::new(dir.path()).expect("ws");
        let out = search(&ws, &json!({"pattern":"fn main"}), false)
            .await
            .expect("search");
        assert_eq!(out.text.trim(), "a.rs:1: fn main() {}");
    }
}

/// What a person searching a project's files found: a file whose path holds
/// the text, or a line that does.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Found {
    /// From the folder searched, with `/` between names.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// The most a search shows. More means the text should be longer.
pub const MAX_FOUND: usize = 200;

/// A found line as it is shown: trimmed and not too long.
pub fn shown_line(line: &str) -> String {
    line.trim().chars().take(MAX_LINE_CHARS).collect()
}

/// What a person searches for, always ignoring case.
#[derive(Debug, Clone)]
pub enum Wanted {
    /// This text, in lower case.
    Text(String),
    /// What this pattern matches; it may look around and back.
    Pattern(Box<fancy_regex::Regex>),
}

impl Wanted {
    /// Refuses nothing at all, and a pattern that is none.
    pub fn new(query: &str, pattern: bool) -> Result<Self, String> {
        if query.trim().is_empty() {
            return Err("search for some text".into());
        }
        if !pattern {
            return Ok(Self::Text(query.to_lowercase()));
        }
        fancy_regex::RegexBuilder::new(query)
            .case_insensitive(true)
            .build()
            .map(|r| Self::Pattern(Box::new(r)))
            .map_err(|e| format!("that is not a pattern: {e}"))
    }

    /// Whether `text` holds it. A pattern that takes too long on a line
    /// does not match it.
    pub fn is_in(&self, text: &str) -> bool {
        match self {
            Self::Text(q) => text.to_lowercase().contains(q),
            Self::Pattern(r) => r.is_match(text).unwrap_or(false),
        }
    }
}

/// Files under `root` whose path holds what is wanted, or with `in_text`
/// lines that do. What git ignores is left out, `.git` too, and links are
/// not followed. At most [`MAX_FOUND`] and one more, so the caller can tell
/// there were more.
pub fn find(root: &std::path::Path, wanted: &Wanted, in_text: bool) -> Vec<Found> {
    let mut out = Vec::new();
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build();
    for e in walker.filter_map(Result::ok) {
        if !e.file_type().is_some_and(|t| t.is_file() || t.is_symlink()) {
            continue;
        }
        let Ok(rel) = e.path().strip_prefix(root) else {
            continue;
        };
        let path = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if !in_text {
            if wanted.is_in(&path) {
                out.push(Found {
                    path,
                    line: None,
                    text: None,
                });
            }
        } else if e.file_type().is_some_and(|t| t.is_file())
            && e.metadata().is_ok_and(|m| m.len() <= MAX_FILE_BYTES)
            && let Ok(text) = std::fs::read_to_string(e.path())
        {
            for (i, line) in text.lines().enumerate() {
                if wanted.is_in(line) {
                    out.push(Found {
                        path: path.clone(),
                        line: u64::try_from(i + 1).ok(),
                        text: Some(shown_line(line)),
                    });
                    if out.len() > MAX_FOUND {
                        return out;
                    }
                }
            }
        }
        if out.len() > MAX_FOUND {
            break;
        }
    }
    out
}

#[cfg(test)]
mod people {
    use super::*;

    #[test]
    fn names_and_lines_are_found_ignoring_case_and_what_git_ignores() {
        let d = tempfile::tempdir().expect("tmp");
        let r = d.path();
        std::fs::create_dir_all(r.join("src/deep")).expect("mkdir");
        std::fs::create_dir_all(r.join(".git")).expect("mkdir");
        std::fs::write(r.join(".gitignore"), "build/\n").expect("write");
        std::fs::create_dir_all(r.join("build")).expect("mkdir");
        std::fs::write(r.join("build/Parser.rs"), "parser").expect("write");
        std::fs::write(r.join(".git/parser"), "parser").expect("write");
        std::fs::write(
            r.join("src/deep/Parser.rs"),
            "fn main() {}\n  let PARSER = 1;\n",
        )
        .expect("write");
        std::fs::write(r.join("src/a.bin"), [0xff, 0xfe, b'p']).expect("write");

        let plain = |q: &str| Wanted::new(q, false).expect("text");
        let pattern = |q: &str| Wanted::new(q, true).expect("pattern");
        let names = find(r, &plain("parser"), false);
        assert_eq!(names.len(), 1, "{names:?}");
        assert_eq!(names[0].path, "src/deep/Parser.rs");
        let lines = find(r, &plain("Parser ="), true);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(
            (lines[0].line, lines[0].text.as_deref()),
            (Some(2), Some("let PARSER = 1;"))
        );
        assert!(Wanted::new("  ", true).is_err());
        assert!(find(r, &plain(".*"), false).is_empty(), "no pattern");
        let lines = |q: &str| -> Vec<_> {
            let all = find(r, &pattern(q), true).into_iter();
            all.filter_map(|f| f.line).collect()
        };
        assert_eq!(lines(r"^fn \w+\("), [1]);
        assert_eq!(lines(r"(?<!fn )\bparser\b"), [2], "it looks around");
        assert!(Wanted::new("(", true).is_err());
    }
}
