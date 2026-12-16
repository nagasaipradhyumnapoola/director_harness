//! `director providers`: presets, named accounts, keys in the keychain,
//! model discovery, local servers and existing subscriptions (§56, §57).

use std::io::{BufRead, IsTerminal};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use director_core::spending::Prices;
use director_providers::accounts::{Account, Accounts};
use director_providers::discover::{self, ModelInfo};
use director_providers::hardware::{self, Fit, Hardware};
use director_providers::keys::{self, KeyStore, entry_name};
use director_providers::{PRESETS, Preset, presets};
use serde_json::json;

#[derive(Args)]
pub struct ProvidersArgs {
    #[command(subcommand)]
    pub command: Option<ProvidersCommand>,
    #[arg(long, global = true)]
    pub json: bool,
}

#[derive(Subcommand)]
pub enum ProvidersCommand {
    /// Every preset, its protocol and where its key would come from.
    List,
    /// Named accounts, in the order they are tried.
    Accounts,
    /// Add an account (or change its base URL and default model).
    Add {
        preset: String,
        #[arg(long, default_value = "default")]
        account: String,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long)]
        default_model: Option<String>,
    },
    /// Remove an account and its key.
    Remove {
        preset: String,
        #[arg(long, default_value = "default")]
        account: String,
    },
    /// Stop using an account until it is resumed.
    Pause {
        preset: String,
        #[arg(long, default_value = "default")]
        account: String,
    },
    Resume {
        preset: String,
        #[arg(long, default_value = "default")]
        account: String,
    },
    /// Put an account at a position (0 = tried first) among its preset's.
    Move {
        preset: String,
        #[arg(long, default_value = "default")]
        account: String,
        #[arg(long)]
        to: usize,
    },
    /// Store or delete an API key in the OS keychain.
    Key {
        #[command(subcommand)]
        action: KeyAction,
    },
    /// Validate the key and check the endpoint answers.
    Test {
        /// `preset` or `account@preset`.
        target: String,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// The models a provider offers, with a fit check for local ones.
    Models {
        target: String,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// What each model costs, as you said.
    Prices,
    /// Say what a model costs, in USD per million tokens, as your provider
    /// lists it. Director knows no prices itself. Costs, limits and budgets
    /// use it, also for what the model already used. A model on your own
    /// computer costs 0.
    Price {
        /// `preset/model`, as you pass it to --model.
        model: String,
        #[arg(long = "in", value_name = "USD", required_unless_present = "remove")]
        input: Option<f64>,
        #[arg(long = "out", value_name = "USD", required_unless_present = "remove")]
        output: Option<f64>,
        /// Input read from the provider's cache. Defaults to --in.
        #[arg(long, value_name = "USD")]
        cached: Option<f64>,
        /// Forget the price.
        #[arg(long, conflicts_with_all = ["input", "output", "cached"])]
        remove: bool,
    },
    /// Probe the local inference servers and check which models fit this
    /// machine's RAM and GPU memory.
    Local,
    /// Agent CLI logins (existing subscriptions). Asked through each CLI's
    /// own status command; their tokens are never read.
    Logins,
}

#[derive(Subcommand)]
pub enum KeyAction {
    /// Read a key from the terminal (hidden) or stdin and store it.
    Set {
        preset: String,
        #[arg(long, default_value = "default")]
        account: String,
        /// Read the key from this environment variable instead.
        #[arg(long)]
        from_env: Option<String>,
    },
    Delete {
        preset: String,
        #[arg(long, default_value = "default")]
        account: String,
    },
}

fn home() -> Result<PathBuf> {
    director_core::home::director_home().context("no home directory; set DIRECTOR_HOME")
}

fn preset(id: &str) -> Result<&'static Preset> {
    presets::find(id)
        .with_context(|| format!("unknown provider preset `{id}` (director providers)"))
}

/// `preset` or `account@preset`.
fn target(t: &str) -> Result<(&'static Preset, Option<&str>)> {
    match t.split_once('@') {
        Some((a, p)) => Ok((preset(p)?, Some(a))),
        None => Ok((preset(t)?, None)),
    }
}

fn load_prices() -> Result<Prices> {
    Prices::load(&home()?).map_err(anyhow::Error::msg)
}

fn show_prices(prices: &Prices, json_out: bool) -> Result<()> {
    if json_out {
        println!("{}", serde_json::to_string_pretty(prices)?);
        return Ok(());
    }
    if prices.iter().next().is_none() {
        println!("No prices set. Example: director providers price openai/<model> --in 1 --out 4");
    }
    for (m, p) in prices.iter() {
        println!(
            "{m:<40} ${} in, ${} out, ${} cached, per million tokens",
            p.input_per_mtok,
            p.output_per_mtok,
            p.cached_input_per_mtok.unwrap_or(p.input_per_mtok)
        );
    }
    Ok(())
}

