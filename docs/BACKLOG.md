# Backlog

Every requirement not yet complete, in one place (spec §129: "Maintain remaining requirements in a complete backlog"). Nothing here is marked done until it is built and tested. Last updated 2026-12-23.

Sources: the Orca parity matrix (`docs/ORCA_PARITY_MATRIX.md`, generated from its rows), the spec's acceptance tests (`docs/ACCEPTANCE.md`), and what was built but never run against the real service.

## Blocked on the user

| ID | What | Why it waits |
|---|---|---|
| B-01 | Licence | The project's licence is the owner's choice (ADR-011). Until then, cargo-deny does not check licences. |
| B-02 | Phase 1 benchmark run (SWE-bench) | Needs Docker or WSL2 with a container runtime, model API keys and a spending cap. The adapter is built and tested (`benchmarks/swebench`). |
| B-03 | §136 token efficiency on real models | Same keys and cap as B-02; the evaluation harness (`director eval`) runs it. |
| B-04 | Real cloud accounts | Provisioning, S3 storage and the relay were tested against stand-ins only (§149). |
| B-05 | Installer signing | Windows code-signing certificate, Apple Developer ID and notarization. Installers are built unsigned. |
| B-06 | First release | Pushing a `v*` tag publishes binaries and installers (`.github/workflows/release.yml`); it is the owner's call when. |

## Technical debt

| ID | What | Why it waits |
|---|---|---|
| T-01 | Replace `chrono` | Unmaintained (RUSTSEC-2026-0543), not vulnerable; ignored in `deny.toml` with this reason. Its RFC 3339 timestamps are in stored records and the API, so the replacement must read what is already stored. |

## Built, never run against the real thing

| ID | What | Tested with |
|---|---|---|
| R-01 | Every agent CLI launch (46 commands) | Stand-in programs |
| R-02 | Every model provider preset | Stand-in HTTP servers |
| R-03 | RSI cycles and held-out tasks | A scripted model and worker on real metric commands |
| R-04 | `director update` | A local stand-in of the releases API |
| R-05 | The release workflow | Not run yet (needs a tag or a manual run) |
| R-06 | Desktop app on macOS and Linux | Installers built by CI; not opened by hand |
| R-07 | Exported environment Dockerfile | Not built: Docker was not running |

## Spec acceptance tests without a passing test

| ID | Section | State |
|---|---|---|
| A-133 | §133 Visual correctness | Needs the browser and design-mode work (O-E rows) |
| A-136 | §136 Token efficiency | B-03 |
| A-141 | §141 Universal agent operation | Agents, BYOK models and local models run in one project separately; no single test runs them together with shared knowledge |
| A-157 | §157 Bots and automation | Automations are built; bots (O-H rows) are not |
| A-162 | §162 Final Orca parity | The rows below |

## Orca parity rows not complete

### Blocked (1)

| ID | Orca feature | Gap and plan |
|---|---|---|
| O-I08 | Store distribution of mobile apps | Web client meanwhile |

### Missing (37)

| ID | Orca feature | Gap and plan |
|---|---|---|
| O-A02 | Claude Agent Teams launch with native panes | Launch Claude Code team mode in split terminal panes once the terminal exists |
| O-A06 | Antigravity accounts, per-account usage | Accounts once Antigravity documents a way to choose its folder |
| O-A11 | Hibernation of idle agent terminals with auto-resume | Idle window per workspace; pause the process tree, resume the same session on return |
| O-B04 | Multi-repo projects and task folders with aligned worktrees, unified source control | Project groups over several repositories with one coordinated workspace |
| O-B05 | Quick Open | Command palette in the app |
| O-B07 | Session restore: worktrees, splits, scrollback, focused tab | Persist the app layout and terminal scrollback |
| O-B08 | Tabs, panes, splits, pinned boundaries, tab groups | Pane layout in the app |
| O-C03 | OSC 52 clipboard, inline images, kitty keyboard protocol | xterm.js addons |
| O-C04 | Drop files and screenshots into the terminal | Paste path or upload to remote host |
| O-C05 | Themes, Ghostty and Warp theme import, contrast | Theme import into the dark style |
| O-C06 | Shell choice, Windows admin mode, native key bindings, floating terminal | Shell settings; floating terminal window |
| O-D02 | Monaco editor: autosave, conflict detection, format on save, line endings, blame, changes view | Monaco in the app with conflict detection against on-disk changes |
| O-D03 | Markdown WYSIWYG with slash menu, callouts, wiki links, review annotations | Markdown editor |
| O-D04 | Viewers: HTML, Mermaid, PDF, images, audio, video, CSV/TSV editing, Jupyter | Viewer per file type |
| O-E01 | Built-in Chromium per workspace: scoped tabs, devtools, downloads, viewport emulation, link routing | Tauri webview tabs per workspace; previews of remote ports through the runtime |
| O-E02 | Browser automation for agents | Browser tool through the runtime (CDP) |
| O-E03 | Profiles, cookie import, identity, passkeys, password manager, extensions | Isolated profiles; cookie import from installed browsers with consent |
| O-E04 | Design Mode: click or annotate an element, send DOM, CSS, screenshot and notes to the agent | Element picker feeding the chat |
| O-E05 | Memory Saver, share page as artifact | Tab sleep; export snapshot |
| O-F02 | Annotate hunks and send one batched prompt to the agent | Line-anchored comments batched into a run |
| O-F05 | GitHub and GitLab PRs, stacked PRs, CI checks, issues, Projects, auto-merge | `gh` / `glab` backed review panel |
| O-F06 | Jira Cloud and Server | Jira connector |
| O-F07 | Linear issues, boards, agent CLI | Linear connector and CLI |
| O-F08 | GitHub CLI error triage and API budget | Arrives with O-F05 |
| O-G04 | Desktop computer use via accessibility trees and screenshots | Computer-use tool on Windows (UI Automation), macOS (AX), Linux (AT-SPI) |
| O-G05 | Mobile emulator control | Android emulator via `adb`; iOS simulator via `simctl` on macOS |
| O-H01 | Bots: create, give a job, schedule, groups, step in | Bots on top of runs and automations |
| O-H02 | Connectors: Slack, GitHub, Linear, Google, webhooks | Connectors through the user's own relay or runtime, never a Director-hosted service |
| O-H03 | Import bots from other apps | Importer for persona, memory and schedules |
| O-H05 | Bot use-case templates | Templates for the eight jobs |
| O-I11 | Mobile push notifications | Push through the user's relay or Web Push |
| O-J04 | Voice dictation | Local Whisper-class dictation into the composer |
| O-J05 | Plugins | Plugin API for views and commands |
| O-J06 | Floating workspace | Detachable workspace window |
| O-J07 | Install, auto-update, RC channel, Homebrew | Installers and signed updates |
| O-J08 | Managed configuration via OS policies | Policy file per OS read at start, locking settings |
| O-J13 | Localization | UI strings catalogue |

