//! What the Orchestrator may write into work it plans (spec §45, strict
//! no-production-code rule).
//!
//! The Orchestrator has no tool that writes a file or runs a command. What
//! it can still do is describe work for workers, and a worker's checks run
//! as shell commands. Those run in the worker's isolated copy, so the only
//! way to reach the project through them is to name a path outside that
//! copy. These checks refuse such text, so neither the Orchestrator nor a
//! worker delegating to a subagent can route a write to production around
//! integration.

use std::path::Path;

/// Why `check`, a command the plan wants run in a worker's copy, is
/// refused; `None` when it is allowed. A check must stay inside the copy:
/// no absolute paths, no parent-directory steps, no home directory, no
/// variable expansion or command substitution that could produce either.
pub fn check_refused(check: &str) -> Option<String> {
    let c = check.trim();
    if c.is_empty() {
        return Some("a check cannot be empty".into());
    }
    if c.contains(['\n', '\r', '\0']) {
        return Some("a check must be one line".into());
    }
    if c.len() > 1_000 {
        return Some("a check is limited to 1000 characters".into());
    }
    if c.contains(['$', '%', '`', '~']) {
        return Some(
            "checks may not expand variables, substitute commands or name the home folder ($, %, `, ~)"
                .into(),
        );
    }
    let tokens = c.split(|ch: char| {
        ch.is_whitespace()
            || matches!(
                ch,
                '"' | '\'' | '=' | '(' | ')' | ';' | '&' | '|' | '<' | '>' | ','
            )
    });
    for t in tokens.filter(|t| !t.is_empty()) {
        // Changing directory is how a command leaves the copy without
        // naming a path this check could see (`cd..`, `pushd`).
        let lower = t.to_ascii_lowercase();
        if ["cd", "chdir", "pushd", "popd", "set-location", "sl"].contains(&lower.as_str())
            || lower.starts_with("cd.")
            || lower.starts_with("cd\\")
            || lower.starts_with("cd/")
        {
            return Some(format!(
                "`{t}`: checks may not change directory; they run where the worker's copy is"
            ));
        }
        // `\x` is rooted everywhere, and so is `/x` outside Windows. On
        // Windows a single `/x` is how commands spell switches (`findstr
        // /C:x`, `dir /b`), so there only `/a/b` counts.
        let rooted = t.starts_with('\\')
            || (t.starts_with('/')
                && (!cfg!(windows) || t.len() == 1 || t[1..].contains(['/', '\\'])));
        if rooted {
            return Some(format!(
                "`{t}` is an absolute path; checks run in the worker's copy and may only use \
                 relative paths"
            ));
        }
        let b = t.as_bytes();
        if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
            return Some(format!(
                "`{t}` names a drive; checks may only use relative paths"
            ));
        }
        if t.split(['/', '\\']).any(|seg| seg == "..") {
            return Some(format!("`{t}` steps out of the worker's copy"));
        }
    }
    None
}

/// Folded for comparison: lower case, one kind of slash, no repeated
/// slashes, no `.` segments, no trailing slash.
fn fold(s: &str) -> String {
    let mut s = s.replace('\\', "/").to_lowercase();
    loop {
        let next = s.replace("//", "/").replace("/./", "/");
        if next == s {
            break;
        }
        s = next;
    }
    s.trim_end_matches('/').to_owned()
}

/// Why `text`, an objective or direction for a worker, is refused; `None`
/// when it is allowed. Work may not point a worker at the project's own
/// folder or Director's state, which would let it write production files
/// outside its copy, nor tell it to step out of its copy.
pub fn text_refused(text: &str, protected: &[&Path]) -> Option<String> {
    if text.contains('\0') {
        return Some("the text holds a NUL character".into());
    }
    let folded = fold(text);
    for p in protected {
        let raw = p.to_string_lossy();
        // Windows canonical paths may carry the `\\?\` prefix.
        let raw = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        let f = fold(raw);
        if f.len() > 3 && folded.contains(&f) {
            return Some(
                "work may not name the project's own folder or Director's state: workers \
                 change their isolated copy, and Director integrates what they verify"
                    .into(),
            );
        }
    }
    if folded.contains("../") || folded.contains("/..") || folded.trim() == ".." {
        return Some("work may not tell a worker to step out of its copy (`..`)".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_stay_in_the_copy() {
        for ok in [
            "cargo test",
            "python -m pytest tests/test_api.py -q",
            "node check.js",
            "grep -q ready status.txt",
            "test -f src/lib.rs",
        ] {
            assert!(check_refused(ok).is_none(), "{ok}");
        }
        for bad in [
            "echo x > /etc/passwd",
            r"type nul > C:\project\src\main.rs",
            "cp out.txt ../../../project/src",
            r"copy x ..\..\real",
            "echo $HOME",
            "echo %USERPROFILE%",
            "cat `which x`",
            "cat ~/.ssh/id_rsa",
            "echo a\nrm -rf src",
            "touch \"/abs/path\"",
            "x=/abs/p; echo",
            "cat /",
            "cd.. && type x",
            "cd ..",
            "pushd src",
            "cd/ && ls",
        ] {
            assert!(check_refused(bad).is_some(), "{bad}");
        }
        if cfg!(windows) {
            for ok in ["findstr /C:\"ready\" status.txt", "dir /b src"] {
                assert!(check_refused(ok).is_none(), "{ok}");
            }
        } else {
            assert!(check_refused("cat /etc").is_some());
        }
    }

    #[test]
    fn objectives_cannot_name_the_project() {
        let repo = Path::new(r"C:\Users\me\code\shop");
        let state = Path::new(r"C:\Users\me\.director\projects\abc");
        let protected = [repo, state];
        assert!(text_refused("Add a /health route with a test", &protected).is_none());
        assert!(
            text_refused(
                r"Edit C:\Users\me\code\shop\src\main.rs directly",
                &protected
            )
            .is_some()
        );
        assert!(text_refused("edit c:/users/me/code/SHOP/src/main.rs", &protected).is_some());
        assert!(text_refused("write to ../shop/src instead", &protected).is_some());
        assert!(
            text_refused(
                r"look in C:\Users\me\.director\projects\abc\vcs",
                &protected
            )
            .is_some()
        );
    }
}
