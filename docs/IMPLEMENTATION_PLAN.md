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
| **6** Interface & interoperability | §123 | desktop app per UI brief, status island, BYOK/local/subscriptions, external adapters, Advisor |
| **7** Native version control | §124 | §148 without Git |
| **8** Orchestration | §125 | §144, §156 |
| **9** Remote runtime & BYOC | §126 | §149–155, laptop-off continuation |
| **10** Remaining app features | §127 (minus Orca parity) | terminal, editor, browser, Design Mode, Git, bots, automations, MCP, plugins |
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

## Blocked on user

- Licence choice (ADR-011).
- API keys + spend cap for real runs (Phase 1 step 8).
- Docker/WSL2 or a Linux box for benchmark containers.
