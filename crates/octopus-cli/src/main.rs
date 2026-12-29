//! `octopus` command-line client.

/// A line of a run's result: on stdout, or in the run's log.
macro_rules! say {
    ($($t:tt)*) => { octopus_core::say::out(format_args!($($t)*)) };
}
/// A line about how a run goes: on stderr, or in the run's log.
macro_rules! tell {
    ($($t:tt)*) => { octopus_core::say::err(format_args!($($t)*)) };
}

mod advisor_cmd;
mod agents_cmd;
mod askpass;
mod automations_cmd;
mod bots_cmd;
mod browser_cmd;
mod carry;
mod chat_cmd;
mod cloud_cmd;
mod commands_cmd;
mod computer_cmd;
mod costs_cmd;
mod dictation_cmd;
mod environment_cmd;
mod eval_cmd;
mod files_cmd;
mod host_cmd;
mod inbox_cmd;
mod live_cmd;
mod machine_cmd;
mod machine_ends;
mod mcp_cmd;
mod memory_cmd;
mod orchestrate_cmd;
mod phone_cmd;
mod plugins_cmd;
mod profiles_cmd;
mod providers_cmd;
mod rented;
mod review_cmd;
mod rsi_cmd;
mod runs_cmd;
mod said_cmd;
mod secrets_cmd;
mod service_cmd;
mod sessions_cmd;
mod skills_cmd;
mod team_cmd;
mod update_cmd;
mod usage_cmd;
mod verified_sync;
mod versions_cmd;
mod worker_cmd;
mod workspace_cmd;

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use octopus_agents::{AgentPermissions, AgentSpec, AgentTransport};
use octopus_contracts::{
    AcceptanceCriterion, BudgetLimits, Event, EventKind, GoalContract, Pricing, TaskState,
};
use octopus_core::{
    AgentReviewer, Backend, Element, Journal, Kernel, ModelTier, Profile, ReviewMode, Reviewer,
    RunConfig, RunResult, context::TaskContext, identity, policy::Policies, run_task_with,
};
use octopus_providers::{HttpProvider, PRESETS};
use octopus_tools::{SecretEnv, ToolLimits, Toolbox, Workspace};
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

