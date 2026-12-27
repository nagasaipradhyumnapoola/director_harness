// What every sample shows. In the real site this file is generated from the
// repository (docs, releases, commits), so nobody edits it by hand.
// State of a feature: none = in the latest release, "next" = pushed, not
// released yet, "part" = works, with a gap named under PLANS.
const REPO = "https://github.com/nagasaipradhyumnapoola/director_harness";

const RELEASE = {
  version: "0.2.0",
  date: "27 December 2026",
  url: REPO + "/releases/latest",
  files: [
    { os: "Windows", main: "Installer", size: "33 MB", also: "MSI, 45 MB" },
    { os: "macOS", main: "Disk image", size: "87 MB", also: "Apple silicon and Intel" },
    { os: "Linux", main: "AppImage", size: "122 MB", also: "Debian package, 48 MB" },
  ],
};

const GROUPS = [
  {
    id: "agents", name: "Agents side by side", color: "#8B9CFF",
    line: "Run several coding agents at once, each in its own copy of the project.",
    items: [
      ["46 agent CLIs", "Claude Code, Codex, Gemini CLI, OpenCode, Cursor, Copilot and more start in the app with your own login.", "part"],
      ["One grid", "Agents, terminals, files and pages share one page. Drag, resize, or stack them as tabs."],
      ["A workspace per task", "Each agent gets its own Git worktree, so they never edit the same files."],
      ["Races", "Give two to six agents one task, compare the results, and keep the best."],
      ["Status island", "A small bar on top of every app shows who is working, done, or waiting for you."],
      ["Running", "Every agent across all projects and machines, with search and filters."],
      ["Hand over", "Pass a conversation to a different agent, with what was said and done."],
      ["Several projects in one task", "Change up to six repositories together. All of it lands, or none."],
      ["Claude agent teams", "Each teammate Claude Code starts gets its own tile.", "part"],
      ["Sleeping agents", "Idle agents stop using memory and wake in the same conversation.", "part"],
    ],
  },
  {
    id: "chat", name: "Chat", color: "#F472B6",
    line: "Talk to any agent in the same chat, or switch to its terminal midway.",
    items: [
      ["Chat or terminal", "One switch moves the same conversation between both."],
      ["Several chats at once", "Each chat is a tab with its own workspace."],
      ["Queue", "Write the next messages while the agent works."],
      ["Commands and files", "Type / for the agent's commands and @ for your files."],
      ["Plan mode and questions", "Agents plan first and ask you when they are unsure."],
      ["Pictures and diagrams", "Diagrams, drawings and pages show inside the answer."],
      ["Views from MCP servers", "What a server shows opens in the chat and works there."],
      ["Dictation", "Speak into any field. Your computer does the listening, not a server."],
      ["Past sessions", "Find, search and resume old Claude Code, Codex and Gemini CLI conversations."],
      ["Reopen what you closed", "The last twelve closed chats and agents come back."],
      ["Advisor", "A read-only helper for planning that cannot touch your files."],
    ],
  },
  {
    id: "proof", name: "Proof", color: "#34D399",
    line: "An agent saying it is done counts for nothing. Checks have to pass.",
    items: [
      ["Verified runs", "A run is verified only when your checks pass on the final files."],
      ["Checked before and after", "A check that already passed cannot prove the change."],
      ["Repair rounds", "Failed checks go back to the agent with the reason."],
      ["Diagnosis", "Finds where a failure starts, not only where it shows."],
      ["Built-in code review", "A second model reads the change and marks what is serious."],
      ["Independent evaluator", "Judges the requirements that no command can test."],
      ["Protected files", "Name tests the agent may not change."],
      ["Budgets", "Set limits on calls, tokens, minutes and money."],
      ["Profiles", "Small tasks stay quick. Risky ones get stricter checks."],
      ["Policies", "Project rules enforced in code, once you trust them."],
    ],
  },
  {
    id: "orchestrator", name: "Orchestrator and RSI", color: "#F5A524",
    line: "Give one goal. It plans, hands out the work and joins what passes.",
    items: [
      ["Orchestrator", "Splits a goal into pieces, gives them to workers and follows up."],
      ["Cannot write by itself", "It plans and checks. Only workers change files, in copies."],
      ["Only verified work lands", "Merged results are checked again before your project changes."],
      ["Agents as workers", "Claude Code and Codex do the pieces with your subscription.", "next"],
      ["Agents as planners", "Claude Code or Codex can plan too, with no API key.", "next"],
      ["Talk with it", "It asks when only you know the answer, then carries on.", "next"],
      ["RSI", "Give it an objective, such as a faster parser. It tries changes in copies."],
      ["Measured gains only", "A change that breaks a must-hold measure is thrown out."],
      ["Held-out tasks", "Judges its ideas on tasks it has never seen."],
    ],
  },
  {
    id: "models", name: "Models and accounts", color: "#FACC15",
    line: "Bring your own subscriptions, keys or local models.",
    items: [
      ["Subscriptions", "Use the plans you already pay for, through each agent's own login."],
      ["Any provider", "Anthropic, OpenAI, Gemini, OpenRouter, Groq, DeepSeek, xAI, Mistral and others."],
      ["Local models", "Ollama, LM Studio, vLLM and llama.cpp, checked against your memory first."],
      ["Several accounts", "Switch between Claude Code or Codex accounts without signing in again."],
      ["Go on at a limit", "When one account runs out, the chat continues as the next."],
      ["Usage", "Tokens, cost estimates, limits and when they reset."],
      ["Balances", "What is left on DeepSeek, Moonshot and OpenRouter."],
      ["Keys stay in your keychain", "Also reads from 1Password and AWS Secrets Manager."],
    ],
  },
  {
    id: "review", name: "History and review", color: "#60A5FA",
    line: "See what changed, who changed it, and go back at any time.",
    items: [
      ["Time Machine", "Every version, with its author and device. Works without Git."],
      ["Restore anything", "Going back keeps your unsaved work in a version of its own."],
      ["Person or agent", "Every line shows who wrote it."],
      ["Review page", "Diffs, pictures before and after, and comments on lines."],
      ["Send comments as one task", "The agent gets all your notes together."],
      ["Commit and push", "With a drafted message and a safe forced push."],
      ["Pull requests", "GitHub and GitLab, with checks, stacks and merge when ready."],
      ["Issues", "GitHub, GitLab, Linear and Jira. Start one as a workspace."],
      ["Boards", "Drag cards between columns without leaving the app."],
    ],
  },
  {
    id: "workspace", name: "Editor, terminal, browser", color: "#22D3EE",
    line: "The tools around the agents, in the same window.",
    items: [
      ["Code editor", "Autosave, format on save, and a warning when someone else changed the file."],
      ["Terminals", "PowerShell, Git Bash, WSL and SSH, with your Ghostty or Warp theme."],
      ["Files", "Search, preview, drop in and rename."],
      ["Markdown pages", "Write as a page or as text."],
      ["Viewers", "PDF, notebooks, tables, diagrams, sound and film."],
      ["Built-in browser", "Real tabs that you and your agents share."],
      ["Point at a page", "Click something on a page, say what to change, and send it to an agent."],
      ["Other apps", "Agents can read and use windows of other programs."],
      ["Phones and emulators", "See, tap and test Android and iOS from a tile."],
      ["Find anything", "One search for projects, agents, files and actions."],
      ["Resources", "What each program uses, with memory limits."],
    ],
  },
  {
    id: "machines", name: "Your machines and phone", color: "#A78BFA",
    line: "Start here, carry on elsewhere. No Octopus server in between.",
    items: [
      ["SSH and WSL", "Run agents on another computer as if it were this one.", "part"],
      ["Your own cloud", "Rent machines in your own Hetzner or DigitalOcean account."],
      ["A machine per workspace", "Made for one task, gone afterwards."],
      ["Continue elsewhere", "Push the project, then catch up on another computer."],
      ["From your phone", "Send tasks, read results and see changes in a web app."],
      ["Private relay", "Host it yourself. It only ever sees encrypted data."],
      ["Keeps going", "Work on a machine continues when you close the app."],
      ["Shutdown times", "Rented machines delete themselves when you say so."],
      ["Notifications", "On your computer and your phone, with quiet projects."],
    ],
  },
  {
    id: "extend", name: "Bots, skills and plugins", color: "#FB7185",
    line: "Make it yours, and let it work while you are away.",
    items: [
      ["Bots", "In Telegram, Slack, Discord, Lark, iMessage, GitHub and Linear."],
      ["24 bot templates", "From bug hunting to watching a deployment."],
      ["Schedules and webhooks", "Start work at a time, or when something happens."],
      ["Skills", "A library that picks the right one for each task."],
      ["Memory", "The project remembers what worked, with the evidence."],
      ["MCP servers", "Set up and sign in once. Every agent can use them."],
      ["Plugins", "Views, commands and themes from a folder or a Git address."],
      ["Eleven languages", "The app and the phone page."],
      ["Command line", "Everything in the app is also a command."],
      ["No telemetry", "Octopus sends nothing about how you use it."],
    ],
  },
];

