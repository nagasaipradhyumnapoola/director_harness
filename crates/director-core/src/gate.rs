//! Completion Gate (spec §20, contract rules 2 and 3).
//!
//! The gate reads criteria and evidence and reports what is proven *for the
//! current workspace version*. Evidence produced before the last edit is stale
//! and counts for nothing.

use director_contracts::{
    AcceptanceCriterion, CriterionStatus, EvidenceRecord, TaskState, WorkspaceVersion,
};
use serde::Serialize;

/// Why the run loop stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishReason {
    /// The model said the work is done.
    ModelDone,
    /// A budget limit (calls, tokens, cost, wall time) was hit.
    BudgetExhausted,
    /// The user or a signal cancelled the run.
    Cancelled,
    /// An unrecoverable runtime or provider error.
    Error,
}

/// Counts over **mandatory** criteria, evaluated against one workspace version.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct GateReport {
    pub mandatory: usize,
    pub passed: usize,
    pub waived: usize,
    pub failed: usize,
    /// Had evidence, but for an older workspace version.
    pub stale: usize,
    /// No usable evidence (never run, inconclusive, blocked, needs human).
    pub unproven: usize,
}

impl GateReport {
    /// True only when there is at least one mandatory criterion and every one
    /// is passed (fresh evidence) or explicitly waived.
    ///
    /// An empty contract is *not* satisfied: "nothing was checked" must never
    /// read as "everything passed".
    pub const fn all_satisfied(&self) -> bool {
        self.mandatory > 0 && self.passed + self.waived == self.mandatory
    }
}

/// Evaluates the gate. For each criterion the latest evidence wins.
pub fn evaluate(
    criteria: &[AcceptanceCriterion],
    evidence: &[EvidenceRecord],
    current: WorkspaceVersion,
) -> GateReport {
    let mut r = GateReport::default();
    for c in criteria.iter().filter(|c| c.mandatory) {
        r.mandatory += 1;
        if c.status == CriterionStatus::Waived {
            r.waived += 1;
            continue;
        }
        let latest = evidence
            .iter()
            .filter(|e| e.criterion_id == c.id)
            .max_by_key(|e| (e.evaluated_version, e.executed_at));
        match latest {
            None => r.unproven += 1,
            Some(e) if e.evaluated_version != current => r.stale += 1,
            Some(e) => match e.status {
                CriterionStatus::Passed => r.passed += 1,
                CriterionStatus::Failed => r.failed += 1,
                _ => r.unproven += 1,
            },
        }
    }
    r
}

/// Picks the terminal state for a finished run.
///
/// Spec rules this must respect:
/// - `VERIFIED` only when `gate.all_satisfied()` (rule 2).
/// - Budget exhausted with unverified criteria is never `VERIFIED` (rule 3).
/// - A cancelled run ends `CANCELLED` (rule 4).
/// - The result is always a terminal state.
///
/// Policy:
/// - Every mandatory criterion proven on the current version: `VERIFIED`,
///   however the loop ended (the evidence is fresh, so the claim is true).
/// - Some proven, some not: `PARTIALLY_VERIFIED`.
/// - Nothing proven and something failed, or the run crashed: `FAILED`.
/// - Nothing to prove (no checks) or only unproven/stale evidence:
///   `COMPLETED_WITH_LIMITATIONS`, i.e. "work happened, nothing verified".
pub fn decide_terminal_state(gate: &GateReport, finish: FinishReason) -> TaskState {
    if finish == FinishReason::Cancelled {
        return TaskState::Cancelled;
    }
    if gate.all_satisfied() {
        return TaskState::Verified;
    }
    if gate.passed + gate.waived > 0 {
        return TaskState::PartiallyVerified;
    }
    if finish == FinishReason::Error || gate.failed > 0 {
        return TaskState::Failed;
    }
    TaskState::CompletedWithLimitations
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use director_contracts::{EvidenceId, TaskId, VerificationMethod};

    fn evidence(c: &AcceptanceCriterion, v: u64, status: CriterionStatus) -> EvidenceRecord {
        EvidenceRecord {
            schema_version: 1,
            id: EvidenceId::new(),
            task_id: TaskId::new(),
            criterion_id: c.id,
            evaluated_version: WorkspaceVersion(v),
            method: VerificationMethod::Deterministic,
            executed_at: Utc::now(),
            procedure: "check".into(),
            observed_result: String::new(),
            status,
            limitations: vec![],
        }
    }

    #[test]
    fn empty_contract_is_not_satisfied() {
        assert!(!evaluate(&[], &[], WorkspaceVersion(0)).all_satisfied());
    }

    #[test]
    fn stale_evidence_does_not_count() {
        let c = AcceptanceCriterion::deterministic("tests pass", "true");
        let ev = [evidence(&c, 1, CriterionStatus::Passed)];
        let r = evaluate(std::slice::from_ref(&c), &ev, WorkspaceVersion(2));
        assert_eq!(r.stale, 1);
        assert!(!r.all_satisfied());
    }

    #[test]
    fn latest_fresh_evidence_wins() {
        let c = AcceptanceCriterion::deterministic("tests pass", "true");
        let ev = [
            evidence(&c, 1, CriterionStatus::Failed),
            evidence(&c, 2, CriterionStatus::Passed),
        ];
        let r = evaluate(std::slice::from_ref(&c), &ev, WorkspaceVersion(2));
        assert!(r.all_satisfied());
    }

    #[test]
    fn waived_counts_but_is_reported_separately() {
        let mut c = AcceptanceCriterion::deterministic("docs updated", "true");
        c.status = CriterionStatus::Waived;
        let r = evaluate(std::slice::from_ref(&c), &[], WorkspaceVersion(0));
        assert_eq!((r.waived, r.passed), (1, 0));
        assert!(r.all_satisfied());
    }

    // Invariants for `decide_terminal_state`, whatever policy it picks.

    fn reports() -> Vec<GateReport> {
        let base = GateReport::default();
        vec![
            base,
            GateReport {
                mandatory: 2,
                passed: 2,
                ..base
            },
            GateReport {
                mandatory: 2,
                passed: 1,
                failed: 1,
                ..base
            },
            GateReport {
                mandatory: 2,
                passed: 1,
                stale: 1,
                ..base
            },
            GateReport {
                mandatory: 1,
                failed: 1,
                ..base
            },
            GateReport {
                mandatory: 1,
                unproven: 1,
                ..base
            },
            GateReport {
                mandatory: 2,
                passed: 1,
                waived: 1,
                ..base
            },
        ]
    }

    const FINISHES: [FinishReason; 4] = [
        FinishReason::ModelDone,
        FinishReason::BudgetExhausted,
        FinishReason::Cancelled,
        FinishReason::Error,
    ];

    #[test]
    fn result_is_always_terminal() {
        for g in reports() {
            for f in FINISHES {
                assert!(decide_terminal_state(&g, f).is_terminal(), "{g:?} {f:?}");
            }
        }
    }

    #[test]
    fn verified_requires_satisfied_gate() {
        for g in reports() {
            for f in FINISHES {
                if decide_terminal_state(&g, f) == TaskState::Verified {
                    assert!(g.all_satisfied(), "{g:?} {f:?}");
                }
            }
        }
    }

    #[test]
    fn cancelled_run_ends_cancelled() {
        for g in reports() {
            assert_eq!(
                decide_terminal_state(&g, FinishReason::Cancelled),
                TaskState::Cancelled
            );
        }
    }
}
