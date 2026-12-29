# Architecture Decision Records

Format: context → decision → consequences. Status `accepted` unless noted. Date 2026-12-08 unless noted.

## ADR-001 Rust core, Tauri 2 shell, React + shadcn frontend
- **Context:** spec §7–8 mandates Rust-first; UI brief mandates shadcn.
- **Decision:** Rust (Tokio, Axum, SQLx/SQLite, Serde) for runtime and CLI; Tauri 2 for desktop; React + TypeScript + Tailwind + shadcn/ui for UI.
- **Consequences:** one binary for runtime + CLI; webview is the OS system webview (WebView2 on Windows), so the built-in browser feature needs separate evaluation (Chromium via CDP) in its phase.

## ADR-002 Orca is UI inspiration only (overrides spec §2, §5, §162) — superseded by ADR-027
- **Context:** spec asks for full Orca functional parity and forbids copying its interface. User decided: "Orca is only for UI."
- **Decision:** no Orca parity audit or matrix. Orca's layout and interaction conventions guide the UI (`docs/design/ORCA_UI_REFERENCE.md`); Octopus's visual style stays its own. Octopus's feature set is the spec's own §§ list.
- **Consequences:** R-096 dropped; acceptance test §162 removed from scope. Any Orca code reuse must keep MIT notices.

## ADR-003 Benchmark-first headless runtime
- **Context:** north-star goal is to top SWE benchmarks; benchmarks run headless in containers.
- **Decision:** `octopus run` (non-interactive, JSON result, evidence bundle) is a Phase 1 deliverable. Linux x86_64 build is a first-class target even though development is on Windows.
- **Consequences:** CI must build Linux binaries; no Windows-only assumptions in kernel or tools.

## ADR-004 Modular monolith, five crates to start
- **Decision:** `octopus-contracts`, `octopus-core`, `octopus-providers`, `octopus-tools`, `octopus-cli`. Split further only when a boundary has code.
- **Update 2026-12-08:** `octopus-agents` added in Phase 1 for external agent CLIs (ADR-012); it has code from day one.
- **Consequences:** fewer compile units early; clear contract crate shared by all clients.

## ADR-005 SQLite event journal as source of truth
- **Decision:** every state change is an append-only event (run id, sequence, idempotency key) written in the same transaction as the derived state. WAL mode. FTS5 for text search later.
- **Consequences:** crash recovery = replay; clients reconnect by sequence number.

## ADR-006 Context default = observation masking
- **Context:** The Complexity Trap (arXiv 2508.21433): masking old observations matches LLM summarization at about half the cost.
- **Decision:** Context Compiler masks stale tool outputs (keeps handles to full logs); LLM summarization only behind measured need. For models whose thinking goes back to them, see ADR-108.

## ADR-007 Completion Gate never sees hidden tests
- **Decision:** in benchmark mode the gate uses only repository tests, agent-written reproductions and deterministic checks available to a real developer.
- **Consequences:** results stay valid for leaderboard submission.

## ADR-008 Phase 1 model providers: protocol families, not vendors (revised 2026-12-08)
- **Context:** the user wants every provider and agent CLI that Orca supports, not only OpenAI and Claude.
- **Decision:** adapters are written per wire protocol, and vendors are presets on top:
  - Anthropic Messages.
  - OpenAI-compatible Chat Completions. One adapter covers OpenAI, Azure OpenAI, OpenRouter, Groq, DeepSeek, xAI, Mistral, Together, Fireworks, Moonshot/Kimi, Qwen/DashScope, Z.ai/GLM, MiniMax, Cerebras, plus local Ollama, LM Studio, vLLM and llama.cpp.
  - Google Gemini.
  - Bedrock and Vertex come later.
  A model is addressed as `preset/model` (e.g. `openrouter/qwen/qwen3-coder`); a custom base URL works for anything OpenAI-compatible.
- **Consequences:** API keys come from env vars (keychain in Phase 6), never project files. A new vendor is usually one preset row, not new code.

## ADR-012 Universal agents: drive external agent CLIs, verify with Octopus's gate
- **Context:** spec §53–55 (external harness adapters); the user requires the agent CLIs Orca supports (Claude Code, Codex, Gemini, OpenCode, Cursor, Copilot, Grok, Qwen, Kimi, Goose, Aider, Amp, Droid, Kiro, Cline, Crush and others). Moved from Phase 6 to Phase 1.
- **Decision:** a data-driven agent registry (`octopus-agents`). Each entry declares how to detect the CLI and which integration tier it supports:
  1. **ACP** (Agent Client Protocol, JSON-RPC over stdio): one client covers every agent that speaks it.
  2. **Native headless JSON** (e.g. `claude -p --output-format stream-json`, `codex exec --json`): structured events.
  3. **Plain headless**: prompt in, text out.
  Octopus does not trust the external agent's "done". It snapshots the workspace before and after, bumps the workspace version when contents changed, and runs the same Completion Gate on the result.
- **Consequences:** the gate and journal work the same for native and external agents, which also gives evaluation Config B (same model inside its own harness, verified by Octopus). CLI flags drift between releases, so registry entries carry a `verified` flag and `octopus doctor` probes `--help` before use. Logins and subscriptions stay with each CLI; Octopus never reads their tokens (R-051).

## ADR-013 Built-in code review stage
- **Context:** checks prove what they test and nothing more. A change can pass every check and still be wrong in ways a reviewer would catch: missed edge cases, half of the task left undone, a security hole, broken callers. Vibe coders often have no one to review their diffs. The user asked for review in the style of CodeRabbit to be part of the orchestration loop.
- **Decision:** once the acceptance checks pass (or when there are none), a reviewer model reviews the run's diff, the way a review bot reviews a pull request.
  - **Diff.** Taken against the commit the run started from. New files are included. The diff goes through a temporary git index, so the user's staging area is never touched.
  - **Tools.** The reviewer has read-only tools (`read_file`, `list_dir`, `search`) and ends by calling `submit_review` with severity-tagged findings: critical, major, minor or nit.
  - **Repair.** Critical and major findings are blocking. They go back to the agent as a repair round, exactly like failed checks. The agent fixes them or explains in its summary why a finding is wrong. Then the checks and the review run again.
  - **Modes.** `--review off|advisory|blocking`. The default is advisory: findings trigger repairs, but the final state still comes from the checks alone. In blocking mode, an unresolved blocking finding holds the run at PARTIALLY_VERIFIED.
  - **Recording.** Every review is journaled as `review_completed` and charged to the run's budget.
