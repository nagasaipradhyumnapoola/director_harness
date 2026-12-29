//! Environment tools offered to the model: read, list, search, edit, write, run.
//!
//! Every path is resolved inside one workspace root; anything that escapes it
//! is refused. Every result is bounded before it reaches the model, with the
//! original size reported so the model knows output was cut.

mod bound;
pub mod diff;
mod digest;
mod fs;
mod git_state;
pub mod project_files;
mod search;
mod secret;
mod shell;
mod sparing;
mod workspace;

use octopus_contracts::{ToolCall, ToolObservation, ToolSpec, ToolStatus};
use serde_json::{Value, json};

pub use bound::bound;
pub use diff::{
    WorkspaceDiff, base_commit, is_secret_path, repo_filter_drivers, repo_merge_drivers,
    workspace_diff,
};
pub use digest::{
    ContentDigest, DIGEST_SCOPE, ScopedFile, canonical_protected, digest, digest_async,
    digest_root, hash_file, hmac_sha256_hex, is_protected, normalize_protected, protected_digest,
    protected_digest_async, same_secret, scoped_files, sha256_bytes, sha256_hex, symlink_hash,
    unreadable_hash,
};
pub use git_state::{GitState, GitStatus, STATUS_ARGS, git_status};
pub use search::{Found, MAX_FOUND, Wanted, find as find_files, shown_line};
pub use secret::{GIVEN, SecretEnv, given_names};
pub use shell::{
    CommandOutput, denied_by, is_secret_env, kill_tree, run_check, run_script, run_shell,
};
pub use sparing::{SPARING, go_sparing};
pub use workspace::{Workspace, WorkspaceError};

