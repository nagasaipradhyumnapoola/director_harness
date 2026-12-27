//! `director costs`: what this month costs, and is likely to cost by its
//! end (spec §69). Everything comes from records on this computer; no
//! provider is asked. [`metered`] puts the calls of other commands on them.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use clap::Args;
use director_cloud::{
    forecast::{self, Cost, Spending},
    provision::Machines,
};
use director_contracts::Pricing;
use director_core::{
    Journal,
    agent_model::AgentModel,
    journal::RunCost,
    spending::{self, By, Metered, Prices},
};
use director_orchestrator::Who;
use director_providers::{HttpProvider, ModelProvider};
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

/// Runs of a project, or the calls of one caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum What {
    Runs,
    Advisor,
    Orchestrator,
    Workers,
    Skills,
    Rsi,
}

impl What {
    fn of(by: By) -> Self {
        match by {
            By::Advisor => Self::Advisor,
            By::Orchestrator => Self::Orchestrator,
            By::Worker => Self::Workers,
            By::Skills => Self::Skills,
            By::Rsi => Self::Rsi,
        }
    }

    fn counted(self, n: usize) -> String {
        let s = if n == 1 { "" } else { "s" };
        match self {
            Self::Runs => format!("{n} run{s}"),
            Self::Advisor => format!("{n} Advisor call{s}"),
            Self::Orchestrator => format!("{n} Orchestrator call{s}"),
            Self::Workers => format!("{n} worker call{s}"),
            Self::Skills => format!("{n} skill assistant call{s}"),
            Self::Rsi => format!("{n} RSI call{s}"),
        }
    }
}

#[derive(Serialize)]
struct Part {
    what: What,
    so_far: f64,
    count: usize,
    without_cost: usize,
}

#[derive(Serialize)]
struct ProjectCost {
    name: String,
    so_far: f64,
    count: usize,
    without_cost: usize,
    parts: Vec<Part>,
}

#[derive(Serialize)]
struct ModelPrice {
    model: String,
    #[serde(flatten)]
    price: Pricing,
}

/// One run or call.
struct Spent {
    at: DateTime<Utc>,
    what: What,
    model: String,
    cost: Option<f64>,
}

#[derive(Serialize)]
struct Total {
    currency: String,
    /// Some of what was used in it has no known cost, so both amounts are
    /// the least it can be.
    at_least: bool,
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
    /// What the user said models cost.
    prices: Vec<ModelPrice>,
    /// Models used this month that have no price.
    unpriced: BTreeSet<String>,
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
    let prices = Prices::load(home).map_err(anyhow::Error::msg)?;
    let (mut all, mut rows, mut before) = (Vec::new(), Vec::new(), false);
    let mut unpriced = BTreeSet::new();
    for (name, dir) in projects(home) {
        before |= !dir.join(spending::DIR).is_dir()
            && (director_orchestrator::Board::exists(&dir) || dir.join("advisor").is_dir());
        let mut mine = Vec::new();
        let db = dir.join("director.db");
        if db.is_file() {
            match read(&db, since).await {
                Ok(runs) => mine.extend(
                    runs.into_iter()
                        .filter(|r| seen.insert(r.run.clone()))
                        .map(|r| of_run(r, &prices)),
                ),
                Err(e) => notes.push(format!(
                    "The runs of {name} could not be read, so they are missing here: {e}"
                )),
            }
        }
        let (calls, bad) = spending::calls(&dir, since);
        if bad > 0 {
            notes.push(format!(
                "{bad} record(s) of model calls of {name} could not be read and are missing here."
            ));
        }
        mine.extend(calls.into_iter().map(|c| Spent {
            at: c.at,
            what: What::of(c.by),
            cost: c.cost(&prices),
            model: c.model,
        }));
        unpriced.extend(
            mine.iter()
                .filter(|s| s.at >= start && s.cost.is_none())
                .filter(|s| prices.get(&s.model).is_none() && spending::can_be_priced(&s.model))
                .map(|s| s.model.clone()),
        );
        rows.extend(project(name, &mine, now));
        all.extend(mine.iter().map(|s| (s.at, s.cost)));
    }
    rows.sort_by(|a, b| b.so_far.total_cmp(&a.so_far));
    let models = forecast::spending(&all, now);

    let mut totals: BTreeMap<String, Cost> = BTreeMap::new();
    let parts = machines.iter().map(|m| (m.currency.clone(), m.cost)).chain(
        (models.count > 0 || models.cost.by_end.is_some()).then(|| ("USD".into(), models.cost)),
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
            "The cost of {} of {} runs and model calls is not known and not in these amounts.",
            models.without_cost, models.count
        ));
    }
    if !unpriced.is_empty() {
        let names: Vec<&str> = unpriced.iter().map(String::as_str).collect();
        notes.push(format!(
            "No price is set for {}. With one, earlier use is counted too.",
            names.join(", ")
        ));
    }
    if before {
        notes.push(
            "What the Advisor and the Orchestrator used before Director recorded it is missing \
             here."
                .into(),
        );
    }
    if models.count > 0 {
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
    let partly_known = models.without_cost > 0;
    Ok(Costs {
        month: now.format("%Y-%m").to_string(),
        ends,
        machines,
        models,
        projects: rows,
        prices: prices
            .iter()
            .map(|(m, p)| ModelPrice {
                model: m.clone(),
                price: *p,
            })
            .collect(),
        unpriced,
        totals: totals
            .into_iter()
            .map(|(currency, cost)| Total {
                at_least: partly_known && currency == "USD",
                currency,
                cost,
            })
            .collect(),
        notes,
    })
}

