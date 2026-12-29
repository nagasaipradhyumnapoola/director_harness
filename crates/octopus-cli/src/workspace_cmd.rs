//! `octopus workspace`: workspaces as git worktrees (ADR-043).

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use clap::{Args, Subcommand};
use octopus_connect::landing::{Landing, Lanes};
use octopus_core::{groups, together, workspace_machines as machines, worktrees};
use serde_json::json;

use crate::rented::{self, Place};

#[derive(Debug, Args)]
pub struct WorkspaceArgs {
    #[command(subcommand)]
    command: WorkspaceCommand,
    /// The project's folder (a git repository).
    #[arg(long, global = true, default_value = ".")]
    repo: PathBuf,
    /// Print JSON.
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Debug, Subcommand)]
enum WorkspaceCommand {
    /// A new workspace: a git worktree on its own branch, with the files
    /// and folders `.octopus/workspace.toml` names.
    New {
        name: String,
        /// Branch, tag or commit to start from (default: the current one).
        #[arg(long)]
        from: Option<String>,
        /// Go on with this branch, which is there already, here or on a
        /// remote, instead of making one. It stays when the workspace goes.
        #[arg(long, conflicts_with_all = ["from", "with", "group"])]
        branch: Option<String>,
        /// Another repository the task is over as well; may be given again.
        /// Their workspaces lie in one folder, and land together or not at
        /// all.
        #[arg(long, value_name = "FOLDER", conflicts_with = "from")]
        with: Vec<PathBuf>,
        /// The others of a saved group this repository is in, as with
        /// --with.
        #[arg(long, value_name = "NAME", conflicts_with = "from")]
        group: Option<String>,
        /// Give it a machine of its own, one of `[[machines]]` in
        /// `.octopus/workspace.toml`.
        #[arg(long, value_name = "NAME", conflicts_with_all = ["with", "group"])]
        machine: Option<String>,
    },
    /// The machines that workspaces have for themselves.
    Machine {
        #[command(subcommand)]
        command: MachineCommand,
    },
    /// Repositories that tasks are often over, saved by name.
    Group {
        #[command(subcommand)]
        command: GroupCommand,
    },
    /// The project's workspaces.
    List,
    /// Removes a workspace. Its branch goes too when it holds nothing that
    /// is not merged.
    Remove {
        name: String,
        /// Keep the branch even when it is merged.
        #[arg(long)]
        keep_branch: bool,
        /// Remove it with changes in it, or after an archive command failed.
        #[arg(long)]
        force: bool,
    },
    /// What each workspace changed, and which of them collide.
    Status,
    /// Brings a workspace's work into the project's branch: merged, checked,
    /// and only when it collides with nothing.
    Land {
        name: String,
        /// For what its agent left uncommitted.
        #[arg(long, short)]
        message: Option<String>,
    },
    /// Shows the commands of `.octopus/workspace.toml`; with --yes, lets
    /// them run in new workspaces until the file changes.
    Trust {
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
enum MachineCommand {
    /// Which workspaces have one, and how it is.
    List,
    /// Makes one for a workspace, as `[[machines]]` in
    /// `.octopus/workspace.toml` says, and brings the work there.
    Create { workspace: String, recipe: String },
    /// Brings the work here and stops the machine for a while.
    Suspend { workspace: String },
    /// Starts it again; also one where something went wrong.
    Resume { workspace: String },
    /// Brings the work here and ends the machine.
    Destroy {
        workspace: String,
        /// End it even when its work cannot be brought here. What is only
        /// there is lost.
        #[arg(long)]
        force: bool,
    },
    /// Takes it off the list without ending it, as when it is gone at its
    /// provider already. One that is not goes on costing money.
    Forget { workspace: String },
    /// Brings what is on the machine into the workspace here.
    Get { workspace: String },
    /// Brings what landing made of the work, and the newest project, to the
    /// machine.
    Put { workspace: String },
}

async fn machine(place: &Place, json: bool, c: MachineCommand) -> Result<()> {
    let e = |s: String| anyhow!(s);
    let r = match c {
        MachineCommand::List => {
            let all = machines::seen(&place.state).map_err(e)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&all)?);
            } else if all.is_empty() {
                println!("No workspace has a machine of its own.");
            }
            for r in all.iter().filter(|_| !json) {
                show(r);
            }
            return Ok(());
        }
        MachineCommand::Create { workspace, recipe } => place.create(&workspace, &recipe).await?,
        MachineCommand::Suspend { workspace } => place.suspend(&workspace).await?,
        MachineCommand::Resume { workspace } => place.resume(&workspace).await?,
        MachineCommand::Get { workspace } => place.get(&workspace).await?,
        MachineCommand::Put { workspace } => place.put(&workspace).await?,
        MachineCommand::Forget { workspace } => {
            place.forget(&workspace).await?;
            if json {
                println!("{}", json!({ "forgotten": workspace }));
            } else {
                println!("The machine of {workspace} is forgotten. Nothing ended it.");
            }
            return Ok(());
        }
        MachineCommand::Destroy { workspace, force } => {
            place.destroy(&workspace, force).await?;
            if json {
                println!("{}", json!({ "ended": workspace }));
            } else {
                println!("The machine of {workspace} is gone.");
            }
            return Ok(());
        }
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&r)?);
    } else {
        show(&r);
    }
    Ok(())
}

