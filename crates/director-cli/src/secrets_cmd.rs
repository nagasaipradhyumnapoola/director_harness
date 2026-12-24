//! `director secrets`: a project's environment variables, kept in the OS
//! keychain (O-B06).

use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand};
use director_core::secrets::{self, For, Place, Who};
use director_providers::keys::default_store;
use director_tools::SecretEnv;

#[derive(Args)]
pub struct SecretsArgs {
    #[arg(long, default_value = ".", global = true)]
    repo: PathBuf,
    #[arg(long, global = true)]
    state_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: SecretsCommand,
}

/// Who gets a secret besides the shells you open.
#[derive(Args, Clone, Copy)]
struct WhoArgs {
    /// Agents you start in a terminal. An agent may send what it reads to
    /// its model's provider.
    #[arg(long)]
    agents: bool,
    /// The commands that check work (`--check`), also in runs nobody
    /// watches. They run code the model wrote, so give them a test account,
    /// not the real one. The values are hidden in what the checks print.
    #[arg(long)]
    checks: bool,
    /// The same on your other machines: runtimes you deploy, the
    /// Orchestrator's workers and terminals there. The value then leaves
    /// this computer.
    #[arg(long)]
    machines: bool,
}

impl WhoArgs {
    const fn who(self) -> Who {
        Who {
            agents: self.agents,
            checks: self.checks,
            machines: self.machines,
        }
    }
}

fn describe(w: Who) -> String {
    let mut v = vec!["shells"];
    if w.agents {
        v.push("agents");
    }
    if w.checks {
        v.push("checks");
    }
    let place = if w.machines {
        "here and on your machines"
    } else {
        "only here"
    };
    format!("{}; {place}", v.join(", "))
}

/// What the project's checks get at `place`.
pub fn for_checks(state: &Path, place: Place) -> Result<SecretEnv> {
    secrets::for_checks(state, default_store().as_ref(), place).map_err(|e| anyhow!(e))
}

/// Machines that were given secrets keep what they got.
fn copies(state: &Path, name: &str) -> Result<()> {
    for d in crate::host_cmd::deployments(state)? {
        println!(
            "{} keeps what it has of {name} until you deploy to it again",
            d.host
        );
    }
    Ok(())
}

#[derive(Subcommand)]
enum SecretsCommand {
    /// The names, and who gets them. Never the values.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Store a secret. The value is asked for, or read from standard input;
    /// it is not an argument, since other programs can see those.
    Set {
        name: String,
        /// Without any of these, a secret that exists keeps who gets it.
        #[command(flatten)]
        who: WhoArgs,
        /// Copy the value from this environment variable.
        #[arg(long, conflicts_with = "reference")]
        from_env: Option<String>,
        /// Keep no value here: fetch it each time from 1Password
        /// (`op://vault/item/field`, with `op`) or AWS Secrets Manager
        /// (`aws-sm://secret-id`, or `#key` for one key of a JSON secret,
        /// with `aws`), signed in as you are.
        #[arg(long)]
        reference: Option<String>,
    },
    /// Say who gets a secret that exists: exactly who is named here, and
    /// your own shells.
    Allow {
        name: String,
        #[command(flatten)]
        who: WhoArgs,
    },
    /// Delete a secret from the keychain.
    Remove { name: String },
    /// Run a command with the project's secrets in its environment.
    Run {
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
}

pub fn read_value(name: &str, from_env: Option<&str>) -> Result<String> {
    if let Some(var) = from_env {
        return std::env::var(var).with_context(|| format!("reading {var}"));
    }
    if std::io::stdin().is_terminal() {
        return Ok(rpassword::prompt_password(format!("{name} (hidden): "))?);
    }
    let mut v = String::new();
    std::io::stdin().lock().read_to_string(&mut v)?;
    // `echo` and here-strings add one; what is inside the value stays.
    let end = v.trim_end_matches(['\r', '\n']).len();
    v.truncate(end);
    Ok(v)
}

pub async fn run(args: SecretsArgs) -> Result<()> {
    let repo = args
        .repo
        .canonicalize()
        .with_context(|| format!("repo {}", args.repo.display()))?;
    let state = crate::state_dir(&repo, args.state_dir)?;
    match args.command {
        SecretsCommand::List { json } => {
            let all = secrets::list(&state).map_err(|e| anyhow!(e))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&all)?);
            } else if all.is_empty() {
                println!("no secrets; add one with `director secrets set NAME`");
            }
            for s in all.iter().filter(|_| !json) {
                match &s.from {
                    Some(r) => println!("{}  ({}; from {r})", s.name, describe(s.who)),
                    None => println!("{}  ({})", s.name, describe(s.who)),
                }
            }
        }
        SecretsCommand::Set {
            name,
            who,
            from_env,
            reference: Some(r),
        } => {
            let _ = from_env;
            let keys = default_store();
            let who = Some(who.who()).filter(|w| *w != Who::default());
            let who =
                secrets::set_from(&state, keys.as_ref(), &name, &r, who).map_err(|e| anyhow!(e))?;
            println!("{name} is read from {r} each time ({})", describe(who));
            if who.machines {
                copies(&state, &name)?;
            }
        }
        SecretsCommand::Set {
            name,
            who,
            from_env,
            reference: None,
        } => {
            let value = read_value(&name, from_env.as_deref())?;
            let keys = default_store();
            let who = Some(who.who()).filter(|w| *w != Who::default());
            let who = secrets::set(&state, keys.as_ref(), &name, Some(&value), who)
                .map_err(|e| anyhow!(e))?;
            println!("{name} stored in {} ({})", keys.describe(), describe(who));
            if who.machines {
                copies(&state, &name)?;
            }
        }
        SecretsCommand::Allow { name, who } => {
            let had = secrets::list(&state).map_err(|e| anyhow!(e))?;
            let had = had.iter().any(|s| s.name == name && s.who.machines);
            let keys = default_store();
            let who = secrets::set(&state, keys.as_ref(), &name, None, Some(who.who()))
                .map_err(|e| anyhow!(e))?;
            println!("{name}: {}", describe(who));
            if had || who.machines {
                copies(&state, &name)?;
            }
        }
        SecretsCommand::Remove { name } => {
            if !secrets::remove(&state, default_store().as_ref(), &name).map_err(|e| anyhow!(e))? {
                bail!("no secret called {name}");
            }
            println!("{name} deleted");
            copies(&state, &name)?;
        }
        SecretsCommand::Run { command } => {
            let env = secrets::env(&state, default_store().as_ref(), For::User, Place::Here)
                .map_err(|e| anyhow!(e))?;
            let (program, rest) = command.split_first().context("no command")?;
            // Finds `npm.cmd` and the like, which Windows does not by itself.
            let exe =
                director_agents::detect::which(program).unwrap_or_else(|| PathBuf::from(program));
            let status = director_agents::shim::command(&exe, rest)
                .envs(env)
                .status()
                .await
                .with_context(|| format!("starting {program}"))?;
            if !status.success() {
                std::process::exit(status.code().unwrap_or(255));
            }
        }
    }
    Ok(())
}