#[derive(Parser)]
#[command(name = "octopus", version, about = "Octopus: verified AI coding runs")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run one task to a verified (or honestly unverified) end.
    Run(Box<RunArgs>),
    /// List supported agent CLIs and which are installed.
    Agents {
        #[arg(long, global = true)]
        json: bool,
        #[command(subcommand)]
        action: Option<agents_cmd::AgentsAction>,
    },
    /// Model providers: presets, accounts, keys (OS keychain), model
    /// discovery, local servers and agent CLI logins.
    Providers(providers_cmd::ProvidersArgs),
    /// Serve the local API for the desktop app: loopback HTTP and a
    /// WebSocket event stream, behind the token in <home>/server/token.
    Serve {
        /// 0 picks a free port; the chosen one is in <home>/server/server.json.
        #[arg(long, default_value_t = 7860)]
        port: u16,
        /// 127.0.0.1 or ::1; nothing else is accepted.
        #[arg(long, default_value = "127.0.0.1")]
        host: std::net::IpAddr,
    },
    /// Show the state of a task.
    Status {
        task_id: String,
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// List diagnosed failures (symptom, suspected cause, confidence,
    /// outcome) for one task, or the project's most recent.
    Failures {
        task_id: Option<String>,
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        #[arg(long)]
        state_dir: Option<PathBuf>,
        #[arg(long, default_value_t = 20)]
        limit: u32,
        #[arg(long)]
        json: bool,
    },
    /// Inspect and correct project memory.
    Memory(memory_cmd::MemoryArgs),
    /// Print what lets a shell complete `octopus` commands with Tab.
    Completions { shell: clap_complete::Shell },
    /// The skill library: list, import, pin, exclude, trust, route.
    Skills(skills_cmd::SkillsArgs),
    /// Project Advisor: a read-only conversation about the project; what it
    /// proposes happens only when you apply it.
    Advisor(advisor_cmd::AdvisorArgs),
    /// Agent session history: find, search, import and resume the sessions
    /// of Claude Code, Codex and Gemini CLI with their original model, here
    /// or with --host on one of your machines.
    Sessions(sessions_cmd::SessionsArgs),
    /// Execution profiles: list, show, and results per profile and task kind.
    Profiles(profiles_cmd::ProfilesArgs),
    /// Run a suite of fixture tasks under several profiles and compare.
    Eval(eval_cmd::EvalArgs),
    /// Native version control without Git: checkpoints, Time Machine,
    /// branches, compare, restore and merge.
    Versions(versions_cmd::VersionsArgs),
    /// The Orchestrator: plans work, delegates it to workers in isolated
    /// copies, supervises them and integrates what they verify. It never
    /// writes production code itself.
    Orchestrate(orchestrate_cmd::OrchestrateArgs),
    /// Does one work item for an Orchestrator on another machine, which
    /// starts this and talks to it.
    #[command(hide = true)]
    Worker,
    /// Does the runs of the Octopus server that starts this, side by side
    /// in one process, and is told of them on stdin.
    #[command(hide = true)]
    Runs,
    /// Storage you own: connect it, Push to Cloud and Catch Up by hand,
    /// invite and pair devices, and queue work for remote compute.
    Cloud(cloud_cmd::CloudArgs),
    /// The self-hostable relay: sealed storage for paired devices and the
    /// mobile web client.
    Relay(cloud_cmd::RelayArgs),
    /// The headless runtime: runs queued jobs on compute you own while your
    /// laptop is off.
    Runtime(cloud_cmd::RuntimeArgs),
    /// Other machines that run this project's work: SSH hosts and WSL.
    Host(host_cmd::HostArgs),
    /// The project's secrets: environment variables kept in the OS keychain
    /// and handed to the terminals and commands you start.
    Secrets(secrets_cmd::SecretsArgs),
    /// What the project needs from a machine: check this one or another,
    /// set it up, export it for containers.
    Environment(environment_cmd::EnvironmentArgs),
    /// What this month costs so far, and is likely to cost by its end.
    Costs(costs_cmd::CostsArgs),
    /// What the agent CLIs on this computer used, and how much of their
    /// accounts' limits is gone.
    Usage(usage_cmd::UsageArgs),
    /// The project's files, here or with --host on one of your machines.
    Files(files_cmd::FilesArgs),
    /// The app's chats with agents, for scripts and other agents: begin one,
    /// say something, wait for the answer, read and reply.
    Chat(chat_cmd::ChatArgs),
    /// Tell the user something: a notification, which the inbox keeps.
    Notify {
        #[arg(required = true)]
        title: Vec<String>,
        /// What there is to say about it.
        #[arg(long)]
        body: Option<String>,
        /// It waits for the user.
        #[arg(long)]
        needs_you: bool,
    },
    /// A line each time an agent begins, is done or needs the user.
    Events {
        #[arg(long)]
        json: bool,
    },
    /// Leave a line on your own tile in the desktop app: agents say with it
    /// where they are. Run it in the workspace or terminal you work in.
    Note {
        /// The line; without it, all that is there goes.
        text: Vec<String>,
        /// A value with a name beside the line, such as tests=12/40; may be
        /// given again. Without a value, it goes.
        #[arg(long, value_name = "NAME=VALUE", value_parser = named_value)]
        set: Vec<(String, String)>,
        /// How long the values hold unless they are set again, such as 90s,
        /// 10m or 2h.
        #[arg(long = "for", value_name = "TIME", requires = "set", value_parser = lasting)]
        lasts: Option<std::time::Duration>,
    },
    /// The built-in browser, for agents and scripts: the tabs of the folder
    /// this is run in, the same that the app shows.
    Browser(browser_cmd::BrowserArgs),
    /// Other apps of this computer, for agents and scripts: read a window and
    /// use what is in it. You allow each app the first time.
    Computer(computer_cmd::ComputerArgs),
    /// Android emulators and iOS simulators, for agents and scripts: see the
    /// screen, tap, type and install.
    Phone(phone_cmd::PhoneArgs),
    /// What the hooks of an agent in a terminal of Octopus's call
    /// (ADR-068).
    #[command(hide = true, disable_help_flag = true)]
    AgentSaid {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Speaks for an agent in a chat of the app that cannot itself
    /// (ADR-092).
    #[command(hide = true)]
    ChatFor {
        agent: String,
        #[arg(long)]
        project: Option<String>,
        /// The chat's folder for what MCP servers show.
        #[arg(long)]
        views: Option<PathBuf>,
    },
    /// Stands in for tmux where an agent has a team (ADR-067).
    #[command(hide = true, disable_help_flag = true)]
    Tmux {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// A command or a shell in the project's folder, here or with --host.
    Terminal(files_cmd::TerminalArgs),
    /// Ports something listens on, here or with --host; or open one of a
    /// machine's here.
    Ports(files_cmd::PortsArgs),
    /// Tasks that run on a schedule.
    Automations(automations_cmd::AutomationsArgs),
    /// Bots: named helpers with a purpose, a memory and their own workspace.
    Bots(bots_cmd::BotsArgs),
    /// What wants you, went wrong or is done, across projects.
    Inbox(inbox_cmd::InboxArgs),
    /// Quick Commands: commands and agent launches saved by project.
    Commands(commands_cmd::CommandsArgs),
    /// RSI: improvement towards an objective, in isolated experiments.
    Rsi(rsi_cmd::RsiArgs),
    /// Installs a newer release, checked against its published checksums.
    Update(update_cmd::UpdateArgs),
    /// Speech to text on this computer; nothing that is said leaves it.
    Dictation(dictation_cmd::DictationArgs),
    /// Plugins: views, commands and terminal themes that others wrote.
    Plugins(plugins_cmd::PluginsArgs),
    /// MCP servers added once, for every agent.
    Mcp(mcp_cmd::McpArgs),
    /// The project's Git: status, staging, commits, push, conflicts.
    Git(review_cmd::GitArgs),
    /// Pull requests on GitHub (`gh`) and GitLab (`glab`): checks, stacks,
    /// opening, merging when ready.
    Pr(review_cmd::PrArgs),
    /// Issues on GitHub, GitLab, Linear and Jira, and workspaces for them.
    Issues(review_cmd::IssuesArgs),
    /// Connects Linear, Jira, and Google for your bots, with your own keys.
    Connect(review_cmd::ConnectArgs),
    /// Comments on lines of a change, sent to an agent as one task.
    Comments(review_cmd::CommentsArgs),
    /// Workspaces as git worktrees, each on its own branch.
    Workspace(workspace_cmd::WorkspaceArgs),
    /// Run Octopus's API at login, apart from the desktop app, so
    /// terminals and work go on after the app is closed.
    Service(service_cmd::ServiceArgs),
    /// Machines in your own cloud account: sizes and prices, create, what
    /// they cost, delete.
    Machine(machine_cmd::MachineArgs),
    /// Describe the project: languages, packages and dependencies, entry
    /// points, test commands, known failures (the digital twin).
    Twin {
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        #[arg(long)]
        state_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Show the project's policies (.octopus/policies/*.toml) and check
    /// that they parse.
    Policies {
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        /// Confirm these exact policy files, so their rules and required
        /// checks apply. Any later change needs confirming again.
        #[arg(long)]
        trust: bool,
        #[arg(long)]
        json: bool,
    },
    /// A report about this install to send to whoever helps you: versions
    /// and Octopus's own errors, without tasks, chats, files or keys. It is
    /// printed, never sent.
    Report {
        /// Write it to this file instead.
        #[arg(long, short)]
        out: Option<PathBuf>,
    },
    /// Check the environment: tools, keys, agents.
    Doctor {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Permissions {
    /// The agent may edit workspace files without asking.
    Edits,
    /// The agent may do anything without asking. Use in sandboxes only.
    Full,
}

#[derive(Clone, Copy, ValueEnum)]
enum TransportArg {
    /// Headless when the registry has it, otherwise ACP.
    Auto,
    Headless,
    /// Agent Client Protocol over stdio.
    Acp,
}

#[derive(Clone, Copy, ValueEnum)]
enum ProfileArg {
    /// The simplest sufficient profile for this task, chosen from its
    /// wording, checks and protected paths; the reasons are journaled.
    Auto,
    /// The task and its checks, one repair round; no compiled context,
    /// baseline or diagnosis.
    Direct,
    /// Compiled context, baseline, reproduction, diagnosis, two repair
    /// rounds, advisory review.
    #[value(alias = "full")]
    Standard,
    /// Standard plus a third repair round, for hard failures.
    Diagnostic,
    /// Diagnostic plus a blocking review, for sensitive changes.
    HighAssurance,
    /// Benchmark baseline: shell tool only, no masking, no repair rounds.
    Bare,
}

#[derive(Clone, Copy, ValueEnum)]
enum TierArg {
    /// From the model's family; an unknown model counts as light.
    Auto,
    Strong,
    /// Never starts at `direct`; `write_file` only creates files.
    Light,
}

#[derive(Clone, Copy, ValueEnum)]
enum ElementArg {
    Context,
    Baseline,
    Reproduce,
    Diagnosis,
    Repairs,
    Review,
    Masking,
}

#[derive(Clone, Copy, ValueEnum)]
enum ReviewArg {
    /// No code review.
    Off,
    /// Review the change; blocking findings get one repair round each, but
    /// never change the final state.
    Advisory,
    /// As advisory, and unresolved critical or major findings hold the run
    /// at PARTIALLY_VERIFIED.
    Blocking,
}

#[derive(Args)]
struct RunArgs {
    /// What to do, in plain words.
    #[arg(long, short, required_unless_present = "task_file")]
    task: Option<String>,
    /// Read the task from a file instead (long issue texts, benchmarks).
    #[arg(long, conflicts_with = "task")]
    task_file: Option<PathBuf>,
    /// Repository to work in.
    #[arg(long, default_value = ".")]
    repo: PathBuf,
    /// Native loop with a model: `preset/model`, e.g. `anthropic/claude-sonnet-4-5`.
    #[arg(
        long,
        short,
        conflicts_with = "agent",
        required_unless_present = "agent"
    )]
    model: Option<String>,
    /// Drive an external agent CLI instead, e.g. `claude`, `codex`, `gemini`.
    #[arg(long, short)]
    agent: Option<String>,
    /// Model passed to the external agent's own --model flag.
    #[arg(long, requires = "agent")]
    agent_model: Option<String>,
    /// How long the agent thinks, e.g. `low` or `high` (claude, codex).
    #[arg(long, requires = "agent")]
    agent_effort: Option<String>,
    /// Default: what `octopus agents set` chose for the agent, else edits.
    #[arg(long, value_enum, requires = "agent")]
    agent_permissions: Option<Permissions>,
    /// Only look: nothing in the project is changed and no command is run.
    /// The answer is the work. An agent needs a read-only mode: claude or
    /// codex.
    #[arg(long, conflicts_with = "agent_permissions")]
    read_only: bool,
    /// Go on with an earlier session of the agent, by its id (claude, codex).
    #[arg(long, requires = "agent")]
    agent_session: Option<String>,
    /// How to talk to the agent CLI.
    #[arg(long, value_enum, default_value = "auto", requires = "agent")]
    agent_transport: TransportArg,
    /// Override the provider's base URL (OpenAI-compatible servers, proxies).
    #[arg(long, requires = "model")]
    base_url: Option<String>,
    /// Acceptance command; exit 0 = pass. Repeatable. Without one the run can
    /// never be VERIFIED.
    #[arg(long = "check")]
    checks: Vec<String>,
    /// Command that must keep passing, e.g. the existing test suite. A check
    /// that passed before the work and fails after is reported as a
    /// regression. Repeatable.
    #[arg(long = "regression")]
    regressions: Vec<String>,
    /// A requirement no command can check, in plain words. Judged after the
    /// checks pass by the evaluator (--review-agent or --review-model, else
    /// --model) with a hidden control requirement. It can hold a run back,
    /// never verify it alone. Repeatable.
    #[arg(long = "require")]
    requirements: Vec<String>,
    /// File or directory that defines how the work is checked (tests,
    /// fixtures). The agent may not change it; if it does, the run cannot be
    /// verified until it is restored. Repeatable.
    #[arg(long = "protect")]
    protected: Vec<String>,
    /// Give the agent only the task: no project memory, project description
    /// or skills (for comparing what the context is worth).
    #[arg(long)]
    no_context: bool,
    /// Push nothing, also when this project syncs after verified work.
    #[arg(long)]
    no_sync: bool,
    /// A skill for this task: a package folder written as a path (`./x`,
    /// `skills/x`; or a folder of packages), or the name of one in the
    /// library to activate by hand. Repeatable.
    #[arg(long = "skill")]
    skills: Vec<String>,
    #[arg(long, default_value_t = 100)]
    max_calls: u32,
    #[arg(long)]
    max_tokens: Option<u64>,
    /// Stop when estimated spend reaches this. Native runs need the model's
    /// price (`octopus providers price`, or --price-in and --price-out);
    /// agents must report their own cost. Otherwise Octopus
    /// refuses to start rather than ignore the limit.
    #[arg(long)]
    max_cost_usd: Option<f64>,
    /// Input price of this run, USD per million tokens (native loop),
    /// instead of the one set with `octopus providers price`.
    #[arg(long, requires = "model", requires = "price_out")]
    price_in: Option<f64>,
    /// Output price, USD per million tokens (native loop).
    #[arg(long, requires = "model", requires = "price_in")]
    price_out: Option<f64>,
    /// Cache-read input price, USD per million tokens. Defaults to --price-in.
    #[arg(long, requires = "price_in")]
    price_cached: Option<f64>,
    #[arg(long, default_value_t = 30)]
    max_minutes: u64,
    /// Execute-verify rounds after the first failed verification, in place
    /// of the profile's own number (the bare baseline always has none).
    #[arg(long)]
    max_repairs: Option<u32>,
    /// Code review of the change after the checks pass, like a review bot on
    /// a pull request. Needs a reviewer model: --review-model, or the --model
    /// of a native run. Unset, the profile decides (advisory in standard,
    /// blocking in high-assurance, off in direct). Set, it is a floor the
    /// profile cannot lower. Off in the bare profile.
    #[arg(long, value_enum)]
    review: Option<ReviewArg>,
    /// Reviewer model, `preset/model`. Defaults to --model. Also judges
    /// --require.
    #[arg(long, conflicts_with = "review_agent")]
    review_model: Option<String>,
    /// Let an installed agent CLI review the change in read-only mode, using
    /// its own login instead of an API key: `codex` or `claude`. Also judges
    /// --require.
    #[arg(long)]
    review_agent: Option<String>,
    /// Model for --review-agent, passed to the agent's own model flag.
    #[arg(long, requires = "review_agent")]
    review_agent_model: Option<String>,
    /// How much scaffolding the run uses (spec §17). `bare` is the ablation
    /// baseline and needs --model.
    #[arg(long, value_enum, default_value = "auto")]
    profile: ProfileArg,
    /// Switch single elements of the profile off, to measure what each is
    /// worth. Comma-separated.
    #[arg(long, value_enum, value_delimiter = ',')]
    without: Vec<ElementArg>,
    /// How much help the native model needs (spec §122).
    #[arg(long, value_enum, default_value = "auto")]
    model_tier: TierArg,
    /// Where Octopus's private state lives (journal, memory, project
    /// description). Defaults to a folder for this repository under the
    /// Octopus home (`OCTOPUS_HOME`, else `~/.octopus/projects/`).
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// Print events as JSON lines and a final result object on stdout.
    #[arg(long)]
    json: bool,
}

const STACK: usize = 16 * 1024 * 1024;

/// The work of every command is one future, and its size grows with each
/// command. Windows gives the main thread 1 MB of stack, which a debug build
/// outgrew: it is kept on the heap, on a thread with room to spare.
fn main() -> ExitCode {
    // Those that stay. What only answers is over before it matters.
    if std::env::args_os().nth(1).is_some_and(|a| {
        ["serve", "run", "orchestrate", "rsi"]
            .iter()
            .any(|c| a == *c)
    }) {
        octopus_tools::go_sparing();
    }
    octopus_contracts::before::move_home();
    old_settings();
    let work = std::thread::Builder::new()
        .name("octopus".to_owned())
        .stack_size(STACK)
        .spawn(|| {
            match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                // Runs that share a process work on these threads, and need
                // the room of the one above. Only what is used takes memory.
                .thread_stack_size(STACK)
                .build()
            {
                Ok(rt) => rt.block_on(Box::pin(run_command())),
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        });
    match work.map(std::thread::JoinHandle::join) {
        Ok(Ok(code)) => code,
        Ok(Err(panic)) => std::panic::resume_unwind(panic),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Says which settings have the program's old name, and so do nothing now
/// (ADR-103). `DIRECTOR_HOME` alone is still read.
fn old_settings() {
    let mut old: Vec<String> = std::env::vars_os()
        .filter_map(|(n, _)| n.into_string().ok())
        .filter(|n| n.starts_with("DIRECTOR_") && n != "DIRECTOR_HOME")
        .collect();
    if !old.is_empty() {
        old.sort();
        eprintln!(
            "note: Director is called Octopus now: {} is not read. Its name starts with OCTOPUS_.",
            old.join(", ")
        );
    }
}

async fn run_command() -> ExitCode {
    // `ssh` started this to ask something, and gives no command.
    if let Ok(host) = std::env::var(octopus_cloud::signin::ASK_FOR) {
        return askpass::run(&host).await;
    }
    let cli = Cli::parse();
    // A broken policy of the administrator's stops everything but finding
    // out about it.
    let may = matches!(cli.command, Command::Doctor { .. } | Command::Report { .. });
    if let (false, Err(e)) = (may, octopus_contracts::managed::Managed::now()) {
        eprintln!("error: {e}");
        return ExitCode::from(2);
    }
    let result = match cli.command {
        Command::Report { out } => report(out.as_deref()).map(|()| ExitCode::SUCCESS),
        Command::Run(args) => run(*args).await.map(ExitCode::from),
        Command::Agents { json, action: None } => agents(json).map(|()| ExitCode::SUCCESS),
        Command::Agents {
            json,
            action: Some(a),
        } => agents_cmd::run(a, json).await.map(|()| ExitCode::SUCCESS),
        Command::Providers(args) => providers_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Serve { port, host } => serve(host, port).await.map(|()| ExitCode::SUCCESS),
        Command::Status {
            task_id,
            repo,
            state_dir,
        } => status(&task_id, &repo, state_dir).await,
        Command::Failures {
            task_id,
            repo,
            state_dir,
            limit,
            json,
        } => failures(task_id.as_deref(), &repo, state_dir, limit, json).await,
        Command::Memory(args) => memory_cmd::run(args).await,
        Command::Completions { shell } => {
            let mut all = <Cli as clap::CommandFactory>::command();
            clap_complete::generate(shell, &mut all, "octopus", &mut std::io::stdout());
            Ok(ExitCode::SUCCESS)
        }
        Command::Skills(args) => skills_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Sessions(args) => sessions_cmd::run(args).await,
        Command::Advisor(args) => advisor_cmd::run(args).await,
        Command::Profiles(args) => profiles_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Eval(args) => eval_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Versions(args) => versions_cmd::run(args).await,
        Command::Runs => runs_cmd::serve().await.map(|()| ExitCode::SUCCESS),
        Command::Worker => worker_cmd::run().await.map(|()| ExitCode::SUCCESS),
        Command::Orchestrate(args) => orchestrate_cmd::run(args).await,
        Command::Cloud(args) => cloud_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Relay(args) => cloud_cmd::relay_cmd(args).await.map(|()| ExitCode::SUCCESS),
        Command::Secrets(args) => secrets_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Environment(args) => environment_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Costs(args) => costs_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Files(args) => files_cmd::files(args).await.map(|()| ExitCode::SUCCESS),
        Command::Usage(args) => usage_cmd::run(&args).await.map(|()| ExitCode::SUCCESS),
        Command::AgentSaid { args } => {
            said_cmd::run(args).await;
            Ok(ExitCode::SUCCESS)
        }
        Command::ChatFor {
            agent,
            project,
            views,
        } => chat_for(&agent, project.as_deref(), views.as_deref())
            .await
            .map(|()| ExitCode::SUCCESS),
        Command::Tmux { args } => team_cmd::run(args).await,
        Command::Browser(args) => browser_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Computer(args) => computer_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Phone(args) => phone_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Chat(args) => chat_cmd::run(args).await,
        Command::Notify {
            title,
            body,
            needs_you,
        } => chat_cmd::notify(&title.join(" "), body.as_deref(), needs_you)
            .await
            .map(|()| ExitCode::SUCCESS),
        Command::Events { json } => chat_cmd::events(json).await.map(|()| ExitCode::SUCCESS),
        Command::Note { text, set, lasts } => {
            note(&text.join(" "), &set, lasts).map(|()| ExitCode::SUCCESS)
        }
        Command::Terminal(args) => files_cmd::terminal(args).await.map(|()| ExitCode::SUCCESS),
        Command::Ports(args) => files_cmd::ports(args).await.map(|()| ExitCode::SUCCESS),
        Command::Automations(args) => automations_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Bots(args) => bots_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Inbox(args) => inbox_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Commands(args) => commands_cmd::run(args).await,
        Command::Rsi(args) => rsi_cmd::run(args).await,
        Command::Update(args) => update_cmd::run(args).await,
        Command::Plugins(args) => plugins_cmd::run(args).map(|()| ExitCode::SUCCESS),
        Command::Dictation(args) => dictation_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Mcp(args) => mcp_cmd::run(args).await,
        Command::Git(args) => review_cmd::git(args).await.map(|()| ExitCode::SUCCESS),
        Command::Pr(args) => review_cmd::pr(args).await.map(|()| ExitCode::SUCCESS),
        Command::Issues(args) => review_cmd::issues(args).await.map(|()| ExitCode::SUCCESS),
        Command::Connect(args) => review_cmd::connect(args).await.map(|()| ExitCode::SUCCESS),
        Command::Comments(args) => review_cmd::comments(args).await.map(|()| ExitCode::SUCCESS),
        Command::Workspace(args) => workspace_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Service(args) => service_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Machine(args) => machine_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Host(args) => host_cmd::run(args).await.map(|()| ExitCode::SUCCESS),
        Command::Runtime(args) => cloud_cmd::runtime_cmd(args)
            .await
            .map(|()| ExitCode::SUCCESS),
        Command::Twin {
            repo,
            state_dir,
            json,
        } => twin(&repo, state_dir, json)
            .await
            .map(|()| ExitCode::SUCCESS),
        Command::Policies { repo, trust, json } => {
            show_policies(&repo, trust, json).map(|()| ExitCode::SUCCESS)
        }
        Command::Doctor { json } => doctor(json).await.map(|()| ExitCode::SUCCESS),
    };
    result.unwrap_or_else(|e| {
        eprintln!("{}", why(&e));
        ExitCode::from(2)
    })
}

/// Errors quote what other machines, agents and files said; none of it may
/// steer the terminal.
fn why(e: &anyhow::Error) -> String {
    format!(
        "error: {}",
        octopus_core::skill_assist::printable(&format!("{e:#}"), true)
    )
}

/// Where a repository's private state lives: `--state-dir` if given, else
/// the user's Octopus home (ADR-018). Not created.
fn state_path(repo: &Path, explicit: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(dir) = explicit {
        // Inside the repository, a cloned repository or the agent could
        // write it, which is what keeping it in the home prevents.
        let canonical_repo = repo.canonicalize().unwrap_or_else(|_| repo.to_path_buf());
        let absolute = if dir.is_absolute() {
            dir.clone()
        } else {
            std::env::current_dir()?.join(&dir)
        };
        // The nearest part that exists, so a folder not yet created is
        // judged by where it would be.
        let resolved = absolute
            .ancestors()
            .find_map(|a| {
                a.canonicalize()
                    .ok()
                    .map(|c| c.join(absolute.strip_prefix(a).unwrap_or(Path::new(""))))
            })
            .unwrap_or(absolute);
        if resolved.starts_with(&canonical_repo) {
            bail!(
                "--state-dir {} is inside the repository; Octopus's state must be where neither \
                 the repository nor the agent can write it (ADR-018)",
                dir.display()
            );
        }
        return Ok(dir);
    }
    let home = octopus_core::home::octopus_home()
        .context("no home directory for Octopus's state; set OCTOPUS_HOME or pass --state-dir")?;
    Ok(octopus_core::home::project_state_dir(&home, repo))
}

async fn serve(host: std::net::IpAddr, port: u16) -> Result<()> {
    let home = octopus_core::home::octopus_home()
        .context("no home directory for Octopus's state; set OCTOPUS_HOME")?;
    // Two for one home would take each other's record, and clients would
    // find only one of them.
    if let Some(port) = octopus_server::running(&home).await {
        anyhow::bail!("Octopus's API already runs for this home, on port {port}");
    }
    // One that cannot be replaced is still the identity: better served
    // than nothing.
    match identity::settle(&home, identity::instance().as_deref()) {
        Ok(Some(old)) => eprintln!(
            "This is a copy of another machine: it has a token of its own now, and phones pair \
             with it again. What it had is in {}",
            old.display()
        ),
        Ok(None) => {}
        Err(e) => eprintln!("warning: the identity of this copy was not replaced: {e}"),
    }
    let (listener, state) = octopus_server::bind(octopus_server::Config {
        home: home.clone(),
        exe: std::env::current_exe()?,
        addr: std::net::SocketAddr::new(host, port),
        keys: None,
    })
    .await?;
    octopus_core::support::log_panics(&home);
    let addr = listener.local_addr()?;
    eprintln!(
        "Octopus API on http://{addr}/api/v1 (token in {})\nCtrl-C to stop.",
        octopus_server::server_dir(&home).join("token").display()
    );
    octopus_server::serve(listener, state, async {
        // A service is told to stop with SIGTERM.
        #[cfg(unix)]
        if let Ok(mut term) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}

/// [`state_path`], created.
fn state_dir(repo: &Path, explicit: Option<PathBuf>) -> Result<PathBuf> {
    let recorded = explicit.is_none();
    let dir = state_path(repo, explicit)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    if recorded {
        // Lets `octopus serve` and the desktop app list the project.
        let _ = octopus_core::home::record_repo(&dir, repo);
    }
    Ok(dir)
}

async fn twin(repo: &Path, state: Option<PathBuf>, json: bool) -> Result<()> {
    let repo = repo
        .canonicalize()
        .with_context(|| format!("repo {}", repo.display()))?;
    let dir = state_dir(&repo, state)?;
    let journal = Journal::open(&octopus_contracts::before::journal(&dir)).await?;
    let t = octopus_core::twin::refresh(&Workspace::new(&repo)?, &dir, Some(&journal)).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&t)?);
    } else {
        print!("{}", octopus_core::twin::summary(&t, 8000));
        for task in &t.recent_tasks {
            println!("Task {} [{}]: {}", task.task_id, task.state, task.objective);
        }
    }
    Ok(())
}

fn show_policies(repo: &Path, trust: bool, json: bool) -> Result<()> {
    let p = Policies::load(repo)?;
    let home = octopus_core::home::octopus_home();
    if trust && !p.is_empty() {
        let h = home
            .as_deref()
            .context("no home directory to keep trusted policies in; set OCTOPUS_HOME")?;
        p.trust(h)
            .with_context(|| format!("recording trust in {}", h.display()))?;
    }
    let trusted = p.is_trusted(home.as_deref());
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "files": p.files,
                "trusted": trusted,
                "fingerprint": p.fingerprint,
                "constraints": p.constraints,
                "protect": p.protect,
                "deny_commands": p.deny_commands,
                "required_checks": p.required_checks,
            }))?
        );
        return Ok(());
    }
    if p.is_empty() {
        println!(
            "no policies; add TOML files to {} (constraints, protect, deny_commands, required_checks)",
            octopus_core::policy::POLICY_DIR
        );
        return Ok(());
    }
    println!("from: {}", p.files.join(", "));
    println!(
        "{}",
        if trusted {
            "trusted: its rules and required checks apply to every run"
        } else {
            "NOT TRUSTED: only its restrictions apply. Review it, then run `octopus policies --trust`"
        }
    );
    let sections = [
        ("rules pinned into every task", &p.constraints),
        ("protected paths", &p.protect),
        ("commands refused", &p.deny_commands),
        ("checks every task must keep passing", &p.required_checks),
    ];
    for (title, items) in sections {
        if !items.is_empty() {
            println!("{title}:");
            for i in items {
                println!("  - {i}");
            }
        }
    }
    Ok(())
}

