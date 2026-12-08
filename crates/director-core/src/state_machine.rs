//! Legal task-state transitions (spec §15).
//!
//! Only the kernel commits transitions. This module answers "is `from -> to`
//! structurally allowed?". The extra condition on `VERIFIED` (the Completion
//! Gate) is checked by the kernel, because it needs evidence, not just states.

use director_contracts::TaskState::{self, *};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("illegal transition {from} -> {to}")]
pub struct TransitionError {
    pub from: TaskState,
    pub to: TaskState,
}

/// States reachable from `from` in one step, excluding `CANCELLED`
/// (always reachable from any non-terminal state, rule 4).
const fn successors(from: TaskState) -> &'static [TaskState] {
    match from {
        Created => &[Understanding, Ready, Failed],
        Understanding => &[Ready, Blocked, AwaitingApproval, Failed],
        Ready => &[Planning, Executing],
        Planning => &[Executing, Blocked, AwaitingApproval, Failed],
        Executing => &[
            Verifying,
            AwaitingApproval,
            Blocked,
            Paused,
            Failed,
            PartiallyVerified,
            CompletedWithLimitations,
        ],
        Verifying => &[
            Verified,
            AwaitingAcceptance,
            Executing,
            Diagnosing,
            PartiallyVerified,
            CompletedWithLimitations,
            Failed,
        ],
        Diagnosing => &[
            Repairing,
            Blocked,
            Failed,
            PartiallyVerified,
            CompletedWithLimitations,
        ],
        Repairing => &[Executing, Verifying, Failed],
        AwaitingApproval => &[Executing, Planning, Blocked, Failed],
        AwaitingAcceptance => &[Verified, Executing, CompletedWithLimitations],
        Blocked => &[Ready, Executing, Failed, CompletedWithLimitations],
        Paused => &[Ready, Executing],
        Verified | PartiallyVerified | CompletedWithLimitations | Failed | Cancelled => &[],
    }
}

/// Checks the structural rule for one transition.
pub fn check(from: TaskState, to: TaskState) -> Result<(), TransitionError> {
    let ok = if from.is_terminal() {
        false
    } else {
        to == Cancelled || successors(from).contains(&to)
    };
    if ok {
        Ok(())
    } else {
        Err(TransitionError { from, to })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_reachable_from_every_non_terminal_state() {
        for s in TaskState::ALL.into_iter().filter(|s| !s.is_terminal()) {
            assert!(check(s, Cancelled).is_ok(), "{s} -> CANCELLED");
        }
    }

    #[test]
    fn terminal_states_have_no_exits() {
        for from in TaskState::ALL.into_iter().filter(|s| s.is_terminal()) {
            for to in TaskState::ALL {
                assert!(check(from, to).is_err(), "{from} -> {to}");
            }
        }
    }

    #[test]
    fn verified_only_after_verification_or_acceptance() {
        for from in TaskState::ALL {
            if check(from, Verified).is_ok() {
                assert!(
                    matches!(from, Verifying | AwaitingAcceptance),
                    "{from} -> VERIFIED"
                );
            }
        }
    }

    #[test]
    fn no_self_loops() {
        for s in TaskState::ALL {
            assert!(check(s, s).is_err(), "{s} -> {s}");
        }
    }
}
