//! `director costs`: what this month costs, and is likely to cost by its
//! end (spec §69). Everything comes from records on this computer; no
//! provider is asked.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use clap::Args;
use director_cloud::{
    forecast::{self, Cost, Spending},
    provision::Machines,
};
use director_core::Journal;
use serde::Serialize;

macro_rules! say {
    ($($t:tt)*) => {
        println!("{}", director_core::skill_assist::printable(&format!($($t)*), true))
    };
}

#[derive(Args)]
pub struct CostsArgs {
    #[arg(long)]
    json: bool,
}

#[derive(Serialize)]
struct MachineCost {
    name: String,
    provider: String,
    size: String,
    currency: String,
    deleted: bool,
    #[serde(flatten)]
    cost: Cost,
}

#[derive(Serialize)]
struct ProjectCost {
    name: String,
    so_far: f64,
    runs: usize,
    without_cost: usize,
}

#[derive(Serialize)]
struct Total {
    currency: String,
    #[serde(flatten)]
    cost: Cost,
}

#[derive(Serialize)]
struct Costs {
    /// `2026-12`.
    month: String,
    ends: DateTime<Utc>,
    machines: Vec<MachineCost>,
    /// In USD, over all projects.
    models: Spending,
    projects: Vec<ProjectCost>,
    /// One for each currency: amounts in different ones are not added.
    totals: Vec<Total>,
    /// What these numbers leave out, in words.
    notes: Vec<String>,
}

/// Every project with state here, also when its repository is gone: what it
/// cost was still spent.
fn projects(home: &Path) -> Vec<(String, std::path::PathBuf)> {
    let known: BTreeMap<_, _> = director_core::home::projects(home)
        .into_iter()
        .map(|p| (p.state_dir, p.name))
        .collect();
    let mut out: Vec<_> = std::fs::read_dir(home.join("projects"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|d| d.is_dir())
        .map(|d| {
            let name = known.get(&d).cloned();
            (name.unwrap_or_else(|| "a removed project".into()), d)
        })
        .collect();
    out.sort();
    out
}

async fn gather(home: &Path, now: DateTime<Utc>) -> Result<Costs> {
    let (start, ends) = forecast::month(now);
    let machines: Vec<MachineCost> = Machines::load(home)?
        .machines
        .iter()
        .filter_map(|m| {
            Some(MachineCost {
                name: m.name.clone(),
                provider: m.offer.provider.to_string(),
                size: m.offer.size.clone(),
                currency: m.offer.price.currency.clone(),
                deleted: m.deleted_at.is_some(),
                cost: forecast::machine(m, now)?,
            })
        })
        .collect();

    let since = start.min(now - chrono::Duration::days(forecast::LOOK_BACK_DAYS));
    let mut notes = Vec::new();
    // Two copies of a project that share its history both know a run.
    let mut seen = BTreeSet::new();
    let (mut all, mut rows, mut uncounted) = (Vec::new(), Vec::new(), false);
    for (name, dir) in projects(home) {
        uncounted |= director_orchestrator::Board::exists(&dir) || dir.join("advisor").is_dir();
        let db = dir.join("director.db");
        if !db.is_file() {
            continue;
        }
        let runs = match read(&db, since).await {
            Ok(r) => r,
            Err(e) => {
                notes.push(format!(
                    "{name} could not be read, so it is missing here: {e}"
                ));
                continue;
            }
        };
        let mine: Vec<_> = runs
            .into_iter()
            .filter(|r| seen.insert(r.0.clone()))
            .map(|(_, at, cost)| (at, cost))
            .collect();
        let s = forecast::spending(&mine, now);
        if s.runs > 0 {
            rows.push(ProjectCost {
                name,
                so_far: s.cost.so_far,
                runs: s.runs,
                without_cost: s.without_cost,
            });
        }
        all.extend(mine);
    }
    rows.sort_by(|a, b| b.so_far.total_cmp(&a.so_far));
    let models = forecast::spending(&all, now);

    let mut totals: BTreeMap<String, Cost> = BTreeMap::new();
    let parts = machines.iter().map(|m| (m.currency.clone(), m.cost)).chain(
        (models.runs > 0 || models.cost.by_end.is_some()).then(|| ("USD".into(), models.cost)),
    );
    for (currency, c) in parts {
        let t = totals.entry(currency).or_insert(Cost {
            so_far: 0.0,
            by_end: Some(0.0),
        });
        t.so_far += c.so_far;
        // A sum with an unknown part is unknown, not smaller.
        t.by_end = t.by_end.zip(c.by_end).map(|(a, b)| a + b);
    }

    if models.without_cost > 0 {
        notes.push(format!(
            "The cost of {} of {} runs is not known and not in these amounts. Give `director run` \
             --price-in and --price-out to have it counted.",
            models.without_cost, models.runs
        ));
    }
    if uncounted {
        notes.push(
            "What the Advisor, the Orchestrator and its workers spend on models is not counted."
                .into(),
        );
    }
    if models.runs > 0 {
        notes.push(
            "Model costs are what agents report or your prices make them. With a subscription \
             you may be charged nothing for them."
                .into(),
        );
    }
    if !machines.is_empty() {
        notes.push(
            "Machines are counted at the price you accepted, without traffic, backups or \
             volumes, until Director deletes them."
                .into(),
        );
    }
    Ok(Costs {
        month: now.format("%Y-%m").to_string(),
        ends,
        machines,
        models,
        projects: rows,
        totals: totals
            .into_iter()
            .map(|(currency, cost)| Total { currency, cost })
            .collect(),
        notes,
    })
}

/// The runs of one journal that ended since `since`: id, end and cost.
async fn read(
    db: &Path,
    since: DateTime<Utc>,
) -> Result<Vec<(String, DateTime<Utc>, f64)>, director_core::journal::JournalError> {
    let j = Journal::open(db).await?;
    let r = j.run_costs(since).await;
    j.close().await;
    r
}

fn end(c: &Cost, currency: &str) -> String {
    c.by_end.map_or_else(
        || "too early to tell for the whole month".into(),
        |e| format!("about {e:.2} {currency} by the end of the month"),
    )
}

pub async fn run(args: CostsArgs) -> Result<()> {
    let home = director_core::home::director_home()
        .context("no home directory for Director; set DIRECTOR_HOME")?;
    let c = gather(&home, Utc::now()).await?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&c)?);
        return Ok(());
    }
    if c.totals.is_empty() {
        say!("No costs recorded in {}.", c.month);
    }
    for t in &c.totals {
        say!(
            "{}: {:.2} {cur} so far, {}",
            c.month,
            t.cost.so_far,
            end(&t.cost, &t.currency),
            cur = t.currency
        );
    }
    if !c.machines.is_empty() {
        say!("\nMachines");
        for m in &c.machines {
            say!(
                "  {:<20} {:.2} {cur} so far, {}",
                m.name,
                m.cost.so_far,
                if m.deleted {
                    "deleted".into()
                } else {
                    end(&m.cost, &m.currency)
                },
                cur = m.currency
            );
        }
    }
    if c.models.runs > 0 {
        say!("\nModels ({} runs)", c.models.runs);
        for p in &c.projects {
            say!(
                "  {:<20} {:.2} USD so far, {} runs",
                p.name,
                p.so_far,
                p.runs
            );
        }
    }
    if !c.notes.is_empty() {
        say!("\nThese are estimates; your providers' bills count.");
        for n in &c.notes {
            say!("- {n}");
        }
    }
    Ok(())
}
