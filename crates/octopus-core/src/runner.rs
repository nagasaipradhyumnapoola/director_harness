//! The run loop: execute, verify, repair, finish. Works the same for the
//! native model loop and for external agent CLIs.

use std::fmt::Write as _;
use std::{path::PathBuf, time::Duration};

use octopus_agents::{AgentInvocation, AgentPermissions, AgentSpec, AgentTransport};
use octopus_contracts::{
    BudgetLimits, CriterionStatus, FailureRecord, InvocationId, Pricing, ReviewReport, TaskState,
    ToolCall, ToolSpec, ToolStatus, Usage,
};
use octopus_providers::{Block, Message, ModelProvider, ModelRequest, Role, StopReason};
use octopus_tools::{SecretEnv, Toolbox, base_commit};
use serde::Serialize;
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    context::{self, TaskContext},
    diagnose,
    gate::{self, FinishReason, GateReport},
    kernel::{Kernel, KernelError},
    mask::{MaskPolicy, mask},
    prompt,
    requirements::{self, Outcome},
    review::{self, ReviewMode, ReviewSettings, Reviewer},
};

pub use crate::profile::{ContextLevel, Element, Elements, ModelTier, Profile, Scaffold, Tools};

#[derive(Debug, Clone)]
pub struct RunConfig {
    /// How much scaffolding the run uses (spec §17). The fields below cap it:
    /// a profile can turn an element on only where the caller allows it.
    pub profile: Profile,
    /// Elements switched off on top of the profile, to measure each one.
    pub without: Elements,
    /// Why this profile: the selector's reasons, or that the user chose it.
    /// Journaled with the run so results can be traced to the choice.
    pub profile_reasons: Vec<String>,
    /// The task's category from the selector, journaled for the stats.
    pub category: String,
    /// The native model's tier: a light model gets the strict tool set.
    pub model_tier: ModelTier,
    /// Move up the profile ladder on evidence (at most [`MAX_ESCALATIONS`]
    /// steps). On only when the profile was chosen by the selector: a
    /// profile the user named is kept.
    pub escalate: bool,
    /// Prices for the native model, so the cost budget can be enforced.
    /// Without it native runs report a cost of 0.
    pub pricing: Option<Pricing>,
    /// The reviewing model's prices, when it is another model. Without
    /// them its calls count at `pricing`.
    pub review_pricing: Option<Pricing>,
    pub max_output_tokens: u32,
    /// Extra execute/verify rounds after the first failed verification.
    /// Repair rounds, replacing the profile's own number. Ignored by a
    /// profile without repair rounds (the bare baseline stays fixed).
    pub max_repairs: Option<u32>,
    pub mask: MaskPolicy,
    pub check_timeout: Duration,
    /// Secrets the user lets the checks have (ADR-038). The agent and the
    /// commands of the model get none, only the names.
    pub secrets: SecretEnv,
    /// Used for external agents when no wall-time budget is set.
    pub default_agent_timeout: Duration,
    /// Code review after the checks pass, as the user asked for it; `None`
    /// leaves it to the profile. An explicit choice is a floor the profile
    /// cannot lower: `Blocking` always blocks, `Advisory` reviews even in
    /// `direct`. Needs a reviewer model; never runs in the bare profile.
    pub review: Option<ReviewMode>,
    /// Run every check once before any work (spec §21), so the gate knows
    /// which checks already passed and which failures are regressions. Off in
    /// the bare profile.
    pub baseline: bool,
    /// Run failed checks a second time before diagnosing them (spec §24),
    /// to tell a real failure from a flaky one. Off in the bare profile.
    pub reproduce: bool,
}

impl Default for RunConfig {
    fn default() -> Self {
        Self {
            profile: Profile::Standard,
            without: Elements::empty(),
            profile_reasons: Vec::new(),
            category: String::new(),
            model_tier: ModelTier::Strong,
            escalate: false,
            pricing: None,
            review_pricing: None,
            max_output_tokens: 8192,
            max_repairs: None,
            mask: MaskPolicy::default(),
            check_timeout: Duration::from_secs(900),
            secrets: SecretEnv::default(),
            default_agent_timeout: Duration::from_secs(1800),
            review: None,
            baseline: true,
            reproduce: true,
        }
    }
}

impl RunConfig {
    /// What this run switches on: the profile's scaffold, less what the
    /// caller removed or capped.
    pub fn scaffold(&self) -> Scaffold {
        self.scaffold_for(self.profile)
    }

