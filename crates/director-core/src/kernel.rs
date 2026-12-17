//! The kernel: owns task state, the journal, budgets, the workspace version
//! and evidence. Every state change goes through here and is journaled.

use std::{collections::BTreeMap, time::Duration};

use chrono::Utc;
use director_contracts::{
    BudgetLimits, CriterionId, CriterionStatus, Event, EventId, EventKind, EvidenceId,
    EvidenceRecord, FailureRecord, FailureResolution, GoalContract, ReviewReport, RunId, TaskId,
    TaskState, ToolCall, ToolObservation, TraceFailure, Usage, VerificationMethod,
    WorkspaceVersion,
};

use director_tools::{
    ContentDigest, SecretEnv, Workspace, bound, digest_async, protected_digest_async, run_check,
};
use tokio::sync::mpsc;

use crate::{
    budget::BudgetGovernor,
    gate::{self, FinishReason, GateReport, Snapshot},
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
/// Changed paths listed in one `WorkspaceChanged` event.
const MAX_CHANGED_PATHS: usize = 50;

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
    /// The workspace whose contents evidence is bound to, once a run binds it.
    workspace: Option<Workspace>,
    /// Contents at the last measurement. The gate compares evidence with it.
    digest: Option<ContentDigest>,
    environment: String,
    last_check_time: Duration,
    /// What the checks get, and nothing else does.
    secrets: SecretEnv,
    /// Protected files as the run found them, once bound.
    protected_start: Option<BTreeMap<String, String>>,
    /// Protected files that currently differ from the start.
    tampered: Vec<String>,
    /// Contents when the run bound the workspace: "changed in this run".
    start_digest: Option<ContentDigest>,
    /// Diagnosed failures not yet resolved, with the file hashes at the
    /// time, so the correction can be read off when the checks pass.
    open_failures: Vec<(FailureRecord, BTreeMap<String, String>)>,
    /// Every diagnosis of this run, and how each ended (spec §25).
    failures: Vec<FailureRecord>,
    resolutions: Vec<FailureResolution>,
}

/// Paths that differ between two file-hash maps.
fn changed_between(old: &BTreeMap<String, String>, new: &BTreeMap<String, String>) -> Vec<String> {
    let mut out: Vec<String> = old
        .iter()
        .filter(|(p, h)| new.get(*p) != Some(h))
        .map(|(p, _)| p.clone())
        .chain(new.keys().filter(|p| !old.contains_key(*p)).cloned())
        .collect();
    out.sort_unstable();
    out
}

/// One run of one check command.
struct CheckRun {
    status: CriterionStatus,
    observed: String,
    limitations: Vec<String>,
    traces: Vec<TraceFailure>,
}

async fn execute_check(
    command: &str,
    root: &std::path::Path,
    timeout: Duration,
    secrets: &SecretEnv,
) -> CheckRun {
    match run_check(command, root, timeout, secrets).await {
        Ok(r) if r.timed_out => CheckRun {
            status: CriterionStatus::Failed,
            observed: format!("timed out after {}s", timeout.as_secs()),
            limitations: vec!["check timed out".to_owned()],
            traces: Vec::new(),
        },
        Ok(r) => {
            let code = r
                .exit_code
                .map_or_else(|| "signal".to_owned(), |c| c.to_string());
            let status = if r.exit_code == Some(0) {
                CriterionStatus::Passed
            } else {
                CriterionStatus::Failed
            };
            // Parsed from the full output: the stored excerpt may cut the
            // middle of a long traceback.
            let traces = if status == CriterionStatus::Failed {
                crate::trace::parse(&r.output, root)
            } else {
                Vec::new()
            };
            CheckRun {
                status,
                observed: format!(
                    "exit code: {code}\n{}",
                    bound(&r.output, MAX_EVIDENCE_OUTPUT_BYTES).0
                ),
                limitations: vec![],
                traces,
            }
        }
        Err(e) => CheckRun {
            status: CriterionStatus::Blocked,
            observed: format!("could not run check: {e}"),
            limitations: vec!["check did not run".to_owned()],
            traces: Vec::new(),
        },
    }
}

