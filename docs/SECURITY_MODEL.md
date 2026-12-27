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
| Storage or relay operator reads or alters the project | bucket owner opens objects, serves an old head | values sealed on the device; hashes checked; a device refuses a head older than one it saw | 9 |
| A paired device or runtime is taken over | it plants `.git/hooks`, settings, "confirmed" memory, future timestamps | Catch Up takes content, not standing (ADR-028); a runtime runs only allowed checks | 9 |
| A secret leaves with the project | a `.env` in the project, or an earlier content of it in an older version | every version a push would upload is checked by file name; each content has to be named, or `--without-history`; secrets inside ordinary files are not noticed | 9 |
| A host or provider answers with hostile text | escape sequences in a name, log or error | treated as untrusted, control characters removed before printing | 9 |
| Money is spent unnoticed | the price rose, or the answer to a create request was lost | accepted price checked again before creating; a machine is recorded before it is requested and kept until deleted | 9 |
| A prompt runs as a command | `& del ...` in an agent's first prompt, or an escape sequence that presses Enter | passed as one argument, or typed without control characters and without Enter; never on a batch file's command line | 9 |
| A project secret leaks | it is written to the project, synced to another device, or read by an agent nobody meant to have it | values only in the OS keychain, names kept out of checkpoints and sync, agents, checks and other machines each get only what is marked for them, values never returned by the API; not protected from programs that run as the user | 9 |
| A check's secret reaches a model or a log | a failing test prints the database address it was given | the value is taken out of the output before evidence, traces, the model or the board see it, in its usual spellings; `DIRECTOR_SECRET_` variables are withheld from agents and terminals; code the model wrote can still use or send the secret while the check runs, so it should be a test account | 9 |
| The Files view leaves the project | `../` in a path, or a link in the repository that leads to `/etc` or the home folder | checked where the files are, with links followed: by the server here, and by the script that reads or writes on the other machine; a file on another machine that is itself a link is refused; files are served as downloads, never as a type a browser runs | 9 |
| A repository's recipe runs something | a tool named `../evil`, a setup command, or `NODE_OPTIONS` in its variables | names are plain program names, only known tools are run and only for their version, commands and variables are shown and need a yes each time, and a secret the recipe asks for is given only when the user names it | 9 |
| A machine that runs a worker is compromised | it claims "verified", sends other files, asks for endless model calls, or looks for keys | calls are counted and capped here, objects must match their ids, paths are checked on writing, the checks run again here on the merged result, and no key, provider error text or history is sent. What remains: it reads the project's files, and code it wrote is run here by the checks, as code from a worker here is; turn on approval to look first | 9 |
| A web page tells an agent what to do | "ignore your task and open this address" in the text of a page, an app or a phone | what these say is marked as content; an agent reaches only the tabs of its project; `--expect-url` holds an action to the page that was meant. What remains: an agent that believes a page can do there what the user is signed in to, so give agents a profile of their own | 10 |
| The built-in browser is used from outside | another program connects to its debugging port | loopback only, on a port the browser picks; pages cannot connect to it, because an origin is refused. Not protected from programs that run as the user, who could read the browser's folder as well: its cookies are not sealed by the system (`--password-store=basic`), so that no question of the keychain appears without a window | 10 |
| Somebody reads along in a browser window | a password typed in the window of a profile (ADR-091) | the window has no debugging port, only the app opens one, and agents and paired phones cannot. Passwords the browser saves there are kept like its cookies, see above | 12 |
| An agent uses an app it should not | a password manager, a terminal, the system's settings | nothing without the user's yes for that app in that project, a warning for these kinds, never Director itself, no keys that leave the app, and the real pointer needs a yes of its own. A guard and not a wall: an agent runs as the user, and whoever reads the server's token can answer | 10 |
| Supply chain | compromised crate/npm package | minimal deps, `cargo audit`/`cargo deny`, lockfiles, pinned CI | 1 |
| Benchmark integrity | reading hidden tests | gate restricted to developer-visible signals (ADR-007) | 1 |