    /// As [`Self::scaffold`], for `profile` instead of the configured one
    /// (after an escalation).
    pub fn scaffold_for(&self, profile: Profile) -> Scaffold {
        let mut s = profile.scaffold();
        if let Some(n) = self.max_repairs.filter(|_| s.max_repairs > 0) {
            s.max_repairs = n;
        }
        if self.model_tier == ModelTier::Light && s.tools == Tools::Full {
            s.tools = Tools::Strict;
        }
        // The user's review choice before the profile's: a profile the
        // selector picked must never quietly drop a review the user asked
        // for. The bare baseline stays fixed.
        if profile != Profile::Bare {
            s.review = match (self.review, s.review) {
                (None, own) => own,
                (Some(ReviewMode::Off), _) => ReviewMode::Off,
                (Some(ReviewMode::Blocking), _) | (_, ReviewMode::Blocking) => ReviewMode::Blocking,
                (Some(ReviewMode::Advisory), _) => ReviewMode::Advisory,
            };
        }
        // Switching an element off is explicit too, and applied last.
        for e in self.without.iter() {
            s = s.without(e);
        }
        s.baseline &= self.baseline;
        s.reproduce &= self.reproduce;
        s
    }
}

/// At most this many steps up the profile ladder in one run.
pub const MAX_ESCALATIONS: u32 = 2;