### Partial (32)

| ID | Orca feature | Gap and plan |
|---|---|---|
| O-A01 | Preconfigured catalogue of agent CLIs with auto-setup: 46 launch commands in Orca's catalogue | Each agent tried for real: the launch is tested with stand-ins |
| O-A03 | Permissions default per agent, autonomous launch defaults | full`; runs started with `--agent` use it unless told otherwise (ADR-044) |
| O-A04 | Claude Code: auto `~/.claude` setup, usage, subagent transcript navigation | Usage panel and subagent navigation in the app |
| O-A07 | Codex: per-tab server, nested Task subagents, restart chip, WSL | Per-terminal server and restart chip arrive with the terminal; WSL with O-I05 |
| O-A08 | Cursor CLI model selection and plan usage | Model picker and usage |
| O-A10 | Hermes agent, gateway, permission modes | ACP chat and gateway |
| O-A12 | Per-repo hooks, worktree setup hooks, CLAUDE.md / AGENTS.md, restart-safe status hooks | Status hooks for external agents |
| O-A13 | MCP servers: one list per host, sign in once, shared by every agent | list |
| O-A14 | Structured Chat UI for agents: inline visuals, slash skills, queued follow-ups, fork, plan mode, questions, chat/terminal handoff | ACP-backed chat for external agents with queue, fork, plan mode and terminal handoff |
| O-A15 | Session history across agents and computers, search, resume | Other agents' transcripts; search across paired hosts |
| O-A16 | Usage tracking: rate limits, reset timers, credits, multi-account, estimated cost | Rate-limit and reset polling for external agents where the vendor exposes it |
| O-A17 | Agent status indicators and dashboard with filters | Dashboard over every running agent, local and remote |
| O-A18 | Hand off a conversation to another agent | Handoff action between agents |
| O-B03 | `orca.yaml`: setup, archive, terminal defaults, issue commands | Terminal defaults and issue commands |
| O-B09 | Workspace status comments and card statuses from agents | `director` command for agents to post status to their task card |
| O-C01 | xterm.js terminal with panes, tabs, search, link actions, copy context, reset | Split panes; links; copying a selection as context for a chat |
| O-C07 | Resource Manager terminals, memory limits | Memory and processor use of terminals on other machines |
| O-F01 | Diff viewer: combined diffs, image comparison, HTML preview, whitespace, file tree | Image and HTML diffs, file tree |
| O-F03 | Line-level AI vs human attribution | Line-level blame over native versions |
| O-F04 | Stage, commit, force-push with lease, AI commit and PR text, Git Graph, conflict resolution | Git source-control panel for Git projects |
| O-G03 | Scheduled automations: cron and RRULE, prechecks, missed-run grace, session reuse | RRULE schedules, session reuse, automations in the app |
| O-H04 | Bot security: who can ask, untrusted content, secrets, revocation | Per-bot allowlist of requesters |
| O-I01 | Four ways to run: local, SSH, Remote Server, per-workspace Cloud VM | A machine per workspace; a run on a real account |
| O-I02 | SSH targets: host-key check, passphrases, MFA, Kerberos, FIDO2, port forwarding, managed server, Windows hosts | Windows as an SSH host; MFA and hardware keys are left to `ssh` and untested |
| O-I03 | Sessions survive app close; reconnect and restart | Reconnecting a terminal to a phone |
| O-I04 | Remote Orca Server, `orca serve`, as a service, GPU, machine images | GPU; machine images |
| O-I07 | iOS and Android apps: chat, files, diffs, source control, terminal, browser view, account switcher | Terminal in the web client (needs a live connection); store apps |
| O-J01 | Activity inbox of completions, blocking states and previews | Inbox view with read state |
| O-J02 | Notifications: pings, dock badge, sounds, per-workspace mute | OS notifications with mute rules |
| O-J03 | Settings panes: general, appearance, chat, git, terminal, agents, MCP, accounts, browser, voice, SSH, servers, shortcuts, plugins, experimental | Settings arranged by task, per the UI brief |
| O-J10 | Logs and troubleshooting | Log bundle export |
| O-J12 | First session: three agents racing on one task, pick a winner | Race mode across different agent CLIs with side-by-side diffs |
