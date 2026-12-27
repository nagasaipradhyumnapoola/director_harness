//! Automated code review of a run's changes (ADR-013).
//!
//! A reviewer model reads the diff the way a human reviewer (or a review bot)
//! would and returns findings. Findings are opinions, not evidence: they can
//! send the agent back to repair and can hold a run below `VERIFIED`, but they
//! can never make a run `VERIFIED`. Only deterministic checks do that.

use serde::{Deserialize, Serialize};

use crate::{Usage, WorkspaceVersion};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Breaks the task, loses data, or opens a security hole.
    Critical,
    /// A real bug or a missed requirement.
    Major,
    /// Worth fixing, not wrong.
    Minor,
    /// Style or taste.
    Nit,
}

impl Severity {
    /// Critical and major findings send the agent back to repair.
    pub const fn is_blocking(self) -> bool {
        matches!(self, Self::Critical | Self::Major)
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "critical" | "blocker" => Some(Self::Critical),
            "major" | "high" | "bug" => Some(Self::Major),
            "minor" | "medium" | "low" => Some(Self::Minor),
            "nit" | "nitpick" | "style" | "info" => Some(Self::Nit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewFinding {
    pub severity: Severity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewReport {
    /// Model reference of the reviewer, e.g. `anthropic/claude-sonnet-4-5`.
    pub reviewer: String,
    /// The workspace version the diff was taken at.
    pub workspace_version: WorkspaceVersion,
    pub summary: String,
    pub findings: Vec<ReviewFinding>,
    pub diff_bytes: usize,
    /// The diff was cut to fit; the reviewer saw only part of it.
    pub truncated: bool,
    pub usage: Usage,
    /// Set when the review could not be completed (no diff, model error).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ReviewReport {
    pub fn blocking(&self) -> impl Iterator<Item = &ReviewFinding> {
        self.findings.iter().filter(|f| f.severity.is_blocking())
    }

    pub fn blocking_count(&self) -> usize {
        self.blocking().count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn severities_parse_common_spellings() {
        assert_eq!(Severity::parse("HIGH"), Some(Severity::Major));
        assert_eq!(Severity::parse(" nitpick "), Some(Severity::Nit));
        assert_eq!(Severity::parse("??"), None);
        assert!(Severity::Critical.is_blocking() && !Severity::Minor.is_blocking());
    }
}
