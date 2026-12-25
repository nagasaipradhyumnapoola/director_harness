//! `director cloud`, `director relay` and `director runtime` (spec Part X):
//! connect user-owned storage, Push to Cloud and Catch Up by hand, queue
//! work for remote compute, pair devices, serve a relay, and run the
//! headless runtime.
//!
//! Sync is manual unless the user chooses otherwise (spec §72): until then
//! nothing here, and nothing in `director run`, uploads on its own. With an
//! interval, the desktop app or `director serve` pushes while it runs; after
//! verified work, the run that did it does (`verified_sync.rs`).
//! Secrets never go in the project's files: storage
//! credentials and device tokens come from the environment or the OS
//! keychain, and the cloud settings file holds only where storage is.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand, ValueEnum};
use director_cloud::{
    Budget, Cloud, CloudError, Credentials, FolderStore, Invite, Job, ObjectStore, Pairing,
    PushReport, Put, Relay, RelayStore, Runtime, RuntimeConfig, S3Config, S3Store, new_id, relay,
};
use director_contracts::{
    Pricing,
    managed::{self, Ability},
};
use director_core::{
    identity,
    spending::Prices,
    versions::{self, Options},
};
use director_providers::keys::{KeyStore, default_store};
use director_vcs::{CheckpointKind, MergeOutcome, ObjectId, Strategy, Vcs};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{live_cmd, verified_sync};

/// Names, summaries and job text can come from another device, so control
/// characters and bidi overrides are neutralised before printing.
macro_rules! say {
    ($($t:tt)*) => {
        println!("{}", director_core::skill_assist::printable(&format!($($t)*), true))
    };
}

const RELAY_TOKEN_ENV: &str = "DIRECTOR_RELAY_TOKEN";
const RELAY_ADMIN_ENV: &str = "DIRECTOR_RELAY_ADMIN";
const S3_ACCESS_ENV: &str = "DIRECTOR_S3_ACCESS_KEY_ID";
const S3_SECRET_ENV: &str = "DIRECTOR_S3_SECRET_ACCESS_KEY";

#[derive(Args)]
pub struct CloudArgs {
    #[command(subcommand)]
    pub command: CloudCommand,
    #[arg(long, default_value = ".", global = true)]
    pub repo: PathBuf,
    #[arg(long, global = true)]
    pub state_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    pub json: bool,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum StrategyArg {
    /// Merge line by line; conflicting lines are marked for you, never
    /// overwritten.
    Manual,
    Ours,
    Theirs,
}

#[derive(Subcommand)]
pub enum CloudCommand {
    /// Connect this project to storage you own. Credentials come from the
    /// environment (DIRECTOR_S3_ACCESS_KEY_ID / DIRECTOR_S3_SECRET_ACCESS_KEY,
    /// DIRECTOR_RELAY_TOKEN) and, with --save, go to the OS keychain.
    Connect {
        #[command(subcommand)]
        to: Target,
        /// Names this device in what it writes.
        #[arg(long)]
        device: Option<String>,
        /// Keep the credentials in the OS keychain for later commands.
        #[arg(long)]
        save: bool,
    },
    /// Where this project syncs, what the cloud holds, and the runtimes.
    Status,
    /// Push to Cloud: checkpoint the project and make it the cloud version.
    Push {
        /// Upload this secret-looking file anyway (repeatable). A path allows
        /// the file as it is now; `path@content`, as a refused push prints it,
        /// allows what an earlier version held.
        #[arg(long = "allow-secret")]
        allow_secrets: Vec<String>,
        /// Upload the project as it is now, without the versions since the
        /// cloud's. They stay on this device, on a branch of their own. Use
        /// it when one of them holds a secret.
        #[arg(long, conflicts_with = "dry_run")]
        without_history: bool,
        /// Show what would be uploaded, upload nothing.
        #[arg(long)]
        dry_run: bool,
        /// Push the last version that verified, not what changed since. When
        /// the project syncs after agent work, the last version a run left.
        #[arg(long, conflicts_with = "without_history")]
        verified: bool,
        /// Push only when the changes since the cloud's version are
        /// significant, as `cloud sync changes` set; otherwise say why not.
        #[arg(long, conflicts_with_all = ["verified", "without_history", "dry_run"])]
        significant: bool,
        #[arg(long, short, default_value = "Push to Cloud")]
        message: String,
    },
    /// Catch Up: bring the cloud version's files, memory, tasks and
    /// conversations into this folder. Local work is checkpointed first.
    CatchUp {
        #[arg(long, value_enum, default_value = "manual")]
        strategy: StrategyArg,
    },
    /// Choose when this project is pushed: only by hand, also every so many
    /// minutes while the desktop app or `director serve` runs, or also
    /// whenever work verifies.
    Sync {
        #[command(subcommand)]
        when: SyncWhen,
    },
    /// Choose whether queuing work for remote compute pushes this copy's
    /// work first. Manual sync never uploads unasked, so the default asks.
    Handoff {
        #[arg(value_enum)]
        when: HandoffWhen,
    },
    /// Print a code another of your devices joins this project with. It
    /// holds the project key: show it only on a device you own.
    Invite,
    /// Join a project from an invite code or a relay pairing link, into
    /// --repo (an empty or new folder).
    Join {
        /// `-` reads it from standard input, which keeps the project key
        /// out of the process list and the shell history.
        code: String,
        #[arg(long)]
        device: Option<String>,
        /// Keep a pairing link's device token out of the keychain; set
        /// DIRECTOR_RELAY_TOKEN instead.
        #[arg(long)]
        no_save: bool,
    },
    /// Make a relay device token for a phone or another machine and print
    /// its pairing link. Needs the relay's admin token in
    /// DIRECTOR_RELAY_ADMIN.
    Pair {
        device: String,
        /// Let the phone reach this computer while Director runs here: its
        /// terminals, chats, changes and files. Whoever has the link can
        /// then run commands on this computer.
        #[arg(long)]
        live: bool,
    },
    /// Hold this computer's connection for the phones paired with
    /// `pair --live`. Director does this by itself while it runs.
    Live {
        /// End a phone's live connection for good, and keep the rest of
        /// its pairing. Needs nothing from the relay.
        #[arg(long, value_name = "DEVICE")]
        remove: Option<String>,
        /// End when standard input is closed.
        #[arg(long, hide = true, conflicts_with = "remove")]
        attached: bool,
    },
    /// Revoke a relay device, such as a lost phone: its token stops working
    /// at once. Needs DIRECTOR_RELAY_ADMIN. The device still knows the
    /// project key, which only a new cloud project changes.
    Unpair { device: String },
    /// Ask remote compute to run a task.
    Queue {
        #[arg(long, conflicts_with = "task_file")]
        task: Option<String>,
        #[arg(long)]
        task_file: Option<PathBuf>,
        /// A check that must pass (repeatable). The runtime runs only checks
        /// it was started with.
        #[arg(long = "check")]
        checks: Vec<String>,
        #[arg(long)]
        model: Option<String>,
        /// Push this copy's work first, so the runtime starts from it.
        #[arg(long)]
        push: bool,
        /// Queue it without pushing, even when `cloud handoff push` is set.
        #[arg(long, conflicts_with = "push")]
        as_is: bool,
    },
    /// Jobs in the cloud and their state.
    Jobs,
    /// One job, with its messages and result.
    Job { id: String },
    /// Send a message to a running job.
    Message { id: String, text: String },
    /// Give a webhook an address at this project's relay, or take it away.
    /// `director automations hook` does the rest.
    #[command(hide = true)]
    Hook {
        #[arg(long, conflicts_with = "remove")]
        add: Option<String>,
        #[arg(long)]
        remove: Option<String>,
    },
    /// The webhook calls waiting at the relay; --done removes ones read
    /// before.
    #[command(hide = true)]
    HookCalls {
        #[arg(long)]
        done: Vec<String>,
    },
    /// Show a notification on the paired phones that asked for them.
    Notify {
        #[arg(long, default_value = "Director")]
        title: String,
        /// A later one with the same tag takes its place.
        #[arg(long, default_value = "director")]
        tag: String,
        text: String,
    },
    /// Forget the cloud settings and this device's saved credentials. The
    /// cloud copy is left as it is.
    Disconnect,
}

#[derive(Subcommand)]
pub enum SyncWhen {
    /// Nothing is uploaded until you push.
    Manual,
    /// Push at this interval. Secret-looking files stop the push.
    Every {
        #[arg(value_parser = clap::value_parser!(u32).range(5..=10080))]
        minutes: u32,
    },
    /// Push each version that Director verified: a run that ended VERIFIED,
    /// or the Orchestrator's work that passed its checks in the project.
    /// What changed since is not sent. Secret-looking files stop the push.
    Verified,
    /// Push when an agent finishes: the version each run leaves, verified
    /// or not (one that was stopped is not sent), the Orchestrator's
    /// integrated work, and the project when an agent's terminal in the app
    /// ends. Secret-looking files stop the push.
    Done,
    /// Push once enough files differ from the cloud's version and none has
    /// changed for a while, checked while the desktop app or `director
    /// serve` runs. Secret-looking files stop the push.
    Changes {
        /// Files added, changed or removed since the cloud's version.
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u32).range(1..=100_000))]
        files: u32,
        /// Minutes without a change before it goes: an edit in progress
        /// is not sent half done.
        #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u32).range(1..=1440))]
        quiet_minutes: u32,
    },
}

