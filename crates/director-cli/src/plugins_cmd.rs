//! `director plugins`: views, commands and themes that others wrote (row
//! O-J05).

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand};
use director_core::home;
use director_core::plugins::{self, Installed, Looked, Manifest, May};

#[derive(Args)]
pub struct PluginsArgs {
    #[command(subcommand)]
    action: Option<Action>,
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand)]
enum Action {
    /// Installs one from a folder or a Git address, after it said what the
    /// plugin adds and may do. `address#v1.2` takes a tag, a branch or a
    /// commit, `address#v1.2:folder` a folder in it.
    Add {
        from: String,
        /// Without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Looks for a newer version where the plugin is from.
    Update {
        id: String,
        #[arg(long)]
        yes: bool,
    },
    /// Goes back to the version before.
    Back {
        id: String,
    },
    On {
        id: String,
    },
    Off {
        id: String,
    },
    Remove {
        id: String,
    },
    /// Says what is wrong with the plugin in a folder, for who writes one.
    Check {
        #[arg(default_value = ".")]
        folder: PathBuf,
    },
}

fn what_it_adds(m: &Manifest) -> String {
    let mut out = String::new();
    let mut line = |what: &str, names: Vec<String>| {
        if !names.is_empty() {
            out.push_str(&format!("  {what}: {}\n", names.join(", ")));
        }
    };
    line("views", m.views.iter().map(|v| v.name.clone()).collect());
    let commands = m.commands.iter();
    line(
        "commands",
        commands
            .map(|c| match &c.run {
                Some(r) => format!("{} (runs {r})", c.name),
                None => c.name.clone(),
            })
            .collect(),
    );
    line("terminal themes", m.themes.clone());
    line("may", m.may.iter().map(|x| words(*x).to_owned()).collect());
    out
}

const fn words(m: May) -> &'static str {
    match m {
        May::Files => "read the project's files",
        May::Agents => "see the project's agents and their tasks",
    }
}

fn say(l: &Looked) {
    let m = &l.manifest;
    let by = if m.publisher.is_empty() {
        String::new()
    } else {
        format!(", by {}", m.publisher)
    };
    println!("{} {}{by}", m.name, m.version);
    if !m.description.is_empty() {
        println!("  {}", m.description);
    }
    print!("{}", what_it_adds(m));
    println!("  from {}", l.origin.from);
    if let Some(c) = &l.origin.commit {
        println!("  commit {c}");
    }
    if let Some(v) = &l.now {
        println!("  installed now: {v}");
    }
}

fn install(home: &std::path::Path, from: &str, yes: bool, json: bool) -> Result<()> {
    let e = |s: String| anyhow!(s);
    let l = plugins::look(home, from).map_err(e)?;
    if l.same {
        if json {
            println!("{}", serde_json::json!({ "same": true }));
        } else {
            println!(
                "{} {} is installed already.",
                l.manifest.name, l.manifest.version
            );
        }
        return Ok(());
    }
    if !json {
        say(&l);
    }
    if !yes && !crate::machine_cmd::confirm("Install it?") {
        bail!("not installed; pass --yes to install without being asked");
    }
    let p = plugins::add(home, &l.origin.digest).map_err(e)?;
    told(&p, json)
}

fn told(p: &Installed, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string(p)?);
        return Ok(());
    }
    let (name, version) = p
        .manifest
        .as_ref()
        .map_or((p.id.as_str(), ""), |m| (&m.name, &m.version));
    let on = if p.on { "on" } else { "off" };
    println!("{:<16} {name} {version} ({on})", p.id);
    if let Some(b) = &p.broken {
        println!("  cannot be used: {b}");
    }
    Ok(())
}

pub fn run(args: PluginsArgs) -> Result<()> {
    let home = home::director_home()
        .context("no home directory for Director's state; set DIRECTOR_HOME")?;
    let e = |s: String| anyhow!(s);
    let p = match args.action {
        None => {
            let all = plugins::all(&home).map_err(e)?;
            if args.json {
                println!("{}", serde_json::to_string(&all)?);
            } else if all.is_empty() {
                println!("No plugins. Add one: director plugins add FOLDER-OR-GIT-ADDRESS");
            }
            for p in all.iter().filter(|_| !args.json) {
                told(p, false)?;
            }
            return Ok(());
        }
        Some(Action::Add { from, yes }) => return install(&home, &from, yes, args.json),
        Some(Action::Update { id, yes }) => {
            let all = plugins::all(&home).map_err(e)?;
            let p = all.into_iter().find(|p| p.id == id);
            let p = p.ok_or_else(|| anyhow!("no plugin is called {id}"))?;
            return install(&home, &p.origin.from, yes, args.json);
        }
        Some(Action::Check { folder }) => {
            let m = plugins::manifest(&folder).map_err(e)?;
            if args.json {
                println!("{}", serde_json::to_string(&m)?);
            } else {
                println!(
                    "{} {} is fine.\n{}",
                    m.name,
                    m.version,
                    what_it_adds(&m).trim_end()
                );
            }
            return Ok(());
        }
        Some(Action::Back { id }) => plugins::back(&home, &id).map_err(e)?,
        Some(Action::On { id }) => plugins::set_on(&home, &id, true).map_err(e)?,
        Some(Action::Off { id }) => plugins::set_on(&home, &id, false).map_err(e)?,
        Some(Action::Remove { id }) => {
            plugins::remove(&home, &id).map_err(e)?;
            if args.json {
                println!("{}", serde_json::json!({ "removed": id }));
            } else {
                println!("Removed {id}.");
            }
            return Ok(());
        }
    };
    told(&p, args.json)
}
