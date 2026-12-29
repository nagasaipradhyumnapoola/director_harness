# Runtime Contracts (v0, Phase 1–2 subset)

Typed, versioned, serde-serialised; live in `crates/octopus-contracts`. Every record carries `schema_version`. IDs are ULIDs with a type prefix (`prj_`, `ses_`, `tsk_`, `run_`, `gol_`, `crt_`, `evd_`, `evt_`). Full set from spec §14 is added as phases need it.

## Concepts (spec §14)

| Concept | Meaning | Not the same as |
|---|---|---|
| Project | durable files + knowledge + objectives + history | a folder path |
| Session | durable logical conversation | a terminal, window, worktree |
| Task | a unit of requested work | a checklist item |
| ExecutionRun | one attempt to complete a task | the session |
| Agent | configured reasoning + execution identity | the model |
| Harness | runtime connecting model, state, tools, environment | the agent |

## Core records

**Project** — `id, name, root_uri, created_at, settings_ref`

**Session** — `id, project_id, title, agent_id, created_at, archived`

**Task** — `id, project_id, session_id, goal_id, state, created_at, updated_at`

**GoalContract** — `id, project_id, version, user_objective, source_instruction_ids[], required_outcomes[], optional_outcomes[], prohibited_changes[], acceptance_criteria[crt_], existing_behavior_to_preserve[], approved_assumptions[], unresolved_uncertainties[], execution_budget, verification_budget, risk_level, stop_conditions, approval_state`

**AcceptanceCriterion** — `id, requirement_ref, expected_behavior, conditions, required_evidence, verification_method (deterministic|model|human), mandatory, severity, status, evidence_ids[]`
Status: `not_evaluated · passed · failed · inconclusive · blocked · needs_human · waived` (waived ≠ passed).

**ExecutionRun** — `id, task_id, profile (direct|standard|…), model_ref, started_at, ended_at, outcome, budget_used, lease{holder, fencing_token, expires_at}`

**ToolInvocation** — `id, run_id, tool, args, requested_by, permission_decision, idempotency_key`

**ToolObservation** — `invocation_id, status, summary (bounded), error, state_change_ids[], artifact_refs[], truncated, retrieval_handle`

**EvidenceRecord** — `id, task_id, criterion_id, evaluated_version_id, environment_fingerprint, evaluator{id, version}, method, executed_at, observed_result, status, artifact_refs[], log_refs[], dependency_scope[], limitations[], confidence_class`

**Event** — `id, run_id, seq (monotonic per run), kind, payload, idempotency_key, at`

**Budget** — `tokens_in, tokens_out, tokens_cached, tokens_written` (read from and written to the provider's cache; both are part of `tokens_in`)`, model_calls, cost_estimate_usd (labelled exact|estimate), wall_time_ms` with `limit` and `reserved_for_verification`.

## Task state machine (spec §15)

States: `CREATED → UNDERSTANDING → READY → PLANNING → EXECUTING ⇄ VERIFYING → DIAGNOSING → REPAIRING → …`, plus `AWAITING_APPROVAL, AWAITING_ACCEPTANCE, BLOCKED, PAUSED`, terminals `VERIFIED, PARTIALLY_VERIFIED, COMPLETED_WITH_LIMITATIONS, FAILED, CANCELLED`.

Kernel-enforced rules:
1. Only the kernel commits transitions; the model can only request them.
2. `→ VERIFIED` requires the Completion Gate: every mandatory criterion `passed` (or explicitly `waived` by the user) with evidence whose `evaluated_version_id` equals the current version.
3. Budget exhausted while criteria unverified → `PARTIALLY_VERIFIED` or `COMPLETED_WITH_LIMITATIONS`, never `VERIFIED`.
4. `CANCELLED` is reachable from every non-terminal state without model involvement.
5. A child run's budget is carved from the parent's; the sum can never exceed the parent.

## Local API (Phase 1 draft)

- `POST /v0/tasks` create task from objective → `tsk_`
- `POST /v0/tasks/{id}/runs` start run · `POST /v0/runs/{id}/cancel`
- `GET /v0/events?after_seq=` event stream (SSE/WebSocket), replayable
- `GET /v0/tasks/{id}` state + criteria + evidence summary
- CLI mirrors these: `octopus run`, `octopus task`, `octopus status`, `octopus doctor`, all with `--json`.