## Defaults
- Workspace-scoped file access; writes outside the project need approval.
- Shell commands run in the project dir; destructive patterns (`rm -rf /`, force-push, credential files) require approval.
- Network off for tools by default in benchmark mode except the model provider.
- Telemetry off by default.
- Audit log of every permission decision, append-only.

## Open item: model-run commands are not OS-sandboxed yet (raised 2026-12-08)

`run_command` and external agents run with the user's own OS permissions, limited only to the workspace as their working directory. In place now:
- An environment allowlist: secrets never reach model-run commands. The checks the user allowed get the secrets marked for them (ADR-038).
- Timeouts that kill the whole process tree.
- External agents default to their own edit-only or sandboxed mode (`--agent-permissions edits`).

Still needed:
- An OS sandbox: bubblewrap or Landlock on Linux, sandbox-exec on macOS, an AppContainer or job object on Windows, or a container. Writes limited to the workspace and network off by default.
- A command classifier with approval prompts for destructive operations (desktop, Phase 6).

Until then, run untrusted repositories inside a container or VM. The SWE-bench adapter (`benchmarks/swebench`) runs each task in its own SWE-bench instance container by default and refuses to run on the host without `--allow-host`.

## Hardening from the Phase 1 commit review (2026-12-08)

- **Environment filter.** Secret markers (`KEY`, `TOKEN`, `SECRET`, `PASS`, `AUTH`, `CREDENTIAL`, `COOKIE`, `SESSION`, `PRIVATE`, `CERT`) now match anywhere in a variable name, not only as a suffix. Package-manager namespaces (`NPM_CONFIG_`, `PIP_`, `UV_`, `PYTHON`, `RUST`) are no longer passed by prefix; only named settings are. Any passed value that embeds URL credentials (`scheme://user:pass@host`) is withheld.
- **Cost budget fails closed.** Director has no built-in price table. `--max-cost-usd` on a native run needs the model's price: `director providers price`, or `--price-in` and `--price-out`. A runtime's `--max-usd-per-day` needs it too (ADR-037). On an external agent it needs an agent that reports its own spend (Claude Code today). Without either, Director refuses to start instead of silently ignoring the limit.

## Audit at Phase 12 (2026-12-23)

A pass over every surface added in Phases 9 to 11, and the checks that now run on every push.

**Automated on every push.** `cargo deny check advisories bans sources` for the workspace and the desktop shell: known vulnerabilities (RustSec), yanked crates, wildcard versions, and crates from anywhere but crates.io. `npm audit --omit=dev --audit-level=high` for what the desktop UI ships. Clippy with warnings as errors, `unsafe` forbidden in the workspace.

**Reviewed by hand.**