/// Whether queuing work for remote compute pushes this copy first (spec
/// §72, "before authorized execution handoff").
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum HandoffWhen {
    /// Push this copy's work first, so the runtime starts from it.
    Push,
    /// Push only with `cloud queue --push`; otherwise say what the runtime
    /// works on.
    Ask,
}

/// What makes changes significant (spec §72).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Significant {
    files: u32,
    quiet_minutes: u32,
}

impl Default for Significant {
    fn default() -> Self {
        Self {
            files: 10,
            quiet_minutes: 2,
        }
    }
}

#[derive(Subcommand)]
pub enum Target {
    /// A folder: a disk, a NAS share (SMB/NFSv4) or a mounted volume. Not a
    /// Dropbox/OneDrive/iCloud/Syncthing folder: those do not keep
    /// conditional writes.
    Folder { path: PathBuf },
    /// S3-compatible storage: AWS S3, Cloudflare R2, Backblaze B2, MinIO.
    S3 {
        #[arg(long)]
        endpoint: String,
        #[arg(long)]
        bucket: String,
        #[arg(long, default_value = "auto")]
        region: String,
        #[arg(long)]
        path_style: bool,
    },
    /// A relay you run (`director relay serve`).
    Relay { url: String },
}

#[derive(Args)]
pub struct RelayArgs {
    #[command(subcommand)]
    pub command: RelayCommand,
}

#[derive(Subcommand)]
pub enum RelayCommand {
    /// Serve the relay: sealed storage for paired devices and the mobile
    /// web client. It sees ciphertext only. Put it behind https to reach it
    /// from other machines.
    Serve {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long, default_value = "127.0.0.1:8787")]
        bind: String,
    },
}

#[derive(Args)]
pub struct RuntimeArgs {
    #[command(subcommand)]
    pub command: RuntimeCommand,
}

#[derive(Subcommand)]
pub enum RuntimeCommand {
    /// Take jobs from the cloud and run them in this working copy, which
    /// must be joined to the project (`director cloud join`).
    Serve {
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// Names this runtime in leases and results.
        #[arg(long)]
        holder: Option<String>,
        /// The model jobs use, as `preset/model`.
        #[arg(long)]
        model: Option<String>,
        /// An OpenAI-compatible endpoint for that model.
        #[arg(long)]
        base_url: Option<String>,
        /// A check jobs may ask for, exactly as written (repeatable).
        #[arg(long = "allow-check")]
        allowed_checks: Vec<String>,
        /// Let a job choose its own model.
        #[arg(long)]
        allow_job_model: bool,
        /// Input price of that model, USD per million tokens, instead of the
        /// one set here with `director providers price`.
        #[arg(long, requires = "model", requires = "price_out")]
        price_in: Option<f64>,
        #[arg(long, requires = "model", requires = "price_in")]
        price_out: Option<f64>,
        #[arg(long, requires = "price_in")]
        price_cached: Option<f64>,
        #[arg(long)]
        max_jobs_per_day: Option<u32>,
        /// Take no more jobs once the models cost this much in a day. Needs
        /// the model's price.
        #[arg(long)]
        max_usd_per_day: Option<f64>,
        #[arg(long, default_value_t = 10)]
        poll_seconds: u64,
        /// Stop after this many minutes with nothing to do.
        #[arg(long)]
        idle_exit_minutes: Option<u64>,
        /// Run what is queued now, then stop.
        #[arg(long)]
        once: bool,
        #[arg(long, default_value_t = 120)]
        max_job_minutes: u64,
    },
}

/// Where a project's cloud storage is. No secrets.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Storage {
    Folder { path: PathBuf },
    S3(S3Config),
    Relay { url: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CloudConfig {
    storage: Storage,
    device: String,
    /// `manual`, `interval` with [`Self::every_minutes`], `verified`,
    /// `done`, or `changes` with [`Self::changes`] (spec §72).
    pub(crate) sync: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    every_minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    changes: Option<Significant>,
    /// Push before work is queued for remote compute.
    #[serde(default)]
    push_before_handoff: bool,
}

fn config_path(state: &Path) -> PathBuf {
    state.join("cloud").join("config.json")
}

pub(crate) fn load_config(state: &Path) -> Result<CloudConfig> {
    let p = config_path(state);
    let b = std::fs::read(&p).with_context(
        || "this project is not connected to a cloud; run `director cloud connect`",
    )?;
    serde_json::from_slice(&b).with_context(|| format!("reading {}", p.display()))
}

fn save_config(state: &Path, cfg: &CloudConfig) -> Result<()> {
    let p = config_path(state);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&p, serde_json::to_vec_pretty(cfg)?)?;
    Ok(())
}

/// Keychain entry names; the secrets themselves never reach a file.
fn entry(what: &str, project: &str) -> String {
    format!("cloud-{what}:{project}")
}

fn secret(keys: &dyn KeyStore, env: &str, what: &str, project: &str) -> Result<Option<String>> {
    if let Ok(v) = std::env::var(env)
        && !v.trim().is_empty()
    {
        return Ok(Some(v.trim().to_owned()));
    }
    keys.get(&entry(what, project))
        .map_err(|e| anyhow::anyhow!("keychain: {e}"))
}

