# Implementation Plan

Each phase ships a working increment and is pushed to GitHub when its exit evidence exists (user: "push according to phase"). Placeholders are never marked done.

| Phase | Scope (spec) | Exit evidence |
|---|---|---|
| **0** Research & audit | §117 | this document set committed — **done when pushed** |
| **1** Minimal Rust runtime | §118 | `director run` solves real tasks headless; config A vs C on 25-task sample |
| **2** Verified execution | §119 | gate rejects incomplete work (§130, §131, §134, §135) |
| **3** Root-cause intelligence | §120 | §132; DistDebug subset |
| **4** Context, memory, skills | §121 | §136–140 |
| **5** Adaptive profiles | §122 | first full headline benchmark run |
| **6** Interface & interoperability | §123 | desktop app per UI brief, status island, BYOK/local/subscriptions, external adapters, Advisor — **done** (§142, §143, §161) |
| **7** Native version control | §124 | §148 without Git — **done** |
| **8** Orchestration | §125 | §144, §156 — **done** |
| **9** Remote runtime & BYOC | §126 | §149–155, laptop-off continuation; Orca parity rows for remote, mobile and agents — **in progress** (§150, §151 pass; status in the breakdown) |
| **10** Remaining app features | §127, Orca parity | terminal, editor, browser, Design Mode, Git, worktrees, bots, automations, connectors, MCP, plugins (`docs/ORCA_PARITY_MATRIX.md`) |
| **11** RSI & harness evolution | §128 | §145–147 |
| **12** Hardening | §129 | security audit, installers, docs, reproducible benchmarks |

## Phase 1 breakdown

Status as of 2026-12-08: steps 1 to 8 are built, tested and pushed. The exit evidence (config A vs C on a 25-task sample) is still missing, because it needs Docker and API keys (see "Blocked on user").

1. Cargo workspace (5 crates, ADR-004), `rust-toolchain.toml`, fmt/clippy/test CI on Windows + Linux.
2. `director-contracts`: Project, Session, Task, GoalContract, AcceptanceCriterion, ExecutionRun, ToolInvocation/Observation, Event, Budget.
3. `director-core`: SQLite journal (SQLx, WAL), state machine with property tests, budget governor with parent carve-out, permission checks, cancellation token tree.
4. `director-providers`: provider trait (tool calls, usage); adapters per protocol family (Anthropic, OpenAI-compatible, Gemini) with vendor presets (ADR-008); keys from env.
4b. `director-agents`: registry of external agent CLIs (everything Orca lists), detection, ACP client, native headless JSON and plain adapters; the gate verifies their output (ADR-012).
5. `director-tools`: read range, search (ripgrep-style), apply edit (validated patch), run command (timeout, output cap + log handle), run tests; environment bootstrap snapshot (Meta-Harness finding).
6. Model loop: Direct profile, observation masking, Goal Contract from objective. Bare profile (config A) for ablations.
6b. Built-in code review stage after the checks pass, with repair rounds on blocking findings (ADR-013).
7. `director-cli`: `run --task --repo (--model preset/model | --agent <cli>) --check <cmd> --budget --json`, `agents`, `status`, `doctor`.
8. `benchmarks/`: SWE-bench adapter (instance → container → `director run` → patch out), config A baseline loop, results table.

## Phase 2 breakdown

Goal (§119): prove that deliberately incomplete work cannot be marked fully verified. Exit tests §130, §131, §134, §135 run in CI as `crates/director-core/tests/phase2_exit.rs`.

Status as of 2026-12-09: steps 1 to 6 are built and tested; the exit tests pass on Windows and Linux CI (ADR-014).

Already in place from Phase 1: the Completion Gate (VERIFIED only with fresh evidence for every mandatory criterion, empty contract never satisfied), evidence records, deterministic evaluators, the independent review stage.

1. **Content-bound evidence (§22, §135).** Evidence is bound to a SHA-256 digest of the workspace contents (non-ignored files), the evaluator (criterion text + command) and the environment (OS, arch). The gate recomputes the digest at finish, so any change made outside Director's tools (a dependency bump, a hand edit, an agent writing behind our back) makes old evidence stale.
2. **Baseline and regression protection (§21, §134, R-024).** Before any work, every check runs once on the untouched workspace. A regression check (`--regression`) that passed there and fails later is reported as a regression the change introduced. An acceptance check that already passed before any change cannot prove the task (negative control): it becomes a regression guard, and VERIFIED then needs some other criterion that does prove the change.
3. **Protected evaluators (§20, §131).** `--protect <path>` files (tests, fixtures, check scripts) are fingerprinted at the start. If the agent changes one, the gate refuses VERIFIED and the agent is told to restore it. An agent may propose test changes, never silently weaken them.
4. **Model-judged requirements (§20, §130).** `--require "<text>"` adds a mandatory requirement judged by an independent evaluator (a model or a read-only agent CLI) that sees the requirement, the diff and the repo, never the implementer's explanation. Each call carries a hidden canary requirement that is certainly not met: an evaluator that accepts it is unreliable and its verdicts count for nothing. Verdicts can block VERIFIED but never establish it alone.
5. **Verification budget reserve (§18).** Part of the wall-time and model-call budget is held back for checks and evaluation, so the implementation cannot spend everything and leave the work unverified.
6. **Exit tests and CLI.** The four exit tests, CLI flags, `status` output with evidence and limitations, docs.

