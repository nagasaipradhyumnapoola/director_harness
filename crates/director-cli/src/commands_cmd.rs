//! `director commands`: Quick Commands, saved by project (ADR-047). The app
//! opens them in a terminal; `run` runs a saved command here.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand};
use director_core::quick_commands::{self, QuickCommand};

#[derive(Debug, Args)]
pub struct CommandsArgs {
    #[command(subcommand)]
    command: CommandsCommand,
    /// The project's folder.
    #[arg(long, global = true, default_value = ".")]
    repo: PathBuf,
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Debug, Subcommand)]
enum CommandsCommand {
    /// Saves a command (`director commands add test -- cargo test`), or an
    /// agent launch (`director commands add review --agent claude --prompt
    /// "review the last commit"`). One of that name is replaced.
    Add {
        name: String,
        #[arg(long)]
        agent: Option<String>,
        #[arg(long, requires = "agent")]
        prompt: Option<String>,
        #[arg(last = true)]
        command: Vec<String>,
    },
    List,
    Remove {
        name: String,
    },
    /// Runs a saved command in this terminal, in the project's folder.
    Run {
        name: String,
    },
}

pub async fn run(args: CommandsArgs) -> Result<ExitCode> {
    let home = director_core::home::director_home()
        .context("no home directory for Director's state; set DIRECTOR_HOME")?;
    let repo = args
        .repo
        .canonicalize()
        .with_context(|| format!("{} is not a folder", args.repo.display()))?;
    let state = director_core::home::project_state_dir(&home, &repo);
    let e = |s: String| anyhow!(s);
    match args.command {
        CommandsCommand::Add {
            name,
            agent,
            prompt,
            command,
        } => {
            if let Some(a) = &agent
                && director_agents::find(a).is_none()
            {
                bail!("no agent called {a}; `director agents` lists them");
            }
            let q = QuickCommand {
                name: name.clone(),
                command: (!command.is_empty()).then(|| command.join(" ")),
                agent,
                prompt,
            };
            quick_commands::put(&state, q).map_err(e)?;
            // The app finds projects by the folder they map to.
            director_core::home::record_repo(&state, &repo)?;
            println!("{name} is saved; the app's New terminal lists it.");
        }
        CommandsCommand::List => {
            let all = quick_commands::load(&state).map_err(e)?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&all)?);
            } else if all.is_empty() {
                println!("(none)");
            } else {
                for q in &all {
                    let what = match (&q.command, &q.agent) {
                        (Some(c), _) => c.clone(),
                        (None, Some(a)) => match &q.prompt {
                            Some(p) => format!("{a}: {p}"),
                            None => a.clone(),
                        },
                        (None, None) => String::new(),
                    };
                    println!("{:<20} {what}", q.name);
                }
            }
        }
        CommandsCommand::Remove { name } => {
            if !quick_commands::remove(&state, &name).map_err(e)? {
                bail!("there is no quick command called {name}");
            }
            println!("{name} was removed.");
        }
        CommandsCommand::Run { name } => {
            let q = quick_commands::load(&state)
                .map_err(e)?
                .into_iter()
                .find(|q| q.name == name)
                .ok_or_else(|| anyhow!("there is no quick command called {name}"))?;
            let Some(c) = q.command else {
                bail!("{name} starts an agent; open it from the app's New terminal");
            };
            // cmd.exe does not read Rust's quoting: the line goes as typed.
            #[cfg(windows)]
            let mut cmd = {
                let mut c2 = tokio::process::Command::new("cmd");
                c2.raw_arg(format!("/d /s /c \"{c}\""));
                c2
            };
            #[cfg(not(windows))]
            let mut cmd = {
                let mut c2 = tokio::process::Command::new("sh");
                c2.args(["-c", &c]);
                c2
            };
            let status = cmd.current_dir(&repo).status().await?;
            return Ok(ExitCode::from(
                status
                    .code()
                    .and_then(|c| u8::try_from(c).ok())
                    .unwrap_or(1),
            ));
        }
    }
    Ok(ExitCode::SUCCESS)
}
