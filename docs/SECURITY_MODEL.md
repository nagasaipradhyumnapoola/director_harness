# Security Model and Threat Model (Phase 0)

Rust's memory safety does not make Director secure (spec §107). Enforcement lives in the kernel, outside anything an agent, skill, plugin, Orchestrator or RSI can edit.

## Assets
User source code · API keys and OAuth sessions · cloud credentials · project memory and conversations · evidence and evaluator definitions · the user's machine and accounts.

## Trust boundaries
1. **Kernel (trusted)** — permissions, budgets, state machine, Completion Gate, protected evaluators, audit log.
2. **Models and agents (untrusted proposers)** — can only request actions.
3. **External content (untrusted data)** — files, web pages, repos, skills, tool output, MCP results, other people's messages.
4. **External processes** — agent CLIs, shells, browsers: run with scoped OS permissions; Rust safety does not extend to them.
5. **Clients** — desktop, island, CLI, mobile: authenticated to the runtime by per-install/per-device tokens.

## Threats and controls (STRIDE-style)

| Threat | Example | Control | Phase |
|---|---|---|---|
| Prompt injection | README tells agent to exfiltrate `.env` | tool outputs tagged untrusted; permissions decided by kernel, not by model text; network allow-lists | 1 |
| Privilege escalation | agent edits its own permission config or a protected test | protected paths enforced in tool gateway; config outside workspace write scope | 1 |
| False completion | agent claims "done" with failing criteria | Completion Gate + evidence bound to version | 2 |
| Evaluator tampering | agent weakens a test to pass | protected evaluator definitions hashed; changes need user approval | 2 |
| Secret leakage | keys in snapshots, prompts, logs | OS keychain only; redaction on logs/evidence; secret scan before any upload | 1 / 9 |
| Runaway cost | infinite retry or worker spawning | budgets with parent carve-out; repeated-failure detection; emergency stop | 1 / 3 |
| Local API abuse | another local process drives the runtime | loopback only + random per-install token; no open ports | 1 |
| Malicious skill/plugin | skill script deletes files | package inspection, permission manifests, sandboxed execution, no silent exec bit | 4 / 10 |
| Duplicate execution | two devices resume same task | leases + fencing tokens | 9 |
| Supply chain | compromised crate/npm package | minimal deps, `cargo audit`/`cargo deny`, lockfiles, pinned CI | 1 |
| Benchmark integrity | reading hidden tests | gate restricted to developer-visible signals (ADR-007) | 1 |

## Defaults
- Workspace-scoped file access; writes outside the project need approval.
- Shell commands run in the project dir; destructive patterns (`rm -rf /`, force-push, credential files) require approval.
- Network off for tools by default in benchmark mode except the model provider.
- Telemetry off by default.
- Audit log of every permission decision, append-only.