/// A run's cost is what it recorded, or what its tokens cost at the price
/// its model has now.
fn of_run(r: RunCost, prices: &Prices) -> Spent {
    let said = Some(r.usage.cost_usd_estimate).filter(|c| c.is_finite() && *c > 0.0);
    Spent {
        at: r.at,
        what: What::Runs,
        cost: said.or_else(|| spending::cost(prices.get(&r.model), &r.usage)),
        model: r.model,
    }
}

/// A project's row, when it spent anything this month.
fn project(name: String, mine: &[Spent], now: DateTime<Utc>) -> Option<ProjectCost> {
    let sum = |what: Option<What>| {
        let of: Vec<_> = mine
            .iter()
            .filter(|s| what.is_none_or(|w| w == s.what))
            .map(|s| (s.at, s.cost))
            .collect();
        forecast::spending(&of, now)
    };
    let s = sum(None);
    let kinds: BTreeSet<What> = mine.iter().map(|s| s.what).collect();
    (s.count > 0).then(|| ProjectCost {
        name,
        so_far: s.cost.so_far,
        count: s.count,
        without_cost: s.without_cost,
        parts: kinds
            .into_iter()
            .map(|what| (what, sum(Some(what))))
            .filter(|(_, s)| s.count > 0)
            .map(|(what, s)| Part {
                what,
                so_far: s.cost.so_far,
                count: s.count,
                without_cost: s.without_cost,
            })
            .collect(),
    })
}

/// The prices the user gave.
pub fn prices() -> Result<Prices> {
    director_core::home::director_home().map_or_else(
        || Ok(Prices::default()),
        |h| Prices::load(&h).map_err(anyhow::Error::msg),
    )
}

/// The provider of `model`, with its calls counted as `by`'s for the
/// project whose state is in `state`.
pub fn metered(
    model: &str,
    base_url: Option<&str>,
    by: By,
    state: &Path,
) -> Result<Metered<HttpProvider>> {
    let p = HttpProvider::from_ref(model, base_url).with_context(|| format!("model {model}"))?;
    Ok(Metered::new(p, by, state, &prices()?))
}

/// What thinks for the Orchestrator and RSI: a model, or an agent CLI in
/// its read-only mode, with its own login (ADR-101).
pub fn thinker(
    who: &str,
    base_url: Option<&str>,
    by: By,
    repo: &Path,
    state: &Path,
) -> Result<Arc<dyn ModelProvider>> {
    director_orchestrator::who::check_planner(who).map_err(anyhow::Error::msg)?;
    let a = match Who::parse(who).map_err(anyhow::Error::msg)? {
        Who::Model(m) => return Ok(Arc::new(metered(&m, base_url, by, state)?)),
        Who::Agent(a) => a,
    };
    let (spec, exe, _) = crate::resolve_agent(a.id, crate::TransportArg::Headless)?;
    let (mut model, mut effort, mut env) = (a.model, a.effort, Vec::new());
    if let Some(h) = director_core::home::director_home() {
        use director_agents::settings;
        model = model.or(settings::model(&h, spec.id).map_err(anyhow::Error::msg)?);
        effort = effort.or(settings::effort(&h, spec.id).map_err(anyhow::Error::msg)?);
        env = settings::launch_env(&h, spec.id).map_err(anyhow::Error::msg)?;
    }
    let p = AgentModel {
        spec,
        exe,
        model,
        effort,
        env,
        repo: repo.to_path_buf(),
        name: format!("agent/{}", spec.id),
    };
    Ok(Arc::new(Metered::new(p, by, state, &prices()?)))
}

/// `, about $0.12` for a known cost.
pub fn about(usd: f64) -> String {
    if usd > 0.0 {
        format!(", about ${usd:.4}")
    } else {
        String::new()
    }
}

/// The runs of one journal that ended since `since`.
async fn read(
    db: &Path,
    since: DateTime<Utc>,
) -> Result<Vec<RunCost>, director_core::journal::JournalError> {
    let j = Journal::open(db).await?;
    let r = j.run_costs(since).await;
    j.close().await;
    r
}

fn amount(so_far: f64, count: usize, without: usize) -> String {
    if without == count {
        "cost not known".into()
    } else if without > 0 {
        format!("{so_far:.2} USD so far, and {without} not known")
    } else {
        format!("{so_far:.2} USD so far")
    }
}

fn end(c: &Cost, currency: &str, at_least: bool) -> String {
    let how = if at_least { "at least" } else { "about" };
    c.by_end.map_or_else(
        || "too early to tell for the whole month".into(),
        |e| format!("{how} {e:.2} {currency} by the end of the month"),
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
            "{}: {}{:.2} {cur} so far, {}",
            c.month,
            if t.at_least { "at least " } else { "" },
            t.cost.so_far,
            end(&t.cost, &t.currency, t.at_least),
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
                    end(&m.cost, &m.currency, false)
                },
                cur = m.currency
            );
        }
    }
    if c.models.count > 0 {
        say!("\nModels");
        for p in &c.projects {
            say!(
                "  {:<20} {}",
                p.name,
                amount(p.so_far, p.count, p.without_cost)
            );
            for part in &p.parts {
                say!(
                    "    {:<24} {}",
                    part.what.counted(part.count),
                    amount(part.so_far, part.count, part.without_cost)
                );
            }
        }
    }
    if !c.notes.is_empty() {
        say!("\nThese are estimates; your providers' bills count.");
        for n in &c.notes {
            say!("- {n}");
        }
    }
    if let Some(m) = c.unpriced.first() {
        say!(
            "\nSet a price in USD per million tokens, as your provider lists it:\n  \
             director providers price {m} --in <USD> --out <USD>"
        );
    }
    Ok(())
}
