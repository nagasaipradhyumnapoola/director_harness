//! `director environment`: what a project needs from a machine (spec §70),
//! compared with this one or another, and set up after the user agreed.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand, ValueEnum};
use director_agents::{detect, shim};
use director_cloud::host::{Host, Probe};
use director_core::recipe::{self, ASKED, Lack, Machine, Recipe};
use director_core::secrets::{self, Place};
use director_core::skill_assist::printable;
use serde_json::json;

#[derive(Args)]
pub struct EnvironmentArgs {
    #[arg(long, default_value = ".", global = true)]
    repo: PathBuf,
    #[arg(long, global = true)]
    state_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: EnvironmentCommand,
}

#[derive(Subcommand)]
enum EnvironmentCommand {
    /// Write a first `.director/environment.toml` from the project's files.
    Init {
        #[arg(long)]
        json: bool,
    },
    /// Compare the project's needs with this machine, or with another.
    Check {
        /// A machine from `director host list`.
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Run the recipe's setup commands, after showing them.
    Setup {
        /// In the project's folder on this machine instead.
        #[arg(long)]
        host: Option<String>,
        /// Do not ask. The commands come with the repository: read them
        /// first.
        #[arg(long)]
        yes: bool,
        /// Hand this secret of the project to the commands (repeatable).
        /// They get no other, whatever the recipe asks for.
        /// On another machine it must be one that may go there.
        #[arg(long = "secret", value_name = "NAME")]
        secrets: Vec<String>,
        /// Run only if the recipe is still this one (`recipe::digest`):
        /// the one the user was shown.
        #[arg(long, value_name = "DIGEST")]
        expect: Option<String>,
    },
    /// Print the recipe in another format.
    Export { format: Format },
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Dockerfile,
    Devcontainer,
    /// User data for a new Debian or Ubuntu machine.
    CloudInit,
}

fn load(repo: &Path) -> Result<Recipe> {
    recipe::parse(&text(repo)?).map_err(|e| anyhow!(e))
}

fn text(repo: &Path) -> Result<String> {
    recipe::text(repo)
        .map_err(|e| anyhow!(e))?
        .with_context(|| {
            format!(
                "this project has no {}; `director environment init` writes a first one",
                recipe::FILE
            )
        })
}

/// What a tool here says about its version.
async fn asked(exe: &Path, arg: &str) -> String {
    let mut c = shim::command(exe, &[arg.to_owned()]);
    c.stdin(std::process::Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(20), c.output()).await {
        // Java answers on standard error.
        Ok(Ok(o)) => [o.stdout, o.stderr]
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .concat(),
        _ => String::new(),
    }
}

/// `name` here. Windows has `python` where others have `python3`.
async fn tool_here(name: &str) -> Option<String> {
    let names: &[&str] = match name {
        "python3" if cfg!(windows) => &["python3", "python"],
        n => &[n],
    };
    let mut found = None;
    for n in names {
        let Some(exe) = detect::which(n) else {
            continue;
        };
        let Some((_, arg)) = ASKED.iter().find(|(t, _)| t == n) else {
            return Some(String::new());
        };
        let said = asked(&exe, arg).await;
        if recipe::version_in(&said).is_some() {
            return Some(said);
        }
        // Windows' stand-in for Python is on PATH and only opens the Store.
        if !(cfg!(windows) && *n == "python3") {
            found = Some(said);
        }
    }
    found
}

async fn this_machine(r: &Recipe) -> Machine {
    let mut m = Machine {
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        cpus: std::thread::available_parallelism()
            .ok()
            .and_then(|n| u32::try_from(n.get()).ok()),
        ..Machine::default()
    };
    if r.gpu {
        let said = match detect::which("nvidia-smi") {
            Some(exe) => asked(&exe, "-L").await,
            None => String::new(),
        };
        m.gpu = Some(said.contains("GPU "));
    }
    for name in r.tools.keys() {
        if let Some(said) = tool_here(name).await {
            m.tools.insert(name.clone(), said);
        }
    }
    m
}

async fn that_machine(h: &Host, p: &Probe, r: &Recipe) -> Result<Machine> {
    let names: Vec<&str> = r.tools.keys().map(String::as_str).collect();
    let (gpu, tools) = h.tools(&names, ASKED).await?;
    Ok(Machine {
        os: match p.os.as_str() {
            "Linux" => "linux".to_owned(),
            "Darwin" => "macos".to_owned(),
            o => o.to_lowercase(),
        },
        arch: p.arch.clone(),
        // Zero is what a probe says when it could not find out.
        cpus: (p.cpus > 0).then_some(p.cpus),
        memory_mb: (p.memory_mb > 0).then_some(p.memory_mb),
        disk_free_mb: (p.disk_free_mb > 0).then_some(p.disk_free_mb),
        gpu: Some(gpu),
        tools,
    })
}

fn list(lacks: &[Lack]) -> String {
    lacks
        .iter()
        .map(|l| format!("\n  {}", printable(&l.to_string(), true)))
        .collect()
}

/// Before work moves to `h`: an error when the machine itself does not fit,
/// and the tools it still lacks otherwise.
pub async fn before_moving(repo: &Path, h: &Host, p: &Probe) -> Result<Vec<Lack>> {
    let Some(r) = recipe::load(repo).map_err(|e| anyhow!(e))? else {
        return Ok(Vec::new());
    };
    let lacks = r.check(&that_machine(h, p, &r).await?);
    let (tools, machine): (Vec<Lack>, Vec<Lack>) = lacks.into_iter().partition(|l| l.fixable);
    if !machine.is_empty() {
        bail!(
            "{} does not fit what {} asks for (--any-machine to go on):{}",
            h.name,
            recipe::FILE,
            list(&machine)
        );
    }
    Ok(tools)
}

/// Whether `h` can run a worker for the project as it is: nothing is
/// installed for one.
pub async fn can_work(repo: &Path, h: &Host) -> Result<()> {
    let Some(r) = recipe::load(repo).map_err(|e| anyhow!(e))? else {
        return Ok(());
    };
    let lacks = r.check(&that_machine(h, &h.probe().await?, &r).await?);
    if !lacks.is_empty() {
        bail!("it lacks what {} asks for:{}", recipe::FILE, list(&lacks));
    }
    Ok(())
}

pub async fn run(args: EnvironmentArgs) -> Result<()> {
    let repo = args
        .repo
        .canonicalize()
        .with_context(|| format!("repo {}", args.repo.display()))?;
    let repo = director_core::home::plain(&repo);
    match args.command {
        EnvironmentCommand::Init { json } => init(&repo, json).await,
        EnvironmentCommand::Check { host, json } => {
            let r = load(&repo)?;
            let m = match &host {
                Some(n) => {
                    let h = crate::host_cmd::find(n)?;
                    that_machine(&h, &h.probe().await?, &r).await?
                }
                None => this_machine(&r).await,
            };
            let lacks = r.check(&m);
            let name = host.as_deref().unwrap_or("This machine");
            if json {
                let v = json!({ "fits": lacks.is_empty(), "lacks": lacks });
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else if lacks.is_empty() {
                println!("{name} has what the project needs.");
            } else {
                println!("{name} lacks:{}", list(&lacks));
            }
            if !lacks.is_empty() {
                std::process::exit(1);
            }
            Ok(())
        }
        EnvironmentCommand::Setup {
            host,
            yes,
            secrets,
            expect,
        } => {
            let t = text(&repo)?;
            if expect.is_some_and(|d| d != recipe::digest(&t)) {
                bail!(
                    "{} changed after you looked at it; look at it again",
                    recipe::FILE
                );
            }
            let r = recipe::parse(&t).map_err(|e| anyhow!(e))?;
            let state = crate::state_dir(&repo, args.state_dir)?;
            setup(&repo, &state, &r, host.as_deref(), yes, &secrets).await
        }
        EnvironmentCommand::Export { format } => {
            let r = load(&repo)?;
            let text = match format {
                Format::Dockerfile => r.dockerfile(),
                Format::Devcontainer => r.devcontainer(),
                Format::CloudInit => Ok(r.cloud_init()),
            };
            print!("{}", text.map_err(|e| anyhow!(e))?);
            if matches!(format, Format::Dockerfile) && !repo.join(".dockerignore").exists() {
                eprintln!(
                    "note: there is no .dockerignore, so everything in the folder goes into the \
                     image, files such as .env too"
                );
            }
            Ok(())
        }
    }
}

async fn init(repo: &Path, json: bool) -> Result<()> {
    let p = recipe::place(repo).map_err(|e| anyhow!(e))?;
    if p.exists() {
        bail!("{} is already there", recipe::FILE);
    }
    let mut here = std::collections::BTreeMap::new();
    for t in [
        "node", "npm", "pnpm", "yarn", "bun", "cargo", "go", "uv", "python3",
    ] {
        if let Some(v) = tool_here(t).await.as_deref().and_then(recipe::version_in) {
            here.insert(t, v);
        }
    }
    let text = recipe::suggest(repo, |t| here.get(t).cloned());
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&p, text)?;
    if json {
        println!("{}", json!({ "wrote": recipe::FILE }));
    } else {
        println!("Wrote {}. Read it and change what is wrong.", recipe::FILE);
    }
    Ok(())
}

async fn setup(
    repo: &Path,
    state: &Path,
    r: &Recipe,
    host: Option<&str>,
    yes: bool,
    allowed: &[String],
) -> Result<()> {
    if r.setup.is_empty() {
        println!("The recipe has no setup commands.");
        return Ok(());
    }
    let there = match host {
        None => None,
        Some(n) => {
            let h = crate::host_cmd::find(n)?;
            let dir = crate::host_cmd::folder_on(state, n)?
                .with_context(|| format!("this project is not on {n}; deploy it first"))?;
            let p = h.probe().await?;
            before_moving(repo, &h, &p).await?;
            Some((h, dir))
        }
    };
    // All of it is the repository's choice, the variables too: some of them
    // make a program load code.
    let where_ = host.unwrap_or("this machine");
    println!("From {}, to run on {where_}:", recipe::FILE);
    for (k, v) in &r.env {
        println!("  {k}={}", printable(v, true));
    }
    for n in allowed {
        println!("  {n}=(your secret)");
    }
    for c in &r.setup {
        println!("  {}", printable(c, true));
    }
    // The recipe says what it would like. Only the user hands it over.
    for n in r.secrets.iter().filter(|n| !allowed.contains(n)) {
        println!(
            "It asks for the secret {n} and does not get it: add --secret with its name to hand \
             it over."
        );
    }
    if !yes && !crate::machine_cmd::confirm("Run this?") {
        bail!("nothing was run");
    }
    let env: Vec<(String, String)> = r.env.clone().into_iter().collect();
    let place = if there.is_some() {
        Place::Machine
    } else {
        Place::Here
    };
    let keys = director_providers::keys::default_store();
    let handed = allowed
        .iter()
        .map(|n| secrets::one(state, keys.as_ref(), n, place).map_err(|e| anyhow!(e)))
        .collect::<Result<Vec<_>>>()?;
    for c in &r.setup {
        println!("> {}", printable(c, true));
        let status = match &there {
            Some((h, dir)) => {
                let mut argv = vec!["env".to_owned()];
                argv.extend(env.iter().map(|(k, v)| format!("{k}={v}")));
                argv.extend(["sh", "-c", c].map(str::to_owned));
                // Not in the arguments, which others there could read.
                let lent = h.lend(&handed).await?;
                h.terminal(Some(dir), &argv, lent.as_deref(), None, None)?
                    .status()
                    .await?
            }
            None => {
                let mut cmd = shell(c);
                // The variables that give Director's checks their secrets.
                for n in director_tools::given_names() {
                    cmd.env_remove(n);
                }
                cmd.current_dir(repo)
                    .envs(env.clone())
                    .envs(handed.clone())
                    .status()
                    .await?
            }
        };
        if !status.success() {
            bail!(
                "`{}` ended with exit code {}; what comes after it was not run",
                printable(c, true),
                status.code().unwrap_or(-1)
            );
        }
    }
    println!("The project is set up on {where_}.");
    Ok(())
}

/// `command` in this system's shell, on this terminal.
fn shell(command: &str) -> tokio::process::Command {
    #[cfg(windows)]
    {
        // As typed: cmd.exe does not know Rust's way of quoting.
        let mut c = tokio::process::Command::new("cmd");
        c.raw_arg(format!("/D /S /C \"{command}\""));
        c
    }
    #[cfg(not(windows))]
    {
        let mut c = tokio::process::Command::new("sh");
        c.args(["-c", command]);
        c
    }
}