## Phase 3 breakdown

Goal (§120): distinguish symptoms from underlying causes, and repair the cause. Exit test §132 (a bug in a shared component) runs in CI as `crates/director-core/tests/phase3_exit.rs`.

Status as of 2026-12-09: steps 1 to 5 are built and tested (ADR-015). The §132 test drives a real Python project: Director names the shared helper as the cause, the agent fixes it there, the run verifies, and the record closes as confirmed.

Everything below is built from observable execution events: check output, evidence, diffs and tool calls. Nothing claims access to a model's hidden reasoning (§25).

1. **Trace analysis (§24).** Parse failing check output into structured failures: the error line (symptom), the error type, and the stack frames that point into the workspace. The parser handles Python tracebacks, pytest, Rust panics, Node/JS stacks, Java/Go frames, and generic `path:line`. Frames in dependencies (`site-packages`, `node_modules`, the standard library) are kept apart from project frames.
2. **Fault localization and hypotheses (§23–25).**
   - Rank project locations by how many failing checks pass through them. The deepest frame shared by every failure is the suspected origin. Files changed since the run started weigh more when a check regressed (comparison with the last verified state).
   - **Reproduce.** Each failing check runs again. A failure that does not repeat is flaky, so it points at verification or environment, not the code.
   - **Attribution** to observable categories: implementation defect, dependency failure, environment failure, verification failure, missing requirement.
   - **Confidence** follows the spec scale: confirmed, strongly supported, probable, unresolved. A model never upgrades it; only evidence does.
   - Every diagnosis is journaled as a Failure Record.
3. **Targeted repair and retry escalation (§26).** The repair message names the likely origin, separates symptom from cause, and asks for the smallest fix at the origin.
   - **Detect stalls:** the same failure signature after a repair, the same tool call repeated without a new result, or no progress across rounds.
   - **Escalate:** first a targeted repair, then a diagnostic round (reproduce, inspect, question assumptions), then stop and disclose the blocker. No indefinite retry.
4. **Experience preservation (§25).** When a later round fixes the failure, the record is closed with the correction: the files changed, whether they include the suspected origin, and the verification result. A hypothesis becomes confirmed only when the fix at the suspected origin made the failing checks pass. `director failures` lists the records; Phase 4 memory will read them.
5. **Exit test §132, CLI and docs.** A Python fixture with a bug in a shared helper that several callers' tests hit. The test checks that the system reproduces the failure, names the helper (not the callers) as the origin, and verifies a targeted repair.

