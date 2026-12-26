//! `director host`: other machines that run this project's work (spec §67,
//! §79, §155). A Linux or macOS machine over SSH, or a WSL distribution:
//! connect it, install Director, start the headless runtime there, and look
//! at its files, changes, logs and running servers.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand, ValueEnum};
use director_cloud::host::{self, Host, Hosts, Probe, Reach, Service};
use director_cloud::runtime::price_args;
use director_cloud::signin::{self, Asking};
use director_contracts::Pricing;
use director_core::secrets::{self, For, Place};
use director_tools::{GIVEN, SecretEnv};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::carry;
use crate::cloud_cmd::{self, Revoked};

/// Everything a host answers is untrusted text.
macro_rules! say {
    ($($t:tt)*) => {
        println!("{}", director_core::skill_assist::printable(&format!($($t)*), true))
    };
}

#[derive(Args)]
pub struct HostArgs {
    #[command(subcommand)]
    pub command: HostCommand,
    #[arg(long, global = true)]
    pub json: bool,
}

#[derive(Subcommand)]
pub enum HostCommand {
    /// Connect a machine. Nothing is installed on it yet.
    Add {
        /// What to call it here: lowercase letters, digits and -.
        name: String,
        #[command(subcommand)]
        to: AddTarget,
    },
    /// Connected machines, and WSL distributions and SSH aliases you could
    /// connect.
    List,
    /// Forget a machine. What runs on it is left running.
    Remove { name: String },
    /// Check that a machine answers, and what it has.
    Probe { name: String },
    /// Sign in to a machine whose `ssh` asks something: a passphrase, a
    /// password, a code, a touch of a key, or whether its host key is right.
    /// The connection stays open for what Director does there later.
    SignIn { name: String },
    /// Close the connection that signing in opened.
    SignOut { name: String },
    /// Put Director on the machine.
    Install {
        name: String,
        /// The `director` binary for that machine. Without it, this one is
        /// used when both run the same system and processor.
        #[arg(long)]
        binary: Option<PathBuf>,
    },
    /// Install Director, join this project there and start its runtime.
    /// Push to Cloud first: the machine starts from the cloud version.
    Deploy(Box<DeployArgs>),
    /// The project's runtime on the machine, with the end of its log.
    Status(OnHost),
    /// Stop the project's runtime there. Its files stay.
    Stop(OnHost),
    /// Stop the runtime and remove its settings, credentials and log. The
    /// project's files on the machine stay.
    Undeploy(OnHost),
    /// What changed in the machine's copy since its last version, or inside
    /// one file.
    Diff {
        #[command(flatten)]
        on: OnHost,
        #[arg(long)]
        file: Option<String>,
    },
    /// List a folder on the machine (default: the home folder).
    Ls {
        name: String,
        path: Option<String>,
        /// The path is in this folder, and nothing outside it is shown.
        #[arg(long)]
        inside: Option<String>,
        /// With what git says about each, for a folder in --inside.
        #[arg(long, requires = "inside")]
        git: bool,
    },
    /// Copy a file from the machine.
    Get {
        name: String,
        remote: String,
        /// `-` for standard output.
        local: PathBuf,
        /// The path is in this folder, and nothing outside it is read.
        #[arg(long)]
        inside: Option<String>,
        /// Refuse a larger file.
        #[arg(long, default_value_t = MAX_COPY)]
        max_bytes: u64,
    },
    /// Copy a file to the machine.
    Put {
        name: String,
        /// `-` for standard input.
        local: PathBuf,
        remote: String,
        /// The path is in this folder, and nothing outside it is written.
        #[arg(long)]
        inside: Option<String>,
        /// Refuse to replace a file.
        #[arg(long)]
        new: bool,
    },
    /// Find files in a folder on the machine by name, or by their text.
    Find {
        name: String,
        query: String,
        /// The folder searched; nothing outside it is shown.
        #[arg(long)]
        inside: String,
        /// Lines that hold the text, instead of paths.
        #[arg(long)]
        text: bool,
        /// The query is a pattern (a regular expression).
        #[arg(long)]
        pattern: bool,
    },
    /// Move or rename something in a folder on the machine.
    Mv {
        name: String,
        from: String,
        to: String,
        /// Both paths are in this folder.
        #[arg(long)]
        inside: String,
    },
    /// Delete something in a folder on the machine.
    Rm {
        name: String,
        path: String,
        /// The path is in this folder.
        #[arg(long)]
        inside: String,
        /// A folder, with everything in it.
        #[arg(long)]
        recursive: bool,
    },
    /// Run a command on the machine, or open a shell there.
    Shell {
        name: String,
        /// Start in this folder.
        #[arg(long)]
        dir: Option<String>,
        /// With the secrets of the project in --repo that may go to your
        /// machines: all of them, or with `=agents` those agents may have.
        #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "all")]
        secrets: Option<LentTo>,
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// The most memory, in MB, that what runs may use together. The
        /// machine needs systemd; without it nothing runs.
        #[arg(long, value_parser = clap::value_parser!(u64).range(32..=1_048_576))]
        memory: Option<u64>,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// What the terminals opened there from here use, and the machine's
    /// memory.
    Load {
        name: String,
        /// The name is a WSL distribution of this computer instead.
        #[arg(long)]
        wsl: bool,
    },
    /// Open a port of the machine on this one until Ctrl-C, to preview what
    /// runs there.
    Forward {
        name: String,
        port: u16,
        /// The port here (default: the same).
        #[arg(long)]
        local: Option<u16>,
    },
    /// The way of the built-in browser to a machine: a proxy that is there
    /// until its input ends (ADR-081).
    #[command(hide = true)]
    Proxy { name: String },
}

#[derive(Subcommand)]
pub enum AddTarget {
    /// Over SSH, with your own SSH configuration, keys and agent.
    Ssh {
        /// `user@host`, or an alias from your SSH configuration.
        target: String,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        identity: Option<PathBuf>,
        /// It runs Windows. Git for Windows has to be on it.
        #[arg(long)]
        windows: bool,
    },
    /// A WSL distribution on this machine.
    Wsl { distro: String },
}

#[derive(Args)]
pub struct OnHost {
    pub name: String,
    #[arg(long, default_value = ".")]
    pub repo: PathBuf,
    #[arg(long)]
    pub state_dir: Option<PathBuf>,
}

#[derive(Args)]
pub struct DeployArgs {
    #[command(flatten)]
    pub on: OnHost,
    /// The `director` binary for that machine.
    #[arg(long)]
    pub binary: Option<PathBuf>,
    /// Where the project goes on the machine (default:
    /// ~/director/<project>).
    #[arg(long)]
    pub dir: Option<String>,
    /// Where the storage folder is on that machine, when the project syncs
    /// through a network share both machines mount.
    #[arg(long)]
    pub storage_path: Option<String>,
    /// Give the runtime this variable from your environment, such as a
    /// model key (repeatable). Only the variables you name are sent.
    #[arg(long = "env")]
    pub env: Vec<String>,
    /// The model jobs use, as `preset/model`.
    #[arg(long)]
    pub model: Option<String>,
    /// An OpenAI-compatible endpoint for that model, as the machine
    /// reaches it.
    #[arg(long)]
    pub base_url: Option<String>,
    /// Deploy also when the machine does not fit the project's
    /// `.director/environment.toml`.
    #[arg(long)]
    pub any_machine: bool,
    /// A check jobs may ask for, exactly as written (repeatable).
    #[arg(long = "allow-check")]
    pub allowed_checks: Vec<String>,
    /// Let a job choose its own model.
    #[arg(long)]
    pub allow_job_model: bool,
    #[arg(long)]
    pub max_jobs_per_day: Option<u32>,
    /// Take no more jobs once the models cost this much in a day. Needs the
    /// model's price (`director providers price`).
    #[arg(long)]
    pub max_usd_per_day: Option<f64>,
    #[arg(long, default_value_t = 10)]
    pub poll_seconds: u64,
    /// Stop the runtime after this many minutes with nothing to do.
    #[arg(long)]
    pub idle_exit_minutes: Option<u64>,
}

/// Whose secrets a terminal on a machine gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LentTo {
    All,
    Agents,
}