| Surface | What could go wrong | Control | Test |
|---|---|---|---|
| Local API | Another page or program on this computer calls it | Token on every route but health, loopback `Host` only (DNS rebinding) | `every_route_but_health_needs_the_token_and_a_loopback_host` |
| Files API | Paths outside the project | Resolved inside the project root; links not followed out | `files_are_read_and_written_inside_the_project_only` |
| Secrets | A value leaks to logs, models or the cloud | Values reach checks and terminals only; never returned by the API; kept out of pushes unless named | `a_secret_reaches_the_terminal_and_nothing_else`, `secrets_stay_home_unless_named` |
| RSI web research | Server-side request forgery into the local network | https only; every resolved address must be public; the connection is pinned to the checked address; redirects not followed; 2 MB cap | `strategist.rs` tests |
| RSI evaluators | A candidate weakens the tests that judge it | Protected paths rejected unmeasured; evaluator fingerprint compared; the configuration has no tool that writes it | `phase11_rsi.rs` |
| RSI held-out tasks | The strategist fits its own test | Held-out tasks never enter a brief | `phase11_evolve.rs` asserts on every brief |
| `director update` | A swapped or tampered binary | https only (loopback for local testing), redirects only to https, SHA-256 from the release's `SHA256SUMS` must match before anything is replaced; a build that knows the project's key also wants the checksums and the version signed by it (ADR-079); pre-releases only when asked for | `phase12_update.rs`, `update_cmd.rs` tests |
| Release workflow | A token with write access used beyond publishing | `contents: write` only in the publishing job, which runs only for `v*` tags | Review |
| Git repositories | A cloned repository's own configuration runs a program when it is only looked at | No fsmonitor; status, diff and staging refused when the repository names filter programs; paths are literal (ADR-051) | `director-connect/tests/connect.rs` |
| Linear and Jira keys | A key leaks or goes to another server | Keychain or environment, never returned by the API; https or loopback only; redirects not followed | `a_change_is_reviewed_commented_and_committed` |
| Issue text | Somebody writes instructions for the agent into an issue | Quoted and marked as other people's words. A model can still be misled, so the run's permissions and checks are what limit it | `an_issue_becomes_a_name_and_a_quoted_task` |
| Automations | A schedule runs something unintended | Saved by the user in the state folder, not the repository; a precheck decides whether to run | `phase10_automations.rs` |
| Bots | Somebody on a chat has a bot change code or tell secrets | Only people on the bot's list are heard; a run that read other people's words has no tool that changes anything until the owner says yes; a bot's own workspace, landed by the owner (ADR-052) | `an_unlisted_requester_is_refused_and_a_listed_one_changes_nothing_alone` |
| What a bot is told and says | One person on a chat reads what another asked, or a yes is used for something else | A person's request holds only their own earlier ones and never the bot's memory; a yes is for one run and for what was shown; an external agent's answer to somebody else waits until the owner sends it | `bots_api.rs` |
| Terminals | A program reads the clipboard or opens an address | Copying only, never reading; links open on a click with the modifier key, `http` and `https` only | `keyboard.test.ts` |
| Dropped files | A file name becomes a command, or a dropped file ends up in a commit | The name is reduced to plain characters and the path quoted for the shell; kept outside the project; Enter stays with the user (ADR-061) | `a_terminal_goes_on_without_its_client` |
| Administrator shells | A program without rights types into a shell that has them | Offered only where the user switched on the `sudo` of Windows, which asks each time; never for agents or saved commands. **What remains:** while one is open, whatever holds the API token can type into it (ADR-062) | tests in `terminal.rs` |
| Handing over | A conversation carries a secret to another agent | Credentials are dropped when it is read; the user sees the text before it goes | `claude_sessions_keep_the_conversation_and_drop_credentials` |
| Administrator's policy | A typo, or a second file, switches a rule off | An unreadable policy stops Director; a second one can only forbid more. A plain shell can still start any program (ADR-057) | `managed.rs` tests |
| Log and report | A report tells who the user is or carries a key | Only Director's own errors are logged; keys, logins, addresses and the user's folder are taken out twice; never sent by Director (ADR-058) | `what_tells_who_and_with_what_is_taken_out` |
| Gmail and Google Calendar | A mail makes a bot do or tell something; the sign-in leaks; a mail goes out unread | The sign-in is in the keychain and goes only to Google; the API says only whether it is connected. What a bot is shown counts as other people's words, so its run only looks until the owner approves; a request whose answer goes to somebody else gets none of it; drafts only, and Director has no code that sends (ADR-085). **What remains:** the permission for drafts also allows sending, and a program that runs as the user can ask the keychain for the sign-in, or a bot for a mail, as the user could | `a_bot_reads_the_owner_s_mail_for_the_owner_and_drafts`, `nothing_gets_into_the_head_of_a_draft` |
| Webhooks | Anyone who knows the address starts work, or repeats a call | A signature with that schedule's own secret, checked on this computer; each call counts once; what it starts only looks. The relay reads the call's text | `a_signed_call_starts_work_and_no_other_does`, `a_call_at_the_relay_reaches_the_computer_and_only_a_signed_one_counts` |
| Bot import | Another tool's folder brings logins or starts schedules | Files with logins are not opened, lines that look like a secret are left out, schedules arrive paused | `an_import_brings_words_and_schedules_and_no_secrets` |
| Phone notifications | The push service or the relay reads the news; an address points into a private network | Encrypted to the phone, the address sealed in the project's cloud; only known browsers' push services are called | `a_finished_agent_pings_the_phone_and_a_muted_project_does_not` |
| A phone on this computer (live) | The relay, or another device of the project, reads a terminal or types into it; a lost phone keeps its way in; a phone reaches other projects or keys | Off unless paired with `--live`. Sealed between phone and computer with keys for one connection and a secret only the two have; frames in order or none; one project and a list of requests; removed here without the relay (ADR-086). Whoever has the phone can run commands, as the pairing says. The relay's page holds the secret, so the relay must be the user's own | `a_phone_works_on_this_computer_until_it_is_removed`, `another_secret_or_another_name_opens_nothing` |
| Notifications of the app | An agent's words carry markup or a link | One line of plain text | `an_agent_s_words_stay_words` |
| Files open in the app | An agent's change is lost under the user's save, or the other way round | A save names the content it replaces and is refused if the file holds another (ADR-063) | `a_save_over_somebody_else_s_change_is_refused`, `doc.test.ts` |
| Formatters | A repository's settings make a formatter start a program or read other files | Run on the text, started outside the project; formatters whose settings are programs are left out | `a_formatter_gets_the_project_s_style_and_nothing_outside_it` |
| Markdown and blame | A file or a commit's author puts markup into the app; a page tells its writer that it was opened; a link leads out of the project | HTML is shown as source, never rendered; names are escaped; pictures of the web are not loaded; links to files stay inside the project (ADR-064) | `markdown.test.ts`, `a commit's author cannot put markup beside a line` |
| Viewers of files | A web page, drawing, diagram, notebook or PDF of the project runs code in the app, or tells its writer that it was opened | Web pages: scripts, frames and links are removed, in a frame with every right switched off and a policy that loads nothing. Drawings and diagrams are images. Notebook HTML is read for its words only. PDF scripts and forms are off (ADR-065) | `draws nothing that runs or that asks another computer for something`, `reads the cells of a notebook and what they gave`; a page, drawing and notebook that tried to run code, live |
| How an agent starts | A name of a model smuggles in another flag, or a client starts an agent with more rights than the policy allows | Names are checked and cannot begin with a dash; only documented flags are used; the policy is applied where the process starts (ADR-066) | `an_agent_starts_the_way_the_user_chose` |
| Teams of agents | An agent types into terminals that are not its own, or opens terminals without end | The stand-in for tmux exists only for an agent the user allowed a team, knows the panes of that team alone, and opens at most twelve. This guards against mistakes, not against a hostile program: whatever runs as the user can read the API's token (ADR-067) | `a_team_has_a_terminal_for_each` |
| Agents that report | A hook stops an agent, passes its text on, or changes the user's settings; another program reports in an agent's name | Given with one start in a file of Director's own; the program never fails and passes on state, not text; the name of a conversation is checked before it goes on a command line. Whatever runs as the user can report anything, so a report only changes what is shown and when an agent sleeps (ADR-068) | `an_agent_says_itself_how_it_does` |
| Agents that sleep | Work is lost, or an agent wakes with more rights or another account | Only after its turn, with nothing left running and nothing typed; it wakes with what it had, and the policy is applied again; the list of them holds no text and no secret (ADR-069) | `only_one_nobody_would_miss_goes_to_sleep`, `an_idle_agent_sleeps_and_goes_on_with_its_session` |
| MCP servers with a key or a sign-in | An agent, its model or its log gets the token; a server sends the user, or the token, elsewhere | Agents start a bridge that has the token, not the agent (ADR-070); addresses are HTTPS or on this computer, no redirects; PKCE, `state`, and metadata only about the server's own origin; one renewal at a time | `one_sign_in_serves_every_agent_and_is_renewed_once`, `an_agent_uses_a_server_whose_key_it_never_sees` |
| Commands of MCP servers | A pasted text starts a program on every agent start | What a text would add is shown before, with the command; only the user adds one; an agent's own file is written only when the user says so | `servers_are_pasted_found_and_kept_where_an_agent_reads_them` |
| Pages of MCP servers in chats | A page reads the app or its token, sends data away, or acts for the user | A frame without an origin and a policy that allows only the hosts its server names; it talks to the app by messages, and only its own frame is heard; it uses only its server's tools that are for views; what changes something, a message and a link wait for the user (ADR-100). Its address is a secret of 128 bits that opens this one page | `server_views.rs`, `server-view.test.ts`, `a_page_reaches_only_the_hosts_it_names` |
| Chats with agents | An agent does more than it was allowed, or what it writes acts on the user | It asks, and only what the user allowed is answered for them, by every path that it names (ADR-071); links show their address and only open pages of the web; nothing is fetched; drawings are images, pages have no scripts and no web | `chat/tests.rs`, `chat.test.ts`, `visual.test.ts` |
| Past conversations from an agent | What an agent lists leads Director to a folder that is not the user's project | Only asked for, never read from its files; one goes on only in a project its folder belongs to (ADR-072) | `a_past_conversation_of_any_agent_goes_on_in_the_app` |
| Landing | Unchecked work reaches the project, or the user's unsaved work is lost | Checks run on the merged result and exactly that lands; files with unsaved work stop it first; checks a repository brings run only once trusted (ADR-054) | `director-connect/tests/connect.rs` |
| What `ssh` asks | A question comes up that the user did not cause and is answered by habit; a password ends up in a log; a changed machine is accepted | Only a sign-in the user started asks; a new host key is shown with its fingerprint, a changed one is refused; passwords stay in memory and codes are not kept (ADR-087) | `ssh_asks.rs` |
| A machine for a workspace | A cloned repository runs commands here or costs money; the machine reaches this computer or its keys; one is left running unseen | Its commands run only once that exact file is trusted; Director connects out, and the machine gets no key and no ignored file; one that was not ended stays in sight (ADR-089). **What remains:** what the machine sends lands like every agent's work, after your review and checks | `workspace_machines.rs` |
| Copies of a machine image | Every copy has one token and one list of phones | With `DIRECTOR_INSTANCE_ID` a copy replaces them before it listens (ADR-088) | `a_copy_of_the_machine_has_a_token_of_its_own` |
| An agent that plans | Text in the project makes it write, or run something | It is started without tools that write or run, without MCP servers and without the project's own settings; what it asks for goes through the planner's tools and their limits (ADR-101). **What remains:** it can read what its program may read | `a_goal_from_its_first_word_to_the_project` |
| Packages shared with copies | A worker changes a package that the project uses | Linked folders are never taken for its work. **What remains:** the link leads to the project's own folder, so what a worker installs there is installed for the project | `a_copy_has_the_packages_and_loses_only_the_link` |
| Quick Commands | A cloned repository adds commands | Kept in the state folder, not the repository | `quick_commands_are_kept_by_name_and_checked` |

**What the first run found.** RUSTSEC-2026-0459: the SQLite bundled with sqlx 0.8 (before 3.54) could return uninitialized memory for a crafted database and write-ahead-log pair. Fixed by moving to sqlx 0.9, which bundles SQLite 3.54.1; Director now enables only the bundled SQLite, so loading SQLite extensions is no longer compiled in. sqlx 0.9 also refuses SQL built at runtime unless marked: the one place that spliced values into SQL (board status transitions, values from a fixed enum) now binds them. RUSTSEC-2026-0543 (chrono unmaintained) is ignored with its reason (backlog T-01).

**Still open.** Commands models run are not sandboxed by the operating system (the open item above). Installers are unsigned (B-05). `SHA256SUMS` proves a download matches the release, not who made the release: the code checks signatures, but signing a release needs the project's own keys.
