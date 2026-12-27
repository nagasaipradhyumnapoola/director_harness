//! `octopus inbox`: what wants the user, went wrong or is done, across
//! projects (ADR-053). Chats and agents in terminals are there while Octopus
//! runs, which knows of them.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand};
use octopus_core::home;
use octopus_core::inbox::{self, Entry, Kind};
use octopus_core::journal::Journal;
use serde_json::json;

use crate::team_cmd::{ask, tell};

#[derive(Debug, Args)]
pub struct InboxArgs {
    #[command(subcommand)]
    command: Option<InboxCommand>,
    /// Also what was read.
    #[arg(long)]
    all: bool,
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Debug, Subcommand)]
enum InboxCommand {
    /// Marks entries as read: by number as listed, or all of them.
    Read {
        numbers: Vec<usize>,
        #[arg(long)]
        all: bool,
    },
    /// Keeps a project silent: its news is listed but not told.
    Mute {
        #[arg(default_value = ".")]
        repo: PathBuf,
    },
    Unmute {
        #[arg(default_value = ".")]
        repo: PathBuf,
    },
    /// What is told, and whether with a sound.
    Settings {
        #[arg(long)]
        sound: Option<bool>,
        #[arg(long)]
        needs_you: Option<bool>,
        #[arg(long)]
        problems: Option<bool>,
        #[arg(long)]
        done: Option<bool>,
    },
}

pub async fn run(args: InboxArgs) -> Result<()> {
    let home =
        home::octopus_home().context("no home directory for Octopus's state; set OCTOPUS_HOME")?;
    let e = |s: String| anyhow!(s);
    let mut rows = Vec::new();
    for p in home::projects(&home) {
        let db = octopus_contracts::before::journal(&p.state_dir);
        let tasks = if db.is_file() {
            match Journal::open(&db).await {
                Ok(j) => j.recent_tasks(100).await.unwrap_or_default(),
                Err(_) => Vec::new(),
            }
        } else {
            Vec::new()
        };
        rows.push((p, tasks));
    }
    let (own, mut settings) =
        inbox::collect(&home, &rows, Vec::new(), chrono::Utc::now()).map_err(e)?;
    // Without it there are no chats and terminals either.
    let runs = ask("/inbox", Duration::from_secs(10)).await.ok();
    let runs = runs.and_then(|t| {
        let mut v: serde_json::Value = serde_json::from_str(&t).ok()?;
        serde_json::from_value::<Vec<Entry>>(v["entries"].take()).ok()
    });
    let served = runs.is_some();
    let all = runs.unwrap_or(own);
    match args.command {
        None => {
            let shown: Vec<(usize, &Entry)> = (1..)
                .zip(&all)
                .filter(|(_, x)| args.all || !x.read || x.kind == Kind::NeedsYou)
                .collect();
            if args.json {
                let v: Vec<&Entry> = shown.iter().map(|(_, x)| *x).collect();
                println!("{}", serde_json::to_string_pretty(&v)?);
                return Ok(());
            }
            if shown.is_empty() {
                println!("Nothing new.");
            }
            for (n, x) in shown {
                let kind = match x.kind {
                    Kind::NeedsYou => "needs you",
                    Kind::Problem => "problem",
                    Kind::Done => "done",
                };
                let l = format!(
                    "{n:>3}{} {kind:<9}  {}  {}: {} ({})",
                    if x.read { ' ' } else { '*' },
                    x.at.with_timezone(&chrono::Local).format("%d %b %H:%M"),
                    x.project_name,
                    x.title,
                    x.detail
                );
                println!("{}", octopus_core::skill_assist::printable(&l, true));
            }
            return Ok(());
        }
        Some(InboxCommand::Read {
            numbers,
            all: every,
        }) => {
            let ids = if every {
                all.iter().map(|x| x.id.clone()).collect()
            } else if numbers.is_empty() {
                bail!("say which by number, or --all");
            } else {
                numbers
                    .iter()
                    .map(|n| {
                        let x = n.checked_sub(1).and_then(|n| all.get(n));
                        x.map(|x| x.id.clone())
                            .ok_or_else(|| anyhow!("there is no entry {n}"))
                    })
                    .collect::<Result<Vec<_>>>()?
            };
            if served {
                tell("/inbox/read", &json!({ "ids": ids })).await?;
            } else {
                inbox::mark_read(&home, &ids, &all).map_err(e)?;
            }
            println!("{} read.", ids.len());
            return Ok(());
        }
        Some(InboxCommand::Mute { repo }) => {
            let id = project(&home, &repo)?;
            if !settings.muted.contains(&id) {
                settings.muted.push(id);
            }
        }
        Some(InboxCommand::Unmute { repo }) => {
            let id = project(&home, &repo)?;
            settings.muted.retain(|m| *m != id);
        }
        Some(InboxCommand::Settings {
            sound,
            needs_you,
            problems,
            done,
        }) => {
            settings.sound = sound.unwrap_or(settings.sound);
            settings.needs_you = needs_you.unwrap_or(settings.needs_you);
            settings.problems = problems.unwrap_or(settings.problems);
            settings.done = done.unwrap_or(settings.done);
        }
    }
    inbox::save_settings(&home, &settings).map_err(e)?;
    println!("{}", serde_json::to_string_pretty(&json!(settings))?);
    Ok(())
}

fn project(home: &std::path::Path, repo: &std::path::Path) -> Result<String> {
    let repo = repo
        .canonicalize()
        .with_context(|| format!("{} is not a folder", repo.display()))?;
    home::projects(home)
        .into_iter()
        .find(|p| home::project_state_dir(home, &repo) == p.state_dir)
        .map(|p| p.id())
        .with_context(|| format!("{} is not a project of Octopus's yet", repo.display()))
}
