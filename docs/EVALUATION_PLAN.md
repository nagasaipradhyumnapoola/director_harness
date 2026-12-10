# Evaluation Plan

Goal: prove that Director makes the **same model** more successful per dollar, and get Director to the top of SWE-agent leaderboards (user's north star). Nothing is claimed without a reproducible run (spec §113–116, §165).

## 1. Target benchmarks

| Benchmark | Role | Why |
|---|---|---|
| SWE-bench Pro (Scale, standardized public set) | headline | still has headroom; ranks harness+model pairs |
| Terminal-Bench (current version, tbench.ai) | headline | terminal tasks; harness-sensitive |
| SWE-bench Verified | regression/sanity | saturated, test-based success inflated — used only to catch regressions |
| SWE-bench Lite / small Verified sample | dev loop | cheap fast iteration |
| DistDebug-Bench | root-cause accuracy | gold root-cause blocks (§24) |
| Director held-out tasks | product behaviour | memory, skills, visual, version restore, sync (§114) |

Before each headline run: re-read the benchmark's current rules (allowed tools, internet, submission format, log requirements).

## 2. Configurations (ablation, spec §113)

| ID | Configuration |
|---|---|
| A | Minimal model + bash loop (mini-SWE-agent style), same model |
| B | Original external harness, same model (e.g. Claude Code, Codex) |
| C | Director kernel + Goal Contract |
| D | C + independent verification / Completion Gate |
| E | D + root-cause diagnosis |
| F | E + context optimization (observation masking) |
| G | F + persistent memory |
| H | G + automatic skills |
| I | H + adaptive profiles |
| J–L | + Orchestrator / RSI / both (product evaluation, not single-issue benchmarks) |

Each step must beat the previous one on **verified success per dollar** with equal model and budget, or it is disabled (complexity admission, §116).

## 3. Metrics (spec §115)

Primary: verified task success · **false completion rate** (critical defect) · cost and tokens per verified task · regression rate.
Secondary: requirement coverage, root-cause accuracy, model calls, latency, human interventions, repeated failures, memory recall, skill activation accuracy, recovery reliability.
Report: repeated trials (≥3 seeds where budget allows), mean ± spread, full cost table. Logs and trajectories kept for every run.

## 4. Integrity rules

- No training or tuning on test instances; dev work on separate splits.
- Gate never reads hidden tests (ADR-007).
- Same model, same budget, same environment across compared configs.
- Publish negative results too.

## 5. Phase gates

| Phase | Exit evidence |
|---|---|
| 1 | Config A and C each run headless on a 25-task SWE-bench Lite/Verified sample with the same model; results + logs stored |
| 2 | D vs C on the same sample; false-completion fixtures (§130–131) pass |
| 3 | E vs D; DistDebug-Bench subset root-cause accuracy |
| 4 | F–H vs E; token per verified task |
| 5 | I vs H; first full SWE-bench Pro / Terminal-Bench run |

## 6. What the user needs to provide

- API keys (BYOK) and a spend cap per run.
- Docker (Docker Desktop on Windows with WSL2, or a Linux box/VM) — SWE-bench and Terminal-Bench run each task in a container.
- Rough cost check before any full run (instances × attempts × average tokens × price) — computed and shown before starting.

## 7. Acceptance tests (spec §130–161) by phase

| Phase | Tests |
|---|---|
| 1 | §158 permissions & budgets, §160 recovery (basic) |
| 2 | §130 verified completion, §131 false success, §134 regression, §135 evidence invalidation |
| 3 | §132 root cause |
| 4 | §136 token efficiency, §137 memory, §138 skills, §139 Skill Assistant, §140 skill evolution |
| 6 | §133 visual, §141 universal agents, §142 session continuation, §143 advisor isolation, §161 interface simplicity |
| 7 | §148 native version control |
| 8 | §144 Orchestrator, §156 parallel development |
| 9 | §149–155 cloud, laptop-off, sync, devices, remote |
| 10 | §157 bots and automation |
| 11 | §145–147 RSI |
| 12 | §159 security (full) |
| 12 | §162 Orca parity: every row of `docs/ORCA_PARITY_MATRIX.md` verified (ADR-027) |