fn edit(f: impl FnOnce(&mut Accounts) -> Result<()>) -> Result<()> {
    let h = home()?;
    let mut a = Accounts::load(&h).map_err(anyhow::Error::msg)?;
    f(&mut a)?;
    a.save(&h).map_err(anyhow::Error::msg)
}

/// Where the key for `preset` would come from, never the key itself.
fn key_source(p: &Preset, accounts: &Accounts, store: &dyn KeyStore) -> String {
    director_providers::accounts::key_source(p, accounts, store)
}

fn read_key(from_env: Option<&str>) -> Result<String> {
    let key = if let Some(var) = from_env {
        std::env::var(var).with_context(|| format!("{var} is not set"))?
    } else if std::io::stdin().is_terminal() {
        rpassword::prompt_password("API key (hidden): ")?
    } else {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        line
    };
    let key = key.trim().to_owned();
    if key.is_empty() {
        bail!("no key given");
    }
    if key.chars().any(char::is_control) || key.len() > 4096 {
        bail!("that does not look like an API key");
    }
    Ok(key)
}

/// Key and base URL for a `preset` / `account@preset` target.
fn credentials(
    p: &'static Preset,
    account: Option<&str>,
    base_url: Option<&str>,
) -> Result<(Option<String>, String)> {
    let accounts = Accounts::load(&home()?).map_err(anyhow::Error::msg)?;
    let store = keys::default_store();
    // Resolution needs a model; any name works for finding the key.
    let r = match account {
        Some(a) => format!("{a}@{}/probe", p.id),
        None => format!("{}/probe", p.id),
    };
    let resolved = director_providers::accounts::resolve(&r, base_url, &accounts, store.as_ref())?;
    Ok((resolved.key.map(|(k, _)| k), resolved.base_url))
}

fn gib(b: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let g = b as f64 / f64::from(1u32 << 30);
    format!("{g:.1} GiB")
}

fn fit_row(m: &ModelInfo, preset: &str, hw: &Hardware) -> (Fit, String) {
    match hardware::needed_bytes(m, preset) {
        Some((b, guessed)) => (
            hardware::fit(hw, Some(b)),
            format!(
                "{}{}",
                gib(b),
                if guessed { " (guessed 4-bit)" } else { "" }
            ),
        ),
        None => (Fit::Unknown, "-".into()),
    }
}

