//! Project Digital Twin (spec §35): a compact, structured description of
//! the project, built from its files and Director's own records without a
//! model, and updated incrementally.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// A dependency manifest and what it declares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// Workspace-relative path.
    pub path: String,
    /// `cargo`, `npm`, `python`, `go`.
    pub ecosystem: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub dev_dependencies: Vec<String>,
    /// Workspace members (Cargo) or workspaces (npm).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
    /// The test command it implies, run from its folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_command: Option<String>,
    /// Entry points it declares (`main`, `bin`), workspace-relative.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entry_points: Vec<String>,
    /// SHA-256 of the manifest when it was parsed.
    pub hash: String,
}

/// A part of the project: a package or a top-level folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Component {
    pub path: String,
    pub files: usize,
    /// The language with the most files in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

/// A recent task and how it ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSummary {
    pub task_id: String,
    pub objective: String,
    pub state: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectTwin {
    pub schema_version: u32,
    pub updated_at: DateTime<Utc>,
    /// The content digest it describes (spec §35: current version).
    pub version: String,
    pub files: usize,
    /// Language to number of files.
    pub languages: BTreeMap<String, usize>,
    pub manifests: Vec<Manifest>,
    pub components: Vec<Component>,
    pub entry_points: Vec<String>,
    /// Commands that probably run the project's tests.
    pub test_commands: Vec<String>,
    /// Failures Director diagnosed and has not seen fixed.
    #[serde(default)]
    pub known_failures: Vec<String>,
    #[serde(default)]
    pub recent_tasks: Vec<TaskSummary>,
}