/// Where this project runs on one host: `<state>/cloud/hosts.json`. The
/// `cloud` folder never leaves this device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Deployed {
    pub host: String,
    pub id: String,
    pub dir: String,
}

fn deployed_path(state: &Path) -> PathBuf {
    state.join("cloud").join("hosts.json")
}

pub(crate) fn deployments(state: &Path) -> Result<Vec<Deployed>> {
    match std::fs::read(deployed_path(state)) {
        Ok(b) => Ok(serde_json::from_slice(&b)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

fn save_deployments(state: &Path, d: &[Deployed]) -> Result<()> {
    std::fs::write(deployed_path(state), serde_json::to_vec_pretty(d)?)?;
    Ok(())
}

/// Projects whose runtime is on this host: their state folders and names.
pub(crate) fn projects_on(home: &Path, host: &str) -> Result<Vec<(PathBuf, String)>> {
    let known = director_core::home::projects(home);
    let mut out = Vec::new();
    for e in std::fs::read_dir(home.join("projects"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let state = e.path();
        let on = deployments(&state)
            .with_context(|| format!("{}", deployed_path(&state).display()))?
            .iter()
            .any(|d| d.host == host);
        if on {
            let name = known.iter().find(|p| p.state_dir == state).map_or_else(
                || e.file_name().to_string_lossy().into_owned(),
                |p| p.name.clone(),
            );
            out.push((state, name));
        }
    }
    Ok(out)
}

/// The project is no longer on `host`.
pub(crate) fn forget_deployment(state: &Path, host: &str) -> Result<()> {
    let mut all = deployments(state)?;
    all.retain(|d| d.host != host);
    save_deployments(state, &all)
}

fn print_json(v: &impl Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

fn home() -> Result<PathBuf> {
    director_core::home::director_home().context("no home directory; set DIRECTOR_HOME")
}

pub(crate) fn find(name: &str) -> Result<Host> {
    Ok(Hosts::load(&home()?)?.get(name)?.clone())
}

/// The project's secrets that may go to a machine, for `what`.
/// The project's secrets that may go to `to` on a machine.
pub(crate) fn machine_secrets(state: &Path, to: LentTo) -> Result<Vec<(String, String)>> {
    let what = match to {
        LentTo::All => For::User,
        LentTo::Agents => For::Agent,
    };
    let vars = project_secrets(state, what)?;
    if vars.is_empty() {
        eprintln!(
            "No secret of this project may go there: `director secrets allow <NAME> --machines`."
        );
    }
    Ok(vars)
}

fn project_secrets(state: &Path, what: For) -> Result<Vec<(String, String)>> {
    let keys = director_providers::keys::default_store();
    secrets::env(state, keys.as_ref(), what, Place::Machine).map_err(|e| anyhow!(e))
}

/// The project's folder on one machine, when it is there.
pub(crate) fn folder_on(state: &Path, host: &str) -> Result<Option<String>> {
    Ok(deployments(state)?
        .into_iter()
        .find(|d| d.host == host)
        .map(|d| d.dir))
}

/// The host, and this project's runtime on it.
fn deployed(on: OnHost) -> Result<(Host, PathBuf, Deployed)> {
    let h = find(&on.name)?;
    let state = cloud_cmd::project_state(&on.repo, on.state_dir)?;
    let d = deployments(&state)?
        .into_iter()
        .find(|d| d.host == on.name)
        .with_context(|| {
            format!(
                "this project is not on {}; run `director host deploy {}`",
                on.name, on.name
            )
        })?;
    Ok((h, state, d))
}

/// The same characters as [`host::valid_name`], from any text.
fn slug(s: &str, max: usize) -> String {
    let all: String = s
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let cut: String = all.trim_matches('-').chars().take(max).collect();
    match cut.trim_matches('-') {
        "" => "project".to_owned(),
        s => s.to_owned(),
    }
}

pub async fn run(args: HostArgs) -> Result<()> {
    let json = args.json;
    match args.command {
        HostCommand::Add { name, to } => add(&name, to, json).await,
        HostCommand::List => list(json).await,
        HostCommand::Remove { name } => remove(&name, json).await,
        HostCommand::SignIn { name } => sign_in(&name, json).await,
        HostCommand::SignOut { name } => {
            let was = find(&name)?.sign_out().await?;
            if json {
                return print_json(&json!({ "signed_out": was }));
            }
            say!(
                "{}",
                if was {
                    "Signed out."
                } else {
                    "You were not signed in."
                }
            );
            Ok(())
        }
        HostCommand::Probe { name } => {
            let h = find(&name)?;
            let p = h.probe().await?;
            if json {
                return print_json(&p);
            }
            show_probe(&h, &p);
            Ok(())
        }
        HostCommand::Install { name, binary } => {
            let h = find(&name)?;
            let p = h.probe().await?;
            let changed = install(&h, &p, binary.as_deref()).await?;
            if json {
                return print_json(&json!({ "installed": changed }));
            }
            say!(
                "{}",
                if changed {
                    "Director is installed."
                } else {
                    "Director was already there."
                }
            );
            Ok(())
        }
        HostCommand::Deploy(a) => deploy(*a, json).await,
        HostCommand::Status(on) => status(on, json).await,
        HostCommand::Stop(on) => {
            let (h, _, d) = deployed(on)?;
            h.stop(&d.id).await?;
            if json {
                return print_json(&json!({ "stopped": d.id }));
            }
            say!("Stopped. Its files are in {} on {}.", d.dir, d.host);
            Ok(())
        }
        HostCommand::Undeploy(on) => undeploy(on, json).await,
        HostCommand::Diff { on, file } => {
            let (h, _, d) = deployed(on)?;
            let mut a = vec!["versions", "diff", "--repo", &d.dir];
            if let Some(f) = &file {
                a.extend(["--file", f]);
            }
            if json {
                a.push("--json");
            }
            let out = h.director(&d.id, &a, b"", Duration::from_secs(120)).await?;
            if out.code != 0 {
                bail!("{}: {}", d.host, out.stderr);
            }
            say!("{}", String::from_utf8_lossy(&out.stdout).trim_end());
            Ok(())
        }
        HostCommand::Ls {
            name,
            path,
            inside,
            git,
        } => {
            let h = find(&name)?;
            let at = path.as_deref().unwrap_or(".");
            let mut files = h.list(inside.as_deref(), at).await?;
            if let (true, Some(root)) = (git, inside.as_deref())
                && let Some(status) = h.git_status(root).await?
            {
                // Paths from the folder, as git gave them.
                let dir = at.trim_start_matches("./").trim_matches('/');
                for f in &mut files {
                    let path = match dir {
                        "" | "." => f.name.clone(),
                        d => format!("{d}/{}", f.name),
                    };
                    f.git = status.of(&path, f.kind == "dir");
                }
            }
            if json {
                return print_json(&files);
            }
            for f in files {
                match f.kind.as_str() {
                    "dir" => say!("{:>12}  {}/", "", f.name),
                    "link" => say!("{:>12}  {} (link)", "", f.name),
                    _ => say!("{:>12}  {}", f.size, f.name),
                }
            }
            Ok(())
        }
        HostCommand::Get {
            name,
            remote,
            local,
            inside,
            max_bytes,
        } => {
            let b = find(&name)?
                .read(inside.as_deref(), &remote, max_bytes)
                .await?;
            if local.as_os_str() == "-" {
                std::io::stdout().lock().write_all(&b)?;
                return Ok(());
            }
            std::fs::write(&local, &b).with_context(|| format!("{}", local.display()))?;
            if json {
                return print_json(&json!({ "bytes": b.len(), "to": local }));
            }
            say!("{} bytes to {}", b.len(), local.display());
            Ok(())
        }
        HostCommand::Put {
            name,
            local,
            remote,
            inside,
            new,
        } => {
            let b = if local.as_os_str() == "-" {
                let mut b = Vec::new();
                std::io::stdin().lock().read_to_end(&mut b)?;
                b
            } else {
                std::fs::read(&local).with_context(|| format!("{}", local.display()))?
            };
            let path = find(&name)?
                .write(inside.as_deref(), &remote, &b, !new)
                .await?;
            if json {
                return print_json(&json!({ "bytes": b.len(), "to": remote, "path": path }));
            }
            say!("{} bytes to {name}:{remote}", b.len());
            Ok(())
        }
        HostCommand::Find {
            name,
            query,
            inside,
            text,
            pattern,
        } => {
            let wanted =
                director_tools::Wanted::new(&query, pattern).map_err(anyhow::Error::msg)?;
            let found = find(&name)?.find(&inside, &query, &wanted, text).await?;
            if json {
                return print_json(&found);
            }
            for f in found {
                match (f.line, f.text) {
                    (Some(n), Some(t)) => say!("{}:{n}: {t}", f.path),
                    _ => say!("{}", f.path),
                }
            }
            Ok(())
        }
        HostCommand::Mv {
            name,
            from,
            to,
            inside,
        } => {
            find(&name)?.rename(&inside, &from, &to).await?;
            if json {
                return print_json(&json!({ "from": from, "to": to }));
            }
            say!("{from} is now {to}");
            Ok(())
        }
        HostCommand::Rm {
            name,
            path,
            inside,
            recursive,
        } => {
            find(&name)?.remove(&inside, &path, recursive).await?;
            if json {
                return print_json(&json!({ "removed": path }));
            }
            say!("{path} deleted");
            Ok(())
        }
        HostCommand::Shell {
            name,
            dir,
            secrets,
            repo,
            state_dir,
            memory,
            command,
        } => {
            let h = find(&name)?;
            let lent = match secrets {
                None => None,
                Some(to) => {
                    let state = cloud_cmd::project_state(&repo, state_dir)?;
                    h.lend(&machine_secrets(&state, to)?).await?
                }
            };
            let status = h
                .terminal(
                    dir.as_deref(),
                    &command,
                    lent.as_deref(),
                    memory.map(|mb| mb * 1024 * 1024),
                    terminal_here().as_deref(),
                )?
                .status()
                .await?;
            if !status.success() {
                // As `ssh` does, so that a script or a terminal learns how
                // the command ended.
                std::process::exit(status.code().unwrap_or(255));
            }
            Ok(())
        }
        HostCommand::Load { name, wsl } => {
            let h = if wsl {
                Host::new("wsl", Reach::Wsl { distro: name })?
            } else {
                find(&name)?
            };
            let l = h.load().await?;
            if json {
                println!("{}", serde_json::to_string(&l)?);
                return Ok(());
            }
            let mb = |b: u64| format!("{} MB", b / (1024 * 1024));
            for (id, u) in &l.terminals {
                println!(
                    "{id}: {}, {:.0}% of the processor, {} programs",
                    mb(u.memory),
                    u.cpu,
                    u.processes
                );
            }
            let c = l.computer;
            println!("{} of {} in use", mb(c.memory_used), mb(c.memory_total));
            Ok(())
        }
        HostCommand::Forward { name, port, local } => forward(&name, port, local).await,
        HostCommand::Proxy { name } => proxy(&name).await,
    }
}

/// The terminal of Director's this runs in, by its id.
pub fn terminal_here() -> Option<String> {
    let id = std::env::var("DIRECTOR_TERMINAL").ok()?;
    let ok = id.len() <= 32 && !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then_some(id)
}

/// Files copied whole through memory.
const MAX_COPY: u64 = 512 * 1024 * 1024;

async fn add(name: &str, to: AddTarget, json: bool) -> Result<()> {
    let reach = match to {
        AddTarget::Ssh {
            target,
            port,
            identity,
            windows,
        } => Reach::Ssh {
            target,
            port,
            windows,
            identity: identity
                .map(|i| i.canonicalize().map(|p| director_core::home::plain(&p)))
                .transpose()
                .context("the identity file")?,
            known_hosts: None,
        },
        AddTarget::Wsl { distro } => Reach::Wsl { distro },
    };
    let h = Host::new(name, reach)?;
    let dir = home()?;
    let before = Hosts::load(&dir)?.get(name).ok().cloned();
    Hosts::update(&dir, |all| all.put(h.clone()))?;
    if let Some(b) = before.filter(|b| *b != h) {
        let _ = b.sign_out().await;
    }
    if json {
        return print_json(&h);
    }
    say!(
        "Added {name} ({}). Check it with `director host probe {name}`.",
        h.describe()
    );
    Ok(())
}

/// In the app when its server started this, else in this terminal.
async fn sign_in(name: &str, json: bool) -> Result<()> {
    let h = find(name)?;
    let app = std::env::var_os(signin::ASK_TOKEN).is_some();
    let asking = if app { Asking::App } else { Asking::Here };
    h.sign_in(asking).await?;
    if json {
        return print_json(&json!({ "signed_in": true }));
    }
    if cfg!(windows) {
        say!(
            "{name} let you in, and its host key is known now. On Windows, ssh cannot keep the \
             connection for later commands: put the key in ssh-agent, or sign in from the app."
        );
    } else {
        say!("Signed in to {name}. `director host sign-out {name}` closes the connection.");
    }
    Ok(())
}

async fn remove(name: &str, json: bool) -> Result<()> {
    let dir = home()?;
    if let Ok(h) = find(name) {
        let _ = h.sign_out().await;
    }
    let removed = Hosts::update(&dir, |h| h.remove(name))?;
    if json {
        return print_json(&json!({ "removed": removed }));
    }
    say!(
        "{}",
        if removed {
            "Forgotten. Anything running on it is still running."
        } else {
            "No such host."
        }
    );
    Ok(())
}

async fn list(json: bool) -> Result<()> {
    let known = Hosts::load(&home()?)?.hosts;
    let signed: Vec<&str> = known
        .iter()
        .filter(|h| h.signed_in())
        .map(|h| h.name.as_str())
        .collect();
    let distros = host::wsl_distros().await;
    let aliases = std::env::home_dir()
        .map(|h| host::ssh_aliases(&h.join(".ssh").join("config")))
        .unwrap_or_default();
    if json {
        return print_json(&json!({
            "hosts": known, "signed_in": signed, "wsl": distros, "ssh_aliases": aliases,
        }));
    }
    if known.is_empty() {
        say!(
            "No hosts yet. Add one with `director host add <name> ssh <user@host>` or \
             `director host add <name> wsl <distribution>`."
        );
    }
    for h in &known {
        let there = signed.contains(&h.name.as_str());
        let there = if there { "  signed in" } else { "" };
        say!("{:<16} {}{there}", h.name, h.describe());
    }
    if !distros.is_empty() {
        say!("WSL distributions here: {}", distros.join(", "));
    }
    if !aliases.is_empty() {
        say!("SSH aliases: {}", aliases.join(", "));
    }
    Ok(())
}

fn show_probe(h: &Host, p: &Probe) {
    say!("{} answers.", h.describe());
    say!(
        "{} {}, {} processor(s), {} MB memory, {} MB free disk",
        p.os,
        p.arch,
        p.cpus,
        p.memory_mb,
        p.disk_free_mb
    );
    say!("Tools: {}", p.tools.join(", "));
    say!(
        "Director: {}",
        if p.director.is_some() {
            "installed"
        } else {
            "not installed"
        }
    );
    if !p.systemd {
        say!("No systemd user session: the runtime does not start again after a restart.");
    }
}

async fn status(on: OnHost, json: bool) -> Result<()> {
    let (h, _, d) = deployed(on)?;
    let s = h.status(&d.id).await?;
    if json {
        return print_json(&json!({ "host": d.host, "dir": d.dir, "runtime": s }));
    }
    say!(
        "{} in {}: {}{}",
        h.describe(),
        d.dir,
        if s.running { "running" } else { "stopped" },
        if s.managed { " (starts at boot)" } else { "" }
    );
    if !s.log.trim().is_empty() {
        say!("{}", s.log.trim_end());
    }
    Ok(())
}

async fn undeploy(on: OnHost, json: bool) -> Result<()> {
    let (repo, state_dir) = (on.repo.clone(), on.state_dir.clone());
    let (h, state, d) = deployed(on)?;
    // First, and whatever happens next: the machine may be lost or taken
    // over, and then its token is what matters.
    let revoked = cloud_cmd::revoke_handover(&repo, state_dir, &d.host).await?;
    let still_valid = match &revoked {
        Revoked::No(why) => Some(format!(
            "Its relay token still works ({why}). Revoke it with `director cloud unpair {}`.",
            d.host
        )),
        _ => None,
    };
    if let Err(e) = h.forget(&d.id).await {
        bail!(
            "nothing was removed from {}: {e}. {}",
            d.host,
            still_valid.unwrap_or_else(|| "It can no longer use the relay.".into())
        );
    }
    forget_deployment(&state, &d.host)?;
    if json {
        return print_json(&json!({
            "undeployed": d.id,
            "files_kept": d.dir,
            "token_revoked": matches!(revoked, Revoked::Yes),
            "token_still_valid": still_valid.is_some(),
        }));
    }
    say!(
        "Removed the runtime, its settings and credentials from {}. The project's files stay \
         in {}.",
        d.host,
        d.dir
    );
    if let Some(w) = still_valid {
        say!("{w}");
    }
    Ok(())
}

pub(crate) async fn forward(name: &str, port: u16, local: Option<u16>) -> Result<()> {
    let h = find(name)?;
    let local = local.unwrap_or(port);
    if h.connection().is_some() {
        let l = tokio::net::TcpListener::bind(("127.0.0.1", local)).await?;
        say!("http://127.0.0.1:{local} is port {port} on {name}. Ctrl-C to stop.");
        return tokio::select! {
            r = carry::serve(&h, &l, Some(format!("127.0.0.1:{port}"))) => r,
            _ = tokio::signal::ctrl_c() => Ok(()),
        };
    }
    let Some(mut c) = h.forward(port, local)? else {
        say!("WSL shares this machine's loopback: open http://127.0.0.1:{port}");
        return Ok(());
    };
    let mut child = c.spawn()?;
    say!("http://127.0.0.1:{local} is port {port} on {name}. Ctrl-C to stop.");
    tokio::select! {
        s = child.wait() => {
            let s = s?;
            bail!("the connection ended ({s})")
        }
        _ = tokio::signal::ctrl_c() => {
            let _ = child.kill().await;
            Ok(())
        }
    }
}

/// Prints the port as JSON once the way is open.
async fn proxy(name: &str) -> Result<()> {
    let h = find(name)?;
    if h.connection().is_some() {
        let l = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        println!("{}", json!({ "port": l.local_addr()?.port() }));
        let lost = tokio::select! {
            r = carry::serve(&h, &l, None) => r.is_err(),
            () = input_ends() => false,
        };
        if lost {
            eprintln!("The connection to {name} ended.");
        }
        leave(i32::from(lost));
    }
    // Free a moment ago, and ssh says so when it no longer is.
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))?
        .local_addr()?
        .port();
    let Some(mut c) = h.proxy(port)? else {
        println!("{}", serde_json::json!({ "port": null }));
        return until_input_ends().await;
    };
    let mut child = c.stderr(std::process::Stdio::piped()).spawn()?;
    let why = child.stderr.take().map(|e| {
        tokio::spawn(async move {
            let mut last = String::new();
            let mut all = tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(e));
            while let Ok(Some(l)) = all.next_line().await {
                last = l;
            }
            last
        })
    });
    let open = async {
        while tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err()
        {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::select! {
        () = open => println!("{}", serde_json::json!({ "port": port })),
        _ = child.wait() => {
            let why = match why {
                Some(w) => w.await.unwrap_or_default(),
                None => String::new(),
            };
            bail!("{name}: {}", if why.is_empty() { "ssh ended" } else { &why })
        }
        () = tokio::time::sleep(Duration::from_secs(30)) => {
            let _ = child.kill().await;
            bail!("{name} did not answer")
        }
    }
    let lost = tokio::select! {
        _ = child.wait() => true,
        () = input_ends() => false,
    };
    // Leaving by `exit` would leave ssh behind, with its port open.
    let _ = child.kill().await;
    if lost {
        eprintln!("The connection to {name} ended.");
    }
    leave(i32::from(lost))
}

async fn until_input_ends() -> Result<()> {
    input_ends().await;
    leave(0)
}

/// Whoever started this is gone, or needs it no longer.
async fn input_ends() {
    let mut rest = [0u8; 64];
    let mut input = tokio::io::stdin();
    while tokio::io::AsyncReadExt::read(&mut input, &mut rest)
        .await
        .is_ok_and(|n| n > 0)
    {}
}

/// Reading the input holds a thread that the program would wait for.
fn leave(code: i32) -> ! {
    std::process::exit(code)
}

/// Installs `binary`, or this program when the host can run it, or keeps
/// what the host has.
async fn install(h: &Host, p: &Probe, binary: Option<&Path>) -> Result<bool> {
    let os = match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "Darwin",
        "windows" => "Windows",
        _ => "",
    };
    let path = match binary {
        Some(b) => b.to_path_buf(),
        None if os == p.os && std::env::consts::ARCH == p.arch => std::env::current_exe()?,
        None if p.director.is_some() => return Ok(false),
        None => bail!(
            "{} is {} {}; this director cannot run there. Build one for it (`cargo build \
             --release --target {}-{} -p director-cli --no-default-features`) or \
             take the one CI builds, and pass it with --binary",
            h.name,
            p.os,
            p.arch,
            p.arch,
            match p.os.as_str() {
                "Windows" => "pc-windows-msvc",
                "Darwin" => "apple-darwin",
                _ => "unknown-linux-musl",
            }
        ),
    };
    let bytes = std::fs::read(&path).with_context(|| format!("{}", path.display()))?;
    Ok(h.install(&bytes, p).await?)
}

/// The arguments of `director runtime serve` there. A value is joined to
/// its flag, so one that starts with `-` is never read as another flag.
fn runtime_args(a: &DeployArgs, price: Option<Pricing>) -> Vec<String> {
    let mut args = vec![
        format!("--holder={}", a.on.name),
        format!("--poll-seconds={}", a.poll_seconds),
    ];
    for (flag, v) in [
        ("--model", a.model.clone()),
        ("--base-url", a.base_url.clone()),
        (
            "--max-jobs-per-day",
            a.max_jobs_per_day.map(|n| n.to_string()),
        ),
        (
            "--max-usd-per-day",
            a.max_usd_per_day.map(|n| n.to_string()),
        ),
        (
            "--idle-exit-minutes",
            a.idle_exit_minutes.map(|n| n.to_string()),
        ),
    ] {
        if let Some(v) = v {
            args.push(format!("{flag}={v}"));
        }
    }
    args.extend(
        a.allowed_checks
            .iter()
            .map(|c| format!("--allow-check={c}")),
    );
    if a.allow_job_model {
        args.push("--allow-job-model".into());
    }
    args.extend(price.map(|p| price_args(&p)).unwrap_or_default());
    args
}

async fn deploy(a: DeployArgs, json: bool) -> Result<()> {
    // The machine has no prices of its own, so the model's goes with it.
    let prices = crate::costs_cmd::prices()?;
    if a.max_usd_per_day.is_some() {
        cloud_cmd::need_price(a.model.as_deref(), &prices)?;
    }
    let price = a.model.as_deref().and_then(|m| prices.get(m));
    let h = find(&a.on.name)?;
    let mut env = Vec::new();
    for k in &a.env {
        // The value comes from the environment, so it is in no argument
        // list and no shell history.
        let v = std::env::var(k).with_context(|| format!("{k} is not set here"))?;
        env.push((k.clone(), v));
    }
    // For the checks of the jobs it runs. They are looked up before the
    // machine is touched, so one that is gone stops this.
    let state = cloud_cmd::project_state(&a.on.repo, a.on.state_dir.clone())?;
    let for_checks = project_secrets(&state, For::Checks)?;
    SecretEnv::new(for_checks.clone()).map_err(|e| anyhow!(e))?;
    let here = secrets::names(&state, For::Checks, Place::Here).map_err(|e| anyhow!(e))?;
    let kept: Vec<String> = here
        .into_iter()
        .filter(|n| !for_checks.iter().any(|(k, _)| k == n))
        .collect();
    let p = h.probe().await?;
    // Before the machine gets anything: what does not run there should not
    // go there.
    let lacks = if a.any_machine {
        Vec::new()
    } else {
        crate::environment_cmd::before_moving(&a.on.repo, &h, &p).await?
    };
    let hand = cloud_cmd::handover(
        &a.on.repo,
        a.on.state_dir.clone(),
        &a.on.name,
        a.storage_path.as_deref(),
    )
    .await?;
    let id = format!("{}-{}", slug(&hand.name, 28), slug(&hand.project, 8));
    let dir = match &a.dir {
        Some(d) if d.starts_with('/') => d.clone(),
        Some(d) if p.os == "Windows" && d.as_bytes().get(1) == Some(&b':') => d.replace('\\', "/"),
        Some(d) => format!("{}/{}", p.home, d.trim_start_matches("~/")),
        None => format!("{}/director/{}", p.home, slug(&hand.name, 40)),
    };
    // Recorded before the machine gets anything, so whatever fails from here
    // on, `undeploy` can remove it and revoke the machine's token.
    let mut all = deployments(&hand.state)?;
    all.retain(|x| x.host != a.on.name);
    all.push(Deployed {
        host: a.on.name.clone(),
        id: id.clone(),
        dir: dir.clone(),
    });
    save_deployments(&hand.state, &all)?;
    if !json {
        say!("{} answers ({} {}).", h.describe(), p.os, p.arch);
    }
    if install(&h, &p, a.binary.as_deref()).await? && !json {
        say!("Director installed.");
    }
    // A runtime already there must not work in the copy while it changes.
    h.stop(&id).await?;
    env.splice(0..0, hand.env);
    env.extend(
        for_checks
            .into_iter()
            .map(|(n, v)| (format!("{GIVEN}{n}"), v)),
    );
    h.set_env(&id, &env).await?;
    let sent: Vec<&str> = env
        .iter()
        .map(|(k, _)| k.strip_prefix(GIVEN).unwrap_or(k))
        .collect();
    let out = h
        .director(
            &id,
            &[
                "cloud",
                "join",
                "-",
                "--repo",
                &dir,
                "--device",
                &a.on.name,
                "--no-save",
                "--json",
            ],
            format!("{}\n", hand.code).as_bytes(),
            Duration::from_secs(1800),
        )
        .await?;
    if out
        .stderr
        .contains(&director_vcs::VcsError::KeyMismatch.to_string())
    {
        bail!(
            "{dir} on {} holds another project. Give this one a folder of its own with `--dir`.",
            h.name
        );
    }
    if out.code != 0 {
        bail!("joining the project on {}: {}", h.name, out.stderr);
    }
    let joined: serde_json::Value = serde_json::from_slice(&out.stdout)
        .with_context(|| format!("{} answered something unexpected", h.name))?;
    let s = h
        .start(&Service {
            id,
            dir: dir.clone(),
            args: runtime_args(&a, price),
        })
        .await?;
    if !s.running {
        bail!("the runtime on {} stopped at once:\n{}", h.name, s.log);
    }
    if json {
        return print_json(&json!({
            "host": h.name, "dir": dir, "runtime": s, "sent": sent, "kept": kept,
            "cloud_version": joined["catch_up"]["cloud_version"], "lacks": lacks,
        }));
    }
    say!("The project is in {dir} and its runtime is running.");
    if !sent.is_empty() {
        say!(
            "{} now holds these credentials, readable by {} only: {}",
            h.name,
            p.user,
            sent.join(", ")
        );
    }
    for n in &kept {
        say!(
            "Its checks do not get {n}, which may not leave this computer (`director secrets \
             allow {n} --checks --machines`, then deploy again)."
        );
    }
    for l in &lacks {
        say!("It still lacks {l}.");
    }
    if a.allowed_checks.is_empty() {
        say!("No checks are allowed, so jobs that ask for one are refused (--allow-check).");
    }
    if !s.managed {
        say!("It does not start again by itself after the machine restarts.");
    }
    say!(
        "Queue work with `director cloud queue`; stop it with `director host stop {}`.",
        h.name
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_names_are_always_valid() {
        for (n, p) in [
            ("My App!", "prj_01ABC"),
            ("", ""),
            ("---", "x"),
            (
                "a-very-long-project-name-that-goes-on-and-on",
                "0123456789abcdef",
            ),
            ("\u{e9}t\u{e9}", "\u{e9}"),
        ] {
            let id = format!("{}-{}", slug(n, 28), slug(p, 8));
            assert!(host::valid_name(&id), "{id:?}");
        }
    }
}
