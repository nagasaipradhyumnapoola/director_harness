//! Completion Gate (spec §20, contract rules 2 and 3).
//!
//! The gate reads criteria and evidence and reports what is proven *for the
//! current state of the workspace*. Evidence is fresh only when it was taken
//! on the same edit version, the same file contents, the same environment and
//! with the same evaluator (spec §22). Anything else is stale and counts for
//! nothing.

use octopus_contracts::{
    AcceptanceCriterion, CriterionKind, CriterionStatus, EvidenceRecord, TaskState,
    VerificationMethod, WorkspaceVersion,
};
use serde::Serialize;

/// The state evidence must match to count.
#[derive(Debug, Clone, Copy)]
pub struct Snapshot<'a> {
    /// Edits made through Octopus's tools (also covers ignored files).
    pub version: WorkspaceVersion,
    /// SHA-256 of the workspace contents, when known.
    pub digest: Option<&'a str>,
    pub environment: &'a str,
}

impl Snapshot<'_> {
    /// Version-only snapshot, for code that has no digest (tests, old journals).
    pub const fn version_only(version: WorkspaceVersion) -> Snapshot<'static> {
        Snapshot {
            version,
            digest: None,
            environment: "",
        }
    }
}

/// `os-arch` of this process, e.g. `windows-x86_64`.
pub fn environment() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Identity of what a criterion checks and how. Changing the command or the
/// expected behaviour changes it.
pub fn evaluator_digest(c: &AcceptanceCriterion) -> String {
    octopus_tools::sha256_hex(&format!(
        "{:?}\0{}\0{}",
        c.verification_method,
        c.expected_behavior,
        c.check_command.as_deref().unwrap_or_default()
    ))
}

/// Whether `e` still describes the workspace in `now`.
pub fn is_fresh(e: &EvidenceRecord, c: &AcceptanceCriterion, now: &Snapshot<'_>) -> bool {
    let same = |have: Option<&str>, want: Option<&str>| match want {
        None => true,
        Some(w) => have == Some(w),
    };
    e.evaluated_version == now.version
        && same(e.content_digest.as_deref(), now.digest)
        && same(
            e.environment.as_deref(),
            Some(now.environment).filter(|s| !s.is_empty()),
        )
        && e.evaluator_digest
            .as_deref()
            .is_none_or(|d| d == evaluator_digest(c))
}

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
    /// The same failure kept coming back after repairs, so Octopus stopped
    /// instead of retrying (spec §26). The state still follows the evidence.
    Stalled,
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
    /// Passed criteria that prove the change: command-checked acceptance
    /// criteria that did not already pass before any work was done. Model
    /// verdicts never prove (they can only block).
    pub proving: usize,
    /// Acceptance checks that already passed on the untouched workspace.
    /// They still have to pass, but cannot prove the task (negative control,
    /// spec §21: an evaluator that accepts an unchanged workspace must not
    /// establish completion).
    pub non_discriminating: usize,
    /// Checks that passed before the work and fail now: the change broke them.
    pub regressions: usize,
    /// Protected files (tests, check scripts) that differ from the start of
    /// the run. Checks are only as trustworthy as their definitions.
    pub tampered: usize,
}

impl GateReport {
    /// True only when there is at least one mandatory criterion, every one is
    /// passed (fresh evidence) or explicitly waived, and something that
    /// passed actually proves the change.
    ///
    /// An empty contract is *not* satisfied: "nothing was checked" must never
    /// read as "everything passed". Nor is a contract of checks that all
    /// passed before anything changed: "nothing broke" is not "it is done".
    pub const fn all_satisfied(&self) -> bool {
        self.mandatory > 0
            && self.tampered == 0
            && self.passed + self.waived == self.mandatory
            && (self.proving > 0 || self.passed == 0)
    }

    /// Every check passes, and all of them did before the work too: it broke
    /// nothing, and whether it is what was asked for nobody knows.
    pub const fn only_guarded(&self) -> bool {
        self.passed > 0
            && self.proving == 0
            && self.tampered == 0
            && self.passed + self.waived == self.mandatory
    }
}