/// The workspace state a piece of evidence describes.
#[derive(Debug, Clone)]
pub struct EvidencePoint {
    pub version: WorkspaceVersion,
    pub digest: Option<String>,
}

/// One evaluator verdict on one criterion.
#[derive(Debug, Clone)]
pub struct Judgement {
    pub criterion_id: CriterionId,
    pub status: CriterionStatus,
    pub observed: String,
    pub limitations: Vec<String>,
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
            workspace: None,
            digest: None,
            environment: gate::environment(),
            last_check_time: Duration::ZERO,
            secrets: SecretEnv::default(),
            protected_start: None,
            tampered: Vec::new(),
            start_digest: None,
            open_failures: Vec::new(),
            failures: Vec::new(),
            resolutions: Vec::new(),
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
    pub const fn version(&self) -> WorkspaceVersion {
        self.version
    }
    pub const fn state(&self) -> TaskState {
        self.state
    }
    pub const fn journal(&self) -> &Journal {
        &self.journal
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

    /// Keeps budget back for verification while the agent works.
    pub fn hold_for_verification(&mut self, hold: BudgetLimits) {
        self.budget.hold_for_verification(hold);
    }

    /// Hands the held budget to verification.
    pub fn release_verification_hold(&mut self) {
        self.budget.release_hold();
    }

    /// Adds spending that is not a turn of the agent (e.g. an evaluator).
    pub fn charge(&mut self, usage: &Usage) {
        self.budget.record(usage);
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
        self.bump(Vec::new()).await
    }

    async fn bump(&mut self, mut paths: Vec<String>) -> Result<(), KernelError> {
        paths.truncate(MAX_CHANGED_PATHS);
        self.version = self.version.next();
        self.emit(EventKind::WorkspaceChanged {
            workspace_version: self.version,
            paths,
        })
        .await
    }

    /// Binds evidence to the contents of `ws` from now on, and measures them.
    pub async fn bind_workspace(&mut self, ws: &Workspace) -> Result<(), KernelError> {
        self.workspace = Some(ws.clone());
        self.measure().await.map(|_| ())
    }

    /// Hashes the bound workspace. If the contents differ from the last
    /// measurement (whoever changed them), the version moves on, so every
    /// earlier piece of evidence is stale. Returns the paths that changed.
    pub async fn measure(&mut self) -> Result<Vec<String>, KernelError> {
        let Some(ws) = &self.workspace else {
            return Ok(Vec::new());
        };
        if !self.goal.protected_paths.is_empty() {
            let now = protected_digest_async(ws, self.goal.protected_paths.clone()).await;
            match &self.protected_start {
                None => self.protected_start = Some(now),
                Some(start) => {
                    let mut tampered: Vec<String> = start
                        .iter()
                        .filter(|(p, h)| now.get(*p) != Some(h))
                        .map(|(p, _)| p.clone())
                        .chain(now.keys().filter(|p| !start.contains_key(*p)).cloned())
                        .collect();
                    tampered.sort_unstable();
                    if tampered != self.tampered {
                        self.tampered.clone_from(&tampered);
                        self.emit(EventKind::ProtectedChanged { paths: tampered })
                            .await?;
                    }
                }
            }
        }
        let Some(ws) = &self.workspace else {
            return Ok(Vec::new());
        };
        let now = digest_async(ws).await;
        let changed = match &self.digest {
            Some(old) if old.root != now.root => {
                let paths = old.changed_paths(&now);
                Some(if paths.is_empty() {
                    vec!["(unreadable or unhashable contents)".to_owned()]
                } else {
                    paths
                })
            }
            _ => None,
        };
        if self.start_digest.is_none() {
            self.start_digest = Some(now.clone());
        }
        self.digest = Some(now);
        match changed {
            Some(paths) => {
                self.bump(paths.clone()).await?;
                Ok(paths)
            }
            None => Ok(Vec::new()),
        }
    }

    /// The state evidence must match to count right now.
    pub fn snapshot(&self) -> Snapshot<'_> {
        Snapshot {
            version: self.version,
            digest: self.digest.as_ref().map(|d| d.root.as_str()),
            environment: &self.environment,
        }
    }

