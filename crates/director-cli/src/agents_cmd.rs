//! `director agents set|accounts|login`: per-agent permission defaults and
//! accounts (ADR-044).

use anyhow::{Context, Result, anyhow, bail};
use clap::{Subcommand, ValueEnum};
use director_agents::choices;
use director_agents::settings::{self, Mode};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ModeArg {
    /// Ask, as the agent does by itself. In runs without a terminal, where
    /// nobody can answer, the same as `edits`.
    Ask,
    /// Edit files in the workspace; anything else as the agent asks.
    Edits,
    /// Skip the agent's approval prompts.
    Full,
}

#[derive(Debug, Subcommand)]
pub enum AgentsAction {
    /// How much an agent may do without asking, and which of your accounts
    /// it runs as, from its next launch on.
    Set {
        agent: String,
        #[arg(long, value_enum)]
        permissions: Option<ModeArg>,
        /// An account made with `login`, or `default` for the agent's own.
        #[arg(long)]
        account: Option<String>,
        /// Passed to the agent's own model flag; `default` for its usual one.
        #[arg(long)]
        model: Option<String>,
        /// How long it thinks, e.g. `low` or `high`; `default` for its
        /// usual effort. Only for claude and codex.
        #[arg(long)]
        effort: Option<String>,
        /// Whether its terminals share the agent's one background server, or
        /// each has its own. Only for agents that have such a server.
        #[arg(long)]
        shared_server: Option<bool>,
        /// Whether chats go on as your next account when the plan of this
        /// one has nothing left. Only for agents with accounts.
        #[arg(long)]
        switch_at_limit: Option<bool>,
    },
    /// Your accounts for an agent, and the one in use.
    Accounts { agent: String },
    /// Signs in to an account: starts the agent with that account's folder
    /// for you to sign in with the agent itself. Director never reads what
    /// the agent keeps there.
    Login {
        agent: String,
        #[arg(long)]
        account: String,
    },
}

fn spec(id: &str) -> Result<&'static director_agents::AgentSpec> {
    director_agents::find(id)
        .ok_or_else(|| anyhow!("no agent called {id}; `director agents` lists them"))
}

pub async fn run(action: AgentsAction, json: bool) -> Result<()> {
    let home = director_core::home::director_home()
        .context("no home directory for Director's state; set DIRECTOR_HOME")?;
    match action {
        AgentsAction::Set {
            agent,
            permissions,
            account,
            model,
            effort,
            shared_server,
            switch_at_limit,
        } => {
            let a = spec(&agent)?;
            let mut all = settings::load(&home).map_err(|e| anyhow!(e))?;
            let entry = all.entry(a.id.to_owned()).or_default();
            if let Some(p) = permissions {
                entry.permissions = Some(match p {
                    ModeArg::Ask => Mode::Ask,
                    ModeArg::Edits => Mode::Edits,
                    ModeArg::Full => Mode::Full,
                });
            }
            if let Some(acc) = account {
                if acc == "default" {
                    entry.account = None;
                } else {
                    settings::account_dir(&home, a.id, &acc).map_err(|e| anyhow!(e))?;
                    if !settings::accounts(&home, a.id).contains(&acc) {
                        bail!(
                            "there is no {} account {acc}; `director agents login {} --account {acc}` makes it",
                            a.name,
                            a.id
                        );
                    }
                    entry.account = Some(acc);
                }
            }
            if let Some(m) = model {
                if m == "default" {
                    entry.model = None;
                } else {
                    choices::check_model(&m).map_err(|e| anyhow!(e))?;
                    if choices::choices(a.id).model.is_empty() {
                        bail!("{} cannot be told which model to use", a.name);
                    }
                    entry.model = Some(m);
                }
            }
            if let Some(e) = effort {
                if e == "default" {
                    entry.effort = None;
                } else {
                    choices::effort_args(a, &e).map_err(|e| anyhow!(e))?;
                    entry.effort = Some(e);
                }
            }
            if let Some(yes) = shared_server {
                if choices::choices(a.id).alone.is_none() {
                    bail!("{} has no background server to share", a.name);
                }
                entry.shared_server = yes;
            }
            if let Some(yes) = switch_at_limit {
                if settings::account_var(a.id).is_none() {
                    bail!(
                        "{} has no documented way to choose an account folder",
                        a.name
                    );
                }
                entry.switch_at_limit = yes;
            }
            let now = entry.clone();
            settings::save(&home, &all).map_err(|e| anyhow!(e))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&now)?);
            } else {
                println!(
                    "{}: {} permissions, {} account, {} model, {} effort, from its next launch.",
                    a.name,
                    match now.permissions {
                        Some(Mode::Full) => "full",
                        Some(Mode::Edits) => "edits",
                        Some(Mode::Ask) => "ask",
                        None => "its default",
                    },
                    now.account.as_deref().unwrap_or("its default"),
                    now.model.as_deref().unwrap_or("its default"),
                    now.effort.as_deref().unwrap_or("its default")
                );
            }
        }
        AgentsAction::Accounts { agent } => {
            let a = spec(&agent)?;
            let list = settings::accounts(&home, a.id);
            let using = settings::load(&home)
                .map_err(|e| anyhow!(e))?
                .get(a.id)
                .and_then(|s| s.account.clone());
            if json {
                let v = serde_json::json!({ "accounts": list, "using": using,
                    "variable": settings::account_var(a.id) });
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else if settings::account_var(a.id).is_none() {
                println!(
                    "{} has no documented way to choose an account folder.",
                    a.name
                );
            } else if list.is_empty() {
                println!(
                    "No accounts for {} yet; `director agents login {} --account NAME` makes one.",
                    a.name, a.id
                );
            } else {
                for n in list {
                    let mark = if using.as_deref() == Some(n.as_str()) {
                        "*"
                    } else {
                        " "
                    };
                    println!("{mark} {n}");
                }
            }
        }
        AgentsAction::Login { agent, account } => {
            let a = spec(&agent)?;
            let var = settings::account_var(a.id).ok_or_else(|| {
                anyhow!(
                    "{} has no documented way to choose an account folder",
                    a.name
                )
            })?;
            let exe =
                director_agents::locate(a).ok_or_else(|| anyhow!("{} is not installed", a.name))?;
            let dir = settings::make_account(&home, a.id, &account).map_err(|e| anyhow!(e))?;
            // The agent's own sign-in, in that folder.
            let args: Vec<String> = match a.id {
                "codex" => vec!["login".into()],
                _ => Vec::new(),
            };
            if a.id == "claude" {
                eprintln!(
                    "Claude Code starts with the account's folder; type /login in it, then /exit."
                );
            }
            let status = director_agents::shim::command(&exe, &args)
                .env(var, &dir)
                .status()
                .await
                .with_context(|| format!("starting {}", a.name))?;
            if !status.success() {
                bail!("{} ended without signing in", a.name);
            }
            println!(
                "Signed in as account {account}. `director agents set {} --account {account}` uses it.",
                a.id
            );
        }
    }
    Ok(())
}
