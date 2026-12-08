//! The kernel: owns task state, the journal, budgets, the workspace version
//! and evidence. Every state change goes through here and is journaled.

use std::time::Duration;

use chrono::Utc;
use director_contracts::{
    BudgetLimits, CriterionStatus, Event, EventId, EventKind, EvidenceId, EvidenceRecord,
    GoalContract, ReviewReport, RunId, TaskId, TaskState, ToolCall, ToolObservation, Usage,
    VerificationMethod, WorkspaceVersion,
};
use director_tools::{Workspace, bound, run_shell};
use tokio::sync::mpsc;

use crate::{
    budget::BudgetGovernor,
    gate::{self, FinishReason, GateReport},
    journal::{Journal, JournalError},
    state_machine::{self, TransitionError},
};

#[derive(Debug, thiserror::Error)]
pub enum KernelError {
    #[error(transparent)]
    Journal(#[from] JournalError),
    #[error(transparent)]
    Transition(#[from] TransitionError),
    #[error("completion gate refused VERIFIED: {0:?}")]
    GateRejected(GateReport),
}

const MAX_AGENT_LINE_BYTES: usize = 4096;
const MAX_EVIDENCE_OUTPUT_BYTES: usize = 6000;

pub struct Kernel {
    journal: Journal,
    task_id: TaskId,
    run_id: RunId,
    state: TaskState,
    seq: u64,
    goal: GoalContract,
    evidence: Vec<EvidenceRecord>,
    version: WorkspaceVersion,
    budget: BudgetGovernor,
    sink: Option<mpsc::UnboundedSender<Event>>,
    last_review: Option<ReviewReport>,
    /// The latest review raised blocking findings and review is `blocking`.
    review_objection: bool,
}

impl Kernel {
    /// Creates the task and its first run, and journals `TaskCreated`.
    pub async fn start(
        journal: Journal,
        goal: GoalContract,
        backend_ref: &str,
        limits: BudgetLimits,
        sink: Option<mpsc::UnboundedSender<Event>>,
    ) -> Result<Self, KernelError> {
        let (task_id, run_id) = (TaskId::new(), RunId::new());
        journal
            .begin_run(run_id, task_id, backend_ref, Utc::now())
            .await?;
        let mut k = Self {
            journal,
            task_id,
            run_id,
            state: TaskState::Created,
            seq: 0,
            goal: goal.clone(),
            evidence: Vec::new(),
            version: WorkspaceVersion::default(),
            budget: BudgetGovernor::new(limits),
            sink,
            last_review: None,
            review_objection: false,
        };
        k.emit(EventKind::TaskCreated { goal }).await?;
        Ok(k)
    }

    pub const fn task_id(&self) -> TaskId {
        self.task_id
    }
    pub const fn run_id(&self) -> RunId {
        self.run_id
    }
    pub const fn state(&self) -> TaskState {
        self.state
    }
    pub const fn goal(&self) -> &GoalContract {
        &self.goal
    }
    pub fn evidence(&self) -> &[EvidenceRecord] {
        &self.evidence
    }
    pub const fn budget(&self) -> &BudgetGovernor {
        &self.budget
    }

    async fn emit(&mut self, kind: EventKind) -> Result<(), KernelError> {
        self.seq += 1;
        let event = Event {
            id: EventId::new(),
            task_id: self.task_id,
            run_id: self.run_id,
            seq: self.seq,
            at: Utc::now(),
            kind,
        };
        self.journal.append(&event).await?;
        if let Some(sink) = &self.sink {
            let _ = sink.send(event);
        }
        Ok(())
    }

    /// Commits a transition. `VERIFIED` additionally requires the gate (rule 2).
    pub async fn transition(
        &mut self,
        to: TaskState,
        reason: impl Into<String>,
    ) -> Result<(), KernelError> {
        state_machine::check(self.state, to)?;
        if to == TaskState::Verified {
            let report = self.gate();
            if !report.all_satisfied() {
                return Err(KernelError::GateRejected(report));
            }
        }
        let from = self.state;
        self.emit(EventKind::StateChanged {
            from,
            to,
            reason: reason.into(),
        })
        .await?;
        self.state = to;
        Ok(())
    }

    pub const fn workspace_version(&self) -> WorkspaceVersion {
        self.version
    }

    pub const fn last_review(&self) -> Option<&ReviewReport> {
        self.last_review.as_ref()
    }

    /// Journals a review. With `blocking`, the run stays below VERIFIED until
    /// a review finishes with no critical or major findings: a review that
    /// could not finish counts as an objection.
    pub async fn record_review(
        &mut self,
        report: ReviewReport,
        blocking: bool,
    ) -> Result<(), KernelError> {
        self.budget.record(&report.usage);
        // An empty diff shows nothing, so it cannot clear an earlier objection
        // (the change may have been hidden from it, e.g. by ignore rules).
        let saw_nothing = report.error.is_none() && report.diff_bytes == 0;
        if !saw_nothing {
            self.review_objection =
                blocking && (report.error.is_some() || report.blocking_count() > 0);
        }
        self.last_review = Some(report.clone());
        self.emit(EventKind::ReviewCompleted { report }).await
    }

    pub async fn record_model(
        &mut self,
        text: &str,
        tool_calls: usize,
        usage: Usage,
    ) -> Result<(), KernelError> {
        self.budget.record(&usage);
        self.emit(EventKind::ModelResponse {
            text: text.to_owned(),
            tool_calls,
            usage,
        })
        .await
    }

    pub async fn record_tool_requested(&mut self, call: &ToolCall) -> Result<(), KernelError> {
        self.emit(EventKind::ToolRequested { call: call.clone() })
            .await
    }

    /// Journals a tool result. A mutating call makes all earlier evidence stale.
    pub async fn record_tool_completed(
        &mut self,
        obs: &ToolObservation,
    ) -> Result<(), KernelError> {
        if obs.mutated {
            self.version = self.version.next();
        }
        self.emit(EventKind::ToolCompleted {
            observation: obs.clone(),
            workspace_version: self.version,
        })
        .await
    }

    pub async fn record_agent_line(&mut self, agent: &str, line: &str) -> Result<(), KernelError> {
        let (line, _) = bound(line, MAX_AGENT_LINE_BYTES);
        self.emit(EventKind::AgentOutput {
            agent: agent.to_owned(),
            line,
        })
        .await
    }

    /// Files changed outside Director's tools (external agent).
    pub async fn workspace_changed(&mut self) -> Result<(), KernelError> {
        self.version = self.version.next();
        self.emit(EventKind::WorkspaceChanged {
            workspace_version: self.version,
        })
        .await
    }

    pub fn gate(&self) -> GateReport {
        gate::evaluate(&self.goal.acceptance_criteria, &self.evidence, self.version)
    }

    /// Runs every deterministic check against the current workspace version
    /// and journals the evidence. The model never sees or picks the commands'
    /// results before they are recorded.
    pub async fn verify(
        &mut self,
        ws: &Workspace,
        timeout: Duration,
    ) -> Result<GateReport, KernelError> {
        let checks: Vec<_> = self
            .goal
            .acceptance_criteria
            .iter()
            .filter(|c| {
                c.verification_method == VerificationMethod::Deterministic
                    && c.status != CriterionStatus::Waived
            })
            .filter_map(|c| c.check_command.clone().map(|cmd| (c.id, cmd)))
            .collect();
        for (criterion_id, command) in checks {
            let (status, observed, limitations) =
                match run_shell(&command, ws.root(), timeout).await {
                    Ok(r) if r.timed_out => (
                        CriterionStatus::Failed,
                        format!("timed out after {}s", timeout.as_secs()),
                        vec!["check timed out".to_owned()],
                    ),
                    Ok(r) => {
                        let code = r
                            .exit_code
                            .map_or_else(|| "signal".to_owned(), |c| c.to_string());
                        let status = if r.exit_code == Some(0) {
                            CriterionStatus::Passed
                        } else {
                            CriterionStatus::Failed
                        };
                        (
                            status,
                            format!(
                                "exit code: {code}\n{}",
                                bound(&r.output, MAX_EVIDENCE_OUTPUT_BYTES).0
                            ),
                            vec![],
                        )
                    }
                    Err(e) => (
                        CriterionStatus::Blocked,
                        format!("could not run check: {e}"),
                        vec!["check did not run".to_owned()],
                    ),
                };
            let evidence = EvidenceRecord {
                schema_version: director_contracts::SCHEMA_VERSION,
                id: EvidenceId::new(),
                task_id: self.task_id,
                criterion_id,
                evaluated_version: self.version,
                method: VerificationMethod::Deterministic,
                executed_at: Utc::now(),
                procedure: command,
                observed_result: observed,
                status,
                limitations,
            };
            if let Some(c) = self
                .goal
                .acceptance_criteria
                .iter_mut()
                .find(|c| c.id == criterion_id)
            {
                c.status = status;
                c.evidence_ids.push(evidence.id);
            }
            self.emit(EventKind::EvidenceRecorded {
                evidence: evidence.clone(),
            })
            .await?;
            self.evidence.push(evidence);
        }
        Ok(self.gate())
    }

    /// Ends the run in the terminal state the gate policy picks.
    pub async fn finish(
        &mut self,
        reason: FinishReason,
        summary: &str,
    ) -> Result<TaskState, KernelError> {
        let mut target = gate::decide_terminal_state(&self.gate(), reason);
        if target == TaskState::Verified && self.review_objection {
            // Checks pass, but the reviewer's blocking findings stand.
            target = TaskState::PartiallyVerified;
        }
        if state_machine::check(self.state, target).is_err() && self.state != TaskState::Verifying {
            // e.g. EXECUTING -> VERIFIED must pass through VERIFYING.
            self.transition(TaskState::Verifying, "closing the run")
                .await?;
        }
        self.transition(target, format!("{reason:?}")).await?;
        let usage = self.budget.used();
        self.emit(EventKind::RunFinished {
            state: target,
            summary: summary.to_owned(),
            usage,
        })
        .await?;
        Ok(target)
    }
}
