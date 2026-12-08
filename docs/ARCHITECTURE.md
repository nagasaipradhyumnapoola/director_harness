# Director — Architecture (Phase 0 baseline)

Status: proposed, 2026-12-08. Repository audit: greenfield (no prior code), so nothing to preserve (spec §4).

## 1. Process model

```mermaid
flowchart LR
  subgraph Host["Execution host (laptop, server, VM, container)"]
    RT["director runtime (Rust, Tokio)<br/>kernel · journal · tools · providers"]
    DB[(SQLite + FTS5<br/>.director/)]
    OBJ[(content store<br/>BLAKE3 + zstd)]
    RT --- DB
    RT --- OBJ
  end
  CLI["director CLI<br/>(same binary)"] -->|in-process or local API| RT
  DESK["Desktop app (Tauri 2)<br/>React + shadcn"] -->|local API + event stream| RT
  ISL["Status island window<br/>(Tauri, always-on-top)"] -->|event stream| RT
  MOB["Mobile / web client"] -.->|paired, via relay or VPN| RT
  BENCH["Benchmark container<br/>(SWE-bench / Terminal-Bench)"] -->|director run --json| RT
  RT -->|HTTPS| LLM["Model providers<br/>BYOK · local · subscriptions"]
  RT -->|PTY / ACP / SDK| EXT["External agent CLIs"]
```

- **One runtime, many clients.** The runtime owns all state and work. Desktop, island, CLI, mobile and benchmark harnesses are clients (§10). Closing the window does not stop work.
- **Local API:** Axum over a loopback socket/port with a per-install token; WebSocket/SSE event stream with sequence numbers for replay (§76).
- **Benchmark mode:** `director run` executes one task non-interactively inside a container and exits with a JSON result + evidence bundle. Same kernel, no UI.

## 2. Layers (logical, not services) — spec §13

| Layer | Phase 1 content |
|---|---|
| 1 Clients | CLI only (desktop shell in Phase 6) |
| 2 Project control plane | Project, Session, Task records |
| 3 Deterministic kernel | state machine, event journal, scheduler, tool gateway, permissions, budgets, completion gate (stub until Phase 2) |
| 4 Model abstraction | provider trait; Anthropic + OpenAI-compatible adapters |
| 5 Intelligence | Goal Contract; Direct profile only |
| 6 Environment & tools | read range, search, apply edit, run command, run tests |
| 7 Project intelligence | — (Phase 4) |
| 8 Versioning | simple pre-run checkpoint (Phase 7 for full engine) |
| 9 Infrastructure | local host only |

## 3. Cargo workspace — start small (spec §9: no empty crates)

Phase 1 creates only what has code:

```text
crates/
  director-contracts/   # serde types for §14 contracts, versioned
  director-core/        # kernel: state machine, journal, budgets, permissions, gate
  director-providers/   # model provider trait + adapters per protocol family (ADR-008)
  director-agents/      # external agent CLI registry + ACP/headless adapters (ADR-012)
  director-tools/       # tool gateway + built-in tools, PTY later
  director-cli/         # `director` binary: run, status, doctor, serve (later)
benchmarks/             # SWE-bench / Terminal-Bench adapters + ablation configs
apps/desktop/           # Phase 6 (Tauri + React)
```

New crates are split out only when a boundary carries real code (verification → `director-verification` in Phase 2, etc.).

## 4. Storage layout

Per project (§33): `.director/` with `project.toml`, `director.db` (SQLite, WAL), `objects/` (content-addressed), `evidence/` (raw logs, screenshots). Secrets never here — OS keychain only. `.director/` private state is git-ignored by default.

Global: user data dir holds provider/account config (no secrets), skill library, runtime settings.

## 5. Execution flow (Phase 1–2 slice)

```mermaid
sequenceDiagram
  participant U as User / benchmark
  participant K as Kernel
  participant M as Model
  participant T as Tool gateway
  participant G as Completion Gate
  U->>K: task + objective
  K->>K: compile Goal Contract, checkpoint, budget
  loop until budget or gate accepts
    K->>M: context packet
    M-->>K: proposed action
    K->>K: validate permission + budget
    K->>T: execute
    T-->>K: observation (+ handle to full log)
    K->>K: journal event, update state
    opt verification point
      K->>G: criteria + evidence for version V
      G-->>K: verified / failed / inconclusive
    end
  end
  K-->>U: outcome state + evidence bundle
```

The model proposes; the kernel decides. Cancellation, budget cut-off and the gate work without model cooperation (§15, §19).

## 6. Desktop shell (Phase 6, recorded now so Phase 1 APIs fit)

- Tauri 2 main window: sidebar (projects → agents) · conversation · task panel · bottom-right status.
- Second Tauri window: **status island** — frameless, transparent, always-on-top, non-focusable, click-through when collapsed; subscribes to the runtime event stream for permission/limit/error/done/working events.
- Frontend: React + TypeScript + Tailwind + shadcn/ui; UI rules in `docs/design/`.