/// Errors a tool reports back to the model (not fatal to the run).
#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("{0}")]
    Workspace(#[from] WorkspaceError),
    #[error("bad arguments: {0}")]
    Args(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Failed(String),
}

/// Output of a successful tool run before it is wrapped as an observation.
pub(crate) struct Output {
    pub text: String,
    pub mutated: bool,
    pub status: ToolStatus,
}

impl Output {
    pub(crate) const fn read(text: String) -> Self {
        Self {
            text,
            mutated: false,
            status: ToolStatus::Ok,
        }
    }

    pub(crate) const fn wrote(text: String) -> Self {
        Self {
            text,
            mutated: true,
            status: ToolStatus::Ok,
        }
    }
}

/// Limits for tool output.
#[derive(Debug, Clone, Copy)]
pub struct ToolLimits {
    /// Max bytes of any single observation shown to the model.
    pub max_observation_bytes: usize,
    pub default_command_timeout_secs: u64,
    pub max_command_timeout_secs: u64,
}

impl Default for ToolLimits {
    fn default() -> Self {
        Self {
            max_observation_bytes: 16 * 1024,
            default_command_timeout_secs: 120,
            max_command_timeout_secs: 900,
        }
    }
}

/// The tool gateway: specs for the model and execution of calls.
#[derive(Debug, Clone)]
pub struct Toolbox {
    ws: Workspace,
    limits: ToolLimits,
    hide_secrets: bool,
    /// Paths `edit_file` and `write_file` refuse (spec §20). Commands can
    /// still change them; the kernel detects that.
    protected: Vec<String>,
    /// Command patterns `run_command` refuses (project policy).
    denied: Vec<String>,
    /// `write_file` only creates files; existing ones change through
    /// `edit_file` (the strict tool set for light models).
    create_only: bool,
    /// Only the tools that look; nothing is changed or run.
    read_only: bool,
}

/// The tools that change files or run something.
pub const CHANGING: [&str; 3] = ["edit_file", "write_file", "run_command"];

impl Toolbox {
    pub const fn new(ws: Workspace, limits: ToolLimits) -> Self {
        Self {
            ws,
            limits,
            hide_secrets: false,
            protected: Vec::new(),
            denied: Vec::new(),
            create_only: false,
            read_only: false,
        }
    }

    /// The same toolbox for someone who may only look: nothing is edited
    /// or run, and secret-looking files are not read.
    #[must_use]
    pub fn looking_only(mut self) -> Self {
        self.read_only = true;
        self.hide_secrets = true;
        self
    }

    pub const fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// The same toolbox, with `write_file` refusing to overwrite a file
    /// that exists. A whole-file rewrite is where weaker models silently
    /// drop code; `edit_file` changes only what it names.
    #[must_use]
    pub const fn creating_only(mut self) -> Self {
        self.create_only = true;
        self
    }

    fn overwrites(&self, args: &Value) -> bool {
        args["path"]
            .as_str()
            .and_then(|p| self.ws.resolve(p).ok())
            .is_some_and(|p| p.exists())
    }

    /// The same toolbox, refusing commands that match `patterns` (see
    /// [`denied_by`]).
    #[must_use]
    pub fn denying(mut self, patterns: &[String]) -> Self {
        self.denied = patterns.to_vec();
        self
    }

    /// The same toolbox, refusing edits to `paths` (files or directories,
    /// relative to the workspace).
    #[must_use]
    pub fn protecting(mut self, paths: &[String]) -> Self {
        self.protected = paths
            .iter()
            .filter_map(|p| canonical_protected(&self.ws, p))
            .collect();
        self
    }

    /// The same toolbox, with `read_file` and `search` refusing
    /// secret-looking files (see [`is_secret_path`]). Checked on the resolved
    /// and canonical path, so `..`, symlinks and Windows short names do not
    /// get around it. Used for the code reviewer.
    #[must_use]
    pub fn hiding_secrets(&self) -> Self {
        Self {
            hide_secrets: true,
            ..self.clone()
        }
    }

    pub const fn workspace(&self) -> &Workspace {
        &self.ws
    }

    pub const fn limits(&self) -> &ToolLimits {
        &self.limits
    }

    pub fn specs() -> Vec<ToolSpec> {
        let spec = |name: &str, description: &str, schema: Value| ToolSpec {
            name: name.into(),
            description: description.into(),
            input_schema: schema,
        };
        vec![
            spec(
                "read_file",
                "Read a text file. Lines are numbered. Use start_line/end_line (1-based, inclusive) for large files.",
                json!({"type":"object","properties":{
                    "path":{"type":"string"},
                    "start_line":{"type":"integer","minimum":1},
                    "end_line":{"type":"integer","minimum":1}},
                    "required":["path"]}),
            ),
            spec(
                "list_dir",
                "List a directory (respects .gitignore). Directories end with '/'.",
                json!({"type":"object","properties":{"path":{"type":"string","description":"Defaults to the workspace root."}}}),
            ),
            spec(
                "search",
                "Regex search across files (respects .gitignore). Returns path:line: text.",
                json!({"type":"object","properties":{
                    "pattern":{"type":"string","description":"Rust regex syntax."},
                    "path":{"type":"string","description":"File or directory; defaults to the root."},
                    "case_insensitive":{"type":"boolean"}},
                    "required":["pattern"]}),
            ),
            spec(
                "edit_file",
                "Replace old_text with new_text in a file. old_text must match exactly once unless replace_all is true. Include enough surrounding lines to be unique.",
                json!({"type":"object","properties":{
                    "path":{"type":"string"},
                    "old_text":{"type":"string"},
                    "new_text":{"type":"string"},
                    "replace_all":{"type":"boolean"}},
                    "required":["path","old_text","new_text"]}),
            ),
            spec(
                "write_file",
                "Create or overwrite a file with the given content. Prefer edit_file for changes to existing files.",
                json!({"type":"object","properties":{
                    "path":{"type":"string"},
                    "content":{"type":"string"}},
                    "required":["path","content"]}),
            ),
            spec(
                "run_command",
                "Run a shell command in the workspace root (bash on Linux/macOS, cmd on Windows). Returns exit code and output (long output keeps head and tail).",
                json!({"type":"object","properties":{
                    "command":{"type":"string"},
                    "timeout_secs":{"type":"integer","minimum":1}},
                    "required":["command"]}),
            ),
        ]
    }

    /// Runs one tool call. Never panics on bad input; errors become observations.
    pub async fn execute(&self, call: &ToolCall) -> ToolObservation {
        let result = match call.name.as_str() {
            n if self.read_only && CHANGING.contains(&n) => Err(ToolError::Args(
                "this run may only read; say in your answer what you would change".into(),
            )),
            "read_file" if self.hide_secrets => secret_guard(&self.ws, &call.args)
                .and_then(|()| fs::read_file(&self.ws, &call.args)),
            "read_file" => fs::read_file(&self.ws, &call.args),
            "list_dir" => fs::list_dir(&self.ws, &call.args),
            "search" => search::search(&self.ws, &call.args, self.hide_secrets).await,
            "edit_file" | "write_file" if self.touches_protected(&call.args) => {
                Err(ToolError::Args(
                    "this file is protected: it defines how the work is checked, so it \
                     cannot be changed during the run. If it is wrong, say so in your \
                     summary instead"
                        .into(),
                ))
            }
            "edit_file" => fs::edit_file(&self.ws, &call.args),
            "write_file" if self.create_only && self.overwrites(&call.args) => {
                Err(ToolError::Args(
                    "this file exists; change it with edit_file, which keeps everything you do not name. write_file only creates new files here"
                        .into(),
                ))
            }
            "write_file" => fs::write_file(&self.ws, &call.args),
            "run_command" => match call.args["command"]
                .as_str()
                .and_then(|c| denied_by(c, &self.denied))
            {
                Some(why) => Err(ToolError::Args(format!(
                    "refused by project policy ({why}). Do the task another way, or say in your summary why it needs this"
                ))),
                None => shell::run_command(&self.ws, &call.args, &self.limits).await,
            },
            other => Err(ToolError::Args(format!("unknown tool `{other}`"))),
        };
        let (status, text, mutated) = match result {
            Ok(o) => (o.status, o.text, o.mutated),
            // A failed edit or write changed nothing; a failed command may have.
            Err(e) => (
                ToolStatus::Error,
                format!("error: {e}"),
                call.name == "run_command" && !self.read_only,
            ),
        };
        let bytes_total = text.len();
        let (summary, truncated) = bound(&text, self.limits.max_observation_bytes);
        ToolObservation {
            invocation_id: call.id,
            status,
            summary,
            truncated,
            bytes_total,
            mutated,
        }
    }
}

impl Toolbox {
    fn touches_protected(&self, args: &Value) -> bool {
        if self.protected.is_empty() {
            return false;
        }
        let Ok(raw) = arg_str(args, "path") else {
            return false;
        };
        self.ws.resolve(raw).is_ok_and(|p| {
            is_protected(&self.ws.display(&p), &self.protected)
                || p.canonicalize()
                    .is_ok_and(|c| is_protected(&self.ws.display(&c), &self.protected))
        })
    }
}

pub(crate) fn arg_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, ToolError> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::Args(format!("missing string `{key}`")))
}