fn resolve_agent(
    id: &str,
    want: TransportArg,
) -> Result<(&'static AgentSpec, PathBuf, AgentTransport)> {
    let spec = octopus_agents::find(id)
        .ok_or_else(|| octopus_agents::AgentError::Unknown(id.to_owned()))?;
    let transport = match want {
        TransportArg::Auto => spec.default_transport(),
        TransportArg::Headless => Some(AgentTransport::Headless),
        TransportArg::Acp => Some(AgentTransport::Acp),
    };
    let transport = match transport {
        Some(t) if spec.supports(t) => t,
        Some(AgentTransport::Acp) => bail!(octopus_agents::AgentError::NoAcp(spec.id)),
        _ => bail!(octopus_agents::AgentError::NoHeadless(spec.id)),
    };
    let exe =
        octopus_agents::locate(spec).ok_or(octopus_agents::AgentError::NotInstalled(spec.name))?;
    if !spec.verified {
        eprintln!(
            "note: {}'s headless flags are not verified yet; run `octopus doctor` if it fails",
            spec.name
        );
    }
    Ok((spec, exe, transport))
}

/// What is said for this work alone.
#[derive(Default)]
struct AgentTold {
    model: Option<String>,
    effort: Option<String>,
    session: Option<String>,
    permissions: Option<AgentPermissions>,
}