    pub fn gate(&self) -> GateReport {
        let mut r = gate::evaluate(
            &self.goal.acceptance_criteria,
            &self.evidence,
            &self.snapshot(),
        );
        r.tampered = self.tampered.len();
        r
    }

    /// Protected files that differ from how the run found them.
    pub fn tampered(&self) -> &[String] {
        &self.tampered
    }

    /// Secrets for the checks of this run.
    pub fn give_checks(&mut self, secrets: SecretEnv) {
        self.secrets = secrets;
    }

    /// Runs every deterministic check against the current workspace version
    /// and journals the evidence. The model never sees or picks the commands'
    /// results before they are recorded.
    pub async fn verify(
        &mut self,
        ws: &Workspace,
        timeout: Duration,
    ) -> Result<GateReport, KernelError> {
        self.run_checks(ws, timeout, false).await?;
        Ok(self.gate())
    }

    /// Runs every check once on the untouched workspace, before any work
    /// (spec §21). Its evidence never counts for the final state; it tells
    /// the gate which checks already passed (they cannot prove the change)
    /// and which later failures are regressions.
    pub async fn baseline(&mut self, ws: &Workspace, timeout: Duration) -> Result<(), KernelError> {
        self.run_checks(ws, timeout, true).await
    }

    /// Wall time the last round of checks took; a guide for how much time to
    /// hold back for the next one.
    pub const fn last_check_time(&self) -> Duration {
        self.last_check_time
    }

    async fn run_checks(
        &mut self,
        ws: &Workspace,
        timeout: Duration,
        baseline: bool,
    ) -> Result<(), KernelError> {
        let started = std::time::Instant::now();
        if self.workspace.is_none() {
            self.workspace = Some(ws.clone());
        }
        // Whatever happened since the last measurement, the checks below
        // describe the contents as they are now.
        self.measure().await?;
        let digest = self.digest.as_ref().map(|d| d.root.clone());
        let version = self.version;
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
        let mut results = Vec::with_capacity(checks.len());
        for (criterion_id, command) in checks {
            let CheckRun {
                status,
                observed,
                limitations,
                traces,
            } = execute_check(&command, ws.root(), timeout, &self.secrets).await;
            results.push((criterion_id, command, status, observed, limitations, traces));
        }

        // A check that rewrites project files leaves the workspace in a state
        // nobody evaluated: its results describe the contents before it ran.
        let touched = self.measure().await?;
        for (criterion_id, command, status, observed, mut limitations, traces) in results {
            if baseline {
                limitations.push("baseline: taken before any work".to_owned());
            }
            limitations.push(director_tools::DIGEST_SCOPE.to_owned());
            if !self.tampered.is_empty() {
                limitations.push(format!(
                    "protected files were changed ({}), so this check may no longer test \
                     what it was meant to",
                    self.tampered.join(", ")
                ));
            }
            if !touched.is_empty() {
                limitations.push(format!(
                    "the checks changed project files ({}), so this result describes \
                     the contents before they ran",
                    touched.join(", ")
                ));
            }
            let evaluator_digest = self
                .goal
                .acceptance_criteria
                .iter()
                .find(|c| c.id == criterion_id)
                .map(gate::evaluator_digest);
            let evidence = EvidenceRecord {
                schema_version: director_contracts::SCHEMA_VERSION,
                id: EvidenceId::new(),
                task_id: self.task_id,
                criterion_id,
                evaluated_version: version,
                method: VerificationMethod::Deterministic,
                executed_at: Utc::now(),
                procedure: command,
                observed_result: observed,
                status,
                limitations,
                content_digest: digest.clone(),
                evaluator_digest,
                environment: Some(self.environment.clone()),
                baseline,
                traces,
            };
            self.push_evidence(evidence).await?;
        }
        self.last_check_time = started.elapsed();
        if !baseline {
            self.resolve_failures(false).await?;
        }
        Ok(())
    }