fn need(v: Option<String>, env: &str) -> Result<String> {
    v.with_context(|| format!("set {env} (or connect again with --save)"))
}

/// A device name the relay and leases accept.
fn device_name(explicit: Option<String>) -> String {
    let raw = explicit
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_default();
    let mut s: String = raw
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    s = s.trim_matches('-').chars().take(40).collect();
    if s.is_empty() || s == "admin" {
        "device".to_owned()
    } else {
        s
    }
}

fn store_for(
    storage: &Storage,
    keys: &dyn KeyStore,
    project: &str,
) -> Result<Arc<dyn ObjectStore>> {
    Ok(match storage {
        Storage::Folder { path } => Arc::new(FolderStore::new(path.clone())?),
        Storage::S3(cfg) => {
            let creds = Credentials {
                access_key: need(
                    secret(keys, S3_ACCESS_ENV, "s3-access", project)?,
                    S3_ACCESS_ENV,
                )?,
                secret_key: need(
                    secret(keys, S3_SECRET_ENV, "s3-secret", project)?,
                    S3_SECRET_ENV,
                )?,
            };
            Arc::new(S3Store::new(cfg.clone(), creds)?)
        }
        Storage::Relay { url } => {
            let token = need(
                secret(keys, RELAY_TOKEN_ENV, "relay", project)?,
                RELAY_TOKEN_ENV,
            )?;
            Arc::new(RelayStore::new(url, &token)?)
        }
    })
}

pub(crate) struct Project {
    pub(crate) repo: PathBuf,
    pub(crate) state: PathBuf,
}

fn project(repo: &Path, state: Option<PathBuf>) -> Result<Project> {
    let repo = repo
        .canonicalize()
        .with_context(|| format!("repo {}", repo.display()))?;
    let state = crate::state_dir(&repo, state)?;
    Ok(Project { repo, state })
}

pub(crate) fn open_vcs(p: &Project) -> Result<Vcs> {
    versions::open(&p.state)?
        .context("no version history for this project yet; run `director versions init`")
}

pub(crate) fn open_cloud(p: &Project, vcs: &Vcs) -> Result<(Cloud, CloudConfig)> {
    let cfg = load_config(&p.state)?;
    let keys = default_store();
    let (project, _) = vcs.identity()?;
    let store = store_for(&cfg.storage, keys.as_ref(), &project)?;
    let cloud =
        Cloud::new(store, vcs, cfg.device.clone())?.remembering(p.state.join("cloud").join("seen"));
    Ok((cloud, cfg))
}

/// The project's relay, for webhooks.
fn hook_store(p: &Project, vcs: &Vcs) -> Result<(Arc<dyn ObjectStore>, String, String)> {
    let cfg = load_config(&p.state)?;
    let Storage::Relay { url } = &cfg.storage else {
        bail!("only a relay has an address other services can call");
    };
    let (project, _) = vcs.identity()?;
    let store = store_for(&cfg.storage, default_store().as_ref(), &project)?;
    Ok((store, project, url.clone()))
}

async fn hook(p: &Project, vcs: &Vcs, add: Option<String>, remove: Option<String>) -> Result<()> {
    let (store, project, url) = hook_store(p, vcs)?;
    if let Some(id) = add {
        store
            .put(&format!("p/{project}/hook/{id}"), b"1".to_vec(), Put::Any)
            .await?;
        return print_json(&json!({ "url": format!("{url}/v1/hook/{project}/{id}") }));
    }
    let id = remove.context("give --add or --remove")?;
    store.delete(&format!("p/{project}/hook/{id}")).await?;
    for k in store.list(&format!("p/{project}/hook-in/{id}/")).await? {
        store.delete(&k).await?;
    }
    print_json(&json!({ "removed": id }))
}

async fn hook_calls(p: &Project, vcs: &Vcs, done: &[String]) -> Result<()> {
    let (store, project, _) = hook_store(p, vcs)?;
    let at = format!("p/{project}/hook-in/");
    for k in done {
        store.delete(&format!("{at}{k}")).await?;
    }
    let mut calls = Vec::new();
    // The rest comes with the next look.
    for k in store.list(&at).await?.into_iter().take(20) {
        let Some((hook, _)) = k.strip_prefix(&at).and_then(|r| r.split_once('/')) else {
            continue;
        };
        let Some((b, _)) = store.get(&k).await? else {
            continue;
        };
        // One that cannot be read is passed on empty, to be dropped.
        let call = serde_json::from_slice::<serde_json::Value>(&b)
            .ok()
            .filter(|c| c["headers"].is_object() && c["body"].is_string())
            .unwrap_or_else(|| json!({ "headers": {}, "body": "" }));
        calls.push(json!({ "at": &k[at.len()..], "hook": hook, "call": call }));
    }
    print_json(&json!({ "calls": calls }))
}