pub async fn run(args: ProvidersArgs) -> Result<()> {
    let json_out = args.json;
    match args.command.unwrap_or(ProvidersCommand::List) {
        ProvidersCommand::List => {
            let accounts = Accounts::load(&home()?).map_err(anyhow::Error::msg)?;
            let store = keys::default_store();
            let rows: Vec<_> = PRESETS
                .iter()
                .map(|p| (p, key_source(p, &accounts, store.as_ref())))
                .collect();
            if json_out {
                let v: Vec<_> = rows
                    .iter()
                    .map(|(p, key)| {
                        json!({"id": p.id, "label": p.label, "protocol": p.protocol,
                        "base_url": p.effective_base_url(), "local": !p.key_required, "key": key})
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&v)?);
                return Ok(());
            }
            println!("{:<18} {:<30} {:<12} KEY", "PRESET", "LABEL", "PROTOCOL");
            for (p, key) in rows {
                println!(
                    "{:<18} {:<30} {:<12} {key}",
                    p.id,
                    p.label,
                    format!("{:?}", p.protocol)
                );
            }
            println!(
                "\nUse as --model [account@]<preset>/<model>, e.g. --model openrouter/qwen/qwen3-coder.\n\
                 Keys: `director providers key set <preset>` stores one in {}.",
                store.describe()
            );
        }
        ProvidersCommand::Accounts => {
            let accounts = Accounts::load(&home()?).map_err(anyhow::Error::msg)?;
            let store = keys::default_store();
            if json_out {
                let v: Vec<_> = accounts
                    .list
                    .iter()
                    .map(|a| {
                        let has_key = store
                            .get(&entry_name(&a.preset, &a.name))
                            .ok()
                            .flatten()
                            .is_some();
                        json!({"account": a, "has_key": has_key})
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&v)?);
                return Ok(());
            }
            if accounts.list.is_empty() {
                println!(
                    "no accounts yet; add one with `director providers add <preset> --account <name>`"
                );
                return Ok(());
            }
            println!(
                "{:<14} {:<16} {:<8} {:<8} DEFAULT MODEL / BASE URL",
                "PRESET", "ACCOUNT", "KEY", "STATE"
            );
            for a in &accounts.list {
                let has_key = store
                    .get(&entry_name(&a.preset, &a.name))
                    .ok()
                    .flatten()
                    .is_some();
                println!(
                    "{:<14} {:<16} {:<8} {:<8} {} {}",
                    a.preset,
                    a.name,
                    if has_key { "stored" } else { "-" },
                    if a.paused { "paused" } else { "active" },
                    a.default_model.as_deref().unwrap_or("-"),
                    a.base_url.as_deref().unwrap_or("")
                );
            }
        }
        ProvidersCommand::Add {
            preset: p,
            account,
            base_url,
            default_model,
        } => {
            edit(|a| {
                a.upsert(Account {
                    name: account.clone(),
                    preset: p.clone(),
                    base_url,
                    default_model,
                    paused: false,
                })
                .map_err(anyhow::Error::msg)
            })?;
            println!("account {account}@{} saved", preset(&p)?.id);
            if preset(&p)?.key_required {
                println!("store its key with `director providers key set {p} --account {account}`");
            }
        }
        ProvidersCommand::Remove { preset: p, account } => {
            let id = preset(&p)?.id;
            edit(|a| {
                if !a.remove(id, &account) {
                    bail!("no account `{account}` for {id}");
                }
                Ok(())
            })?;
            keys::default_store()
                .delete(&entry_name(id, &account))
                .map_err(anyhow::Error::msg)?;
            println!("removed {account}@{id} and its key");
        }
        ProvidersCommand::Pause { preset: p, account } => set_paused(&p, &account, true)?,
        ProvidersCommand::Resume { preset: p, account } => set_paused(&p, &account, false)?,
        ProvidersCommand::Move {
            preset: p,
            account,
            to,
        } => {
            let id = preset(&p)?.id;
            edit(|a| a.reorder(id, &account, to).map_err(anyhow::Error::msg))?;
            println!("{account}@{id} is now number {to} for {id}");
        }
        ProvidersCommand::Key { action } => match action {
            KeyAction::Set {
                preset: p,
                account,
                from_env,
            } => {
                let pr = preset(&p)?;
                let key = read_key(from_env.as_deref())?;
                // The account must exist for the key to be found by order.
                edit(|a| {
                    if a.get(pr.id, &account).is_none() {
                        a.upsert(Account {
                            name: account.clone(),
                            preset: pr.id.to_owned(),
                            base_url: None,
                            default_model: None,
                            paused: false,
                        })
                        .map_err(anyhow::Error::msg)?;
                    }
                    Ok(())
                })?;
                let store = keys::default_store();
                store
                    .set(&entry_name(pr.id, &account), &key)
                    .map_err(anyhow::Error::msg)?;
                println!("key for {account}@{} stored in {}", pr.id, store.describe());
            }
            KeyAction::Delete { preset: p, account } => {
                let pr = preset(&p)?;
                keys::default_store()
                    .delete(&entry_name(pr.id, &account))
                    .map_err(anyhow::Error::msg)?;
                println!("key for {account}@{} deleted", pr.id);
            }
        },
        ProvidersCommand::Test {
            target: t,
            base_url,
        } => {
            let (p, account) = target(&t)?;
            let (key, url) = credentials(p, account, base_url.as_deref())?;
            let h = discover::health(p, &url, key.as_deref(), Duration::from_secs(15)).await;
            if json_out {
                println!("{}", serde_json::to_string_pretty(&h)?);
            } else if h.ok {
                println!(
                    "{t}: ok, {} model(s), {} ms ({url})",
                    h.models, h.latency_ms
                );
            } else {
                println!(
                    "{t}: failed after {} ms: {}",
                    h.latency_ms,
                    h.error.as_deref().unwrap_or("?")
                );
            }
            if !h.ok {
                std::process::exit(1);
            }
        }
        ProvidersCommand::Models {
            target: t,
            base_url,
        } => {
            let (p, account) = target(&t)?;
            let (key, url) = credentials(p, account, base_url.as_deref())?;
            let models =
                discover::list_models(p, &url, key.as_deref(), Duration::from_secs(20)).await?;
            // Fit only matters for models this machine runs itself.
            let hw = if p.key_required {
                None
            } else {
                Some(hardware::detect().await)
            };
            if json_out {
                let v: Vec<_> = models
                    .iter()
                    .map(|m| {
                        let fit = hw.as_ref().map(|hw| fit_row(m, p.id, hw).0);
                        json!({"model": m, "fit": fit})
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&v)?);
                return Ok(());
            }
            for m in &models {
                match &hw {
                    Some(hw) => {
                        let (fit, need) = fit_row(m, p.id, hw);
                        println!("{}/{:<44} {:<24} {}", p.id, m.id, need, fit.describe());
                    }
                    None => println!("{}/{}", p.id, m.id),
                }
            }
            if models.is_empty() {
                println!("{t} lists no models");
            }
        }
        ProvidersCommand::Local => local(json_out).await?,
        ProvidersCommand::Prices => show_prices(&load_prices()?, json_out)?,
        ProvidersCommand::Price {
            model,
            input,
            output,
            cached,
            remove,
        } => {
            let mut prices = load_prices()?;
            if remove {
                if !prices.remove(&model).map_err(anyhow::Error::msg)? {
                    bail!("{model} has no price");
                }
            } else {
                let (Some(input_per_mtok), Some(output_per_mtok)) = (input, output) else {
                    bail!("give both --in and --out");
                };
                let p = director_contracts::Pricing {
                    input_per_mtok,
                    output_per_mtok,
                    cached_input_per_mtok: cached,
                };
                prices.set(&model, p).map_err(anyhow::Error::msg)?;
            }
            prices.save(&home()?).map_err(anyhow::Error::msg)?;
            show_prices(&prices, json_out)?;
        }
        ProvidersCommand::Logins => {
            let mut rows = Vec::new();
            for (id, _) in director_agents::login::STATUS_COMMANDS {
                let Some(spec) = director_agents::find(id) else {
                    continue;
                };
                rows.push((spec, director_agents::login::status(spec).await));
            }
            if json_out {
                let v: Vec<_> = rows
                    .iter()
                    .map(|(s, l)| json!({"agent": s.id, "name": s.name, "login": l}))
                    .collect();
                println!("{}", serde_json::to_string_pretty(&v)?);
                return Ok(());
            }
            for (s, l) in rows {
                println!("{:<14} {}", s.name, l.describe());
            }
            println!(
                "\nA subscription is used through its own CLI: `director run --agent <id>`.\n\
                 It does not give API access, and Director never reads the CLI's tokens."
            );
        }
    }
    Ok(())
}