The DistDebug subset needs the benchmark containers (blocked like Phase 1's evidence).

## Phase 4 breakdown

Goal (§121): the model gets the right context and skills for the task, and no more, and the project remembers what it learned. Measure quality and token use against Phase 3. There is no desktop app yet, so Skills settings and the Skill Assistant are CLI commands for now; the desktop screens come with the app.

Status as of 2026-12-10: steps 1 to 7 are built and tested (ADR-016, ADR-017). Exit tests in `crates/director-core/tests/phase4_exit.rs` cover policy enforcement, memory recall across runs, and routing a skill whose files are read on demand. Measurements in `phase4_measure.rs`: compiled context about 10% of loading everything on a fixture task; router precision and recall 1.00 on 12 fixed tasks; the task and pinned rules survive a one-token budget.

1. **Project memory (§32–33).** A SQLite store with FTS5 search, kept in the user's Director home (ADR-018), separate from the append-only journal because memory is edited.
   - Each record has a category, a compact statement, a scope, a source, a kind (confirmed instruction, verified observation, hypothesis, exploratory) and the version it applies to. Records can be pinned, superseded and marked invalid.
   - Edits keep the old revision and deletions are soft unless forced, so provenance and rollback survive.
   - Duplicates are merged. A new statement that contradicts a pinned one is flagged, not silently accepted.
   - Runs add verified experience automatically: resolved Failure Records become L3 records with their lesson.
   - `director memory add|list|search|show|edit|pin|forget|export|import`.
2. **Project policies (§29, §33).** Trusted rules in `.director/policies/*.toml`, enforced in code, not only described to the model.
   - Rules: constraint text pinned into every context, protected paths, commands `run_command` refuses, checks every task must pass.
   - The policy directory is itself protected.
3. **Project digital twin (§35).** A compact structured description of the project, built without a model: languages, manifests and dependencies, components, entry points, test commands, open failures, the last verification states and the current content digest.
   - Updated incrementally: only the parts whose source files changed are recomputed.
   - `director twin` shows it; the Context Compiler draws on it.
4. **Context Compiler (§28–29).** The first message is compiled in the spec's order: runtime rules, objective, Goal Contract, policies, task state, memory, skills, code locations, recent observations, tools.
   - Mandatory constraints are pinned and never trimmed. Other sections have token budgets and are filled by deterministic relevance (keywords from the objective, file paths, symptoms of past failures), deduplicated.
   - Progressive retrieval: the context names what was left out, and a `recall` tool fetches a memory record or more matches by ID or query.
   - The system prompt stays a stable prefix for prompt caching. Each compiled context is journaled with per-section token estimates, so its cost can be measured.
5. **Skill engine and router (§36, §39).** Agent Skills-compatible packages (`SKILL.md` with frontmatter, plus scripts, references, assets and so on) kept whole.
   - Scopes: global (`~/.director/skills`), project (`.director/skills`), agent (named per agent CLI) and task (`--skill`). Precedence is task, then project, then agent, then global; same-name conflicts are reported.
   - Import from a local folder or a git URL, recording the source, revision, license and the scripts it contains. Scripts are never made executable or run on import.
   - The router matches deterministically on the objective, the languages and frameworks in the digital twin, and recent failure attributions.
     - Stage 1: an index of names and descriptions.
     - Stage 2: the selected `SKILL.md` body.
     - Stage 3: a `read_skill_file` tool for its other files, on demand.
   - Users can pin, exclude and activate skills by hand. Skills rank below policies and the user's instructions in the compiled context.
   - `director skills list|show|import|enable|disable|remove|pin|exclude`.
6. **Skill evaluation and Skill Assistant (§37, §38, §40).** Each run journals which skills were activated and how the task ended.
   - `director skills stats` reports, per skill, how often it activated and its verified success rate with and without it, plus its token overhead. A skill is never promoted because a model says it is better.
   - `director skills assist "<request>"` is a separate conversation with its own model and budget. Its tools are limited to the library: inspect, compare, import from a path or git URL, create, organise. It cannot install without the user's confirmation.
7. **Measurement and exit tests.** Fixture tasks measure the compiled context's tokens against the Phase 3 prompt plus the whole skill library and memory, which is what loading everything would cost.
   - Exit tests cover memory recall across runs, policy enforcement, router precision on fixtures, and that pinned constraints survive any budget.
   - Then docs, CI and push.

## Phase 5 breakdown

Status as of 2026-12-10: steps 1 to 6 are built and tested (ADR-019).
- **Exit tests.** `crates/director-core/tests/phase5_profiles.rs` covers the two-step climb with diagnosis, a named profile kept, `direct` keeping the pinned rules but nothing else, and a light model's overwrite refused while its edit lands.
- **Measurements** (`phase5_measure.rs`):
  - The selector agrees on 16 of 16 fixed tasks.
  - `direct`'s first message is about 10% of the full compiled context on a fixture, and both pinned rules survive.
- **Still missing.** The exit evidence, a full headline benchmark run, needs Docker and API keys (see "Blocked on user"). `evals/smoke` is ready for `director eval` once a model key is set.

Goal (§122, §17): use the least scaffolding that is enough for the task and the model, add more only when evidence shows it helps, and measure which configuration helps which kind of task. The exit evidence in the table, a full headline benchmark run, needs the benchmark containers and API keys (see "Blocked on user"). Everything else is built and measured locally.

1. **Versioned profiles as data (§17).** Today's `full`/`bare` switch becomes named profiles, each a list of scaffolding elements with a version: what context is compiled, the baseline run, reproduction, diagnosis, repair rounds, review, and what regression protection is required.
   - Built in: `direct`, `standard`, `diagnostic`, `high-assurance`, and `bare` (the ablation baseline). `full` stays as another name for `standard`.
   - Not built yet, because they need tools Director does not have: `visual` (a browser, Phase 10), `research` (web search), `experimental` (RSI, Phase 11). `architectural` needs an impact preview over the twin's components and is deferred until there is one.
   - Removable scaffolding: `--without baseline,review,...` turns single elements off, so each element can be measured on its own.
2. **Choosing the minimum sufficient profile.** Deterministic, journaled with its reasons, overridable with `--profile`.
   - Inputs: the objective's words, the Goal Contract (checks, regressions, requirements, protected paths), the project's policies, open failures in the twin, the model's tier, and the budget.
   - Sensitive work (auth, payments, credentials, data migrations, policy-protected paths) gets `high-assurance`. A failing behaviour to fix gets `diagnostic`. A small, well-checked change gets `direct`. Everything else gets `standard`.
3. **Model-aware scaffolding and adaptive tools.** A model tier, from a table of known model families, with a conservative default for unknown models. A light model never starts at `direct`, gets the full repair guidance, and sees a smaller, stricter tool set. Profiles without compiled context do not offer `recall` or `read_skill_file`.
4. **Bounded escalation and adaptive verification.** A run moves up only on evidence: `direct` to `standard` after a failed verification, then `standard` to `diagnostic` when a failure stays unresolved. There are at most two steps and each is journaled with its evidence. Verification follows the profile: `direct` runs the task's checks, `standard` adds the baseline and regressions, `diagnostic` adds reproduction, and `high-assurance` adds a blocking review and warns when no regression check protects the change.
5. **Strategy evaluation.** `director profiles list|show|stats` reports results per profile version and task category from the journal: verified rate, escalations, tokens, cost and model calls. `director eval` runs a suite of fixture tasks under several profiles or element sets, each in a fresh copy of its repository, and tabulates which configuration verified which task at what cost.
6. **Exit tests, docs, push.**

## Phase 6 breakdown

Status as of 2026-12-10: steps 1 to 7 are built and tested (ADR-020 to ADR-024).
- **Exit tests.**
  - §142: `crates/director-agents/tests/phase6_sessions.rs` resumes a Claude Code and a Codex session through stand-in CLIs, with their original models, and checks every reason an exact continuation is refused.
  - §143: `crates/director-core/tests/phase6_advisor.rs` runs an Advisor conversation that tries to edit, write and run. The files, the README and the journal are unchanged, and handoffs act only when applied.
  - §161: `crates/director-cli/tests/phase6_first_run.rs` starts from a clean install and uses only the API. It creates a project, connects a model, talks to the Advisor, then runs a real task with the real binary to VERIFIED with evidence, and sees it on the island. It also cancels a run.
  - The API itself is covered by `crates/director-server/tests/api.rs`: token, Host check, cursor replay over HTTP and WebSocket, handoff confirmation by hash, and keys never returned. The UI logic is covered by vitest.
- **Not built in this phase.**
  - Permission requests in the chat, plan, ask and build modes, and token and cost readouts in the task panel. They wait for the runtime to expose approvals and usage over the API.
  - The island's "limit hit" reason. Usage limits are not journaled yet.
  - A Linux and macOS build of the shell in CI.

Goal (§123): one desktop surface over the same runtime, and every way of reaching a model. The user's UI brief (`docs/design/UI_STYLE_PROMPT.md`) decides the look; Orca is inspiration only (ADR-002). Features with their own later phases (orchestrator §45, bots, automations, remote hosts) get no UI yet.

1. **Accounts, keys and local models (§56, §57).**
   - Named accounts per provider preset in the Director home (no secrets in files), with order, a paused flag, a default model and a base URL.
   - Keys go to the OS keychain; environment variables still win.
   - Key validation and model discovery through each protocol's model list, and a health check.
   - Local servers (Ollama, LM Studio, vLLM, llama.cpp) are probed. Their models are checked against this machine's RAM and GPU memory, so a model that cannot fit is flagged before it is chosen.
   - Existing subscriptions: each agent CLI's own login status is shown, read by running the CLI's status command. Director never reads their tokens.
2. **Session discovery, import and same-model continuation (§58, §142).**
   - Claude Code and Codex sessions are found on disk and parsed: native id, model, harness, project folder, timestamps, messages and tool calls. They are listed, searched, previewed and imported into Director's own record without credentials.
   - Resume prefers the original harness's own resume with the original model.
   - When that is impossible (CLI missing, session gone, harness without resume), Director says why and keeps the original. It offers a continuation rebuilt from the transcript, labelled reconstructed, on a model the user picks. It never substitutes a model silently.
3. **Advisor, side chats and side agents (§44, §58, §143).**
   - The Advisor is a project-aware conversation with read-only tools: files, search, memory, the twin, runs, failures and requirements. It cannot write, run commands, or start or redirect work.
   - Handoff is explicit: copy prompt, save draft, create proposal, or send to an agent.
   - A side chat is an Advisor conversation attached to a session. A side agent runs a task in its own worktree, so the main session's files are untouched.
4. **Local API and event stream (§10, §76).**
   - `director serve`: Axum on loopback only, with a per-install token kept in the Director home.
   - Projects, runs (start, status, cancel), providers, agents, sessions and the Advisor.
   - Events over a WebSocket with sequence numbers, so a client that reconnects replays what it missed.
5. **Desktop app (§81–§84, §161).** `apps/desktop`, built with Tauri 2, React, TypeScript, Tailwind and shadcn/ui, and styled to the brief.
   - Sidebar: projects, their agents and chats, Advisor, Settings.
   - Chat workspace: streaming tool events, permission requests, model and provider pickers, plan, ask and build modes.
   - Right task panel: objective, criteria, verification evidence, diagnosis, files, tokens, cost and time.
   - Bottom-right status: host, providers, active workers.
   - Contextual provider management and session history.
6. **Status island (ADR-009).** A second Tauri window that is frameless, transparent and always on top, driven by the event stream. Its states, in priority order: needs you, limit or error, done, working. It can be turned off or limited to "only when an agent needs me".
7. **Exit tests, docs, push.**
   - §142: import a Claude Code and a Codex session and resume each with its original model, and check that an unsupported exact continuation is flagged.
   - §143: the Advisor changes no file or task before handoff.
   - §161: a scripted first-run path through the API, from project to verified result.

## Phase 7 breakdown

Goal (§124, Part IX §59-65): version history for any project, with or without Git, that keeps work safe across agents, terminals, editors and the user, and ties verification to exact content.

Status as of 2026-12-10: built and tested (ADR-025).

1. **Content-addressed store (§60).** `director-vcs`: blobs, trees and versions as objects named by keyed BLAKE3 over their bytes, compressed with zstd when that saves space, written atomically, and checked on every read. The store lives in the project's private state, not in the repository.
2. **Scanning and status (§61).** The same file walk and ignore rules as the workspace digest, so a version's `content_digest` equals the digest that run evidence is bound to. A per-file index with racy-timestamp protection avoids rehashing unchanged files. Symlinks are stored as links and never followed on restore.
3. **Checkpoints (§62, §63).** Kinds: baseline, user, recovery, pre-risk, milestone, verified, experiment, merge, catch-up and restore. `director run` takes a pre-risk checkpoint before it changes anything and a verified or milestone checkpoint after. Director's state databases are captured with `VACUUM INTO`, with the journal cursor recorded.
4. **History, branches, merge (§64).** Log over every branch, diffs of versions and of single files, deleted-file listing, labels and pins, branches, switch, and a line-level three-way merge with conflict markers, `--continue` and `--abort`, and ours or theirs strategies. Restore, switch and merge keep unsaved work in a recovery version first.
5. **Verification-aware history (§65).** The verification state of a version is computed from the journal by its content digest: verified, partially verified, failed, stale, or unverified. `RunFinished` now records the digest the run ended on.
6. **Upkeep and transport.** `verify`, `gc` with reachability and an age window, and `export`/`import` bundles that refuse a history from another project.
7. **Surfaces.** `director versions ...`; the local API (`GET`/`POST /projects/{id}/versions`, `GET .../versions/{v}`, `POST .../versions/{v}/restore`, refused while a run is working); the desktop Time Machine view.
8. **Exit test (§148).** `crates/director-cli/tests/phase7_native_versions.rs` runs the real binary on a project without Git and with no Git on PATH (on Unix a stand-in `git` records any call). An agent run, a shell command, an editor's save-by-rename and the user change files. The test then checks checkpoints, evidence binding, branching, comparison, a conflicting merge resolved by hand, restoring one file and the whole project, and that the recovery version kept unsaved work.

- **Not built in this phase.**
  - Encryption of the store at rest. The store sits in the user's private state directory.
  - Chunk-level deduplication of large files. Files are stored whole.
  - Live file-system watchers. Status reconciles by scanning, which the index keeps fast.
  - Bisect, and cloud synchronisation state (Phase 9: the Time Machine shows `local only`).

## Phase 8 breakdown

Goal (§125, §45, §46, §51, §52): an optional Orchestrator that plans, delegates, supervises and integrates, but can never change production code itself; deterministic software does the scheduling. Exit tests §144 and §156.

Status as of 2026-12-10: built and tested (ADR-026).

1. **Durable board (§52).** A new crate, `director-orchestrator`, keeps an SQLite board in the project's private state. It holds work items (title, objective, checks, dependencies, attempts, status, depth, parent), workers with leases, messages, and an orchestration event log with a cursor.
   - A plan is added atomically. Unknown dependencies and cycles refuse the whole batch.
   - An item behind a dependency that will not be integrated is blocked, transitively. A board with work left but nothing runnable reports a deadlock.
   - Dispatch is a conditional update, so an item is never dispatched twice.
2. **Isolated workers (§52, §156).** Each item runs as a native Director run in its own copy of the project, materialised from a native version, so no Git is needed. Workers run in-process as tasks of the supervisor.
   - A worker past its lease is stopped. One that does not wind down within a grace period is aborted, and a crash is recorded.
   - A failed attempt gets a new worker, up to the attempt limit. The previous attempt's outcome and any direction from the Orchestrator go into the new attempt.
   - A restarted supervisor marks its predecessor's workers lost and requeues their items.
3. **Controlled integration (§156).** Verified work is first planned three ways: its base, the project's current version, and the worker's copy. The merged result is materialised in a staging copy, and the item's checks and the user's integration checks run there.
   - Only then is it applied to the project as a merge version by `agent:<worker>`. Applying is refused if the project moved since the plan.
   - Overlapping changes are a conflict: nothing reaches the project.
   - A failing check on the merged result is a rejection: nothing reaches the project.
   - Changes the project had that no version held are kept in a recovery version first, and reported as an `outside_change` event.
4. **Message bus (§51).** Workers get host tools in their run: `send_message`, `read_messages` and `delegate`. Messages are structured (question, answer, status, handoff, artifact, report, direction, escalation).
   - They go only to the Orchestrator or to items of the same plan.
   - Each worker has a message cap against loops.
5. **Subagents (§52).** A worker can delegate a child item within the depth and item limits. The child's completion report is sent to its parent.
6. **The Orchestrator (§45, §46).** A model loop whose tools only read the project or manage work: read, list, search, board, plan work, inspect a worker's changes, message, retry or redirect, cancel, escalate to the user, finish.
   - It has no write, edit or shell tool. Any other tool name is refused and logged as a policy violation.
   - Checks of work it plans must be, word for word, commands the user allowed. Objectives may not name the project's folder or Director's state, so nothing it writes runs as a command or targets production files.
   - It is invoked only on events that need judgement: the goal, failures, conflicts, rejections, questions to it, the user's messages, deadlock, timeout and idle. Its invocations and tokens are budgeted.
7. **Surfaces.**
   - `director orchestrate` covers enable, disable, set, pause, resume, run, plan, status, messages, say, approve, cancel and retry.
   - The local API: `GET /projects/{id}/orchestrator`, `POST .../orchestrator/control`, `.../say` and `.../items/{item}/{approve|cancel}`.
   - The desktop app's Orchestrator view.
8. **Exit tests.**
   - `crates/director-orchestrator/tests/phase8_exit.rs` drives the Orchestrator and every worker with one scripted model (§144, §156):
     - direct and indirect writes are refused and logged;
     - parallel items, a dependency, a subagent and a question answered on the bus;
     - a replaced worker, and a failure diagnosed and redirected;
     - two writers on the same line: one integrated, one conflict;
     - a change verified in its copy and rejected by the integration check;
     - only merge versions by the workers reach the project.
   - The same file restarts a supervisor and checks that its lost work is recovered.
   - `crates/director-cli/tests/phase8_orchestrate_cli.rs` runs the real binary through approval-gated integration.
   - `crates/director-server/tests/api.rs` covers the API.

- **Not built in this phase.**
  - External agents (Claude Code, Codex) as workers. Workers are native runs with any configured model.
  - An OS sandbox for workers. A worker's copy isolates its changes for integration; its commands still run with the user's permissions, as in `director run`.
  - Per-worker reasoning effort, cost budgets in money, and allowed network hosts.
  - Starting an orchestration from the desktop app. It shows and steers one started with `director orchestrate run`.

## Phase 9 breakdown

Goal (§126, Part X §66-76): the project and its work outlive the laptop. Storage, compute, connectivity, inference and synchronisation stay separate; everything runs on infrastructure the user owns. Exit tests §149-155.

Status as of 2026-12-16 (steps refer to the list below):

| Step | State | Where |
|---|---|---|
| 1 Storage adapters | built | `director-cloud`: `folder.rs`, `s3.rs`, `relay.rs` |
| 2 Push to Cloud | built | `sync.rs`, `seal.rs`; `director cloud push` |
| 3 Catch Up | built | `sync.rs`, `director-core` `versions::merge_state`; `director cloud catch-up` |
| 4 Jobs, leases, fencing | built | `jobs.rs` |
| 5 Headless runtime and compute | built | `runtime.rs`, `host.rs`; `director runtime serve`, `director host` |
| 6 Relay and pairing | built | `relay.rs`, `app/`; `director relay serve`, `director cloud pair` |
| 7 Sync policy and cost governor | manual and interval sync, sync after verified work (`director cloud sync verified`, ADR-036), the reminder on closing, daily job and spend caps, idle exit, machine cost and spending forecasts (`director costs`, ADR-034), every model call counted at prices the user sets (`director providers price`, ADR-037), scheduled deletion of machines (`director machine schedule`, ADR-035), sync when an agent finishes, after significant changes and before a handoff (`director cloud sync done` and `changes`, `director cloud handoff`, ADR-039) built | `cloud_cmd.rs`, `verified_sync.rs`, `provision.rs`, `forecast.rs`, `spending.rs`, `costs_cmd.rs`, `machine_ends.rs`, `director-server` `cloud.rs` |
| 8 Parity rows | agent catalogue, relay, pairing, mobile web client, SSH, WSL, machines, terminals, with what they use and memory limits (`director-terminal`, `terminal.rs`, `views/terminals.tsx`), project secrets, also for checks nobody watches and on other machines (`secrets.rs`, `views/secrets.tsx`, ADR-038) and files here and there, with search, renaming, deleting and git status colours (`files.rs`, `views/files.tsx`) built; what each still lacks is in its row; the Orchestrator's workers run on other machines (`remote.rs`, `director worker`, ADR-033) | `docs/ORCA_PARITY_MATRIX.md` |
| 9 Setup | built | `catalog.rs`; `director machine catalog`; the Cloud view's checklist |
| 10 Surfaces | built | `cloud_cmd.rs`, `host_cmd.rs`, `machine_cmd.rs`, `director-server` `cloud.rs`, `views/cloud.tsx` |
| 11 Exit tests | all pass against stand-ins; see the limits below | `phase9_cloud.rs`, `phase9_hosts.rs`, `phase9_api.rs`, `two_devices.rs`, `providers.rs`, `relay.rs` |

What is missing, and what the exit tests do not show:

- §149 runs against stand-in provider APIs. No machine was created in a real Hetzner or DigitalOcean account, and no real S3 bucket was used.
- §150 continues work between processes on one computer, not between two computers.
- Environment recipes (§70, R-064) are checked, set up and exported from the command line (`recipe.rs`, `director environment`) and in the app's Environment view (`environment.rs`, `views/environment.tsx`). The exported Dockerfile was not built: Docker was not running here.
- The setup checklist was checked by hand in the app; it has no automated end-to-end test.
- §152 and §153 are tested at the level of the crate, not through the `director` binary.

1. **Storage adapters (§67).** A new crate, `director-cloud`, with one small object-store interface: put with a condition (create only, or replace only a known version), get, head, list, delete.
   - A folder, for an external drive, network share or self-hosted disk.
   - S3-compatible storage (Amazon S3, Cloudflare R2, Backblaze B2, Wasabi, MinIO, Google Cloud Storage's interoperability endpoint) with Signature V4 and conditional writes.
   - The self-hostable relay (item 6).
2. **Push to Cloud (§71).** A consistent native version (files and Director's state), refused while secret-looking files are in it unless the user names them. Objects are encrypted on the device with a key derived from the project key (AES-256-GCM, the storage key as associated data, so the browser client opens the same values with WebCrypto), uploaded only when missing, and checked. The version manifest is published after every object it needs, and the cloud head moves by a conditional write, so an interrupted push publishes nothing and two pushes cannot overwrite each other. A cloud that moved ahead needs Catch Up first: no last-write-wins.
3. **Catch Up (§75, §76).** Download and verify the cloud version's missing objects, then merge it into the original folder with the native three-way merge: a recovery version first, fast-forward when possible, conflicts kept as markers unless the user chose keep-local or keep-cloud. Director's state is merged too: the journal by event identity (tasks, conversations, evidence), conversation threads taken from the side that changed them, and every other changed file kept apart for the user, since settings decide what runs (ADR-028).
4. **Jobs, leases and fencing (§76, §154).** Work for remote compute is a job in storage with a client-chosen id, written create-only, so a reconnecting device cannot queue it twice; messages to a job likewise. A runtime claims a job with a lease holding a fencing token; a runtime whose lease was taken over cannot publish its result or a cloud version.
5. **Headless runtime and compute (§66, §67, §149, §155).** `director runtime serve` takes jobs, keeps its own copy of the project by Catch Up, runs the task as `director run` does, and pushes the result as a cloud version. Compute adapters: this machine, SSH hosts and WSL, with probing, runtime installation, start and stop, remote commands and file listing.
6. **Relay and pairing (§67, §74).** `director relay serve`, a self-hostable authenticated store for devices without a cloud bucket. Pairing hands another device the project's storage settings and key through a one-time code.
7. **Sync policy and cost governor (§69, §72).** Manual only (never uploads), intervals, after verification, before closing; runtime uptime, model usage and estimated cost per project, daily budgets a runtime enforces, idle shutdown. Estimates are labelled as estimates.
8. **Orca parity rows in this phase (ADR-027).** Every agent CLI Orca supports in the registry (O-A01, O-A10); SSH, WSL and self-hosted runtimes (O-I01 to O-I05); pairing, the relay and a mobile web client (O-I06, O-I07, O-I09); remote files and terminals through the runtime (O-C01, O-C07, O-D01, O-G01); federated Orchestrator workers (O-G02); project secrets resolved at launch (O-B06).
9. **Setup (§68).** A provider catalogue with official links, what to check, and when it was last verified; offers are never stated as facts. Manual setup steps for SSH, WSL, S3-compatible storage and the relay.
10. **Surfaces.** `director cloud ...`, `director runtime ...`, `director relay serve`; the local API; the desktop app's Cloud view with Push to Cloud and Catch Up.
11. **Exit tests.** §149 provisioning on user-owned compute with cost visibility; §150 laptop-off continuation end to end; §151 manual-only privacy; §152 sync conflicts; §153 interrupted transfers; §154 multiple devices and stale-worker fencing; §155 SSH, WSL and self-hosted runtimes.

## Phase 11 breakdown

Goal (§128, §47–50): RSI improves a project towards an objective while the Orchestrator keeps authority. Exit tests §145–147. Design: ADR-048.

Status as of 2026-12-23:

| Part | State | Where |
|---|---|---|
| Configuration, budgets, stop conditions, diminishing returns | built | `director-rsi` `config.rs`, `budget.rs` |
| Independent evaluation, verdict with integrity rules | built | `evaluate.rs`, `verdict.rs` |
| Candidate archive, lineage, lessons, cycles | built | `archive.rs` |
| Goal research, hypotheses, guarded web reading | built | `strategist.rs` |
| Cycle: baseline, isolated experiments, generations, recommendations to the Orchestrator, promotion | built | `cycle.rs`; `director rsi` |
| Exit tests §145, §146, §147 | pass, with a scripted model and worker on real metric commands and copies | `crates/director-rsi/tests/phase11_rsi.rs` |
| Skill and execution-profile evolution on held-out tasks, strategy trials over future cycles | built | `evolve.rs`, `strategy.rs`; `director rsi held-out`, `director rsi strategy`; ADR-049 |
| Orchestrator integration: recommendations in its prompt, decisions back to RSI | built | `director-orchestrator` `agent.rs`, `cycle.rs` |
| Scheduling | built | `director automations add --rsi` |
| RSI in the desktop app | built | `director-server` `rsi.rs`, `views/rsi.tsx` |
| Tests | the exit tests, harness and strategy evolution, the API | `phase11_rsi.rs`, `phase11_evolve.rs`, `director-cli/tests/phase11_api.rs` |

What the exit tests do not show: no cycle ran on a real model (no API keys here), and no held-out task ran through a real `director run`. Benchmark discovery is the model's research; nothing checks what it finds.

## Phase 12 breakdown

Goal (§129): production hardening, each step a working increment, with every remaining requirement in a complete backlog and no placeholder marked complete.

Status as of 2026-12-23:

| Step | State | Where |
|---|---|---|
| Cross-platform verification | Full suite on Windows, Linux and macOS on every push | `.github/workflows/ci.yml` |
| Security audits | cargo-deny and npm audit on every push; a review of every surface added since Phase 9 | `deny.toml`, `docs/SECURITY_MODEL.md` |
| Performance optimization | Measured, then the slow part fixed: the first checkpoint of 10,000 files went from 35.4 s to 13.1 s by reading and storing files in parallel, each object still flushed before it is published | `director-vcs` `tree.rs`, `tests/perf.rs` |
| Recovery testing | Interrupted RSI cycles are closed and their candidates failed; two cycles never run at once; with the existing supervisor, transfer and fencing tests | `archive.rs` `recover`, `docs/ACCEPTANCE.md` §160 |
| Cloud billing behavior | The cost governor's tests against stand-ins (Phase 9); no real account | B-04 |
| Installer packages | Built by the release workflow for Windows, macOS and Linux, unsigned | `.github/workflows/release.yml` |
| Update system | `director update` with checksum verification | `update_cmd.rs`, ADR-050 |
| Documentation | Compatibility matrix, acceptance map, backlog, security audit | `docs/COMPATIBILITY.md`, `docs/ACCEPTANCE.md`, `docs/BACKLOG.md` |
| Compatibility matrix | Written from what the tests run | `docs/COMPATIBILITY.md` |
| Regression suites | Every phase's exit tests run on every push on three systems | CI |
| Final parity audit | 19 of 89 rows complete; the other 70 listed with their gaps | `docs/BACKLOG.md` |
| Reproducible benchmarks | The adapter and evaluation harness pin their tasks; a run needs keys and a container runtime | B-02 |

## Blocked on user

- Licence choice (ADR-011).
- API keys + spend cap for real runs (Phase 1 step 8).
- Docker/WSL2 or a Linux box for benchmark containers.