fn print_json(v: &impl Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

pub async fn run(args: CloudArgs) -> Result<()> {
    let json = args.json;
    match args.command {
        CloudCommand::Join {
            code,
            device,
            no_save,
        } => join(&args.repo, args.state_dir, &code, device, no_save, json).await,
        CloudCommand::Connect { to, device, save } => {
            let p = project(&args.repo, args.state_dir)?;
            connect(&p, to, device, save, json).await
        }
        command => {
            let p = project(&args.repo, args.state_dir)?;
            let vcs = open_vcs(&p)?;
            if matches!(command, CloudCommand::Disconnect) {
                return disconnect(&p, &vcs, json);
            }
            if let CloudCommand::Sync { when } = command {
                return sync(&p, &when, json);
            }
            if let CloudCommand::Handoff { when } = command {
                return handoff(&p, when, json);
            }
            if let CloudCommand::Live { remove, attached } = command {
                return live(&p, &vcs, remove, attached, json).await;
            }
            if let CloudCommand::Hook { add, remove } = command {
                return hook(&p, &vcs, add, remove).await;
            }
            if let CloudCommand::HookCalls { done } = command {
                return hook_calls(&p, &vcs, &done).await;
            }
            let verified = matches!(
                &command,
                CloudCommand::Push {
                    verified: true,
                    dry_run: false,
                    ..
                }
            );
            let opened = open_cloud(&p, &vcs);
            let (cloud, cfg) = if verified {
                verified_sync::noted(&p.state, opened)?
            } else {
                opened?
            };
            match command {
                CloudCommand::Notify { title, tag, text } => {
                    let n = director_cloud::Notice {
                        title,
                        body: text,
                        tag,
                    };
                    let t = cloud.notify_phones(&n).await?;
                    if json {
                        return print_json(&t);
                    }
                    println!("{} phone(s) told.", t.sent);
                    for f in t.failed {
                        say!("{f}");
                    }
                    Ok(())
                }
                CloudCommand::Status => status(&p, &vcs, &cloud, &cfg, json).await,
                CloudCommand::Push {
                    allow_secrets,
                    without_history,
                    dry_run,
                    verified,
                    significant,
                    message,
                } => {
                    let o = PushOptions {
                        allow_secrets,
                        without_history,
                        dry_run,
                        verified,
                        significant,
                        message,
                    };
                    let r = push(&p, &vcs, &cloud, &o, json).await;
                    if o.verified && !dry_run {
                        verified_sync::noted(&p.state, r)
                    } else {
                        r
                    }
                }
                CloudCommand::CatchUp { strategy } => {
                    catch_up(&p, &vcs, &cloud, strategy, json).await
                }
                CloudCommand::Invite => invite(&vcs, &cfg, json),
                CloudCommand::Pair { device, live } => {
                    pair(&p, &vcs, &cfg, &device, live, json).await
                }
                CloudCommand::Unpair { device } => unpair(&p, &vcs, &cfg, &device, json).await,
                CloudCommand::Queue {
                    task,
                    task_file,
                    checks,
                    model,
                    push,
                    as_is,
                } => {
                    let first = (push || cfg.push_before_handoff) && !as_is;
                    let pushed = before_handoff(&p, &vcs, &cloud, first).await?;
                    queue(&cloud, task, task_file, checks, model, pushed, json).await
                }
                CloudCommand::Jobs => jobs(&cloud, json).await,
                CloudCommand::Job { id } => job(&cloud, &id, json).await,
                CloudCommand::Message { id, text } => {
                    let q = cloud.message(&id, &new_id()?, &text).await?;
                    if json {
                        print_json(&json!({ "job": id, "queued": q }))
                    } else {
                        say!("Message sent to job {id}.");
                        Ok(())
                    }
                }
                CloudCommand::Join { .. }
                | CloudCommand::Connect { .. }
                | CloudCommand::Sync { .. }
                | CloudCommand::Handoff { .. }
                | CloudCommand::Hook { .. }
                | CloudCommand::HookCalls { .. }
                | CloudCommand::Live { .. }
                | CloudCommand::Disconnect => {
                    unreachable!("handled above")
                }
            }
        }
    }
}

async fn connect(
    p: &Project,
    to: Target,
    device: Option<String>,
    save: bool,
    json: bool,
) -> Result<()> {
    let vcs = open_vcs(p)?;
    let (project, _) = vcs.identity()?;
    let keys = default_store();
    let storage = match to {
        Target::Folder { path } => {
            std::fs::create_dir_all(&path)?;
            Storage::Folder {
                path: path.canonicalize()?,
            }
        }
        Target::S3 {
            endpoint,
            bucket,
            region,
            path_style,
        } => {
            if save {
                for (env, what) in [(S3_ACCESS_ENV, "s3-access"), (S3_SECRET_ENV, "s3-secret")] {
                    let v = std::env::var(env).with_context(|| format!("set {env} to save it"))?;
                    keys.set(&entry(what, &project), v.trim())
                        .map_err(|e| anyhow::anyhow!("keychain: {e}"))?;
                }
            }
            Storage::S3(S3Config {
                endpoint,
                region,
                bucket,
                path_style,
            })
        }
        Target::Relay { url } => {
            if save {
                let v = std::env::var(RELAY_TOKEN_ENV)
                    .with_context(|| format!("set {RELAY_TOKEN_ENV} to save it"))?;
                keys.set(&entry("relay", &project), v.trim())
                    .map_err(|e| anyhow::anyhow!("keychain: {e}"))?;
            }
            Storage::Relay {
                url: url.trim_end_matches('/').to_owned(),
            }
        }
    };
    let store = store_for(&storage, keys.as_ref(), &project)?;
    store.check().await?;
    // A round trip proves the storage answers and the credentials work.
    let cloud = Cloud::new(store, &vcs, device_name(device.clone()))?
        .remembering(p.state.join("cloud").join("seen"));
    let head = cloud.head().await?;
    let cfg = CloudConfig {
        storage,
        device: cloud.device().to_owned(),
        sync: "manual".into(),
        every_minutes: None,
        changes: None,
        push_before_handoff: false,
    };
    save_config(&p.state, &cfg)?;
    verified_sync::forget(&p.state);
    if json {
        return print_json(&json!({
            "connected": cfg.storage,
            "device": cfg.device,
            "cloud_version": head.and_then(|(h, _)| h.version),
            "sync": "manual",
        }));
    }
    say!("Connected to {}.", cloud.store().describe());
    match head.and_then(|(h, _)| h.version) {
        Some(v) => {
            say!("The cloud holds version {v}. Run `director cloud catch-up` to bring it here.")
        }
        None => say!("The cloud is empty. Run `director cloud push` to send this project."),
    }
    say!("Sync is manual: nothing is uploaded until you push.");
    Ok(())
}

fn sync(p: &Project, when: &SyncWhen, json: bool) -> Result<()> {
    let mut cfg = load_config(&p.state)?;
    cfg.every_minutes = match when {
        SyncWhen::Every { minutes } => Some(*minutes),
        _ => None,
    };
    cfg.changes = match when {
        SyncWhen::Changes {
            files,
            quiet_minutes,
        } => Some(Significant {
            files: *files,
            quiet_minutes: *quiet_minutes,
        }),
        _ => None,
    };
    cfg.sync = match when {
        SyncWhen::Manual => "manual",
        SyncWhen::Every { .. } => "interval",
        SyncWhen::Verified => verified_sync::MODE,
        SyncWhen::Done => verified_sync::DONE,
        SyncWhen::Changes { .. } => "changes",
    }
    .into();
    save_config(&p.state, &cfg)?;
    if json {
        return print_json(&json!({
            "sync": cfg.sync,
            "every_minutes": cfg.every_minutes,
            "changes": cfg.changes,
        }));
    }
    match when {
        SyncWhen::Manual => say!("Sync is manual: nothing is uploaded until you push."),
        SyncWhen::Verified => say!(
            "From now on each version that verifies is pushed, with the versions before it. What \
             changed since is not. Catch Up stays manual."
        ),
        SyncWhen::Every { minutes } => say!(
            "This project is pushed every {minutes} minutes while the desktop app or `director serve` \
             runs. Catch Up stays manual."
        ),
        SyncWhen::Done => say!(
            "From now on the work is pushed when an agent finishes, verified or not. A run that \
             was stopped is not. Catch Up stays manual."
        ),
        SyncWhen::Changes {
            files,
            quiet_minutes,
        } => say!(
            "This project is pushed once {files} file(s) differ from the cloud's version and none \
             changed for {quiet_minutes} minute(s), while the desktop app or `director serve` runs. \
             Catch Up stays manual."
        ),
    }
    Ok(())
}

fn handoff(p: &Project, when: HandoffWhen, json: bool) -> Result<()> {
    let mut cfg = load_config(&p.state)?;
    cfg.push_before_handoff = when == HandoffWhen::Push;
    save_config(&p.state, &cfg)?;
    if json {
        return print_json(&json!({ "push_before_handoff": cfg.push_before_handoff }));
    }
    if cfg.push_before_handoff {
        say!("Work queued for remote compute pushes this copy first.");
    } else {
        say!("Work is queued as the cloud has it; `cloud queue --push` sends this copy first.");
    }
    Ok(())
}

/// Before work is queued: whether this copy has work the cloud lacks, and
/// with `push`, sends it, so the runtime starts from it. A push that is
/// refused stops the handoff: the user asked for this copy's work.
async fn before_handoff(
    p: &Project,
    vcs: &Vcs,
    cloud: &Cloud,
    push: bool,
) -> Result<Option<PushReport>> {
    let unsaved = !vcs
        .status(&director_tools::Workspace::new(&p.repo)?)?
        .is_empty();
    let cloud_v = cloud.head().await?.and_then(|(h, _)| h.version);
    let local = vcs.head()?.map(|h| h.to_hex());
    let ahead = unsaved || (local.is_some() && local != cloud_v);
    if !ahead {
        return Ok(None);
    }
    if !push {
        eprintln!(
            "note: this copy has work the cloud does not; the runtime starts from the cloud's \
             version. `--push` sends this copy's work first."
        );
        return Ok(None);
    }
    let mut o = Options::new(
        CheckpointKind::CloudPush,
        "Before handing work to remote compute",
    );
    o.created_by = "user".to_owned();
    let v = versions::checkpoint(vcs, &p.repo, &p.state, o).await?.id;
    let r = send(vcs, cloud, &v, &[])
        .await
        .context("nothing was queued, since this copy's work could not be pushed first")?;
    Ok(Some(r))
}

/// Why the changes since the cloud's version are not significant yet, or
/// nothing when they are.
async fn not_yet(p: &Project, vcs: &Vcs, cloud: &Cloud, s: Significant) -> Result<Option<String>> {
    let ws = director_tools::Workspace::new(&p.repo)?;
    let base = cloud.head().await?.and_then(|(h, _)| h.version);
    let changed: Vec<String> = match &base {
        Some(v) if vcs.knows_version(&v.parse()?)? => {
            let c = vcs.diff(&ws, Some(v.as_str()), None)?;
            c.added
                .into_iter()
                .chain(c.modified)
                .chain(c.removed)
                .collect()
        }
        Some(v) => bail!("the cloud has version {v}, which this copy has not caught up on"),
        None => vcs.scan(&ws, false)?.files.keys().cloned().collect(),
    };
    let wanted = s.files as usize;
    if changed.len() < wanted {
        return Ok(Some(format!(
            "{} file(s) differ from the cloud's version; it waits for {wanted}",
            changed.len()
        )));
    }
    let quiet = std::time::Duration::from_secs(u64::from(s.quiet_minutes) * 60);
    let busy = changed.iter().any(|f| {
        std::fs::metadata(p.repo.join(f))
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|e| e < quiet))
    });
    if busy {
        return Ok(Some(format!(
            "files changed in the last {} minute(s); it waits until they stop",
            s.quiet_minutes
        )));
    }
    Ok(None)
}

