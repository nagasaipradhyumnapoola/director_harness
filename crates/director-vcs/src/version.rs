//! The immutable `ProjectVersion` (spec §60) and checkpoint kinds (§63).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::store::ObjectId;

/// Why a version was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointKind {
    /// The first version of a project.
    Baseline,
    /// Asked for by a person.
    User,
    /// Taken automatically before Director replaces files (restore, switch,
    /// merge), so nothing in the working tree is ever lost.
    Recovery,
    /// Before an agent run or another risky operation.
    PreRisk,
    /// After a run that did not verify.
    Milestone,
    /// After a run the Completion Gate verified.
    Verified,
    Experiment,
    CloudPush,
    Merge,
    CatchUp,
    /// The result of restoring an earlier version.
    Restore,
}

impl CheckpointKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Baseline => "baseline",
            Self::User => "user",
            Self::Recovery => "recovery",
            Self::PreRisk => "pre_risk",
            Self::Milestone => "milestone",
            Self::Verified => "verified",
            Self::Experiment => "experiment",
            Self::CloudPush => "cloud_push",
            Self::Merge => "merge",
            Self::CatchUp => "catch_up",
            Self::Restore => "restore",
        }
    }
}

/// One immutable version of a project. Its id is the hash of its contents,
/// so changing anything would make a different version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectVersion {
    pub schema: u32,
    pub project_id: String,
    /// One parent normally; two for a merge; none for the baseline.
    pub parents: Vec<ObjectId>,
    pub kind: CheckpointKind,
    /// The project's files (spec: `filesystem_root`).
    pub tree: ObjectId,
    /// Director's state for the project at the same moment: the journal
    /// (conversations, tasks, requirements, evidence, decisions), memory,
    /// policies, skill locks and the rest of the state folder. `None` when
    /// the caller captured files only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<ObjectId>,
    /// SHA-256 workspace digest of the files, as evidence records it. It
    /// binds verification results to this exact content (spec §65).
    pub content_digest: String,
    pub files: u64,
    pub bytes: u64,
    /// The journal's last event when the state was captured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_event_cursor: Option<i64>,
    pub created_at: DateTime<Utc>,
    /// `user`, `director`, or `agent:<name>`.
    pub created_by: String,
    pub device: String,
    pub execution_host: String,
    pub description: String,
    /// Tasks whose runs ended in this version.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_from: Option<ObjectId>,
    /// Files in scope that could not be read and are not in the version.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<String>,
    /// Operations under way outside Director when the version was made,
    /// whose effects may be partial (spec §62: identify them, do not hide).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub incomplete: Vec<String>,
}

/// The name of the machine, for the Time Machine.
pub fn device_name() -> String {
    ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_owned())
}

/// Where the work ran: `local`, unless a remote runtime says otherwise.
pub fn execution_host() -> String {
    std::env::var("DIRECTOR_EXECUTION_HOST")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "local".to_owned())
}