pub enum Backend<'a> {
    Native(&'a dyn ModelProvider),
    External {
        spec: &'static AgentSpec,
        exe: PathBuf,
        model: Option<String>,
        effort: Option<String>,
        permissions: AgentPermissions,
        transport: AgentTransport,
        /// The account's folder, in the agent's own variable (ADR-044).
        env: Vec<(String, std::ffi::OsString)>,
        /// MCP servers the user added for every agent (ADR-045).
        mcp: Option<octopus_agents::mcp::Registry>,
        /// An earlier session of the agent to go on with (ADR-052).
        session: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct RunResult {
    pub task_id: String,
    pub run_id: String,
    pub state: TaskState,
    /// Why it stopped; the state follows the evidence.
    pub ended: FinishReason,
    pub gate: GateReport,
    pub usage: Usage,
    pub attempts: u32,
    pub summary: String,
    /// The last code review, if one ran.
    pub review: Option<ReviewReport>,
    /// Why Octopus stopped retrying, when the same failure kept coming back.
    pub blocker: Option<String>,
    /// The external agent's own id of its last session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_session: Option<String>,
}

enum AttemptEnd {
    Done(String),
    Budget,
    Cancelled,
    Error(String),
}

fn finish_tool() -> ToolSpec {
    ToolSpec {
        name: "finish".into(),
        description: "Call when the task is complete. Octopus then runs the acceptance checks."
            .into(),
        input_schema: json!({"type":"object","properties":{"summary":{"type":"string"}},"required":["summary"]}),
    }
}

/// Runs a task to a terminal state.
///
/// `reviewer`, when given, reviews the change once the checks pass (see
/// [`ReviewMode`]); blocking findings send the agent back for a repair round.
/// It also judges the requirements that no command can check
/// ([`requirements`]), whatever the review mode. Without one, those
/// requirements stay unproven and the run cannot be verified.
pub async fn run_task(
    kernel: &mut Kernel,
    toolbox: &Toolbox,
    backend: Backend<'_>,
    reviewer: Option<Reviewer<'_>>,
    cfg: &RunConfig,
    cancel: &CancellationToken,
) -> Result<RunResult, KernelError> {
    run_task_with(
        kernel,
        toolbox,
        backend,
        reviewer,
        cfg,
        cancel,
        &TaskContext::default(),
    )
    .await
}

/// [`run_task`] with project memory, the digital twin and selected skills
/// compiled into the agent's context (spec §29).
pub async fn run_task_with(
    kernel: &mut Kernel,
    toolbox: &Toolbox,
    backend: Backend<'_>,
    reviewer: Option<Reviewer<'_>>,
    cfg: &RunConfig,
    cancel: &CancellationToken,
    ctx: &TaskContext,
) -> Result<RunResult, KernelError> {
    let mut sc = cfg.scaffold();
    let mut profile = cfg.profile;
    let full_ctx = ctx;
    // How much is compiled in: everything, the pinned rules, or nothing.
    let bare = TaskContext::default();
    let pinned = ctx.pinned_only();
    let mut ctx = match sc.context {
        ContextLevel::Full => ctx,
        ContextLevel::Pinned => &pinned,
        ContextLevel::None => &bare,
    };
    // Protected files are refused by the edit tools and watched by the kernel.
    let mut protected_toolbox = toolbox.clone().protecting(&kernel.goal().protected_paths);
    if sc.tools == Tools::Strict {
        protected_toolbox = protected_toolbox.creating_only();
    }
    let toolbox = &protected_toolbox;
    kernel.give_checks(cfg.secrets.clone());
    kernel.bind_workspace(toolbox.workspace()).await?;
    kernel
        .transition(TaskState::Ready, "goal contract recorded")
        .await?;
    kernel.transition(TaskState::Executing, "starting").await?;
    kernel
        .record_profile(
            cfg.profile.as_str(),
            cfg.profile.version(),
            // Tools are the agent's own when it is an external CLI.
            if matches!(backend, Backend::Native(_)) {
                cfg.model_tier.as_str()
            } else {
                ""
            },
            &cfg.category,
            sc.elements()
                .iter()
                .map(|e| e.as_str().to_owned())
                .collect(),
            cfg.profile_reasons.clone(),
        )
        .await?;

    let has_commands = kernel
        .goal()
        .acceptance_criteria
        .iter()
        .any(|c| c.check_command.is_some());
    let has_requirements = kernel
        .goal()
        .acceptance_criteria
        .iter()
        .any(requirements::is_requirement);
    let has_checks = has_commands || has_requirements;
    if has_commands && sc.baseline {
        kernel
            .baseline(toolbox.workspace(), cfg.check_timeout)
            .await?;
    }
    // Measured after the baseline, which timed the checks.
    let reserve = verification_reserve(kernel, has_commands, has_requirements, reviewer.as_ref());
    let native = matches!(backend, Backend::Native(_));
    let mut compiled =
        context::compile(kernel.goal(), ctx, toolbox.workspace().root(), native).await;
    if has_commands && !cfg.secrets.is_empty() {
        let names: Vec<&str> = cfg.secrets.names().collect();
        compiled.text.push_str(&prompt::secrets_prompt(&names));
    }
    kernel
        .record_context(
            compiled.sections.clone(),
            ctx.skills.iter().map(|k| k.name.clone()).collect(),
            ctx.skills.iter().map(|k| k.version.clone()).collect(),
        )
        .await?;
    let mut conversation = vec![Message::user_text(compiled.text.clone())];
    let mut repair: Option<String> = None;
    let mut agent_session: Option<String> = None;
    let mut attempts = 0u32;
    let mut summary = String::new();
    let mut blocker = None;
    // Failure signatures seen at the end of each failed round (spec §26).
    let mut seen: Vec<String> = Vec::new();
    let mut max_repairs = sc.max_repairs;
    let mut escalations = 0u32;
    // Failed verifications under the current profile.
    let mut failed_here = 0u32;
    // The review and the requirement evaluator compare against where the
    // run started. Outside git there is no diff: advisory mode skips the
    // review, blocking mode records that it could not run.
    let base = match &reviewer {
        Some(_) => base_commit(toolbox.workspace().root()).await,
        None => None,
    };
    let reviewing_for = |sc: &Scaffold| match sc.review {
        ReviewMode::Off => false,
        ReviewMode::Advisory => base.is_some(),
        ReviewMode::Blocking => true,
    };
    let mut reviewing = reviewing_for(&sc);
    let settings = ReviewSettings {
        max_output_tokens: cfg.max_output_tokens,
        pricing: cfg.review_pricing.or(cfg.pricing),
    };

    let reason = loop {
        attempts += 1;
        kernel.hold_for_verification(reserve);
        let end = match &backend {
            Backend::Native(p) => {
                native_attempt(
                    kernel,
                    toolbox,
                    *p,
                    &mut conversation,
                    Round { cfg, sc: &sc, ctx },
                    cancel,
                )
                .await?
            }
            Backend::External {
                spec,
                exe,
                model,
                effort,
                permissions,
                transport,
                env,
                mcp,
                session,
            } => {
                // A repair goes on in the session the work was done in.
                let going_on = session
                    .as_ref()
                    .map(|s| agent_session.clone().unwrap_or_else(|| s.clone()));
                let inv_prompt = prompt::external_prompt(&compiled.text, repair.as_deref());
                let timeout = kernel
                    .budget()
                    .remaining()
                    .max_wall_ms
                    .map_or(cfg.default_agent_timeout, Duration::from_millis);
                let inv = AgentInvocation {
                    prompt: &inv_prompt,
                    model: model.as_deref(),
                    effort: effort.as_deref(),
                    permissions: *permissions,
                    timeout,
                    env,
                    mcp: mcp.as_ref(),
                    resume: going_on.as_deref(),
                };
                let (end, had) =
                    external_attempt(kernel, toolbox, spec, exe, *transport, &inv, cancel).await?;
                agent_session = had.or(agent_session);
                end
            }
        };
        // The work is over for this round: what was held is for checking it.
        let work_spent = kernel.budget().exhausted().is_some();
        kernel.release_verification_hold();
        match end {
            AttemptEnd::Done(s) => summary = s,
            AttemptEnd::Budget => {
                // The work may be done even if the agent never said so:
                // the gate judges the workspace, not the agent's ending.
                if has_checks {
                    kernel
                        .transition(TaskState::Verifying, "budget spent; checking the work")
                        .await?;
                    if has_commands {
                        kernel
                            .verify(toolbox.workspace(), cfg.check_timeout)
                            .await?;
                    }
                    if has_requirements && commands_hold(kernel) {
                        judge_requirements(
                            kernel,
                            toolbox,
                            reviewer.as_ref(),
                            base.as_deref(),
                            settings,
                            cfg,
                            cancel,
                        )
                        .await?;
                    }
                }
                break FinishReason::BudgetExhausted;
            }
            AttemptEnd::Cancelled => break FinishReason::Cancelled,
            AttemptEnd::Error(e) => {
                summary = e;
                break FinishReason::Error;
            }
        }
        let mut out_of_rounds = attempts > max_repairs || work_spent;

        if has_checks {
            kernel
                .transition(
                    TaskState::Verifying,
                    "agent finished; running acceptance checks",
                )
                .await?;
            let mut gate = kernel
                .verify(toolbox.workspace(), cfg.check_timeout)
                .await?;
            // Requirements are judged only once the commands pass: an
            // evaluator's time is wasted on a change that is still broken.
            let mut unjudgeable = 0;
            if has_requirements && commands_hold(kernel) {
                unjudgeable = judge_requirements(
                    kernel,
                    toolbox,
                    reviewer.as_ref(),
                    base.as_deref(),
                    settings,
                    cfg,
                    cancel,
                )
                .await?;
                gate = kernel.gate();
            }
            // Only failures the agent can act on are worth a repair round.
            // When every check passes but none proves the change, the
            // contract is too weak, and no edit can fix that.
            let fixable = (gate.failed + gate.stale + gate.unproven + gate.tampered)
                .saturating_sub(unjudgeable)
                > 0;
            if !gate.all_satisfied() && fixable {
                failed_here += 1;
                // Bounded escalation (spec §17): `direct` moves up after a
                // failed verification, `standard` once a failure survives
                // a repair round under it. The budget still bounds it all.
                let next = profile.escalation().filter(|_| {
                    cfg.escalate
                        && escalations < MAX_ESCALATIONS
                        && !work_spent
                        && (profile == Profile::Direct || failed_here >= 2)
                });
                if let Some(next) = next {
                    let evidence = format!(
                        "{} of {} mandatory check(s) failing after {} round(s) under {}",
                        gate.failed + gate.stale + gate.unproven + gate.tampered,
                        gate.mandatory,
                        failed_here,
                        profile.as_str()
                    );
                    let before = sc;
                    sc = cfg.scaffold_for(next);
                    kernel
                        .record_escalation(
                            profile.as_str(),
                            next.as_str(),
                            next.version(),
                            sc.elements()
                                .iter()
                                .map(|e| e.as_str().to_owned())
                                .collect(),
                            &evidence,
                        )
                        .await?;
                    // What the new profile compiles in and the old did not.
                    if before.context != ContextLevel::Full && sc.context == ContextLevel::Full {
                        ctx = full_ctx;
                        let full = context::compile(
                            kernel.goal(),
                            ctx,
                            toolbox.workspace().root(),
                            native,
                        )
                        .await;
                        let task = prompt::task_prompt(kernel.goal());
                        let extra = full.text.strip_prefix(&task).unwrap_or(&full.text);
                        if !extra.trim().is_empty() {
                            conversation.push(Message::user_text(format!(
                                "More context for the repair:\n{extra}"
                            )));
                        }
                    }
                    profile = next;
                    escalations += 1;
                    failed_here = 1;
                    max_repairs = sc.max_repairs;
                    reviewing = reviewing_for(&sc);
                    out_of_rounds = attempts > max_repairs || work_spent;
                }
                let record = if sc.diagnosis {
                    diagnose_round(kernel, toolbox, cfg, &sc, attempts).await?
                } else {
                    None
                };
                // The same failure (or one seen before: oscillation) after a
                // repair means the approach is not working. Once: change
                // approach. Twice: stop and say why.
                let repeats = record
                    .as_ref()
                    .map_or(0, |r| seen.iter().filter(|s| **s == r.signature).count());
                if let Some(r) = &record {
                    seen.push(r.signature.clone());
                }
                if repeats >= 2 {
                    blocker = record.as_ref().map(stall_disclosure);
                    break FinishReason::Stalled;
                }
                if out_of_rounds {
                    break FinishReason::BudgetExhausted;
                }
                let mut text = check_repair_prompt(kernel);
                if let Some(r) = &record {
                    text.push_str(&prompt::diagnosis_prompt(r, repeats));
                }
                conversation.push(Message::user_text(text.clone()));
                repair = Some(text);
                kernel
                    .transition(TaskState::Executing, "checks failed; repairing")
                    .await?;
                continue;
            }
        }

        // Checks pass (or there are none): review the change.
        let Some(who) = reviewer.as_ref().filter(|_| reviewing) else {
            break FinishReason::ModelDone;
        };
        if !has_checks {
            kernel
                .transition(TaskState::Verifying, "agent finished; reviewing the change")
                .await?;
        }
        let report = match &base {
            Some(base) => {
                let outcome = review::review(kernel, toolbox, who, base, settings, cancel).await;
                if outcome.workspace_changed {
                    // The reviewer touched files: old evidence no longer
                    // describes the workspace, so check again.
                    kernel.workspace_changed().await?;
                    if has_checks {
                        kernel
                            .verify(toolbox.workspace(), cfg.check_timeout)
                            .await?;
                    }
                }
                outcome.report
            }
            None => review::not_run(
                kernel,
                &who.name(),
                "not a git repository, so there is no diff to review",
            ),
        };
        let wants_repair = report.error.is_none() && report.blocking_count() > 0;
        let text = review::repair_prompt(&report);
        kernel
            .record_review(report, sc.review == ReviewMode::Blocking)
            .await?;
        if !wants_repair || out_of_rounds || cancel.is_cancelled() {
            break FinishReason::ModelDone;
        }
        conversation.push(Message::user_text(text.clone()));
        repair = Some(text);
        kernel
            .transition(
                TaskState::Executing,
                "review found blocking issues; repairing",
            )
            .await?;
    };

    let state = kernel.finish(reason, &summary).await?;
    Ok(RunResult {
        task_id: kernel.task_id().to_string(),
        run_id: kernel.run_id().to_string(),
        state,
        ended: reason,
        gate: kernel.gate(),
        usage: kernel.budget().used(),
        attempts,
        summary,
        review: kernel.last_review().cloned(),
        blocker,
        agent_session,
    })
}

/// What to tell the user when Octopus stops retrying.
fn stall_disclosure(r: &FailureRecord) -> String {
    let symptom = r.symptom.lines().next().unwrap_or("");
    match r.hypotheses.first() {
        Some(h) => format!(
            "the same failure came back after repeated repairs ({symptom}); stopped instead of \
             retrying. Last diagnosis ({}): {}",
            prompt::confidence_words(h.confidence),
            h.statement
        ),
        None => format!(
            "the same failure came back after repeated repairs ({symptom}); stopped instead of retrying"
        ),
    }
}

/// After this many identical calls with identical results, the result
/// carries a note that repeating it tells nothing new.
const REPEAT_NOTICE: u32 = 3;

/// The repair message after failed acceptance checks.
fn check_repair_prompt(kernel: &Kernel) -> String {
    let evidence = kernel.evidence();
    let failures: Vec<prompt::CheckFailure> = kernel
        .goal()
        .acceptance_criteria
        .iter()
        .filter(|c| c.check_command.is_some())
        .filter(|c| c.status != CriterionStatus::Passed && c.status != CriterionStatus::Waived)
        .filter_map(|c| {
            let ev = evidence
                .iter()
                .rev()
                .find(|e| e.criterion_id == c.id && !e.baseline)?;
            Some(prompt::CheckFailure {
                command: ev.procedure.clone(),
                observed: ev.observed_result.clone(),
                regression: gate::baseline_status(c, evidence) == Some(CriterionStatus::Passed),
            })
        })
        .collect();
    let unmet: Vec<prompt::UnmetRequirement> = kernel
        .goal()
        .acceptance_criteria
        .iter()
        .filter(|c| requirements::is_requirement(c) && c.status == CriterionStatus::Failed)
        .filter_map(|c| {
            let ev = evidence.iter().rev().find(|e| e.criterion_id == c.id)?;
            Some(prompt::UnmetRequirement {
                requirement: c.expected_behavior.clone(),
                reason: ev.observed_result.clone(),
            })
        })
        .collect();
    let mut text = prompt::repair_prompt(&failures, &unmet);
    if !kernel.tampered().is_empty() {
        text.push_str(&prompt::protected_prompt(kernel.tampered()));
    }
    text
}

/// Diagnoses this round's failed checks and journals the Failure Record.
async fn diagnose_round(
    kernel: &mut Kernel,
    toolbox: &Toolbox,
    cfg: &RunConfig,
    sc: &Scaffold,
    round: u32,
) -> Result<Option<FailureRecord>, KernelError> {
    let ids: Vec<_> =
        diagnose::failed_checks(&kernel.goal().acceptance_criteria, kernel.evidence())
            .iter()
            .map(|f| f.criterion.id)
            .collect();
    if ids.is_empty() {
        return Ok(None);
    }
    let reproduced = if sc.reproduce && kernel.budget().exhausted().is_none() {
        kernel
            .reproduce(toolbox.workspace(), cfg.check_timeout, &ids)
            .await?
    } else {
        None
    };
    let ctx = diagnose::Context {
        changed: kernel.changed_since_start(),
        reproduced,
        top_level: top_level(toolbox.workspace().root()),
    };
    let failed = diagnose::failed_checks(&kernel.goal().acceptance_criteria, kernel.evidence());
    let record = diagnose::diagnose(kernel.task_id(), round, kernel.version(), &failed, &ctx);
    if let Some(record) = &record {
        kernel.record_failure(record.clone()).await?;
    }
    Ok(record)
}

/// Names at the workspace root, and under `src/` and `lib/`, to tell a
/// project module from a missing dependency.
fn top_level(root: &std::path::Path) -> std::collections::BTreeSet<String> {
    ["", "src", "lib"]
        .iter()
        .filter_map(|d| std::fs::read_dir(root.join(d)).ok())
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .collect()
}

/// Whether every command-checked mandatory criterion passed (or is waived)
/// and no protected file was changed.
fn commands_hold(kernel: &Kernel) -> bool {
    kernel.tampered().is_empty()
        && kernel
            .goal()
            .acceptance_criteria
            .iter()
            .filter(|c| c.mandatory && c.check_command.is_some())
            .all(|c| matches!(c.status, CriterionStatus::Passed | CriterionStatus::Waived))
}

/// Judges the requirements; returns how many cannot be judged by any edit
/// of the agent (the evaluator failed, or was caught by the control).
async fn judge_requirements(
    kernel: &mut Kernel,
    toolbox: &Toolbox,
    evaluator: Option<&Reviewer<'_>>,
    base: Option<&str>,
    settings: ReviewSettings,
    cfg: &RunConfig,
    cancel: &CancellationToken,
) -> Result<usize, KernelError> {
    let outcome =
        requirements::evaluate(kernel, toolbox, evaluator, base, settings, cancel).await?;
    if outcome == Outcome::WorkspaceChanged
        && kernel
            .goal()
            .acceptance_criteria
            .iter()
            .any(|c| c.check_command.is_some())
    {
        kernel
            .verify(toolbox.workspace(), cfg.check_timeout)
            .await?;
    }
    Ok(match outcome {
        Outcome::Unusable | Outcome::WorkspaceChanged => requirement_count(kernel),
        Outcome::Nothing | Outcome::Judged => 0,
    })
}

/// Model calls one requirement evaluation is expected to need.
const JUDGE_CALLS: u32 = 4;
const JUDGE_TOKENS: u64 = 60_000;
/// Time an agent CLI evaluator is expected to need.
const AGENT_JUDGE_MS: u64 = 120_000;

/// What to keep back while the agent works, so that the checks and the
/// evaluator can still run when it is done (spec §18). The budget governor
/// caps each part at a quarter of the run's limit.
fn verification_reserve(
    kernel: &Kernel,
    has_commands: bool,
    has_requirements: bool,
    evaluator: Option<&Reviewer<'_>>,
) -> BudgetLimits {
    let mut wall = 0u64;
    if has_commands {
        // The baseline timed the checks; allow twice that, and a floor for
        // runs without a baseline.
        let measured = u64::try_from(kernel.last_check_time().as_millis()).unwrap_or(u64::MAX);
        wall = measured.saturating_mul(2).max(2_000);
    }
    let mut hold = BudgetLimits::default();
    if has_requirements {
        let tenth_of_cost = kernel.budget().limits().max_cost_usd.map(|c| c / 10.0);
        match evaluator {
            Some(Reviewer::Model(_)) => {
                hold.max_model_calls = Some(JUDGE_CALLS);
                hold.max_tokens = Some(JUDGE_TOKENS);
                hold.max_cost_usd = tenth_of_cost;
            }
            Some(Reviewer::Agent(_)) => {
                wall = wall.saturating_add(AGENT_JUDGE_MS);
                hold.max_cost_usd = tenth_of_cost;
            }
            None => {}
        }
    }
    hold.max_wall_ms = (wall > 0).then_some(wall);
    hold
}

fn requirement_count(kernel: &Kernel) -> usize {
    kernel
        .goal()
        .acceptance_criteria
        .iter()
        .filter(|c| requirements::is_requirement(c) && c.status != CriterionStatus::Waived)
        .count()
}

/// What one native round runs under: the settings, the scaffold the run
/// has reached (it changes on escalation) and the context it compiled.
#[derive(Clone, Copy)]
struct Round<'a> {
    cfg: &'a RunConfig,
    sc: &'a Scaffold,
    ctx: &'a TaskContext,
}

async fn native_attempt(
    kernel: &mut Kernel,
    toolbox: &Toolbox,
    provider: &dyn ModelProvider,
    conversation: &mut Vec<Message>,
    round: Round<'_>,
    cancel: &CancellationToken,
) -> Result<AttemptEnd, KernelError> {
    let Round { cfg, sc, ctx } = round;
    let mut tools = Toolbox::specs();
    if toolbox.is_read_only() {
        tools.retain(|t| !octopus_tools::CHANGING.contains(&t.name.as_str()));
    }
    // `recall` searches memory beyond the first message; a profile that
    // compiles only the pinned rules does not offer it either.
    if ctx.memory.is_some() && sc.context == ContextLevel::Full {
        tools.push(context::recall_tool());
    }
    if !ctx.skills.is_empty() {
        tools.push(crate::skills::read_skill_file_tool());
    }
    let host_specs = ctx
        .host_tools
        .as_ref()
        .map(|h| h.specs())
        .unwrap_or_default();
    let system = match sc.tools {
        Tools::Full => prompt::SYSTEM_PROMPT,
        Tools::Strict => {
            for t in &mut tools {
                if t.name == "write_file" {
                    t.description = "Create a new file with the given content. Existing files are changed with edit_file only.".into();
                }
            }
            prompt::SYSTEM_PROMPT
        }
        Tools::ShellOnly => {
            tools.retain(|t| t.name == "run_command");
            prompt::BARE_SYSTEM_PROMPT
        }
    };
    tools.extend(host_specs.iter().cloned());
    tools.push(finish_tool());
    // How often each exact call returned each exact result (spec §26).
    let mut repeats: std::collections::HashMap<(String, String, String), u32> =
        std::collections::HashMap::new();
    loop {
        if cancel.is_cancelled() {
            return Ok(AttemptEnd::Cancelled);
        }
        if kernel.budget().exhausted().is_some() {
            return Ok(AttemptEnd::Budget);
        }
        let req = ModelRequest {
            system: system.to_owned(),
            messages: if sc.masking {
                mask(conversation, cfg.mask)
            } else {
                conversation.clone()
            },
            tools: tools.clone(),
            max_output_tokens: cfg.max_output_tokens,
        };
        let resp = tokio::select! {
            r = provider.complete(&req) => r,
            () = cancel.cancelled() => return Ok(AttemptEnd::Cancelled),
        };
        let resp = match resp {
            Ok(r) => r,
            Err(e) => return Ok(AttemptEnd::Error(format!("model call failed: {e}"))),
        };
        if let Some(n) = &resp.note {
            crate::say::err(format_args!("warning: {n}"));
        }
        let mut usage = resp.usage;
        if let Some(p) = cfg.pricing {
            usage.cost_usd_estimate = p.cost(&usage);
        }
        kernel
            .record_model(&resp.text, resp.tool_calls.len(), usage)
            .await?;
        conversation.push(resp.to_message());

        if resp.tool_calls.is_empty() {
            if resp.stop == StopReason::MaxTokens {
                conversation.push(Message::user_text("Your reply was cut off. Continue."));
                continue;
            }
            // Ending a turn without tools means the agent considers itself done.
            return Ok(AttemptEnd::Done(resp.text));
        }

        let mut results = Vec::with_capacity(resp.tool_calls.len());
        let mut finished = None;
        for tc in &resp.tool_calls {
            if resp.cut(tc) {
                results.push(Block::ToolResult {
                    id: tc.id.clone(),
                    name: tc.name.clone(),
                    content: octopus_providers::CUT.into(),
                    is_error: true,
                });
                continue;
            }
            if tc.name == "finish" {
                let s = tc.args["summary"].as_str().unwrap_or_default().to_owned();
                results.push(Block::ToolResult {
                    id: tc.id.clone(),
                    name: tc.name.clone(),
                    content: "Recorded. Octopus will now verify.".into(),
                    is_error: false,
                });
                finished = Some(s);
                continue;
            }
            if let (Some(store), "recall") = (&ctx.memory, tc.name.as_str()) {
                let (content, is_error) = context::recall(store, &tc.args).await;
                results.push(Block::ToolResult {
                    id: tc.id.clone(),
                    name: tc.name.clone(),
                    content,
                    is_error,
                });
                continue;
            }
            if let Some(h) = &ctx.host_tools
                && host_specs.iter().any(|t| t.name == tc.name)
            {
                let (content, is_error) = h.call(&tc.name, &tc.args).await;
                results.push(Block::ToolResult {
                    id: tc.id.clone(),
                    name: tc.name.clone(),
                    content,
                    is_error,
                });
                continue;
            }
            if tc.name == "read_skill_file" && !ctx.skills.is_empty() {
                let (content, is_error) = crate::skills::read_skill_file(&ctx.skills, &tc.args);
                results.push(Block::ToolResult {
                    id: tc.id.clone(),
                    name: tc.name.clone(),
                    content,
                    is_error,
                });
                continue;
            }
            if !tools.iter().any(|t| t.name == tc.name) {
                // Only offered tools run; this keeps the bare profile honest.
                results.push(Block::ToolResult {
                    id: tc.id.clone(),
                    name: tc.name.clone(),
                    content: format!("unknown tool `{}`", tc.name),
                    is_error: true,
                });
                continue;
            }
            let call = ToolCall {
                id: InvocationId::new(),
                provider_call_id: tc.id.clone(),
                name: tc.name.clone(),
                args: tc.args.clone(),
            };
            kernel.record_tool_requested(&call).await?;
            let obs = tokio::select! {
                o = toolbox.execute(&call) => o,
                () = cancel.cancelled() => return Ok(AttemptEnd::Cancelled),
            };
            kernel.record_tool_completed(&obs).await?;
            let seen = repeats
                .entry((tc.name.clone(), tc.args.to_string(), obs.summary.clone()))
                .or_default();
            *seen += 1;
            let mut content = obs.summary;
            if *seen >= REPEAT_NOTICE {
                let _ = write!(
                    content,
                    "\n\n[Octopus: you have made this exact call {seen} times and got the same \
                     result each time. Repeating it will not tell you anything new: try a \
                     different step.]"
                );
            }
            results.push(Block::ToolResult {
                id: tc.id.clone(),
                name: tc.name.clone(),
                content,
                is_error: obs.status != ToolStatus::Ok,
            });
        }
        conversation.push(Message {
            role: Role::User,
            content: results,
        });
        if let Some(s) = finished {
            return Ok(AttemptEnd::Done(s));
        }
    }
}

async fn external_attempt(
    kernel: &mut Kernel,
    toolbox: &Toolbox,
    spec: &'static AgentSpec,
    exe: &std::path::Path,
    transport: AgentTransport,
    inv: &AgentInvocation<'_>,
    cancel: &CancellationToken,
) -> Result<(AttemptEnd, Option<String>), KernelError> {
    let ws = toolbox.workspace();
    let before = ws.fingerprint();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let run = async {
        match transport {
            AgentTransport::Headless => octopus_agents::run(spec, exe, ws.root(), inv, tx).await,
            AgentTransport::Acp => octopus_agents::run_acp(spec, exe, ws, inv, tx).await,
        }
    };
    tokio::pin!(run);

    let outcome = loop {
        tokio::select! {
            Some(line) = rx.recv() => kernel.record_agent_line(spec.id, &line.raw).await?,
            r = &mut run => break r,
            () = cancel.cancelled() => return Ok((AttemptEnd::Cancelled, None)),
        }
    };
    while let Ok(line) = rx.try_recv() {
        kernel.record_agent_line(spec.id, &line.raw).await?;
    }
    let outcome = match outcome {
        Ok(o) => o,
        Err(e) => return Ok((AttemptEnd::Error(e.to_string()), None)),
    };
    kernel
        .record_model(&outcome.final_text, 0, outcome.usage)
        .await?;
    if ws.fingerprint() != before {
        kernel.workspace_changed().await?;
    }
    if outcome.timed_out {
        return Ok((AttemptEnd::Budget, outcome.session));
    }
    let end = match outcome.exit_code {
        Some(0) => AttemptEnd::Done(outcome.final_text),
        code => AttemptEnd::Error(format!(
            "{} exited with {}: {}",
            spec.name,
            code.map_or_else(|| "a signal".to_owned(), |c| c.to_string()),
            outcome.stderr_tail.trim()
        )),
    };
    Ok((end, outcome.session))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review_under(profile: Profile, asked: Option<ReviewMode>) -> ReviewMode {
        RunConfig {
            review: asked,
            ..RunConfig::default()
        }
        .scaffold_for(profile)
        .review
    }

    #[test]
    fn an_explicit_review_is_a_floor_the_profile_cannot_lower() {
        // Unset: the profile decides.
        assert_eq!(review_under(Profile::Direct, None), ReviewMode::Off);
        assert_eq!(review_under(Profile::Standard, None), ReviewMode::Advisory);
        assert_eq!(
            review_under(Profile::HighAssurance, None),
            ReviewMode::Blocking
        );
        // Asked for: an auto-picked lean profile keeps it.
        let blocking = Some(ReviewMode::Blocking);
        assert_eq!(
            review_under(Profile::Direct, blocking),
            ReviewMode::Blocking
        );
        assert_eq!(
            review_under(Profile::Standard, blocking),
            ReviewMode::Blocking
        );
        let advisory = Some(ReviewMode::Advisory);
        assert_eq!(
            review_under(Profile::Direct, advisory),
            ReviewMode::Advisory
        );
        // Advisory never weakens a profile that blocks.
        assert_eq!(
            review_under(Profile::HighAssurance, advisory),
            ReviewMode::Blocking
        );
        // Off is explicit, and so is --without review.
        let off = Some(ReviewMode::Off);
        assert_eq!(review_under(Profile::HighAssurance, off), ReviewMode::Off);
        let without = RunConfig {
            review: blocking,
            without: Elements::empty().with(Element::Review),
            ..RunConfig::default()
        };
        assert_eq!(
            without.scaffold_for(Profile::Standard).review,
            ReviewMode::Off
        );
        // The benchmark baseline stays fixed.
        assert_eq!(review_under(Profile::Bare, blocking), ReviewMode::Off);
    }

    #[test]
    fn the_review_floor_survives_an_escalation() {
        let cfg = RunConfig {
            review: Some(ReviewMode::Blocking),
            ..RunConfig::default()
        };
        let mut p = Profile::Direct;
        while let Some(next) = p.escalation() {
            p = next;
            assert_eq!(cfg.scaffold_for(p).review, ReviewMode::Blocking, "{p:?}");
        }
    }
}