async fn status(
    p: &Project,
    vcs: &Vcs,
    cloud: &Cloud,
    cfg: &CloudConfig,
    json: bool,
) -> Result<()> {
    let local = vcs.head()?.map(|h| h.to_hex());
    let head = cloud.head().await?.map(|(h, _)| h);
    let cloud_v = head.as_ref().and_then(|h| h.version.clone());
    let relation = match (&local, &cloud_v) {
        (_, None) => "cloud empty",
        (None, Some(_)) => "behind",
        (Some(l), Some(c)) if l == c => "in sync",
        (Some(l), Some(c)) => {
            let (l, c) = (l.parse()?, c.parse()?);
            if !vcs.knows_version(&c)? {
                "behind"
            } else if vcs.merge_base(l, c)? == Some(c) {
                "ahead"
            } else if vcs.merge_base(l, c)? == Some(l) {
                "behind"
            } else {
                "diverged"
            }
        }
    };
    let changes = vcs.status(&director_tools::Workspace::new(&p.repo)?)?;
    let jobs = cloud.job_ids().await?.len();
    let runtimes = cloud.runtimes().await?;
    if json {
        return print_json(&json!({
            "storage": cfg.storage,
            "device": cfg.device,
            "sync": cfg.sync,
            "every_minutes": cfg.every_minutes,
            "local_version": local,
            "cloud_version": cloud_v,
            "cloud_seq": head.as_ref().map(|h| h.seq),
            "cloud_pushed_by": head.as_ref().map(|h| h.device.clone()),
            "relation": relation,
            "unsaved_changes": changes.len(),
            "jobs": jobs,
            "runtimes": runtimes,
        }));
    }
    say!("Storage: {}", cloud.store().describe());
    say!("Device: {} (sync: {})", cfg.device, cfg.sync);
    say!(
        "This copy: {}",
        local.as_deref().unwrap_or("no version yet")
    );
    match &head {
        Some(h) => say!(
            "Cloud: {} (#{}, pushed by {})",
            h.version.as_deref().unwrap_or("no version yet"),
            h.seq,
            h.device
        ),
        None => say!("Cloud: empty"),
    }
    say!(
        "State: {relation}; {} unsaved change(s); {jobs} job(s)",
        changes.len()
    );
    for r in runtimes {
        say!(
            "Runtime {}: {}{} ({} job(s), ${:.2} today)",
            r.holder,
            r.state,
            r.job.map(|j| format!(" on {j}")).unwrap_or_default(),
            r.jobs_today,
            r.usd_today
        );
    }
    Ok(())
}

struct PushOptions {
    allow_secrets: Vec<String>,
    without_history: bool,
    dry_run: bool,
    verified: bool,
    significant: bool,
    message: String,
}

/// The current version as the cloud's next one, without those in between.
async fn without_history(
    vcs: &Vcs,
    cloud: &Cloud,
    version: ObjectId,
    message: &str,
) -> Result<(ObjectId, Option<String>)> {
    let onto = cloud
        .head()
        .await?
        .and_then(|(h, _)| h.version)
        .map(|v| v.parse::<ObjectId>())
        .transpose()?;
    if let Some(c) = onto
        && (!vcs.knows_version(&c)? || vcs.merge_base(version, c)? != Some(c))
    {
        // Squashing would hide the cloud's work from the merge.
        bail!("the cloud has work this copy does not: run `director cloud catch-up` first");
    }
    if onto == Some(version) {
        return Ok((version, None));
    }
    let (id, kept) = vcs.squash(onto, message.to_owned())?;
    Ok((id, Some(kept)))
}

/// Pushes `version`, saying what to do when it is refused.
pub(crate) async fn send(
    vcs: &Vcs,
    cloud: &Cloud,
    version: &ObjectId,
    allow_secrets: &[String],
) -> Result<PushReport> {
    match cloud.push(vcs, version, allow_secrets, None).await {
        Ok(r) => Ok(r),
        Err(CloudError::Behind { cloud: c }) => {
            bail!(
                "the cloud has version {c}, which this copy has not caught up on: run `director cloud catch-up` first"
            )
        }
        Err(e) if matches!(&e, CloudError::Secrets { earlier, .. } if !earlier.is_empty()) => {
            bail!("{e} (--without-history, or --allow-secret <file>)")
        }
        Err(e @ CloudError::Secrets { .. }) => bail!("{e} (--allow-secret <file>)"),
        Err(e) => Err(e.into()),
    }
}

