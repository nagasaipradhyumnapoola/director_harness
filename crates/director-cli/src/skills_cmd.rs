//! `director skills`: the skill library (spec §36, §37, §39).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand, ValueEnum};
use director_core::skills::{self, Library, Scope, Settings};
use serde_json::json;

#[derive(Args)]
pub struct SkillsArgs {
    #[command(subcommand)]
    pub command: SkillsCommand,
    #[arg(long, default_value = ".", global = true)]
    pub repo: PathBuf,
    /// Include this agent CLI's own skills (agent scope).
    #[arg(long, global = true)]
    pub agent: Option<String>,
    #[arg(long, global = true)]
    pub json: bool,
}

/// Where an import goes, or a removal comes from.
#[derive(Clone, Copy, ValueEnum)]
pub enum Into {
    /// `~/.director/skills`, for every project.
    Global,
    /// `.director/skills` in the repository, shared through git.
    Project,
    /// `~/.director/agent-skills/<agent>` (needs --agent).
    Agent,
}

#[derive(Subcommand)]
pub enum SkillsCommand {
    /// Every skill Director can see for this project, with its scope and state.
    List,
    /// One skill: where it came from, its files and scripts, its instructions.
    Show { name: String },
    /// Import from a folder or a git URL. The whole package is kept; its
    /// scripts are recorded, never run or made executable.
    Import {
        source: String,
        /// Subfolder of the source that holds the package(s).
        #[arg(long)]
        path: Option<String>,
        #[arg(long, value_enum, default_value = "global")]
        into: Into,
    },
    /// Delete an installed skill.
    Remove {
        name: String,
        #[arg(long, value_enum, default_value = "global")]
        from: Into,
    },
    /// Never route it (it can still be activated by name with --skill).
    Disable {
        name: String,
        /// For this project only.
        #[arg(long)]
        project: bool,
    },
    Enable {
        name: String,
        #[arg(long)]
        project: bool,
    },
    /// Activate it on every task in this project (or, with --global, everywhere).
    Pin {
        name: String,
        #[arg(long)]
        global: bool,
    },
    Unpin {
        name: String,
        #[arg(long)]
        global: bool,
    },
    /// Never use it in this project (or, with --global, anywhere).
    Exclude {
        name: String,
        #[arg(long)]
        global: bool,
    },
    Include {
        name: String,
        #[arg(long)]
        global: bool,
    },
    /// Trust this repository's project skills as they are now. They are its
    /// authors' instructions to the agent, so they are not used until you do.
    Trust,
    /// Which skills the router would choose for a task, and why.
    Route { objective: String },
}

fn require_home() -> Result<PathBuf> {
    director_core::home::director_home()
        .context("no home directory for the skill library; set DIRECTOR_HOME")
}

fn root(into: Into, repo: &Path, agent: Option<&str>) -> Result<PathBuf> {
    Ok(match into {
        Into::Global => skills::global_root(&require_home()?),
        Into::Project => skills::project_root(repo),
        Into::Agent => skills::agent_root(
            &require_home()?,
            agent.context("--into agent / --from agent needs --agent <name>")?,
        ),
    })
}

/// Changes one set in a scope's settings, checking the skill exists.
fn set(
    lib: &Library,
    name: &str,
    at: &Path,
    on: bool,
    pick: fn(&mut Settings) -> &mut std::collections::BTreeSet<String>,
) -> Result<()> {
    if lib.get(name).is_none() {
        bail!("no skill named `{name}` (see `director skills list`)");
    }
    let mut s = Settings::load(at);
    if on {
        pick(&mut s).insert(name.to_owned());
    } else {
        pick(&mut s).remove(name);
    }
    s.save(at)
        .with_context(|| format!("saving {}", at.join(skills::SETTINGS_FILE).display()))
}