fn show(r: &machines::Rented) {
    let phase = json!(r.phase);
    println!(
        "{:<20} {:<12} {} ({}){}",
        r.workspace,
        phase.as_str().unwrap_or_default(),
        r.host,
        r.recipe.name,
        r.folder
            .as_ref()
            .map(|f| format!(", in {f}"))
            .unwrap_or_default()
    );
    if let Some(d) = &r.detail {
        println!("    {d}");
    }
}

#[derive(Debug, Subcommand)]
enum GroupCommand {
    /// The saved groups.
    List,
    /// Saves this repository and those of --with as a group, in the place
    /// of one of that name.
    Save {
        name: String,
        #[arg(long, value_name = "FOLDER", required = true)]
        with: Vec<PathBuf>,
    },
    /// Forgets a group. Its repositories stay as they are.
    Remove { name: String },
}

fn group(home: &std::path::Path, repo: PathBuf, json: bool, c: GroupCommand) -> Result<()> {
    let e = |s: String| anyhow!(s);
    let show = |g: &groups::Group| {
        println!("{}", g.name);
        for r in &g.repos {
            println!("    {}", r.display());
        }
    };
    match c {
        GroupCommand::List => {
            let all = groups::load(home).map_err(e)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&all)?);
            } else if all.is_empty() {
                println!("No groups. `octopus workspace group save NAME --with FOLDER` makes one.");
            }
            if !json {
                all.iter().for_each(show);
            }
        }
        GroupCommand::Save { name, with } => {
            let repos: Vec<PathBuf> = std::iter::once(repo).chain(with).collect();
            let g = groups::put(home, &name, &repos).map_err(e)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&g)?);
            } else {
                show(&g);
            }
        }
        GroupCommand::Remove { name } => {
            if !groups::remove(home, &name).map_err(e)? {
                return Err(anyhow!("there is no group called {name}"));
            }
            println!("{name} was forgotten.");
        }
    }
    Ok(())
}

