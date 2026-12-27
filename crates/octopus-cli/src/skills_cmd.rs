//! `octopus skills`: the skill library (spec §36, §37, §39).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand, ValueEnum};
use octopus_core::skills::{self, Library, Scope, Settings};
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
    /// `~/.octopus/skills`, for every project.
    Global,
    /// `.octopus/skills` in the repository, shared through git.
    Project,
    /// `~/.octopus/agent-skills/<agent>` (needs --agent).
    Agent,
}

#[derive(Subcommand)]
pub enum SkillsCommand {
    /// Every skill Octopus can see for this project, with its scope and state.
    List,
    /// One skill: where it came from, its files and scripts, its instructions.
    Show { name: String },
    /// Print the skill that teaches agents `octopus chat`, `browser` and the
    /// other commands: save it as `octopus/SKILL.md` where yours look for
    /// skills.
    Guide,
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
    /// How tasks in this project went with and without each skill: verified
    /// rates, diagnosed failures, token cost, per version. Measured from the
    /// journal, never from a model's opinion.
    Stats {
        /// Octopus's state folder (default: this repository's folder in the
        /// Octopus home).
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Ask the Skill Assistant: a conversation of its own, with its own
    /// model and budget, that can inspect, compare, measure and propose
    /// changes to the library. Every change asks you first.
    Assist {
        request: String,
        /// Its model, `preset/model`.
        #[arg(long)]
        model: String,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long, default_value_t = 20)]
        max_turns: u32,
        /// Input plus output tokens over the whole conversation.
        #[arg(long, default_value_t = 300_000)]
        max_tokens: u64,
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
}

fn require_home() -> Result<PathBuf> {
    octopus_core::home::octopus_home()
        .context("no home directory for the skill library; set OCTOPUS_HOME")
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
        bail!("no skill named `{name}` (see `octopus skills list`)");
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

fn pct(n: u32, of: u32) -> String {
    if of == 0 {
        "-".into()
    } else {
        format!("{:.0}%", f64::from(n) * 100.0 / f64::from(of))
    }
}

async fn stats(repo: &Path, state_dir: Option<PathBuf>, json_out: bool) -> Result<()> {
    let db = octopus_contracts::before::journal(&crate::state_dir(repo, state_dir)?);
    let runs = octopus_core::journal::Journal::open(&db)
        .await?
        .skill_runs()
        .await?;
    let st = skills::stats(&runs);
    if json_out {
        println!("{}", serde_json::to_string_pretty(&st)?);
        return Ok(());
    }
    if st.is_empty() {
        println!("no finished task in this project used a skill yet");
        return Ok(());
    }
    println!(
        "{:<24} {:>6} {:>9} {:>8} {:>9} {:>8}  note",
        "skill", "with", "verified", "without", "verified", "tokens"
    );
    for s in &st {
        println!(
            "{:<24} {:>6} {:>9} {:>8} {:>9} {:>8}  {}",
            s.name,
            s.tasks_with,
            pct(s.verified_with, s.tasks_with),
            s.tasks_without,
            pct(s.verified_without, s.tasks_without),
            s.avg_tokens,
            if s.comparable() {
                String::new()
            } else {
                format!("fewer than {} tasks on a side", skills::MIN_COMPARE)
            }
        );
        if s.versions.len() > 1 {
            for v in &s.versions {
                println!(
                    "    version {}: {} task(s), {} verified",
                    v.version,
                    v.tasks,
                    pct(v.verified, v.tasks)
                );
            }
        }
    }
    println!(
        "\n\"without\" is every other finished task here, not a controlled trial; \
         rerun the same task with --no-context to compare directly."
    );
    Ok(())
}

fn confirm(change: &octopus_core::skill_assist::Change) -> bool {
    use std::io::{BufRead, IsTerminal, Write};
    let what = change.describe();
    if !std::io::stdin().is_terminal() {
        eprintln!("proposed: {what} (declined: no terminal to confirm on)");
        return false;
    }
    eprint!("The Skill Assistant proposes to {what}.\nApply? [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim(), "y" | "Y" | "yes")
}

pub async fn run(args: SkillsArgs) -> Result<()> {
    match &args.command {
        SkillsCommand::Stats { state_dir } => {
            return stats(&args.repo, state_dir.clone(), args.json).await;
        }
        SkillsCommand::Assist {
            request,
            model,
            base_url,
            max_turns,
            max_tokens,
            state_dir,
        } => {
            let state = crate::state_dir(&args.repo, state_dir.clone())?;
            let provider = crate::costs_cmd::metered(
                model,
                base_url.as_deref(),
                octopus_core::spending::By::Skills,
                &state,
            )?;
            let db = octopus_contracts::before::journal(&state);
            let runs = octopus_core::journal::Journal::open(&db)
                .await?
                .skill_runs()
                .await?;
            let env = octopus_core::skill_assist::AssistEnv {
                home: require_home()?,
                repo: args.repo.clone(),
                agent: args.agent.clone(),
                runs,
            };
            let budget = octopus_core::skill_assist::AssistBudget {
                max_turns: *max_turns,
                max_total_tokens: *max_tokens,
                ..Default::default()
            };
            let out =
                octopus_core::skill_assist::assist(&provider, request, &env, budget, &mut confirm)
                    .await;
            if !out.reply.is_empty() {
                println!(
                    "{}",
                    octopus_core::skill_assist::printable(out.reply.trim(), true)
                );
            }
            for a in &out.applied {
                eprintln!("applied: {a}");
            }
            for d in &out.declined {
                eprintln!("declined: {d}");
            }
            eprintln!(
                "{} model call(s), {} tokens in, {} out{}",
                out.usage.model_calls,
                out.usage.tokens_in,
                out.usage.tokens_out,
                crate::costs_cmd::about(out.usage.cost_usd_estimate)
            );
            if let Some(why) = out.stopped {
                bail!("{why}");
            }
            return Ok(());
        }
        _ => {}
    }
    run_library(args)
}

fn run_library(args: SkillsArgs) -> Result<()> {
    let repo = args.repo.clone();
    let agent = args.agent.as_deref();
    let home = octopus_core::home::octopus_home();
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
        SkillsCommand::Guide => {
            print!("{}", include_str!("../../../skills/octopus/SKILL.md"));
            Ok(())
        }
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
                println!("project skills are used once trusted: `octopus skills trust`");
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
        SkillsCommand::Stats { .. } | SkillsCommand::Assist { .. } => {
            unreachable!("handled in run")
        }
        SkillsCommand::Route { objective } => {
            let twin = crate::state_path(&repo, None)
                .ok()
                .and_then(|d| octopus_core::twin::load(&d));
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
        println!("no skills; `octopus skills import <folder or git URL>` adds one");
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
            octopus_core::prompt::first_line(&s.description, 100)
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
            "scripts (never run by Octopus; the agent may read them): {}",
            s.scripts.join(", ")
        );
    }
    println!("\n{}", s.body);
    Ok(())
}