pub fn run(args: SkillsArgs) -> Result<()> {
    let repo = args.repo.clone();
    let agent = args.agent.as_deref();
    let home = director_core::home::director_home();
    let lib = Library::load(home.as_deref(), &repo, agent, &[]);
    let project_settings = skills::project_root(&repo);
    let global_settings = || require_home().map(|h| skills::global_root(&h));
    let settings_root = |global: bool| -> Result<PathBuf> {
        if global {
            global_settings()
        } else {
            Ok(project_settings.clone())
        }
    };
    match args.command {
        SkillsCommand::List => list(&lib, args.json),
        SkillsCommand::Show { name } => show(&lib, &name, args.json),
        SkillsCommand::Import { source, path, into } => {
            let dest = root(into, &repo, agent)?;
            let names =
                skills::import(&source, &dest, path.as_deref()).map_err(anyhow::Error::msg)?;
            for n in &names {
                println!("imported {n} into {}", dest.join(n).display());
            }
            if matches!(into, Into::Project) {
                println!("project skills are used once trusted: `director skills trust`");
            }
            Ok(())
        }
        SkillsCommand::Remove { name, from } => {
            let dir =
                skills::remove(&root(from, &repo, agent)?, &name).map_err(anyhow::Error::msg)?;
            println!("removed {}", dir.display());
            Ok(())
        }
        SkillsCommand::Disable { name, project } => {
            set(&lib, &name, &settings_root(!project)?, true, |s| {
                &mut s.disabled
            })
        }
        SkillsCommand::Enable { name, project } => {
            set(&lib, &name, &settings_root(!project)?, false, |s| {
                &mut s.disabled
            })
        }
        SkillsCommand::Pin { name, global } => {
            set(&lib, &name, &settings_root(global)?, true, |s| {
                &mut s.pinned
            })
        }
        SkillsCommand::Unpin { name, global } => {
            set(&lib, &name, &settings_root(global)?, false, |s| {
                &mut s.pinned
            })
        }
        SkillsCommand::Exclude { name, global } => {
            set(&lib, &name, &settings_root(global)?, true, |s| {
                &mut s.excluded
            })
        }
        SkillsCommand::Include { name, global } => {
            set(&lib, &name, &settings_root(global)?, false, |s| {
                &mut s.excluded
            })
        }
        SkillsCommand::Trust => {
            let h = require_home()?;
            lib.trust(&h)
                .with_context(|| format!("recording trust in {}", h.display()))?;
            let n = lib
                .skills
                .iter()
                .filter(|s| s.scope == Scope::Project)
                .count();
            println!("trusted {n} project skill(s) in {}", repo.display());
            Ok(())
        }
        SkillsCommand::Route { objective } => {
            let twin = director_core::twin::load(&repo.join(".director"));
            let r = lib.route(&objective, twin.as_ref(), &[], 3);
            if args.json {
                let sel: Vec<_> = r
                    .selected
                    .iter()
                    .map(|s| json!({"name": s.name, "reason": s.reason}))
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({"selected": sel, "notes": r.notes}))?
                );
                return Ok(());
            }
            if r.selected.is_empty() {
                println!("no skill matches");
            }
            for s in &r.selected {
                println!("{}  ({})", s.name, s.reason);
            }
            for n in &r.notes {
                println!("note: {n}");
            }
            Ok(())
        }
    }
}

fn list(lib: &Library, json: bool) -> Result<()> {
    if json {
        let rows: Vec<_> = lib
            .skills
            .iter()
            .map(|s| json!({"skill": s, "status": lib.status(s)}))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "skills": rows,
                "shadowed": lib.shadowed.iter().map(|s| json!({"name": s.name, "scope": s.scope})).collect::<Vec<_>>(),
                "problems": lib.problems,
                "project_trusted": lib.project_trusted,
            }))?
        );
        return Ok(());
    }
    if lib.skills.is_empty() && lib.problems.is_empty() {
        println!("no skills; `director skills import <folder or git URL>` adds one");
    }
    for s in &lib.skills {
        let st = lib.status(s);
        let mut flags = Vec::new();
        if st.pinned {
            flags.push("pinned");
        }
        if st.disabled {
            flags.push("disabled");
        }
        if st.excluded {
            flags.push("excluded");
        }
        if !st.trusted {
            flags.push("not trusted");
        }
        let flags = if flags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", flags.join(", "))
        };
        println!("{} ({}){flags}", s.name, s.scope.as_str());
        println!(
            "  {}",
            director_core::prompt::first_line(&s.description, 100)
        );
    }
    for s in &lib.shadowed {
        println!(
            "shadowed: the {} copy of {} is not used; a higher scope has one",
            s.scope.as_str(),
            s.name
        );
    }
    for p in &lib.problems {
        println!("problem: {p}");
    }
    Ok(())
}

fn show(lib: &Library, name: &str, json: bool) -> Result<()> {
    let s = lib
        .get(name)
        .with_context(|| format!("no skill named `{name}`"))?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(
                &json!({"skill": s, "status": lib.status(s), "instructions": s.body})
            )?
        );
        return Ok(());
    }
    println!("{} ({}) in {}", s.name, s.scope.as_str(), s.dir.display());
    println!("{}", s.description);
    if let Some(l) = &s.license {
        println!("license: {l}");
    }
    if let Some(p) = &s.source {
        println!(
            "source: {}{} (imported {})",
            p.source,
            p.revision
                .as_deref()
                .map(|r| format!(" at {}", &r[..r.len().min(12)]))
                .unwrap_or_default(),
            p.imported_at.format("%Y-%m-%d")
        );
    }
    if !s.keywords.is_empty() {
        println!("keywords: {}", s.keywords.join(", "));
    }
    if !s.languages.is_empty() {
        println!("languages: {}", s.languages.join(", "));
    }
    if !s.files.is_empty() {
        println!("files: {}", s.files.join(", "));
    }
    if !s.scripts.is_empty() {
        println!(
            "scripts (never run by Director; the agent may read them): {}",
            s.scripts.join(", ")
        );
    }
    println!("\n{}", s.body);
    Ok(())
}