pub async fn run(args: WorkspaceArgs) -> Result<()> {
    let home = octopus_core::home::octopus_home()
        .context("no home directory for Octopus's state; set OCTOPUS_HOME")?;
    let repo = args.repo;
    let e = |s: String| anyhow!(s);
    let mut command = args.command;
    if let WorkspaceCommand::New {
        with,
        group: Some(g),
        ..
    } = &mut command
    {
        let all = groups::load(&home).map_err(e)?;
        let its = all
            .iter()
            .find(|x| x.name == *g)
            .ok_or_else(|| anyhow!("there is no group called {g}"))?;
        let others = its
            .beside(&repo)
            .ok_or_else(|| anyhow!("this repository is not in the group {g}"))?;
        with.extend(others);
    }
    match command {
        WorkspaceCommand::Group { command } => group(&home, repo, args.json, command)?,
        WorkspaceCommand::Machine { command } => {
            machine(&Place::new(&home, &repo), args.json, command).await?;
        }
        WorkspaceCommand::New { name, with, .. } if !with.is_empty() => {
            let repos: Vec<PathBuf> = std::iter::once(repo).chain(with).collect();
            let (task, made) = together::create(&home, &name, &repos).await.map_err(e)?;
            let failed = made.iter().any(|c| c.setup.iter().any(|r| !r.ok));
            if args.json {
                let v = json!({
                    "name": name, "path": task.folder(&home), "workspaces": made,
                });
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                println!("{name} is ready at {}.", task.folder(&home).display());
                for (m, c) in task.members.iter().zip(&made) {
                    println!(
                        "    {:<20} on branch {}",
                        m.folder,
                        c.workspace.branch.as_deref().unwrap_or("(none)")
                    );
                    for r in c.setup.iter().filter(|r| !r.ok) {
                        println!("    FAILED {}\n{}", r.command, r.output.trim_end());
                    }
                    if c.setup_skipped {
                        println!(
                            "    Setup did not run: {} is not trusted. Read it, then run \
                             `octopus workspace trust --yes --repo {}`.",
                            worktrees::FILE,
                            m.repo.display()
                        );
                    }
                }
            }
            if failed {
                std::process::exit(1);
            }
        }
        WorkspaceCommand::New {
            name,
            from,
            branch,
            machine,
            ..
        } => {
            if let Some(m) = &machine {
                machines::recipe(&home, &repo, m).map_err(e)?;
            }
            let how = match branch.as_deref() {
                Some(b) => worktrees::Begin::On(b),
                None => worktrees::Begin::New(from.as_deref()),
            };
            let c = worktrees::begin(&home, &repo, &name, how)
                .await
                .map_err(e)?;
            let its = match &machine {
                Some(m) => Some(Place::new(&home, &repo).create(&name, m).await?),
                None => None,
            };
            if args.json {
                let mut v = json!(c);
                if let Some(r) = &its {
                    v["machine"] = json!(r);
                }
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                if let Some(r) = &its {
                    show(r);
                }
                println!(
                    "{} is ready at {} on branch {}.",
                    c.workspace.name,
                    c.workspace.path.display(),
                    c.workspace.branch.as_deref().unwrap_or("(none)")
                );
                if !c.copied.is_empty() {
                    println!("Copied: {}", c.copied.join(", "));
                }
                if !c.shared.is_empty() {
                    println!("Shared with the main checkout: {}", c.shared.join(", "));
                }
                for r in &c.setup {
                    println!("{} {}", if r.ok { "ran" } else { "FAILED" }, r.command);
                    if !r.ok {
                        println!("{}", r.output.trim_end());
                    }
                }
                if c.setup_skipped {
                    println!(
                        "Setup did not run: {} is not trusted. Read it, then run \
                         `octopus workspace trust --yes`.",
                        worktrees::FILE
                    );
                }
            }
            if c.setup.iter().any(|r| !r.ok) {
                std::process::exit(1);
            }
        }
        WorkspaceCommand::List => {
            let all = worktrees::list(&home, &repo).await.map_err(e)?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&all)?);
            } else if all.is_empty() {
                println!("No workspaces. `octopus workspace new NAME` makes one.");
            } else {
                for w in all {
                    println!(
                        "{:<20} {:<28} {}",
                        w.name,
                        w.branch.as_deref().unwrap_or("(detached)"),
                        w.path.display()
                    );
                }
            }
        }
        WorkspaceCommand::Remove {
            name,
            keep_branch,
            force,
        } => {
            let task = together::find(&home, &repo, &name).map_err(e)?;
            let place = Place::new(&home, &repo);
            let its = place.of(&name)?;
            // Whether it holds work of its own is seen here, so it has to be
            // here first.
            if its
                .as_ref()
                .is_some_and(|m| m.phase == machines::Phase::Ready)
                && !force
            {
                place.get(&name).await?;
            }
            let r = worktrees::remove(&home, &repo, &name, keep_branch, force)
                .await
                .map_err(e)?;
            if its.is_some() {
                place.destroy(&name, true).await?;
            }
            if args.json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                println!("{name} was removed.");
                if let Some(t) = &task {
                    let all: Vec<&str> = t.members.iter().map(|m| m.folder.as_str()).collect();
                    println!("Its workspaces were in {}.", all.join(", "));
                }
                match (&r.branch, r.branch_deleted) {
                    (Some(b), true) => println!("Branch {b} was deleted."),
                    (Some(b), false) => println!("Branch {b} was kept."),
                    _ => {}
                }
            }
        }
        WorkspaceCommand::Status => {
            let programs = octopus_connect::Programs::on_path();
            let lanes = Lanes {
                programs: &programs,
                home: &home,
                repo: &repo,
            };
            let all = lanes.look().await?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&all)?);
                return Ok(());
            }
            if all.is_empty() {
                println!("No workspaces. `octopus workspace new NAME` makes one.");
            }
            for l in all {
                println!(
                    "{:<20} {} file(s) changed, {} commit(s) ahead, {} behind{}",
                    l.name,
                    l.files.len(),
                    l.ahead,
                    l.behind,
                    if l.unsaved { ", not all committed" } else { "" }
                );
                if let Some(t) = &l.trouble {
                    println!("    {t}");
                }
                if !l.clash.is_empty() {
                    println!("    collides with the project in {}", l.clash.join(", "));
                }
                for m in &l.meets {
                    if m.clash.is_empty() {
                        println!("    also changed by {}: {}", m.with, m.files.join(", "));
                    } else {
                        println!("    collides with {} in {}", m.with, m.clash.join(", "));
                    }
                }
            }
        }
        WorkspaceCommand::Land { name, message } => {
            let programs = octopus_connect::Programs::on_path();
            let lanes = Lanes {
                programs: &programs,
                home: &home,
                repo: &repo,
            };
            let place = Place::new(&home, &repo);
            let its = place.of(&name)?;
            if its.is_some() {
                place.get(&name).await?;
            }
            let r = lanes.land(&name, message.as_deref()).await;
            // Whatever came of it, the machine goes on from the same commits.
            if its.is_some() {
                place.put(&name).await?;
            }
            let r = r?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            }
            match &r {
                _ if args.json => {}
                Landing::Landed {
                    branch,
                    files,
                    checks_skipped,
                    also,
                    beside,
                    ..
                } => {
                    println!("{name} landed on {branch}: {} file(s).", files.len());
                    if !also.is_empty() {
                        println!("It landed in {} as well.", also.join(", "));
                    }
                    if !beside.is_empty() {
                        println!(
                            "Outside the projects, so not landed: {}.",
                            beside.join(", ")
                        );
                    }
                    if *checks_skipped {
                        println!(
                            "Its checks did not run: {} is not trusted. See `octopus workspace \
                             trust`.",
                            worktrees::FILE
                        );
                    }
                }
                Landing::Nothing => println!("{name} holds nothing the project does not have."),
                Landing::Clash { files, prompt } => println!(
                    "Nothing was changed: {name} collides with the project in {}.\nTell its \
                     agent:\n\n{prompt}",
                    files.join(", ")
                ),
                Landing::Failed {
                    check,
                    output,
                    prompt,
                } => println!(
                    "Nothing landed: `{check}` fails with the newest project in it.\n{output}\n\nTell \
                     its agent:\n\n{prompt}"
                ),
            }
            if matches!(r, Landing::Clash { .. } | Landing::Failed { .. }) {
                std::process::exit(1);
            }
        }
        WorkspaceCommand::Trust { yes } => {
            let (c, text) = worktrees::load(&repo).map_err(e)?;
            let digest = octopus_tools::sha256_hex(&text);
            let already = worktrees::trusted(&home, &repo, &text);
            if yes && !already {
                worktrees::trust(&home, &repo, &text).map_err(e)?;
            }
            if args.json {
                let v = json!({ "setup": c.setup, "archive": c.archive, "checks": c.checks,
                    "terminals": c.terminals, "machines": c.machines,
                    "issue_task": c.issue_task, "digest": digest,
                    "trusted": yes || already });
                println!("{}", serde_json::to_string_pretty(&v)?);
                return Ok(());
            }
            println!("Setup, run in each new workspace:");
            for s in &c.setup {
                println!("  {s}");
            }
            if c.setup.is_empty() {
                println!("  (none)");
            }
            println!("Archive, run before one is removed:");
            for s in &c.archive {
                println!("  {s}");
            }
            if c.archive.is_empty() {
                println!("  (none)");
            }
            println!("Terminals, opened in each new workspace by the app:");
            for t in &c.terminals {
                println!("  {}", t.command);
            }
            if c.terminals.is_empty() {
                println!("  (none)");
            }
            for m in &c.machines {
                println!(
                    "Machine {}, run on this computer when a workspace asks for one:",
                    m.name
                );
                for (what, c) in rented::commands(m) {
                    println!("  {what}: {c}");
                }
            }
            if let Some(t) = &c.issue_task {
                println!("Said to an agent that starts on an issue:");
                for l in t.lines() {
                    println!("  {l}");
                }
            }
            println!("Checks, run before work lands:");
            for s in &c.checks {
                println!("  {s}");
            }
            if c.checks.is_empty() {
                println!("  (none)");
            }
            if yes || already {
                println!("These run from now on, until {} changes.", worktrees::FILE);
            } else {
                println!(
                    "They do not run yet. If they are what you expect, run this again with --yes."
                );
            }
        }
    }
    Ok(())
}
