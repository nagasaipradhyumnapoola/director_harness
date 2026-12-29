# Using Octopus

Every part of Octopus with its commands. What is still open is in [BACKLOG.md](BACKLOG.md).

> **Coming from Director?** Octopus is its new name. At the first start your folder `.director` becomes `.octopus`, with projects, chats and settings, and your keys and policies go on working. Variables are called `OCTOPUS_...` now. Download Octopus once by hand: `director update` does not find it.

## Quickstart

Build from source (Rust stable):

```sh
cargo build --release
```

Or take a release: each one has the CLI for Linux, Windows and macOS, the desktop app's installers and `SHA256SUMS`. An installed release updates itself: it checks the download against `SHA256SUMS`, and the signature on that when the build knows the project's key. The app does the same under Settings, Updates. `--rc` takes release candidates too. How a release is made is in [docs/RELEASING.md](RELEASING.md):

```sh
octopus update --check
octopus update
```

Run a task with a model, verified by a check command. The provider key comes from the environment, e.g. `ANTHROPIC_API_KEY`:

```sh
octopus run --repo . --model anthropic/claude-sonnet-4-5 \
  --task "Fix the off-by-one in pagination" --check "pytest -q"
```

Or drive an agent CLI you already have logged in (Claude Code, Codex, Gemini, OpenCode and many more; see `octopus agents`):

```sh
octopus run --repo . --agent claude --task "..." --check "npm test"
```

Tab completes commands after one line in your shell's start file: `eval "$(octopus completions bash)"`, `eval "$(octopus completions zsh)"`, `octopus completions fish | source`, or in PowerShell `octopus completions powershell | Out-String | Invoke-Expression`.

How a run ends:

- **VERIFIED** only when every mandatory criterion has fresh evidence for the final workspace contents, and at least one executed check proves the change. The agent's own "done" is never trusted.
- Failed checks and unmet requirements go back to the agent for repair rounds (`--max-repairs`).
- Budgets: `--max-calls`, `--max-tokens`, `--max-minutes`, `--max-cost-usd` (fails closed when spend cannot be measured; set a model's price with `octopus providers price`). Part of each is held back until the agent stops, so the checks and the evaluator can always run.

### Verification

- `--check "<cmd>"`: must exit 0. Every check also runs once before any work. A check that already passed then cannot prove the task; it only guards against breakage.
- `--regression "<cmd>"`: must keep passing, e.g. the existing test suite. Breaking it is reported as a regression, and the agent is told to restore the old behaviour.
- `--require "<text>"`: a requirement no command can check, e.g. "keep the public API unchanged". After the checks pass, an independent evaluator (`--review-agent`, `--review-model`, or `--model`) reads the task, the diff and the repository, never the agent's own account, and judges each one. Each evaluation hides one requirement that is certainly not met; an evaluator that accepts it is ignored. An evaluator's verdict can hold a run back but never verify it alone.
- `--protect <path>`: tests or fixtures the agent may not change. The edit tools refuse them; a change made any other way blocks VERIFIED until it is restored.
- Evidence is bound to a SHA-256 digest of the workspace contents, the check itself and the OS. Any later change, by anyone, makes it stale.
- `octopus status <task>` shows each criterion with its latest evidence, what it was before the work, and its limitations.

### Diagnosis

When checks fail, Octopus diagnoses the failure before the repair round, from the check output alone (it never claims to know the agent's reasoning):

- Tracebacks, panics and stack traces (Python, pytest, Rust, Node, Go, Java, plus `path:line` mentions) are parsed from the full output. Frames in dependencies (`site-packages`, `node_modules`, `.venv`...) and in tests are kept apart from the project's own code.
- **Symptom vs cause.** Each failing check is a symptom. The suspected cause is where the failures start in the project's code, ranked by how many failing checks reach it. A bug in a shared helper shows in every caller's test, but every trace ends in the helper, so the helper is named and the callers are listed as where the symptom shows.
- **Reproduction.** The failing checks run once more, without counting as evidence. A failure that does not repeat is blamed on the check (flaky), not the code.
- **Attribution.** Implementation defect, missing dependency, missing program or environment, flaky check, or unknown.
- **Confidence:** unresolved, probable, strongly supported (several checks converge, or a reproduced regression in a file the run changed), confirmed (the fix at that place made the checks pass). Only evidence moves it.
- The repair message carries the diagnosis and asks for the smallest fix at the cause. The same failure after a repair asks for a different approach; a third time, Octopus stops and says why (`stopped:`), instead of spending the budget on retries.
- `octopus failures [task]` lists every diagnosis with its outcome: the files that fixed it, and whether the fix was at the suspected cause.

### Built-in code review

After the checks pass, a reviewer model reads the run's diff like a review bot on a pull request and returns severity-tagged findings (ADR-013).

- Critical and major findings go back to the agent for a repair round.
- `--review advisory` (default): findings trigger repairs but never change the final state.
- `--review blocking`: an unresolved blocking finding, or a review that could not run, holds the run at PARTIALLY_VERIFIED.
- `--review off`: no review.
- `--review-model preset/model` picks the reviewer. Native runs default to `--model`.
- `--review-agent codex` (or `claude`) lets an installed agent CLI review in read-only mode with its own login, so no API key is needed. If it edits any file, its review is thrown away.
- The reviewer never sees `.env`, key files or Octopus's own state.

### Project memory, policies and context

Each task's first message is compiled, not dumped (ADR-017):

- **Pinned, never trimmed:** the task, its Goal Contract, the project's policy constraints and pinned memory.
- **Budgeted** (estimated tokens): relevant memory, the selected skills, a summary of the project and the files to look at first. What did not fit is counted and named, and a native agent can fetch it with the `recall` tool.
- The result is deterministic, so provider prompt caches stay warm. Every compiled context is journaled with per-section token counts. `--no-context` turns it off.
- On a fixture CSV task the compiled context is about 10% of what loading the whole skill library, all memory and the project summary would cost (`crates/octopus-core/tests/phase4_measure.rs`).

The parts it draws on:

- **Memory** (`octopus memory add|list|search|show|edit|pin|unpin|forget|supersede|rollback|export|import`). Each record has a category, a kind (the user's instruction, an observation backed by evidence, a hypothesis, exploratory), a scope and its source. Edits keep the old revision. A statement that contradicts a pinned one is flagged. Resolved failures are added automatically as lessons, so the next run starts with what the last one learned. `memory import` keeps only the statements, as unconfirmed hypotheses from the file, unless you pass `--keep-confirmations` for your own export.
- **Policies** (`.octopus/policies/*.toml`) are enforced in code, not just described:

  ```toml
  constraints = ["Money amounts are integers in cents."]
  protect = ["tests/golden"]
  deny_commands = ["git push", "npm publish"]
  required_checks = ["cargo test --workspace"]
  ```

  A repository's policies apply only after you trust them (`octopus policies --trust`), and changing them needs trusting again. `deny_commands` is a guardrail, not a sandbox (ADR-016).
- **Digital twin** (`octopus twin`): languages, manifests, components, entry points, test commands, open failures and recent verification results. It is built without a model and updated incrementally.

**Where state lives.** The repository's `.octopus/` holds only what is meant to be shared and is trust-gated: `policies/` and `skills/`. Octopus's private state for a repository lives in the user's Octopus home, under `projects/<name>-<hash>/`: the journal, memory and the project description. A cloned repository, or an agent editing files in it, cannot plant what later runs are told the project remembers (ADR-018). `--state-dir` puts it elsewhere.

### Skills

Agent Skills-compatible packages (a folder with `SKILL.md` plus scripts, references and assets), kept whole (spec §36, §39):

- **Scopes**, in rising precedence: global (`~/.octopus/skills`), agent (`--agent`), project (`.octopus/skills`, shared through git) and task (`--skill ./path`). A same-name skill shadows the lower one, and this is reported.
- **Project skills are instructions from the repository's authors.** They are not used, routed or activated by name until you run `octopus skills trust`. Until then they cannot hide a trusted global skill of the same name.
- **Routing is deterministic.** Words from the task are matched against each skill's name, keywords and description, with a bonus for the project's language. A skill written for another language is never chosen, and a weak match beside a strong one is dropped. On 12 fixture tasks this gives precision 1.00 and recall 1.00. The agent sees the selected `SKILL.md` bodies and reads other files with `read_skill_file`, which serves only the files the package lists.
- `octopus skills list|show|import|remove|enable|disable|pin|unpin|exclude|include|trust|route`. Import takes a folder or a git URL, records its source, revision and license, never sets executable bits and never overwrites.
- **`octopus skills stats`** shows how finished tasks went with and without each skill: verified rate, diagnosed failures, token cost, and results per version. It is measured from the journal, never from a model's opinion of a skill.
- **`octopus skills assist "<request>" --model preset/model`** runs the Skill Assistant, a conversation of its own with its own turn and token budget. It can list, read, compare and measure skills, and inspect a folder or URL you named without installing it, flagging risky script patterns. Every change it proposes (import, create, remove, pin...) asks you at the terminal first. It has no web search, so give it the URL.

### Execution profiles

How much of Octopus's scaffolding a run uses is a versioned profile, not a fixed pipeline (spec §17, §122):

- **`direct`**: the task, its checks and your pinned rules, with one repair round. No memory search, skills, baseline, diagnosis or review.
- **`standard`**: the compiled context, a baseline, reproduction, diagnosis, two repair rounds and an advisory review. `full` is another name for it.
- **`diagnostic`**: standard plus a third repair round.
- **`high-assurance`**: diagnostic plus a blocking review, with a warning when no `--regression` check protects the change.
- **`bare`**: the benchmark baseline, with only a shell and no repair rounds.
- **`--profile auto`** (the default) picks the simplest sufficient profile from the task's words, its runnable checks, protected paths, open failures and the model's tier, and journals why. Sensitive work (auth, credentials, payments, migrations) goes to `high-assurance` and a described failure to `diagnostic`. A short, checked task with nothing marking it as hard goes to `direct`, and everything else to `standard`. On 16 fixed tasks the selector agrees with the intended profile on all 16. Those cases were written with the rules, so they keep the rules from drifting; only `octopus eval` with a real model shows whether the rules are right.
- **Escalation on evidence.** An auto-selected run climbs `direct` to `standard` after a failed verification, then to `diagnostic` once a failure survives a repair round, at most two steps. Each step is journaled with what failed. A profile you name is kept.
- **Model tiers.** A model's family decides its tier, and an unknown model counts as light (override with `--model-tier`). A light model never starts at `direct`, and its `write_file` only creates files: existing files change through `edit_file`, because a whole-file rewrite is where weaker models drop code.
- **`--review advisory|blocking` is a floor.** No profile lowers a review you asked for; only `--review off` or `--without review` removes it.
- **`--without review,baseline,...`** switches single elements off, to measure what each is worth. Removing `context` still keeps your pinned rules.
- **`octopus profiles list|show|stats`** reports the verified rate, escalations, calls, tokens and cost per profile version and kind of task. **`octopus eval evals/smoke/suite.toml --model ... --config auto,direct,standard,bare`** runs a suite of fixture tasks under each configuration, each in a fresh copy, and tabulates which configuration verified which task at what cost.

### Models, accounts and agent CLIs

- **Any provider.** Presets cover Anthropic, OpenAI, Gemini, OpenRouter, Groq, DeepSeek, xAI, Mistral and others, plus local servers (Ollama, LM Studio, vLLM, llama.cpp) and any OpenAI-compatible endpoint. A model is named `[account@]preset/model`.
- **Several accounts per provider**, each with a default model, a base URL, an order and a paused flag. They are kept in the Octopus home with no secrets in the file. Keys go to the OS keychain, and environment variables still win.
- `octopus providers list|add|key set|test|models|local`. Key checks and model discovery use each provider's own model list. Local servers are probed, and their models are checked against this machine's RAM and GPU memory before you pick one.
- **Subscriptions.** Agent CLIs you are already signed in to (Claude Code, Codex, Gemini CLI and others) run with `octopus run --agent <id>`. Octopus shows their login status by running the CLI's own status command and never reads their tokens.
- **Usage.** `octopus usage`, and the Usage page of the app, count what Claude Code, Codex and Gemini CLI used, by day, model and account, and show what is left of a subscription's limits and when they begin anew. Amounts of money are estimates from prices you give.
- **Accounts and limits.** The Usage page has a card for each account of Claude Code and Codex: what is left of it, and which one agents start as. "Add an account" opens a terminal with the command to sign in. When the plan of an account has nothing left, its chat says so and offers to go on as another account, which is told what was said, or to go on by itself when the limit begins anew. "At a limit, chats go on as the next account" (`octopus agents set claude --switch-at-limit true`) does that without asking. Agents in a terminal and Octopus's own runs do not switch by themselves.
- **Balances.** The Usage page and `octopus usage --balances` show what is left on a prepaid DeepSeek or Moonshot account, and what an OpenRouter key may still spend. Each provider is asked with the key you gave for it, and only while you look.
- **Chat with an agent.** Under New agent, choose Chat or Terminal. In a chat it answers in a tile beside the others, with what it changes, what it asks and its plan. The model, the effort, plan mode and what it may do without asking are in the message box. Messages wait in a queue while it works, `/` has its commands and `@` your files.
- **Several chats at once.** Ctrl Shift O opens one more, with the cursor in it; the `+` of an agent's tile does too and lets you choose which agent. Each is a tab in the same tile and works in a workspace of its own, so they do not get in each other's way. Drag a tab out to see two side by side.
- **In a chat**: `/usage` shows what is left of the agent's limits. Messages that wait can be sent as one. Under Settings, choose whether Enter, Ctrl+Enter or Shift+Enter sends. "Open a copy in its terminal" (Claude Code and Codex) tries something else in the terminal while the chat stays as it is.
- **Writing a message**: the up arrow shows what you said before. Ctrl S puts aside what you have typed; Ctrl S in an empty message, or `/stash`, shows what is put aside. `@` names files and other chats, `#` issues and pull requests of the repository. Any file can go along, dropped, pasted or chosen, and a text of more than 32 KB goes along as a file unless you paste it with Ctrl Shift V. Alt and the up arrow take back the last message that waits, to change it. These files are kept in `~/.octopus/dropped`, not in your project. Mark a passage of an answer and press Quote to reply to it.
- **Reading a chat**: Ctrl F finds words in it. An answer can be read aloud where your computer has a voice of its own; nothing is sent anywhere for that. Settings has a choice of how much of an agent's steps is shown, down to only the last answer.
- **Say it differently.** The pencil beside a message of yours goes back to before it, with its text in the message box. The agent is told only what was said until then. Files stay as they are, and the conversation as it was is among what was closed (Ctrl Shift T).
- **Closed by mistake?** Ctrl Shift T opens again what was closed last: a chat with its conversation, an agent, or a shell, and its workspace when that went too. The last twelve of a project are kept.
- **Chat or Terminal, one conversation.** The switch at the top of a tile takes the conversation to the agent's own terminal and back, as long as it is not at work.
- **Claude Code, Codex, Aider, Amp and Crush chat as they are.** Octopus runs their own command once for each message, so they cannot ask in the middle of a step: Octopus asks before a message, and after it for what was refused. For Claude Code and Codex one more program, which New agent names, lets them ask while they work.
- **Arrange the page as you like.** Drag a tile by its top; let it go on the top of another and both share the place as tabs. "Show it beside the agents" in Files puts a file among them, to edit while they work.
- **Projects that go together.** In New agent, let a task change another project too and save them as a group for the next time. Review then shows what changed in all of them, commits with one message, and sends your comments to the agent that did it. `octopus workspace group save shop --with ../api` does it in a terminal.
- **Boards.** Review, Issues, Board shows GitHub Projects, or your Linear and Jira issues by state. Drag a card, or press Alt and an arrow key. `octopus pr board <number> --move <card> --to <column>` does it in a terminal.
- **Agents inside WSL.** In New agent, choose a Linux of WSL under Where. The agent works in the same workspace as one of Windows would, commits as you, says when its turn ends, and can sleep and be started again.
- **Agents that wait can sleep.** Under Resources, choose after how long. Their programs end, their tiles stay, and a key wakes one in the same conversation, also after Octopus was closed.
- **Chats that are over can close by themselves.** Under Settings, Agents, choose after how many quiet days, or when the pull request of their branch is merged. They are under what you closed, their workspaces stay, and one you open again is left alone (ADR-106).

### Sessions from other harnesses

- In the app, **Sessions** shows past conversations by project, folder or agent. Other agents that can list theirs are asked when you choose them, and one goes on in the app.
- `octopus sessions list|search|show|import|export` reads the history of Claude Code, Codex and Gemini CLI from disk, or with `--host <name>` on one of your machines. It covers titles, folders, branches, models, messages, tool calls and the files touched. Hidden reasoning and credentials are skipped.
- **`octopus sessions resume <ref>`** continues a session exactly, through its own CLI and with its original model. When that cannot happen (the CLI is missing, the file is gone, the folder was moved), it says why and stops.
- **`octopus sessions continue <ref> --model ...`** starts a new task from a reconstructed transcript. The task is labelled `[RECONSTRUCTED CONTINUATION]` and says what is missing. Octopus never swaps the model silently.

### The Advisor

- `octopus advisor ask "..." --model preset/model` starts a project-aware conversation for brainstorming, planning, reviewing a plan or writing a prompt.
- **It is read-only.** It can read files and search, and it can see project memory and recent tasks. It cannot write, run commands or start work, and a refused tool is recorded.
- `--attach <session ref | task:<id>>` makes it a side chat about that conversation.
- **It hands work over only when you apply a handoff:** `octopus advisor apply <thread> <n>`. Prompts are copied, and drafts and proposals are saved. A task for an agent is shown in full and runs only after you confirm, optionally in its own worktree.

### Native version control

A project does not need Git to have history. `octopus versions` keeps it in Octopus's private state for the project, never in the repository.

- **Versions are immutable and content-addressed.** Each file is stored once, compressed with zstd, under a keyed BLAKE3 id. The key is random per project, so an id does not reveal the content.
- **A version records who made it and where:** the kind (baseline, user, pre-risk, verified, milestone, merge, restore and more), the author (`user`, `octopus` or `agent:<name>`), the device, the execution host, the tasks it belongs to, and the files changed.
- **`octopus run` checkpoints by itself.** Unsaved work is kept in a pre-risk version before a run starts. A verified run ends in a `verified` version that names its task.
- **Verification belongs to content.** A version is verified only when a run that ended VERIFIED left exactly its files, by the workspace digest. A child of a verified version shows `stale`, not `verified`.
- **Octopus's own state is captured consistently.** The journal and other databases are copied with SQLite's `VACUUM INTO`, so a checkpoint never holds a half-written database.
- **Nothing is lost.** Restore, switch and merge first keep any unsaved work in a recovery version. A restore makes a new version rather than moving history back. `deleted` lists files that existed in earlier versions, with the version to restore them from.
- **Branches and merges.** Merging is line by line with three-way conflict markers. `merge --continue` refuses while markers remain, and `merge --abort` puts back your side.
- **Upkeep.** `verify` rehashes every object. `gc` keeps everything a branch, label, pin or recent date reaches. `export` and `import` move a history between machines as one bundle.

```powershell
octopus versions init
octopus versions checkpoint -m "Before the refactor"
octopus versions log
octopus versions diff HEAD~1 HEAD --file src/app.rs
octopus versions branch experiment; octopus versions switch experiment
octopus versions merge experiment
octopus versions restore <version> --path src/app.rs
```

The desktop app's **Time Machine** shows the same history: every branch, who made each version on which device, what changed, and whether it is verified. It can save a version or restore one.

### Review: Git, pull requests and issues

For projects that use Git, the app's **Review** view and these commands cover the way from a change to a merged pull request (ADR-051).

- **See the change:** a file tree and diffs, pictures and HTML pages before and after, and who wrote each line, a person or an agent.
- **Comment on lines** and send all comments to an agent or a model as one task.
- **Commit and push,** with a drafted message if you want one. A forced push is refused if somebody else pushed, and always on the default branch.
- **Pull requests** on GitHub and GitLab through `gh` and `glab`, with their own logins: checks, stacks, merge when ready. "Look through" opens one with its files and what was said on its lines. Comment on lines, mark files as read, and approve it or ask for changes; nothing is sent before you send it all.
- **Issues** on GitHub, GitLab, Linear and Jira. Starting one makes a workspace on its own branch, linked to the issue.

```powershell
octopus git status; octopus git stage src/app.rs; octopus git commit -m "fix: totals"
octopus comments add src/app.rs 12-15 -m "Handle an empty list"; octopus comments send --agent codex
octopus versions blame src/app.rs
octopus pr open --base main --write --agent codex; octopus pr merge 7 --when-ready
octopus pr list --search "label:bug"; octopus pr look 7
octopus pr review 7 approve --body "Good to go"  # or: comment, request-changes
octopus connect linear; octopus issues --on linear start ENG-12
```

### The Orchestrator

An optional project head that plans work, gives it to workers, supervises them and integrates what they verify. It never changes the project itself.

- **It has no way to write.** Its tools read the project and manage work: plan, inspect, message, retry, cancel, escalate, finish. A request for any other tool is refused and logged as a policy violation. Checks of the work it plans must be commands you allowed, word for word. If you allowed none, each piece of work waits for you to look at it. So does work whose checks all passed before it was done, such as the project's own tests: they say that nothing broke, not that it does what you asked for.
- **Workers work in copies.** Each work item runs as an Octopus run in its own copy of the project, taken from a version. Workers can message the Orchestrator and other items, and delegate a sub-item to a subagent, within limits on depth, items and messages.
- **A model or an agent does the work.** `--worker agent/codex:gpt-5@high` has Codex do it, with its own login, on this computer; a name such as `anthropic/claude-sonnet-4-5` is a model. With `--other-worker` you name others the Orchestrator may choose for a piece of work, and nobody else gets one. You can give an item to anybody yourself with `plan --worker` and `retry --worker`. Whoever does it, it is done in a copy, checked and brought in the same way.
- **A model or an agent plans.** `--model agent/claude` or `--model agent/codex` has that agent plan with its own login, so no API key is needed. It is started in its read-only mode. Agents without such a mode cannot plan.
- **You talk with it.** When it needs something only you can say, it asks and stops; your answer goes on with the same goal. It remembers the conversation, also after a restart. A call that fails is tried again before it gives up, and workers go on meanwhile.
- **Copies can run your checks.** A copy gets the files `.octopus/workspace.toml` and `.worktreeinclude` name, and the packages you have installed.
- **Deterministic software schedules.** Dependencies, leases, replacing a failed or stalled worker, blocking work behind a failure, and recovering after a crash need no model. The Orchestrator's model is called only when judgement is needed: the goal, a failure, a conflict, a rejected merge, a question, your message.
- **Nothing unverified reaches the project.** Verified work is merged with what the project became meanwhile, and its checks plus your integration checks run on the merged result first. Overlapping changes are a conflict and a failing check is a rejection; neither touches the project. Integrated work is a merge version by its worker. Integration can also wait for your approval.

```powershell
octopus orchestrate enable --model agent/claude            # no key: Claude Code plans
octopus orchestrate enable --model anthropic/claude-sonnet-4-5 --check "cargo test" --allow-check "cargo test -p api" --max-workers 3
octopus orchestrate run --goal "Add rate limiting to the API"
octopus orchestrate status
octopus orchestrate approve t2
octopus orchestrate say "Prefer the existing middleware"
octopus orchestrate set --machine box     # workers run on this machine of yours too
octopus orchestrate set --worker agent/codex --other-worker agent/claude:opus@high
octopus orchestrate retry t3 --worker anthropic/claude-opus-4-1
```

The desktop app's **Orchestrator** tile shows the conversation, the plan as a tree of items, and what each worker does right now. Click an item to see its worker's last steps and its changes, live. There you can approve it, send it back with a word about what should be different, or drop it. Set up for the first time, it proposes the test commands it finds in the project.

### RSI

An optional strategist that works towards one objective you give it, such as "reduce token consumption" or "make the parser faster". It is not the project head. It researches, takes a baseline, proposes changes and tries each in an isolated copy. It keeps only what Octopus's own measurements show is better.

- **You set the measures.** Metrics are commands Octopus runs in a fresh copy of each version: one primary (the objective's measure), others that must never get worse. RSI cannot change them, its budget or the paths you protect. A change to a protected path is rejected unmeasured.
- **A gain never hides a break.** A candidate that improves the score but fails a must-hold metric is rejected (or escalated, if you choose). One that makes another metric worse is escalated. Noise is not a gain.
- **Bounded.** Experiments, generations, minutes, tokens and diminishing returns all end a cycle. Every candidate, its lineage and what it taught are kept.
- **Nothing reaches the project on its own.** Without the Orchestrator you promote a candidate yourself, after Octopus measures it again merged with the project as it is now. With the Orchestrator on, RSI sends it recommendations with the evidence, and the Orchestrator decides.

```powershell
octopus rsi set --objective "Make the parser faster" --model agent/claude   # or a model
octopus rsi set --objective "Make the parser faster" --model anthropic/claude-sonnet-4-5 --protect benches/
octopus rsi metric add speed --command "cargo bench -q parse" --number --pattern "time: (\d+)" --lower --primary --min-effect 2
octopus rsi metric add tests --command "cargo test -q" --mandatory
octopus rsi enable
octopus rsi run
octopus rsi archive
octopus rsi promote k-20261223-...
```

Skill and profile changes RSI proposes are judged on tasks you hold out, which its strategist never sees: each runs with the current harness and with the change, and a change that loses a task that worked before is not kept. Changes to how RSI itself looks for improvements are only recorded; you start a trial, and after a few cycles it is kept only if they did as well as before.

```powershell
octopus rsi held-out add "Add a --verbose flag" --check "cargo test -q cli"
octopus rsi strategy show
octopus rsi strategy trial k-20261223-...
octopus automations add nightly-rsi --schedule "0 2 * * *" --rsi
```

**Persistent mode.** RSI can keep at a goal by itself for up to 24 hours. It works cycle after cycle, builds on the best it found, rests when something has to happen first, asks when only you can decide, and ends with an answer. It goes on after a restart. It may use much more of your plan than a single cycle, so it is off until you turn it on.

```powershell
octopus rsi persistent on
octopus rsi goal start "The parser takes less than 50 ms on benches/large.json"
octopus rsi goal show
octopus rsi goal say "The new corpus is in benches/v2"
octopus rsi goal pause      # resume, edit "...", clear
```

In the app, press ∞ on RSI's tile and type the goal in the box below. The same box is for telling it something while it works, also while it rests. The row above shows how long it has been at it and how much time it has left, with pause, change and clear. When it asks or is finished, it is in the inbox and you are notified. Saying something after its answer gives it another 24 hours.

RSI's tile in the desktop app shows the objective, the baseline, every candidate with its verdict, the strategy and what cycles learned. Click a candidate to see what it measured before and after, and all it would change; apply it from there. You can also turn RSI on or off, start a cycle and try a strategy.

### Desktop app and local API

- **`octopus serve`** is a loopback-only HTTP API with a WebSocket event stream, used by the desktop app.
  - Every call needs the per-install token in `<Octopus home>/server/token`. A request whose `Host` is not the loopback address is refused, which stops DNS-rebinding pages.
  - Events carry a cursor, so a client that reconnects resumes where it stopped.
  - Starting an Advisor handoff over the API needs `confirm` and the SHA-256 of the exact text the user saw.
- **The desktop app** (`apps/desktop`, Tauri 2) starts that API itself. It has:
  - **one page of agents for each project**: the Orchestrator, RSI, agent CLIs and Octopus's own runs side by side, each in a workspace of its own ([Agents side by side](#agents-side-by-side));
  - bots and schedules ([Bots](#bots-schedules-and-webhooks));
  - an inbox of what needs you, over all projects, with notifications of the system;
  - search over everything with Ctrl+K, and files with Ctrl+P;
  - the Advisor workspace;
  - review of changes, pull requests and issues;
  - session history;
  - providers: connect a model, the key goes to the keychain;
  - the Time Machine: the project's versions, saved and restored over the API.
- **Files** opens, edits, uploads and searches the project's files, here and on your machines.
  - Search names or text; the `.*` button takes a pattern. `octopus files find --text --pattern "fn \w+\("` does it in a terminal.
  - F12 or Ctrl+click goes to where a name is defined, Shift+F12 shows where it is used, and Alt with the left arrow goes back. They go by how languages are written, so they need no other program; now and then there is one place too many.
  - In the menu of an open file: its parts, Vim keys, saving by itself and formatting. JSON is held to its schema from [SchemaStore](https://www.schemastore.org), which can be turned off there; only which schema is asked for, nothing of the file.
- **Settings** (Ctrl+,) finds every setting by what you call it. One that is made where you use it is a click away; how terminals look, dictation and the shortcuts are on the page itself. Every shortcut can be changed.
- **The settings file** `~/.octopus/settings.json` holds most of these choices as text, for your dotfiles or to have them on every computer. Comments and trailing commas are fine. Changes go both ways within seconds and touch only their own line; a missing line means the usual, and a link to the file stays one. If it has a mistake or may only be read, Settings says so and your choices stay as they are. [Every name](#names-in-the-settings-file) is below.
- **While you are away.** Settings can keep the computer awake while an agent works, with its screen or without, and have agents go on when the main window is closed: Octopus is then in the tray of Windows, in the Dock of a Mac, or minimized on Linux.
- **Terminals on slow machines** show what you type at once, underlined until the machine has answered. A password is never shown. If tmux or an editor needs a key that Octopus has too, choose "Terminal first" in Settings.
- **Plugins** add views, commands and terminal themes that others wrote. Add one in Settings from a folder or a Git address. Octopus shows what it adds and what it may read, and installs exactly the files you were shown. A plugin's page runs apart from the app and may load nothing but its own files. [Writing one](PLUGINS.md) takes a folder and a web page.
- **Catalogs of plugins** are Git repositories that list them, such as your team's. Add one under Settings, Plugins, Catalogs, or with `octopus plugins catalog add <address>`; then search and install by name (`octopus plugins find`, `octopus plugins add <id>`). A catalog names the exact files of each release, and other files are refused. Once a day Octopus looks for newer versions and says so, installs them, or does nothing, as you choose. One that wants to do more than before always waits for you.
- **Dictation** (Ctrl+Shift+D, tap or hold) writes what you say where your cursor is: in a task, a chat, a terminal, a page or the editor. It is heard by [whisper.cpp](https://github.com/ggml-org/whisper.cpp) on this computer, so no sound leaves it, and nothing is sent off by itself. The app offers the download the first time, 60 MB with the usual model. The same from a terminal:

  ```sh
  octopus dictation get small        # tiny, base, small or large
  octopus dictation set --language en --words "Tauri, Dagre"
  octopus dictation hear note.wav
  ```
- **The status island** is a separate always-on-top window, pinned to the top of the screen. It shows what needs you first, then problems, finished tasks and work in progress. It can be on, limited to "when needed", or off.

```powershell
cd apps/desktop; npm ci; npm run tauri dev
```

### Names in the settings file

| Name | Values, the usual one first |
| --- | --- |
| `app.language` | `"computer"`, or `"en"`, `"de"`, `"es"`, `"fr"`, `"ja"`, `"ko"`, `"pt-BR"`, `"ru"`, `"tr"`, `"zh-Hans"`, `"zh-Hant"` |
| `app.island` | `"always"`, `"needs"`, `"off"` |
| `app.keepAwake` | `"never"`, `"work"`, `"screen"` |
| `app.closing` | `"end"`, `"stay"` |
| `app.updates` | `"releases"`, `"candidates"`, `"off"` |
| `terminal.theme` | `"Octopus"`, or the name of a theme you have |
| `terminal.fontSize` | `12`, or `10`, `11`, `13`, `14`, `16`, `18`, `20` |
| `terminal.highContrast` | `false`, `true` |
| `terminal.shortcutsFirst` | `"app"`, `"terminal"` |
| `terminal.showTypingAtOnce` | `"slow"`, `"never"`, `"always"` |
| `browser.links` | `"near"`, `"all"`, `"none"` |
| `browser.openLinksAs` | `"tile"`, `"tab"` |
| `browser.noteDetails` | `"few"`, `"all"` |
| `chat.sendWith` | `"enter"`, `"ctrl"`, `"shift"` |
| `chat.steps` | `"all"`, `"failed"`, `"none"`, `"answers"` |
| `editor.autoSave`, `editor.formatOnSave`, `editor.wrapLines`, `editor.vim` | `false`, `true` |
| `editor.markdownAsPage`, `editor.jsonSchemas` | `true`, `false` |
| `keys.palette`, `keys.files`, `keys.new`, `keys.chat`, `keys.reopen`, `keys.big`, `keys.float`, `keys.inbox`, `keys.next`, `keys.dictate`, `keys.settings` | `"default"`, keys such as `"Ctrl Shift K"`, or `""` for none |

Accounts, keys, folders, commands and what agents may do are not in the file, and are ignored there.

### Agents side by side

Six or seven agents can work on one project at once, and you never get a merge conflict to solve (ADR-054).

- **New agent** starts Claude Code, Codex, Gemini CLI or any other in a workspace of its own. Several can start at once.
- **What a workspace gets** is in `.octopus/workspace.toml`, or in the `conductor.json` or `.superset/config.json` that a project already has. `.worktreeinclude` lists ignored files to copy, by path or by pattern (`**/*.local`). Setup commands run once you trust them and know where they are from `OCTOPUS_ROOT_PATH`, `OCTOPUS_WORKSPACE_PATH` and `OCTOPUS_WORKSPACE_NAME`, or by the names Orca, Conductor and Superset use.
- **A mark** shows when two of them change the same lines, while they still work.
- **Land** brings one agent's work into the project: merged with what is newest, checked, and only then in. If it collides, its own agent is told in its terminal, settles it and it lands by itself.
- **The Orchestrator** plans so that no two workers change the same file at the same time, and does an item again when its result does not fit the others.
- **A race** gives one task to several agents. Compare what they made and pick one: it lands, the others are put away.
- **One task over several projects**: the agent gets a folder with a worktree of each, and its work lands in all of them or in none.
- **Hand over** lets another agent go on where one stopped, with what was said so far.
- **Running** lists the agents of all projects, here and on your other machines: who needs you, who works, who is done. The clock on a card puts an agent off for an hour, until tomorrow or for a week; it comes back sooner when something is new.
- **Windows**: put one agent, or the whole project, in a window of its own, for a second screen. An agent is in one window at a time, closing the window brings it back, and the windows open again where they were.
- An agent can say where it is with `octopus note "tests pass, now the docs"`, and give values by name that go away by themselves: `octopus note --set tests=12/40 --for 10m`.
- **What is new elsewhere** shows for a moment in the corner while you look at another agent, and as a notification while you are in another program. Ctrl Shift E goes to the agent that has waited longest for you, and pressed again to the next. An answer you saw in its chat is not news in the inbox.

**Chats from a script or another agent.** Everything a chat does in the app, `octopus chat` does on the command line, with the Octopus that runs on this computer (ADR-105):

```sh
octopus chat new claude "Fix the failing test" --wait       # prints what it answered
octopus chat new codex "Write the docs" --new-workspace     # prints the chat's id
octopus chat new codex "Go on" --branch fix-login           # in a workspace on a branch that is there
octopus chat say 3fa9 "Also the changelog"                  # by the start of its id, or its title
octopus chat wait 3fa9 81bc --timeout 1200
octopus chat read 3fa9 --last 5
octopus chat reply 3fa9 2                                   # an answer by number or name, or a text
octopus notify "The backup is done" --body "14 GB"          # a notification, also in the inbox
octopus events --json                                       # a line each time an agent begins, is done or needs you
```

`wait`, and `new` and `say` with `--wait`, return 0 when the work is done, 3 when something is asked and 4 when the time is over. What an agent asks to be allowed, another agent cannot allow with this: it waits for you. Agents learn the commands from [`skills/octopus`](../skills/octopus/SKILL.md).

### Web pages, other apps and phones

A page, an emulator or a simulator is a tile beside the agents, and the agents work with the same one (ADR-081 to ADR-083).

- **Web pages** are shown by the Chrome, Edge, Brave or Chromium you have, without its window. Point at something on the page, write what should change, and an agent gets the element, its styles and a picture. You can also draw on the page. Notes are kept with the tab until they are sent, and `octopus browser notes` shows them to an agent. "Fit to width" makes a wide page fit its tile and is remembered for the site. Links open as a tile beside the agent or as a tab of it, as you choose in Settings. Tabs belong to a workspace, profiles keep sign-ins apart, and a page can go through one of your machines, whose `localhost` it then is. Extensions, saved passwords, passkeys and files that a page asks for need a window: *Go on in a window* in the menu of a page opens its profile in one, and when you close it, the page goes on in its tile, signed in.
- **Other apps**: agents read a window by its accessible names and press its buttons, on Windows, macOS and Linux, while your pointer and keyboard stay yours. You allow each app for each project the first time.
- **Phones**: Android emulators and phones through `adb`, iOS simulators through Xcode's tools. Tap, swipe and type in the tile.

Agents do it with `octopus browser`, `octopus computer` and `octopus phone`. [`skills/octopus`](../skills/octopus/SKILL.md) teaches them these commands. `octopus skills guide` prints it, any installer of Agent Skills can take it from this repository, and `octopus skills import skills/octopus` gives it to Octopus's own agents.

On a company's computer, an administrator can limit providers, agents, the cloud, chat services and plugins with a policy (ADR-057). When something goes wrong, `octopus report` prints versions and Octopus's own errors, without your tasks, files or keys, to send to whoever helps.

### Bots, schedules and webhooks

A bot waits for work: from you, on a schedule, from another program, or from people you name on Telegram, Slack, Discord, Lark, iMessage, GitHub or Linear (ADR-052, ADR-098).

```powershell
octopus bots templates
octopus bots add triage --template issue-triage --agent claude
octopus bots ask triage "What is new since Monday?"
octopus bots connect triage telegram
octopus bots allow triage telegram:123456
octopus automations add standup --schedule "RRULE:FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR;BYHOUR=9" --bot triage --task "Write today's standup."
octopus inbox
```

There are 24 templates to start from. A bot works on one request at a time; what is asked meanwhile waits in a row.

**Chats.** You can have several chats with a bot side by side: "New chat" on its page, or `octopus bots chats triage new` and `octopus bots ask triage --chat ID "..."`. Each knows what was said in it and not in the others; what the bot remembers is known in all. A closed chat can be opened again. With other people a conversation is where they write: a thread on Slack or Lark, a topic on Telegram, or a row of replies anywhere.

**Who does the work.** `octopus bots set triage --agent codex --agent-model gpt-5 --effort high`, or "Settings" on its page. `octopus bots folder triage Upkeep` sorts it into a folder of the list; `octopus bots folder triage` takes it out.

**Files.** When a bot hands over a file of the folder it works in, it goes with the answer: up to 5, each up to 8 MB. Files that may hold secrets are never sent, and before a file goes to somebody else you are shown it and asked. `octopus bots files triage ITEM FOLDER` copies them to look at. GitHub and Linear take no files.

**Services.** Each needs an app or a bot of your own there; its key stays in this computer's keychain.

| Service | Key | Where it listens |
|---|---|---|
| Telegram | the token from @BotFather | every chat it is in, or those you name; topics are kept apart |
| Slack | a bot token with `channels:history`, `groups:history`, `im:history`, `chat:write`, and `files:write` for files | the channels you name |
| Discord | a bot token, with the Message Content intent | the channels you name. `discord:role/ID` in the list of who may ask lets in everybody with that role |
| Lark, Feishu | `APP_ID:APP_SECRET` of an app with the bot switched on and `im:message`, `im:message.group_msg`, `im:chat:readonly`; for Feishu add `--url https://open.feishu.cn` | the chats you name (`oc_...`); in a group when it is called |
| iMessage | none; only on a Mac, which asks for Full Disk Access and for the use of Messages | the numbers and addresses you name. It answers as you, and says that a bot wrote it |
| GitHub, Linear | your own `gh`, or the key of `octopus connect linear` | comments that start with `/its-name` |

What other people write is only looked at: a bot changes nothing on their word until you have read what it would do and said yes. A schedule `webhook` gets an address and a secret with `octopus automations hook NAME`; calls must be signed with it. A run that was missed, or failed before it began, has "Rerun" in its schedule's history: it is made up for once, and the bot or agent is told when it was due, so that "yesterday" is the day before then. Through your own relay the address works from outside, and the relay can read what a call says.

A bot can also be shown your newest Gmail and your Google Calendar, and leave its mails as drafts there (ADR-085). You sign in to a Google app of your own, a "Desktop app" client with the Gmail and Calendar APIs switched on; the app's form says how. Octopus sends no mail. Only what you ask a bot yourself gets any of it, never somebody on a chat.

```powershell
octopus connect google --client <client id> --drafts
octopus bots add mate --agent claude --google-mail "is:unread" --google-days 2 --google-drafts
octopus automations add replies --schedule "mail: from:ann is:unread" --bot mate --task "Draft an answer."
octopus automations add before --schedule "event: 10" --bot mate --task "What should I know for this meeting?"
```

A paired phone can be told when an agent needs you or is done: open its page from `octopus cloud pair` and turn notifications on.

### Continue on another machine

Octopus syncs through storage you own. Nothing is uploaded until you push, and everything is encrypted on your device first.

```bash
octopus cloud connect folder /mnt/nas/octopus     # or: s3 --endpoint ... --bucket ..., or: relay https://...
octopus cloud push
octopus cloud sync verified                         # optional: push by itself whenever work verifies
#   or: sync done (when an agent finishes), sync changes --files 10 --quiet-minutes 2
octopus cloud handoff push                          # queueing work for other machines sends this copy's work first
octopus cloud invite                               # holds the project key: use it only on your own devices

# on the other machine, in an empty folder
octopus cloud join <code> --repo ~/work/app
octopus providers price <preset/model> --in <USD> --out <USD>   # per million tokens, so the limit below can be measured
octopus runtime serve --repo ~/work/app --model <preset/model> --allow-check "cargo test" --max-usd-per-day 5

# from any joined device
octopus cloud queue --task "Fix the failing test" --check "cargo test"
octopus cloud jobs
octopus cloud catch-up
```

Let another machine do the work while this one is off. `octopus host` reaches it with your own SSH setup, or through WSL; `octopus machine` creates one in your own Hetzner or DigitalOcean account, at a price you accept first:

```bash
octopus service install                            # optional: the API at login, so terminals outlive the app
octopus host add box ssh me@192.168.1.20           # or: host add ubuntu wsl Ubuntu
octopus host add pc ssh me@192.168.1.30 --windows  # a Windows machine with its OpenSSH server and Git
octopus host sign-in box                           # when its ssh asks for a passphrase, a password or a code
octopus host deploy box --model <preset/model> --env ANTHROPIC_API_KEY --allow-check "cargo test"
octopus files ls --host box                        # its files there: also get, put, find, mv, rm
octopus terminal --host box -- cargo test          # or a shell, in the project's folder there
octopus ports --host box                           # what listens there; ports forward 3000 --host box

octopus machine sizes hetzner
octopus machine create box --provider hetzner --size <size> --region <region>
octopus machine delete box                         # a machine costs money until it is deleted
octopus machine schedule box --in 8h               # delete it later; kept while work on it is unfinished
octopus costs                                      # this month so far, and where it is heading
```

Octopus knows no model prices itself. Give each model's once with `octopus providers price`, or in the Cloud view. What Anthropic charges for writing to its cache is counted at 1.25 times the input price. `octopus costs` then counts runs, the Advisor, the Orchestrator, its workers and the skill assistant, including the recorded calls from before you set the price.

Provider support is tested against stand-in APIs, not yet against a real account.

A push is refused while any version it would upload holds files that look like secrets. `--without-history` uploads the project as it is now and leaves earlier versions on this device. The desktop app has all of this in its Cloud view.

The app's Terminal view runs shells and agent CLIs in the project, on this computer or on a connected machine. A terminal keeps running while you are in another view, and ends when you quit Octopus. Resources shows the memory and processor each terminal's programs use, also on a machine or in WSL, and a terminal can have a memory limit: on this computer Octopus ends it when its programs go over; on a machine, systemd holds it to the limit (`octopus host shell --memory`).

The Files view shows the project's files here and on the machines it is on, copies files both ways, searches them by name or text, renames and deletes them, and colours what git says has changed.

What a project needs from a machine goes in `.octopus/environment.toml`. Octopus compares it with a machine before it sends the project there:

```
octopus environment init                # a first one, from the project's files
octopus environment check --host box    # what that machine lacks
octopus environment setup --host box    # its setup commands, after you have seen them
octopus environment export devcontainer # or dockerfile, cloud-init
```

The desktop app's Environment view does the same: it compares the recipe with this computer and each machine, runs setup in a terminal after showing every command, and shows the exports.

Keys a project needs go in its secrets, kept in the system keychain and not in the project:

```
octopus secrets set DATABASE_URL        # asks for the value
octopus secrets run -- npm test         # has DATABASE_URL in its environment
```

Shells in the Terminal view get them too. Anything else gets only what you allow:

```
octopus secrets allow DATABASE_URL --checks             # the commands that check work
octopus secrets allow DATABASE_URL --checks --machines  # the same on your other machines
octopus secrets allow DATABASE_URL --agents             # agents you start in a terminal
```

Each call replaces the earlier choice. `--checks` is also for runs nobody watches. The model and its own commands never get the value, and it is hidden in what the checks print. The checks do run code the model wrote, so use a test account. Deploy again after a change: a machine keeps what it was given. Where there is no keychain, set `OCTOPUS_SECRET_DATABASE_URL` instead.

`octopus relay serve` runs a small relay for devices without shared storage; `octopus agents login claude --account work` signs in to a second account in its own folder; `octopus agents set claude --account work --permissions full --model opus --effort high` makes it, that mode, that model and that effort what the next launch uses; `default` goes back to the agent's usual one. `octopus run --agent codex --agent-effort high "..."` says it for one run.

`octopus commands add test -- cargo test` saves a quick command for the project; the app's New terminal opens it under Saved.

`octopus automations add deps --schedule "0 2 * * *" --agent claude --task "update dependencies"` runs a task every night while Octopus's service runs; `--precheck CMD` runs it only when that command succeeds.

`octopus mcp add github --env GITHUB_TOKEN -- npx -y @modelcontextprotocol/server-github` adds an MCP server once for every agent; the token's value stays in your environment. With `--private NAME` it is kept in the OS keychain instead, and with `--sign-in` you sign in once in the browser (`octopus mcp sign-in NAME`): agents use the server through Octopus and never see the key. `octopus mcp paste` takes what a server's documentation shows, `octopus mcp find` lists the servers your agents already have, and `octopus mcp check NAME` says what is wrong with one. In the app all of this is on the MCP servers page.

Some servers have pages of their own for what a tool gives back, such as a chart or a form (MCP Apps). In a chat such a page is shown in the conversation, and can be made larger. It uses the server the agent uses. Before it sends a message, opens a link, or uses a tool that does not say it only reads, it asks you; a tool you allowed is not asked about again until the app is closed, and a chat that may do everything is not asked about tools.

`octopus workspace new NAME` makes a git worktree on its own branch for a parallel task, with the ignored files and shared folders `.octopus/workspace.toml` names; its setup commands run once you have trusted that file (`octopus workspace trust --yes`). With `--branch B` it goes on with a branch that is there; that branch stays when the workspace is removed.

A workspace can have a machine of its own. The project says in `.octopus/workspace.toml` how one is made and ended, with the command line of whichever provider you have:

```toml
[[machines]]
name = "sandbox"
create = "./scripts/machine-create.sh"
destroy = "./scripts/machine-destroy.sh"
suspend = "./scripts/machine-stop.sh"     # optional, together with resume
resume = "./scripts/machine-start.sh"
```

`create` ends with one line of JSON that says how to reach the machine, such as `{"ssh": "me@203.0.113.7", "id": "vm-42"}`. It can also say `port`, `identity` (a private key, from the workspace's folder), `host_key` (the machine's public host key, so that you are not asked about it), `folder`, and `"windows": true`; or `{"wsl": "Ubuntu"}` instead of `ssh`. The commands get the workspace in `OCTOPUS_WORKSPACE` and that id in `OCTOPUS_MACHINE_ID`, and the usual environment without your keys: sign in to the provider's command line first, or start them with `octopus secrets run -- `. The machine needs git, and the agent you want there.

```bash
octopus workspace new fix-login --machine sandbox   # or: machine create fix-login sandbox, for one that exists
octopus workspace machine list                      # which there are; one may cost money until it is ended
octopus workspace machine get fix-login             # bring its work here now
octopus workspace land fix-login                    # brings the work here, checks it and lands it
octopus workspace machine suspend fix-login         # and resume
octopus workspace remove fix-login                  # ends the machine too
```

In the app, choose the machine under Where in the New agent dialog. Files that git ignores are not sent.

Octopus in a machine image: set `OCTOPUS_INSTANCE_ID` to the id each copy has, and every copy gets a token of its own and drops the phones of the machine it was copied from. `octopus service reset-identity --yes` does it by hand.

`octopus cloud pair phone` prints a link that opens its web client on a phone, where tasks are queued and the files and changes of the cloud version can be read. With `--live` the phone also reaches this computer while Octopus runs here: terminals, chats with agents, changes to stage and commit, files to edit, pages in the built-in browser, and which account an agent starts as. Whoever has that phone or link can run commands here; `octopus cloud live --remove phone` ends it at once. The relay passes this on and cannot read it.

Other commands: `octopus agents`, `octopus providers`, `octopus status <task>`, `octopus failures [task]`, `octopus doctor`. Add `--json` to `run` for machine-readable events and results. SWE-bench tooling lives in [benchmarks/](../benchmarks/README.md).