/// An agent CLI as what does the work, the way the user set it up, unless
/// this work says otherwise.
fn agent_backend(
    repo: &Path,
    (spec, exe, transport): (&'static AgentSpec, PathBuf, AgentTransport),
    told: AgentTold,
) -> Result<Backend<'static>> {
    let home = octopus_core::home::octopus_home();
    let (model, effort, chosen, env, mcp) = match &home {
        Some(h) => (
            octopus_agents::settings::model(h, spec.id).map_err(anyhow::Error::msg)?,
            octopus_agents::settings::effort(h, spec.id).map_err(anyhow::Error::msg)?,
            octopus_agents::settings::permissions(h, spec.id).map_err(anyhow::Error::msg)?,
            octopus_agents::settings::launch_env(h, spec.id).map_err(anyhow::Error::msg)?,
            Some({
                let all = octopus_agents::mcp::load(h).map_err(anyhow::Error::msg)?;
                let to = octopus_agents::mcp::To {
                    agent: spec.id,
                    project: Some(&mcp_cmd::project_of(h, repo)),
                };
                all.given(&std::env::current_exe()?, h, to)
            }),
        ),
        None => (None, None, None, Vec::new(), None),
    };
    Ok(Backend::External {
        spec,
        exe,
        transport,
        model: told.model.or(model),
        effort: told.effort.or(effort),
        session: told.session,
        permissions: told
            .permissions
            .or(chosen)
            .unwrap_or(AgentPermissions::Edits),
        env,
        mcp,
    })
}

/// Agent reviewers run read-only with the CLI's own login.
const REVIEW_AGENT_TIMEOUT: Duration = Duration::from_secs(600);

