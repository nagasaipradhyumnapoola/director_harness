//! File tools: read, list, edit, write.

use std::fmt::Write as _;

use serde_json::Value;

use crate::{Output, ToolError, Workspace, arg_bool, arg_opt_u64, arg_str};

const MAX_READ_LINES: usize = 2000;
const MAX_LIST_ENTRIES: usize = 500;

pub(crate) fn read_file(ws: &Workspace, args: &Value) -> Result<Output, ToolError> {
    let path = ws.resolve(arg_str(args, "path")?)?;
    let bytes = std::fs::read(&path)?;
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return Err(ToolError::Failed(format!(
            "{} looks binary; not shown",
            ws.display(&path)
        )));
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    let start = usize::try_from(arg_opt_u64(args, "start_line").unwrap_or(1))
        .unwrap_or(1)
        .max(1);
    let wanted_end =
        arg_opt_u64(args, "end_line").map_or(total, |e| usize::try_from(e).unwrap_or(total));
    let end = wanted_end
        .min(total)
        .min(start.saturating_add(MAX_READ_LINES - 1));
    if start > total.max(1) {
        return Err(ToolError::Args(format!(
            "start_line {start} is past the end ({total} lines)"
        )));
    }
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate().take(end).skip(start - 1) {
        let _ = writeln!(out, "{:>6}\t{line}", i + 1);
    }
    if end < total {
        let _ = writeln!(
            out,
            "[showing lines {start}-{end} of {total}; use start_line to read more]"
        );
    }
    Ok(Output::read(out))
}

pub(crate) fn list_dir(ws: &Workspace, args: &Value) -> Result<Output, ToolError> {
    let raw = args.get("path").and_then(Value::as_str).unwrap_or(".");
    let dir = ws.resolve(raw)?;
    let mut entries: Vec<String> = ignore::WalkBuilder::new(&dir)
        .max_depth(Some(1))
        .hidden(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build()
        .filter_map(Result::ok)
        .filter(|e| e.depth() == 1)
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if e.file_type().is_some_and(|t| t.is_dir()) {
                format!("{name}/")
            } else {
                name
            }
        })
        .collect();
    entries.sort();
    let total = entries.len();
    entries.truncate(MAX_LIST_ENTRIES);
    let mut out = entries.join("\n");
    if total > MAX_LIST_ENTRIES {
        let _ = write!(
            out,
            "\n[{} more entries not shown]",
            total - MAX_LIST_ENTRIES
        );
    }
    if out.is_empty() {
        out = "(empty)".into();
    }
    Ok(Output::read(out))
}

pub(crate) fn edit_file(ws: &Workspace, args: &Value) -> Result<Output, ToolError> {
    let path = ws.resolve(arg_str(args, "path")?)?;
    let old = arg_str(args, "old_text")?;
    let new = arg_str(args, "new_text")?;
    if old.is_empty() {
        return Err(ToolError::Args(
            "old_text is empty; use write_file to create files".into(),
        ));
    }
    if old == new {
        return Err(ToolError::Args(
            "old_text and new_text are identical".into(),
        ));
    }
    let original = std::fs::read_to_string(&path)?;
    // Models often send LF while the file uses CRLF; match in the file's style.
    let crlf = original.contains("\r\n");
    let (old, new) = if crlf && !old.contains("\r\n") {
        (old.replace('\n', "\r\n"), new.replace('\n', "\r\n"))
    } else {
        (old.to_owned(), new.to_owned())
    };
    let count = original.matches(&old).count();
    let updated = match (count, arg_bool(args, "replace_all")) {
        (0, _) => {
            return Err(ToolError::Failed(
                "old_text not found; read the file and copy the text exactly".into(),
            ));
        }
        (1, _) | (_, true) => original.replace(&old, &new),
        (n, false) => {
            return Err(ToolError::Failed(format!(
                "old_text matches {n} places; add surrounding lines to make it unique, or set replace_all"
            )));
        }
    };
    std::fs::write(&path, updated)?;
    Ok(Output::wrote(format!(
        "edited {} ({count} replacement{})",
        ws.display(&path),
        if count == 1 { "" } else { "s" }
    )))
}

pub(crate) fn write_file(ws: &Workspace, args: &Value) -> Result<Output, ToolError> {
    let path = ws.resolve(arg_str(args, "path")?)?;
    let content = arg_str(args, "content")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let existed = path.exists();
    std::fs::write(&path, content)?;
    let verb = if existed { "overwrote" } else { "created" };
    Ok(Output::wrote(format!(
        "{verb} {} ({} bytes)",
        ws.display(&path),
        content.len()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ws() -> (tempfile::TempDir, Workspace) {
        let dir = tempfile::tempdir().expect("tmp");
        let ws = Workspace::new(dir.path()).expect("ws");
        (dir, ws)
    }

    #[test]
    fn write_then_read_with_line_numbers() {
        let (_d, ws) = ws();
        write_file(
            &ws,
            &json!({"path":"a/b.txt","content":"one\ntwo\nthree\n"}),
        )
        .expect("write");
        let out =
            read_file(&ws, &json!({"path":"a/b.txt","start_line":2,"end_line":2})).expect("read");
        assert_eq!(
            out.text.trim_end(),
            "     2\ttwo\n[showing lines 2-2 of 3; use start_line to read more]"
        );
    }

    #[test]
    fn edit_requires_unique_match() {
        let (_d, ws) = ws();
        write_file(&ws, &json!({"path":"f.rs","content":"x = 1;\nx = 1;\n"})).expect("write");
        assert!(
            edit_file(
                &ws,
                &json!({"path":"f.rs","old_text":"x = 1;","new_text":"x = 2;"})
            )
            .is_err()
        );
        edit_file(
            &ws,
            &json!({"path":"f.rs","old_text":"x = 1;","new_text":"x = 2;","replace_all":true}),
        )
        .expect("replace all");
        assert_eq!(
            std::fs::read_to_string(ws.root().join("f.rs")).expect("read"),
            "x = 2;\nx = 2;\n"
        );
    }

    #[test]
    fn edit_matches_crlf_files_with_lf_input() {
        let (_d, ws) = ws();
        std::fs::write(ws.root().join("w.txt"), "a\r\nb\r\n").expect("seed");
        edit_file(
            &ws,
            &json!({"path":"w.txt","old_text":"a\nb","new_text":"a\nc"}),
        )
        .expect("edit");
        assert_eq!(
            std::fs::read_to_string(ws.root().join("w.txt")).expect("read"),
            "a\r\nc\r\n"
        );
    }
}
