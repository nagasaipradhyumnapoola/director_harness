# Architecture Decision Records

Format: context → decision → consequences. Status `accepted` unless noted. Date 2026-12-08 unless noted.

## ADR-001 Rust core, Tauri 2 shell, React + shadcn frontend
- **Context:** spec §7–8 mandates Rust-first; UI brief mandates shadcn.
- **Decision:** Rust (Tokio, Axum, SQLx/SQLite, Serde) for runtime and CLI; Tauri 2 for desktop; React + TypeScript + Tailwind + shadcn/ui for UI.
- **Consequences:** one binary for runtime + CLI; webview is the OS system webview (WebView2 on Windows), so the built-in browser feature needs separate evaluation (Chromium via CDP) in its phase.

## ADR-002 Orca is UI inspiration only (overrides spec §2, §5, §162)
- **Context:** spec asks for full Orca functional parity and forbids copying its interface. User decided: "Orca is only for UI."
- **Decision:** no Orca parity audit or matrix. Orca's layout and interaction conventions guide the UI (`docs/design/ORCA_UI_REFERENCE.md`); Director's visual style stays its own. Director's feature set is the spec's own §§ list.
- **Consequences:** R-096 dropped; acceptance test §162 removed from scope. Any Orca code reuse must keep MIT notices.

## ADR-003 Benchmark-first headless runtime
- **Context:** north-star goal is to top SWE benchmarks; benchmarks run headless in containers.
- **Decision:** `director run` (non-interactive, JSON result, evidence bundle) is a Phase 1 deliverable. Linux x86_64 build is a first-class target even though development is on Windows.
- **Consequences:** CI must build Linux binaries; no Windows-only assumptions in kernel or tools.

## ADR-004 Modular monolith, five crates to start
- **Decision:** `director-contracts`, `director-core`, `director-providers`, `director-tools`, `director-cli`. Split further only when a boundary has code.
- **Update 2026-12-08:** `director-agents` added in Phase 1 for external agent CLIs (ADR-012); it has code from day one.
- **Consequences:** fewer compile units early; clear contract crate shared by all clients.

## ADR-005 SQLite event journal as source of truth
- **Decision:** every state change is an append-only event (run id, sequence, idempotency key) written in the same transaction as the derived state. WAL mode. FTS5 for text search later.
- **Consequences:** crash recovery = replay; clients reconnect by sequence number.

## ADR-006 Context default = observation masking
- **Context:** The Complexity Trap (arXiv 2508.21433): masking old observations matches LLM summarization at about half the cost.
- **Decision:** Context Compiler masks stale tool outputs (keeps handles to full logs); LLM summarization only behind measured need.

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

## ADR-012 Universal agents: drive external agent CLIs, verify with Director's gate
- **Context:** spec §53–55 (external harness adapters); the user requires the agent CLIs Orca supports (Claude Code, Codex, Gemini, OpenCode, Cursor, Copilot, Grok, Qwen, Kimi, Goose, Aider, Amp, Droid, Kiro, Cline, Crush and others). Moved from Phase 6 to Phase 1.
- **Decision:** a data-driven agent registry (`director-agents`). Each entry declares how to detect the CLI and which integration tier it supports:
  1. **ACP** (Agent Client Protocol, JSON-RPC over stdio): one client covers every agent that speaks it.
  2. **Native headless JSON** (e.g. `claude -p --output-format stream-json`, `codex exec --json`): structured events.
  3. **Plain headless**: prompt in, text out.
  Director does not trust the external agent's "done". It snapshots the workspace before and after, bumps the workspace version when contents changed, and runs the same Completion Gate on the result.
- **Consequences:** the gate and journal work the same for native and external agents, which also gives evaluation Config B (same model inside its own harness, verified by Director). CLI flags drift between releases, so registry entries carry a `verified` flag and `director doctor` probes `--help` before use. Logins and subscriptions stay with each CLI; Director never reads their tokens (R-051).

## ADR-009 Status island is a separate always-on-top Tauri window
- **Decision:** frameless, transparent, non-focusable, click-through when collapsed, docked to top-centre; driven by runtime events.
- **Consequences:** must be tested on Windows, macOS, Linux (X11/Wayland behaviour differs).

## ADR-010 No ASCII art in UI
- **Decision:** user removed ASCII touches entirely. Agent-alive state uses pixel glyphs.

## ADR-011 Licence — **open**
- **Context:** public repository with no licence = all rights reserved by default.
- **Decision:** pending user choice (e.g. MIT, Apache-2.0, or proprietary).
