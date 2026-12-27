//! `octopus profiles`: the execution profiles and how each has done
//! (spec §17, §122).

use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::{Args, Subcommand};
use octopus_core::profile::{self, Profile};
use serde_json::json;

#[derive(Args)]
pub struct ProfilesArgs {
    #[command(subcommand)]
    pub command: ProfilesCommand,
    #[arg(long, default_value = ".", global = true)]
    pub repo: PathBuf,
    #[arg(long, global = true)]
    pub json: bool,
}

#[derive(Subcommand)]
pub enum ProfilesCommand {
    /// Every profile, its version and the scaffolding it switches on.
    List,
    /// One profile in full.
    Show { name: String },
    /// Results per profile version and kind of task, from this project's
    /// journal: verified rate, escalations, model calls, tokens and cost.
    Stats {
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
}

fn describe(p: Profile) -> serde_json::Value {
    let sc = p.scaffold();
    json!({
        "name": p.as_str(),
        "version": p.version(),
        "description": p.describe(),
        "elements": sc.elements().iter().map(|e| e.as_str()).collect::<Vec<_>>(),
        "scaffold": sc,
        "escalates_to": p.escalation().map(Profile::as_str),
    })
}

pub async fn run(args: ProfilesArgs) -> Result<()> {
    match args.command {
        ProfilesCommand::List => {
            if args.json {
                let all: Vec<_> = Profile::ALL.into_iter().map(describe).collect();
                println!("{}", serde_json::to_string_pretty(&all)?);
                return Ok(());
            }
            for p in Profile::ALL {
                println!("{:<15} v{}  {}", p.as_str(), p.version(), p.describe());
            }
            println!(
                "\n`--profile auto` (the default) picks the simplest sufficient one and climbs \
                 at most {} step(s) on failed verification.",
                octopus_core::runner::MAX_ESCALATIONS
            );
        }
        ProfilesCommand::Show { name } => {
            let Some(p) = Profile::parse(&name) else {
                let all: Vec<_> = Profile::ALL.iter().map(|p| p.as_str()).collect();
                bail!("no profile `{name}`; one of: {}", all.join(", "));
            };
            if args.json {
                println!("{}", serde_json::to_string_pretty(&describe(p))?);
                return Ok(());
            }
            let sc = p.scaffold();
            println!("{} v{}: {}", p.as_str(), p.version(), p.describe());
            println!("  context:      {:?}", sc.context);
            println!("  tools:        {:?}", sc.tools);
            println!("  baseline:     {}", sc.baseline);
            println!("  reproduce:    {}", sc.reproduce);
            println!("  diagnosis:    {}", sc.diagnosis);
            println!("  repairs:      {}", sc.max_repairs);
            println!("  review:       {:?}", sc.review);
            println!("  masking:      {}", sc.masking);
            if let Some(next) = p.escalation() {
                println!("  escalates to: {}", next.as_str());
            }
        }
        ProfilesCommand::Stats { state_dir } => {
            let db = octopus_contracts::before::journal(&crate::state_dir(&args.repo, state_dir)?);
            let runs = octopus_core::journal::Journal::open(&db)
                .await?
                .profile_runs()
                .await?;
            let st = profile::stats(&runs);
            if args.json {
                println!("{}", serde_json::to_string_pretty(&st)?);
                return Ok(());
            }
            if st.is_empty() {
                println!("no finished run in this project recorded a profile yet");
                return Ok(());
            }
            println!(
                "{:<15} {:>3} {:<10} {:>5} {:>9} {:>10} {:>7} {:>9} {:>9}",
                "profile",
                "v",
                "category",
                "runs",
                "verified",
                "escalated",
                "calls",
                "tokens",
                "cost"
            );
            for s in &st {
                let per = |n: u64| n / u64::from(s.runs.max(1));
                println!(
                    "{:<15} {:>3} {:<10} {:>5} {:>8.0}% {:>10} {:>7} {:>9} {:>9}",
                    s.profile,
                    s.version,
                    if s.category.is_empty() {
                        "-"
                    } else {
                        &s.category
                    },
                    s.runs,
                    s.verified_rate() * 100.0,
                    s.escalated,
                    per(s.model_calls),
                    per(s.tokens),
                    format!("${:.3}", s.cost_usd / f64::from(s.runs.max(1))),
                );
            }
            println!(
                "\ncalls, tokens and cost are per run; a run is counted under the profile it started with"
            );
        }
    }
    Ok(())
}
