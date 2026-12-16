//! `director machine`: machines in the user's own cloud account (spec §67
//! to §69, §149). What providers offer and charge, creating one at a price
//! the user accepted, what each has cost, and deleting it.

use std::path::Path;

use anyhow::{Context, Result, bail};
use chrono::Utc;
use clap::{Args, Subcommand, ValueEnum};
use director_cloud::{
    catalog::{CATALOG, Support, Use},
    host::Hosts,
    provision::{Account, Keys, Machine, Machines, Offer, Provider},
};
use director_providers::keys::default_store;
use serde::Serialize;
use serde_json::json;

/// Names and messages come from a provider.
macro_rules! say {
    ($($t:tt)*) => {
        println!("{}", director_core::skill_assist::printable(&format!($($t)*), true))
    };
}

/// Sends provider calls to a stand-in on this machine, for tests. Any other
/// address is refused, since it would receive the token.
const API_ENV: &str = "DIRECTOR_COMPUTE_API";

#[derive(Args)]
pub struct MachineArgs {
    #[command(subcommand)]
    pub command: MachineCommand,
    #[arg(long, global = true)]
    pub json: bool,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum ProviderArg {
    /// API token in HCLOUD_TOKEN.
    Hetzner,
    /// API token in DIGITALOCEAN_TOKEN.
    Digitalocean,
}

impl From<ProviderArg> for Provider {
    fn from(p: ProviderArg) -> Self {
        match p {
            ProviderArg::Hetzner => Self::Hetzner,
            ProviderArg::Digitalocean => Self::DigitalOcean,
        }
    }
}

#[derive(Subcommand)]
pub enum MachineCommand {
    /// Providers to run or store a project with: their official pages, what
    /// those said when last read, and what to check before signing up.
    Catalog,
    /// Keep a provider's API token, from its environment variable, in the
    /// OS keychain. It stays on this device.
    Connect { provider: ProviderArg },
    /// Forget a provider's saved API token.
    Disconnect { provider: ProviderArg },
    /// Sizes the provider has now, with prices, cheapest first.
    Sizes {
        provider: ProviderArg,
        #[arg(long)]
        region: Option<String>,
        /// At least this much memory.
        #[arg(long, default_value_t = 0)]
        min_memory_gb: u64,
        /// `x86_64` or `aarch64`.
        #[arg(long)]
        arch: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Create a machine and connect it as a host. It costs money until you
    /// delete it.
    Create {
        /// What to call it here: lowercase letters, digits and -.
        name: String,
        #[arg(long)]
        provider: ProviderArg,
        #[arg(long)]
        size: String,
        #[arg(long)]
        region: String,
        /// The most it may cost a month, in the provider's currency.
        /// Without it you are shown the price and asked.
        #[arg(long)]
        accept_monthly: Option<f64>,
    },
    /// Machines Director created, what they are doing and have cost.
    List {
        /// Deleted ones too.
        #[arg(long)]
        all: bool,
    },
    /// Delete a machine and its disk. This ends its charges and cannot be
    /// undone; Catch Up first if its work is not in the cloud.
    Delete {
        name: String,
        #[arg(long)]
        yes: bool,
        /// Delete it even though a project still runs there.
        #[arg(long)]
        force: bool,
    },
}

fn print_json(v: &impl Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

fn entry(p: Provider) -> String {
    format!("compute:{}", p.token_env())
}

fn account(p: Provider) -> Result<Account> {
    let env = p.token_env();
    let token = match std::env::var(env) {
        Ok(t) if !t.trim().is_empty() => t,
        _ => default_store()
            .get(&entry(p))
            .map_err(|e| anyhow::anyhow!("keychain: {e}"))?
            .with_context(|| {
                format!("set {env} to an API token, or save one with `director machine connect`")
            })?,
    };
    Ok(match std::env::var(API_ENV) {
        Ok(base) => Account::local(p, &token, &base)?,
        Err(_) => Account::new(p, &token)?,
    })
}

/// Asks on the terminal; without one the answer is no.
pub(crate) fn confirm(question: &str) -> bool {
    use std::io::{BufRead, IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        return false;
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).is_ok() && matches!(line.trim(), "y" | "Y" | "yes")
}

pub async fn run(args: MachineArgs) -> Result<()> {
    let json = args.json;
    let home = director_core::home::director_home()
        .context("no home directory for Director; set DIRECTOR_HOME")?;
    match args.command {
        MachineCommand::Catalog => catalog(json),
        MachineCommand::Connect { provider } => {
            let p = Provider::from(provider);
            let token = std::env::var(p.token_env())
                .with_context(|| format!("set {} to the token to save", p.token_env()))?;
            // A token that does not work is not worth keeping.
            let offers = account(p)?.offers().await?.len();
            default_store()
                .set(&entry(p), token.trim())
                .map_err(|e| anyhow::anyhow!("keychain: {e}"))?;
            if json {
                return print_json(&json!({ "connected": p, "offers": offers }));
            }
            say!("{p} works ({offers} sizes and places) and its token is in the keychain.");
            Ok(())
        }
        MachineCommand::Disconnect { provider } => {
            let p = Provider::from(provider);
            default_store()
                .delete(&entry(p))
                .map_err(|e| anyhow::anyhow!("keychain: {e}"))?;
            if json {
                return print_json(&json!({ "disconnected": p }));
            }
            say!("Forgotten. Machines at {p} are still there and still cost money.");
            Ok(())
        }
        MachineCommand::Sizes {
            provider,
            region,
            min_memory_gb,
            arch,
            limit,
        } => {
            let mut offers = account(provider.into())?.offers().await?;
            offers.retain(|o| {
                region.as_ref().is_none_or(|r| *r == o.region)
                    && arch.as_ref().is_none_or(|a| *a == o.arch)
                    && o.memory_mb >= min_memory_gb * 1024
            });
            let total = offers.len();
            offers.truncate(limit);
            if json {
                return print_json(&offers);
            }
            for o in &offers {
                say!("{}", describe(o));
            }
            say!(
                "{} of {total}. Prices are the provider's, now; taxes, extra traffic, backups \
                 and volumes can add to them.",
                offers.len()
            );
            Ok(())
        }
        MachineCommand::Create {
            name,
            provider,
            size,
            region,
            accept_monthly,
        } => {
            create(
                &home,
                &name,
                provider.into(),
                &size,
                &region,
                accept_monthly,
                json,
            )
            .await
        }
        MachineCommand::List { all } => list(&home, all, json).await,
        MachineCommand::Delete { name, yes, force } => delete(&home, &name, yes, force, json).await,
    }
}

fn describe(o: &Offer) -> String {
    format!(
        "{:<20} {:<8} {:>2} cpu {:>6} MB {:>5} GB {:<8} {}",
        o.size, o.region, o.cpus, o.memory_mb, o.disk_gb, o.arch, o.price
    )
}

fn catalog(json: bool) -> Result<()> {
    if json {
        return print_json(&CATALOG);
    }
    for e in CATALOG {
        let uses: Vec<&str> = e
            .uses
            .iter()
            .map(|u| match u {
                Use::Compute => "compute",
                Use::Storage => "storage",
            })
            .collect();
        say!("{} ({})", e.name, uses.join(", "));
        say!("  {}", e.url);
        if !e.page_said.is_empty() {
            say!("  Its page said on {}: {}", e.read_on, e.page_said);
        }
        say!("  Check: {}", e.check);
        say!(
            "  With Director: {}",
            match e.support {
                Support::Provisioned => "`director machine create`",
                Support::OverSsh => "create the machine there, then `director host add ... ssh`",
                Support::S3 => "`director cloud connect s3`",
            }
        );
    }
    say!(
        "Offers change and depend on you and your country. The linked page is what counts, not \
         this list."
    );
    Ok(())
}

async fn create(
    home: &Path,
    name: &str,
    provider: Provider,
    size: &str,
    region: &str,
    accept_monthly: Option<f64>,
    json: bool,
) -> Result<()> {
    let keys = Keys::of(home, name)?;
    let mut all = Machines::load(home)?;
    if all.live(name).is_some() {
        bail!("there is a machine called {name} already");
    }
    let mut hosts = Hosts::load(home)?;
    if hosts.get(name).is_ok() {
        bail!("there is a host called {name} already");
    }
    let account = account(provider)?;
    let offer = account
        .offers()
        .await?
        .into_iter()
        .find(|o| o.size == size && o.region == region)
        .with_context(|| {
            format!("{provider} has no {size} in {region} now; see `director machine sizes`")
        })?;
    match accept_monthly {
        Some(max) if offer.price.monthly > max => bail!(
            "{size} in {region} costs {}, more than the {max} you accept; nothing was created",
            offer.price
        ),
        Some(_) => {}
        None => {
            let q = format!(
                "{}\nIt is charged to your {provider} account until you delete it, also while it \
                 is switched off. Create it?",
                describe(&offer)
            );
            if !confirm(&q) {
                bail!(
                    "nothing was created. It costs {}; accept that with --accept-monthly {:.2}",
                    offer.price,
                    (offer.price.monthly * 100.0).ceil() / 100.0
                );
            }
        }
    }
    keys.generate()?;
    let user_data = keys.user_data()?;
    let label = format!(
        "director-{}-{}",
        clip(name),
        &director_cloud::new_id()?[..8]
    );
    // Saved before it is asked for, so it can be found and deleted even if
    // this stops half-way.
    all.machines.push(Machine {
        name: name.to_owned(),
        offer,
        label: label.clone(),
        id: None,
        address: None,
        requested_at: Utc::now(),
        deleted_at: None,
    });
    all.save(home)?;
    let machine = all.live(name).context("just added")?.clone();
    let id = match account.create(&machine, &user_data).await {
        Ok(id) => id,
        Err(e @ director_cloud::provision::ProvisionError::Unknown { .. }) => return Err(e.into()),
        Err(e) => {
            // Refused for certain: there is nothing to keep track of.
            all.machines.retain(|m| m.label != label);
            all.save(home)?;
            keys.remove()?;
            return Err(e.into());
        }
    };
    if let Some(m) = all.live(name) {
        m.id = Some(id);
    }
    all.save(home)?;
    if !json {
        say!("{provider} is creating {name}. Waiting for it to start.");
    }
    let ready = async {
        let address = wait_for_address(&account, &label).await?;
        if let Some(m) = all.live(name) {
            m.address = Some(address.clone());
        }
        all.save(home)?;
        let host = keys.finish(name, &address).await?;
        let probe = host.probe().await?;
        hosts.put(host);
        hosts.save(home)?;
        anyhow::Ok((address, probe))
    };
    let (address, probe) = ready.await.map_err(|e| {
        anyhow::anyhow!(
            "{name} was created but is not ready: {e:#}. It costs money as it is: try `director \
             machine list`, or remove it with `director machine delete {name}`"
        )
    })?;
    if json {
        return print_json(&json!({
            "name": name, "address": address, "price": machine.offer.price, "probe": probe,
        }));
    }
    say!(
        "{name} is ready at {address}: {} processor(s), {} MB memory.",
        probe.cpus,
        probe.memory_mb
    );
    say!("It costs {} until you delete it.", machine.offer.price);
    say!("Put a project on it with `director host deploy {name}`.");
    Ok(())
}

/// Part of a name that leaves room for the rest of a label.
fn clip(name: &str) -> &str {
    name[..name.len().min(20)].trim_end_matches('-')
}

async fn wait_for_address(account: &Account, label: &str) -> Result<String> {
    for _ in 0..120 {
        if let Some(s) = account.find(label).await?
            && s.status == "running"
            && let Some(a) = s.address
        {
            return Ok(a);
        }
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    }
    bail!("it has not started after ten minutes")
}

async fn list(home: &Path, all: bool, json: bool) -> Result<()> {
    let records = Machines::load(home)?;
    let now = Utc::now();
    let mut rows = Vec::new();
    for m in &records.machines {
        if m.deleted_at.is_some() && !all {
            continue;
        }
        let state = if m.deleted_at.is_some() {
            "deleted".to_owned()
        } else {
            match account(m.offer.provider) {
                Err(e) => format!("unknown ({e})"),
                Ok(a) => match a.find(&m.label).await {
                    Ok(Some(s)) => s.status,
                    Ok(None) => "not found at the provider".to_owned(),
                    Err(e) => format!("unknown ({e})"),
                },
            }
        };
        rows.push((m, state, m.estimated_cost(now)));
    }
    if json {
        return print_json(
            &rows
                .iter()
                .map(|(m, state, cost)| {
                    json!({
                        "name": m.name, "provider": m.offer.provider, "size": m.offer.size,
                        "region": m.offer.region, "address": m.address, "state": state,
                        "requested_at": m.requested_at, "deleted_at": m.deleted_at,
                        "price": m.offer.price, "estimated_cost": cost,
                    })
                })
                .collect::<Vec<_>>(),
        );
    }
    if rows.is_empty() {
        say!("No machines.");
        return Ok(());
    }
    for (m, state, cost) in &rows {
        say!(
            "{:<16} {} {} in {}: {state}; about {cost:.2} {} so far ({})",
            m.name,
            m.offer.provider,
            m.offer.size,
            m.offer.region,
            m.offer.price.currency,
            m.offer.price
        );
    }
    say!(
        "Costs are estimates from the hourly price. Your provider's bill counts, and a machine \
         that is switched off is still charged."
    );
    Ok(())
}

/// Projects whose runtime is on this host, by their state folders.
fn projects_on(home: &Path, host: &str) -> Vec<String> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(home.join("projects"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let on = std::fs::read(e.path().join("cloud").join("hosts.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        if on.iter().any(|d| d["host"] == host) {
            out.push(e.file_name().to_string_lossy().into_owned());
        }
    }
    out
}

async fn delete(home: &Path, name: &str, yes: bool, force: bool, json: bool) -> Result<()> {
    let mut all = Machines::load(home)?;
    let m = all
        .live(name)
        .with_context(|| format!("no machine {name}; see `director machine list`"))?
        .clone();
    let projects = projects_on(home, name);
    if !projects.is_empty() && !force {
        bail!(
            "a project still runs on {name} ({}). Run `director host undeploy {name}` in it, \
             which also revokes the machine's relay token, or pass --force",
            projects.join(", ")
        );
    }
    if !yes
        && !confirm(&format!(
            "Delete {name} and its disk at {}? This cannot be undone.",
            m.offer.provider
        ))
    {
        bail!("nothing was deleted (pass --yes to delete without being asked)");
    }
    account(m.offer.provider)?.delete(&m).await?;
    let now = Utc::now();
    if let Some(r) = all.live(name) {
        r.deleted_at = Some(now);
    }
    all.save(home)?;
    let mut hosts = Hosts::load(home)?;
    hosts.remove(name);
    hosts.save(home)?;
    Keys::of(home, name)?.remove()?;
    let mut ended = m.clone();
    ended.deleted_at = Some(now);
    let cost = ended.estimated_cost(now);
    if json {
        return print_json(&json!({ "deleted": name, "estimated_cost": cost,
            "currency": m.offer.price.currency }));
    }
    say!(
        "{name} is deleted; {} no longer lists it. It cost about {cost:.2} {}.",
        m.offer.provider,
        m.offer.price.currency
    );
    Ok(())
}
