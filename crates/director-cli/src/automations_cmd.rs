//! `director automations`: tasks that run on a schedule (ADR-046). The
//! background service or the app runs them; `run` runs one here and now.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use chrono::Utc;
use clap::{Args, Subcommand};
use director_core::automations::{self, Automation};
use director_core::hooks;
use director_providers::keys::default_store;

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

// Parsed once, never kept.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Subcommand)]
enum AutomationsCommand {
    /// Adds an automation, or changes the one of that name.
    Add {
        name: String,
        /// When: five cron fields ("0 2 * * *" is 02:00 every day,
        /// "*/30 9-17 * * 1-5" every half hour of a working day), a
        /// recurrence rule ("RRULE:FREQ=MONTHLY;BYDAY=-1FR;BYHOUR=9"), one
        /// time ("at 2026-12-24 09:00"), "webhook" for only when its
        /// webhook is called, "mail: is:unread" for when mail comes that
        /// this finds in Gmail, or "event: 10" for 10 minutes before each
        /// event in Google Calendar.
        #[arg(long)]
        schedule: String,
        /// The timezone of the schedule, such as Europe/Paris, instead of
        /// this computer's.
        #[arg(long)]
        tz: Option<String>,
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
        /// A bot of this project that gets the task.
        #[arg(long, conflicts_with_all = ["model", "agent", "rsi", "checks"])]
        bot: Option<String>,
        /// Each run goes on in the agent's last session (claude, codex).
        #[arg(long, requires = "agent")]
        reuse_session: bool,
        #[arg(long)]
        max_minutes: Option<u32>,
        #[arg(long)]
        max_cost_usd: Option<f64>,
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
    /// Makes the address and the secret of an automation whose schedule is
    /// "webhook". Run it again for a new secret.
    Hook {
        name: String,
        /// Takes them away.
        #[arg(long)]
        off: bool,
    },
    /// Runs one now, in this terminal.
    Run {
        name: String,
    },
}

/// Changes one as it is now, which the server may have changed meanwhile.
fn set(state: &Path, name: &str, f: impl FnOnce(&mut Automation)) -> Result<()> {
    automations::change(state, |all| all.iter_mut().find(|a| a.name == name).map(f))
        .map_err(|e| anyhow!(e))?
        .ok_or_else(|| anyhow!("there is no automation called {name}"))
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
            tz,
            task,
            rsi,
            model,
            agent,
            bot,
            reuse_session,
            max_minutes,
            max_cost_usd,
            checks,
            precheck,
            grace,
        } => {
            let now = Utc::now();
            let held = automations::hold(&state).map_err(e)?;
            all = automations::load(&state).map_err(e)?;
            let old = all.iter().position(|a| a.name == name);
            let a = Automation {
                name: name.clone(),
                schedule,
                tz,
                task: if rsi {
                    "RSI cycle".into()
                } else {
                    task.unwrap_or_default()
                },
                rsi,
                checks,
                model,
                session: old
                    .filter(|i| reuse_session && all[*i].agent == agent)
                    .and_then(|i| all[i].session.clone()),
                agent,
                bot,
                reuse_session,
                max_minutes,
                max_cost_usd,
                precheck,
                grace_minutes: grace,
                enabled: true,
                created_at: old.map_or(now, |i| all[i].created_at),
                handled: old.map_or(Some(now), |i| all[i].handled.or(Some(now))),
                last: old.and_then(|i| all[i].last.clone()),
                hook: old.and_then(|i| all[i].hook.clone()),
                seen: old.map(|i| all[i].seen.clone()).unwrap_or_default(),
                history: old.map(|i| all[i].history.clone()).unwrap_or_default(),
            };
            let when = a.check().map_err(e)?;
            if let Some(b) = &a.bot {
                director_core::bots::load(&state, b).map_err(e)?;
            }
            let next = a.next(now);
            match old {
                Some(i) => all[i] = a,
                None => all.push(a),
            }
            automations::save(&state, &all).map_err(e)?;
            drop(held);
            // The server finds projects by the folder they map to.
            director_core::home::record_repo(&state, &repo)?;
            match next {
                Some(t) => println!(
                    "{name} runs next at {}, while Director's service or app is running.",
                    t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")
                ),
                None if when.is_webhook() => {
                    println!("{name} was saved; it runs when its webhook is called.");
                }
                None if when.watches().is_some() => {
                    println!("{name} was saved; it runs when that comes, while Director does.");
                }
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
                        (true, None)
                            if a.when()
                                .is_ok_and(|w| w.is_webhook() || w.watches().is_some()) =>
                        {
                            "when it comes".to_owned()
                        }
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
            unhook(&state, &repo, &mut all[i]).await?;
            automations::change(&state, |all| all.retain(|a| a.name != name)).map_err(e)?;
            println!("{name} was removed.");
        }
        AutomationsCommand::Pause { name } => {
            find(&all, &name)?;
            set(&state, &name, |a| a.enabled = false)?;
            println!("{name} is paused.");
        }
        AutomationsCommand::Resume { name } => {
            find(&all, &name)?;
            set(&state, &name, |a| {
                a.enabled = true;
                // Windows that passed while paused are not made up for.
                a.handled = Some(Utc::now());
            })?;
            println!("{name} runs on its schedule again.");
        }
        AutomationsCommand::Hook { name, off: true } => {
            let i = find(&all, &name)?;
            unhook(&state, &repo, &mut all[i]).await?;
            set(&state, &name, |a| a.hook = None)?;
            println!("{name} cannot be called any more.");
        }
        AutomationsCommand::Hook { name, off: false } => {
            let i = find(&all, &name)?;
            if !all[i].check().map_err(e)?.is_webhook() {
                bail!("{name} runs on a schedule; add it with --schedule webhook");
            }
            let id = match &all[i].hook {
                Some(h) => h.id.clone(),
                None => hooks::new_id().map_err(e)?,
            };
            let secret = hooks::new_secret().map_err(e)?;
            let relay = at_relay(&repo, &format!("--add={id}")).await;
            let project = project_id(&state);
            default_store()
                .set(&hooks::entry(&project, &name), &secret)
                .map_err(e)?;
            let url = relay
                .as_ref()
                .ok()
                .and_then(|v| v["url"].as_str().map(str::to_owned));
            let hook = hooks::Hook {
                id,
                url: url.clone(),
            };
            set(&state, &name, |a| a.hook = Some(hook))?;
            match (url, relay) {
                (Some(u), _) => println!("address: {u}"),
                (None, r) => println!(
                    "address: http://127.0.0.1:<port>/api/v1/hooks/{project}/{name} (this computer only{})",
                    r.err().map(|x| format!("; {x}")).unwrap_or_default()
                ),
            }
            println!("secret:  {secret}");
            println!("The secret is shown this once. GitHub, GitLab and Linear take it as it is.");
        }
        AutomationsCommand::Run { name } => {
            let a = all[find(&all, &name)?].clone();
            if let Some(b) = &a.bot {
                let bot = director_core::bots::load(&state, b).map_err(e)?;
                let from = director_core::bots::Asker::Schedule(a.name.clone());
                let r = director_core::bots::Request::new(from, a.task.clone());
                let i = director_core::bots::ask(&state, &bot, r).map_err(|x| anyhow!("{x}"))?;
                println!("Asked @{b} ({}); see `director bots show {b}`.", i.id);
                return Ok(());
            }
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
            if let Some(id) = a.session.as_ref().filter(|_| a.reuse_session) {
                cmd.arg(format!("--agent-session={id}"));
            }
            if let Some(m) = a.max_minutes {
                cmd.arg(format!("--max-minutes={m}"));
            }
            if let Some(c) = a.max_cost_usd {
                cmd.arg(format!("--max-cost-usd={c}"));
            }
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

fn project_id(state: &std::path::Path) -> String {
    state
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `director cloud hook`, whose answer is JSON.
async fn at_relay(repo: &std::path::Path, what: &str) -> Result<serde_json::Value> {
    let out = tokio::process::Command::new(std::env::current_exe()?)
        .args(["cloud", "hook", what, "--json"])
        .arg(format!("--repo={}", repo.display()))
        .stdin(std::process::Stdio::null())
        .output()
        .await?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        bail!("{}", said.trim().trim_start_matches("Error: "));
    }
    Ok(serde_json::from_slice(&out.stdout)?)
}

pub(crate) async fn unhook(
    state: &std::path::Path,
    repo: &std::path::Path,
    a: &mut Automation,
) -> Result<()> {
    let Some(h) = a.hook.take() else {
        return Ok(());
    };
    default_store()
        .delete(&hooks::entry(&project_id(state), &a.name))
        .map_err(|e| anyhow!(e))?;
    if h.url.is_some()
        && let Err(e) = at_relay(repo, &format!("--remove={}", h.id)).await
    {
        println!("The relay still knows the address, which does nothing without its secret: {e}");
    }
    Ok(())
}