fn resolve_review_agent(
    id: &str,
    model: Option<String>,
    cost_limited: bool,
) -> Result<AgentReviewer> {
    let spec = octopus_agents::find(id)
        .ok_or_else(|| octopus_agents::AgentError::Unknown(id.to_owned()))?;
    if !spec.headless.is_some_and(|h| !h.review_args.is_empty()) {
        bail!(
            "--review-agent: {} has no read-only mode Octopus trusts; use codex or claude",
            spec.name
        );
    }
    if cost_limited && !octopus_agents::reports_cost(spec) {
        bail!(
            "--max-cost-usd: {} does not report its spend, so its review cannot be              charged to the limit; use --review-agent claude or --review off",
            spec.name
        );
    }
    let exe =
        octopus_agents::locate(spec).ok_or(octopus_agents::AgentError::NotInstalled(spec.name))?;
    Ok(AgentReviewer {
        spec,
        exe,
        model,
        timeout: REVIEW_AGENT_TIMEOUT,
    })
}

/// Does one task. What comes back is the exit code.
async fn run(mut args: RunArgs) -> Result<u8> {
    // A run that only looks changes nothing. What a reviewer would read is
    // what somebody else had not committed.
    if args.read_only && args.review.is_none() {
        args.review = Some(ReviewArg::Off);
    }
    let repo = args
        .repo
        .canonicalize()
        .with_context(|| format!("repo {}", args.repo.display()))?;
    // Project policies hold for every task (spec §29, §33).
    let policies = Policies::load(&repo)?;
    let toolbox = Toolbox::new(Workspace::new(&repo)?, ToolLimits::default())
        .denying(&policies.deny_commands);
    let toolbox = if args.read_only {
        toolbox.looking_only()
    } else {
        toolbox
    };
    let journal = Journal::open(&octopus_contracts::before::journal(&state_dir(
        &repo,
        args.state_dir.clone(),
    )?))
    .await?;

    let criteria =
        args.checks
            .iter()
            .map(|c| AcceptanceCriterion::deterministic(format!("`{c}` exits 0"), c.clone()))
            .chain(args.regressions.iter().map(|c| {
                AcceptanceCriterion::regression(format!("`{c}` keeps passing"), c.clone())
            }))
            .chain(
                args.requirements
                    .iter()
                    .filter(|r| !r.trim().is_empty())
                    .map(|r| AcceptanceCriterion::requirement(r.trim())),
            )
            .collect();
    let objective = match (&args.task, &args.task_file) {
        (Some(t), _) => t.clone(),
        (None, Some(f)) => {
            std::fs::read_to_string(f).with_context(|| format!("task file {}", f.display()))?
        }
        (None, None) => bail!("pass --task or --task-file"),
    };
    if objective.trim().is_empty() {
        bail!("the task is empty");
    }
    let mut goal = GoalContract::from_objective(objective, criteria);
    for p in &args.protected {
        let Some(rel) = octopus_tools::canonical_protected(toolbox.workspace(), p) else {
            bail!(
                "--protect {p}: must be a file or directory inside the repository, not the repository itself"
            );
        };
        if !repo.join(&rel).exists() {
            bail!(
                "--protect {p}: no such file or directory in {}",
                args.repo.display()
            );
        }
        // Stored as the edit tools spell paths, so every spelling matches.
        if !goal.protected_paths.contains(&rel) {
            goal.protected_paths.push(rel);
        }
    }
    if !policies.is_empty() {
        tell!("policies: {}", policies.files.join(", "));
    }
    let home = octopus_core::home::octopus_home();
    let trusted = policies.is_trusted(home.as_deref());
    for w in policies.apply(&mut goal, toolbox.workspace(), trusted) {
        tell!("warning: {w}");
    }
    if !policies.deny_commands.is_empty() && args.agent.is_some() {
        tell!(
            "warning: deny_commands is enforced only for Octopus's own tools; an external agent runs commands itself, so configure the same rule in that agent's permissions"
        );
    }
    // A judge is needed for the review or for --require.
    let judging = !matches!(args.review, Some(ReviewArg::Off)) || !args.requirements.is_empty();
    let limits = BudgetLimits {
        max_model_calls: Some(args.max_calls),
        max_tokens: args.max_tokens,
        max_cost_usd: args.max_cost_usd,
        max_wall_ms: Some(args.max_minutes.saturating_mul(60_000)),
    };

    let pricing = args.price_in.zip(args.price_out).map(|(i, o)| Pricing {
        input_per_mtok: i,
        output_per_mtok: o,
        cached_input_per_mtok: args.price_cached,
    });
    if pricing.is_some_and(|p| !p.valid()) {
        bail!("prices must be finite and not negative");
    }
    let prices = costs_cmd::prices()?;
    let pricing = pricing.or_else(|| args.model.as_deref().and_then(|m| prices.get(m)));

    // A cost limit Octopus cannot measure must not pass silently.
    if args.max_cost_usd.is_some() && args.model.is_some() && pricing.is_none() {
        bail!(
            "--max-cost-usd needs the model's price; Octopus has no built-in price table: set it \
             with `octopus providers price {} --in <USD> --out <USD>` (per million tokens), or \
             pass --price-in and --price-out",
            args.model.as_deref().unwrap_or_default()
        );
    }

    // Resolve the backend before creating the task, so setup errors leave no half task.
    let provider = args
        .model
        .as_deref()
        .map(|m| HttpProvider::from_ref(m, args.base_url.as_deref()))
        .transpose()?;
    let agent = args
        .agent
        .as_deref()
        .map(|a| resolve_agent(a, args.agent_transport))
        .transpose()?;
    if let Some((spec, _, transport)) = &agent {
        let headless = *transport == AgentTransport::Headless;
        if args.read_only && !(headless && spec.headless.is_some_and(|h| !h.review_args.is_empty()))
        {
            bail!(octopus_agents::AgentError::NoReadOnly(spec.id));
        }
        if args.agent_session.as_deref().is_some_and(|id| {
            !(headless && octopus_agents::can_resume(spec.id) && octopus_agents::valid_session(id))
        }) {
            bail!(octopus_agents::AgentError::NoResume(spec.id));
        }
    }
    if let (Some(_), Some((spec, _, transport))) = (args.max_cost_usd, &agent)
        && !(octopus_agents::reports_cost(spec) && *transport == AgentTransport::Headless)
    {
        bail!(
            "--max-cost-usd: {} does not report its spend, so the limit cannot be \
             enforced; use --max-tokens or --max-minutes instead",
            spec.name
        );
    }
    // A second model is billed at its own price, which must be known too.
    let second = args
        .review_model
        .as_deref()
        .filter(|m| judging && Some(*m) != args.model.as_deref());
    let review_pricing = second.and_then(|m| prices.get(m));
    if let (Some(_), Some(m), None) = (args.max_cost_usd, second, review_pricing) {
        bail!(
            "--max-cost-usd: the review model has no price; set it with `octopus providers \
             price {m} --in <USD> --out <USD>`, review with the same --model, or pass --review off"
        );
    }
    // A cost that leaves the rest of the run out would pass for all of it.
    let rest_is_known = pricing.is_some()
        || agent.as_ref().is_some_and(|(spec, _, transport)| {
            octopus_agents::reports_cost(spec) && *transport == AgentTransport::Headless
        });
    let review_pricing = review_pricing.filter(|_| rest_is_known);
    let review_agent = match (judging, &args.review_agent) {
        (false, _) | (_, None) => None,
        (true, Some(id)) => Some(resolve_review_agent(
            id,
            args.review_agent_model.clone(),
            args.max_cost_usd.is_some(),
        )?),
    };
    let review_provider = match (judging, &args.review_model) {
        (false, _) => None,
        (true, Some(m)) if Some(m) != args.model.as_ref() => {
            Some(HttpProvider::from_ref(m, None).context("--review-model")?)
        }
        _ => None,
    };
    if matches!(args.review, Some(ReviewArg::Blocking))
        && review_agent.is_none()
        && review_provider.is_none()
        && provider.is_none()
    {
        bail!("--review blocking needs a reviewer: pass --review-model or --review-agent");
    }
    let backend_ref = provider.as_ref().map_or_else(
        || format!("agent/{}", agent.as_ref().map_or("?", |(s, _, _)| s.id)),
        |p| octopus_providers::ModelProvider::model_ref(p).to_owned(),
    );

    // Before the task exists: a secret that is gone stops the run here.
    let has_checks = goal
        .acceptance_criteria
        .iter()
        .any(|c| c.check_command.is_some());
    let secrets = if has_checks {
        secrets_cmd::for_checks(
            &state_dir(&repo, args.state_dir.clone())?,
            octopus_core::secrets::Place::Here,
        )?
    } else {
        SecretEnv::default()
    };
    if !secrets.is_empty() {
        let names: Vec<&str> = secrets.names().collect();
        tell!("secrets for the checks: {}", names.join(", "));
    }

    let (tx, rx) = mpsc::unbounded_channel();
    let printer = tokio::spawn(octopus_core::say::along(print_events(rx, args.json)));
    let mut kernel = Kernel::start(journal, goal, &backend_ref, limits, Some(tx)).await?;

    let cancel = CancellationToken::new();
    let on_signal = cancel.clone();
    // It listens as long as the run goes: the program may go on after it.
    let _listening = AbortOnDropHandle::new(tokio::spawn(octopus_core::say::along(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            tell!("\ncancelling...");
            on_signal.cancel();
        }
    })));

    let backend = match (&provider, agent) {
        (Some(p), _) => Backend::Native(p),
        (None, Some((spec, exe, transport))) => {
            let told = AgentTold {
                model: args.agent_model.clone(),
                effort: args.agent_effort.clone(),
                session: args.agent_session.clone(),
                permissions: match args.agent_permissions {
                    _ if args.read_only => Some(AgentPermissions::ReadOnly),
                    Some(Permissions::Edits) => Some(AgentPermissions::Edits),
                    Some(Permissions::Full) => Some(AgentPermissions::Full),
                    None => None,
                },
            };
            agent_backend(&repo, (spec, exe, transport), told)?
        }
        (None, None) => bail!("pass --model or --agent"),
    };
    let tier = match (args.model_tier, args.model.as_deref()) {
        (TierArg::Strong, _) => ModelTier::Strong,
        (TierArg::Light, _) => ModelTier::Light,
        (TierArg::Auto, Some(m)) => octopus_core::profile::model_tier(m),
        // An external agent brings its own tools and prompts.
        (TierArg::Auto, None) => ModelTier::Strong,
    };
    // Read from the description the last run left, before this one
    // refreshes it.
    let open_failures = state_path(&repo, args.state_dir.clone())
        .ok()
        .and_then(|d| octopus_core::twin::load(&d))
        .map_or(0, |t| t.known_failures.len());
    // The selector always runs: a named profile still gets the task's
    // category, so results can be compared per kind of task.
    let auto = octopus_core::profile::select(&octopus_core::profile::Signals {
        objective: &kernel.goal().user_objective,
        criteria: kernel.goal().acceptance_criteria.len(),
        checks: kernel
            .goal()
            .acceptance_criteria
            .iter()
            .filter(|c| c.check_command.is_some())
            .count(),
        protected: kernel.goal().protected_paths.len(),
        open_failures,
        tier,
    });
    // A default the project set (an RSI profile change it promoted)
    // stands in for the automatic choice.
    let saved = state_path(&repo, args.state_dir.clone())
        .ok()
        .and_then(|d| octopus_core::profile::saved_default(&d));
    let selection = match (args.profile, saved) {
        (ProfileArg::Auto, Some((profile, by))) => octopus_core::profile::Selection {
            category: auto.category,
            profile,
            reasons: vec![format!("the project's default profile, set by {by}")],
        },
        (ProfileArg::Auto, None) => auto,
        (p, _) => octopus_core::profile::Selection {
            category: auto.category,
            profile: match p {
                ProfileArg::Auto | ProfileArg::Standard => Profile::Standard,
                ProfileArg::Direct => Profile::Direct,
                ProfileArg::Diagnostic => Profile::Diagnostic,
                ProfileArg::HighAssurance => Profile::HighAssurance,
                ProfileArg::Bare => Profile::Bare,
            },
            reasons: vec!["chosen with --profile".to_owned()],
        },
    };
    // High assurance protects what already works (spec §17); say so when
    // nothing does.
    if selection.profile == Profile::HighAssurance
        && !kernel.goal().acceptance_criteria.iter().any(|c| {
            c.kind == octopus_contracts::CriterionKind::Regression && c.check_command.is_some()
        })
    {
        tell!(
            "warning: high-assurance run with no regression check; pass --regression <command>              for what must keep working (for example the existing test suite)"
        );
    }
    if selection.profile == Profile::Bare && args.model.is_none() {
        bail!("--profile bare is the native baseline; it needs --model");
    }
    let cfg = RunConfig {
        pricing,
        review_pricing,
        secrets,
        profile: selection.profile,
        profile_reasons: selection.reasons,
        model_tier: tier,
        category: selection.category.to_owned(),
        escalate: matches!(args.profile, ProfileArg::Auto),
        without: args
            .without
            .iter()
            .map(|e| match e {
                ElementArg::Context => Element::Context,
                ElementArg::Baseline => Element::Baseline,
                ElementArg::Reproduce => Element::Reproduce,
                ElementArg::Diagnosis => Element::Diagnosis,
                ElementArg::Repairs => Element::Repairs,
                ElementArg::Review => Element::Review,
                ElementArg::Masking => Element::Masking,
            })
            .collect(),
        max_repairs: args.max_repairs,
        review: args.review.map(|r| match r {
            ReviewArg::Off => ReviewMode::Off,
            ReviewArg::Advisory => ReviewMode::Advisory,
            ReviewArg::Blocking => ReviewMode::Blocking,
        }),
        ..RunConfig::default()
    };
    let reviewer = if !judging {
        None
    } else if let Some(a) = review_agent {
        Some(Reviewer::Agent(a))
    } else if let Some(r) = &review_provider {
        Some(Reviewer::Model(r))
    } else {
        provider
            .as_ref()
            .map(|p| Reviewer::Model(p as &dyn octopus_providers::ModelProvider))
    };
    if reviewer.is_none() && judging && !args.json {
        tell!(
            "note: no reviewer or evaluator; pass --review-agent codex (or claude) or \
             --review-model{}",
            if args.requirements.is_empty() {
                " to review agent runs"
            } else {
                ". Without one, --require stays unproven"
            }
        );
    }
    // The agent's context: project memory and the digital twin (spec §29).
    let memory = memory_cmd::open(&repo, args.state_dir.clone()).await?;
    let state = state_dir(&repo, args.state_dir.clone())?;
    let objective = kernel.goal().user_objective.clone();
    // A project that keeps versions gets a checkpoint of any unsaved work
    // first, so the run's changes can be told apart and undone.
    versions_cmd::before_run(&repo, &state, &objective).await;
    let ctx = if args.no_context {
        TaskContext::default()
    } else {
        let twin =
            match octopus_core::twin::refresh(toolbox.workspace(), &state, Some(kernel.journal()))
                .await
            {
                Ok(t) => Some(t),
                Err(e) => {
                    tell!("warning: could not describe the project: {e}");
                    None
                }
            };
        // Skills (spec §39): folders given are task scope, names are
        // activated by hand, the rest is up to the router. A folder must be
        // written as a path (`./x`, `skills/x`): a bare word is always a
        // name, never a folder the repository could plant.
        let (paths, names): (Vec<String>, Vec<String>) = args
            .skills
            .iter()
            .cloned()
            .partition(|s| s.contains(['/', '\\']) || s.starts_with('.'));
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        let library = octopus_core::skills::Library::load(
            octopus_core::home::octopus_home().as_deref(),
            &repo,
            args.agent.as_deref(),
            &paths,
        );
        for p in &library.problems {
            tell!("warning: skill not loaded: {p}");
        }
        let routed = library.route(&kernel.goal().user_objective, twin.as_ref(), &names, 3);
        for k in &routed.selected {
            say!("skill: {} ({})", k.name, k.reason);
        }
        for n in &routed.notes {
            say!("note: {n}");
        }
        TaskContext {
            memory: Some(memory.clone()),
            twin,
            skills: routed.selected,
            ..TaskContext::default()
        }
    };
    let result = run_task_with(
        &mut kernel,
        &toolbox,
        backend,
        reviewer,
        &cfg,
        &cancel,
        &ctx,
    )
    .await?;
    // Verified outcomes become project experience (spec §34), and the twin
    // follows the project (spec §35: updated from actual events).
    if let Err(e) =
        octopus_core::twin::refresh(toolbox.workspace(), &state, Some(kernel.journal())).await
    {
        tell!("warning: could not update the project description: {e}");
    }
    let version = kernel.snapshot().digest.map(str::to_owned);
    memory
        .learn_from_run(kernel.failures(), kernel.resolutions(), version.clone())
        .await?;
    let by = match &args.agent {
        Some(a) => format!("agent:{a}"),
        None => "octopus".to_owned(),
    };
    let left = versions_cmd::after_run(
        &repo,
        &state,
        &objective,
        &result.task_id,
        result.state == TaskState::Verified,
        by,
    )
    .await;
    if let Some(v) = &left {
        tell!("version {}", v.short());
    }
    drop(kernel); // closes the event channel
    let _ = printer.await;
    print_result(&result, args.json)?;
    if let Some(v) = left.filter(|_| !args.no_sync) {
        let verified = result.state == TaskState::Verified;
        let done = result.state != TaskState::Cancelled && verified_sync::on_done(&state);
        if verified && verified_sync::holds(&state, &v, version.as_deref()) {
            verified_sync::after(&repo, &state, v, true, cancel.cancelled()).await;
        } else if done {
            verified_sync::after(&repo, &state, v, false, cancel.cancelled()).await;
        } else if verified {
            tell!("note: files changed after they verified, so this version is not synced");
        }
    }

    Ok(match result.state {
        TaskState::Verified => 0,
        TaskState::Cancelled => 130,
        _ => 1,
    })
}