    /// Records one piece of evidence and, unless it is a baseline, sets the
    /// criterion's status from it.
    async fn push_evidence(&mut self, evidence: EvidenceRecord) -> Result<(), KernelError> {
        if let Some(c) = self
            .goal
            .acceptance_criteria
            .iter_mut()
            .find(|c| c.id == evidence.criterion_id)
        {
            if !evidence.baseline {
                c.status = evidence.status;
            }
            c.evidence_ids.push(evidence.id);
        }
        self.emit(EventKind::EvidenceRecorded {
            evidence: evidence.clone(),
        })
        .await?;
        self.evidence.push(evidence);
        Ok(())
    }

    /// Files whose contents differ from when the run started.
    pub fn changed_since_start(&self) -> Vec<String> {
        match (&self.start_digest, &self.digest) {
            (Some(a), Some(b)) => a.changed_paths(b),
            _ => Vec::new(),
        }
    }

    /// Runs the given checks again without recording evidence (spec §24,
    /// reproduction). `Some(true)` when every one failed again the same way;
    /// a flaky pass here must never count as verification.
    pub async fn reproduce(
        &mut self,
        ws: &Workspace,
        timeout: Duration,
        ids: &[CriterionId],
    ) -> Result<Option<bool>, KernelError> {
        let mut all_same = true;
        let mut ran = false;
        for id in ids {
            let Some(c) = self.goal.acceptance_criteria.iter().find(|c| c.id == *id) else {
                continue;
            };
            let Some(command) = c.check_command.clone() else {
                continue;
            };
            let Some(before) = self
                .evidence
                .iter()
                .rev()
                .find(|e| e.criterion_id == *id && !e.baseline)
            else {
                continue;
            };
            let signatures = |t: &[TraceFailure]| {
                let mut s: Vec<String> = t.iter().map(crate::trace::signature).collect();
                s.sort_unstable();
                s.dedup();
                s
            };
            let expected = signatures(&before.traces);
            let again = execute_check(&command, ws.root(), timeout, &self.secrets).await;
            ran = true;
            all_same &= again.status == before.status && signatures(&again.traces) == expected;
        }
        // A check that rewrites files leaves new contents behind.
        self.measure().await?;
        Ok(ran.then_some(all_same))
    }

    /// Journals a diagnosis and keeps it open until its checks pass.
    /// Journals what the agent's first message was compiled from (spec §29).
    pub async fn record_context(
        &mut self,
        sections: Vec<director_contracts::ContextSection>,
        skills: Vec<String>,
        skill_versions: Vec<String>,
    ) -> Result<(), KernelError> {
        self.emit(EventKind::ContextCompiled {
            sections,
            skills,
            skill_versions,
        })
        .await
    }

    /// A step up the profile ladder, with the evidence for it (spec §17).
    pub async fn record_escalation(
        &mut self,
        from: &str,
        to: &str,
        version: u32,
        elements: Vec<String>,
        evidence: &str,
    ) -> Result<(), KernelError> {
        self.emit(EventKind::ProfileEscalated {
            from: from.to_owned(),
            to: to.to_owned(),
            version,
            elements,
            evidence: evidence.to_owned(),
        })
        .await
    }

    /// The profile a run uses, what it switched on and why (spec §17).
    pub async fn record_profile(
        &mut self,
        profile: &str,
        version: u32,
        model_tier: &str,
        category: &str,
        elements: Vec<String>,
        reasons: Vec<String>,
    ) -> Result<(), KernelError> {
        self.emit(EventKind::ProfileSelected {
            profile: profile.to_owned(),
            version,
            model_tier: model_tier.to_owned(),
            category: category.to_owned(),
            elements,
            reasons,
        })
        .await
    }

    pub async fn record_failure(&mut self, record: FailureRecord) -> Result<(), KernelError> {
        let files = self
            .digest
            .as_ref()
            .map(|d| d.files.clone())
            .unwrap_or_default();
        self.open_failures.push((record.clone(), files));
        self.failures.push(record.clone());
        self.emit(EventKind::FailureDiagnosed { record }).await
    }