async fn push(p: &Project, vcs: &Vcs, cloud: &Cloud, o: &PushOptions, json: bool) -> Result<()> {
    let PushOptions {
        allow_secrets,
        dry_run,
        message,
        ..
    } = o;
    let dry_run = *dry_run;
    if o.significant {
        let cfg = load_config(&p.state)?;
        if let Some(why) = not_yet(p, vcs, cloud, cfg.changes.unwrap_or_default()).await? {
            if json {
                return print_json(&json!({ "pushed": false, "why": why }));
            }
            say!("Not pushed: {why}.");
            return Ok(());
        }
    }
    let mut version = if o.verified {
        verified_sync::latest(p, vcs)?
    } else if dry_run {
        vcs.head()?.context("no version to push yet")?
    } else {
        let mut o = Options::new(CheckpointKind::CloudPush, message);
        o.created_by = "user".to_owned();
        versions::checkpoint(vcs, &p.repo, &p.state, o).await?.id
    };
    if o.without_history {
        let (id, kept) = without_history(vcs, cloud, version, message).await?;
        version = id;
        if let (Some(k), false) = (kept, json) {
            say!("The versions in between stay on this device, on branch {k}.");
        }
    }
    let plan = cloud.plan_push(vcs, &version).await?;
    if dry_run {
        if json {
            return print_json(&plan);
        }
        say!(
            "Would push {}: {} of {} object(s) missing ({} bytes), {} version(s).",
            plan.version,
            plan.objects_missing,
            plan.objects_needed,
            plan.bytes_missing,
            plan.versions_missing
        );
        if !plan.secrets.is_empty() {
            say!("Secret-looking files, not uploaded unless named with --allow-secret:");
            for s in &plan.secrets {
                say!("  {s}");
            }
        }
        if !plan.secrets_earlier.is_empty() {
            say!("Earlier versions hold these; --without-history leaves those versions here:");
            for s in &plan.secrets_earlier {
                say!("  {s}");
            }
        }
        return Ok(());
    }
    let report = if o.verified {
        verified_sync::send(p, vcs, cloud, version, allow_secrets).await?
    } else {
        send(vcs, cloud, &version, allow_secrets).await?
    };
    if json {
        return print_json(&report);
    }
    if report.up_to_date {
        say!("The cloud already holds {}.", report.version);
    } else {
        say!(
            "Pushed {}: {} object(s), {} bytes (cloud #{}).",
            report.version,
            report.uploaded,
            report.bytes,
            report.head_seq
        );
    }
    Ok(())
}

async fn catch_up(
    p: &Project,
    vcs: &Vcs,
    cloud: &Cloud,
    strategy: StrategyArg,
    json: bool,
) -> Result<()> {
    let strategy = match strategy {
        StrategyArg::Manual => Strategy::Manual,
        StrategyArg::Ours => Strategy::Ours,
        StrategyArg::Theirs => Strategy::Theirs,
    };
    let out = cloud.catch_up(vcs, &p.repo, &p.state, strategy).await?;
    if json {
        return print_json(&out);
    }
    if out.cloud_version.is_none() {
        say!("The cloud is empty.");
        return Ok(());
    }
    if out.up_to_date {
        say!("Already up to date.");
        return Ok(());
    }
    say!("Fetched {} object(s).", out.fetched);
    if out.started {
        say!("Started this copy from the cloud version.");
    }
    match &out.outcome {
        Some(MergeOutcome::Conflicts { conflicts, .. }) => {
            say!("Conflicting lines are marked in these files; nothing was overwritten:");
            for c in conflicts {
                say!("  {c}");
            }
            say!("Resolve them, then run `director versions merge --continue`.");
        }
        Some(MergeOutcome::Merged { auto_merged, .. }) if !auto_merged.is_empty() => {
            say!("Merged; combined changes in {} file(s).", auto_merged.len());
        }
        Some(_) => say!("Caught up."),
        None => {}
    }
    let s = &out.state;
    say!(
        "State: {} event(s) and {} memory statement(s) added.",
        s.events_added,
        s.memories_updated
    );
    if !s.kept_apart.is_empty() {
        say!(
            "Kept apart for you to look at (under {}/cloud/apart): {}",
            p.state.display(),
            s.kept_apart.join(", ")
        );
    }
    Ok(())
}

fn invite(vcs: &Vcs, cfg: &CloudConfig, json: bool) -> Result<()> {
    let (project, key) = vcs.identity()?;
    let code = Invite {
        project,
        key,
        storage: serde_json::to_value(&cfg.storage)?,
    }
    .code();
    if json {
        return print_json(&json!({ "code": code }));
    }
    eprintln!(
        "This code holds the project key, which reads every version. Use it only on a device you own, and do not paste it anywhere else."
    );
    println!("{code}");
    eprintln!(
        "On the other device: director cloud join <code> --repo <empty folder>. It brings its own storage credentials."
    );
    Ok(())
}

fn relay_admin() -> Result<String> {
    let v = std::env::var(RELAY_ADMIN_ENV)
        .with_context(|| format!("set {RELAY_ADMIN_ENV} to the relay's admin token"))?;
    Ok(v.trim().to_owned())
}

async fn unpair(p: &Project, vcs: &Vcs, cfg: &CloudConfig, device: &str, json: bool) -> Result<()> {
    let Storage::Relay { url } = &cfg.storage else {
        bail!("this project does not use a relay");
    };
    // First, and without the relay: a lost phone must not reach this
    // computer because the relay is away or the admin token not at hand.
    live_cmd::forget(
        default_store().as_ref(),
        &p.state,
        &vcs.identity()?.0,
        device,
    )?;
    let revoked = relay::revoke_device_remote(url, &relay_admin()?, device).await?;
    if json {
        return print_json(&json!({ "device": device, "revoked": revoked }));
    }
    if revoked {
        say!("{device} can no longer use the relay. It still knows the project key.");
    } else {
        say!("The relay has no device {device}.");
    }
    Ok(())
}

/// What became of a machine's relay token.
pub(crate) enum Revoked {
    /// The project does not use a relay, so there is none.
    NoRelay,
    Yes,
    /// Still valid: the admin token is not set here, or the relay said why.
    No(String),
}

/// Revokes the token [`handover`] made for `device`.
pub(crate) async fn revoke_handover(
    repo: &Path,
    state: Option<PathBuf>,
    device: &str,
) -> Result<Revoked> {
    let p = project(repo, state)?;
    // A project disconnected since has nothing to say about the relay.
    let Ok(CloudConfig {
        storage: Storage::Relay { url },
        ..
    }) = load_config(&p.state)
    else {
        return Ok(Revoked::NoRelay);
    };
    let admin = match relay_admin() {
        Ok(a) => a,
        Err(e) => return Ok(Revoked::No(e.to_string())),
    };
    Ok(
        match relay::revoke_device_remote(&url, &admin, device).await {
            Ok(_) => Revoked::Yes,
            Err(e) => Revoked::No(e.to_string()),
        },
    )
}

pub(crate) fn project_state(repo: &Path, state: Option<PathBuf>) -> Result<PathBuf> {
    Ok(project(repo, state)?.state)
}

/// What another machine needs to work on this project.
pub(crate) struct Handover {
    pub state: PathBuf,
    /// The project folder's name.
    pub name: String,
    pub project: String,
    /// An invite code. It holds the project key.
    pub code: String,
    /// Storage credentials for that machine's environment.
    pub env: Vec<(String, String)>,
}

