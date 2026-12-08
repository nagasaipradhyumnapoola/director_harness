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