    /// Every diagnosis recorded in this run, oldest first.
    pub fn failures(&self) -> &[FailureRecord] {
        &self.failures
    }

    /// How diagnosed failures ended, in the order they did.
    pub fn resolutions(&self) -> &[FailureResolution] {
        &self.resolutions
    }

    /// Closes the diagnoses whose checks all pass now: the correction is
    /// what changed since the diagnosis. With `finishing`, the rest close
    /// as still failing, so every record has an outcome in the journal.
    async fn resolve_failures(&mut self, finishing: bool) -> Result<(), KernelError> {
        let now = self
            .digest
            .as_ref()
            .map(|d| d.files.clone())
            .unwrap_or_default();
        let passing = |id: &CriterionId, goal: &GoalContract| {
            goal.acceptance_criteria
                .iter()
                .find(|c| c.id == *id)
                .is_some_and(|c| c.status == CriterionStatus::Passed)
        };
        let mut still_open = Vec::new();
        for (record, then) in std::mem::take(&mut self.open_failures) {
            let fixed = record
                .criterion_ids
                .iter()
                .all(|id| passing(id, &self.goal))
                && self.tampered.is_empty();
            if !fixed && !finishing {
                still_open.push((record, then));
                continue;
            }
            let resolution = crate::diagnose::resolve(&record, changed_between(&then, &now), fixed);
            self.resolutions.push(resolution.clone());
            self.emit(EventKind::FailureResolved { resolution }).await?;
        }
        self.open_failures = still_open;
        Ok(())
    }

    /// Measures the workspace and returns what evidence taken now describes.
    /// Take it *before* an evaluator looks, so a change made while it looks
    /// leaves its verdicts stale.
    pub async fn evidence_point(&mut self) -> Result<EvidencePoint, KernelError> {
        self.measure().await?;
        Ok(EvidencePoint {
            version: self.version,
            digest: self.digest.as_ref().map(|d| d.root.clone()),
        })
    }

    /// Records verdicts of a model or agent evaluator on requirements.
    pub async fn record_judgements(
        &mut self,
        at: &EvidencePoint,
        procedure: &str,
        verdicts: Vec<Judgement>,
    ) -> Result<(), KernelError> {
        for v in verdicts {
            let Some(c) = self
                .goal
                .acceptance_criteria
                .iter()
                .find(|c| c.id == v.criterion_id)
            else {
                continue;
            };
            let mut limitations = v.limitations;
            if !self.tampered.is_empty() {
                limitations.push(format!(
                    "protected files were changed ({})",
                    self.tampered.join(", ")
                ));
            }
            let evidence = EvidenceRecord {
                schema_version: director_contracts::SCHEMA_VERSION,
                id: EvidenceId::new(),
                task_id: self.task_id,
                criterion_id: c.id,
                evaluated_version: at.version,
                method: VerificationMethod::Model,
                executed_at: Utc::now(),
                procedure: procedure.to_owned(),
                observed_result: bound(&v.observed, MAX_EVIDENCE_OUTPUT_BYTES).0,
                status: v.status,
                limitations,
                content_digest: at.digest.clone(),
                evaluator_digest: Some(gate::evaluator_digest(c)),
                environment: Some(self.environment.clone()),
                baseline: false,
                traces: Vec::new(),
            };
            self.push_evidence(evidence).await?;
        }
        Ok(())
    }

    /// Ends the run in the terminal state the gate policy picks.
    pub async fn finish(
        &mut self,
        reason: FinishReason,
        summary: &str,
    ) -> Result<TaskState, KernelError> {
        // Judge the files as they are at the end, not as last measured.
        self.measure().await?;
        self.resolve_failures(true).await?;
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
        let content_digest = self.snapshot().digest.map(str::to_owned);
        self.emit(EventKind::RunFinished {
            state: target,
            summary: summary.to_owned(),
            usage,
            content_digest,
        })
        .await?;
        Ok(target)
    }
}
