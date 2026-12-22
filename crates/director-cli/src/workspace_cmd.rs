//! `director workspace`: workspaces as git worktrees (ADR-043).

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use clap::{Args, Subcommand};
use director_core::worktrees;
use serde_json::json;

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
    /// and folders `.director/workspace.toml` names.
    New {
        name: String,
        /// Branch, tag or commit to start from (default: the current one).
        #[arg(long)]
        from: Option<String>,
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
    /// Shows the commands of `.director/workspace.toml`; with --yes, lets
    /// them run in new workspaces until the file changes.
    Trust {
        #[arg(long)]
        yes: bool,
    },
}

pub async fn run(args: WorkspaceArgs) -> Result<()> {
    let home = director_core::home::director_home()
        .context("no home directory for Director's state; set DIRECTOR_HOME")?;
    let repo = args.repo;
    let e = |s: String| anyhow!(s);
    match args.command {
        WorkspaceCommand::New { name, from } => {
            let c = worktrees::create(&home, &repo, &name, from.as_deref())
                .await
                .map_err(e)?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&c)?);
            } else {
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
                         `director workspace trust --yes`.",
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
                println!("No workspaces. `director workspace new NAME` makes one.");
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
            let r = worktrees::remove(&home, &repo, &name, keep_branch, force)
                .await
                .map_err(e)?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                println!("{name} was removed.");
                match (&r.branch, r.branch_deleted) {
                    (Some(b), true) => println!("Branch {b} was deleted."),
                    (Some(b), false) => println!("Branch {b} was kept."),
                    _ => {}
                }
            }
        }
        WorkspaceCommand::Trust { yes } => {
            let (c, text) = worktrees::load(&repo).map_err(e)?;
            let digest = director_tools::sha256_hex(&text);
            let already = worktrees::trusted(&home, &repo, &text);
            if yes && !already {
                worktrees::trust(&home, &repo, &text).map_err(e)?;
            }
            if args.json {
                let v = json!({ "setup": c.setup, "archive": c.archive, "digest": digest,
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
