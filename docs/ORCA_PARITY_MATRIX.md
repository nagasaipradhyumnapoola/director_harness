# Orca parity matrix

Spec §5 and §162. Orca is the functional reference; its interface is not copied (Director keeps its own UI brief, `docs/design/UI_STYLE_PROMPT.md`). ADR-027 reinstates this audit, superseding ADR-002.

**Source.** Orca v1.4.304 (released 2026-12-10), MIT licence, https://github.com/stablyai/orca. Every page under `docs/site/content/docs/` (72 pages) was read for this matrix; the "Orca source" column names the page. Orca's code is not copied; if any is reused, its MIT notice goes with it.

**Status values.**
- **Implemented**: built and covered by a test in this repository.
- **Partial**: some of it is built; the gap says what is missing.
- **Missing**: not built yet; the phase says when.
- **Exceeds**: Director goes beyond Orca here.
- **Equivalent**: Orca depends on its own hosted service or another product; Director provides an independent equivalent the user owns.
- **Blocked**: needs something outside this repository (an app-store account, a paid service); the blocker is named.

**Columns.** Platforms are Windows, macOS and Linux unless stated. "Phase" is the Director phase that builds the gap (`docs/IMPLEMENTATION_PLAN.md`). Verification evidence is the named test once the row is Implemented; it is filled in as rows close, and §162's final pass checks every row.

Orca read: 2026-12-10. Director's column last updated: 2026-12-24.

## A. Agents

