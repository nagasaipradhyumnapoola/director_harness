//! `director usage`: what the agent CLIs on this computer used, and how
//! much of their accounts' limits is gone (rows O-A04 and O-A16, ADR-068).

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use chrono::{DateTime, Local, Utc};
use clap::Args;
use serde_json::Value;

macro_rules! say {
    ($($t:tt)*) => {
        println!("{}", director_core::skill_assist::printable(&format!($($t)*), true))
    };
}

#[derive(Args)]
pub struct UsageArgs {
    /// How far to look back, today included.
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u64).range(1..=366))]
    days: u64,
    /// Ask DeepSeek, Moonshot and OpenRouter what is left on your account,
    /// each with the key you gave for it.
    #[arg(long)]
    balances: bool,
    #[arg(long)]
    json: bool,
}

/// How long a limit is, in words.
fn window(minutes: u64) -> String {
    match minutes {
        m if m % 1440 == 0 => format!("{} days", m / 1440),
        m if m % 60 == 0 => format!("{} hours", m / 60),
        m => format!("{m} minutes"),
    }
}

fn who(v: &Value) -> String {
    let agent = v["agent"].as_str().unwrap_or("?");
    match v["account"].as_str() {
        Some(a) => format!("{agent} ({a})"),
        None => agent.to_owned(),
    }
}

#[derive(Default)]
struct Sum {
    new: u64,
    cached: u64,
    output: u64,
    cost: Option<f64>,
}

async fn balances(home: &std::path::Path, json: bool) -> Result<()> {
    use director_providers::{accounts::Accounts, balance, keys};
    let accounts = Accounts::load(home).map_err(anyhow::Error::msg)?;
    let all = balance::all(&accounts, keys::default_store().as_ref()).await;
    if json {
        println!("{}", serde_json::to_string_pretty(&all)?);
        return Ok(());
    }
    if all.is_empty() {
        say!("no key for {}", balance::ASKED.join(", "));
    }
    for b in all {
        let who = b.account.map_or_else(String::new, |a| format!(" ({a})"));
        let left: Vec<String> = b
            .left
            .iter()
            .map(|m| format!("{:.2} {}", m.amount, m.currency))
            .collect();
        let said = match (b.problem, left.is_empty()) {
            (Some(p), _) => p,
            (None, true) => "this key has no limit of its own".into(),
            (None, false) if b.of_key => format!("{} left for this key", left.join(", ")),
            (None, false) => format!("{} left", left.join(", ")),
        };
        say!("{}{who}: {said}", b.name);
    }
    Ok(())
}

pub async fn run(a: &UsageArgs) -> Result<()> {
    let home = director_core::home::director_home().context("no home folder")?;
    if a.balances {
        return balances(&home, a.json).await;
    }
    let r = director_server::usage::report(&home, a.days).map_err(anyhow::Error::msg)?;
    if a.json {
        println!("{}", serde_json::to_string_pretty(&r)?);
        return Ok(());
    }
    let none = Vec::new();
    let now = Utc::now().timestamp();
    for l in r["limits"].as_array().unwrap_or(&none) {
        say!("{}", who(l));
        for w in l["windows"].as_array().unwrap_or(&none) {
            let resets = w["resets_at"].as_i64();
            // What it said before then is no longer so.
            if resets.is_some_and(|t| t <= now) {
                say!(
                    "  {:<10} is new since",
                    window(w["minutes"].as_u64().unwrap_or(0))
                );
                continue;
            }
            let when = resets
                .and_then(|t| DateTime::from_timestamp(t, 0))
                .map(|t| {
                    let t = t.with_timezone(&Local);
                    format!(", resets {}", t.format("%a %d %b %H:%M"))
                })
                .unwrap_or_default();
            say!(
                "  {:<10} {:>3.0}% used{when}",
                window(w["minutes"].as_u64().unwrap_or(0)),
                w["used_percent"].as_f64().unwrap_or(0.0)
            );
        }
        if let Some(c) = l["credits"].as_str() {
            say!("  credits    {c}");
        }
        say!("  as of {}", l["at"].as_str().unwrap_or("?"));
    }
    let mut sums: BTreeMap<(String, String), Sum> = BTreeMap::new();
    for u in r["used"].as_array().unwrap_or(&none) {
        let k = (who(u), u["model"].as_str().unwrap_or("?").to_owned());
        let t = |n: &str| u["tokens"][n].as_u64().unwrap_or(0);
        let e = sums.entry(k).or_default();
        e.new += t("input") + t("kept");
        e.cached += t("cached");
        e.output += t("output");
        if let Some(c) = u["cost_usd"].as_f64() {
            e.cost = Some(e.cost.unwrap_or(0.0) + c);
        }
    }
    if sums.is_empty() {
        say!("nothing used since {}", r["since"].as_str().unwrap_or("?"));
        return Ok(());
    }
    say!(
        "{:<18} {:<28} {:>13} {:>14} {:>12}  ESTIMATE",
        "AGENT",
        "MODEL",
        "NEW INPUT",
        "FROM CACHE",
        "OUTPUT"
    );
    for ((agent, model), s) in sums {
        let cost = s
            .cost
            .map_or_else(|| "no price given".into(), |c| format!("${c:.2}"));
        say!(
            "{agent:<18} {model:<28} {:>13} {:>14} {:>12}  {cost}",
            s.new,
            s.cached,
            s.output
        );
    }
    Ok(())
}