/// What the baseline run (before any work) found for `c`, if it ran.
pub fn baseline_status(
    c: &AcceptanceCriterion,
    evidence: &[EvidenceRecord],
) -> Option<CriterionStatus> {
    evidence
        .iter()
        .rev()
        .find(|e| e.baseline && e.criterion_id == c.id)
        .map(|e| e.status)
}

/// True when `c` guards existing behaviour instead of proving the change:
/// declared a regression check, or an acceptance check that already passed
/// before any work.
pub fn is_guard(c: &AcceptanceCriterion, evidence: &[EvidenceRecord]) -> bool {
    c.kind == CriterionKind::Regression
        || baseline_status(c, evidence) == Some(CriterionStatus::Passed)
}

/// Evaluates the gate. For each criterion the latest evidence wins.
pub fn evaluate(
    criteria: &[AcceptanceCriterion],
    evidence: &[EvidenceRecord],
    now: &Snapshot<'_>,
) -> GateReport {
    let mut r = GateReport::default();
    for c in criteria.iter().filter(|c| c.mandatory) {
        r.mandatory += 1;
        if c.status == CriterionStatus::Waived {
            r.waived += 1;
            continue;
        }
        let before = baseline_status(c, evidence);
        let guard = is_guard(c, evidence);
        if c.kind == CriterionKind::Acceptance && before == Some(CriterionStatus::Passed) {
            r.non_discriminating += 1;
        }
        // Baseline evidence says what held before the work; it never counts
        // for the current state, even if the workspace is back to it.
        let latest = evidence
            .iter()
            .filter(|e| e.criterion_id == c.id && !e.baseline)
            .max_by_key(|e| (e.evaluated_version, e.executed_at));
        match latest {
            None => r.unproven += 1,
            Some(e) if !is_fresh(e, c, now) => r.stale += 1,
            Some(e) => match e.status {
                CriterionStatus::Passed => {
                    r.passed += 1;
                    // A model's verdict can hold a run back, never carry it:
                    // an evaluator reading agent-written text can be talked
                    // round, so only an executed check proves the change.
                    if !guard && c.verification_method != VerificationMethod::Model {
                        r.proving += 1;
                    }
                }
                CriterionStatus::Failed => {
                    r.failed += 1;
                    if before == Some(CriterionStatus::Passed) {
                        r.regressions += 1;
                    }
                }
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
    use octopus_contracts::{EvidenceId, TaskId};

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
            content_digest: Some(format!("digest-{v}")),
            evaluator_digest: Some(evaluator_digest(c)),
            environment: Some("test-env".into()),
            baseline: false,
            traces: Vec::new(),
        }
    }

    fn at(v: u64) -> Snapshot<'static> {
        let digest: &'static str = Box::leak(format!("digest-{v}").into_boxed_str());
        Snapshot {
            version: WorkspaceVersion(v),
            digest: Some(digest),
            environment: "test-env",
        }
    }

    #[test]
    fn empty_contract_is_not_satisfied() {
        assert!(!evaluate(&[], &[], &at(0)).all_satisfied());
    }

    #[test]
    fn stale_evidence_does_not_count() {
        let c = AcceptanceCriterion::deterministic("tests pass", "true");
        let ev = [evidence(&c, 1, CriterionStatus::Passed)];
        let r = evaluate(std::slice::from_ref(&c), &ev, &at(2));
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
        let r = evaluate(std::slice::from_ref(&c), &ev, &at(2));
        assert!(r.all_satisfied());
    }

    #[test]
    fn evidence_is_stale_when_contents_environment_or_evaluator_change() {
        let c = AcceptanceCriterion::deterministic("tests pass", "true");
        let ev = [evidence(&c, 3, CriterionStatus::Passed)];
        let check = |now: &Snapshot<'_>, crit: &AcceptanceCriterion| {
            evaluate(std::slice::from_ref(crit), &ev, now).all_satisfied()
        };
        assert!(check(&at(3), &c));

        // Same edit count, different bytes on disk (an out-of-band edit).
        let other = Snapshot {
            digest: Some("digest-changed"),
            ..at(3)
        };
        assert!(!check(&other, &c));

        let elsewhere = Snapshot {
            environment: "other-os",
            ..at(3)
        };
        assert!(!check(&elsewhere, &c));

        // The criterion now runs a different command: old evidence says
        // nothing about it.
        let mut changed = c.clone();
        changed.check_command = Some("false".into());
        assert!(!check(&at(3), &changed));
    }

    #[test]
    fn evidence_without_a_digest_is_never_fresh_when_one_is_known() {
        let c = AcceptanceCriterion::deterministic("tests pass", "true");
        let mut e = evidence(&c, 1, CriterionStatus::Passed);
        e.content_digest = None;
        let r = evaluate(std::slice::from_ref(&c), &[e], &at(1));
        assert_eq!(r.stale, 1);
    }

    fn baseline(c: &AcceptanceCriterion, status: CriterionStatus) -> EvidenceRecord {
        EvidenceRecord {
            baseline: true,
            ..evidence(c, 0, status)
        }
    }

    #[test]
    fn a_check_that_passed_before_the_work_cannot_prove_it() {
        let c = AcceptanceCriterion::deterministic("tests pass", "true");
        let ev = [
            baseline(&c, CriterionStatus::Passed),
            evidence(&c, 1, CriterionStatus::Passed),
        ];
        let r = evaluate(std::slice::from_ref(&c), &ev, &at(1));
        assert_eq!((r.passed, r.proving, r.non_discriminating), (1, 0, 1));
        assert!(!r.all_satisfied());

        // With one check that failed before and passes now, the guard is fine.
        let new = AcceptanceCriterion::deterministic("feature works", "true");
        let mut ev = ev.to_vec();
        ev.push(baseline(&new, CriterionStatus::Failed));
        ev.push(evidence(&new, 1, CriterionStatus::Passed));
        let r = evaluate(&[c, new], &ev, &at(1));
        assert_eq!((r.passed, r.proving), (2, 1));
        assert!(r.all_satisfied());
    }

    #[test]
    fn regressions_are_named_and_block() {
        let guard = AcceptanceCriterion::regression("old tests pass", "true");
        let new = AcceptanceCriterion::deterministic("feature works", "true");
        let ev = [
            baseline(&guard, CriterionStatus::Passed),
            baseline(&new, CriterionStatus::Failed),
            evidence(&guard, 1, CriterionStatus::Failed),
            evidence(&new, 1, CriterionStatus::Passed),
        ];
        let r = evaluate(&[guard.clone(), new.clone()], &ev, &at(1));
        assert_eq!((r.regressions, r.failed, r.proving), (1, 1, 1));
        assert!(!r.all_satisfied());

        // A regression check alone never proves the change.
        let r = evaluate(
            std::slice::from_ref(&guard),
            &[evidence(&guard, 1, CriterionStatus::Passed)],
            &at(1),
        );
        assert!(!r.all_satisfied());
    }

    #[test]
    fn baseline_evidence_never_counts_for_the_current_state() {
        let c = AcceptanceCriterion::deterministic("feature works", "true");
        let r = evaluate(
            std::slice::from_ref(&c),
            &[baseline(&c, CriterionStatus::Passed)],
            &at(0),
        );
        assert_eq!((r.passed, r.unproven), (0, 1));
    }

    #[test]
    fn waived_counts_but_is_reported_separately() {
        let mut c = AcceptanceCriterion::deterministic("docs updated", "true");
        c.status = CriterionStatus::Waived;
        let r = evaluate(std::slice::from_ref(&c), &[], &at(0));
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
                proving: 2,
                ..base
            },
            GateReport {
                mandatory: 2,
                passed: 2,
                non_discriminating: 2,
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

    const FINISHES: [FinishReason; 5] = [
        FinishReason::ModelDone,
        FinishReason::BudgetExhausted,
        FinishReason::Cancelled,
        FinishReason::Error,
        FinishReason::Stalled,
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