| ID | Orca feature (source) | Director today | Gap and plan | Phase | Acceptance test |
|---|---|---|---|---|---|
| O-A01 | Preconfigured catalogue of agent CLIs with auto-setup: 46 launch commands in Orca's catalogue (agents/supported; `tui-agent-config`) | Partial: every Orca agent is in the `director-agents` registry and starts in its own interface in a terminal, here or on a connected machine, with its first prompt; 15 also run headless or over ACP | Each agent tried for real: the launch is tested with stand-ins | 9 | `every_orca_agent_is_in_the_registry`, `agents_get_their_first_prompt_and_nothing_is_sent_for_the_user` |
| O-A02 | Claude Agent Teams launch with native panes (agents/supported) | Missing | Launch Claude Code team mode in split terminal panes once the terminal exists | 10 | team launch opens one pane per member |
| O-A03 | Permissions default per agent, autonomous launch defaults (agents/supported, model/agents-sessions) | Partial: `director agents set ID --permissions edits|full`; runs started with `--agent` use it unless told otherwise (ADR-044) | Agent terminals in the app start with the mode | 10 | `an_account_is_a_folder_passed_by_the_cli_s_own_variable` |
| O-A04 | Claude Code: auto `~/.claude` setup, usage, subagent transcript navigation (agents/claude-code) | Partial: sessions import and resume with the original model; subagent transcripts read | Usage panel and subagent navigation in the app | 10 | subagent transcript opens from its parent |
| O-A05 | Account hot-swap for Claude Code and Codex without re-login (agents/codex-hot-swap) | Implemented: an account is a folder passed with `CLAUDE_CONFIG_DIR` or `CODEX_HOME`; `director agents login|set|accounts`; runs and agent terminals use the chosen one; Director never reads the CLI's tokens (ADR-044) | None | 10 | `an_account_is_a_folder_passed_by_the_cli_s_own_variable` |
| O-A06 | Antigravity accounts, per-account usage (agents/antigravity-accounts) | Missing: Antigravity documents no configuration-folder variable, so the account model of O-A05 cannot reach it (ADR-044) | Accounts once Antigravity documents a way to choose its folder | 10 | switch account changes the next launch only |
| O-A07 | Codex: per-tab server, nested Task subagents, restart chip, WSL (agents/codex) | Partial: Codex runs headless and its sessions resume | Per-terminal server and restart chip arrive with the terminal; WSL with O-I05 | 9 / 10 | Codex launches inside a WSL host |
| O-A08 | Cursor CLI model selection and plan usage (agents/cursor-cli) | Partial: runs headless | Model picker and usage | 10 | chosen model is passed to the CLI |
| O-A09 | GLM and other model backends through agent harnesses (agents/glm-agent) | Exceeds: Director's own runtime reaches any OpenAI-compatible, Anthropic, local or subscription model directly | Document per-agent backend settings | 10 | GLM run through Director's runtime |
| O-A10 | Hermes agent, gateway, permission modes (agents/hermes) | Partial: registry entry with `hermes --tui` | ACP chat and gateway | 9 | Hermes listed and launchable |
| O-A11 | Hibernation of idle agent terminals with auto-resume (agents/hibernation) | Missing | Idle window per workspace; pause the process tree, resume the same session on return | 10 | idle agent sleeps and resumes its session |
| O-A12 | Per-repo hooks, worktree setup hooks, CLAUDE.md / AGENTS.md, restart-safe status hooks (agents/hooks-memory) | Partial: Director's own runs read `AGENTS.md` and `CLAUDE.md` into a pinned part of their context (8 KB each, a copy shown once); workspaces run trusted setup commands (ADR-043); project memory, policies and skills of Director's own | Status hooks for external agents | 10 | `the_repository_s_instructions_reach_director_s_own_runs` |
| O-A13 | MCP servers: one list per host, sign in once, shared by every agent (agents/mcp-servers) | Partial: `director mcp add|list|remove` keeps one list in Director's home; runs give it to ACP agents and Claude Code, with variables passed by name and never written down; reviews get none (ADR-045) | Other agents' own config files, agent terminals in the app, OAuth sign-in kept in the keychain | 10 | `one_list_reaches_every_agent_without_values_on_disk` |
| O-A14 | Structured Chat UI for agents: inline visuals, slash skills, queued follow-ups, fork, plan mode, questions, chat/terminal handoff (agents/native-chat) | Partial: Director's chat view drives its own runtime; ACP client exists | ACP-backed chat for external agents with queue, fork, plan mode and terminal handoff | 10 | queued follow-up runs after the current turn |
| O-A15 | Session history across agents and computers, search, resume (agents/session-history) | Partial: Claude Code and Codex find, search, import, resume | Other agents' transcripts; search across paired hosts | 9 / 10 | resume a Gemini session; search a remote host |
| O-A16 | Usage tracking: rate limits, reset timers, credits, multi-account, estimated cost (agents/usage-tracking) | Partial: Director's own runs record tokens and estimated cost; status island warns on limits | Rate-limit and reset polling for external agents where the vendor exposes it | 10 | reset timer shown for a limited account |
| O-A17 | Agent status indicators and dashboard with filters (model/agents-sessions) | Partial: "Running" lists agents over all projects, here and on machines, by state, with search and filters for project, place and agent (ADR-060) | Filter by the state of a pull request | 10 | `the_dashboard_lists_agents_here_and_on_two_machines` |
| O-A18 | Hand off a conversation to another agent (agents/codex) | Implemented: "Hand over" on a tile gives another agent what was said and done, shown to the user first (ADR-056) | None | 10 | `three_race_and_the_one_that_is_picked_lands` (reads a run's), `the_last_conversation_in_a_folder_is_found` |

## B. Workspace model

| ID | Orca feature (source) | Director today | Gap and plan | Phase | Acceptance test |
|---|---|---|---|---|---|
| O-B01 | One git worktree per task, background creation, start-from picker, branch naming, cleanup (model/worktrees) | Implemented: `director workspace new|list|remove` makes git worktrees on their own branches in Director's home, removes them and their merged branches, keeps unmerged ones (ADR-043); native copies remain for workers | Background creation and start-from picker in the app | 10 | `workspaces_get_copies_links_and_trusted_setup` |
| O-B02 | Shared directories and copied gitignored files, `.worktreeinclude` (model/worktrees, model/orca-yaml) | Implemented: `copy` (and `.worktreeinclude`) and `share` in `.director/workspace.toml` (ADR-043) | None | 10 | `workspaces_get_copies_links_and_trusted_setup` |
| O-B03 | `orca.yaml`: setup, archive, terminal defaults, issue commands (model/orca-yaml) | Implemented: `.director/workspace.toml` with setup and archive commands, terminals to open and the text for issues, used only once the file is trusted (ADR-043, ADR-056) | None | 10 | `workspaces_get_copies_links_and_trusted_setup`, `a_workspace_opens_its_own_terminals_once_the_user_allows_them` |
| O-B04 | Multi-repo projects and task folders with aligned worktrees, unified source control (model/multi-repo-projects) | Partial: one task over up to six repositories, in a folder with a worktree of each, landing in all or none (ADR-059) | Saved groups of repositories; the Review page over all of them at once | 10 | `one_agent_changes_two_repositories_in_one_task` |
| O-B05 | Quick Open (Cmd-P), omnibox, worktree jump palette (model/quick-open) | Implemented: search over projects, agents, pages, actions and files with Ctrl+K, files alone with Ctrl+P (ADR-055) | None | 10 | `keys.test.ts`; checked by hand in the app |
| O-B06 | Environment variables and secrets from OS keychain, AWS Secrets Manager, 1Password (model/secrets-and-environment) | Implemented: model keys and project environment variables in the OS keychain, or as references to 1Password (`op://`) and AWS Secrets Manager (`aws-sm://`) fetched with the user's own `op` and `aws` each time something starts (ADR-041); handed to local terminals and `director secrets run`; to agents, to the checks of unattended runs and workers, and to other machines only when marked (ADR-038) | None | 9 | `a_secret_reaches_the_terminal_and_nothing_else`, `values_stay_in_the_keychain_and_agents_get_only_what_is_marked`, `the_checks_of_a_run_get_secrets_and_nothing_else_does`, `a_runtime_verifies_with_a_secret_and_the_cloud_never_sees_it`, `a_secret_kept_in_a_secret_manager_is_fetched_when_needed`, `references_name_where_a_value_is_kept` |
| O-B07 | Session restore: worktrees, splits, scrollback, focused tab (model/session-restore) | Implemented: terminals go on without the app and come back with what they said; each project keeps the order, sizes and columns of its grid, and the app opens where the user was (ADR-055) | None | 10 | `a_client_that_returns_gets_what_it_missed_and_no_more`, `grid.test.ts` |
| O-B08 | Tabs, panes, splits, pinned boundaries, tab groups (model/tabs-panes-splits) | Partial: agents and terminals side by side in one grid, to drag, size and fill the page (ADR-055) | Tabs in a tile, and an editor beside a terminal | 10 | `grid.test.ts` |
| O-B09 | Workspace status comments and card statuses from agents (cli/worktree-checkpoints) | Implemented: `director note` leaves a line on the agent's own tile (ADR-056) | None | 10 | `a_note_shows_with_the_terminal_it_was_left_in` |

## C. Terminal

| ID | Orca feature (source) | Director today | Gap and plan | Phase | Acceptance test |
|---|---|---|---|---|---|
| O-C01 | xterm.js terminal with panes, tabs, search, link actions, copy context, reset (terminal) | Implemented: shells and agents side by side, local, over SSH and in WSL, with search, links, copy, a quote for another agent, and replay after a lost connection (ADR-055, ADR-056) | None | 9 (remote) / 10 (app) | `a_terminal_goes_on_without_its_client`, `crates/director-terminal/tests/terminal.rs`, `keyboard.test.ts` |
| O-C02 | Agent launch commands, Quick Commands (terminal) | Implemented: quick commands and agent launches saved by project (`director commands`, the API, the app's New terminal), run in a terminal in the project's folder, here or on a machine (ADR-047) | None | 10 | `a_saved_command_is_typed_and_run`, `quick_commands_are_kept_by_name_and_checked` |
| O-C03 | OSC 52 clipboard, inline images, kitty keyboard protocol (terminal) | Implemented: programs can copy but not read the clipboard, pictures, the first level of the kitty keyboard protocol (ADR-056) | None; sixel does not come through the console layer of Windows | 10 | `keyboard.test.ts`; pictures tried by hand |
| O-C04 | Drop files and screenshots into the terminal (terminal) | Missing | Paste path or upload to remote host | 10 | dropped image path appears |
| O-C05 | Themes, Ghostty and Warp theme import, contrast (terminal) | Missing | Theme import into the dark style | 10 | Ghostty theme imports |
| O-C06 | Shell choice, Windows admin mode, native key bindings, floating terminal (terminal) | Missing | Shell settings; floating terminal window | 10 | PowerShell and WSL shells selectable |
| O-C07 | Resource Manager terminals, memory limits (terminal, remote-servers) | Partial: the Resources dialog lists every running terminal with the memory and processor its programs use together, this computer's memory, and ends any of them; a terminal may have a memory limit: here Director ends it with all it started when they go over, on a machine a systemd scope holds it to the limit, and a machine without one refuses | Memory and processor use of terminals on other machines | 9 | `closing_ends_the_program`, `a_terminal_over_its_memory_limit_is_ended`, `memory_is_limited_or_refused` in §155 |

## D. Editing

| ID | Orca feature (source) | Director today | Gap and plan | Phase | Acceptance test |
|---|---|---|---|---|---|
| O-D01 | File explorer with live tracking, git status colours, drag-drop upload, remote download, folder search (editing/file-explorer) | Implemented: the Files view lists, previews, uploads (also by dropping files or whole folders), downloads, renames and deletes files of the project, searches it by name or text, and colours what git says changed, is new or is ignored, on this computer and on the machines it is on. Files up to 16 GB are streamed on this computer, up to 512 MB on another machine; one over 8 MB is downloaded, not previewed | Files over 512 MB on another machine | 9 (remote API) / 10 (UI) | `files_are_read_and_written_inside_the_project_only`, `files_are_found_renamed_and_deleted_inside_the_project_only`, `files_show_what_git_says_about_them`, `stays_inside`, `git_says_what_changed` in §155 (SSH and WSL) |
| O-D02 | Monaco editor: autosave, conflict detection, format on save, line endings, blame, changes view (editing/monaco) | Missing | Monaco in the app with conflict detection against on-disk changes | 10 | external change during edit is flagged |
| O-D03 | Markdown WYSIWYG with slash menu, callouts, wiki links, review annotations (editing/markdown) | Missing | Markdown editor | 10 | slash menu inserts a table |
| O-D04 | Viewers: HTML, Mermaid, PDF, images, audio, video, CSV/TSV editing, Jupyter (editing/viewers) | Missing | Viewer per file type | 10 | CSV edited and saved |

## E. Browser

| ID | Orca feature (source) | Director today | Gap and plan | Phase | Acceptance test |
|---|---|---|---|---|---|
| O-E01 | Built-in Chromium per workspace: scoped tabs, devtools, downloads, viewport emulation, link routing (browser/overview) | Missing | Tauri webview tabs per workspace; previews of remote ports through the runtime | 10 | preview of a dev server on a remote host |
| O-E02 | Browser automation for agents (browser/overview, cli/reference) | Missing | Browser tool through the runtime (CDP) | 10 | agent clicks and reads a page |
| O-E03 | Profiles, cookie import, identity, passkeys, password manager, extensions (browser/profiles) | Missing | Isolated profiles; cookie import from installed browsers with consent | 10 | two profiles keep separate cookies |
| O-E04 | Design Mode: click or annotate an element, send DOM, CSS, screenshot and notes to the agent (browser/design-mode) | Missing | Element picker feeding the chat | 10 | picked element's CSS in the prompt |
| O-E05 | Memory Saver, share page as artifact (browser/overview) | Missing | Tab sleep; export snapshot | 10 | sleeping tab restores |

## F. Review, Git and issue trackers

| ID | Orca feature (source) | Director today | Gap and plan | Phase | Acceptance test |
|---|---|---|---|---|---|
| O-F01 | Diff viewer: combined diffs, image comparison, HTML preview, whitespace, file tree (review/diff-viewer) | Implemented: the app's Review view shows one file or all of them together, staged or not, as a file tree, with or without space changes; pictures before and after side by side; an HTML page before and after without its scripts (ADR-051) | None | 10 | `review.test.ts`, `a_change_is_reviewed_commented_and_committed`; pictures and pages checked by hand in the app |
| O-F02 | Annotate hunks and send one batched prompt to the agent (review/annotate-ai-diff) | Implemented: comments on lines, in the app's diff or with `director comments`; all of them become one run, and each is found again when its lines moved | None | 10 | `two_comments_become_one_task_that_follows_its_lines`, `a_change_is_commented_committed_pushed_and_attributed` |
| O-F03 | Line-level AI vs human attribution (review/attribution) | Implemented: `director versions blame` and the app show for every line the version, and the person or agent, that wrote it | None | 10 | `lines_are_followed_to_the_version_and_author_that_wrote_them` |
| O-F04 | Stage, commit, force-push with lease, AI commit and PR text, Git Graph, conflict resolution (review/commit-push) | Implemented: `director git` and the app stage, commit, fetch, pull, push, replace a remote branch only when nobody changed it, draw the commit graph, settle conflicts, and draft commit and pull request text with a model or an agent | None | 10 | `a_change_is_staged_committed_pushed_and_a_conflict_settled`, `a_change_is_commented_committed_pushed_and_attributed` |
| O-F05 | GitHub and GitLab PRs, stacked PRs, CI checks, issues, Projects, auto-merge (review/github) | Partial: pull and merge requests with checks, stacks, opening, retargeting, merging and merging when ready, and issues, through `gh` and `glab` (tested with stand-ins); GitHub Projects are read with `director pr board` | GitHub Projects in the app, and moving their cards | 10 | `a_pull_request_shows_its_checks_and_limits_are_explained`, `a_merge_request_on_gitlab_shows_its_jobs` |
| O-F06 | Jira Cloud and Server (review/jira) | Implemented: Jira Cloud and Server with the user's own token; list, search, comment, move, and start an issue as a workspace linked to it (tested with a stand-in server) | None | 10 | `an_issue_becomes_a_linked_workspace`, `linear_and_jira_issues_are_listed_moved_and_commented` |
| O-F07 | Linear issues, boards, agent CLI (review/linear) | Partial: Linear issues with the user's own key, in the app and with `director issues`, which agents can call: list, search, comment, move, and start one as a workspace linked to it (tested with a stand-in server) | A board of the issues by state | 10 | `an_issue_becomes_a_linked_workspace`, `linear_and_jira_issues_are_listed_moved_and_commented` |
| O-F08 | GitHub CLI error triage and API budget (github-errors) | Implemented: failures of `git`, `gh` and `glab` are told apart (not installed, not signed in, no right, rate limit with the time it ends, protected branch, conflict, network) and say what to do; `director pr allowance` shows what is left of GitHub's limits | None | 10 | `failures_are_explained_with_what_to_do`, `a_pull_request_shows_its_checks_and_limits_are_explained` |
| O-F09 | AI code review | Exceeds: built-in CodeRabbit-style review (`director review`) | none | — | Phase 2 review tests |

## G. CLI and automation

| ID | Orca feature (source) | Director today | Gap and plan | Phase | Acceptance test |
|---|---|---|---|---|---|
| O-G01 | CLI: runtime, repos, worktrees, terminals, files, agents, chats, ports (cli/overview, cli/reference) | Implemented: `director` CLI for runs, sessions, versions, orchestrate, providers, skills, `runtime`, `host`; `director files` (ls, get, put, find, mv, rm), `director terminal` and `director ports` (list, forward) act on the project here, or with `--host` on its copy on one of the user's machines, with the same rules for what is inside the project | None | 9 | `the_same_commands_here_and_there` in §155 (SSH and WSL), `ports_here_lists_one_that_listens`, `paths_stay_in_the_project` |
| O-G02 | Orchestration: runs, tasks, supervised workers, messages, decision gates, recovery (cli/orchestration) | Exceeds: Phase 8 Orchestrator plans, delegates, supervises, integrates only verified work, recovers lost workers, checks from an allowlist, and runs workers on the user's SSH and WSL machines without giving them a model key (ADR-033) | Starting an orchestration from the app; other agent CLIs as workers | 9 | `phase9_hosts.rs` runs a worker over SSH and in WSL; `remote.rs` tests a machine that lies |
| O-G03 | Scheduled automations: cron and RRULE, prechecks, missed-run grace, session reuse (cli/automations) | Implemented: schedules as cron lines, recurrence rules, one time or a webhook, each in its timezone, with a precheck, a grace period, at most one run after missed windows and the agent's last session to go on with; `director automations` and the app's Bots page (ADR-046, ADR-052) | None | 10 | `rules_repeat_as_rfc_5545_says`, `times_follow_the_zone_through_daylight_saving`, `a_missed_window_runs_once_and_a_precheck_can_say_no`, `a_run_that_worked_leaves_its_session_and_a_failed_one_does_not` |
| O-G04 | Desktop computer use via accessibility trees and screenshots (cli/computer-use) | Missing | Computer-use tool on Windows (UI Automation), macOS (AX), Linux (AT-SPI) | 10 | agent reads an app's tree |
| O-G05 | Mobile emulator control (cli/overview) | Missing | Android emulator via `adb`; iOS simulator via `simctl` on macOS | 10 | screenshot from an emulator |
| O-G06 | Installable agent skills (cli/skills) | Exceeds: skill library with import, pin, trust, routing | Install-from-registry command | 10 | skill installed by name |
| O-G07 | Session search CLI (cli/reference) | Implemented: `director sessions search` | none | — | sessions tests |

## H. Bots and connectors

| ID | Orca feature (source) | Director today | Gap and plan | Phase | Acceptance test |
|---|---|---|---|---|---|
| O-H01 | Bots: create, give a job, schedule, groups, step in (bots/index) | Implemented: `director bots` and the app's Bots page: make one, ask it, schedule it, put bots in a room to hand work on, answer or stop it (ADR-052) | None | 10 | `a_bot_runs_a_scheduled_job_and_hands_work_on` |
| O-H02 | Connectors: Slack, GitHub, Linear, Google, webhooks (bots/connectors) | Partial: Telegram, Slack, Discord, GitHub and Linear, and signed webhooks through the user's relay (ADR-052); tested with stand-ins | Google mail and calendar; replies inside a Slack thread | 10 | `a_bot_answers_those_on_its_list_on_telegram_slack_and_discord`, `a_signed_call_starts_work_and_no_other_does`, `a_call_at_the_relay_reaches_the_computer_and_only_a_signed_one_counts` |
| O-H03 | Import bots from other apps (bots/import) | Implemented: Hermes and OpenClaw folders, or any with a `SOUL.md`: instructions, memory and schedules, without logins (ADR-052) | None | 10 | `each_template_runs_and_an_import_keeps_its_schedule`, `an_import_brings_words_and_schedules_and_no_secrets` |
| O-H04 | Bot security: who can ask, untrusted content, secrets, revocation (bots/security) | Implemented: a list of who may ask, for each bot; other people's words only look until the owner says yes; taking someone off stops what they asked for; keys in the OS keychain (ADR-052) | None | 10 | `an_unlisted_requester_is_refused_and_a_listed_one_changes_nothing_alone`, `words_of_others_only_look_until_the_owner_says_yes` |
| O-H05 | Bot use-case templates (bots/use-cases) | Implemented: eight templates, from bug investigation to watching a deployment (ADR-052) | None | 10 | `each_template_runs_and_an_import_keeps_its_schedule` |

## I. Remote, cloud and mobile

| ID | Orca feature (source) | Director today | Gap and plan | Phase | Acceptance test |
|---|---|---|---|---|---|
| O-I01 | Four ways to run: local, SSH, Remote Server, per-workspace Cloud VM (ways-to-run) | Partial: this computer, SSH hosts, WSL, and machines in the user's Hetzner or DigitalOcean account (tested against stand-in APIs only) | A machine per workspace; a run on a real account | 9 | §149 and §155 in `phase9_hosts.rs` |
| O-I02 | SSH targets: host-key check, passphrases, MFA, Kerberos, FIDO2, port forwarding, managed server, Windows hosts (ssh) | Partial: `director host` uses the system `ssh`, so the user's keys, agent, configuration and host-key checks apply; installs Director, deploys, forwards ports, copies files | Windows as an SSH host; MFA and hardware keys are left to `ssh` and untested | 9 | §155 SSH in `phase9_hosts.rs` |
| O-I03 | Sessions survive app close; reconnect and restart (ssh, remote-servers) | Partial: a runtime on a host keeps working when the app closes, and jobs survive a lost runtime; a terminal survives its view and a lost connection to it; with `director service install` the API runs at login apart from the app, which then uses it, so terminals and work go on after the app quits | Reconnecting a terminal to a phone | 9 | `s154_two_runtimes_never_run_the_same_job`, `a_terminal_goes_on_without_its_client`, `the_api_runs_at_login_apart_from_the_app` |
| O-I04 | Remote Orca Server, `orca serve`, as a service, GPU, machine images (remote-servers) | Partial: `director runtime serve` runs queued jobs headless with daily caps and idle exit; `director host deploy` installs and starts it, as a systemd user service that starts at boot where the host has systemd; `director service install` does the same for the API on this computer (Startup folder, systemd user unit or LaunchAgent) | GPU; machine images | 9 | `s150_work_continues_while_the_laptop_is_off`; §149 |
| O-I05 | WSL hosts on Windows (wsl-hosts) | Implemented: `director host add <name> wsl <distribution>`, and the app's Cloud view | none | 9 | `s155_a_wsl_distribution_does_the_work` |
| O-I06 | Device pairing with access links, trust, revoke a lost phone (mobile, remote-servers) | Implemented: `director cloud pair` makes a per-device token and link; the relay revokes it at once | Revoking does not rotate the project key (ADR-028) | 9 | `devices_share_a_project_through_the_relay` |
| O-I07 | iOS and Android apps: chat, files, diffs, source control, terminal, browser view, account switcher (mobile, android-apk) | Partial: the relay serves a web client that queues tasks, sends messages and shows results, lists and opens the files of the cloud version and shows each task's changes as a diff, decrypting and checking everything on the phone (ADR-042) | Terminal in the web client (needs a live connection); store apps | 9 (web client) | `devices_share_a_project_through_the_relay` (the phone reads the index and a checked copy) |
| O-I08 | Store distribution of mobile apps | Blocked: needs Apple and Google developer accounts | Web client meanwhile | 12 | — |
| O-I09 | Orca Relay for firewalled hosts (mobile) | Equivalent: self-hostable `director relay serve`, which sees ciphertext only; no Director-hosted relay | none | 9 | `devices_share_a_project_through_the_relay` |
| O-I10 | Per-workspace Cloud VMs on Orca Cloud (ways-to-run) | Equivalent: BYOC on the user's own providers with the cost governor | Build BYOC | 9 | §149 |
| O-I11 | Mobile push notifications (notifications) | Implemented: Web Push to a paired phone, encrypted to it; tested with a stand-in push service (ADR-053) | None | 10 | `a_finished_agent_pings_the_phone_and_a_muted_project_does_not` |

## J. Application

| ID | Orca feature (source) | Director today | Gap and plan | Phase | Acceptance test |
|---|---|---|---|---|---|
| O-J01 | Activity inbox of completions, blocking states and previews (activity) | Implemented: the app's inbox and `director inbox`, over all projects, with what was read (ADR-053) | None | 10 | `the_inbox_tells_what_wants_the_user_and_a_muted_project_stays_silent`, `a_program_that_rings_asks_for_the_user` |
| O-J02 | Notifications: pings, dock badge, sounds, per-workspace mute (notifications) | Implemented: system notifications, the count on the app's icon, a sound, and projects that stay silent (ADR-053) | None | 10 | `the_inbox_tells_what_wants_the_user_and_a_muted_project_stays_silent`; the desktop shell's `attention` tests |
| O-J03 | Settings panes: general, appearance, chat, git, terminal, agents, MCP, accounts, browser, voice, SSH, servers, shortcuts, plugins, experimental (settings) | Partial: providers view | Settings arranged by task, per the UI brief | 10 | every setting reachable |
| O-J04 | Voice dictation (settings) | Missing | Local Whisper-class dictation into the composer | 10 | dictated prompt sent |
| O-J05 | Plugins (settings, cli/skills) | Missing | Plugin API for views and commands | 10 | sample plugin adds a view |
| O-J06 | Floating workspace (settings) | Missing | Detachable workspace window | 10 | workspace in its own window |
| O-J07 | Install, auto-update, RC channel, Homebrew (install) | Missing | Installers and signed updates | 12 | update applies |
| O-J08 | Managed configuration via OS policies (managed-configuration) | Implemented: a policy only an administrator can write limits providers, agents, access, cloud, machines and chat services (ADR-057) | None | 12 | `what_the_administrator_forbids_is_refused_and_said`, `a_broken_policy_stops_the_program_but_not_the_report` |
| O-J09 | Telemetry with opt-out (telemetry) | Exceeds: Director sends no product telemetry | none | — | no outbound telemetry in tests |
| O-J10 | Logs and troubleshooting (troubleshooting) | Implemented: `director doctor`, a log of Director's own errors, and `director report` (ADR-058) | None | 12 | `what_tells_who_and_with_what_is_taken_out`, `the_log_is_bounded_and_the_report_ends_with_it` |
| O-J11 | Migrate from Conductor (migrate-from-conductor) | Equivalent: import sessions from other harnesses (Claude Code, Codex) | Conductor worktree and script import | 10 | Conductor workspace opens |
| O-J12 | First session: three agents racing on one task, pick a winner (first-session, recipes/parallel-agents) | Implemented: two to six agents at one task, each in its own workspace; compared side by side, the picked one lands and the others are put away (ADR-056) | None | 10 | `three_race_and_the_one_that_is_picked_lands` |
| O-J13 | Localization (settings, mobile) | Missing | UI strings catalogue | 12 | second language renders |
| O-J14 | Status island warnings across tabs: usage limits, permissions (user request) | Implemented (Phase 6) | none | — | desktop tests |

## Totals

Rows: 89. Implemented 35, Exceeds 5, Equivalent 3, Partial 24, Missing 21, Blocked 1. Phase 9 closes the remote, cloud, mobile-web, SSH, WSL, relay and agent-catalogue rows; Phase 10 the rest except installers, managed configuration and localization (Phase 12).