const PLANS = [
  ["Signed installers", "So Windows and macOS stop warning when you open them."],
  ["Updates by themselves", "The app fetches and checks new versions."],
  ["Homebrew", "Install with one command on a Mac."],
  ["Every agent tried for real", "All 46 with real accounts, not only test copies."],
  ["Benchmark results", "SWE-bench runs, published as they come out."],
  ["More agents that sleep", "OpenCode, Antigravity, Grok and Devin in terminals."],
  ["Claude teams on Windows", "A tile for each teammate, as on macOS and Linux."],
  ["Phone apps in the stores", "The web app does this job until then."],
];

const CHANGES = [
  ["next", "The Orchestrator and RSI work with the agents you have installed"],
  ["next", "Agents that can only read may plan"],
  ["0.2.0", "What MCP servers show is in the chat, and works there"],
  ["0.2.0", "What a view asks for is shown whole before you agree"],
  ["0.1.0", "First release for Windows, macOS and Linux"],
];

// One icon set for all samples: 12 by 12 pixels. Sewn, it is cross-stitch.
const ICONS = {
  agents: "............|.####..####.|.#..#..#..#.|.#..#..#..#.|.####..####.|............|............|.####..####.|.#..#..####.|.#..#..####.|.####..####.|............",
  chat: "............|.##########.|.#........#.|.#.######.#.|.#........#.|.#.####...#.|.#........#.|.##########.|...##.......|...#........|............|............",
  proof: "............|..........#.|.........##.|........##..|.#.....##...|.##...##....|..##.##.....|...###......|....#.......|............|.##########.|............",
  orchestrator: "............|....####....|....####....|.....##.....|.....##.....|.##########.|.#...##...#.|.#...##...#.|###.####.###|###.####.###|............|............",
  models: "............|..########..|.#........#.|.#..####..#.|.#.#....#.#.|.#.#.##.#.#.|.#.#.##.#.#.|.#.#....#.#.|.#..####..#.|.#........#.|..########..|............",
  review: "............|...######...|..#..#...#..|.#...#....#.|.#...#....#.|.#...####.#.|.#........#.|.#........#.|..#......#..|...######...|............|............",
  workspace: "............|############|#..........#|############|#..........#|#.#........#|#..#.......#|#.#..###...#|#..........#|############|............|............",
  machines: "............|.########...|.#......#...|.#......#...|.#...#######.|.#...#....#.|.#####....#.|...#.#....#.|..####....#.|.....#.##.#.|.....######.|............",
  extend: "............|....##......|....##......|.########...|.#......#...|.#......###.|.#......###.|.#......#...|.#......#...|.########...|............|............",
};