/// Prepares `device` to join this project: an invite, and credentials for
/// the storage. On a relay it gets a token of its own, so it can be revoked
/// alone.
pub(crate) async fn handover(
    repo: &Path,
    state: Option<PathBuf>,
    device: &str,
    storage_path: Option<&str>,
) -> Result<Handover> {
    let p = project(repo, state)?;
    let vcs = open_vcs(&p)?;
    let (cloud, cfg) = open_cloud(&p, &vcs)?;
    if cloud.head().await?.and_then(|(h, _)| h.version).is_none() {
        bail!("the cloud is empty: run `director cloud push` first");
    }
    let (project, key) = vcs.identity()?;
    let keys = default_store();
    let mut env = Vec::new();
    let storage = match (&cfg.storage, storage_path) {
        (Storage::Folder { .. }, Some(path)) => Storage::Folder {
            path: PathBuf::from(path),
        },
        (Storage::Folder { path }, None) => bail!(
            "this project syncs through the folder {}. If that is a network share the other \
             machine mounts too, pass its path there with --storage-path; otherwise connect a \
             relay or S3-compatible storage. A folder of this computer does not work for WSL: \
             Windows and WSL do not see each other's file locks",
            path.display()
        ),
        (_, Some(_)) => bail!("--storage-path is for projects that sync through a folder"),
        (Storage::S3(c), None) => {
            for (name, what) in [(S3_ACCESS_ENV, "s3-access"), (S3_SECRET_ENV, "s3-secret")] {
                let v = need(secret(keys.as_ref(), name, what, &project)?, name)?;
                env.push((name.to_owned(), v));
            }
            Storage::S3(c.clone())
        }
        (Storage::Relay { url }, None) => {
            let token = relay::add_device_remote(url, &relay_admin()?, device, &project).await?;
            env.push((RELAY_TOKEN_ENV.to_owned(), token));
            Storage::Relay { url: url.clone() }
        }
    };
    let code = Invite {
        project: project.clone(),
        key,
        storage: serde_json::to_value(&storage)?,
    }
    .code();
    Ok(Handover {
        name: p
            .repo
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        state: p.state,
        project,
        code,
        env,
    })
}

/// Serves the project's phones, or takes one off the list.
async fn live(
    p: &Project,
    vcs: &Vcs,
    remove: Option<String>,
    attached: bool,
    json: bool,
) -> Result<()> {
    let keys = default_store();
    let (project, _) = vcs.identity()?;
    if let Some(device) = remove {
        let removed = live_cmd::forget(keys.as_ref(), &p.state, &project, &device)?;
        if json {
            return print_json(&json!({ "device": device, "removed": removed }));
        }
        if removed {
            say!("{device} no longer reaches this computer.");
        } else {
            say!("{device} had no live connection here.");
        }
        return Ok(());
    }
    managed::check(Ability::Cloud).map_err(anyhow::Error::msg)?;
    let cfg = load_config(&p.state)?;
    let Storage::Relay { url } = &cfg.storage else {
        bail!("phones connect through a relay; this project uses other storage");
    };
    let token = need(
        secret(keys.as_ref(), RELAY_TOKEN_ENV, "relay", &project)?,
        RELAY_TOKEN_ENV,
    )?;
    let here = p
        .state
        .file_name()
        .context("the project has no folder of its own")?;
    let c = live_cmd::Computer {
        relay: url.clone(),
        token,
        project,
        here: here.to_string_lossy().into_owned(),
        name: cfg.device.clone(),
        state: p.state.clone(),
    };
    if live_cmd::phones(&p.state)?.phones.is_empty() {
        bail!(
            "no phone may connect to this project; pair one with `director cloud pair NAME --live`"
        );
    }
    let closed = async {
        if attached {
            let _ = tokio::io::copy(&mut tokio::io::stdin(), &mut tokio::io::sink()).await;
        } else {
            let _ = tokio::signal::ctrl_c().await;
        }
    };
    tokio::select! {
        r = live_cmd::serve(c, keys.into()) => r,
        () = closed => Ok(()),
    }
}

async fn pair(
    p: &Project,
    vcs: &Vcs,
    cfg: &CloudConfig,
    device: &str,
    live: bool,
    json: bool,
) -> Result<()> {
    let Storage::Relay { url } = &cfg.storage else {
        bail!(
            "pairing needs a relay; this project uses other storage (use `director cloud invite`)"
        );
    };
    let (project, key) = vcs.identity()?;
    let keys = default_store();
    // Asked before anything is made: an older relay cannot do this.
    let computer = if live {
        let mine = need(
            secret(keys.as_ref(), RELAY_TOKEN_ENV, "relay", &project)?,
            RELAY_TOKEN_ENV,
        )?;
        let me = relay::me(url, &mine).await?;
        if me.name == device {
            bail!("{device} is this computer's own name at the relay; name the phone otherwise");
        }
        Some(me.name)
    } else {
        None
    };
    let token = relay::add_device_remote(url, &relay_admin()?, device, &project).await?;
    // Paired again without it, the phone has no live connection either.
    live_cmd::forget(keys.as_ref(), &p.state, &project, device)?;
    let live = match computer {
        Some(computer) => Some(relay::Reach {
            computer,
            key: live_cmd::admit(keys.as_ref(), &p.state, &project, device)?,
        }),
        None => None,
    };
    let reaches = live.is_some();
    let link = Pairing {
        relay: url.clone(),
        token,
        project,
        key,
        device: device.to_owned(),
        live,
    }
    .link()?;
    if json {
        return print_json(&json!({ "device": device, "link": link, "live": reaches }));
    }
    eprintln!(
        "This link holds the project key and {device}'s token. Open it only on {device}; anyone with it can read and change the project{}.",
        if reaches {
            ", and run commands on this computer while Director runs"
        } else {
            ""
        }
    );
    println!("{link}");
    Ok(())
}

async fn join(
    repo: &Path,
    state: Option<PathBuf>,
    code: &str,
    device: Option<String>,
    no_save: bool,
    json: bool,
) -> Result<()> {
    let mut typed = String::new();
    let code = if code == "-" {
        std::io::stdin().read_line(&mut typed)?;
        typed.trim()
    } else {
        code
    };
    let (project_id, key, storage, token) = if let Some(p) = Pairing::from_link(code) {
        (
            p.project,
            p.key,
            Storage::Relay { url: p.relay },
            Some((p.token, p.device)),
        )
    } else if let Some(i) = Invite::from_code(code) {
        let storage: Storage =
            serde_json::from_value(i.storage).context("the invite names unknown storage")?;
        (i.project, i.key, storage, None)
    } else {
        bail!("not an invite code or a pairing link");
    };
    std::fs::create_dir_all(repo)?;
    let p = project(repo, state)?;
    let vcs = Vcs::join(&versions::vcs_dir(&p.state), &project_id, &key)?;
    let device = device_name(device.or_else(|| token.as_ref().map(|(_, d)| d.clone())));
    let keys = default_store();
    if let Some((t, _)) = &token
        && !no_save
    {
        keys.set(&entry("relay", &project_id), t).map_err(|e| {
            anyhow::anyhow!("keychain: {e} (use --no-save and set {RELAY_TOKEN_ENV})")
        })?;
    }
    let cfg = CloudConfig {
        storage,
        device,
        sync: "manual".into(),
        every_minutes: None,
        changes: None,
        push_before_handoff: false,
    };
    save_config(&p.state, &cfg)?;
    let (cloud, _) = open_cloud(&p, &vcs)?;
    let out = cloud
        .catch_up(&vcs, &p.repo, &p.state, Strategy::Manual)
        .await?;
    if json {
        return print_json(&json!({
            "project": project_id,
            "device": cfg.device,
            "repo": p.repo,
            "catch_up": out,
        }));
    }
    say!("Joined as {} in {}.", cfg.device, p.repo.display());
    match out.cloud_version {
        Some(v) => say!("Caught up to cloud version {v}."),
        None => say!("The cloud is empty so far."),
    }
    Ok(())
}

