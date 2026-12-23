//! `director automations`: tasks that run on a schedule (ADR-046). The
//! background service or the app runs them; `run` runs one here and now.

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use chrono::Utc;
use clap::{Args, Subcommand};
use director_core::automations::{self, Automation};

#[derive(Debug, Args)]
pub struct AutomationsArgs {
    #[command(subcommand)]
    command: AutomationsCommand,
    /// The project's folder.
    #[arg(long, global = true, default_value = ".")]
    repo: PathBuf,
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Debug, Subcommand)]
enum AutomationsCommand {
    /// Adds an automation, or changes the one of that name.
    Add {
        name: String,
        /// When, as five cron fields in local time: "0 2 * * *" is 02:00
        /// every day, "*/30 9-17 * * 1-5" every half hour of a working day.
        #[arg(long)]
        schedule: String,
        #[arg(long, required_unless_present = "rsi")]
        task: Option<String>,
        /// Runs an RSI cycle (`director rsi run`) with RSI's own model and
        /// budget, instead of a task.
        #[arg(long, conflicts_with_all = ["task", "model", "agent", "checks"])]
        rsi: bool,
        #[arg(long, conflicts_with = "agent")]
        model: Option<String>,
        #[arg(long)]
        agent: Option<String>,
        /// A command that decides the work is done (repeatable).
        #[arg(long = "check")]
        checks: Vec<String>,
        /// Run first; the task runs only when it succeeds, so an automation
        /// with nothing to do costs nothing.
        #[arg(long)]
        precheck: Option<String>,
        /// Minutes after a missed time (the computer asleep) it still runs.
        #[arg(long, default_value_t = 60)]
        grace: u32,
    },
    /// The project's automations and when each runs next.
    List,
    Remove {
        name: String,
    },
    /// Stops it running on its schedule, keeping it.
    Pause {
        name: String,
    },
    Resume {
        name: String,
    },
    /// Runs one now, in this terminal.
    Run {
        name: String,
    },
}

pub async fn run(args: AutomationsArgs) -> Result<()> {
    let home = director_core::home::director_home()
        .context("no home directory for Director's state; set DIRECTOR_HOME")?;
    let repo = args
        .repo
        .canonicalize()
        .with_context(|| format!("{} is not a folder", args.repo.display()))?;
    let state = director_core::home::project_state_dir(&home, &repo);
    let e = |s: String| anyhow!(s);
    let mut all = automations::load(&state).map_err(e)?;
    let find = |all: &[Automation], name: &str| {
        all.iter()
            .position(|a| a.name == name)
            .ok_or_else(|| anyhow!("there is no automation called {name}"))
    };
    match args.command {
        AutomationsCommand::Add {
            name,
            schedule,
            task,
            rsi,
            model,
            agent,
            checks,
            precheck,
            grace,
        } => {
            let now = Utc::now();
            let old = all.iter().position(|a| a.name == name);
            let a = Automation {
                name: name.clone(),
                schedule,
                task: if rsi {
                    "RSI cycle".into()
                } else {
                    task.unwrap_or_default()
                },
                rsi,
                checks,
                model,
                agent,
                precheck,
                grace_minutes: grace,
                enabled: true,
                created_at: old.map_or(now, |i| all[i].created_at),
                handled: old.map_or(Some(now), |i| all[i].handled.or(Some(now))),
                last: old.and_then(|i| all[i].last.clone()),
            };
            a.check().map_err(e)?;
            let next = a.next(now);
            match old {
                Some(i) => all[i] = a,
                None => all.push(a),
            }
            automations::save(&state, &all).map_err(e)?;
            // The server finds projects by the folder they map to.
            director_core::home::record_repo(&state, &repo)?;
            match next {
                Some(t) => println!(
                    "{name} runs next at {}, while Director's service or app is running.",
                    t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")
                ),
                None => println!("{name} was saved; its schedule never comes round."),
            }
        }
        AutomationsCommand::List => {
            if args.json {
                println!("{}", serde_json::to_string_pretty(&all)?);
            } else if all.is_empty() {
                println!("(none)");
            } else {
                let now = Utc::now();
                for a in &all {
                    let next = match (a.enabled, a.next(now)) {
                        (false, _) => "paused".to_owned(),
                        (true, Some(t)) => t
                            .with_timezone(&chrono::Local)
                            .format("next %Y-%m-%d %H:%M")
                            .to_string(),
                        (true, None) => "never".to_owned(),
                    };
                    let last = a.last.as_ref().map_or(String::new(), |o| {
                        format!(
                            "  last: {} {}",
                            o.what,
                            o.at.with_timezone(&chrono::Local).format("%m-%d %H:%M")
                        )
                    });
                    println!("{:<20} {:<18} {next}{last}", a.name, a.schedule);
                }
            }
        }
        AutomationsCommand::Remove { name } => {
            let i = find(&all, &name)?;
            all.remove(i);
            automations::save(&state, &all).map_err(e)?;
            println!("{name} was removed.");
        }
        AutomationsCommand::Pause { name } => {
            let i = find(&all, &name)?;
            all[i].enabled = false;
            automations::save(&state, &all).map_err(e)?;
            println!("{name} is paused.");
        }
        AutomationsCommand::Resume { name } => {
            let i = find(&all, &name)?;
            all[i].enabled = true;
            // Windows that passed while paused are not made up for.
            all[i].handled = Some(Utc::now());
            automations::save(&state, &all).map_err(e)?;
            println!("{name} runs on its schedule again.");
        }
        AutomationsCommand::Run { name } => {
            let a = all[find(&all, &name)?].clone();
            if let Some(c) = &a.precheck {
                let r = director_tools::run_shell(c, &repo, std::time::Duration::from_secs(300))
                    .await?;
                if r.exit_code != Some(0) {
                    println!(
                        "The precheck says there is nothing to do:\n{}",
                        r.output.trim()
                    );
                    return Ok(());
                }
            }
            let exe = std::env::current_exe()?;
            let mut cmd = tokio::process::Command::new(exe);
            cmd.arg("run")
                .arg("--repo")
                .arg(&repo)
                .arg(format!("--task={}", a.task));
            match (&a.model, &a.agent) {
                (Some(m), _) => cmd.arg(format!("--model={m}")),
                (None, Some(g)) => cmd.arg(format!("--agent={g}")),
                (None, None) => bail!("{name} has neither a model nor an agent"),
            };
            for c in &a.checks {
                cmd.arg(format!("--check={c}"));
            }
            let status = cmd.status().await?;
            if !status.success() {
                bail!("the run did not finish its task");
            }
        }
    }
    Ok(())
}
