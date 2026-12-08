# Director — Master Requirements Inventory

Source of truth: the Director master specification (168 sections, delivered 2026-12-08), referred to below as **§N**.
UI source of truth: [`design/UI_STYLE_PROMPT.md`](design/UI_STYLE_PROMPT.md) (spec §2: user-supplied UI is authoritative).

Every requirement maps to: spec section → phase → implementation location → acceptance test → evidence.
Status values: `planned` · `in-progress` · `implemented` · `verified` · `experimental` · `blocked` · `unsupported`.
Implementation locations and evidence are filled in as work lands. Nothing is marked `verified` without an evidence link.

North-star goal (user): Director should top SWE-agent benchmarks (SWE-bench family, Terminal-Bench) — see [EVALUATION_PLAN.md](EVALUATION_PLAN.md).

## Product and UX

| ID | Requirement | Spec | Phase | Acceptance test | Status |
|---|---|---|---|---|---|
| R-001 | Product name is Director; no AURA or prior names | §1 | 0 | review | implemented |
| R-002 | Supplied UI direction is preserved. Orca is UI/interaction inspiration only — no Orca feature-parity obligation (user override of §2 and §5, 2026-12-08; see ADR-002) | §2, §5 | 6 | §161, visual review | planned |
| R-003 | Default experience is a clean conversational workspace; advanced features by progressive disclosure | §2, §81–85 | 6 | §161 | planned |
| R-004 | Status island: always-on-top mini window surfacing permissions, limits, errors, completions across all apps | UI brief | 6 | island state fixtures | planned |
| R-005 | No ASCII art or ASCII effects in UI | UI brief | 6 | visual review | planned |
| R-006 | Every visible setting maps to real behaviour; no decorative settings | §105, §165 | 6+ | settings audit | planned |

## Runtime and kernel

| ID | Requirement | Spec | Phase | Acceptance test | Status |
|---|---|---|---|---|---|
| R-010 | Rust-first core; TypeScript only for frontend | §7–8 | 1 | build audit | planned |
| R-011 | Modular-monolith Cargo workspace with explicit contracts; no empty crates | §9 | 1 | review | planned |
| R-012 | Headless runtime independent of any UI; desktop/CLI/mobile are clients | §10 | 1 | run task with no UI | planned |
| R-013 | Structured concurrency, bounded queues, cancellation, backpressure, leases | §11 | 1–2 | cancellation & load tests | planned |
| R-014 | Measured performance baselines (startup, RAM, tokens per verified task); no invented targets | §11 | 1+ | benchmark report | planned |
| R-015 | Deterministic kernel owns state, permissions, budgets, completion; models only propose | §12, §15 | 1 | §131, §158 | planned |
| R-016 | Versioned typed contracts (Project, Session, Task, GoalContract, …) | §14 | 1 | contract tests | planned |
| R-017 | Authoritative execution state machine; invalid transitions rejected; cancellation without model cooperation | §15 | 1 | state-machine property tests | planned |
| R-018 | Durable event journal: transactional, idempotency keys, sequence numbers, checkpoints | §15, §109 | 1 | crash/restart test §160 | planned |

## Intelligence core

| ID | Requirement | Spec | Phase | Acceptance test | Status |
|---|---|---|---|---|---|
| R-020 | Goal Contract with traceable requirements and acceptance criteria | §16 | 1 | contract fixtures | planned |
| R-021 | Adaptive execution profiles (Direct … Experimental); simplest sufficient profile first | §17 | 5 | ablation | planned |
| R-022 | Verified execution loop with reserved verification budget | §18 | 2 | §130 | planned |
| R-023 | Completion Gate: Verified only with fresh evidence for every mandatory criterion | §19 | 2 | §130, §131 | planned |
| R-024 | Deterministic, model-based and human evaluators; evaluators tested with negative controls | §20–21 | 2 | negative-control suite | planned |
| R-025 | Evidence records bound to evaluated version; stale evidence invalidated | §22, §65 | 2 | §135 | planned |
| R-026 | Root Cause Intelligence: symptom / project cause / harness cause; diagnostic pipeline | §23–25 | 3 | §132 | planned |
| R-027 | Repeated-failure detection and bounded retry policies | §26 | 3 | loop fixtures | planned |
| R-028 | Visual Intelligence loop on the real running app | §27 | 3–6 | §133 | planned |
| R-029 | Context Compiler: ordered, pinned constraints, observation masking, delta context | §28–29 | 4 | §136 | planned |
| R-030 | Compact model-optimized tools with retrieval handles; full logs kept outside context | §30 | 1 | tool contract tests | planned |
| R-031 | Token and budget governor at every level; children cannot exceed parent | §31 | 1 | §158 | planned |
| R-032 | Persistent tiered project memory with provenance and contradiction handling | §32–34 | 4 | §137 | planned |
| R-033 | Project digital twin, updated incrementally | §35 | 4 | twin freshness tests | planned |
| R-034 | Harness-owned Agent Skills library, scopes, precedence | §36 | 4 | import fixtures | planned |
| R-035 | Skills settings, Skill Assistant, automatic Skill Router with progressive disclosure | §37–39 | 4 | §138, §139 | planned |
| R-036 | Skill evaluation and versioned evolution | §40 | 4 | §140 | planned |
| R-037 | Task-level and cross-task harness adaptation within protected boundaries | §41–42 | 5 | ablation | planned |

## Agents, orchestration, RSI, advisor

