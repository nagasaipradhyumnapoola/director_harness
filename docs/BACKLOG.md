# Backlog

Every requirement not yet complete, in one place (spec §129: "Maintain remaining requirements in a complete backlog"). Nothing here is marked done until it is built and tested. Last updated 2026-12-24.

Sources: the Orca parity matrix (`docs/ORCA_PARITY_MATRIX.md`, generated from its rows), the spec's acceptance tests (`docs/ACCEPTANCE.md`), and what was built but never run against the real service.

## Blocked on the user

| ID | What | Why it waits |
|---|---|---|
| B-01 | Licence | The project's licence is the owner's choice (ADR-011). Until then, cargo-deny does not check licences. |
| B-02 | Phase 1 benchmark run (SWE-bench) | Needs Docker or WSL2 with a container runtime, model API keys and a spending cap. The adapter is built and tested (`benchmarks/swebench`). |
| B-03 | §136 token efficiency on real models | Same keys and cap as B-02; the evaluation harness (`octopus eval`) runs it. |
| B-04 | Real cloud accounts | Provisioning, S3 storage and the relay were tested against stand-ins only (§149). |
| B-05 | Installer signing | Windows code-signing certificate, Apple Developer ID and notarization. Installers are built unsigned. |
| B-06 | First release | Pushing a `v*` tag publishes binaries and installers (`.github/workflows/release.yml`); it is the owner's call when. |

## Technical debt

| ID | What | Why it waits |
|---|---|---|
| T-01 | Replace `chrono` | Unmaintained (RUSTSEC-2026-0543), not vulnerable; ignored in `deny.toml` with this reason. Its RFC 3339 timestamps are in stored records and the API, so the replacement must read what is already stored. |
| T-02 | Only zbus 6.9 or later in the desktop app | RUSTSEC-2026-0724: on Linux another program of the same user can cut the app off from D-Bus, which ends its notifications and keeping awake until it starts again. zbus 5 has no fix, and keepawake 0.6 and tauri-plugin-notification 2 ask for it; ignored in `deny.toml` with this reason. When both have moved on, update them and remove the line. |

## Built, never run against the real thing

| ID | What | Tested with |
|---|---|---|
| R-01 | Every agent CLI launch (46 commands) | Stand-in programs |
| R-02 | Every model provider preset | Stand-in HTTP servers |
| R-03 | RSI cycles and held-out tasks | A scripted model and worker on real metric commands |
| R-04 | `octopus update` | A local stand-in of the releases API |
| R-05 | The release workflow | Not run yet (needs a tag or a manual run) |
| R-06 | Desktop app on macOS and Linux | Installers built by CI; not opened by hand |
| R-07 | Exported environment Dockerfile | Not built: Docker was not running |
| R-08 | GitHub, GitLab, Linear and Jira (`octopus pr`, `issues`) | Stand-in `gh` and `glab`, stand-in servers |
| R-09 | Bots on Telegram, Slack, Discord, GitHub and Linear | Stand-in servers and `gh` |
| R-10 | Notifications on a phone | A stand-in push service, and the page's own JavaScript in Node |
| R-11 | Six or seven real agent CLIs side by side in the app | Stand-in agents in real terminals and real Git workspaces |

## Spec acceptance tests without a passing test

| ID | Section | State |
|---|---|---|
| A-133 | §133 Visual correctness | Needs the browser and design-mode work (O-E rows) |
| A-136 | §136 Token efficiency | B-03 |
| A-141 | §141 Universal agent operation | Agents, BYOK models and local models run in one project separately; no single test runs them together with shared knowledge |
| A-162 | §162 Final Orca parity | The rows below |

## Orca parity rows not complete

### Blocked (1)

| ID | Orca feature | Gap and plan |
|---|---|---|
| O-I08 | Store distribution of mobile apps | Web client meanwhile |

### Missing (1)

| ID | Orca feature | Gap and plan |
|---|---|---|
| O-A06 | Antigravity accounts, per-account usage | Accounts once Antigravity documents a way to choose its folder |

### Partial (6)

| ID | Orca feature | Gap and plan |
|---|---|---|
| O-A01 | Preconfigured catalogue of agent CLIs with auto-setup: 46 launch commands in Orca's catalogue | Each agent tried for real: the launch is tested with stand-ins |
| O-A02 | Claude Agent Teams launch with native panes | Windows, where Claude Code keeps teammates in its own terminal; a run with the real Claude Code |
| O-A08 | Cursor CLI model selection and plan usage | Plan usage: the CLI shows it with `/usage` in its own terminal and documents no interface for other programs |
| O-A11 | Hibernation of idle agent terminals with auto-resume | OpenCode, Antigravity, Grok and Devin in terminals: they document no dependable way to learn which conversation a terminal is in |
| O-I02 | SSH targets: host-key check, passphrases, MFA, Kerberos, FIDO2, port forwarding, managed server, Windows hosts | From Windows, a machine that asks for a new code each time: its `ssh` cannot share a connection; Kerberos and FIDO2 tried for real |
| O-J07 | Install, auto-update, RC channel, Homebrew | A release: it needs the owner's keys, certificates and Homebrew tap |
