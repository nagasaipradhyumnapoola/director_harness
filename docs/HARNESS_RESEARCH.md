# Harness Research — verification status and decisions

Spec §6 asks: verify every named reference, then make real architecture decisions. This is the Phase 0 pass (2026-12-08). Items marked **unverified** were not found or not confirmed yet; they are not used to justify design until confirmed.

## 1. SWE benchmark landscape (north-star goal)

Snapshot from web search on 2026-12-08. Sources disagree on scope (bash-only vs unrestricted, vendor-reported vs independently run). Re-check official boards before any claim.

| Benchmark | What it measures | Reported top (snapshot) | Notes |
|---|---|---|---|
| SWE-bench Verified | 500 human-validated GitHub issues, Python | ~97% (Vals.ai independent run, Claude Opus 5 + mini-SWE-agent, Sep 2026); bash-only board ~77% | Near saturation; research shows test-based success can be inflated (SWE-ABS, UTBoost) |
| SWE-bench Pro (Scale) | Harder, multi-language, contamination-resistant | Scale standardized public set ~61%; vendor-scaffold numbers 80–90% | Large gap between standardized and vendor-scaffold results — harness matters a lot |
| Terminal-Bench 2.0 | Terminal tasks in containers | ~84.7% (NexAU-AHE + GPT-5.5, per arXiv audit snapshot) | A 2.1 version is referenced; confirm current board at tbench.ai |

**Decision D-01:** Primary targets are **SWE-bench Pro (standardized)** and **Terminal-Bench (current version)**, because both still leave headroom and both rank harness+model pairs. SWE-bench Verified is used as a regression/sanity suite, not the headline. Rationale: Verified is saturated and known to over-credit patches.

**Decision D-02:** Director's runtime must run headless inside benchmark containers from Phase 1 (`director run` non-interactive mode). The Completion Gate must never read hidden benchmark tests; it uses agent-written reproductions and repository tests only.

## 2. Harness engineering

| Reference | Status | What it shows | Decision for Director |
|---|---|---|---|
| Harness² — google-research/harness2 (paper cited as arXiv 2610.14224) | Repo README confirmed; paper not read | Task-level loop: executor → harness editor proposes edits → probes → composer; budget `k` | Model Task-level adaptation (§41) on this loop, **bounded and opt-in**; never on ordinary tasks |
| Meta-Harness (arXiv 2603.28052, Stanford/KRAFTON/MIT) | Confirmed | Coding agent searches harness space using filesystem of prior candidates' code, traces, scores; found env-bootstrap trick on Terminal-Bench 2 | Adopt **environment bootstrap** (snapshot sandbox before loop) as a cheap Phase 1 tool; RSI archive layout follows "candidates as files + traces + scores" |
| AHE (arXiv 2604.25850) | Confirmed via citation | Iterative harness evolution lifted TB2 pass@1 69.7 → 77.0 | Evidence that harness iteration pays off; feeds Phase 5/11 |
| JetBrains "The Complexity Trap" (arXiv 2508.21433) | Confirmed | Observation masking ≈ LLM summarization at ~half cost on SWE-bench Verified; hybrid saves 7–11% more | **Context Compiler default = observation masking**; summarization only in hybrid when budget pressure is measured |
| SWE-agent / mini-SWE-agent | Known, widely used | Minimal bash-only loop is a strong baseline | **Config A baseline** = mini-SWE-agent-style loop in Rust |
| OpenAI Symphony (Apr 2026) | Confirmed (OpenAI blog only) | Issue tracker as control plane; keeps an agent on every open task, restarts stalled ones | Informs Orchestrator event model and bots; no code reuse |
| Anthropic: Building Effective Agents; long-running harness design | Known | Prefer simple composable workflows; evaluator separation | Supports "small deterministic kernel, intelligence on demand" (§12) |

## 3. Verification and diagnosis

