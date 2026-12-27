//! Tool calls requested by the model and the bounded observations returned.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::InvocationId;

/// Description of a tool offered to the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema for the arguments object.
    pub input_schema: Value,
}

/// A tool call the model asked for. The kernel decides whether it runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: InvocationId,
    /// Provider-side id, echoed back when returning the result.
    pub provider_call_id: String,
    pub name: String,
    pub args: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Ok,
    Error,
    Denied,
    TimedOut,
}

/// Result of a tool call, already bounded for the model's context.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolObservation {
    pub invocation_id: InvocationId,
    pub status: ToolStatus,
    /// Bounded text shown to the model.
    pub summary: String,
    /// True when `summary` was cut down from a larger output.
    pub truncated: bool,
    /// Size of the full output before truncation.
    pub bytes_total: usize,
    /// True when the call may have changed the workspace.
    pub mutated: bool,
}