| ID | Requirement | Spec | Phase | Acceptance test | Status |
|---|---|---|---|---|---|
| R-040 | Native agent runtime using full Intelligence Core (works with Orchestrator and RSI off) | §43 | 1 | §141 | planned |
| R-041 | Read-only Project Advisor with explicit handoff | §44 | 6 | §143 | planned |
| R-042 | Orchestrator as project head; production writes blocked by runtime permissions | §45–46 | 8 | §144 | planned |
| R-043 | RSI goal-oriented improvement with controlled cycle and integrity rules | §47–49 | 11 | §145–147 | planned |
| R-044 | Four operating modes (Orchestrator × RSI) | §50 | 8–11 | mode matrix | planned |
| R-045 | Permission-aware agent message bus; subagents with budgets and leases | §51–52 | 8 | §156 | planned |

## Interoperability

| ID | Requirement | Spec | Phase | Acceptance test | Status |
|---|---|---|---|---|---|
| R-050 | External harness adapters with declared capability contracts: every agent CLI Orca supports, via ACP / native headless JSON / plain headless (ADR-012) | §53–55 | 1 (registry, headless) / 6 (UI, resume) | §141 | in progress |
| R-051 | Subscriptions, BYOK and local inference across providers (Anthropic, OpenAI-compatible presets, Gemini, local); no token extraction or restriction bypass (ADR-008) | §56–57 | 1 (BYOK, local) / 6 | provider tests | in progress |
| R-052 | Universal session import and same-model resume; reconstructed continuation labelled | §58 | 6 | §142 | planned |

## Version control, cloud, devices

| ID | Requirement | Spec | Phase | Acceptance test | Status |
|---|---|---|---|---|---|
| R-060 | Native content-addressed project versioning (BLAKE3, zstd), no Git required | §59–65 | 7 | §148 | planned |
| R-061 | Local-first, BYOC compute/storage/connectivity adapters | §66–67 | 9 | §149 | planned |
| R-062 | Cloud Setup Wizard with live, dated provider catalogue | §68 | 9 | wizard e2e | planned |
| R-063 | Cloud cost governor | §69 | 9 | billing tests | planned |
| R-064 | Reproducible environment recipes | §70 | 9 | recipe tests | planned |
| R-065 | Push to Cloud, sync policies, departure reminders | §71–73 | 9 | §151, §153 | planned |
| R-066 | Phone continuation and Catch Up into original folder | §74–75 | 9 | §150 | planned |
| R-067 | Execution ownership: leases, fencing, three-way merge | §76 | 9 | §152, §154 | planned |
| R-068 | Multi-device pairing and mobile companion | §77–78 | 9 | §154 | planned |
| R-069 | SSH, WSL, self-hosted runtime and relay | §79–80 | 9 | §155 | planned |

## Application features

| ID | Requirement | Spec | Phase | Acceptance test | Status |
|---|---|---|---|---|---|
| R-070 | Project-centric sidebar, conversation workspace, task panel, status area, panes | §81–85 | 6 | §161 | planned |
| R-071 | Terminal engine (PTY/ConPTY, shells, SSH, WSL) | §86 | 10 | terminal suite | planned |
| R-072 | Editor and file management | §87 | 10 | editor suite | planned |
| R-073 | Browser and Design Mode | §88 | 10 | design-mode e2e | planned |
| R-074 | Computer use, mobile emulators | §89–90 | 10 | permission tests | planned |
| R-075 | Projects, multi-repo, Git, hosted source control, diff review | §91–93 | 10 | git suite | planned |
| R-076 | Research engine | §94 | 6 | citation checks | planned |
| R-077 | Bots, automations, connectors, MCP, plugins | §95–99 | 10 | §157 | planned |
| R-078 | Plan Mode, approval inbox, control center, notifications, productivity | §100–106 | 6–10 | inbox e2e | planned |

## Security, reliability, enterprise

| ID | Requirement | Spec | Phase | Acceptance test | Status |
|---|---|---|---|---|---|
| R-080 | Security model per SECURITY_MODEL.md; no self-escalation by agents/skills/plugins/RSI | §107 | 1+ | §159 | planned |
| R-081 | Rust engineering standards (fmt, clippy, typed errors, minimal unsafe) | §108 | 1 | CI | planned |
| R-082 | Runtime reliability (durable queues, recovery, dedupe) | §109 | 1–2 | §160 | planned |
| R-083 | Lightweight behaviour: lazy loading, hibernation, minimal idle cost | §110 | 6+ | perf report | planned |
| R-084 | Managed configuration (MDM) | §111 | 10 | policy tests | planned |
| R-085 | CLI and versioned API sharing the desktop engine | §112 | 1+ | CLI contract tests | planned |

## Evaluation and records

| ID | Requirement | Spec | Phase | Acceptance test | Status |
|---|---|---|---|---|---|
| R-090 | Benchmark & ablation framework (configs A–L) built early | §113–116 | 1 | EVALUATION_PLAN | planned |
| R-091 | Benchmark-runnable headless mode for SWE-bench / Terminal-Bench | user goal, §114 | 1 | sample run | planned |
| R-092 | Complexity admission policy enforced for every intelligence mechanism | §116 | 2+ | ablation report | planned |
| R-093 | Required implementation records kept current | §163 | all | review | in-progress |
| R-094 | Product documentation and installers | §164 | 12 | release checklist | planned |
| R-096 | Orca parity audit and ORCA_PARITY_MATRIX.md (§5, §162) — **dropped** by user decision; Orca used for UI only | §5, §162 | — | — | unsupported |
| R-095 | Non-negotiable rules (§165) enforced in review | §165 | all | review | in-progress |
