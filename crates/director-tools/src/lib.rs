//! Environment tools offered to the model: read, list, search, edit, write, run.
//!
//! Every path is resolved inside one workspace root; anything that escapes it
//! is refused. Every result is bounded before it reaches the model, with the
//! original size reported so the model knows output was cut.

mod bound;
pub mod diff;
mod fs;
mod search;
mod shell;
mod workspace;

use director_contracts::{ToolCall, ToolObservation, ToolSpec, ToolStatus};
use serde_json::{Value, json};

pub use bound::bound;
pub use diff::{WorkspaceDiff, base_commit, is_secret_path, workspace_diff};
pub use shell::{CommandOutput, kill_tree, run_shell};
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
}

impl Toolbox {
    pub const fn new(ws: Workspace, limits: ToolLimits) -> Self {
        Self { ws, limits }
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
            "read_file" => fs::read_file(&self.ws, &call.args),
            "list_dir" => fs::list_dir(&self.ws, &call.args),
            "search" => search::search(&self.ws, &call.args).await,
            "edit_file" => fs::edit_file(&self.ws, &call.args),
            "write_file" => fs::write_file(&self.ws, &call.args),
            "run_command" => shell::run_command(&self.ws, &call.args, &self.limits).await,
            other => Err(ToolError::Args(format!("unknown tool `{other}`"))),
        };
        let (status, text, mutated) = match result {
            Ok(o) => (o.status, o.text, o.mutated),
            // A failed edit or write changed nothing; a failed command may have.
            Err(e) => (
                ToolStatus::Error,
                format!("error: {e}"),
                call.name == "run_command",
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
