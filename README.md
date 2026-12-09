# Director

A Rust-first AI coding-agent harness for people who build by describing what they want.

Director runs a deterministic kernel around the model. The model proposes; the kernel decides. Work is only marked done when a Completion Gate has evidence, tied to the exact version it checked, that every acceptance criterion passes.

**Status: Phase 3 (root-cause intelligence) built; Phase 1's benchmark evidence pending.** The headless CLI runs tasks end to end with a native model loop or an external agent CLI, verifies them with checks bound to the exact workspace contents, judges requirements no command can check, diagnoses failures down to where they start, and reviews the change. The desktop app does not exist yet.

## Quickstart

Build from source (Rust stable):

```sh
cargo build --release
```

Run a task with a model, verified by a check command. The provider key comes from the environment, e.g. `ANTHROPIC_API_KEY`:

```sh
director run --repo . --model anthropic/claude-sonnet-4-5 \
  --task "Fix the off-by-one in pagination" --check "pytest -q"
```

Or drive an agent CLI you already have logged in (Claude Code, Codex, Gemini, OpenCode and many more; see `director agents`):

```sh
director run --repo . --agent claude --task "..." --check "npm test"
```

How a run ends:

- **VERIFIED** only when every mandatory criterion has fresh evidence for the final workspace contents, and at least one executed check proves the change. The agent's own "done" is never trusted.
- Failed checks and unmet requirements go back to the agent for repair rounds (`--max-repairs`).
- Budgets: `--max-calls`, `--max-tokens`, `--max-minutes`, `--max-cost-usd` (fails closed when spend cannot be measured). Part of each is held back until the agent stops, so the checks and the evaluator can always run.

### Verification

- `--check "<cmd>"`: must exit 0. Every check also runs once before any work. A check that already passed then cannot prove the task; it only guards against breakage.
- `--regression "<cmd>"`: must keep passing, e.g. the existing test suite. Breaking it is reported as a regression, and the agent is told to restore the old behaviour.
- `--require "<text>"`: a requirement no command can check, e.g. "keep the public API unchanged". After the checks pass, an independent evaluator (`--review-agent`, `--review-model`, or `--model`) reads the task, the diff and the repository, never the agent's own account, and judges each one. Each evaluation hides one requirement that is certainly not met; an evaluator that accepts it is ignored. An evaluator's verdict can hold a run back but never verify it alone.
- `--protect <path>`: tests or fixtures the agent may not change. The edit tools refuse them; a change made any other way blocks VERIFIED until it is restored.
- Evidence is bound to a SHA-256 digest of the workspace contents, the check itself and the OS. Any later change, by anyone, makes it stale.
- `director status <task>` shows each criterion with its latest evidence, what it was before the work, and its limitations.

### Diagnosis

When checks fail, Director diagnoses the failure before the repair round, from the check output alone (it never claims to know the agent's reasoning):

- Tracebacks, panics and stack traces (Python, pytest, Rust, Node, Go, Java, plus `path:line` mentions) are parsed from the full output. Frames in dependencies (`site-packages`, `node_modules`, `.venv`...) and in tests are kept apart from the project's own code.
- **Symptom vs cause.** Each failing check is a symptom. The suspected cause is where the failures start in the project's code, ranked by how many failing checks reach it. A bug in a shared helper shows in every caller's test, but every trace ends in the helper, so the helper is named and the callers are listed as where the symptom shows.
- **Reproduction.** The failing checks run once more, without counting as evidence. A failure that does not repeat is blamed on the check (flaky), not the code.
- **Attribution.** Implementation defect, missing dependency, missing program or environment, flaky check, or unknown.
- **Confidence:** unresolved, probable, strongly supported (several checks converge, or a reproduced regression in a file the run changed), confirmed (the fix at that place made the checks pass). Only evidence moves it.
- The repair message carries the diagnosis and asks for the smallest fix at the cause. The same failure after a repair asks for a different approach; a third time, Director stops and says why (`stopped:`), instead of spending the budget on retries.
- `director failures [task]` lists every diagnosis with its outcome: the files that fixed it, and whether the fix was at the suspected cause.

### Built-in code review

After the checks pass, a reviewer model reads the run's diff like a review bot on a pull request and returns severity-tagged findings (ADR-013).

- Critical and major findings go back to the agent for a repair round.
- `--review advisory` (default): findings trigger repairs but never change the final state.
- `--review blocking`: an unresolved blocking finding, or a review that could not run, holds the run at PARTIALLY_VERIFIED.
- `--review off`: no review.
- `--review-model preset/model` picks the reviewer. Native runs default to `--model`.
- `--review-agent codex` (or `claude`) lets an installed agent CLI review in read-only mode with its own login, so no API key is needed. If it edits any file, its review is thrown away.
- The reviewer never sees `.env`, key files or Director's own state.

Other commands: `director agents`, `director providers`, `director status <task>`, `director failures [task]`, `director doctor`. Add `--json` to `run` for machine-readable events and results. SWE-bench tooling lives in [benchmarks/](benchmarks/README.md).

## Goals

- Verified completion: no "done" without evidence. False completion counts as a critical defect.
- Benchmark-first: a headless `director run --json` mode for SWE-bench Pro and Terminal-Bench from Phase 1.
- One runtime, many clients: CLI, desktop app (Tauri), always-on-top status island, mobile, benchmark container.
- Local-first: SQLite event journal, your own API keys kept in the OS keychain, telemetry off.

## Stack

Rust + Tokio, SQLite (SQLx, FTS5), Axum local API, Tauri 2 + React + TypeScript + shadcn/ui.

## Documents

| Doc | What it covers |
|---|---|
| [MASTER_REQUIREMENTS](docs/MASTER_REQUIREMENTS.md) | Requirements R-001…R-096 with phase and acceptance test |
| [ARCHITECTURE](docs/ARCHITECTURE.md) | Process model, layers, storage |
| [ARCHITECTURE_DECISIONS](docs/ARCHITECTURE_DECISIONS.md) | ADR-001…ADR-013 |
| [RUNTIME_CONTRACTS](docs/RUNTIME_CONTRACTS.md) | Records, state machine, local API draft |
| [SECURITY_MODEL](docs/SECURITY_MODEL.md) | Trust boundaries, threats, defaults |
| [HARNESS_RESEARCH](docs/HARNESS_RESEARCH.md) | Benchmarks and harness research with sources |
| [EVALUATION_PLAN](docs/EVALUATION_PLAN.md) | Benchmarks, ablations, metrics, phase gates |
| [IMPLEMENTATION_PLAN](docs/IMPLEMENTATION_PLAN.md) | Phases 0–12 and the breakdowns of Phases 1 to 3 |
| [UI_STYLE_PROMPT](docs/design/UI_STYLE_PROMPT.md) | Visual style, tokens, status island |
| [ORCA_UI_REFERENCE](docs/design/ORCA_UI_REFERENCE.md) | UI and interaction inspiration |

## License

Not chosen yet (see ADR-011). Until a license is added, all rights are reserved.