async fn print_events(mut rx: mpsc::UnboundedReceiver<Event>, json: bool) {
    while let Some(e) = rx.recv().await {
        if json {
            if let Ok(line) = serde_json::to_string(&json!({"type": "event", "event": e})) {
                say!("{line}");
            }
            continue;
        }
        match &e.kind {
            EventKind::StateChanged { to, reason, .. } => tell!("[{to}] {reason}"),
            EventKind::ProfileSelected {
                profile,
                version,
                model_tier,
                elements,
                reasons,
                ..
            } => {
                let tier = if model_tier.is_empty() {
                    String::new()
                } else {
                    format!(" ({model_tier} model)")
                };
                tell!(
                    "profile {profile} v{version}{tier}: {}",
                    elements.join(", ")
                );
                for r in reasons {
                    tell!("  because {r}");
                }
            }
            EventKind::ProfileEscalated {
                from, to, evidence, ..
            } => tell!("profile {from} -> {to}: {evidence}"),
            EventKind::ToolRequested { call } => {
                tell!("  > {} {}", call.name, short(&call.args.to_string(), 120))
            }
            EventKind::ToolCompleted { observation, .. } => {
                tell!(
                    "    {:?} ({} bytes{})",
                    observation.status,
                    observation.bytes_total,
                    if observation.truncated {
                        ", truncated"
                    } else {
                        ""
                    }
                );
            }
            EventKind::ModelResponse { text, .. } if !text.trim().is_empty() => {
                tell!("  model: {}", short(text.trim(), 200))
            }
            EventKind::AgentOutput { agent, line } => tell!("  {agent}: {}", short(line, 160)),
            EventKind::EvidenceRecorded { evidence } => {
                tell!("  check `{}`: {:?}", evidence.procedure, evidence.status);
            }
            EventKind::ProtectedChanged { paths } if paths.is_empty() => {
                tell!("  protected files restored");
            }
            EventKind::ProtectedChanged { paths } => {
                tell!(
                    "  protected files changed: {}",
                    short(&paths.join(", "), 200)
                );
            }
            EventKind::ReviewCompleted { report } => match &report.error {
                Some(err) => tell!("  review ({}): could not finish: {err}", report.reviewer),
                None => tell!(
                    "  review ({}): {} finding(s), {} blocking",
                    report.reviewer,
                    report.findings.len(),
                    report.blocking_count()
                ),
            },
            _ => {}
        }
    }
}

