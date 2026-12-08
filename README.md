# Director

A Rust-first AI coding-agent harness for people who build by describing what they want.

Director runs a deterministic kernel around the model. The model proposes; the kernel decides. Work is only marked done when a Completion Gate has evidence, tied to the exact version it checked, that every acceptance criterion passes.

**Status: Phase 0 (research and design). No application code yet.**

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
| [ARCHITECTURE_DECISIONS](docs/ARCHITECTURE_DECISIONS.md) | ADR-001…ADR-011 |
| [RUNTIME_CONTRACTS](docs/RUNTIME_CONTRACTS.md) | Records, state machine, local API draft |
| [SECURITY_MODEL](docs/SECURITY_MODEL.md) | Trust boundaries, threats, defaults |
| [HARNESS_RESEARCH](docs/HARNESS_RESEARCH.md) | Benchmarks and harness research with sources |
| [EVALUATION_PLAN](docs/EVALUATION_PLAN.md) | Benchmarks, ablations, metrics, phase gates |
| [IMPLEMENTATION_PLAN](docs/IMPLEMENTATION_PLAN.md) | Phases 0–12 and the Phase 1 breakdown |
| [UI_STYLE_PROMPT](docs/design/UI_STYLE_PROMPT.md) | Visual style, tokens, status island |
| [ORCA_UI_REFERENCE](docs/design/ORCA_UI_REFERENCE.md) | UI and interaction inspiration |

## License

Not chosen yet (see ADR-011). Until a license is added, all rights are reserved.