pub(crate) fn arg_opt_u64(args: &Value, key: &str) -> Option<u64> {
    args.get(key).and_then(Value::as_u64)
}

pub(crate) fn arg_bool(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// A resolved path, or what it really points at, names a secret-looking file.
pub(crate) fn names_secret(path: &std::path::Path) -> bool {
    let real = std::fs::canonicalize(path).ok();
    std::iter::once(path)
        .chain(real.as_deref())
        .any(|p| is_secret_path(&p.to_string_lossy()))
}

fn secret_guard(ws: &Workspace, args: &serde_json::Value) -> Result<(), ToolError> {
    let path = ws.resolve(arg_str(args, "path")?)?;
    if names_secret(&path) {
        return Err(ToolError::Failed(
            "that file looks like it holds secrets; not shown".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod secret_view_tests {
    use super::*;
    use octopus_contracts::InvocationId;
    use serde_json::json;

    async fn run(tb: &Toolbox, name: &str, args: serde_json::Value) -> ToolObservation {
        tb.execute(&ToolCall {
            id: InvocationId::new(),
            provider_call_id: "t".into(),
            name: name.into(),
            args,
        })
        .await
    }

    #[tokio::test]
    async fn reviewer_view_refuses_secret_files_however_named() {
        let dir = tempfile::tempdir().expect("tmp");
        let d = dir.path();
        std::fs::create_dir_all(d.join("src")).expect("mkdir");
        std::fs::write(d.join(".env"), "KEY=sk-live\n").expect("write");
        std::fs::write(d.join("src/app.py"), "KEY = env('KEY')\n").expect("write");
        let tb = Toolbox::new(Workspace::new(d).expect("ws"), ToolLimits::default());
        let reader = tb.hiding_secrets();

        for path in [".env", "src/../.env", ".ENV", "./.env"] {
            let obs = run(&reader, "read_file", json!({"path": path})).await;
            assert_ne!(obs.status, ToolStatus::Ok, "{path}");
            assert!(!obs.summary.contains("sk-live"), "{path}");
        }
        let hits = run(&reader, "search", json!({"pattern": "KEY"})).await;
        assert!(hits.summary.contains("app.py") && !hits.summary.contains("sk-live"));

        // The agent's own toolbox is unchanged.
        let obs = run(&tb, "read_file", json!({"path": ".env"})).await;
        assert!(obs.summary.contains("sk-live"));
    }

    #[tokio::test]
    async fn the_strict_set_creates_files_but_never_overwrites_them() {
        let dir = tempfile::tempdir().expect("tmp");
        let d = dir.path();
        std::fs::write(d.join("lib.py"), "def a(): pass\ndef b(): pass\n").expect("write");
        let tb =
            Toolbox::new(Workspace::new(d).expect("ws"), ToolLimits::default()).creating_only();
        for path in ["lib.py", "./lib.py", "sub/../lib.py"] {
            let obs = run(&tb, "write_file", json!({"path": path, "content": "x"})).await;
            assert_ne!(obs.status, ToolStatus::Ok, "{path}");
        }
        assert!(
            std::fs::read_to_string(d.join("lib.py"))
                .expect("read")
                .contains("def b")
        );
        let obs = run(&tb, "write_file", json!({"path": "new.py", "content": "x"})).await;
        assert_eq!(obs.status, ToolStatus::Ok);
        let obs = run(
            &tb,
            "edit_file",
            json!({"path": "lib.py", "old_text": "def a(): pass", "new_text": "def a(): return 1"}),
        )
        .await;
        assert_eq!(obs.status, ToolStatus::Ok, "{}", obs.summary);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_symlink_to_a_secret_is_refused() {
        let dir = tempfile::tempdir().expect("tmp");
        let d = dir.path();
        std::fs::write(d.join(".env"), "KEY=sk-live\n").expect("write");
        std::os::unix::fs::symlink(d.join(".env"), d.join("notes.txt")).expect("link");
        let tb = Toolbox::new(Workspace::new(d).expect("ws"), ToolLimits::default());
        let obs = run(
            &tb.hiding_secrets(),
            "read_file",
            json!({"path": "notes.txt"}),
        )
        .await;
        assert!(!obs.summary.contains("sk-live"));
    }
}