fn short(s: &str, max: usize) -> String {
    let one_line = s.replace(['\n', '\r'], " ");
    if one_line.chars().count() <= max {
        one_line
    } else {
        format!("{}...", one_line.chars().take(max).collect::<String>())
    }
}

fn print_result(r: &RunResult, json: bool) -> Result<()> {
    if json {
        say!(
            "{}",
            serde_json::to_string(&json!({"type": "result", "result": r}))?
        );
        return Ok(());
    }
    tell!("");
    tell!("state:    {}", r.state);
    tell!(
        "checks:   {} of {} mandatory passed ({} stale, {} failed, {} unproven)",
        r.gate.passed,
        r.gate.mandatory,
        r.gate.stale,
        r.gate.failed,
        r.gate.unproven
    );
    let g = &r.gate;
    if g.proving > 0 {
        tell!(
            "proof:    {} passing check(s) failed before the change",
            g.proving
        );
    }
    if g.regressions > 0 {
        tell!(
            "regressed: {} check(s) passed before the change and fail now",
            g.regressions
        );
    }
    if g.tampered > 0 {
        tell!(
            "protected: {} protected file(s) changed; the checks cannot be trusted until they are restored",
            g.tampered
        );
    }
    if g.non_discriminating > 0 {
        tell!(
            "note:     {} check(s) already passed before any change: they guard against \
             breakage but cannot prove the task",
            g.non_discriminating
        );
    }
    if g.passed > 0 && g.proving == 0 && g.passed + g.waived == g.mandatory {
        tell!(
            "note:     nothing executed proves the change; add a --check that fails \
             without it (an evaluator's verdict alone never verifies)"
        );
    }
    tell!("attempts: {}", r.attempts);
    tell!(
        "usage:    {} calls, {} in / {} out tokens ({} cached), {:.1}s",
        r.usage.model_calls,
        r.usage.tokens_in,
        r.usage.tokens_out,
        r.usage.tokens_cached,
        r.usage.wall_ms as f64 / 1000.0
    );
    tell!("task:     {}", r.task_id);
    if !r.summary.is_empty() {
        tell!("summary:  {}", r.summary.trim());
    }
    if r.gate.mandatory == 0 {
        tell!("note:     no --check or --require was given, so nothing was verified");
    }
    if let Some(b) = &r.blocker {
        tell!("stopped:  {b}");
    }
    if let Some(review) = &r.review {
        print_review(review);
    }
    Ok(())
}

fn agents(json: bool) -> Result<()> {
    let found = octopus_agents::detect_all();
    if json {
        println!("{}", serde_json::to_string_pretty(&found)?);
        return Ok(());
    }
    println!(
        "{:<18} {:<22} {:<14} {:<9} INSTALLED",
        "ID", "NAME", "MODE", "FLAGS"
    );
    for d in &found {
        let path = d
            .path
            .as_ref()
            .map_or_else(|| "-".to_owned(), |p| p.display().to_string());
        println!(
            "{:<18} {:<22} {:<14} {:<9} {path}",
            d.id,
            d.name,
            d.tier,
            if d.verified { "verified" } else { "unchecked" }
        );
    }
    let installed = found.iter().filter(|d| d.path.is_some()).count();
    println!(
        "\n{installed} of {} installed. Run one with: octopus run --agent <id> --task \"...\" --check \"<test command>\"",
        found.len()
    );
    Ok(())
}