fn set_paused(preset_id: &str, account: &str, paused: bool) -> Result<()> {
    let id = preset(preset_id)?.id;
    edit(|a| {
        let acct = a
            .get_mut(id, account)
            .with_context(|| format!("no account `{account}` for {id}"))?;
        acct.paused = paused;
        Ok(())
    })?;
    println!(
        "{account}@{id} {}",
        if paused { "paused" } else { "resumed" }
    );
    Ok(())
}

async fn local(json_out: bool) -> Result<()> {
    let hw = hardware::detect().await;
    let mut servers = Vec::new();
    for p in PRESETS
        .iter()
        .filter(|p| !p.key_required && p.id != "openai-compatible")
    {
        let url = p.effective_base_url();
        let models = discover::list_models(p, &url, None, Duration::from_secs(2)).await;
        servers.push((p, url, models));
    }
    if json_out {
        let v: Vec<_> = servers
            .iter()
            .map(|(p, url, m)| match m {
                Ok(models) => json!({"preset": p.id, "base_url": url, "running": true,
                    "models": models.iter().map(|m| json!({"model": m, "fit": fit_row(m, p.id, &hw).0})).collect::<Vec<_>>()}),
                Err(_) => json!({"preset": p.id, "base_url": url, "running": false}),
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({"hardware": hw, "servers": v}))?
        );
        return Ok(());
    }
    let vram = hw.gpus.iter().map(|g| g.vram_bytes).max();
    println!(
        "this machine: {} RAM{}{}",
        gib(hw.ram_bytes),
        vram.map_or(String::new(), |v| format!(", {} GPU memory", gib(v))),
        if hw.unified_memory { " (unified)" } else { "" }
    );
    for (p, url, models) in servers {
        match models {
            Ok(models) => {
                println!("\n{} at {url}: {} model(s)", p.label, models.len());
                for m in &models {
                    let (fit, need) = fit_row(m, p.id, &hw);
                    println!("  {}/{:<42} {:<24} {}", p.id, m.id, need, fit.describe());
                }
            }
            Err(_) => println!("\n{} at {url}: not running", p.label),
        }
    }
    Ok(())
}
