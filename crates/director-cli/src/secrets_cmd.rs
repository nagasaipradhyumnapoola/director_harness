//! `director secrets`: a project's environment variables, kept in the OS
//! keychain (O-B06).

use std::io::{IsTerminal, Read};
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand};
use director_core::secrets::{self, For};
use director_providers::keys::default_store;

#[derive(Args)]
pub struct SecretsArgs {
    #[arg(long, default_value = ".", global = true)]
    repo: PathBuf,
    #[arg(long, global = true)]
    state_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: SecretsCommand,
}

#[derive(Subcommand)]
enum SecretsCommand {
    /// The names, and whether agents get them. Never the values.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Store a secret. The value is asked for, or read from standard input;
    /// it is not an argument, since other programs can see those.
    Set {
        name: String,
        /// Also hand it to agents started in a terminal. An agent may send
        /// what it reads to its model's provider.
        #[arg(long)]
        agents: bool,
        /// Copy the value from this environment variable.
        #[arg(long)]
        from_env: Option<String>,
    },
    /// Delete a secret from the keychain.
    Remove { name: String },
    /// Run a command with the project's secrets in its environment.
    Run {
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
}

fn read_value(name: &str, from_env: Option<&str>) -> Result<String> {
    if let Some(var) = from_env {
        return std::env::var(var).with_context(|| format!("reading {var}"));
    }
    if std::io::stdin().is_terminal() {
        return Ok(rpassword::prompt_password(format!("{name} (hidden): "))?);
    }
    let mut v = String::new();
    std::io::stdin().lock().read_to_string(&mut v)?;
    // `echo` and here-strings add one; what is inside the value stays.
    let end = v.trim_end_matches(['\r', '\n']).len();
    v.truncate(end);
    Ok(v)
}

pub async fn run(args: SecretsArgs) -> Result<()> {
    let repo = args
        .repo
        .canonicalize()
        .with_context(|| format!("repo {}", args.repo.display()))?;
    let state = crate::state_dir(&repo, args.state_dir)?;
    match args.command {
        SecretsCommand::List { json } => {
            let all = secrets::list(&state).map_err(|e| anyhow!(e))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&all)?);
            } else if all.is_empty() {
                println!("no secrets; add one with `director secrets set NAME`");
            }
            for s in all.iter().filter(|_| !json) {
                let who = if s.agents {
                    "shells and agents"
                } else {
                    "shells"
                };
                println!("{}  ({who})", s.name);
            }
        }
        SecretsCommand::Set {
            name,
            agents,
            from_env,
        } => {
            let value = read_value(&name, from_env.as_deref())?;
            let keys = default_store();
            secrets::set(&state, keys.as_ref(), &name, Some(&value), agents)
                .map_err(|e| anyhow!(e))?;
            let who = if agents {
                "shells and agents"
            } else {
                "shells"
            };
            println!("{name} stored in {}, for {who}", keys.describe());
        }
        SecretsCommand::Remove { name } => {
            if !secrets::remove(&state, default_store().as_ref(), &name).map_err(|e| anyhow!(e))? {
                bail!("no secret called {name}");
            }
            println!("{name} deleted");
        }
        SecretsCommand::Run { command } => {
            let env = secrets::env(&state, default_store().as_ref(), For::User)
                .map_err(|e| anyhow!(e))?;
            let (program, rest) = command.split_first().context("no command")?;
            // Finds `npm.cmd` and the like, which Windows does not by itself.
            let exe =
                director_agents::detect::which(program).unwrap_or_else(|| PathBuf::from(program));
            let status = director_agents::shim::command(&exe, rest)
                .envs(env)
                .status()
                .await
                .with_context(|| format!("starting {program}"))?;
            if !status.success() {
                std::process::exit(status.code().unwrap_or(255));
            }
        }
    }
    Ok(())
}