| Reference | Status | Decision |
|---|---|---|
| Microsoft AgentRx (arXiv 2602.02475, github.com/microsoft/AgentRx) | Confirmed | Synthesize constraints per step, log violations, LLM judge picks critical failure step + root-cause category. **Adopt this shape for Failure Attribution (§25)**; taxonomy (9 vs 10 categories) to be read from repo |
| HarnessFix (arXiv 2606.06324) | Confirmed | Diagnoses and repairs harness flaws from failed trajectories → harness-level cause (§23 level 3) |
| DistDebug-Bench (arXiv 2611.03523) | Confirmed | 120 distributed-system incidents with gold root-cause blocks → use for root-cause accuracy metric |
| DeskCheck | **Unverified** — no results | Not used |
| VISTA | **Unverified** in this pass | Not used until confirmed |
| SWE-ABS, UTBoost | Confirmed | Test-based success is inflated → Director adds its own reproductions/negative controls (§21) |

## 4. Memory

| Reference | Status | Decision |
|---|---|---|
| MemRSI (listed arXiv 2611.36706, Meta) | Third-party listing only | Not used yet |
| MemEvolve (arXiv 2512.18746) | Citation only | Not used yet |
| SWE-MEM | **Unverified** | Not used |
| Letta / MemGPT, Graphiti, A-MEM | Known projects | Start with SQLite + FTS5 records (§33); add embeddings/graphs only after measured benefit |

## 5. Self-improvement

| Reference | Status | Decision |
|---|---|---|
| Huxley-Gödel Machine (arXiv 2510.21614, ICLR 2026) | Confirmed | Uses clade metaproductivity (descendant performance) rather than an agent's own score → RSI promotion uses **descendant/held-out task performance**, not single-task score |
| Darwin Gödel Machine | Known | Archive of candidates; baseline for RSI design |
| Hyperagents | **Unverified** | Not used |

## 6. Not yet checked (Phase 0 backlog)

Google Antigravity harness, Anthropic Managed Agents, Agentic Harness Engineering (paper), Regularized RSI, AlphaEvolve, ADAS, AFlow, Reflexion, Self-Refine, Voyager, DSPy, GEPA, REM, MemCon, Agent Skills spec details, Claude Code checkpointing doc, restic design doc, ACP/A2A specs. Each gets the §6.7 template (problem, architecture, evaluation, benefit, cost, limits, decision) when its phase starts — not before, per §117 "don't spend development on planning documents".

## Sources

- [Vals.ai SWE-bench](https://www.vals.ai/benchmarks/swebench) · [Steel leaderboard](https://leaderboard.steel.dev/leaderboards/swe-bench-verified/) · [benchleader bash-only](https://www.benchleader.com/benchmarks/swe_bench_verified) · [SWE-ABS](https://arxiv.org/pdf/2603.00520) · [UTBoost](https://arxiv.org/pdf/2506.09289)
- [Scale SWE-bench Pro leaderboard](https://labs.scale.com/leaderboard/swe_bench_pro_public) · [morphllm SWE-bench Pro analysis](https://www.morphllm.com/swe-bench-pro) · [Epoch AI review](https://epoch.ai/benchmarks/swe-bench-pro/review)
- [Terminal-Bench/SWE-bench harness audit](https://arxiv.org/html/2612.00693) · [Keyhole harness benchmarks](https://keyholesoftware.com/ai-harness-benchmarks-task-success-cost-speed-and-reliability-by-agent-harness/)
- [harness2 README](https://raw.githubusercontent.com/google-research/harness2/HEAD/README.md) · [Meta-Harness](https://arxiv.org/pdf/2603.28052) · [AHE](https://arxiv.org/html/2604.25850v2) · [The Complexity Trap](https://arxiv.org/abs/2508.21433)
- [OpenAI Symphony](https://openai.com/index/open-source-codex-orchestration-symphony/)
- [AgentRx blog](https://microsoft.com/en-us/research/blog/systematic-debugging-for-ai-agents-introducing-the-agentrx-framework) · [AgentRx repo](https://github.com/microsoft/AgentRx) · [AgentRx paper](https://www.arxiv.org/pdf/2602.02475) · [HarnessFix](https://arxiv.org/pdf/2606.06324) · [DistDebug-Bench](https://arxiv.org/abs/2611.03523)
- [MemRSI listing](https://github.com/zippeurfou/arxiv_rec_finder/issues/4987) · [Huxley-Gödel Machine](https://arxiv.org/abs/2510.21614v3)
