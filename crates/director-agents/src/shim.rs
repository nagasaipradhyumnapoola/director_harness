//! Windows npm shims.
//!
//! Agent CLIs installed with npm on Windows are `.cmd` batch wrappers. Since
//! the fix for CVE-2024-24576, Rust refuses to pass an argument to a batch
//! file when cmd.exe cannot quote it safely, which includes any newline, so
//! a multi-line prompt cannot be passed to `codex.cmd`. The wrappers only
//! start `node <script>` or a bundled `.exe`, so Director starts that program
//! directly instead.

use std::path::{Path, PathBuf};

use tokio::process::Command;

/// What to run for `exe`: the program and the arguments that go before the
/// caller's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub prefix: Vec<String>,
    /// Still a batch file: arguments must not contain newlines.
    pub batch: bool,
}

fn is_batch(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
}

/// Reads an npm (cmd-shim) wrapper and finds the program it starts.
fn parse_shim(shim: &Path, text: &str) -> Option<Launch> {
    let dir = shim.parent()?;
    // The target is the last quoted path starting with %dp0% (or %~dp0).
    let start = text
        .rfind("\"%dp0%\\")
        .map(|i| i + "\"%dp0%\\".len())
        .or_else(|| text.rfind("\"%~dp0\\").map(|i| i + "\"%~dp0\\".len()))?;
    let rel = &text[start..start + text[start..].find('"')?];
    let mut target = dir.to_path_buf();
    target.extend(
        rel.split(['\\', '/'])
            .filter(|s| !s.is_empty() && *s != "."),
    );
    if !target.is_file() {
        return None;
    }
    let ext = target
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("exe") => Some(Launch {
            program: target,
            prefix: Vec::new(),
            batch: false,
        }),
        Some("js" | "mjs" | "cjs") => {
            let local = dir.join("node.exe");
            Some(Launch {
                program: if local.is_file() {
                    local
                } else {
                    PathBuf::from("node")
                },
                prefix: vec![target.to_string_lossy().into_owned()],
                batch: false,
            })
        }
        _ => None,
    }
}

/// How to start `exe`, looking through npm batch wrappers.
pub fn launch(exe: &Path) -> Launch {
    if is_batch(exe)
        && let Ok(text) = std::fs::read_to_string(exe)
        && let Some(l) = parse_shim(exe, &text)
    {
        return l;
    }
    Launch {
        program: exe.to_path_buf(),
        prefix: Vec::new(),
        batch: is_batch(exe),
    }
}

/// A command for `exe` with `args`, ready for stdio and cwd settings.
pub fn command(exe: &Path, args: &[String]) -> Command {
    let l = launch(exe);
    let mut cmd = Command::new(&l.program);
    for name in director_tools::given_names() {
        cmd.env_remove(name);
    }
    cmd.args(&l.prefix);
    if l.batch {
        // Last resort for wrappers Director cannot see through: cmd.exe has
        // no way to quote a newline, so flatten them.
        cmd.args(
            args.iter()
                .map(|a| a.replace("\r\n", " ").replace(['\r', '\n'], " ")),
        );
    } else {
        cmd.args(args);
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    const NODE_SHIM: &str = r#"@ECHO off
IF EXIST "%dp0%\node.exe" (
  SET "_prog=%dp0%\node.exe"
) ELSE (
  SET "_prog=node"
)
endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & "%_prog%"  "%dp0%\node_modules\@openai\codex\bin\codex.js" %*
"#;
    const EXE_SHIM: &str =
        "@ECHO off\nCALL :find_dp0\n\"%dp0%\\node_modules\\opencode-ai\\bin\\opencode.exe\"   %*\n";

    fn touch(p: &Path) {
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, "").expect("write");
    }

    #[test]
    fn sees_through_node_and_exe_wrappers() {
        let dir = tempfile::tempdir().expect("tmp");
        let d = dir.path();
        let js: PathBuf = [d, Path::new("node_modules/@openai/codex/bin/codex.js")]
            .iter()
            .flat_map(|p| p.components())
            .collect();
        let exe: PathBuf = [d, Path::new("node_modules/opencode-ai/bin/opencode.exe")]
            .iter()
            .flat_map(|p| p.components())
            .collect();
        touch(&js);
        touch(&exe);

        let l = parse_shim(&d.join("codex.cmd"), NODE_SHIM).expect("node shim");
        assert_eq!(l.program, PathBuf::from("node"));
        assert_eq!(l.prefix, [js.to_string_lossy().into_owned()]);
        assert!(!l.batch);

        touch(&d.join("node.exe"));
        let l = parse_shim(&d.join("codex.cmd"), NODE_SHIM).expect("node shim");
        assert_eq!(l.program, d.join("node.exe"));

        let l = parse_shim(&d.join("opencode.cmd"), EXE_SHIM).expect("exe shim");
        assert_eq!((l.program, l.prefix.len()), (exe, 0));
    }

    #[test]
    fn unknown_wrappers_stay_batch_files() {
        let dir = tempfile::tempdir().expect("tmp");
        let cmd = dir.path().join("tool.cmd");
        std::fs::write(&cmd, "@echo off\nsomething.exe %*\n").expect("write");
        let l = launch(&cmd);
        assert!(l.batch && l.prefix.is_empty());
        // A shim whose target is missing is not trusted either.
        assert!(parse_shim(&cmd, NODE_SHIM).is_none());
        assert!(!launch(Path::new("codex")).batch);
    }
}