async fn queue(
    cloud: &Cloud,
    task: Option<String>,
    task_file: Option<PathBuf>,
    checks: Vec<String>,
    model: Option<String>,
    pushed: Option<PushReport>,
    json: bool,
) -> Result<()> {
    let objective = match (task, task_file) {
        (Some(t), _) => t,
        (None, Some(f)) => {
            std::fs::read_to_string(&f).with_context(|| format!("{}", f.display()))?
        }
        (None, None) => bail!("give --task or --task-file"),
    };
    let job = Job {
        id: new_id()?,
        objective,
        checks,
        model,
        created_by: cloud.device().to_owned(),
        created_at: chrono::Utc::now(),
    };
    let q = cloud.queue(&job).await?;
    if json {
        return print_json(&json!({ "id": job.id, "queued": q, "pushed": pushed }));
    }
    if let Some(r) = pushed.filter(|r| !r.up_to_date) {
        say!("Pushed {} first (cloud #{}).", r.version, r.head_seq);
    }
    say!("Queued job {}.", job.id);
    Ok(())
}

async fn jobs(cloud: &Cloud, json: bool) -> Result<()> {
    let mut views = Vec::new();
    for id in cloud.job_ids().await? {
        if let Some(v) = cloud.job(&id).await? {
            views.push(v);
        }
    }
    views.sort_by_key(|v| v.job.created_at);
    if json {
        return print_json(&views);
    }
    if views.is_empty() {
        say!("No jobs.");
    }
    for v in views {
        let state = match (&v.result, &v.lease) {
            (Some(r), _) => r.state.clone(),
            (None, Some(l)) if l.expires_at > chrono::Utc::now() => {
                format!("running on {}", l.holder)
            }
            _ => "queued".into(),
        };
        let first = v
            .job
            .objective
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned();
        say!("{}  {state:<18}  {first}", v.job.id);
    }
    Ok(())
}

async fn job(cloud: &Cloud, id: &str, json: bool) -> Result<()> {
    let v = cloud
        .job(id)
        .await?
        .with_context(|| format!("no job {id}"))?;
    if json {
        return print_json(&v);
    }
    say!(
        "Job {} by {} at {}",
        v.job.id,
        v.job.created_by,
        v.job.created_at
    );
    say!("{}", v.job.objective);
    for c in &v.job.checks {
        say!("check: {c}");
    }
    for m in &v.messages {
        say!("[{}] {}: {}", m.at, m.from, m.text);
    }
    match (&v.result, &v.lease) {
        (Some(r), _) => {
            say!("Result: {} by {}", r.state, r.holder);
            say!("{}", r.summary);
            if let Some(ver) = &r.version {
                say!("Version: {ver} (run `director cloud catch-up`)");
            }
            if let Some(c) = r.cost_usd {
                say!("Estimated cost: ${c:.4}");
            }
        }
        (None, Some(l)) => say!(
            "Running on {} (lease #{}, until {})",
            l.holder,
            l.token,
            l.expires_at
        ),
        (None, None) => say!("Queued."),
    }
    Ok(())
}

fn disconnect(p: &Project, vcs: &Vcs, json: bool) -> Result<()> {
    let (project, _) = vcs.identity()?;
    let keys = default_store();
    for what in ["relay", "s3-access", "s3-secret"] {
        let _ = keys.delete(&entry(what, &project));
    }
    let existed = std::fs::remove_file(config_path(&p.state)).is_ok();
    let _ = std::fs::remove_file(p.state.join("cloud").join("seen"));
    verified_sync::forget(&p.state);
    if json {
        return print_json(&json!({ "disconnected": existed }));
    }
    say!(
        "{}",
        if existed {
            "Disconnected. The cloud copy is unchanged."
        } else {
            "This project was not connected."
        }
    );
    Ok(())
}

pub async fn relay_cmd(args: RelayArgs) -> Result<()> {
    match args.command {
        RelayCommand::Serve { dir, bind } => {
            std::fs::create_dir_all(&dir)?;
            let (r, admin) = Relay::open(&dir)?;
            let listener = tokio::net::TcpListener::bind(&bind)
                .await
                .with_context(|| format!("binding {bind}"))?;
            let addr = listener.local_addr()?;
            if let Some(t) = admin {
                eprintln!("Admin token (shown once; it adds and revokes devices): {t}");
            }
            if !addr.ip().is_loopback() {
                eprintln!(
                    "Listening beyond this machine over plain http. Put the relay behind https (a reverse proxy) before pairing devices with it."
                );
            }
            println!("relay listening on http://{addr}");
            relay::serve(r, listener).await?;
            Ok(())
        }
    }
}

/// A daily spending limit that cannot be measured must not pass silently:
/// every job would count as free.
pub(crate) fn need_price(model: Option<&str>, prices: &Prices) -> Result<()> {
    match model {
        Some(m) if prices.get(m).is_none() => bail!(
            "--max-usd-per-day needs the price of {m}; Director has no built-in price table: set \
             it with `director providers price {m} --in <USD> --out <USD>` (per million tokens; 0 \
             for a model of your own)"
        ),
        _ => Ok(()),
    }
}

pub async fn runtime_cmd(args: RuntimeArgs) -> Result<()> {
    let RuntimeCommand::Serve {
        repo,
        state_dir,
        holder,
        model,
        base_url,
        allowed_checks,
        allow_job_model,
        price_in,
        price_out,
        price_cached,
        max_jobs_per_day,
        max_usd_per_day,
        poll_seconds,
        idle_exit_minutes,
        once,
        max_job_minutes,
    } = args.command;
    let mut prices = crate::costs_cmd::prices()?;
    if let (Some(m), Some(input_per_mtok), Some(output_per_mtok)) = (&model, price_in, price_out) {
        let p = Pricing {
            input_per_mtok,
            output_per_mtok,
            cached_input_per_mtok: price_cached,
        };
        prices.set(m, p).map_err(anyhow::Error::msg)?;
    }
    if max_usd_per_day.is_some() {
        need_price(model.as_deref(), &prices)?;
    }
    let p = project(&repo, state_dir)?;
    let vcs = open_vcs(&p)?;
    let (cloud, cfg) = open_cloud(&p, &vcs)?;
    let run_args = base_url.map(|u| format!("--base-url={u}"));
    let holder = holder.unwrap_or_else(|| format!("runtime-{}", cfg.device));
    let holder = identity::holder(&holder, identity::instance().as_deref());
    let rt = Runtime::new(
        cloud,
        vcs,
        RuntimeConfig {
            exe: std::env::current_exe()?,
            repo: p.repo.clone(),
            state: p.state.clone(),
            holder: holder.clone(),
            model,
            prices,
            run_args: run_args.into_iter().collect(),
            allowed_checks,
            allow_job_model,
            budget: Budget {
                max_jobs_per_day,
                max_usd_per_day,
            },
            poll: Duration::from_secs(poll_seconds.max(1)),
            idle_exit: idle_exit_minutes.map(|m| Duration::from_secs(m * 60)),
            once,
            max_job: Duration::from_secs(max_job_minutes.max(1) * 60),
        },
    );
    eprintln!("runtime {holder} serving {}", p.repo.display());
    rt.serve(asked_to_stop()).await?;
    Ok(())
}

/// Ctrl-C, or the signal a service manager sends.
async fn asked_to_stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