// Small drawings of the app. The real site takes screenshots from a build.
const row = (dot, a, b) => `<div class="r"><i style="background:${dot}"></i><b>${a}</b><span>${b}</span></div>`;
const SHOTS = {
  agents: `<div class="tiles">${[["Claude Code", "Editing", "#F472B6"], ["Codex", "Thinking", "#8B9CFF"], ["Gemini CLI", "Done", "#34D399"], ["OpenCode", "Needs you", "#FBBF24"]].map(t => `<div class="t"><b>${t[0]}</b><em style="color:${t[2]}">${t[1]}</em><u></u><u></u><u></u></div>`).join("")}</div>`,
  chat: `<div class="say me">Make the cart remember its items</div><div class="say">I will keep them in the browser and test a reload.</div><div class="df"><p class="m">let items = []</p><p class="p">let items = load("cart")</p></div>`,
  proof: `${row("#34D399", "npm test", "48 passed")}${row("#34D399", "npm run lint", "clean")}${row("#34D399", "API unchanged", "agreed")}<div class="ok">Verified</div>`,
  orchestrator: `${row("#F5A524", "Add rate limiting", "3 pieces")}<div class="in">${row("#34D399", "Middleware", "landed")}${row("#F472B6", "Settings page", "Codex")}${row("#71717A", "Docs", "waits")}</div>`,
  models: `<div class="bar"><b>Claude Max</b><s><i style="width:64%;background:#FACC15"></i></s></div><div class="bar"><b>Codex Plus</b><s><i style="width:31%;background:#8B9CFF"></i></s></div><div class="bar"><b>Local model</b><s><i style="width:12%;background:#34D399"></i></s></div>`,
  review: `${row("#34D399", "Verified: cart test", "Codex")}${row("#60A5FA", "Before the refactor", "you")}${row("#60A5FA", "New header", "Claude Code")}${row("#71717A", "First version", "you")}`,
  workspace: `<div class="df"><p>fn total(cart: &Cart) {</p><p class="m">  cart.sum()</p><p class="p">  cart.sum() - cart.discount()</p><p>}</p></div><div class="df"><p>$ cargo test</p><p class="p">test result: ok</p></div>`,
  machines: `${row("#34D399", "This computer", "2 agents")}${row("#34D399", "Office PC", "1 agent")}${row("#F5A524", "Rented machine", "off at 18:00")}${row("#8B9CFF", "Phone", "paired")}`,
  extend: `<div class="say me">@octopus why did the deploy fail?</div><div class="say">A missing setting. I can open a fix.</div>${row("#FB7185", "Nightly check", "02:00")}`,
};
const shot = id => `<div class="shot"><div class="bar0"><i></i><i></i><i></i></div>${SHOTS[id]}</div>`;
const stateWord = s => s === "next" ? "Next release" : s === "part" ? "Works, still growing" : "";
const total = GROUPS.reduce((n, g) => n + g.items.length, 0);