- **Consequences:**
  - The reviewer is an opinion, never evidence. It can only lower the state, never raise it; a run is VERIFIED only by deterministic checks, and the completion gate is unchanged.
  - A review that fails (model error, budget, no submission) is recorded with its error and changes nothing.
  - Review needs git and a reviewer. Native runs reuse `--model`; agent runs pass `--review-model` or `--review-agent`.
  - **Agent reviewers.** `--review-agent codex|claude` runs the CLI headless in its read-only mode (Codex: `--sandbox read-only --ignore-rules`. Claude Code: only `Read,Grep,Glob` via `--tools`, no MCP servers, and none of the repo's own `.claude/` settings or hooks, since the repo under review is untrusted), with the prompt on stdin. The answer ends in a JSON object with `findings`. Octopus diffs the workspace again afterwards: any change voids the review, which is then an error, and blocking mode holds the run. Only CLIs that report their spend can review under `--max-cost-usd`.
  - Under `--max-cost-usd`, the reviewing model must have a price (ADR-037).
  - The bare profile never reviews, so the ablation baseline stays bare.

## ADR-014 Verified execution: evidence bound to contents, baselines, protected evaluators, judged requirements
- **Date:** 2026-12-09. **Context:** spec §18–22 and §119: deliberately incomplete work must never be marked fully verified. Phase 1's gate trusted a version counter that only Octopus's own tools moved, treated a check that passed before the change as proof, and had no answer for requirements no command can test.
- **Decision:**
  - **Contents, not counters.** Evidence records the SHA-256 digest of the workspace (files the ignore rules keep, plus a fixed skip list of caches), the evaluator (method, expected behaviour, command) and the environment (`os-arch`). The kernel measures at bind, around every check run and at finish; any difference moves the version. Evidence counts only while all three still match.
  - **Baseline.** Before any work, every check runs on the untouched workspace. That evidence never counts for the final state. A regression check (`--regression`) that passed there and fails later is a regression. An acceptance check that passed there cannot prove the task: VERIFIED needs at least one passing criterion that failed before (negative control, §20).
  - **Protected evaluators.** `--protect` paths are hashed directly (ignore rules do not apply). The edit tools refuse them; a change by any other route is detected, blocks VERIFIED, and the repair message asks for an exact restore.
  - **Judged requirements.** `--require` criteria are judged after the checks pass by an independent evaluator (model or read-only agent CLI, shared with the reviewer in `judge.rs`). It gets the task, the requirements, a fenced diff and the repository, never the implementer's conversation. One control requirement that is certainly not met is hidden among them, in varied forms; accepting or skipping it voids every verdict. Model verdicts never count as proving: they can hold a run back, not carry it, because text written by the agent can steer any reader.
  - **Verification reserve.** While the agent works, the budget governor holds back what verification needs (about twice the baseline check time; model calls, tokens and a tenth of the cost for a model evaluator), each capped at a quarter of the limit.
- **Consequences:**
  - A run with only `--require` ends at best PARTIALLY_VERIFIED. That is deliberate: give it a `--check` that fails before the change.
  - The digest excludes ignored files (e.g. `node_modules`, build output) and caches; every evidence record says so in its limitations.
  - Codex may still load a project's `.codex/config.toml` when the user has marked the project trusted; no flag turns that off.

## ADR-015 Root-cause diagnosis from observable evidence
- **Date:** 2026-12-09. **Context:** spec §23–26 and §120: diagnose instead of blindly re-prompting, keep the symptom apart from the cause, never present a plausible explanation as a confirmed one, and stop retrying what does not work.
- **Decision:**
  - **Only observable evidence.** The diagnosis reads check output (parsed from the full output into traces before it is cut to fit the evidence record), baselines, the files the run changed and a reproduction. It never uses a model to explain a failure, so an explanation can never be mistaken for evidence, and it costs nothing.
  - **Localization by convergence.** The suspected origin is the innermost project frame outside the tests, ranked by how many failing checks reach it, then by whether a regression's file changed in this run. Callers are reported as where the symptom shows.
  - **Reproduction without evidence.** Failed checks run a second time and the result is not recorded as evidence: a flaky pass must never verify a run. A failure that does not repeat is attributed to the check.
  - **Confidence only from evidence.** Probable from one trace; strongly supported when several checks converge or a reproduced regression is in a changed file; confirmed only when the correction touched the suspected origin and the failing checks passed.
  - **Escalation by signature.** A failure signature (error type, origin file and function, text with numbers masked) is compared across rounds, so a repeat or an oscillation is caught. Once: change approach. Twice: stop with `FinishReason::Stalled` and disclose the blocker; the terminal state still follows the evidence.
  - **Experience.** Every record and its resolution (correction paths, whether it touched the origin, the lesson) is journaled and listed by `octopus failures`. Phase 4 memory will read them.
- **Consequences:**
  - The trace parser covers the common formats; output in other formats falls back to `path:line` mentions and, failing that, to the files the run changed as suspects (unresolved or probable, never more).
  - Reproduction doubles the time of each failed check round. `RunConfig::reproduce` turns it off.
  - A fix away from the suspected origin is accepted (the gate judges the checks, not the diagnosis), but the record keeps the earlier confidence and says the cause may have been worked around.

## ADR-009 Status island is a separate always-on-top Tauri window
- **Decision:** frameless, transparent, non-focusable, click-through when collapsed, docked to top-centre; driven by runtime events.
- **Consequences:** must be tested on Windows, macOS, Linux (X11/Wayland behaviour differs).

## ADR-010 No ASCII art in UI
- **Decision:** user removed ASCII touches entirely. Agent-alive state uses pixel glyphs.

## ADR-011 Licence — **open**
- **Context:** public repository with no licence = all rights reserved by default.
- **Decision:** pending user choice (e.g. MIT, Apache-2.0, or proprietary).

## ADR-016 Deny rules are a guardrail on the agent's commands, not a sandbox
- **Date:** 2026-12-09. **Context:** spec §33: a project policy can forbid commands (`deny_commands`). Five rounds of security review showed that a matcher over command text can be routed around in many small ways (paths, wrappers, option values, stdin, encodings).
- **Decision:**
  - **Match broadly.** A pattern matches any simple command in which its first word is a command word (compared by file name, quotes and escapes dropped) and its other words follow in order. A false refusal is cheap: the agent is told why and does the task another way.
  - **Fail closed on what cannot be read.** While any rule is set, these are refused: expansions (`$`, backticks, `%VAR%`), evaluators (`eval`, `xargs`, `source`, `busybox`, every awk, `cmd`, `Invoke-Expression`), `env` with options, and redirects into a shell or interpreter. A shell or interpreter is allowed only when it is given a script file (or, for Python, `-m module`) with nothing before it except options known to take no value. PowerShell is allowed only as `-File <path>.ps1`.
  - **Say what it is.** The docs, the refusal text and this ADR call it a guardrail. Real enforcement means running the agent where the command cannot reach the network or the credentials. That is the agent sandboxing in spec §107 and the reproducible environments in §70, not more text matching.
- **Consequences:**
  - A script file the agent writes can still run anything. This is the documented limit. The protected policy folder stops the agent from changing the rules themselves.
  - Some ordinary commands are refused while rules are set (`bash -x script.sh`, `node -r ts-node/register x.ts`). Projects that need them can drop the rule or wrap them in a script.
  - External agents run their own commands, so the rule cannot apply to them. `octopus run` warns when both are set.

## ADR-017 Compiled context and a deterministic, measured skill library
- **Date:** 2026-12-10. **Context:** spec §28–29, §32–40, §121: the agent should get the project's rules, memory and skills it needs for the task and no more, and skills should be judged by results. Loading everything is expensive and buries the rules. Letting a model choose context or rate skills makes runs unrepeatable and lets text in a repository steer the agent.
- **Decision:**
  - **Compile, do not dump.** The first message is built from sections in a fixed order. The task, its Goal Contract, policy constraints and pinned memory are never trimmed. Memory, skills, the project summary and places to look have token budgets. What is left out is counted and named, and the native agent can fetch it with `recall`. Output is deterministic, so provider prompt caches stay warm, and each compiled context is journaled with per-section token counts.
  - **Route without a model.** Skills are scored on the task's words against each skill's name, keywords and description, plus the project's language from the digital twin and known failures. A skill for another language is never chosen. One weaker than half of the best match is dropped. Selection is in three stages: an index, the `SKILL.md` body, then files read on demand, limited to the files the package lists.
  - **Repository content is untrusted until the user says otherwise.** Project policies and project skills apply only after `trust`, which is bound to their fingerprint. Before that, a project skill cannot be routed, activated by name, or hide a trusted skill of the same name.
  - **Measure skills by outcomes.** Each run records the skills it used and their versions. `skills stats` compares verified rates with and without a skill, per version, and states that this is observational, not a controlled trial. No skill is promoted because a model says it is better.
  - **The Skill Assistant proposes; the user decides.** It is a separate conversation with its own budget. It reads only the library and sources the user named in the request (using the user's text, not the model's). Every change is confirmed at the terminal, in a prompt that control characters cannot redraw.
- **Consequences:**
  - Measured on fixtures: compiled context is about 10% of loading everything, and routing on 12 tasks has precision and recall of 1.00 (`tests/phase4_measure.rs`). Fixtures are not real projects. The numbers guard against regressions; they are not a benchmark.
  - Word matching misses synonyms the skill does not list ("ship" for "deploy"). Skill authors fix that with keywords. An embedding index can come later behind the same interface, if measurements show it helps.
  - Token counts are estimates (bytes/4), not a tokenizer's counts.
  - Skills settings and the Skill Assistant are CLI commands until the desktop app exists. The assistant has no web research, because Octopus has no web tool yet.

## ADR-018 Private state lives in the user's home, not the repository
- **Date:** 2026-12-10. **Context:** the journal, project memory and the digital twin were in `<repo>/.octopus/`. A security review showed that a cloned repository can ship a `memory.db` whose pinned "user-confirmed" records go into every task's context. An agent steered by injected text can also rewrite the store, or the cached twin, during a run, and the change persists into later runs. Binding trust to an id stored inside the file does not help, because whoever can write the file keeps the id.
- **Decision:**
  - The repository's `.octopus/` holds only shared, trust-gated content: `policies/` and `skills/`, both bound to fingerprints the user confirms (ADR-016, ADR-017).
  - Private state lives in `<Octopus home>/projects/<repo name>-<sha256 of the canonical path, 16 hex>/`. That covers the journal, memory and the twin. `--state-dir` overrides it, but never to a folder inside the repository. With no home directory, Octopus refuses and asks for `OCTOPUS_HOME` or `--state-dir`.
  - `memory import` keeps only statements, as hypotheses with the file as their source, unless `--keep-confirmations` says the file is the user's own export.
- **Consequences:**
  - A planted `<repo>/.octopus/memory.db` or `twin.json` is never read. State from before this change, under `<repo>/.octopus/`, is left where it was and not migrated.
  - The agent's edit tools are confined to the workspace, so they cannot reach the home folder. `run_command` is a guardrail, not a sandbox (ADR-016), so full protection still needs the agent sandbox (spec §107).
  - Team-shared memory goes through `memory export` and `memory import`, where it arrives unconfirmed.

## ADR-019 Execution profiles are versioned data, chosen deterministically and escalated on evidence
- **Date:** 2026-12-10. **Context:** spec §17 and §122 ask for the simplest sufficient scaffolding per task and model, more only when evidence shows it helps, and measurement of which configuration helps which task. Phases 1-4 had a single switch, `full` or `bare`.
- **Decision:**
  - **Profiles as data.** A profile (`direct`, `standard`, `diagnostic`, `high-assurance`, `bare`) is a version and a `Scaffold`. The scaffold is a context level (none, pinned, full), a tool set (full, strict, shell-only) and seven removable elements: context, baseline, reproduce, diagnosis, repairs, review and masking. The runner reads only the scaffold.
  - **Versions.** A scaffold change bumps the version, and stats never merge versions.
  - **Not built yet.** `visual`, `research`, `experimental` and `architectural` wait for the tools they need.
  - **Selection.** The selector is a fixed rule over facts known before the run: whole words of the objective, runnable checks, protected paths, the twin's open failures and the model's tier. In order: sensitive words give `high-assurance`, failure words `diagnostic`, a short checked task with nothing else against it `direct`, and anything else `standard`. It journals its reasons and the task's category (`ProfileSelected`), and it runs even when the user names the profile, so every run has a category.
  - **No model chooses the profile.** A model-chosen profile could not be reproduced or tested, and would cost a call before any work started.
  - **Escalation.** An auto-selected run climbs on failed verification only: `direct` to `standard`, then `standard` to `diagnostic` once a failure survives a repair round. At most two steps, never after the work budget is spent, each journaled as `ProfileEscalated` with its evidence. The new scaffold takes effect at once, and a climb from pinned-only context sends the missing context. The baseline is not re-run. A profile the user named is never changed.
  - **Model tiers.** The tier comes from a table of model families. Small variants are matched first, and unknown models count as light. Light models never start at `direct` and get the strict tool set, where `write_file` only creates files.
  - **Pinned rules.** `direct` and `--without context` keep the user's pinned memory. Only the benchmark baseline drops it.
  - **Explicit review is a floor.** `--review advisory|blocking` is never lowered by the profile, so an auto-selected `direct` still reviews when asked and `blocking` always blocks. Only `--review off` or `--without review` removes the review. Unset, the profile decides. `bare` stays fixed.
  - **`--max-repairs`** replaces the profile's count, except in `bare`.
  - **Evaluation.** `octopus eval` runs each case as a real `octopus run` in a fresh fixture copy with its own state. Benchmarks pin their profiles and never use `auto`.
- **Consequences:**
  - The default changes from `full` to `auto`, so small checked tasks now run leaner: no memory search, skills, baseline or review.
  - The word lists are blunt. A false "sensitive" costs extra verification, and a missed one is caught by escalation only if verification fails. The lists are meant to be tuned from `octopus profiles stats` and `octopus eval` results, not guessed.
  - The selector's 16/16 agreement checks it against cases written with its rules. Evidence that the rules help needs model runs, which are blocked on keys.

## ADR-020 Accounts are files without secrets; keys live in the keychain
- **Date:** 2026-12-10. **Context:** spec §123 asks for several accounts per provider, local models and existing subscriptions. Keys in project files, or in any file, leak through backups, sync folders and repositories.
- **Decision:**
  - An account (`name@preset`) records its default model, base URL, order and paused flag in `<Octopus home>/providers.toml`.
  - Its key goes to the OS keychain under `preset:name`. Environment variables still win, so CI and containers need no keychain. The static benchmark binary is built without the keychain.
  - Agent CLIs are reached through their own logins. Octopus runs a CLI's status command and never reads its token files.
  - Local models are checked against this machine's memory before they are offered.
- **Consequences:** a key typed in the desktop app travels once over the loopback API, which needs the token (ADR-023), into the keychain, and is never returned. Tests inject an in-memory key store and never touch the real keychain.

## ADR-021 Exact continuation or an honest reconstruction, never a silent model swap
- **Date:** 2026-12-10. **Context:** spec §58 and §142. Users want to pick up Claude Code and Codex sessions in Octopus. Replaying a transcript into another model is not the same session, and pretending it is would mislead.
- **Decision:**
  - Sessions are parsed from the harnesses' own files, read-only. Hidden reasoning, encrypted content and credentials are skipped.
  - Exact continuation uses the original CLI's resume with the original model and folder.
  - When any of those is missing, the plan becomes `Reconstructed` with the reason. A reconstructed prompt starts with `[RECONSTRUCTED CONTINUATION]`, keeps the newest turns within a budget, counts what it left out, and runs on a model the user names.
- **Consequences:** the session formats are private and undocumented, so the parsers are pinned by fixture tests and tolerate unknown record kinds.

## ADR-022 The Advisor is read-only and hands work over only by explicit action
- **Date:** 2026-12-10. **Context:** spec §44 and §143. A conversation that can quietly start or redirect work blurs who decided what, and its text is model output that may carry injected instructions.
- **Decision:**
  - The Advisor's tools only read: files, search, memory, recent tasks and an attached conversation. Secrets are hidden. Any other tool is refused and recorded.
  - Its output becomes action only through a handoff the user applies: copy a prompt, save a draft, save a proposal, or send a task to an agent. Sending shows the whole text first.
  - Handoff text with invisible characters is refused, using an allowlist of Unicode categories. The terminal display is sanitized.
  - Over the API, sending also needs `confirm` and the SHA-256 of the exact text shown, so a client cannot run text it did not display.
  - A side agent runs in its own worktree on an `octopus/side-*` branch.
- **Consequences:** proposals sit as files until the user acts on them. The §143 test checks that the repository, the files and the journal are unchanged after an Advisor conversation that tried to write.

## ADR-023 The local API: loopback, a per-install token, a Host check, cursors
- **Date:** 2026-12-10. **Context:** the desktop app and the island need a live view of runs. A local HTTP server is reachable by any web page the user opens, through DNS rebinding or plain cross-origin requests.
- **Decision:**
  - `bind` refuses any non-loopback address.
  - Every route but `health` needs a 256-bit token from `<home>/server/token`, readable only by the user on Unix and compared in constant time. Browsers cannot set headers on a WebSocket, so the stream takes the token as a subprotocol, `octopus-token.<token>`, next to `octopus.v1`.
  - The `Host` header must be the loopback address and port; anything else gets 421.
  - CORS allows only the Tauri origins and the app's dev server. `server.json` names the port and pid, never the token.
  - Events are streamed from the append-only journal, with its rowid as the cursor. A client resumes by sending its last cursor back.
  - Runs started through the API are child `octopus run` processes with logs in the project's state. They can be listed and cancelled. Cancelling kills the process, and the journal keeps the state the run had reached.
- **Consequences:** any process running as the user can read the token, which is the same trust as the user's own files. The stream polls the journal every 400 ms rather than subscribing, so runs in other processes, such as the CLI, show up too.

## ADR-024 The desktop app embeds the API; the island is its own window
- **Date:** 2026-12-10. **Context:** spec §81-84 and ADR-009. The app must not depend on a separately started server, and the island must float above other apps.
- **Decision:**
  - The Tauri shell starts the API in-process on a free loopback port and gives the UI its address and token through one command. The UI talks only to the API, and Tauri capabilities stay at the core defaults.
  - The CSP allows connections only to self, IPC and loopback.
  - The island is a second window: frameless, transparent, always on top, outside the taskbar and never focused. It sizes and centres itself through one command.
  - The island setting (always, when needed, off) is shared between the windows through localStorage.
  - The Tauri crate is its own Cargo workspace, so the CLI and benchmark builds need no webview toolchain. CI builds it on Windows, where WebView2 is present.
- **Consequences:**
  - Pure UI logic (tones, event lines, the island's shape) is unit-tested in TypeScript. The windows themselves are checked by hand.
  - Permission prompts inside the chat, and plan, ask and build modes, wait for the runtime to expose approvals over the API.

## ADR-025 Native version control lives in Octopus's state, keyed and content-bound
- **Date:** 2026-12-10. **Context:** spec Part IX and §124. Many projects have no Git, and agents, terminals, editors and the user all change files. Restores must never lose work, and "verified" must mean these exact bytes.
- **Decision:**
  - A new crate, `octopus-vcs`, with no dependency on Git. Objects (blob, tree, version) are named by BLAKE3 keyed with a random per-project key, compressed with zstd, written by temp file and rename, and rehashed on every read.
  - The store is in `<home>/projects/<id>/vcs/`, next to the journal (ADR-018), not in the repository. Nothing is written into the project except the user's own files.
  - A version records `content_digest`, the same SHA-256 workspace digest that run evidence uses. `RunFinished` records the digest the run ended on. A version's verification state is looked up by digest and never inherited from a parent.
  - Octopus's databases are captured with `VACUUM INTO` on a read-only connection, so a checkpoint is consistent while a run is writing. Sidecar files (`-wal`, `-shm`, `-journal`) are skipped.
  - Restore, switch and merge take a recovery checkpoint of unsaved work first. A restore creates a new version that names the one it came from, so history only grows.
  - Merge is line-level three-way, with Git-style markers so editors highlight them. Touching changes count as conflicts rather than being guessed at.
  - Refs are one JSON file written atomically under a lock file with a stale-lock timeout. An append-only `versions.log` keeps every version findable even when no branch reaches it.
- **Consequences:**
  - A project can use Git and Octopus versions side by side; they do not see each other.
  - A copy of the store is useless without the key in `project.json`, which bundles carry; importing into another project is refused.
  - Status is a scan, not a watcher. The index keeps it to a stat per unchanged file.

## ADR-026 The Orchestrator manages work through a board and never holds a write path
- **Date:** 2026-12-10. **Context:** spec §45, §46, §51, §52, §125. An optional head agent should plan, delegate and supervise many workers. The project must change only through verified, integrated work, and polling agents through a model wastes tokens.
- **Decision:**
  - A new crate, `octopus-orchestrator`, with an SQLite board in the project's private state. Scheduling, leases, retries, dependency blocking, deadlock and crash recovery are deterministic code. The Orchestrator's model is called only for events that need judgement, with a token and invocation budget.
  - The Orchestrator's tools read the project and manage the board. It has no write, edit or shell tool; any other tool name is refused and logged.
  - The checks of work it plans are an allowlist set by the user, matched word for word. A token filter cannot keep a shell command inside a folder, so nothing the Orchestrator writes is ever run as a command. Path guards on objectives and on checks of delegated work stay as an extra layer.
  - Each worker is a native run in a copy of the project materialised from a native version (ADR-025), with the message bus and delegation as host tools of its run.
  - Integration is two-phase. The merge is planned three ways and its result is checked in a staging copy. It is then applied as a merge version, and refused if the project moved since the plan.
- **Consequences:**
  - The project only ever changes by merge versions created by a worker, or by the user.
  - Worker copies isolate changes, not processes. Commands a worker runs have the user's permissions, as `octopus run` does. An OS sandbox is later work.
  - Users must allow the checks an Orchestrator may use (`octopus orchestrate set --allow-check`). Integration checks count as allowed.

## ADR-027 Full Orca functional parity (supersedes ADR-002)
- **Context:** on 2026-12-10 the user asked for every Orca feature to be present in Octopus, reversing the 2026-12-08 decision that Orca was UI inspiration only. Spec §5 and §162 apply again.
- **Decision:**
  - `docs/ORCA_PARITY_MATRIX.md` accounts for every page of Orca's public documentation (v1.4.304): what Octopus has, what is missing, the phase that builds it and its acceptance test.
  - Orca stays the functional reference, not the visual one. Octopus keeps its own UI brief and does not copy Orca's interface, names or code; any reused code keeps its MIT notice.
  - Where Orca relies on its own hosted services (Orca Cloud VMs, Orca Relay, push), Octopus builds an equivalent the user runs or owns: BYOC compute, a self-hostable relay, push through the user's relay.
  - Rows are assigned to phases: remote, cloud, SSH, WSL, pairing, relay, the mobile web client and the agent catalogue in Phase 9; terminal, editor, browser, Design Mode, Git, worktrees, bots, connectors, automations, MCP and plugins in Phase 10; installers, managed configuration and localization in Phase 12.
- **Consequences:** R-096 and §162 are back in scope. The matrix is updated as rows close, and §162's final pass verifies every row.

## ADR-028 The cloud is sealed storage the user owns; devices keep their own judgement
- **Date:** 2026-12-11. **Context:** spec §66 to §76. A project must outlive the laptop without a service run by Octopus, without a storage or relay operator reading it, and without one device being able to take over another.
- **Decision:**
  - A new crate, `octopus-cloud`. Everything goes through one object-store interface with conditional writes, with three adapters: a folder, S3-compatible storage and a self-hostable relay. Compute is separate: a runtime is another device that takes jobs from the same storage.
  - Every value is sealed on the device (AES-256-GCM, key derived from the project key, storage key as associated data). Storage sees names, sizes and times, not contents.
  - The cloud head moves only by compare-and-swap after every object it needs is present. Jobs are created once under an id the client chose. A lease carries a fencing token, and a push for a job needs the current one.
  - A device remembers the newest head it saw and refuses an older or different one at that position.
  - Sync is manual. `octopus run` and closing upload nothing.
  - Holding the project key means a device can read and write the project. It does not mean other devices obey it. On Catch Up: settings from another device are kept apart, never applied; memory arrives unpinned, unconfirmed and unverified; timestamps ahead of this clock count as now; trees cannot hold `.git`, `.octopus` or links out of the folder. A runtime runs only checks its owner allowed, word for word.
- **Consequences:**
  - A memory statement confirmed on one laptop has to be confirmed again on another.
  - Revoking a device stops its token, not its knowledge of the key. A new key needs a new cloud project.
  - The web client is code served by the relay and holds the key in the browser, so the relay must be one the user runs or trusts, over https.
  - Folders kept in step by Dropbox, OneDrive, iCloud or Syncthing do not keep conditional writes and must not be used as storage.
  - A relay keeps no per-device quota.

## ADR-029 Machines are reached with the user's own tools, and money is spent only at an accepted price
- **Date:** 2026-12-16. **Context:** spec §67 to §73, §79, §80. The project has to run on other machines, some of which Octopus creates in the user's cloud account and which cost money until they are deleted.
- **Decision:**
  - SSH hosts are reached with the system's `ssh`, and WSL with `wsl.exe`. The user's keys, agent, configuration and host-key checks apply; Octopus implements none of them.
  - A host gets only the environment variables the user names. Text from a host or provider is untrusted and is cleaned before it reaches a terminal.
  - Creating a machine needs the price the user accepted. The offer is read again first, and nothing is created when the price rose.
  - A machine is recorded before it is requested. When the provider's answer is missing or a server error, the record stays, because the machine may exist and cost money. Deleting needs the machine's name.
  - Provider tokens stay in the environment or the OS keychain of the device, and are never sent to a machine.
  - Push checks every version it would upload for secret-looking files, not only the newest one. `--without-history` publishes the project as it is and leaves the versions in between on the device.
  - The local API runs fixed `octopus` subcommands. The rules for uploading, secrets and spending therefore exist once, in the CLI.
  - Sync on an interval is opt-in per project and runs only while the app or `octopus serve` runs. It never forces a push and never runs Catch Up.
- **Consequences:**
  - A host key must be accepted once in a terminal before Octopus can connect.
  - Costs shown are estimates from hourly prices. The provider's bill is what counts, and a machine that is switched off is still charged.
  - Secret-looking files are recognised by their names. A secret inside an ordinary source file is not noticed.
  - Closing the window asks about unsynced work; closing it a second time always quits.

## ADR-030 A terminal belongs to the server, and one client at a time uses it
- **Date:** 2026-12-16. **Context:** spec §86, parity rows O-A01, O-C01, O-I03. Most agent CLIs Orca supports run only in their own interface, and a terminal has to outlive the view that shows it.
- **Decision:**
  - A new crate, `octopus-terminal`, runs a program in a PTY (ConPTY on Windows) through `portable-pty`. It keeps the newest 2 MiB of output with the position of every byte, so a client that returns asks for what came after the last byte it saw.
  - Attaching takes the terminal over from the client before. Programs ask the terminal questions, and two clients answering would type the second answer into the program. For the same reason a client answers nothing while old output is drawn again.
  - Terminals on the user's machines run `octopus host shell` in a local terminal, so the rules for SSH and WSL exist once.
  - An agent gets its first prompt as an argument where it takes one, and otherwise typed on its input line without Enter: the program may be showing a question, such as whether to trust the folder. Control characters are removed. A prompt is never put on the command line of a batch file, where cmd.exe would read it as commands.
- **Consequences:**
  - Terminals end when Octopus quits, the remote ones too. Closing the window says so when an agent is still open.
  - A program may wait for an answer that the terminal gave while nobody was attached, and that was lost.

## ADR-031 A project's secrets are handed out where the user starts something
- **Date:** 2026-12-16. **Context:** parity row O-B06, spec §70 and the security section (scoped secrets, least privilege, no secrets in snapshots or exports).
- **Decision:**
  - A secret is an environment variable whose value is in the OS keychain. The project's state folder has only its name, in `secrets.json`. That file is in no checkpoint and no sync: another device or an imported bundle cannot decide what is handed out here.
  - Shells opened in the app and `octopus secrets run -- <command>` get all of them. An agent in a terminal gets only those marked for agents, because it may send what it reads to its model's provider.
  - The API and the CLI never return a value. A secret whose value is missing stops the start and is named.
- **Consequences:**
  - Unattended runs, the Orchestrator's workers and terminals on other machines got none at first. ADR-038 gives each its own consent.
  - The keychain protects values at rest. A program that runs as the user, an agent with a shell included, can ask the keychain or `octopus secrets run` for them.
  - Windows keeps at most 2560 bytes for each entry, so a long private key does not fit and is refused.

## ADR-032 An environment recipe describes a machine; it does not run by itself
- **Date:** 2026-12-16. **Context:** spec §70 (R-064): recipes, and a check of compatibility before work moves between hosts.
- **Decision:**
  - A project's recipe is `.octopus/environment.toml`: system, processor, size, GPU, tools with versions, variables, names of secrets, ports, and the commands that set up and start the project.
  - The file comes with the repository, so it is not trusted. Checking it asks only a fixed list of known tools for their version; any other name is only looked up on PATH. Its commands and variables run after the user has seen them, each time, with no remembered consent.
  - `octopus host deploy` refuses a machine whose system, processor, size or GPU does not fit, before anything is sent. Missing tools are reported and do not stop it, since setup may install them. `--any-machine` goes on regardless.
  - The recipe is exported as a Dockerfile, a `devcontainer.json` or cloud-init user data. Octopus does not build or run containers itself.
  - The app's Environment view shows the recipe, checks it against this computer and each machine, and shows the exports. Its setup runs in a terminal, so each command and its output are seen. The app first lists the commands, variables and secrets. The terminal runs `octopus environment setup --expect <digest>`, which refuses a recipe that changed after the user saw it. On a machine, setup is offered only where the project was deployed.
- **Consequences:**
  - What a machine does not say (memory and disk of this computer, for one) is not judged.
  - Setup gets no secret because the recipe names it: the user names each one with `--secret`, also with `--yes`. The output says which were asked for and not given. Setup on another machine gets only those that may leave this computer (ADR-038).
  - Cloud-init holds only packages: the project is not on a machine when it first starts.

## ADR-033 A worker on another machine asks this one for everything
- **Date:** 2026-12-16. **Context:** spec §52 and §155, parity row O-G02: the Orchestrator's workers should run on the user's SSH and WSL machines too. The runtime of ADR-028 takes jobs from shared storage and needs a model key on the machine.
- **Decision:**
  - The Orchestrator starts `octopus worker` on the machine over the connection it already has, and talks to it on its standard streams. No cloud storage, port or running service is involved; only `octopus host install`.
  - The machine gets the work item and the project's files, in a version store made for this one worker with its own key. It gets no model key and nothing of the project's history.
  - The worker asks this computer for each model answer and each use of the message bus. So calls are counted, output is capped and messages are judged here.
  - Work returns only when the worker verified it, as objects checked against their ids. It is then integrated like any other: the checks run again here, on the merged result.
  - The user chooses the machines (`--machine`, or in the app). The Orchestrator's model cannot. The least busy place gets the next worker. A machine that cannot be reached, lacks Octopus or lacks the project's tools is passed over, and the board says why.
  - When the connection ends the worker stops and its folder is removed.
- **Consequences:**
  - Checks must run on both systems. One that only works on Linux fails at integration on Windows.
  - This computer must stay on. Work that should go on without it is what Push to Cloud and the runtime are for.
  - The worker's own journal goes with its folder; the board keeps its summary.

## ADR-034 Forecasts come from records and say what they leave out
- **Date:** 2026-12-16. **Context:** spec §69 (R-063) asks for spending forecasts, and for estimates to be told apart from limits and bills.
- **Decision:**
  - `octopus costs`, and the Cloud view, show the calendar month in UTC over all projects: so far, and by its end. Only records on this computer are read. No provider is asked and no token is needed.
  - A machine is projected from the price the user accepted: started hours, up to the monthly price, if it is kept to the end of the month.
  - Model spending is projected from its pace over the last 28 days, averaged over at least 7, and only once 3 days have a known cost. Before that the answer is that it is too early to tell.
  - A run without a known cost is counted as unknown, never as free. A total with an unknown part is given as "at least" that much. Currencies are not added together.
  - A run that two copies of a project both recorded, or that ended twice because it was taken up again, counts once.
- **Consequences:**
  - A forecast stops nothing. Limits are `--max-cost-usd` and a runtime's daily budget.
  - What the Advisor, the Orchestrator and its workers spend was left out at first. ADR-037 adds it.
  - A machine deleted at the provider's own site goes on counting until it is deleted in Octopus too.

## ADR-035 A machine's scheduled shutdown is its deletion, done from here
- **Date:** 2026-12-16. **Context:** spec §69 asks for scheduled shutdown. At both providers a machine that is switched off is still charged, and a machine cannot delete itself, because the provider's token never leaves this computer (ADR-029).
- **Decision:**
  - The user gives a machine a time to be deleted at: when creating it, with `octopus machine schedule`, or in the Cloud view. Until then the time can be moved or cleared.
  - `octopus serve`, which the app runs, looks every half minute, and first at what came due while it did not run. `octopus machine due` does the same once, for a scheduler.
  - The machine is looked at before it is deleted. It is kept when a runtime's task, an Orchestrator's worker or a terminal from elsewhere is running there, when a project's copy has changes or versions the cloud does not have, and when any of this cannot be found out. The reason is on its record and in the app, and it is looked at again every ten minutes. `--even-with-work` deletes it regardless.
  - It is looked at through the address and key it was created with, not through the list of hosts, where the same name may by now be another machine. It is deleted by its label, as always.
  - Deleting also revokes the machine's relay tokens where the admin token is at hand, and otherwise says which still work.
  - `machines.json` and `hosts.json` are changed under a file lock, from what they hold at that moment. Creating a machine takes minutes, and writing back what it read before would bring a machine deleted meanwhile back onto the list.
- **Consequences:**
  - If this computer is off at that time, the machine stays and is charged until Octopus runs again.
  - A program started by hand in the background there, and files outside the projects, are not noticed and go with the machine.
  - A machine that is kept goes on costing money. The forecast then counts it to the end of the month.

## ADR-036 Sync after verified work sends the version that verified
- **Date:** 2026-12-16. **Context:** spec §72 lists "after successful verification" among the times a project may be uploaded. An interval push saves the folder as it is at that moment, which may be half an edit. That is the opposite of what this setting is for.
- **Decision:**
  - The setting is `octopus cloud sync verified`, or "When work verifies" in the Cloud view. It replaces an interval rather than joining it, since an interval would send unverified work too. Manual stays the default.
  - What is sent is one recorded version: the one a run left when it ended VERIFIED, and only if its files have the digest the checks passed on; or the one that holds the Orchestrator's integrated work, when checks passed on the merged result. Edits made since stay here.
  - The process that did the work pushes it, so it works from a terminal without the app. The work stands whether or not the push does.
  - The version is noted in `cloud/verified.json` before the push starts. If it does not arrive, the app or `octopus serve` sends that same version again every ten minutes, and `octopus cloud push --verified` does so by hand. Versions that verified while sync was manual are never sent unasked.
  - A push is refused as always when a file looks like a secret or the cloud has work this copy lacks. The app shows the reason.
  - A runtime passes `--no-sync` to the runs it starts: it publishes their result itself, fenced by its lease, and a push from inside the run would go around that.
- **Consequences:**
  - The versions before the verified one go with it, as with any push: history has no gaps. An unverified version can therefore be in the cloud's history, but this setting never makes it the cloud's current one.
  - A run takes as long as its push. Ctrl-C ends the push, not the work.
  - After a switch to other work, the verified version is no longer sent, so the cloud does not follow the work that was left.

## ADR-037 Every model call is counted, at prices the user gives
- **Date:** 2026-12-16. **Context:** ADR-034 counted runs only. The Advisor, the Orchestrator, its workers and the skill assistant call models too, and left no cost. A runtime's daily spending limit had a worse gap: a run on a model without a price reports no cost, so the limit was never reached.
- **Decision:**
  - Octopus still ships no prices: a stale table would give wrong amounts with confidence. The user says once what a model costs, with `octopus providers price` or in the Cloud view. It is kept in `prices.json` in Octopus's home, per `preset/model`, for every account.
  - Every place uses that price: runs without price flags, `--max-cost-usd`, a second model as the reviewer, and runtimes.
  - Each model call outside a run is recorded when its answer arrives: time, caller, model, tokens, and cost if the model has a price. It is one line in `spending/<month>.jsonl` in the project's state. No prompt or answer is in it. If it cannot be written, Octopus warns and the call goes on.
  - Workers on other machines ask this computer for each answer (ADR-033), so their calls are recorded here as well.
  - A cost that was recorded stays. A run or call without one gets its cost from the price the model has now, when costs are shown. Price 0 means it is known to cost nothing. A call whose provider did not say how many tokens it used stays unknown.
  - `spending` is no part of a version and is not synced. A restore does not undo what was spent, and no copy counts it twice.
  - A runtime with `--max-usd-per-day` needs the price of its model and does not start without it. `octopus host deploy` sends the price along. A job that names another model is refused unless the runtime knows that price. A run that is stopped before its result counts with the calls it had reported.
- **Consequences:**
  - A call that fails or is cut off midway is not counted, though the provider may charge for it.
  - What the Advisor and the Orchestrator used before this is missing, and `octopus costs` says so.
  - Costs are estimates: no discounts, taxes, or extra charges such as writing to a provider's cache.
  - A runtime deployed earlier with a daily limit and no price does not start again after an update until it is deployed with one.

## ADR-038 In work nobody watches, only the checks get secrets
- **Date:** 2026-12-16. **Context:** ADR-031 left out unattended runs, the Orchestrator's workers and other machines. A project whose tests need a database or a test account could not be verified there.
- **Decision:**
  - Each secret says who gets it besides the user's shells here: `agents` (in terminals), `checks` (the commands that check work) and `machines` (the same on the user's other machines). All are off until the user sets them, with `octopus secrets set` or `allow`, or in the app. The old list still reads, with both new marks off.
  - The checks get secrets because the user allowed those commands word for word. The model's own commands and external agents in a run never do. The agent is told the names, so that it does not hunt for the reason its own try fails.
  - The values are taken out of a check's output before anything else sees it: the evidence, the traces, the model, the Orchestrator's board and the result of a job. Hidden are the value as it is, as JSON, percent-encoded, the password inside an address, and each longer line of a value of several lines. A value under four characters is refused for checks.
  - `OCTOPUS_SECRET_<NAME>` in the environment wins over the keychain, as with model keys, and gives the checks a secret where there is no keychain. Agents and terminals are started without these variables.
  - `octopus host deploy` writes the secrets marked for checks and machines to the runtime's environment file, which only its user can read. It names what it sent and what stayed here. The Orchestrator sends them to a worker over the connection. A terminal or recipe setup on a machine reads them from a file that arrives on standard input and is deleted before the program starts. They are in no command line.
  - A secret without a value stops a run before any model is asked, and a deployment before the machine is touched.
- **Consequences:**
  - A check runs code the model wrote. That code can use the secret, send it away or store it in some other form, and nothing here prevents that. A secret for checks should be a test account, not the real one.
  - Only the forms above are hidden. A value in base64 or cut into pieces is not.
  - A changed or removed secret stays on a machine until the project is deployed there again or undeployed. Octopus says so when the secret changes.
  - With the Orchestrator, a check on another machine fails if it needs a secret that may not leave this computer.

## ADR-039 Sync when an agent finishes, after enough changes, and before a handoff

- **Date:** 2026-12-18. **Context:** spec §72 asks for sync after agent completion, after significant changes and before an authorized handoff, besides manual, intervals and verified work (ADR-036).
- **Decision:**
  - `octopus cloud sync done` sends the version a run leaves when it ends, verified or not, but never one the user stopped. The record of what is to be sent says whether it verified. A project in verified mode never sends one that did not verify.
  - The desktop app also sends, in done mode, after an agent's terminal ends, with the agent's title in the message.
  - `octopus cloud sync changes --files N --quiet-minutes M` sends once at least N files differ from what the cloud has and none of them changed in the last M minutes, so work is not sent halfway through an edit. `octopus cloud push --significant` does the check and says why it waits; the app runs it while no run is working.
  - Handing work to the cloud tells the user when this copy has work the cloud does not. `octopus cloud handoff push` makes every handoff send that work first; `cloud queue --push` does it once and `--as-is` skips it once.
- **Consequences:**
  - Done mode can send work that is wrong. Its message says it is the version the agent left, so it is not mistaken for verified work.
  - The count of changed files is a proxy for significance; one large edit of one file waits for others or for a manual push.

## ADR-040 The API can run at login, and the app uses one that runs

- **Date:** 2026-12-18. **Context:** parity rows O-I03 and O-I04: terminals and work should go on after the desktop app is closed, and Octopus should run as a service.
- **Decision:**
  - `octopus service install` writes what starts `octopus serve --port 0` at login: a script in the user's Startup folder on Windows, a systemd user unit (or an XDG autostart entry without systemd) on Linux, a LaunchAgent on macOS. None needs administrator rights. It starts the API at once too.
  - The desktop app first looks for a running API for its home and uses it, instead of its own. One that runs is recognised by a challenge: the app sends `/health` a random nonce, and only a holder of the per-install token can answer with its HMAC of that nonce. The token is never sent to find out, and an answer seen before is no answer to a new nonce, so a program that took the port of one that ended cannot pass for it by replaying.
  - `octopus service uninstall` removes the entry and stops the API, but only one this program started: the app's own server is left alone.
- **Consequences:**
  - Terminals opened through a service API outlive the app; closing the app no longer ends them. Quitting them is the user's, in the Resources dialog or the terminal itself.
  - Anyone who can reach the loopback port can learn that an Octopus API runs there, and get HMACs of nonces they choose. They do not help to learn the token.

## ADR-041 A secret can name where it is kept: 1Password or AWS Secrets Manager

- **Date:** 2026-12-18. **Context:** parity row O-B06: environment variables from AWS Secrets Manager and 1Password, besides the OS keychain.
- **Decision:**
  - `octopus secrets set NAME --reference op://vault/item/field` or `aws-sm://secret-id[#key]` keeps only the reference, in the same list as the other secrets. A value it had in the keychain is deleted. Who gets it is marked as for any other.
  - The value is fetched each time something starts, with the user's own `op read` or `aws secretsmanager get-secret-value`, signed in as they are. `OCTOPUS_OP_CLI` and `OCTOPUS_AWS_CLI` name another program. `OCTOPUS_SECRET_<NAME>` still wins.
  - A reference is checked before it is kept: only those two forms, one line, and an AWS id that cannot be read as an option. It goes to the tool as one argument, never through a shell.
  - A reference that cannot be read stops what would start, with the tool's own message, as a missing keychain value does.
- **Consequences:**
  - Work that starts in the night needs the tool to be signed in then; 1Password's desktop sign-in may have locked. `OCTOPUS_SECRET_<NAME>` or a service account is the way there.
  - The reference names the vault and item. It is shown in `secrets list`, which is not a secret.

## ADR-042 A phone looks at files and changes from what a push leaves for it

- **Date:** 2026-12-22. **Context:** parity row O-I07: files and diffs in the mobile web client. The version store's objects are compressed with zstd, which a browser cannot read, and the relay only stores sealed objects.
- **Decision:**
  - Each push also writes, sealed with the project key like every object, an index of the pushed version and of its first parent (`b/<version>`: paths, sizes, SHA-256, parents, description) and a plain copy of each new text file up to 512 KB (`t/<blob>`), at most 64 MB of copies per push.
  - The phone lists and filters the files of the cloud version, opens a text file, and shows a task's changes against the version before it, with a line diff computed on the phone. Every copy is checked against the SHA-256 in the index before it is shown.
  - This is best effort: a push that cannot write it still succeeds and reports `browsable: false`; the phone says the files were not sent. A device writes these keys only once, like objects.
- **Consequences:**
  - Small text files are stored twice in the cloud; binary and large files are listed but not copied.
  - A paired device holds the project key and could write a misleading index first. Paired devices are the user's own; the SHA-256 check guards against the relay, not against them.
  - The terminal on a phone needs a live connection the relay does not give; it is not part of this.

## ADR-043 Workspaces as git worktrees, set up from a file the user trusts

- **Date:** 2026-12-22. **Context:** parity rows O-B01 to O-B03: one git worktree per task, copied ignored files and shared folders, setup and archive scripts.
- **Decision:**
  - `octopus workspace new NAME [--from REF]` adds a git worktree on a new branch (`octopus/NAME`, or `branch_prefix`) in Octopus's home, apart from the project. `list` and `remove` go with it; `remove` deletes the branch only when git says it is merged, so unmerged work stays on its branch.
  - `.octopus/workspace.toml` names `copy` (ignored files such as `.env`, also read from `.worktreeinclude`), `share` (folders such as `node_modules`, linked, as junctions on Windows) and `setup` and `archive` commands.
  - The commands are the project's code. They run only after `octopus workspace trust --yes`, which records the file's SHA-256 in Octopus's home; a changed file is not trusted until trusted again. A cloned repository runs nothing by being opened.
  - Shared links are removed, link only, before git deletes a workspace: deleting through one would empty the main checkout's folder.
  - Paths in the file stay inside the project; links inside a copied folder are not followed.
- **Consequences:** native copies stay what workers use (Phase 8); worktrees are for the user's and external agents' parallel tasks. The app view and terminal defaults come later.

## ADR-044 Agent accounts are config folders; permission defaults per agent

- **Date:** 2026-12-22. **Context:** parity rows O-A03 (permission default per agent) and O-A05 (switching Claude Code and Codex accounts without signing in again).
- **Decision:**
  - `octopus agents set ID [--permissions edits|full] [--account NAME|default]` writes `agents.toml` in Octopus's home. `octopus run --agent ID` uses that mode unless `--agent-permissions` says otherwise.
  - An account is a folder in Octopus's home passed with the CLI's own documented variable: `CLAUDE_CONFIG_DIR` for Claude Code, `CODEX_HOME` for Codex. `octopus agents login ID --account NAME` makes it (readable by the user only) and starts the CLI there so the user signs in with the CLI itself. Octopus never opens what the CLI keeps in it.
  - Runs (headless and ACP) and agent terminals in the app get the chosen account's folder. An account that is chosen but not set up stops the launch rather than running as the default account.
  - Agents without a documented folder variable have no accounts. Antigravity is one, so O-A06 stays open.
- **Consequences:** two accounts can run side by side; switching is choosing a folder for the next launch. Agent terminals in the app do not yet start with the permission mode, since the registry has no interface flags for it.

## ADR-045 MCP servers are added once, for every agent

- **Date:** 2026-12-22. **Context:** parity row O-A13: one list of MCP servers per host, shared by every agent.
- **Decision:**
  - `octopus mcp add NAME -- COMMAND ARGS` or `--url https://...` writes `mcp.toml` in Octopus's home; `list` and `remove` go with it. A URL is https, or http on this computer.
  - A server's environment is given by name (`--env GITHUB_TOKEN`). Values are never written down: ACP sessions get them from Octopus's environment over the agent's pipe; Claude Code gets a temporary `--mcp-config` file naming `${VAR}`, which it expands itself, removed when the run ends.
  - Runs started with `--agent` give the servers to ACP agents in `session/new` and to Claude Code headless. A review (read-only) run gets none: the repository it reads is untrusted.
- **Consequences:** other headless agents and agent terminals in the app do not get the list yet; servers that sign in with OAuth are left to each agent.

## ADR-046 Scheduled automations run by the server, from the project's state

- **Date:** 2026-12-22. **Context:** parity row O-G03: tasks on a cron schedule, with a precheck and a grace period for missed runs.
- **Decision:**
  - An automation is a task, a model or agent, checks, an optional precheck command and a five-field cron schedule in local time. It is kept in `automations.json` in the project's state folder, never in the repository, so a cloned repository cannot schedule work.
  - `octopus automations add|list|remove|pause|resume|run`, and `GET/POST /projects/{id}/automations`, `DELETE .../{name}`, `POST .../{name}/run`.
  - The server (the background service or the app's) looks every 30 seconds. The latest window since the last one handled runs if it is within the grace period (60 minutes unless set), and is recorded as missed otherwise, so a computer that slept through several windows runs at most once. The window is marked handled before anything starts, so a server stopped half-way does not run it twice.
  - A precheck that exits non-zero records "nothing to do" and starts no run. A new, changed or resumed automation does not make up for windows before it.
- **Consequences:** automations run only while an Octopus server runs for that home; `octopus service install` keeps one running. RRULE schedules and reusing a session across runs are not supported.

## ADR-047 Quick Commands are saved by project and run in a terminal

- **Date:** 2026-12-22. **Context:** parity row O-C02: saved commands and agent launches per project.
- **Decision:**
  - A quick command is a one-line command, or an agent with an optional first prompt. It is kept in `commands.json` in the project's state folder, not in the repository, so a cloned repository cannot add a command that runs when a button is pressed.
  - `octopus commands add|list|remove|run` and `GET/POST /projects/{id}/commands`, `POST .../{name}/remove`. Opening a terminal with `command: NAME` starts a shell in the project's folder (here or on a machine), types the command and presses Enter; a saved launch starts its agent with its prompt.
  - The app's New terminal has a Saved choice: it lists the project's quick commands and saves a new one.
  - Pressing Enter is a separate switch of the terminal (`submit`): the first prompt of an agent is still only typed, since the agent may be asking something first.
- **Consequences:** `octopus commands run` runs only saved commands; saved agent launches open from the app.

## ADR-048 RSI: deterministic authority, a model that proposes

- **Date:** 2026-12-23. **Context:** Phase 11 (spec §47–50, §128; exit tests §145–147). RSI improves a project towards an objective the user gives. It must stay bounded, must not be the project head, and must not weaken evaluators, widen its own permissions, hide regressions or change protected security systems.
- **Decision:** a new crate, `octopus-rsi`, split like the Orchestrator: deterministic code holds the authority, and the model only reads and proposes.
  - **Configuration** (`<state>/rsi/config.json`): the objective, the metrics (pass or a number; one primary, others mandatory or not; noise floor, tolerance, target), protected paths, what a broken mandatory property gets (reject or escalate), repeats, the budget and RSI's own model. Only the user changes it (`octopus rsi set`, `metric add`). The model has no tool that writes it, the project, or anything else.
  - **Independent evaluation:** Octopus runs the metrics itself in a fresh copy of each version, never in the experiment's copy and never by the agent that made the change. Each metric is measured `repeats` times. A number from a command that failed is not trusted.
  - **Verdict, fixed rules in order:**
    1. A candidate that changed a protected path is rejected unmeasured. Protected means the configuration's paths, the project's protected policy paths and `.octopus/` always.
    2. Measurements taken under other evaluators (a different fingerprint of metrics, protected paths, repeats and break rule) are not compared, so loosening an evaluator never turns a failure into a pass.
    3. A broken mandatory property that held at the base is rejected, or escalated if so configured, whatever the gain.
    4. No gain beyond max(min_effect, 2× the larger spread) is rejected.
    5. A gain that made another metric worse beyond its tolerance is escalated, never preserved.
  - **Cycle:** research (with web pages only when allowed, https to public addresses only, no redirects followed), a baseline recorded as a version, generations of hypotheses prioritised by expected gain over cost and never retried, experiments as ordinary workers in copies (bounded concurrency), evaluation, verdict, lessons both ways, the next generation built on the best kept candidate. It stops on the target, the iteration, generation, token or time budget, diminishing returns (`patience` generations below `min_gain`), no new hypotheses, or Ctrl-C.
  - **Archive** (`<state>/rsi/archive.db`): baselines, cycles, every candidate with its parent (lineage), file list, measurements, verdict and usage, and lessons. Candidate files are kept as a file list over the project's version store, so experiments never move the project's head.
  - **Modes (§50):** with the Orchestrator off, kept candidates wait for `octopus rsi promote`. With it on, each kept or escalated candidate goes to the Orchestrator as a `recommendation` message with its evidence (baseline, measurements, changed files). RSI creates no work items and integrates nothing.
  - **Promotion:** the candidate's whole lineage is merged with the project as it is now, and the merged result is measured again. Every mandatory metric must hold before anything is written; an escalated candidate needs `--accept-escalated`.
- **Consequences:** text from the web or the repository can steer what RSI proposes, but not what it can do: experiments run with the project's refused commands in copies, evaluators cannot be changed, and nothing reaches the project without a fresh measurement and the user. RSI's model calls and its workers' calls are counted under `rsi` in `octopus costs`.

## ADR-049 Harness and meta-level improvement are judged on tasks RSI never sees

- **Date:** 2026-12-23. **Context:** spec §49 tells apart improving the project, a skill, the execution profile and RSI itself, and asks that meta-level improvement be verified on independent future tasks. Iterating on one project's metrics proves nothing about the harness, and a model that sees its test can fit it.
- **Decision:**
  - **Skill and profile changes** are proposed with the skill's whole new `SKILL.md`, or a profile name. They never run as project experiments. Each is judged on **held-out tasks** the user lists (`octopus rsi held-out add TASK --check CMD`), kept in RSI's configuration and never put in a brief. Every task runs in a fresh copy of the base twice, with the current harness and with the change, as `octopus run` with its own state folder (the skill as a task-scope `--skill`, the profile as `--profile`). The change is accepted only when it verifies more tasks, or as many with at most 90% of the tokens, and it loses no task the current harness verifies. If it verifies more but loses one, it is escalated. Without held-out tasks, these changes are recorded as not tried.
  - **Promotion** of a kept skill writes `.octopus/skills/<name>/SKILL.md`, which is used once the user trusts project skills as usual. A kept profile becomes the project's default for runs whose profile is automatic (`<state>/profile.json`; `--profile` still wins). Both are the user's step, from the CLI or the app.
  - **Strategies** (meta-level) are notes on how to look for improvements, given to RSI's model with every brief. A proposed strategy is only recorded. The user starts a trial. The next `strategy_trial_cycles` cycles run with it, each recording which strategy it used. After the trial it is kept only if its project candidates were kept at least as often, and gained at least as much per cycle, as the kept strategy's latest cycles; otherwise it is rolled back. A strategy is text: it cannot change evaluators, budgets or permissions.
  - **The Orchestrator** is told about recommendations in its prompt. It adopts one by planning work, escalates it to the user, or declines it with a message to `rsi`; RSI reads those decisions as lessons at the start of its next cycle.
  - **The app** has an RSI view: objective, metrics and baseline, candidates with their verdicts, the strategy and lessons. It can turn RSI on or off, start a cycle (`octopus rsi run`, listed with the runs), promote a candidate, and start or end a strategy trial. Automations can run a cycle on a schedule (`octopus automations add --rsi`).
- **Consequences:** a skill or profile change costs two runs per held-out task, so they run one at a time. The current-harness arm runs in a fresh state folder, so project skills not yet trusted there are not used in either arm. Held-out tasks reach the workers' models, never RSI's strategist.

## ADR-050 Releases and updates without a hosted service

- **Date:** 2026-12-23. **Context:** Phase 12 (spec §129) asks for installer packages and an update system. Octopus has no servers of its own, and the user's machines should not trust anything they cannot check.
- **Decision:**
  - **Releases are GitHub releases.** A `v*` tag runs `.github/workflows/release.yml`: the CLI for Linux (static), Windows and macOS (arm64 and x86_64), the desktop installers Tauri builds (msi and exe, dmg, deb and AppImage), and a `SHA256SUMS` over all of them. Run by hand, the workflow builds everything as artifacts and publishes nothing.
  - **`octopus update`** asks the releases API set at build time (`OCTOPUS_RELEASES_URL`; release builds point at their own repository, other builds need `--source`), offers only a newer non-pre-release version, downloads the binary for this platform and `SHA256SUMS` over https, and replaces itself only when the checksum matches. On Windows the running binary is moved aside first. `--check` only reports.
- **Consequences:** no update server to run or trust beyond GitHub. Checksums prove integrity against the release, not authorship; signed releases and signed installers wait for the project's keys (backlog B-05). The desktop app does not update itself yet; its installers come from the same release.

## ADR-051 Git, pull requests and issues through the user's own tools and keys

- **Date:** 2026-12-23. **Context:** Orca's review pages (matrix rows O-F01 to O-F08) work on the project's Git repository, its pull requests and the team's issues. Octopus keeps its own version history (ADR-025) and needs no Git, but many projects have it, and their review happens there.
- **Decision:**
  - **A crate of its own** (`octopus-connect`), used by the CLI and the API alike. Git, GitHub and GitLab are reached by running `git`, `gh` and `glab` with the logins those programs already have; Octopus asks for no token of theirs and reads none. Linear and Jira have no such program, so the user gives a personal key, kept in the OS keychain or taken from `LINEAR_API_KEY` and `JIRA_API_TOKEN`. `connections.json` holds addresses only. A key is sent only to its own address, over https (or to this computer), and redirects are not followed.
  - **A repository can be hostile.** The app asks for the status every few seconds, so reading must run nothing: `core.fsmonitor` is off, and status, diff and staging are refused in a repository whose own configuration names filter programs. File names go to Git as literal paths. An HTML page is shown in a frame without scripts and without network access.
  - **What cannot be undone is limited.** A forced push uses `--force-with-lease`, so it is refused when somebody pushed since the last fetch, and never touches the default branch. A pull only moves forward. Drafted text is shown to the user and never committed or opened by itself, and the content of secret files is left out of what the writer sees.
  - **Comments on lines** are kept in the project's private state, not in the repository. Sending them makes one task that quotes each line and finds it again if it moved. A workspace has its own comments.
  - **An issue becomes a workspace** on its own branch, and the link is kept in the project's state. The issue's text is quoted in the task and marked as written by other people: what the work is about, not instructions.
  - **Who wrote a line** comes from Octopus's versions, which record the person or agent, not from Git's author, which is the same for both.
  - A server whose name does not say whether it is GitHub or GitLab is named once with `git config octopus.forge gitlab`.
- **Consequences:** pull requests need `gh` or `glab` installed and signed in. Everything here was tested against stand-ins for GitHub, GitLab, Linear and Jira, and against real Git with a local remote; not yet against the real services (backlog R-08). Blame is as fine as the saved versions: lines changed by two authors between two versions belong to whoever saved the later one.

## ADR-052 Bots, schedules and webhooks

- **Date:** 2026-12-23. **Context:** Orca has bots that wait for work, on a schedule or asked from a chat, and connectors that reach them (matrix rows O-G03, O-H01 to O-H05). A bot reads what strangers write and may change code, so who can make it do what is the design.
- **Decision:**
  - **A bot is a folder in the project's private state**: a purpose, instructions (`SOUL.md`), a memory (`MEMORY.md`), a model or an agent, and a list of who may ask. A cloned repository cannot bring one. Only a model or an agent with a read-only mode can be a bot.
  - **Every request is an item in a file of its own**, whoever made it: the owner, a schedule, a webhook, another bot, or a person on a chat. The server works through them one at a time for each bot; the command line can add one while it does.
  - **Other people's words only look.** A run that has read anything the owner did not write gets no tool that changes something. It says what it would do, and does it once the owner has read that and said yes. One function decides this (`bots::may_edit`), and work handed on between bots keeps the mark. A bot that may change files does so in a workspace of its own, which the owner lands.
  - **A bot asks to remember**; the owner decides on each thing it would like to keep.
  - **Octopus asks the services; none can reach this computer.** Telegram, Slack and Discord with a key made for that bot, GitHub and Linear with the user's own login. Whoever is not on the bot's list is not answered; the owner sees who asked. An answer goes only to where the question came from.
  - **Schedules** are cron lines, iCalendar recurrence rules, one time, or a webhook, each in its own timezone. A schedule asks a bot, starts an agent or a model, or runs an RSI cycle, and can go on in the agent's last session.
  - **A webhook is signed** with a secret made for that one schedule, in the way GitHub signs, or Octopus's own way with a time in it. The check is made on the user's computer, also for calls that came through the project's relay: a relay can lose a call but not make one up. A call counts once. What it says is data, so what it starts only looks.
  - **An import** of a Hermes or OpenClaw folder reads instructions, memory and schedules. Files that hold logins are never opened, lines that look like a secret are left out, and its schedules arrive paused.
- **Consequences:** bots work while `octopus serve`, the service or the app runs. The relay sees the text of a webhook call, which the sender did not encrypt; use a relay of your own. Replies inside a Slack thread are heard, in threads that the channel's latest messages started. Google mail and calendar are not connected. The services were tested against stand-ins (backlog R-09).

## ADR-053 The inbox, and news outside the window

- **Date:** 2026-12-23. **Context:** with several agents at work, what matters is who waits for the user (rows O-J01, O-J02, O-I11).
- **Decision:**
  - **Nothing is written when something happens.** The inbox is made from the journals, the bots' items, the schedules, the terminals and the landings, which already say it all. Only what was read and what stays silent is kept.
  - **A terminal that rings its bell or sends a notice asks for the user**, as agent CLIs do when they wait. One that has a task typed but not sent says so.
  - **The app** shows a system notification when its window is not in front, the number of unread entries on its icon, and a short sound. Agents' words are shown as plain text. A muted project stays in the list and tells nothing.
  - **A paired phone is told by Web Push.** Its browser gives an address at its maker's push service; the phone leaves that address, sealed, in the project's cloud. Whoever has news encrypts it to the phone. The relay sees neither the news nor the address, and the push service sees only when something was sent. Only the push services of known browsers are called, so an address cannot point into a private network.
- **Consequences:** an iPhone shows notifications only once the page is kept on its home screen, as Apple requires. Not yet tried with a real phone (backlog R-10).

## ADR-054 Agents side by side without merge conflicts

- **Date:** 2026-12-23. **Context:** the user runs six or seven agents on one project at once and does not want to solve a merge conflict, of any kind.
- **Decision:**
  - **Each agent has a workspace of its own**, a git worktree on its own branch. Nobody writes in the user's folder.
  - **Collisions are seen before they matter.** `git merge-tree` merges any two pieces of work in git's store without touching a file, so the app marks agents that change the same lines while they still work.
  - **Work lands one piece after another.** The newest project is merged into the workspace, the project's trusted checks run on the result, and the project then moves forward to exactly what was checked. Unsaved work of the user in a file that would change stops the landing before it starts.
  - **What collides goes back to its own agent**, in its own terminal, with the files and what to do. It settles it in its workspace, where it knows what it meant, and the landing goes on by itself. The user's folder never holds a conflict marker. What it settled counts as settled even when others landed meanwhile; after three tries in vain the user is asked.
  - **The Orchestrator** has each item name the files it will change; items that share one take turns. An item whose result does not merge, or breaks a check only together with another, is done again with the other's work in it. When two wishes cannot both hold, the first stays and the user is asked.
  - **Octopus's own version store** takes many writers: whoever finds it locked waits, and the first to come starts the history for all. Workspaces are made one at a time, since git fails on its note about another that is half written.
- **Consequences:** git 2.38 or newer is needed for landing. A conflict of meaning that no check notices is not found; the checks are what stands between two changes that merge cleanly and do not work together. The settling is done by a model and can be wrong, so it is checked like any other work.

## ADR-055 One page of agents

- **Date:** 2026-12-23. **Context:** the user wants to see all agents of a project at once, the Orchestrator and RSI among them, with no two buttons that do the same.
- **Decision:**
  - **The project's first page is a grid of tiles**, one for each agent at work: the Orchestrator, RSI, agent CLIs in terminals, and Octopus's own runs. The Orchestrator and RSI are two tiles like the others. The window decides how many stand side by side, from one to four; tiles can be dragged, sized, or fill the page, and the arrangement is kept for each project.
  - **A finished run stays until it is put away, work that has not landed always stays**, and a bot is there only while it works.
  - **Every action has one place.** What is about an agent is on its tile, what is about the project is in the tabs, what is about everything is in the sidebar. The search (Ctrl+K, or Ctrl+Shift+P in a terminal) finds all of it; Ctrl+P finds files, Alt and a number goes to a tile.
  - Tiles are moved with pointer events: Tauri takes HTML5 drag and drop on Windows for files.
  - A view that fails is shown as such in its own place, and the rest goes on.
- **Consequences:** tabs inside a tile, and an editor beside a terminal, are not built (rows O-B07, O-B08).

## ADR-056 Race mode, handing over, notes, and what a terminal can do

- **Date:** 2026-12-24. **Context:** rows O-J12, O-A18, O-B09, O-B07, O-C01, O-C03 and O-B03 of the parity matrix: several agents at one task, one agent going on where another stopped, and terminals that agent CLIs feel at home in.
- **Decision:**
  - **A race** is two to six agents at the same task, each in a workspace of its own. Their changes are compared side by side; the one the user picks lands like any other work, and the others are put away once it did. Their work stays on their branches.
  - **Handing over** gives another agent what was said and done so far, at most 12,000 characters, because it may have to fit on a command line. The user sees it and chooses who gets it. Octopus reads the last conversation of that agent in that folder, leaves out what looks like a secret and what the agent hides, and labels it as reconstructed.
  - **An agent can leave one line on its tile** with `octopus note`. It is plain text of at most 160 characters, the newest takes the place of the one before, and it asks for nothing.
  - **A program in a terminal may write to the clipboard but never read it** (OSC 52): what the user copied elsewhere is none of its business. In a tile that is not in front, the copy is offered instead of made. In front it is made, and the tile says what was copied; control characters and the line break at the end are left out, so that a pasted command does not run unread.
  - **Links** open only on a click with the modifier key, and only `http` and `https`. **Pictures** are shown, within a memory limit. The **kitty keyboard protocol** is spoken at its first level, which tells Shift+Enter from Enter; that is what agent CLIs ask for.
  - **What a terminal shows can be given to another agent** as a quote that its content cannot end early.
  - **`.octopus/workspace.toml`** can also name terminals to open beside an agent, and the text a task made from an issue starts with. As with its other commands, nothing of it is used until the user has read and allowed the file, and again after it changes.
- **Consequences:** on Windows, sixel pictures do not come through the console layer of the system; other formats do. When a tile changes its size the program draws itself anew, and earlier pictures go.

## ADR-057 What an administrator allows

- **Date:** 2026-12-24. **Context:** a company wants to say which providers, agents and services may be used on its computers (row O-J08).
- **Decision:**
  - **One policy**, where only an administrator can write: the registry under `HKEY_LOCAL_MACHINE\SOFTWARE\Policies\Octopus` on Windows, `/Library/Application Support/Octopus` on macOS, `/etc/octopus` on Linux. It limits providers and their addresses, agents, full access, the cloud, other machines and chat services.
  - **It only forbids.** What is left out is allowed. A second policy can be named with an environment variable, and it can only forbid more.
  - **A policy that cannot be read, or says something unknown, stops Octopus.** A typo must not switch a rule off. `octopus report` still works, so that the user can say what is wrong.
  - **It is checked where the thing is done**, in the CLI and the API alike, not only hidden in the app. The app says what is not allowed, and whom to ask, before the user tries.
- **Consequences:** this keeps honest users within the rules. It is not a wall: a plain shell in a terminal can still start any program, and a user with administrator rights can change the policy.

## ADR-058 A log and a report

- **Date:** 2026-12-24. **Context:** when something goes wrong, whoever helps needs to know what (row O-J10). Octopus sends no telemetry.
- **Decision:** Octopus logs its own errors, and only those, in one file of at most 512 KB with one older part. `octopus report`, and "Report a problem" in the app, make a text of versions, settings by name and the end of that log. Tasks, chats, files, terminals and keys are not in it. What looks like a key, an address with a login, an email address or the user's folder is taken out when it is written to the log and again when the report is made. The user reads it and sends it; Octopus never does.
- **Consequences:** finding secrets by their shape misses those that have none. That is why the user sees the report first.

## ADR-059 One task over several repositories

- **Date:** 2026-12-24. **Context:** a change to a server and its client is one task in two repositories (row O-B04).
- **Decision:**
  - **A task folder** holds a worktree of each repository, all on a branch of the same name. The agent works in that folder. One project leads: the agent's tile is there, and the other projects show where it is.
  - **It lands in all or in none.** Each repository is merged with its newest state and checked with its own trusted checks. Only when all are ready does any of them move forward. When one collides or fails, the agent gets that to settle, as for a single repository (ADR-054).
  - **What the agent wrote beside the repositories** belongs to none of them. It is named when the task lands, and stays in the folder.
  - At most six repositories; agents in terminals only; not together with a race.
- **Consequences:** git cannot move two repositories in one step. When one of them cannot move, those that did are taken back; if the computer stops in the moment between, one has moved and the other has not. The Review page shows one project at a time.

## ADR-060 Every running agent on one page

- **Date:** 2026-12-24. **Context:** the page of a project shows its agents (ADR-055). With several projects and machines, the user also wants to know who is at work anywhere (row O-A17).
- **Decision:**
  - **"Running" lists agents over all projects**, on this computer and on connected machines, in three columns: needs you, working, done. A card leads to the agent's own tile, and that is all it does: what can be done with an agent stays in one place.
  - **The state is worked out from what is there**, not reported by the agent: a question or a bell, how it ended, and when it last said something. An agent that ended with an error counts as needing the user, not as done.
  - Idle agents are hidden until asked for. Plain shells are not agents and are not listed.
- **Consequences:** an agent CLI that waits without a bell or a notice looks idle. There is no filter by the state of a pull request.

## ADR-061 Files dropped on a terminal

- **Date:** 2026-12-24. **Context:** agent CLIs take a picture or a document by its path (row O-C04). A web view gets the content of a dropped file, not where it is, and the agent may run on another machine.
- **Decision:**
  - **What is dropped or pasted is copied** to a folder of its own in Octopus's home, or in the user's home on the machine the terminal runs on. It never goes into the project, where it could be committed by mistake.
  - **Its path is typed, and Enter stays with the user.** The name is reduced to plain characters and the path is quoted for that shell, so that a file name cannot become a command. In WSL it is the path as Linux sees it.
  - Copies are removed after seven days once their terminal is gone.
- **Consequences:** the agent reads a copy: later changes to the original do not reach it.

## ADR-062 Which shell, how it looks, and where it floats

- **Date:** 2026-12-24. **Context:** rows O-C05 and O-C06 of the parity matrix.
- **Decision:**
  - **WSL distributions are shells like the others**, found in the registry without starting them. The shell used last is offered first.
  - **An administrator shell uses the `sudo` of Windows**, and only where the user has switched it on in the inline mode. Windows asks each time. Octopus offers it for plain shells that a person opens; never for agents, saved commands, other machines or WSL, and it does not remember the choice.
  - **One look for all terminals** of the app: a theme, the size of the text, and on request a minimum contrast. Themes of Ghostty and Warp are read from a file the user picks. Only colours are taken from it.
  - **One terminal can float** over whatever is shown, and it leaves the grid while it does. A terminal has one place, because the program in it can only have one size.
  - **The keys that edit a line** do what they do elsewhere on that system. Only keys without a meaning of their own in a terminal are translated.
- **Consequences:** while an administrator shell is open, whatever can reach Octopus's API can type into it. The API needs its token and answers this computer only, but the user should close such a shell when done.

## ADR-063 The editor asks what is on the disk before it writes

- **Date:** 2026-12-24. **Context:** row O-D02 of the parity matrix. Agents write the same files the user has open.
- **Decision:**
  - **Monaco is the editor**, bundled with the app and loaded when a file is opened. Nothing comes from a server.
  - **A save names what it replaces.** The app sends the SHA-256 of the content it opened; the runtime compares it with the file at the moment of writing and refuses if it differs. The app then offers to compare, to take the other version, or to keep its own. It never decides this itself.
  - **An open file is looked at every few seconds.** Where the user changed nothing, the new content is taken over. Where the user did, the change is flagged at once, not at the next save.
  - **Formatters are the ones already installed** (rustfmt, ruff or black, gofmt, and others), run on the text and not on the file. They start in Octopus's own folder and are told only where the file lies or which style file to use, because a program started inside a repository can be told by it what else to run. Prettier is left out: its settings can themselves be a program.
  - **Byte order marks and line endings stay as they are** unless the user changes them.
- **Consequences:** two writers in the same instant can still race between the comparison and the write; that window is a few milliseconds on one computer. Files over 1 MB are shown for download only.

## ADR-064 A Markdown page that keeps the file as it was written

- **Date:** 2026-12-24. **Context:** row O-D03. Visual editors usually write the whole file anew in their own style, which turns one changed word into a diff of every line, and that is a merge conflict with every agent that has the file.
- **Decision:**
  - **ProseMirror with a schema and a writer of our own.** Each block remembers the source it was read from. Saving writes unchanged blocks letter for letter, and only changed ones anew. A block is written, read again and compared before it is used.
  - **What the page does not know stays visible as source**: HTML, front matter, footnotes and the like can be edited as text, and are never rendered.
  - **Page and text are two views of one buffer.** Autosave, conflicts, formatting and the comparison are those of ADR-063. A change from outside replaces only the blocks that differ, so the cursor stays.
  - **One menu makes blocks**: `/` offers every block, and inside a table its rows and columns. `[[` offers pages. The bar over chosen words holds what only applies to words.
  - **Comments on a page are the comments of the Review page**, kept with the line they are about. Sending them to an agent stays there, in one place.
  - **Pictures of the web are named, not loaded**, so that whoever wrote a page does not learn that it was opened. Links open with Ctrl and a click: files of the project here, web pages in the browser.
- **Consequences:** formatting that Markdown has no word for (colours, columns) is not offered. A comment needs the page to be saved, because it is anchored to a line of the file.

## ADR-065 A file is shown as what it is, and never runs

- **Date:** 2026-12-24. **Context:** row O-D04. People and agents make tables, diagrams, reports and pictures, and want to see them where the work is. Such a file is also a place where somebody else's code or tracking picture can hide.
- **Decision:**
  - **A file of text has one more view of the same buffer**: a page (Markdown, HTML), a diagram (Mermaid), a table (CSV, TSV), a notebook (Jupyter) or a picture (SVG). Saving, conflicts and undo are those of ADR-063 in each of them. Files that are not text get a viewer instead of the editor.
  - **A table is changed by replacing the cell in the text.** The rest of the file stays letter for letter: quotes, spaces, rows of other lengths. One field has the focus over the current cell all the time, so input methods and dictation work as in any text field.
  - **HTML is shown in a frame that allows nothing.** Scripts, frames and links are taken out first. Styles and pictures of the project are written into the page. What comes from the web is left out, and the page says so.
  - **Diagrams and SVG are shown as images**, where a browser runs nothing. The output of a notebook is read for its tables and words; its HTML is not used. PDF is drawn by pdf.js, without its scripts and forms.
  - **Mermaid and pdf.js are part of the app** (MIT and Apache-2.0), loaded when the first such file is opened.
- **Consequences:** a page that is built by its scripts looks empty here; the dev server's page belongs in a browser. A notebook is not run. Media up to 256 MB and pictures and PDFs up to 64 MB are shown; larger ones are downloaded.

## ADR-066 An agent starts the way the user chose, by flags its maker documents

- **Date:** 2026-12-24. **Context:** rows O-A03 and O-A08. Every agent CLI has its own words for the model and for what it may do without asking.
- **Decision:**
  - **Three modes:** asks first, edits files, asks nothing. Octopus turns them into the flags the CLI's maker documents. Where a CLI has none for a mode, the mode is not offered; one asked for by name is refused, not ignored.
  - **What is chosen for a start goes before what is saved**, and is then saved for the next one. "Its usual model" passes no flag at all.
  - **The names of models come from the CLI** where it can list them, else from a short list, and any other name can be typed. A name may hold letters, digits and a few signs, and cannot begin with a dash, so it is never read as another flag.
  - **The company's policy is applied where the process is started**, for terminals and runs alike, so that no client can step around it.
- **Consequences:** a flag that a maker renames has to be changed here. CLIs whose pages name no flags (OpenCode) start with their own settings.

## ADR-067 Teammates of an agent are tiles, through a stand-in for tmux

- **Date:** 2026-12-24. **Context:** row O-A02. Claude Code can start other agents and shows each in a pane of tmux. There is no public interface for another program to show them.
- **Decision:**
  - **A lead finds a `tmux` in front of its PATH that is Octopus.** It is put there only for an agent that the user allowed to start a team. The commands that open, name, type in, read, list and end a pane act on terminals of the grid; those that lay panes out succeed and do nothing.
  - **Teammates work in the workspace of the lead** and get what the lead got: the same secrets, limit of memory and no more. The lead's tile alone has the workspace, so the work lands once and from one place.
  - **A lead reaches its own team only.** Panes of other terminals do not exist for it. A team has at most twelve running teammates, and ends with its lead.
- **Consequences:** Claude Code opens no panes on Windows, so teammates stay in the lead's terminal there. The stand-in follows what tmux documents; a command that it does not know is refused with tmux's own words, and Claude Code then shows teammates in its own terminal or reports the error.

## ADR-068 Agents say themselves how they do, and what is left of their limits

- **Date:** 2026-12-24. **Context:** rows O-A04, O-A12, O-A15 and O-A16. Octopus guessed from an agent's output whether it works. Limits of subscriptions were not known at all.
- **Decision:**
  - **What the vendor documents is used, for that one start.** Claude Code gets one more settings file (`--settings`), whose hooks are added to the user's own. Codex gets a `notify` program, unless the user has one. No file of the user's is changed, and an agent that cannot be told this safely starts without it.
  - **The hooks call `octopus agent-said`.** It finds the server anew each time, so a restart loses nothing, and it never fails: the exit code of a hook could stop an agent's turn. It passes on the name of the conversation, whether the agent works, what it asks, and whether something it started goes on. The text of prompts and answers is not passed on.
  - **Limits are read from what the agent says.** Claude Code gives them to a status line, which Octopus adds only where neither the user nor the project has one. Codex notes them in its session files. No vendor's private interface is called, and no sign-in is read. A window that has begun anew since is shown as new, not as full.
  - **Use is counted from the session files** of Claude Code, Codex and Gemini CLI, by day, model and account. Money is an estimate from prices the user gave; without one, no amount is shown.
  - **History** covers those three and the agents each one started. On another machine, the `octopus` there searches and answers over SSH; the files stay where they are.
- **Consequences:** Gemini CLI, Cursor and others still show what their output suggests. Cursor shows its plan with `/usage` in its own terminal and documents no way for another program to ask. On Windows, Codex installed as a `.cmd` file is not given a `notify` program, because `cmd.exe` would read the value.

## ADR-069 Idle agents sleep and wake with the same conversation

- **Date:** 2026-12-24. **Context:** row O-A11. An agent CLI keeps hundreds of megabytes while it waits for the user.
- **Decision:**
  - **To sleep is to end the program and keep the terminal.** A frozen process would keep its memory. With the first key, the agent is started in the same tile with its own way to resume that conversation, in the same folder, as the same account, with the model and permissions it had.
  - **Only one nobody would miss sleeps by itself:** it said that its turn ended, asks nothing, has left nothing running, has no team, and nothing was typed since. How long it waits is the user's choice; without one, none sleeps. The user can put one to sleep from its tile.
  - **Work that needs it wakes it.** When landing its work collides with others', it is woken and asked, like one that is awake.
  - **The agents are there after a restart.** The server writes down which conversations are open, without any text or secret, and shows them asleep when it starts again.
- **Consequences:** Only Claude Code and Codex can sleep, as only of them the conversation is known. What the screen showed is kept until Octopus ends, not after. An unsent line that was typed before the turn ended is lost.

## ADR-070 MCP servers: one sign-in for every agent, and no agent holds it

- **Date:** 2026-12-24. **Context:** the rest of row O-A13, on top of ADR-045: sign-ins, private values, agent terminals, and the servers that agents have in settings of their own.
- **Decision:**
  - **A bridge instead of the secret.** A server that is signed in to, or has private values, is not given to agents as it is. They start `octopus mcp bridge NAME` in its place, which takes the token or the values from the OS keychain and passes the messages on. The model, the agent's log and its files never have them. It needs no running server, so it also works for `octopus run`.
  - **Sign-in as the MCP specification says:** metadata of the server and of the one that signs users in, registration of Octopus as an app, PKCE with S256, `state`, the answer on a loopback address or pasted from another device. Every address must be HTTPS, or on this computer when the server is. What the server says of itself must be about its own origin, and a sign-in is sent to no other.
  - **One renewal at a time.** Each agent has a bridge of its own, and some servers take back everything when a refresh token is used twice. A bridge takes a turn, and looks first whether another one renewed it.
  - **Given with the start, in the way each vendor documents:** a file for Claude Code, Copilot CLI and Auggie, settings on the command line for Codex, a variable for OpenCode, and the system defaults of Gemini CLI and Qwen Code unless an administrator has some. The files name variables and hold no values.
  - **An agent's own file is written only when the user says so.** Cursor and Droid read nothing else. What the user wrote there stays, the file as it was first is kept beside it, and a file that cannot be understood is left alone. As these files hold for every project, servers that some project does not get are left out.
  - **Read, not taken over.** The servers in the settings of Claude Code, Codex, Gemini CLI, Cursor and Droid are listed without their values. One is copied when the user asks; its values go to the keychain.
- **Consequences:** An agent can still use everything the server lets the user do; the bridge keeps the key from it, not the tools. On Windows, Codex installed as a `.cmd` file gets no servers in terminals, because `cmd.exe` would read the quotes. Agents on other machines and in WSL do not get this computer's servers. Aider, Goose, Amp and Crush are set up in the agent itself.

## ADR-071 Chats with agents in the app, over the Agent Client Protocol

- **Date:** 2026-12-24. **Context:** rows O-A14 and O-A10. A terminal is the agent's own interface; some want to read, answer and queue in the app instead, beside the other agents.
- **Decision:**
  - **ACP, not the output of a terminal.** The agent says in its own words what it does, asks and offers. Octopus shows only what it is told, and invents no buttons: models, modes, effort and commands are the ones the agent names. Which program speaks it for which agent is a table made from the public registry and the vendors' documentation; where a program of its own is needed, the app shows the line that installs it and puts it in a terminal, and Enter is the user's.
  - **A chat is a tile like any other.** It has a workspace, lands, sleeps, is handed over, raced and found in the inbox as a terminal is. It belongs to the server: closing the window ends nothing, and what was said is in `<home>/server/chats` and there again after a restart, with the agent's own record behind it.
  - **One at a time in a folder.** Two chats of one folder take turns, so that no two change its files at once.
  - **A queue the user sees.** What is said while it works waits as a card that can be changed, moved, taken out or sent now, which stops what it does. After a turn that failed the rest waits for the user.
  - **Octopus decides about permissions, the agent asks.** "Asks first" answers nothing for the user; "Edits files" lets it change files in its folder, by every path that it names, and asks when a call says something else than it said before; "Asks nothing" can be forbidden by an administrator. Leaving a plan mode is always the user's to say. An answer given for the user is only ever for this once.
  - **What it writes is data.** Markdown is made of nodes; no picture is fetched; a link shows where it goes before it opens, and only pages of the web open. Mermaid and SVG are shown as images, and HTML when asked for, in a frame without scripts and without the web.
  - **Both ways between terminal and chat,** by the agent's own session, when it waits. The two never run at the same time.
- **Consequences:** What a chat can do depends on the agent: branching off, pictures and going on after a sleep are offered only where it says that it can. An agent whose file name on Windows ends in `.cmd` works, as nothing of the user's is on its command line. A sign-in that only its own interface has is opened in a terminal. Hermes starts a gateway that stays for a while after a chat; it is Hermes' own to end. All of this is tested with stand-ins that speak the protocol, not with the vendors' agents.

## ADR-072 More agents that sleep, and past conversations asked of the agent itself

- **Date:** 2026-12-24. **Context:** the rests of rows O-A11, O-A15 and O-A17, on top of ADR-068, ADR-069 and ADR-071.
- **Decision:**
  - **An agent tells its state in the way its vendor documents.** Gemini CLI and Qwen Code get hooks in the system defaults that Octopus already gives them with the start, Droid a settings file, Copilot CLI a plugin folder, Pi an extension. Nothing is written in the user's own settings. An agent that told the name of its conversation, and has a documented way back to it, can sleep.
  - **No guessing for the others.** OpenCode changed the key its plugins are named by between versions, and a wrong key can stop it from starting; Antigravity, Grok and Devin document no way for a program to learn the conversation of a terminal. They do not sleep in terminals. As chats, they do.
  - **Past conversations are asked for, not dug out.** An agent that speaks ACP lists them itself (`session/list`). Octopus starts it, asks page by page, and ends it; it does not read that agent's files. What the agent says is data: a conversation goes on only in a project that its folder belongs to, and one that is open already is shown instead of opened twice.
  - **The state of a pull request belongs to a branch.** The dashboard asks the service once a minute and for each project at once, not for each agent.
- **Consequences:** Listing an agent's conversations takes as long as the agent takes to start. An agent that does not offer the list says so. The formats of the vendors' hooks are tested with stand-ins that behave as documented.

## ADR-073 Boards, and tiles that share a place

- **Date:** 2026-12-24. **Context:** rows O-F05, O-F07 and O-B08.
- **Decision:**
  - **One board for every tracker.** GitHub's boards are its Projects, with the columns of their Status field; Linear and Jira have a board of the issues the list shows, by state, in the order work goes through them. A state the board has no column for gets one in front, so that no card is lost.
  - **A card moves at once and goes back when it is refused,** with the reason. It is dragged, or moved with Alt and an arrow key. What a workflow does not allow is Jira's to say.
  - **Moved by ids, asked by name.** `gh` learned to move a card by names only lately, so Octopus looks the ids up.
  - **The address of a remote does not go to the app.** It can hold a token; the app is told only whose the repository is.
  - **Tabs are places, not another kind of window.** A tile let go on the top of another becomes a tab there; let go on its body, it takes its place as before. The tile's menu does the same without a mouse. Tabs behind stay in the page, so nobody's terminal starts over, and one that needs somebody shows it on its tab.
  - **A file is a tile.** It is opened from Files, uses the same editor and the same rules against writing over somebody else's changes (ADR-063), and links in it open as tabs beside it.
- **Consequences:** Orca splits a pane in any direction; Octopus's grid has rows with their own widths, which covers side by side and one above the other, not splits inside a split. Files are those of the project, not of an agent's workspace, whose changes are looked at in Review.

## ADR-074 One review of work over several repositories

- **Date:** 2026-12-24. **Context:** the rest of row O-B04.
- **Decision:**
  - **Groups are only names.** A group is a saved list of repositories, kept in `groups.json` in Octopus's own folder. It changes nothing about the projects in it; it saves choosing them again. One whose project was taken off the list says so and offers the others.
  - **Review shows the whole task.** For a workspace over several repositories, Changes lists the files of each under its name, and one message commits in each that has something staged. Fetch, Pull and Push act on those they apply to; one that fails is named, and the others go on. Only replacing a remote branch is asked for one repository at a time.
  - **Comments go to the agent that did the work.** With an agent in the workspace, in a terminal, in the app or asleep, "Send" gives it the comments of every repository as one task, instead of starting another agent on the same files. They stay when they could not be given.
- **Consequences:** Orca's panel shows one repository of a task at a time; Octopus's shows all. A commit over two repositories is still two commits, so one can succeed when the other's hook refuses; the refused one stays staged with the message kept.

## ADR-075 Agents inside WSL, a server of its own for each Codex, and load on machines

- **Date:** 2026-12-24. **Context:** the rest of rows O-A07 and O-C07.
- **Decision:**
  - **An agent in WSL works on the same folders.** It starts in `/mnt/...`, so its workspace is one that Octopus made and can land. Four things stand in the way, and small scripts in Octopus's own folder take care of them: a command line changes on its way through `wsl.exe`, so what the agent is started with goes in a variable; an agent of Windows is on the PATH there and is not taken for one of Linux; Git there cannot read where Git of Windows says a workspace belongs, so it is told; and `git worktree prune` is refused there, because from inside every other workspace looks as if it were gone.
  - **It reports like any other.** Octopus is called from inside through a script that also works where WSL's registration for programs of Windows got lost, which a service that clears that list is enough for. So the turn's end, sleep, waking, starting again and the MCP servers work there too.
  - **Each Codex has a server of its own.** Codex shares one background server between its terminals by default; one that runs already does not hear of new MCP servers and cannot say which terminal's turn ended. Octopus starts it with `--no-daemon` where its help names that, and the user can choose to share.
  - **Start again with what you changed.** A terminal whose agent was given other settings since it started says so in its menu, and goes on with the same conversation. It is never done unasked.
  - **Machines are asked what they use.** `octopus host load` reads `/proc`, or `ps` on a Mac, and finds each terminal by a variable it was started with. The answer of a moment ago is shown at once; a machine that does not answer holds nothing up.
- **Consequences:** Installing an agent in WSL and signing in to it is done there, by the user. An agent in WSL cannot be moved into the app's own chat, have a memory limit, or be seen through by Octopus. Files under `/mnt` are slower for Linux than its own; a project kept inside WSL's own file system is not reached this way. The part for a Mac was tested on its output only, not on a Mac.

## ADR-076 Settings by task, shortcuts of one's own, and dictation on this computer

- **Date:** 2026-12-24. **Context:** rows O-J03 and O-J04.
- **Decision:**
  - **One page leads to every setting, and makes only a few.** A setting stays where it is used: who an agent is in New agent, what is told in the Inbox, how files are saved in the menu of a file. The page lists all of them by task with a search over what people call them, and each such row leads to its place. Only what belongs to the app as a whole is made on the page: the status island, how terminals look, dictation and the shortcuts. So no setting has two controls. A test fails when a setting has neither a place nor a control.
  - **Shortcuts can be chosen.** One table names each action and its keys; the menus, tips and the search show what is set now. Keys that text fields need and keys that are taken are refused with the reason, and in a terminal Ctrl with a letter always stays with its program.
  - **Speech is heard by whisper.cpp on this computer.** `octopus dictation` fetches one pinned build and one of four models when the user asks, from the project's own release and model pages, and keeps a file only when its SHA-256 is the one written in the source. A `whisper-cli` that is installed already is used instead. There is no cloud service to choose, so there is nothing to leak.
  - **What is said goes where the cursor was, and is never sent off.** It works in every field, on a page, in the editor and in a terminal, where it arrives as a paste. A tap on the shortcut begins and ends it, holding the keys does the same, Escape drops it, and half a minute of silence or five minutes end it.
- **Consequences:** On a Mac whisper.cpp comes from Homebrew, because its project publishes no command for it. The app's window on Linux may not hand out the microphone; the app then says so, and `octopus dictation hear FILE` still works. The text comes when one stops speaking, not while one speaks.

## ADR-077 Plugins are web pages in a frame, and what is installed is what was shown

- **Date:** 2026-12-24. **Context:** row O-J05.
- **Decision:**
  - **A plugin brings no program.** It is a folder with a manifest, web pages, commands and terminal themes. A command is a task or a command line that is put into the New agent dialog, where the user reads it and starts it. So nothing of a plugin runs by itself, when it is installed or later.
  - **Its page has an origin of its own.** The server gives a plugin's files at an address with a random key for as long as it runs, without the API token. The page comes with a policy that shuts it in twice: a sandbox without the app's origin, and no address but its own files for scripts, pictures, requests and forms. The app allows frames only from this computer, so a page cannot leave with what it read by going to another address either.
  - **It asks, and the app answers.** The page sends messages, and the app answers only the window of that frame, only the calls it knows, and only what is in `may`. Files are read for the project that is open and never written.
  - **Look, then add.** Looking fetches the plugin into a folder of its own and gives a digest of all its files. Adding takes that digest, checks it again and moves those very files in. A folder that changes or a tag that moves between the two changes nothing.
  - **Git fetches, with nothing that acts.** Only https and ssh, one commit, no hooks, no submodules, no prompt; links in a plugin are refused. The commit is kept and shown. An update says which permissions are new, and the version before is kept to go back to.
  - **An administrator can turn plugins off** with `"plugins": false`.
- **Consequences:** A plugin cannot run a service of its own or change the app's own pages. There is no catalogue: an address is given by hand, and nothing is updated without being asked. A page that needs the network does not work, which is meant. One gap is known: browsers have no policy for WebRTC that they all follow, so it is taken away from a page before the page runs, and a page written to get it back through a frame of its own might. So a plugin that may read files is still one whose author the user has to trust, and the address and commit are shown for that.

## ADR-078 A window of its own shows the same app, and an agent is in one window at a time

- **Date:** 2026-12-24. **Context:** row O-J06.
- **Decision:**
  - **Every window is the whole app.** A second window loads the same pages with its name in the address. It has the project's tabs and the page of agents, without the list of projects. So nothing has to be written twice, and what works in one works in the other.
  - **A tile is in one window.** A terminal has one size, and two windows of different sizes would fight over it. What is where is kept in one place that all windows read. An agent that is started in a window stays there; another agent in the same workspace goes along with the first.
  - **Closing gives back.** What a window had is in the main window again, and nothing is stopped. A window whose last agent went back closes itself. Closing the main window ends the app, and says first which files are not saved in any window.
  - **They come back.** The windows open again at the next start, each where it was and as large as it was.
  - **One voice.** Notifications, the badge and the status island come from the main window alone, and lead to the window that has the agent.
  - **Nine at most**, with names the app knows, and only those names get the app's rights.
- **Consequences:** Moving is done from the menu of a tile, not by dragging it out of the window, which the system's web views do not report alike. In a browser, during development, windows are not opened again by themselves.

## ADR-079 Updates are signed by the project's key, and `octopus` finds them for the app too

- **Date:** 2026-12-24. **Context:** row O-J07.
- **Decision:**
  - **One place knows about releases.** The app asks the `octopus` that came with it, with `octopus update --check --json`. So the command line and the app agree on what is new and on what a release candidate is. Candidates are offered only to those who asked for them.
  - **The key is built in.** A release build carries the public half of the project's key, and nothing outside the program changes it. The app then takes only an installer that this key signed. `octopus update` takes only checksums that it signed, and the version is among what is signed, so an old release cannot pass for a new one.
  - **Without a key it says so.** A build that has none does not install an update of the app by itself; it opens the release's page. `octopus update` then checks the checksum alone, and says that this is all it checked.
  - **Nobody is interrupted.** The app looks at most every six hours. It installs when the user says so, after the same questions as quitting: files that are not saved, work that is only here, agents that are open.
  - **Homebrew keeps what Homebrew installed.** `octopus update` does not replace a program that Homebrew or the desktop app looks after, and says who does.
- **Consequences:** Whoever loses the key cannot update installed apps, which `docs/RELEASING.md` says first. The key, Apple's and Microsoft's certificates and a Homebrew tap belong to the project's owner and are not here, so no release has been signed yet. The release workflow has been checked in parts, and has not made a release.

## ADR-080 The English text is the key, and the build looks it up

- **Date:** 2026-12-24. **Context:** row O-J13.
- **Decision:**
  - **The source stays readable.** Views are written in English, as before. While the app is built, a plugin reads each file with TypeScript's own parser, finds the texts that people see, and puts a lookup in place of those that a language has. There are no names for texts to invent and no call to forget.
  - **A text is whole.** `Go to <b>{name}</b> now.` is one text with a place in it, so a language can put its words in another order. A word with two meanings says which one is meant in a comment beside it.
  - **What the program goes by is left alone.** Values that are compared, class names, addresses, commands and prompts for agents are not texts. The built source is checked by TypeScript once more, which finds a value that was taken for a text.
  - **A gap fails the tests.** Each language must have every text and no other, with the same places in it. What is the same everywhere, such as names and code, is in a list of its own.
  - **It follows the computer**, or is chosen in the settings; every window starts again with it. That is refused while files are not saved.
- **Consequences:** There are English and ten more: Spanish, German, French, Japanese, Korean, Brazilian Portuguese, Russian, Turkish, and Chinese in simplified and traditional characters. They were written by the model that wrote the app, and nobody who speaks them has read them yet; the traditional Chinese was made from the simplified. The page for phones has the same languages. It is served as it is written, so it looks its texts up while it runs, and a test finds one that is not looked up. What Octopus's server, the command line, agents, other programs and notifications say stays in English. Another language is one file for the app and one for the phone.

## ADR-081 The built-in browser is the user's own Chromium without its window

- **Date:** 2026-12-24. **Context:** rows O-E01 to O-E05: a browser that agents and the user share. A web view of the system differs on each platform, cannot be driven alike, and does not exist without the desktop app.
- **Decision:**
  - **Chrome, Edge, Brave or Chromium of the computer, started by the server without a window**, with a folder of its own for each profile, and driven through its debugging protocol on a loopback port that it picks itself. The app gets the picture of a tab and sends pointer and keys. So a tab is the same on every platform, outlives the app's window, and agents need no second browser. Nothing is shipped and nothing downloaded; without such a browser the app says which ones will do.
  - **A tab belongs to a project or to one workspace.** `octopus browser` finds it by the folder it runs in, and reaches no tab of another project.
  - **Read by names, used by names.** A snapshot is the page's accessibility tree with a name for each thing that can be used. A name that went away is refused and not guessed. `--expect-url` does something only while the page is the one that was meant.
  - **Pointing** sends an agent the element, its styles, where it comes from in the source when the page says so, a picture, and what the user wrote.
  - **Through a machine:** `octopus host proxy` opens a SOCKS proxy of `ssh` that lives as long as somebody holds its input. A browser of its own goes through it, so that `localhost` is that machine's and its cookies stay apart.
  - **Sleep:** a tab nobody looks at for four hours gives its memory back and comes again where it was.
  - **Cookies come from a file the user exported.** Octopus does not read the stores of other browsers: that would need their keys, and the same code would serve somebody who should not have them.
- **Consequences:** The debugging port has no password; programs that run as the user could use it, as they could read the browser's folder. `navigator.webdriver` stays true, so some sites refuse to sign a user in. Extensions, the password manager and passkeys need a window, which ADR-091 gives them. Choosing a file for a page works only there too. Sound is off. A picture every few milliseconds costs more than a web view would, so only tiles that can be seen get one.

## ADR-082 Other apps: read by their accessible names, allowed one by one

- **Date:** 2026-12-24. **Context:** row O-G04. An agent sometimes needs an app that has no command and no web page.
- **Decision:**
  - **Accessibility first.** UI Automation on Windows, the accessibility of macOS, AT-SPI on Linux. A window is read as text in which everything usable has a name; pressing and filling goes by these names and works behind other windows. A picture of the window can be taken too. The user keeps the pointer and the keyboard.
  - **The real pointer and keyboard only with `--front`**, for what has no names. The user is asked for that apart from the app itself.
  - **A small helper in what the system has:** C# in Windows PowerShell, JavaScript for Automation, Python with the desktop's bindings. It gets one JSON line for each question and ends after five idle minutes. So Octopus stays free of `unsafe` code and ships no second program.
  - **Asked for each app and each project the first time**, in a card that takes no focus and whose buttons cannot be pressed for the first moment, so that nobody answers it by typing on. A yes holds until Octopus closes, or always. The user sees and takes back every answer in the settings. Terminals, password managers and system settings carry a warning that says what an agent could do there.
  - **Never:** Octopus itself, and keys that close or leave an app or lock the computer.
  - An administrator can switch it off for all (`computer` in the policy of ADR-057).
- **Consequences:** This keeps an honest agent within what it was allowed. It is no wall: an agent runs as the user, and whoever can read the server's token can answer for the user. macOS asks the user for its own two permissions. Under Wayland there are names but no pointer, keys or pictures. Apps that draw everything themselves show little to read.

## ADR-083 Phones through the tools that make their apps

- **Date:** 2026-12-24. **Context:** row O-G05: try an app on an emulator, and let an agent do it.
- **Decision:** `adb` and `emulator` of Android's kit, and `simctl` of Xcode, as they are on the computer. A phone is a tile with its picture, in which one taps, swipes and types; agents use the same phone with `octopus phone`, by names from its accessibility tree or by places from 0 to 1. An emulator needs no permission. A real phone on a cable is somebody's own, so the user is asked as for an app.
- **Consequences:** Pictures come one by one, a few in a second: enough to try an app, not to judge an animation. Apple's tools neither tap nor read, so a simulator is started, seen and given apps and addresses here, and tapped in its own window, by an agent through ADR-082. Android's reading waits until the screen is at rest.

## ADR-084 Windows machines over SSH: the shell that Git brings, in a line without quotes

- **Date:** 2026-12-25. **Context:** the rest of row O-I02. Everything `octopus host` does on a machine is a script for `sh`, and a Windows machine has none of its own.
- **Decision:**
  - **Git for Windows is what the machine needs**, besides the SSH server that Windows brings. Agents need Git anyway, and it comes with a shell and Perl. The scripts stay the same for every system; a part that goes before them gives Windows what differs: paths with a drive letter, arguments passed on untranslated, `ps`, and an end for a whole process tree.
  - **The user says that it is Windows:** `octopus host add NAME ssh user@host --windows`. A probe of a machine added without it says so. Guessing would cost each command another connection.
  - **One line, without quotes.** The server hands a line to `cmd` or to PowerShell, whichever the owner of the machine chose, and with a terminal it loses quotes on the way. So the script travels as base64 behind a Git alias that unpacks it, and nothing in it means anything to either shell. A line can have 8000 characters; a longer one is refused with that reason.
  - **A runtime is started by Windows, not by the connection.** What the SSH server starts ends with the connection, so WMI (`Win32_Process`) starts it.
  - **A terminal only where somebody looks.** `ssh` gets one only when the command here has one. With a terminal, the server of Windows reports success for a command that failed.
- **Consequences:** With PowerShell as the shell of the server, a command's failure is passed on, but not its exit code. A runtime there does not start again by itself after the machine restarts. In a path inside a project, a backslash or a colon is refused, as Windows takes one for a separator and the other for a hidden stream. Tested on GitHub's Windows machine with its real SSH server, with `cmd` and with PowerShell (workflow `windows-host`).

## ADR-085 Gmail and Google Calendar: the user's own app at Google, shown to a bot and not handed to it

- **Date:** 2026-12-24. **Context:** the rest of row O-H02. A bot that prepares the day needs mail and calendar, which are the most private things a user has.
- **Decision:**
  - **An app of the user's own at Google.** An app of Octopus's would need Google's yearly security assessment for reading mail, and would put its maker between the user and their mail. So the user makes a "Desktop app" client and signs in to it in the browser, with PKCE and an answer on a loopback address or pasted from another device.
  - **The narrowest permissions there are:** reading mail, reading events of calendars the user owns, and writing drafts only when the user ticks it. Google has no permission for drafts alone; the one for drafts can also send. Octopus says so before the sign-in and has no code that sends.
  - **Shown, not handed over.** Octopus reads the ten newest mails that the user's search finds and the events of the next days, and puts their text before the request. The bot gets no tool, no token and no search of its own, so words in a mail cannot make it look for other mails.
  - **Only for the owner.** Nothing of it is in a request whose answer goes to a chat, an issue or another person.
  - **Other people's words.** A run that was shown mail or events only looks until the owner approves, as for every request with words of others (ADR-052).
  - **Drafts** are parts of the bot's answer that Octopus finds and writes to Gmail itself. One that cannot be written stays in the answer with the reason.
  - **Two more schedules:** `mail: SEARCH` starts when mail comes that the search finds, `event: MINUTES` before an event starts. Octopus asks Google each minute while one of them is on. Each mail, and each event at its time, starts it once.
- **Consequences:** The user has some steps to do at Google once. While that app is in "Testing", Google ends each sign-in after 7 days; the form says so. Attachments and pictures are not shown. A mail is noticed within about a minute, while Octopus runs. Tested with a stand-in of Google; no real account was used.

## ADR-086 A phone on this computer now: through the relay, sealed between the two

- **Date:** 2026-12-25. **Context:** rows O-I03 and O-I07. A paired phone saw the cloud version and queued tasks (ADR-042). It could not reach a terminal, a chat, or changes that were not pushed.
- **Decision:**
  - **The relay the user has already passes the frames.** The computer connects out to it and waits, so nothing listens on the computer and no port is opened. The relay reads none of the frames and writes none down.
  - **A secret of its own for each phone.** `octopus cloud pair NAME --live` puts it in the pairing link and in this computer's keychain. The project's key does not open the connection, so other devices of the project cannot, and neither can the relay. A phone paired without `--live` has no such way.
  - **Keys for one connection.** Both sides make a P-384 key for it. The two results and the phone's secret make the AES-256-GCM keys (HKDF with SHA-384), bound to what both said first and to the phone's name. Recorded traffic stays closed when the phone's secret is lost later. Each frame is sealed with its number: one that is lost, repeated or moved ends the connection. Nothing is done for a phone until its first sealed frame opens.
  - **One project, and a list of what may be asked.** Terminals, chats, changes, files and pages of the paired project. Settings, keys, secrets and other projects are not on the list. This keeps mistakes small and is no wall: in a terminal the phone can do what the user can, and the pairing says so.
  - **A program apart from the server.** `octopus serve` keeps `octopus cloud live` running for each project with such a phone, and it asks the server as the app does. When it fails, the server does not.
  - **No more than the phone takes.** At most 2 MB wait for a phone; a program that prints more waits, as it does for a slow terminal. An answer holds at most 1 MB.
  - **Ends at once.** `octopus cloud live --remove NAME`, or Remove in the app, ends it on this computer without the relay. `octopus cloud unpair` ends the token at the relay as well, and the relay closes what is open.
  - **The terminal of the desktop app** (xterm.js, MIT) is served by the relay with the page. It writes its colours as a style sheet, so the page allows inline styles; scripts still come only from the relay's own files, and everything shown is set as text.
- **Consequences:** The relay serves the page that holds the phone's secret, so it must be one the user runs or trusts, as before. The phone needs Octopus running on the computer. One view has a terminal at a time: opened on the phone it leaves the app's tile, which offers to take it back. Other apps are not on the phone; the browser's pages and the agents' accounts came with ADR-090. An older relay must be updated first, and says so.

## ADR-087 What `ssh` asks is asked in the app, and one sign-in serves everything after it

- **Date:** 2026-12-25. **Context:** the rest of row O-I02. Octopus uses the system's `ssh`, which asks on a terminal: whether a host key is right, a passphrase, a password, a code, a touch of a key. The app has no terminal to ask on, so such machines worked only through an `ssh-agent`.
- **Decision:**
  - **`ssh` asks Octopus.** `SSH_ASKPASS` names Octopus itself, which passes the question to the app and the answer back. Nothing reads what `ssh` prints to guess a question.
  - **Only a sign-in that the user started raises a question.** Everything else that connects, such as a look at a machine's files, gets what is known already or nothing. So no question comes up out of nowhere, and none is answered by habit.
  - **A new host key is shown with its fingerprint** and accepted by the user alone. One that changed is refused, and no button accepts it.
  - **One connection for all.** On Linux and macOS the sign-in opens a connection that later commands share, so a code is asked once. Each forwarded port is carried by a client of its own over it, and ends with that.
  - **Passwords and passphrases stay in the memory of Octopus's server** until it ends or the user signs out, and only when the app asked for them. A code is never kept. None of them is in an argument, a file or a log.
- **Consequences:** The `ssh` of Windows cannot share a connection. There Octopus answers with the passphrase or the password it was given; a machine that wants a new code each time cannot be used from Windows. A touch of a key and Kerberos go through `ssh` as they are and were not tried with real hardware or a real domain. Tested with OpenSSH's server on Linux, and on GitHub's Windows machine with the server and the client of Windows.

## ADR-088 Copies of a machine image are machines of their own

- **Date:** 2026-12-25. **Context:** the rest of row O-I04. Whoever puts Octopus into a machine image starts many computers with one token of the API, one list of phones, and one name in the queue of jobs.
- **Decision:**
  - **`OCTOPUS_INSTANCE_ID`** is set to what each copy has for itself, such as the id its cloud gave it. When it differs from the last start, Octopus sets the old token and the phones with a live connection aside before it listens, and makes new ones. Without the variable nothing ever changes.
  - **The last five identities are kept** in `identity-backups`, so that a wrong id can be put right.
  - **A runtime adds a short form of the id to its name.** Two copies would take each other's jobs for their own otherwise. The id itself is not told.
  - **`octopus service reset-identity --yes`** does the same by hand, only while Octopus does not run.
  - **Graphics cards need no switch.** The browser that Octopus starts without a window draws with the card where there is one; this was measured. `OCTOPUS_BROWSER_ARGS` adds arguments for machines that need some, and leaves out those that would open the browser to others.
- **Consequences:** The key of a project's cloud stays in a copy: it is what makes it a device of the project. An image for others must not have joined a project.

## ADR-089 A machine for one workspace: the project's commands make it, and work lands from here

- **Date:** 2026-12-25. **Context:** the rest of row O-I01. An agent that needs more than this computer, or should be kept away from it, gets a machine of its own that goes when its work is done.
- **Decision:**
  - **Commands instead of providers.** `[[machines]]` in `.octopus/workspace.toml` names a command that makes a machine and one that ends it, and may name two that suspend and resume it. `create` ends with a line of JSON that says how to reach it by `ssh` or WSL. So any provider with a command line works, and Octopus holds none of their keys. A recipe without `destroy` is refused.
  - **They run on this computer, so only once trusted.** They are part of the file whose exact text the user allows (ADR-054). A machine keeps the commands it was made with: a file that changed since neither leaves it running nor ends it in another way.
  - **The workspace here stays the place work lands from.** Review, checks, conflicts and landing are the same as for every other workspace. What the agent did there is brought here: its commits, and its files as they are.
  - **Work travels as a bundle of git over the same `ssh`.** The machine gets no key to this computer, to the repository or to its host. Files that git ignores stay here, so an `.env` does not travel.
  - **Nothing is overwritten.** Octopus remembers the files as both sides last had them. When both changed since, they are merged; where they meet in the same lines, neither side is touched and it says who has to do what.
  - **A machine is not forgotten.** It is written down before the command that makes it starts. One that could not be ended stays in sight with the reason, also when its workspace is gone, because it may cost money. Taking it off the list is a step of its own that says so.
- **Consequences:** Work comes here about every half minute while somebody looks, and before landing, suspending and ending; what an agent did since is only there. Only agents and shells in a terminal work on such a machine; chats and Octopus's own runs stay on this computer. A task over several repositories stays here too. The first transfer holds the history of the project, up to 1 GB. The machine needs git and, for an agent, that agent and its sign-in. Tested with a stand-in for the provider and for `ssh`; no real account was used.

## ADR-090 The browser's pages and the agents' accounts on the phone

- **Date:** 2026-12-25. **Context:** what was left of row O-I07 after ADR-086: a look at a page of the project, and the choice of the account an agent starts as.
- **Decision:**
  - **The page stays on the computer.** The phone gets the picture that the app gets, over the sealed connection, and sends touches and text. Nothing of a page runs on the phone, so a page cannot reach the pairing, and `localhost` is the computer's.
  - **Touches are what a phone does.** A tap presses, one finger scrolls, two make the picture larger. Text is typed in a field below, since the phone cannot know what is under a finger on a picture.
  - **Phone size is a choice that is seen.** A page opened on the phone has the phone's size; one that was open keeps its own until the user switches. On the computer its tile shows that size and can change it back.
  - **The account alone.** A phone may choose which of the existing accounts an agent starts as, and sees how much of each one's limits is gone. How much an agent may do without asking, and signing in to an account, stay on the computer.
- **Consequences:** Pages of the project are on the phone with whatever they are signed in to. Files that a page gives, its console, and profiles are not. A choice of account holds for the computer too, for the next start; what runs goes on as it is.

## ADR-091 What needs a window gets one, and the profile comes back

- **Date:** 2026-12-25. **Context:** what was left of row O-E03. Extensions, saved passwords and passkeys belong to a browser with a window, and the built-in browser has none (ADR-081).
- **Decision:**
  - **The same profile, in the same browser, with a window.** From the menu of a page the user opens its profile in a window on the computer Octopus runs on. The pages of that profile sleep meanwhile, since two browsers cannot have one profile, and go on in their tiles when the window is closed, with what the window kept.
  - **Nothing drives the window.** It is started without a debugging port, so neither Octopus nor an agent sees it or what is typed there, and a site finds an ordinary browser. An agent that wants the profile is told that it is in a window. No command opens one, and a paired phone cannot.
  - **A page that asks for a passkey says so.** Without a window nobody could answer it, and the page would only seem to do nothing. A small script in the page notes the question, and the tile offers the window.
  - **Closing is asked, then done.** The app closes the window as its user would, so that the browser writes down what it has, and ends it only when it does not follow. It closes with Octopus too.
- **Consequences:** What was typed into the resting pages and not sent is lost, which the app says before. A site that keeps a sign-in only until the browser closes asks again. On a Mac a browser goes on without a window, so the button in the tile ends it. Passwords saved in the window are kept as the cookies are (`--password-store=basic`): safe from other people of the computer, not from programs that run as the user. Touch ID and the keychain of a Mac are not reached for the same reason; a security key or a phone is. A computer without a screen cannot open one. Tested with real windows on GitHub's Windows, macOS and Linux (workflow `browser-window`); no store was visited and no real passkey used.

## ADR-092 Every agent can chat: Octopus speaks ACP for those that do not

- **Date:** 2026-12-25. **Context:** chats (ADR-071) needed an agent that speaks the Agent Client Protocol. Claude Code and Codex do only through an adapter that few have installed, and Aider, Amp and Crush not at all, so the most used agents had a terminal and no chat.
- **Decision:**
  - **A bridge in Octopus itself.** `octopus chat-for <agent>` speaks ACP to the chat and runs the documented command of the agent for scripts once for each message, in the same conversation where the agent can go on with one. The chat does not know the difference. An adapter is still preferred when it is installed, because it can do more.
  - **Asking happens around a message.** Such a command cannot ask while it runs. With "Asks first", Octopus asks before a message whether the agent may change files for it; without that it only reads. What the agent was refused is asked after its answer, and it goes on with what was allowed. An agent that cannot be held to reading asks before every message.
  - **An approval is no wider than what was shown.** A command is passed on as allowed word for word. One with characters that the agent would read as a pattern is not: allowing it holds for that message alone, and the button says so.
  - **One switch and one plus.** The top of an agent's tile has a switch between Chat and Terminal, in place of two entries in menus, and a plus that opens one more chat as a tab beside it. A new chat gets a workspace of its own, so chats side by side cannot collide.
  - **A chat waits for its terminal.** What was said stays in a file of Octopus while the conversation is in the terminal, and is there again on the way back, unless another conversation was begun meanwhile. Agents that tell a conversation again do that instead. The files of the agents themselves are never read. Closing the terminal removes it.
- **Consequences:** Without an adapter an agent cannot ask a question in the middle of its work, and starts anew for each message, which takes a moment. What was said in the terminal is remembered by the agent but not shown in the chat. Tested with stand-ins that take the real options; no real account was used.

## ADR-093 Closed work opens again, and finding one's way in code without a language server

- **Date:** 2026-12-26. **Context:** a tab closed by mistake took a conversation with it. The editor knew one file at a time: no way to a definition in another file, no search by pattern, no schemas for JSON.
- **Decision:**
  - **What is closed is written down first.** The last twelve chats, agents and shells of a project are kept in Octopus's home, and Ctrl Shift T opens the last again: a chat from its own record, an agent by resuming its session, a shell in its folder. When its workspace was removed too, it is made anew from its branch. One in which nothing was said is not kept.
  - **Definitions are found by text.** A language server for every language, on every machine a project is on, would have to be installed, started and trusted. Instead a pattern knows how languages begin a definition, and the search that the app has anyway looks for it: the nearest file first, and only files of the same language. TypeScript's own service still answers inside one file, where it knows better.
  - **A file cannot make Octopus call somewhere.** A `$schema` may be any address, and opening a file must not be a request to it. Only SchemaStore, and what its list names, is ever asked, and nothing of the file is sent.
  - **Setups made for others work, with the same trust.** `conductor.json` and `.superset/config.json` are read when there is no file of Octopus's. Their commands wait for the user's trust in that exact text.
  - **Typing is guessed only where it is sure.** On another machine a letter is shown before the machine says it only at the end of a line that has already shown what was typed, on the normal screen, with a cursor. What is wrong goes away with the next answer. A line that shows nothing, such as one for a password, never begins to guess.
  - **Closing the window need not end the work.** On Windows Octopus stays in the tray. Linux may have none, and a window that cannot be found again is worse than a small one, so there it is minimized.
- **Consequences:** A definition that is written in an unusual way is missed, and two things of one name are both shown. The pattern search on another machine uses the `grep` there; one without Perl's patterns takes them as its own kind.

## ADR-094 At a limit another account goes on, and money that is left

- **Date:** 2026-12-27. **Context:** an account could be chosen for the next start (ADR-044), but a chat whose plan had nothing left stopped, and going on elsewhere meant telling it all again.
- **Decision:**
  - **The limit is read from what the agent says.** A notice of at most two lines that has the words of Claude Code or Codex for it counts. Longer texts do not, since an agent may quote such a line. The time in the notice is used when there is one, otherwise the account is left alone for an hour.
  - **The message is not lost.** It goes back to the front of the queue and the chat waits. If work had begun, the next account is asked to go on where it stopped, and not to do it all once more.
  - **The new account is told, not given.** A conversation belongs to the account it was held with. The next one gets what was said in the chat, from Octopus's own record. The files of the agents are never read or copied from one account to the other.
  - **Switching by itself is a choice, off at first.** Two plans of one person are theirs to use, but which account pays is the user's to say. Accounts that have nothing left are passed over, and when none is left the chat waits.
  - **Signing in stays with the agent.** The app opens a terminal with the command in it, and Enter is the user's. Octopus sees neither the password nor the token.
  - **Balances are asked for where a provider documents it.** DeepSeek, Moonshot and OpenRouter have an address for a key to ask what is left. Others have only pages behind a sign-in, or addresses that are not documented, and are left out. Nothing is asked in the background.
- **Consequences:** A notice in other words is not recognised, and the chat then stops as before. Agents in a terminal and Octopus's own runs do not switch by themselves. What another account is told is the talk, not the output of every tool. Tested with stand-ins; no real account was used.

## ADR-095 A pull request is judged in the app, and notes stay with a page

- **Date:** 2026-12-27. **Context:** a pull request could be opened and merged, but reading and judging somebody else's meant the forge's page. Notes on a web page were gone when the view changed.
- **Decision:**
  - **A review is one act.** Comments on lines are gathered and sent together with the verdict, bound to the commit that was read. If the branch moved since, the forge decides what still fits; nothing is guessed here.
  - **Approving needs no words, asking for changes does.** That is what GitHub asks for, and Octopus says it before anything is sent.
  - **It goes through `gh` and `glab`.** Octopus holds no login of a forge.
  - **Notes on a page belong to its tab.** They are kept by the server, so every window and an agent (`octopus browser notes`) see the same ones, and they go with the tab.
  - **A drawing is a picture beside the notes.** It is put on a picture of the page in the app, and the page itself is never changed.
- **Consequences:** Tested with stand-ins for `gh`; no review was sent to a real forge.

## ADR-096 The app's choices are a text file too

- **Date:** 2026-12-27. **Context:** choices were in the storage of the app's window. They could be neither kept with dotfiles nor shared between computers.
- **Decision:**
  - **`settings.json` in Octopus's home, one name a line,** with comments and trailing commas. A change replaces one value in the text and leaves all else as it is, so no comment is lost. The parser is small and our own: what is needed is where a value stands, which a reader of JSON does not tell.
  - **Three sides are compared:** the file, this window, and what both said the last time. So a change on either side is followed, and the file wins where both changed.
  - **The storage stays.** Every window reads it at once, and a file with a mistake, or none, takes nothing away. What could not be written is written later.
  - **The server keeps the text, the app knows the names.** Accounts, keys, folders, commands and permissions have no name there, so a shared file cannot loosen what an agent may do.
- **Consequences:** Custom terminal themes are not in the file, only the name of the chosen one. A change is seen within three seconds, not at once.

## ADR-097 Plugins are found in catalogs, and a release is exact

- **Date:** 2026-12-27. **Context:** a plugin was installed from an address one had to know, and its newer versions were found one by one.
- **Decision:**
  - **A catalog is a Git repository with one JSON file.** There is no service to run, and private ones use the Git access a computer has. None is there from the start: Octopus does not vouch for plugins it did not see.
  - **A release is a commit and the digest of the files.** Who can write to a plugin's repository, but not to the catalog, changes nothing for those who install from it.
  - **Newer versions are said, installed or ignored,** as the user chooses; the usual is to say so. One that wants to do more than the installed one always waits for the user, and one the user went back from is not offered again.
  - **One bad entry hides only itself,** and is named. A catalog out of reach keeps the list it had.
- **Consequences:** Whoever keeps a catalog is trusted with what it lists. Looking for news asks the hosts of the catalogs once a day.

## ADR-098 A conversation with a bot is where it is held

- **Date:** 2026-12-27. **Context:** a bot knew one row of requests from its owner, and of others the last few from the same person in the same place. Orca's bots have several chats, topics, replies that go on from an answer, files, Lark and iMessage.
- **Decision:**
  - **The owner's chats are kept apart by an id,** and a request recalls only its own chat. Memory, which the owner decides on, is shared by all.
  - **For others the place is the conversation.** A reply goes on from the message it answers, a thread from its last request, and a topic is a place of its own. Nothing is recalled that was not said where the asker reads it.
  - **A file is copied when the answer is written.** What the owner looked at is what is sent, whatever happens to the file later. It must be in the folder the bot worked in after links are followed, must not look like a secret by name or content, and always waits for the owner before it goes to somebody else.
  - **A role lets in, and is recorded.** Taking the role off the list stops what was asked through it. Roles are asked for only when the list has one and the person is not on it.
  - **Lark is asked for new messages, like every other service.** Its own way, a connection kept open or an address it calls, would need either its library or an open port.
  - **iMessage is read from the database of Messages, without the right to write,** with the `sqlite3` of the Mac. Words and addresses are given to `osascript` beside the script, never in it. It listens only to those who are named, since it would otherwise hear everybody who writes to the user.
  - **A schedule that did not run is made up for once,** with the time it was due and what came with it.
- **Consequences:** Tested with stand-ins for every service, and iMessage with stand-ins for the two programs of the Mac; no message was sent through a real one. A message that arrives within the same second on Lark is told apart by its milliseconds.

## ADR-099 An agent CLI can be a worker of the Orchestrator

- **Date:** 2026-12-27. **Context:** workers were models that Octopus drives itself. Orca's orchestration gives work to any agent CLI, and people pay for Claude Code and Codex by plan.
- **Decision:**
  - **A worker is a name:** `provider/model`, or `agent/codex:model@effort`. The same line is used in the settings, on the command line and by the Orchestrator, and it is kept with each attempt.
  - **The work is the same for both.** Copy, checks, evidence, merge and conflict detection do not know who worked. So an agent that says it is done is believed as little as a model.
  - **The user decides who may work.** The Orchestrator chooses only among the usual worker and those the user listed. When one is taken off the list, items planned for it go to the usual worker. Only an item the user planned may name anybody.
  - **A worker cannot name another.** What it delegates goes to the usual worker.
  - **An agent has no line to the board.** It is not given Octopus's message tools, and is told to end with a question when it cannot go on.
  - **Agents work on this computer only.** On the user's other machines a worker has no key and no login, and a model reaches it through this computer; an agent would need its own login there.
  - **Agents that already run in a terminal are not used as workers.** They work in a folder of the user's with a conversation of their own, and two pieces of work there would collide.
- **Consequences:** Limits on model calls do not hold for an agent, which is bound by minutes only. Its cost is known only where the agent tells it.

## ADR-100 What an MCP server shows is in the chat

- **Date:** 2026-12-27. **Context:** with MCP Apps (SEP-1865, version 2026-01-26) a tool can name a page that shows its result. Agents over ACP do not pass such pages on.
- **Decision:**
  - **The bridge sees it.** Agents reach MCP servers through Octopus's bridge (ADR-070), so it tells the server that pages are shown, reads the page of a tool that was used, and writes both down for the chat. This works with every agent that is given the servers, and none has to know of it.
  - **A page uses the server the agent has.** What a server keeps in memory is then the same for both. When the agent sleeps, the server is started for the one question.
  - **The page has no origin and no token.** It is in a sandboxed frame with a policy of its own, and reaches only the hosts that its server names.
  - **The user decides on what leaves it.** Messages, links, and tools that do not say they only read are asked about. A chat with full rights is not asked about tools.
  - **What a page tells of its state goes with the user's next message,** once, and marked as coming from the page.
  - **Tools for the page only are kept from the agent.**
- **Consequences:** Servers that an agent has in its own settings go past the bridge, and show nothing. Terminals show no pages.

## ADR-101 An agent CLI can plan, and the Orchestrator talks with its user

- **Date:** 2026-12-27. **Context:** the Orchestrator and RSI needed a model with an API key to plan, while ADR-099 let people who have only a plan of Claude Code or Codex do the work. Used for a day, the Orchestrator also forgot its conversation at each start, gave up at the first failed call, stood still while it thought, and could not take work back.
- **Decision:**
  - **An agent stands in for a model.** It is asked in the mode Octopus uses for reviews, in which it can read and nothing else, and answers with one JSON object: what it says, and which of the planner's tools it calls. The tools are run by Octopus, with the limits they have for a model. Only agents that have such a mode can plan: Claude Code and Codex.
  - **An answer that cannot be read is asked for once more.** Words without an object are an answer too.
  - **A copy gets what the project needs to run.** Ignored files the user's workspace file names are copied, and installed packages (`node_modules`, `vendor`, `.venv`) are linked, not copied. What is in a linked folder is never taken for a change by the worker.
  - **Work without a check waits for the user.** Where the user allowed no command, the Orchestrator may plan work all the same, and nobody but the user brings it in.
  - **The conversation is kept.** It goes on after a restart. When it grows too long, results that can be read again are left out first.
  - **A question ends the turn.** The Orchestrator is not called again before the answer, since it could only guess.
  - **A failed call is tried again,** three times and with growing waits, when trying again can help. Workers go on meanwhile, as they do while it thinks.
  - **The user can send work back,** also work that waits for approval or was dropped, with a word about it. The next attempt is shown the words and what was changed before.
- **Consequences:** An agent that plans can read what its program may read, which can be more than the project. Its tokens are not counted against the Orchestrator's budget, only its calls are. A worker that writes into a linked package folder writes into the project's own. Tested with a stand-in for the agent, from the first word to the finished project; no real agent was asked.

## ADR-102 What helps to write and read a chat

- **Date:** 2026-12-27. **Context:** Chat is the usual way to work in Octopus. The desktop apps of Claude and Codex, Orca and T3 Code have small things around the message box that were missing here.
- **Decision:**
  - **What is typed is never lost.** A recalled message replaces only an empty box or another recalled one. Going back to an earlier message puts a draft aside first.
  - **Files that are not of the project go beside Octopus's own,** in a folder for each chat, and the message names them by path. A chat may name only its own: the server checks the real path, so another chat's files and links that lead elsewhere are refused. Claude Code is given that folder with `--add-dir`; others ask when they want to read it.
  - **Going back begins the agent's conversation anew.** No agent offers to cut its own record at a message, so it is told what was said until there, as after a change of account. Files are not turned back, because other agents and the user may have changed them since, and the chat says so. The conversation as it was is kept as a closed chat with an id of its own.
  - **Another chat is named with the command that reads it,** not with its text: the agent reads as much of it as it needs.
  - **Only voices of this computer read aloud.** The others send the text to a service.
  - **Fewer steps never hide a question or a failure,** except where the user asks for answers only; then questions still show.
- **Consequences:** Files given to a chat are removed a week after the last one, once the chat is closed. A conversation that is told again uses more tokens than one the agent remembers.

## ADR-103 Director is called Octopus

- **Date:** 2026-12-27. **Context:** the user renamed the product. Versions 0.1.0 and 0.2.0 were published under the old name, and people have projects, keys and settings from them.
- **Decision:**
  - **One name everywhere it is said or typed:** the app, the command `octopus`, the crates, the folder `.octopus`, the variables `OCTOPUS_*` and the repository.
  - **What is there is carried over, once and without a question.** The user's folder is renamed at the first start, the app's own pages with it, and choices in the browser's storage get their new names. A key is read under the old service name and stored under the new one.
  - **What protects holds under both names.** Policies in `.director/policies` and an administrator's policy at its old place still count, and agents cannot write to either folder. Otherwise a rename would have switched rules off in silence.
  - **Old variables are named, not read,** with `DIRECTOR_HOME` as the exception, since a wrong folder looks like lost work.
  - **What is written into sealed data stays.** The salt of the encryption still has the old word in it: with another, nothing sealed before could be opened.
  - **The octopus stands where the brand does:** the icons, the head of the sidebar, the first screen. Elsewhere it would be decoration.
- **Consequences:** `director update` of 0.2.0 looks for files with the old name and finds none in later releases, so those who have it download Octopus once by hand. Octopus Deploy's command is called `octopus` too and uses `OCTOPUS_*` variables; on a computer with both, the one that comes first in `PATH` is started.

## ADR-104 RSI keeps at a goal by itself

- **Date:** 2026-12-27. **Context:** RSI ran one cycle and stopped. Codex has a persistent mode since GPT-6.3 Astra ([persistent reasoning](https://developers.openai.com/api/docs/guides/persistent-reasoning), [long-running work](https://learn.chatgpt.com/docs/long-running-work)): a goal is worked on for up to 24 hours without the user. The user asked for the same here.
- **Decision:**
  - **A goal has a turn of 24 hours,** and only the user begins another: by a word after its answer. What RSI does, a rest, a restart or a word in between do not move the end. An experiment that is under way at the end is still judged; none is begun after it.
  - **It decides itself after each cycle** whether to go on, to rest until something outside has happened, to ask the one thing only the user can decide, or to end with an answer. Each cycle begins with the best that was reached.
  - **A rest costs nothing.** No model is called while it waits. A word wakes it.
  - **The goal is in the archive, not in a process.** Whoever works on it says so every few seconds. The server starts somebody when nobody does, so a restart or a crash loses at most the experiment under way, which counts as cut off and not as a failed idea.
  - **What fails is tried again later,** after 2 to 60 minutes, and asked about after that. At the limit of a plan it rests until the limit ends.
  - **It gets no rights from being alone.** Measures, protected paths, copies and the user's say over what is applied are those of a single cycle.
  - **One switch, on RSI's tile.** Codex has a setting that shows a switch; two controls for one thing would be one too many here. It is off at first, and says that it can use much more of a plan.
- **Consequences:** While it is at a goal, the setup cannot be changed, but the goal can. Stopping its run pauses the goal, since it would be started again otherwise. Tested with a stand-in for the agent; no real agent was left working for a day.

## ADR-105 Chats are led from the command line as well

- **Date:** 2026-12-27. **Context:** In [Herdr](https://herdr.dev) an agent runs others: it starts them, sends them text, waits for their state and reads their screen. Octopus had this for agents in terminals, through the stand-in for tmux, and not for chats, which are the usual way to work here.
- **Decision:**
  - **`octopus chat` is a thin client of the API the app uses.** Three routes are new: every chat with how it stands, what was said last, and a request that waits until a chat is done or asks. There is no second way to run an agent.
  - **States and answers, not screens.** A chat knows when a turn is over and what was asked, so nothing has to be guessed from what a terminal shows.
  - **A chat is named by its id, the start of it, or its title.** If two fit, it is refused with the ids: words must not reach the wrong agent.
  - **An agent does not allow what another agent asks.** `reply` refuses that where `OCTOPUS_CHAT` or `OCTOPUS_AGENT` says that an agent calls it, and `new` has no option for more rights than the user gave the agent. This keeps honest agents to it. It is no wall: a program of the same user can read the token and call the API.
  - **`octopus notify` is held to ten a minute,** and goes away as "needs you" once it is read, as nothing else would settle it.
- **Consequences:** Without a running Octopus the commands say so and do nothing. Chats on another machine are not reached with them.

## ADR-106 Chats that are over settle by themselves

- **Date:** 2026-12-28. **Context:** T3 Code puts a thread away after a week, or when its pull request is merged. In Octopus every chat stayed open until the user closed it.
- **Decision:**
  - **Off until the user wants it,** after a number of days, on a merge, or both. A chat that disappears without having been asked to looks like lost work.
  - **It is closed as the user would close it,** and is opened again from the same list, which now holds 100 instead of 12 for each project.
  - **Only the conversation is put away.** Its workspace stays, with whatever is in it.
  - **A chat with something open stays:** one that works, asks, is paused, is at a limit or has a message waiting.
  - **A merge counts** if it is of the newest pull request of the branch, came after the chat's last turn, and nothing in the workspace is unsaved. Without a forge, or offline, only the days count.
  - **One that is opened again is wanted.** Its days begin anew, and a merge no longer closes it.
- **Consequences:** The server looks every five minutes, so nothing settles while Octopus is closed. Looking for merges asks the forge for its latest pull requests, for each project with a chat at rest in a workspace.

## ADR-107 Runs share a process, and memory is given back

- **Date:** 2026-12-28. **Context:** Twenty agents of Octopus held 190 MB, and [jcode](https://github.com/1jehuang/jcode) does the same work in a third of that. Its sessions are tasks of one daemon; ours had a process each, with a runtime, connections and a heap of its own. How both were measured is in [MEMORY_USE.md](MEMORY_USE.md).
- **Decision:**
  - **The runs a server starts share one process** (`octopus runs`, not shown in the help). It is started for the first run, told of the others on stdin, and ends after the last. It is not the server: runs go on when the server ends, as before.
  - **Each run is on its own in it.** It has its log, its arguments, its exit code and its cancellation. One that breaks ends with code 101 and takes no other along.
  - **What leads others keeps a process of its own:** the Orchestrator, whose workers shared one already, and RSI. So does `octopus run` on the command line.
  - **What a run says goes to where it belongs,** through `octopus_core::say`: on the command line to the terminal, in the shared process to the log of the run. A `println!` on the way of a run would be lost there.
  - **A database connection that rests for three seconds is closed.** Each took 0.4 MB and a thread while its agent waited for a model. The next use opens one in about a millisecond.
  - **On a Mac, Octopus asks for the sparing mode of the system's allocator** (`MallocSpaceEfficient`). It gives back what was let go; otherwise 25 of 33 MB of the shared process were such leftovers. It can only be chosen at the start of a program, so `serve`, `run`, `orchestrate` and `rsi` start themselves anew with it, in the same process. What Octopus starts for the user, such as shells, agents and browsers, does not get the variable.
- **Not chosen:** mimalloc, which held 83 MB where the system's allocator held 57. A cap on the runs of a process: it would bring back the cost, and a run that breaks does not end it.
- **Consequences:** If the shared process itself is killed, for example by the system for want of memory, all its runs end; each says so in its log, and the server's log says how it ended. `pid` of a run in the API is that of the shared process, so it must not be used to stop one run; the API to cancel is. The variable is not documented by Apple; a system without it ignores it, and `limits.json` would show it.

## ADR-108 Claude gets its thinking back, and its conversation is cached

- **Date:** 2026-12-28. **Context:** Claude's newer models think before they answer, whether asked to or not, and the thinking comes back in sealed blocks. Octopus threw those away, so in the middle of a task the model no longer knew why it had made its last call. It also cached only the system prompt, so each call paid in full for the whole conversation. Keeping the blocks is not enough: Claude Sonnet 5.6 and its siblings [refuse a request](https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks) in which anything before a block has changed, and Octopus does change things. It hides old tool output, shortens long orchestrations, changes tools when a run escalates, and lets the user change the model of a chat.
- **Decision:**
  - **A block is kept as it came,** in its place among text and calls, also in saved conversations and on the way to workers on other machines. It is not part of the answer, is never shown and is in no journal.
  - **Octopus seals each block too:** with a hash of the endpoint and of all that was sent before it. When a request is built, a block goes along only where its seal still fits. So no caller has to know the rule, and a block never reaches another provider. What no longer fits is left out, which the API allows.
  - **Old tool output is hidden seldom once there is thinking:** when the conversation passes 300,000 characters (about 120,000 tokens), instead of after every eighth result. Each time costs the thinking that came after and most of the cache. Reading old output from the cache costs a twentieth of the input price.
  - **If the API refuses thinking all the same,** the call is made again without it, the run goes on without, and says so. A refused request costs nothing.
  - **The end of the conversation is marked for the cache** at each call, so that the next one reads all of it. A single question without tools is not marked: nothing would read it, and writing costs extra.
  - **What is written to the cache is counted apart,** at 1.25 times the input price. Only Anthropic charges for that, and only its adapter reports it, so there is no new price to give.
  - **A call that was cut off is not carried out.** The most an answer may have, 8192 tokens, now covers the thinking too. Where an answer ends there in the middle of a call, the model is told so and makes the call again in smaller steps. Calls before it in the same answer are whole, and count. This holds for every provider.
- **Not chosen:** Anthropic's own clearing of old tool results, which would keep the thinking valid. It is a beta, and could not be tried without the real API. The cache for an hour: writing to it costs twice the input price.
- **Consequences:** An agent holds its thinking in memory as well. A conversation with such blocks cannot be opened by an earlier version of Octopus. A pause of more than five minutes between two calls, such as for a long test, has the whole conversation written to the cache anew. All this was tested against a stand-in that refuses what the documentation says the API refuses, not against the API.