async fn status(task_id: &str, repo: &Path, state: Option<PathBuf>) -> Result<ExitCode> {
    let id = task_id.parse().context("task id")?;
    let dir = state_path(repo, state)?;
    let journal = open_existing(&dir).await?;
    let Some(state) = journal.task_state(id).await? else {
        bail!("no task {task_id} in {}", dir.display());
    };
    println!("{task_id}: {state}");
    let Some(goal) = journal.task_goal(id).await? else {
        return Ok(ExitCode::SUCCESS);
    };
    let evidence = journal.task_evidence(id).await?;
    if !goal.protected_paths.is_empty() {
        println!("protected: {}", goal.protected_paths.join(", "));
    }
    for c in &goal.constraints {
        println!("rule: {c}");
    }
    for c in &goal.acceptance_criteria {
        let latest = evidence
            .iter()
            .rfind(|e| e.criterion_id == c.id && !e.baseline);
        let before = evidence
            .iter()
            .rfind(|e| e.criterion_id == c.id && e.baseline)
            .map(|e| format!(", before the work: {:?}", e.status))
            .unwrap_or_default();
        let kind = match (c.verification_method, c.kind) {
            (octopus_contracts::VerificationMethod::Model, _) => "requirement",
            (_, octopus_contracts::CriterionKind::Regression) => "regression",
            _ => "check",
        };
        println!("\n{kind}: {}", c.expected_behavior);
        match latest {
            None => println!("  no evidence{before}"),
            Some(e) => {
                println!(
                    "  {:?} at workspace v{}{before}",
                    e.status, e.evaluated_version.0
                );
                println!("  by: {}", e.procedure);
                let observed = e.observed_result.trim();
                if !observed.is_empty() {
                    let (cut, _) = octopus_tools::bound(observed, 600);
                    for line in cut.lines() {
                        println!("  | {line}");
                    }
                }
                for l in &e.limitations {
                    println!("  limitation: {l}");
                }
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn report(out: Option<&Path>) -> Result<()> {
    let home = octopus_core::home::octopus_home()
        .context("no home directory for Octopus's state; set OCTOPUS_HOME")?;
    let facts = octopus_server::support_facts();
    let text = octopus_core::support::report(&home, env!("CARGO_PKG_VERSION"), &facts);
    match out {
        Some(f) => {
            std::fs::write(f, text).with_context(|| format!("writing {}", f.display()))?;
            println!("Written to {}. Read it before you send it.", f.display());
        }
        None => print!("{}", octopus_core::skill_assist::printable(&text, true)),
    }
    Ok(())
}

async fn doctor(json: bool) -> Result<()> {
    let mut checks = Vec::new();
    let policy = octopus_contracts::managed::Managed::now();
    checks.push(
        json!({"check": "administrator's policy", "ok": policy.is_ok(), "detail": match &policy {
            Ok(m) if m.is_empty() => "none".to_owned(),
            Ok(m) => serde_json::to_string(m)?,
            Err(e) => e.clone(),
        }}),
    );
    let git = octopus_agents::which("git");
    checks.push(json!({"check": "git on PATH", "ok": git.is_some(), "detail": git.map(|p| p.display().to_string())}));
    let shell = if cfg!(windows) { "cmd" } else { "bash" };
    let sh = octopus_agents::which(shell);
    checks.push(json!({"check": format!("{shell} on PATH"), "ok": sh.is_some(), "detail": sh.map(|p| p.display().to_string())}));

    let keys: Vec<_> = PRESETS
        .iter()
        .filter(|p| p.key_required && p.api_key().is_some())
        .map(|p| p.id)
        .collect();
    checks.push(json!({"check": "provider keys", "ok": !keys.is_empty(), "detail": if keys.is_empty() { "none set; run `octopus providers`".to_owned() } else { keys.join(", ") }}));

    // For installed agents with unverified flags, see whether `--help` mentions them.
    for d in octopus_agents::detect_all()
        .into_iter()
        .filter(|d| d.path.is_some())
    {
        let Some(spec) = octopus_agents::find(d.id) else {
            continue;
        };
        let Some(h) = spec.headless else {
            checks.push(json!({"check": format!("agent {}", d.id), "ok": true, "detail": format!("installed; {}", spec.tier())}));
            continue;
        };
        let exe = d.path.clone().unwrap_or_default();
        // Flags of `codex exec ...` live in `codex exec --help`.
        let mut help_args: Vec<&str> = h
            .args
            .iter()
            .copied()
            .take_while(|a| !a.starts_with('-') && *a != "{prompt}")
            .collect();
        help_args.push("--help");
        let help = tokio::time::timeout(
            Duration::from_secs(15),
            tokio::process::Command::new(&exe).args(&help_args).output(),
        )
        .await;
        let text = match help {
            Ok(Ok(o)) => format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
            _ => String::new(),
        };
        let flags: Vec<&str> = h
            .args
            .iter()
            .chain(h.edit_args)
            .copied()
            .filter(|a| a.starts_with('-'))
            .collect();
        let missing: Vec<&str> = flags
            .iter()
            .copied()
            .filter(|f| !text.contains(f))
            .collect();
        let detail = if text.is_empty() {
            "installed; `--help` gave no output".to_owned()
        } else if missing.is_empty() {
            "headless flags found in --help".to_owned()
        } else {
            format!(
                "`{}` does not mention: {}",
                help_args.join(" "),
                missing.join(" ")
            )
        };
        checks.push(json!({"check": format!("agent {}", d.id), "ok": missing.is_empty() && !text.is_empty(), "detail": detail}));
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&checks)?);
    } else {
        for c in &checks {
            let ok = if c["ok"].as_bool() == Some(true) {
                "ok  "
            } else {
                "warn"
            };
            println!(
                "[{ok}] {}: {}",
                c["check"].as_str().unwrap_or_default(),
                c["detail"].as_str().unwrap_or("-")
            );
        }
    }
    Ok(())
}

fn print_review(review: &octopus_contracts::ReviewReport) {
    if let Some(err) = &review.error {
        eprintln!("review:   did not finish ({err})");
        return;
    }
    eprintln!(
        "review:   {} finding(s), {} blocking, by {}",
        review.findings.len(),
        review.blocking_count(),
        review.reviewer
    );
    if !review.summary.is_empty() {
        eprintln!("          {}", short(review.summary.trim(), 300));
    }
    for f in &review.findings {
        let place = match (&f.file, f.line) {
            (Some(file), Some(line)) => format!("{file}:{line} "),
            (Some(file), None) => format!("{file} "),
            _ => String::new(),
        };
        eprintln!("  - [{:?}] {place}{}", f.severity, f.title);
    }
}

/// Opens the journal of earlier runs; an error naming the directory when
/// there is none (opening would create an empty one).
async fn open_existing(dir: &Path) -> Result<Journal> {
    let db = octopus_contracts::before::journal(dir);
    if !db.is_file() {
        bail!(
            "no Octopus runs recorded in {} (pass --repo or --state-dir)",
            dir.display()
        );
    }
    Ok(Journal::open(&db).await?)
}

/// Lists diagnosed failures: symptom, suspected cause, confidence, outcome.
async fn failures(
    task_id: Option<&str>,
    repo: &Path,
    state: Option<PathBuf>,
    limit: u32,
    json: bool,
) -> Result<ExitCode> {
    let task = task_id.map(str::parse).transpose().context("task id")?;
    let dir = state_path(repo, state)?;
    let journal = open_existing(&dir).await?;
    let found = journal.failures(task, limit).await?;
    if json {
        let rows: Vec<_> = found
            .iter()
            .map(|(record, resolution)| serde_json::json!({ "record": record, "resolution": resolution }))
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(ExitCode::SUCCESS);
    }
    if found.is_empty() {
        println!("no diagnosed failures in {}", dir.display());
        return Ok(ExitCode::SUCCESS);
    }
    for (r, resolution) in &found {
        println!("{} (task {}, round {})", r.id, r.task_id, r.round);
        for line in r.symptom.lines() {
            println!("  symptom:  {line}");
        }
        if let Some(rep) = r.reproduced {
            println!(
                "  repeated: {}",
                if rep {
                    "yes, the same way"
                } else {
                    "no: flaky"
                }
            );
        }
        for (i, h) in r.hypotheses.iter().enumerate() {
            let label = if i == 0 { "cause" } else { "also" };
            println!(
                "  {label}:    [{}] {}",
                octopus_core::prompt::confidence_words(h.confidence),
                h.statement
            );
        }
        match resolution {
            None => println!("  outcome:  open"),
            Some(res) => {
                println!(
                    "  outcome:  {} [{}]",
                    res.lesson,
                    octopus_core::prompt::confidence_words(res.confidence)
                );
            }
        }
        println!();
    }
    Ok(ExitCode::SUCCESS)
}

async fn chat_for(
    agent: &str,
    project: Option<&str>,
    views: Option<&std::path::Path>,
) -> anyhow::Result<()> {
    use octopus_agents::{chat::bridge, locate, mcp, settings};
    let spec = octopus_agents::find(agent).with_context(|| format!("no agent `{agent}`"))?;
    let exe = locate(spec).with_context(|| format!("{} is not installed here", spec.name))?;
    let home = octopus_core::home::octopus_home().context("no home folder")?;
    let servers = mcp::load(&home).map_err(anyhow::Error::msg)?;
    let me = std::env::current_exe()?;
    let model = settings::model(&home, agent).map_err(anyhow::Error::msg)?;
    let effort = settings::effort(&home, agent).map_err(anyhow::Error::msg)?;
    let to = mcp::To { agent, project };
    let reached =
        |n: &str| octopus_connect::mcp::seen(&home, n).is_some_and(|x| x.problem.is_none());
    bridge::serve(bridge::Given {
        spec,
        exe,
        servers: match views {
            Some(v) => servers.given_in_chat(&me, &home, to, v, &reached),
            None => servers.given(&me, &home, to),
        },
        model,
        effort,
    })
    .await;
    Ok(())
}

fn named_value(s: &str) -> Result<(String, String), String> {
    let (name, value) = s.split_once('=').ok_or("write it as NAME=VALUE")?;
    Ok((name.to_owned(), value.to_owned()))
}

/// `90s`, `10m`, `2h` or `1d`.
fn lasting(s: &str) -> Result<std::time::Duration, String> {
    let wrong = || format!("{s:?} is no time; write 90s, 10m, 2h or 1d");
    let (n, unit) = s
        .char_indices()
        .last()
        .map(|(i, c)| (&s[..i], c))
        .ok_or_else(wrong)?;
    let each = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3_600,
        'd' => 86_400,
        _ => return Err(wrong()),
    };
    let n: u64 = n.parse().map_err(|_| wrong())?;
    match n.checked_mul(each) {
        Some(all) if (1..=30 * 86_400).contains(&all) => Ok(std::time::Duration::from_secs(all)),
        _ => Err("a value holds from a second to 30 days".into()),
    }
}

fn note(
    text: &str,
    set: &[(String, String)],
    lasts: Option<std::time::Duration>,
) -> anyhow::Result<()> {
    use octopus_core::notes::{self, On};
    let home = octopus_core::home::octopus_home().context("no home folder")?;
    let var = |k: &str| std::env::var(k).ok();
    let terminal = var(notes::CHAT).or_else(|| var(notes::TERMINAL));
    let on = On::here(&home, &std::env::current_dir()?, terminal.as_deref())
        .context("this is neither a workspace of Octopus's nor one of its terminals")?;
    let mut there = None;
    if !set.is_empty() {
        there = notes::set(&home, &on, set, lasts).map_err(anyhow::Error::msg)?;
    }
    // Values alone leave the line as it is.
    if set.is_empty() || !text.trim().is_empty() {
        there = notes::write(&home, &on, text).map_err(anyhow::Error::msg)?;
    }
    let Some(n) = there else {
        println!("Cleared.");
        return Ok(());
    };
    if !n.text.is_empty() {
        println!("{}", n.text);
    }
    for v in &n.values {
        println!("{}={}", v.name, v.value);
    }
    Ok(())
}
