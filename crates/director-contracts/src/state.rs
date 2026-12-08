//! Task states (spec §15). Which transitions are legal is decided by the kernel
//! (`director_core::state_machine`), not here.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TaskState {
    Created,
    Understanding,
    Ready,
    Planning,
    Executing,
    Verifying,
    Diagnosing,
    Repairing,
    AwaitingApproval,
    AwaitingAcceptance,
    Blocked,
    Paused,
    // Terminal states.
    Verified,
    PartiallyVerified,
    CompletedWithLimitations,
    Failed,
    Cancelled,
}

impl TaskState {
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Verified
                | Self::PartiallyVerified
                | Self::CompletedWithLimitations
                | Self::Failed
                | Self::Cancelled
        )
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "CREATED",
            Self::Understanding => "UNDERSTANDING",
            Self::Ready => "READY",
            Self::Planning => "PLANNING",
            Self::Executing => "EXECUTING",
            Self::Verifying => "VERIFYING",
            Self::Diagnosing => "DIAGNOSING",
            Self::Repairing => "REPAIRING",
            Self::AwaitingApproval => "AWAITING_APPROVAL",
            Self::AwaitingAcceptance => "AWAITING_ACCEPTANCE",
            Self::Blocked => "BLOCKED",
            Self::Paused => "PAUSED",
            Self::Verified => "VERIFIED",
            Self::PartiallyVerified => "PARTIALLY_VERIFIED",
            Self::CompletedWithLimitations => "COMPLETED_WITH_LIMITATIONS",
            Self::Failed => "FAILED",
            Self::Cancelled => "CANCELLED",
        }
    }

    pub const ALL: [Self; 17] = [
        Self::Created,
        Self::Understanding,
        Self::Ready,
        Self::Planning,
        Self::Executing,
        Self::Verifying,
        Self::Diagnosing,
        Self::Repairing,
        Self::AwaitingApproval,
        Self::AwaitingAcceptance,
        Self::Blocked,
        Self::Paused,
        Self::Verified,
        Self::PartiallyVerified,
        Self::CompletedWithLimitations,
        Self::Failed,
        Self::Cancelled,
    ];
}

impl fmt::Display for TaskState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serde_name_matches_as_str() {
        for s in TaskState::ALL {
            let json = serde_json::to_string(&s).expect("serialise");
            assert_eq!(json, format!("\"{}\"", s.as_str()));
        }
    }
}
