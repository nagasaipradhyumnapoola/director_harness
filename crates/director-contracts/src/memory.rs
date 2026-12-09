//! Project memory records (spec §32): what the project should remember
//! across conversations, with where it came from and how far to trust it.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::MemoryId;

/// How far a record can be trusted (spec §32: "distinguish confirmed
/// instructions, verified observations, agent hypotheses and exploratory
/// conversations").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    /// Said or confirmed by the user.
    Instruction,
    /// Established by evidence (a check, a verified fix).
    Observation,
    /// Proposed by an agent, not verified.
    Hypothesis,
    /// From exploratory conversation; context only.
    Exploratory,
}

impl MemoryKind {
    pub const ALL: [Self; 4] = [
        Self::Instruction,
        Self::Observation,
        Self::Hypothesis,
        Self::Exploratory,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Instruction => "instruction",
            Self::Observation => "observation",
            Self::Hypothesis => "hypothesis",
            Self::Exploratory => "exploratory",
        }
    }
}

/// What a record is about (spec §32, memory categories).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryCategory {
    Requirement,
    Preference,
    Architecture,
    DesignSystem,
    CodingStandard,
    Security,
    Decision,
    Policy,
    TaskHistory,
    Research,
    PositiveExperience,
    NegativeExperience,
    RootCause,
    Dependency,
    CodeRelationship,
    Evidence,
    Other,
}

impl MemoryCategory {
    pub const ALL: [Self; 17] = [
        Self::Requirement,
        Self::Preference,
        Self::Architecture,
        Self::DesignSystem,
        Self::CodingStandard,
        Self::Security,
        Self::Decision,
        Self::Policy,
        Self::TaskHistory,
        Self::Research,
        Self::PositiveExperience,
        Self::NegativeExperience,
        Self::RootCause,
        Self::Dependency,
        Self::CodeRelationship,
        Self::Evidence,
        Self::Other,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Requirement => "requirement",
            Self::Preference => "preference",
            Self::Architecture => "architecture",
            Self::DesignSystem => "design_system",
            Self::CodingStandard => "coding_standard",
            Self::Security => "security",
            Self::Decision => "decision",
            Self::Policy => "policy",
            Self::TaskHistory => "task_history",
            Self::Research => "research",
            Self::PositiveExperience => "positive_experience",
            Self::NegativeExperience => "negative_experience",
            Self::RootCause => "root_cause",
            Self::Dependency => "dependency",
            Self::CodeRelationship => "code_relationship",
            Self::Evidence => "evidence",
            Self::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().replace('-', "_").to_ascii_lowercase();
        Self::ALL.into_iter().find(|c| c.as_str() == s)
    }

    /// The logical tier (spec §32): L1 active requirements, L2 structure
    /// and decisions, L3 verified experience.
    pub const fn tier(self) -> u8 {
        match self {
            Self::Requirement | Self::Preference | Self::Security | Self::Policy => 1,
            Self::Architecture
            | Self::DesignSystem
            | Self::CodingStandard
            | Self::Decision
            | Self::Dependency
            | Self::CodeRelationship => 2,
            Self::PositiveExperience
            | Self::NegativeExperience
            | Self::RootCause
            | Self::Evidence
            | Self::TaskHistory
            | Self::Research
            | Self::Other => 3,
        }
    }
}

/// One memory record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryRecord {
    pub schema_version: u32,
    pub id: MemoryId,
    pub category: MemoryCategory,
    pub kind: MemoryKind,
    /// One compact statement.
    pub statement: String,
    /// `project`, `agent:<name>` or `task:<id>`.
    pub scope: String,
    /// Who or what wrote it: `user`, `run:<task id>`, `import:<file>`.
    pub source: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// References to evidence, failure records or files.
    #[serde(default)]
    pub evidence: Vec<String>,
    /// The project version it was true of (a content digest or commit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Paths or keywords it applies to; empty means the whole project.
    #[serde(default)]
    pub applies_to: Vec<String>,
    /// Always in the compiled context, never trimmed.
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub user_confirmed: bool,
    /// False once forgotten or superseded; kept for provenance.
    pub valid: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<MemoryId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<MemoryId>,
    #[serde(default)]
    pub related: Vec<MemoryId>,
    /// Starts at 1; every edit adds one and keeps the old revision.
    pub revision: u32,
}
