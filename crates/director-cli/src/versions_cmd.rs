//! `director versions`: Director-native version control (spec Part IX).
//! Works the same with or without Git; nothing here calls Git.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand, ValueEnum};
use director_core::{
    Journal,
    versions::{self, Binding, Options},
};
use director_tools::Workspace;
use director_vcs::{CheckpointKind, MergeOutcome, ObjectId, ProjectVersion, Strategy, Vcs};
use serde_json::json;

/// Human output: names, descriptions and paths can come from an imported
/// bundle, so control characters and bidi overrides are neutralised.
macro_rules! say {
    ($($t:tt)*) => {
        println!("{}", director_core::skill_assist::printable(&format!($($t)*), true))
    };
}

#[derive(Args)]
pub struct VersionsArgs {
    #[command(subcommand)]
    pub command: VersionsCommand,
    #[arg(long, default_value = ".", global = true)]
    pub repo: PathBuf,
    #[arg(long, global = true)]
    pub state_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    pub json: bool,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum KindArg {
    User,
    Milestone,
    Experiment,
    PreRisk,
    CatchUp,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum StrategyArg {
    /// Merge line by line; mark conflicting lines for you to resolve.
    Manual,
    Ours,
    Theirs,
}

#[derive(Subcommand)]
pub enum VersionsCommand {
    /// Start version history for the project (no Git needed) and record
    /// its first version. From then on every `director run` checkpoints
    /// before and after its work.
    Init {
        #[arg(long, short, default_value = "Initial version")]
        message: String,
    },
    /// Record the project as it is now: files, plus Director's state
    /// (conversations, tasks, memory, evidence).
    Checkpoint {
        #[arg(long, short, default_value = "Checkpoint")]
        message: String,
        #[arg(long, value_enum, default_value = "user")]
        kind: KindArg,
        /// Record the files only.
        #[arg(long)]
        files_only: bool,
    },
    /// The Time Machine: versions newest first, with who made them, where,
    /// what changed and whether they are verified.
    Log {
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Also versions no branch reaches (abandoned experiments, deleted
        /// branches), still recoverable.
        #[arg(long)]
        all: bool,
    },
    /// One version in full, or one of its files (preview).
    Show {
        #[arg(default_value = "HEAD")]
        version: String,
        #[arg(long)]
        file: Option<String>,
    },
    /// What changed in the working tree since the last version, whoever
    /// changed it (agents, commands, editors, you).
    Status,
    /// Compare two versions, or a version with the working tree.
    Diff {
        /// Older side (default HEAD).
        from: Option<String>,
        /// Newer side (default: the working tree).
        to: Option<String>,
        /// Show the changes inside one file.
        #[arg(long)]
        file: Option<String>,
    },
    /// Who wrote each line of a file, a person or an agent, and in which
    /// version.
    Blame { path: String },
    /// Bring back a version, or only some files or folders of it. Unsaved
    /// work is kept in a recovery checkpoint first, and the result is a new
    /// version: no history is lost.
    Restore {
        version: String,
        /// Restore only this file or folder (repeatable).
        #[arg(long = "path")]
        paths: Vec<String>,
        /// Also rewind Director's state (conversations, tasks, memory) to
        /// that version.
        #[arg(long)]
        state: bool,
    },
    /// Files that are gone from the working tree, with the newest version
    /// that still has each.
    Deleted {
        #[arg(long, default_value_t = 200)]
        depth: usize,
    },
    /// List branches, or create (or delete) one.
    Branch {
        name: Option<String>,
        /// Where to start it (default HEAD).
        #[arg(long)]
        at: Option<String>,
        #[arg(long)]
        delete: bool,
    },
    /// Switch the working tree to a branch, or to any version.
    Switch { target: String },
    /// Merge a branch or version into the current one.
    Merge {
        target: Option<String>,
        #[arg(long, value_enum, default_value = "manual")]
        strategy: StrategyArg,
        /// Finish a merge after resolving its conflicts.
        #[arg(long = "continue", conflicts_with_all = ["abort", "target"])]
        cont: bool,
        /// Abandon a merge and put the files back.
        #[arg(long, conflicts_with = "target")]
        abort: bool,
    },
    /// Name a version (an empty name removes it).
    Label { version: String, name: String },
    /// Keep a version whatever the retention policy.
    Pin {
        version: String,
        #[arg(long)]
        off: bool,
    },
    /// Check every stored object against its id.
    Verify,
    /// Delete versions nothing keeps (no branch, pin or label) once they are
    /// older than the retention period, and the data only they used.
    Gc {
        #[arg(long, default_value_t = 30)]
        keep_days: u64,
    },
    /// Write the whole history to one file (to move it to another device).
    /// The file can read every version: keep it as private as the project.
    Export { file: PathBuf },
    /// Read a history file written by `export`.
    Import { file: PathBuf },
}

struct Project {
    repo: PathBuf,
    state: PathBuf,
    ws: Workspace,
}

fn project(args: &VersionsArgs) -> Result<Project> {
    let repo = args
        .repo
        .canonicalize()
        .with_context(|| format!("repo {}", args.repo.display()))?;
    let state = crate::state_dir(&repo, args.state_dir.clone())?;
    let ws = Workspace::new(&repo)?;
    Ok(Project { repo, state, ws })
}

fn open(p: &Project) -> Result<Vcs> {
    versions::open(&p.state)?
        .context("no version history for this project yet; run `director versions init`")
}

async fn journal(p: &Project) -> Result<Option<Journal>> {
    let db = p.state.join("director.db");
    Ok(if db.is_file() {
        Some(Journal::open(&db).await?)
    } else {
        None
    })
}

async fn binding(
    j: Option<&Journal>,
    vcs: &Vcs,
    id: &ObjectId,
    v: &ProjectVersion,
) -> Result<Option<Binding>> {
    Ok(match j {
        Some(j) => Some(versions::binding(j, vcs, id, v).await?),
        None => None,
    })
}

fn changed_from_parent(vcs: &Vcs, v: &ProjectVersion) -> Result<director_vcs::Changes> {
    let now = director_vcs::tree::flatten(vcs.store(), &v.tree)?;
    let before = match v.parents.first() {
        Some(p) => vcs.files(p)?,
        None => director_vcs::Flat::new(),
    };
    Ok(director_vcs::tree::changes(&before, &now))
}

fn when(v: &ProjectVersion) -> String {
    v.created_at
        .with_timezone(&chrono::Local)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

pub async fn run(args: VersionsArgs) -> Result<std::process::ExitCode> {
    let p = project(&args)?;
    let json = args.json;
    match args.command {
        VersionsCommand::Init { message } => {
            let vcs = Vcs::init(&versions::vcs_dir(&p.state))?;
            let mut o = Options::new(CheckpointKind::Baseline, message);
            o.allow_empty = vcs.head()?.is_none();
            let r = versions::checkpoint(&vcs, &p.repo, &p.state, o).await?;
            if json {
                println!("{}", json!({"version": r.id, "created": r.created}));
            } else if r.created {
                say!(
                    "Version history started: {} ({} files)",
                    r.id.short(),
                    vcs.version(&r.id)?.files
                );
            } else {
                say!("Version history already started; HEAD is {}", r.id.short());
            }
        }
        VersionsCommand::Checkpoint {
            message,
            kind,
            files_only,
        } => {
            let vcs = open(&p)?;
            let kind = match kind {
                KindArg::User => CheckpointKind::User,
                KindArg::Milestone => CheckpointKind::Milestone,
                KindArg::Experiment => CheckpointKind::Experiment,
                KindArg::PreRisk => CheckpointKind::PreRisk,
                KindArg::CatchUp => CheckpointKind::CatchUp,
            };
            let mut o = Options::new(kind, message);
            o.with_state = !files_only;
            let r = versions::checkpoint(&vcs, &p.repo, &p.state, o).await?;
            if json {
                println!("{}", serde_json::to_string(&r)?);
            } else if r.created {
                say!(
                    "Version {}: {} added, {} modified, {} removed",
                    r.id.short(),
                    r.changes.added.len(),
                    r.changes.modified.len(),
                    r.changes.removed.len()
                );
            } else {
                say!("Nothing changed; HEAD is still {}", r.id.short());
            }
        }
        VersionsCommand::Log { limit, all } => {
            let vcs = open(&p)?;
            let j = journal(&p).await?;
            let rows = versions::timeline(&vcs, j.as_ref(), limit, all).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
                return Ok(std::process::ExitCode::SUCCESS);
            }
            if rows.is_empty() {
                say!("No versions yet.");
            }
            for r in &rows {
                let v = &r.version;
                let mut tags: Vec<String> = r.branches.clone();
                if r.head {
                    tags.insert(0, "HEAD".into());
                }
                if let Some(l) = &r.label {
                    tags.push(format!("\"{l}\""));
                }
                if r.pinned {
                    tags.push("pinned".into());
                }
                if r.unreachable {
                    tags.push("unreachable".into());
                }
                let tags = if tags.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", tags.join(", "))
                };
                say!(
                    "{}{tags}  {}  {}  [{}]",
                    r.id.short(),
                    when(v),
                    v.kind.as_str(),
                    r.verification.as_ref().map_or("unverified", |b| b.state)
                );
                say!(
                    "    {}  by {} on {} ({})  +{} ~{} -{}",
                    v.description,
                    v.created_by,
                    v.device,
                    v.execution_host,
                    r.changes.added.len(),
                    r.changes.modified.len(),
                    r.changes.removed.len()
                );
                if v.parents.len() > 1 {
                    let ps: Vec<String> = v.parents.iter().map(ObjectId::short).collect();
                    say!("    merge of {}", ps.join(" + "));
                }
                if !v.tasks.is_empty() {
                    say!("    tasks: {}", v.tasks.join(", "));
                }
            }
        }
        VersionsCommand::Show { version, file } => {
            let vcs = open(&p)?;
            if let Some(f) = file {
                let bytes = vcs.file_at(&version, &f)?;
                use std::io::Write as _;
                std::io::stdout().write_all(&bytes)?;
                return Ok(std::process::ExitCode::SUCCESS);
            }
            let id = vcs.resolve(&version)?;
            let v = vcs.version(&id)?;
            let j = journal(&p).await?;
            let b = binding(j.as_ref(), &vcs, &id, &v).await?;
            let c = changed_from_parent(&vcs, &v)?;
            if json {
                say!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "id": id, "version": v, "changes": c, "verification": b,
                    }))?
                );
            } else {
                say!("Version {id}");
                say!("  {} ({}) at {}", v.description, v.kind.as_str(), when(&v));
                say!(
                    "  by {} on {} ({})",
                    v.created_by,
                    v.device,
                    v.execution_host
                );
                let ps: Vec<String> = v.parents.iter().map(ObjectId::short).collect();
                say!(
                    "  parents: {}",
                    if ps.is_empty() {
                        "none".into()
                    } else {
                        ps.join(", ")
                    }
                );
                say!(
                    "  {} files, {} bytes, digest {}",
                    v.files,
                    v.bytes,
                    &v.content_digest[..16]
                );
                if let Some(r) = v.restored_from {
                    say!("  restored from {}", r.short());
                }
                match &b {
                    Some(b) => say!(
                        "  verification: {} ({} run(s), {} of {} evidence passed)",
                        b.state,
                        b.runs.len(),
                        b.passing,
                        b.evidence
                    ),
                    None => say!("  verification: unverified (no runs yet)"),
                }
                say!(
                    "  state: {}",
                    if v.state.is_some() {
                        "captured"
                    } else {
                        "files only"
                    }
                );
                for i in &v.incomplete {
                    say!("  incomplete: {i}");
                }
                for u in &v.unreadable {
                    say!("  not captured (unreadable): {u}");
                }
                for (label, list) in [
                    ("added", &c.added),
                    ("modified", &c.modified),
                    ("removed", &c.removed),
                ] {
                    for f in list {
                        say!("  {label} {f}");
                    }
                }
            }
        }
        VersionsCommand::Status => {
            let vcs = open(&p)?;
            let c = vcs.status(&p.ws)?;
            let merging = vcs.merge_state()?;
            if json {
                say!(
                    "{}",
                    json!({"changes": c, "merge": merging, "head": vcs.head()?, "branch": vcs.refs()?.branch()})
                );
            } else {
                let refs = vcs.refs()?;
                match (refs.branch(), refs.head_version()) {
                    (Some(b), Some(h)) => say!("On {b} at {}", h.short()),
                    (Some(b), None) => say!("On {b} (no versions yet)"),
                    (None, Some(h)) => say!("At version {} (no branch)", h.short()),
                    (None, None) => {}
                }
                if let Some(m) = merging {
                    say!(
                        "Merging {}; unresolved: {}",
                        m.theirs_name,
                        m.conflicts.join(", ")
                    );
                }
                if c.is_empty() {
                    say!("No changes since the last version.");
                }
                for (label, list) in [
                    ("added", &c.added),
                    ("modified", &c.modified),
                    ("removed", &c.removed),
                ] {
                    for f in list {
                        say!("  {label} {f}");
                    }
                }
            }
        }
        VersionsCommand::Blame { path } => {
            let lines = open(&p)?.blame(&p.ws, &path)?;
            if json {
                println!("{}", serde_json::to_string(&lines)?);
            } else {
                for l in lines {
                    say!(
                        "{:<9} {:<18} {:>5} {}",
                        l.version
                            .as_deref()
                            .map_or("unsaved", |v| v.get(..8).unwrap_or(v)),
                        l.by.as_deref().unwrap_or("-"),
                        l.line,
                        l.text
                    );
                }
            }
        }
        VersionsCommand::Diff { from, to, file } => {
            let vcs = open(&p)?;
            let from = from.unwrap_or_else(|| "HEAD".into());
            if let Some(f) = file {
                print!("{}", vcs.file_diff(&p.ws, Some(&from), to.as_deref(), &f)?);
            } else {
                let c = vcs.diff(&p.ws, Some(&from), to.as_deref())?;
                if json {
                    println!("{}", serde_json::to_string(&c)?);
                } else {
                    for (label, list) in [
                        ("added", &c.added),
                        ("modified", &c.modified),
                        ("removed", &c.removed),
                    ] {
                        for f in list {
                            say!("{label} {f}");
                        }
                    }
                }
            }
        }
        VersionsCommand::Restore {
            version,
            paths,
            state,
        } => {
            let vcs = open(&p)?;
            let (tree, _) = versions::state_tree(&vcs, &p.state).await?;
            let target = vcs.resolve(&version)?;
            let (recovery, r) = vcs.restore(&p.ws, &version, &paths, Some(tree))?;
            let mut rewound = 0;
            if state {
                match vcs.version(&target)?.state {
                    Some(s) => rewound = versions::restore_state(&vcs, &s, &p.state)?,
                    None => bail!("version {} has no captured state to rewind", target.short()),
                }
            }
            if json {
                say!(
                    "{}",
                    json!({"recovery": recovery, "version": r.id, "changes": r.changes, "state_files": rewound})
                );
            } else {
                if let Some(rc) = recovery {
                    say!(
                        "Kept your unsaved changes in recovery version {}",
                        rc.short()
                    );
                }
                say!(
                    "Restored {} from {} as new version {} ({} file(s) changed)",
                    if paths.is_empty() {
                        "the project".to_owned()
                    } else {
                        paths.join(", ")
                    },
                    target.short(),
                    r.id.short(),
                    r.changes.len()
                );
                if state {
                    say!("Rewound Director's state ({rewound} file(s)).");
                }
            }
        }
        VersionsCommand::Deleted { depth } => {
            let vcs = open(&p)?;
            let gone = vcs.deleted_files(&p.ws, depth)?;
            if json {
                println!("{}", serde_json::to_string(&gone)?);
            } else if gone.is_empty() {
                say!("No deleted files in the recent history.");
            } else {
                for (path, id) in gone {
                    say!(
                        "{path}  (last in {}; `director versions restore {} --path {path}`)",
                        id.short(),
                        id.short()
                    );
                }
            }
        }
        VersionsCommand::Branch { name, at, delete } => {
            let vcs = open(&p)?;
            match (name, delete) {
                (Some(n), true) => {
                    let id = vcs.delete_branch(&n)?;
                    say!(
                        "Deleted branch {n} (was {}; recoverable until gc)",
                        id.short()
                    );
                }
                (Some(n), false) => {
                    let id = vcs.create_branch(&n, at.as_deref())?;
                    say!("Branch {n} at {}", id.short());
                }
                (None, _) => {
                    let refs = vcs.refs()?;
                    if json {
                        println!("{}", serde_json::to_string(&refs)?);
                    }
                    for (n, id) in &refs.branches {
                        let mark = if refs.branch() == Some(n) { "*" } else { " " };
                        if !json {
                            say!("{mark} {n}  {}", id.short());
                        }
                    }
                }
            }
        }
        VersionsCommand::Switch { target } => {
            let vcs = open(&p)?;
            let (tree, _) = versions::state_tree(&vcs, &p.state).await?;
            let (recovery, c) = vcs.switch(&p.ws, &target, Some(tree))?;
            if let Some(rc) = recovery {
                say!(
                    "Kept your unsaved changes in recovery version {}",
                    rc.short()
                );
            }
            say!("Switched to {target} ({} file(s) changed)", c.len());
        }
        VersionsCommand::Merge {
            target,
            strategy,
            cont,
            abort,
        } => {
            let vcs = open(&p)?;
            if abort {
                vcs.merge_abort(&p.ws)?;
                say!("Merge abandoned; files are as they were.");
                return Ok(std::process::ExitCode::SUCCESS);
            }
            let (tree, _) = versions::state_tree(&vcs, &p.state).await?;
            if cont {
                let id = vcs.merge_continue(&p.ws, Some(tree))?;
                say!("Merged as version {}", id.short());
                return Ok(std::process::ExitCode::SUCCESS);
            }
            let Some(target) = target else {
                bail!("name what to merge, or pass --continue or --abort");
            };
            let strategy = match strategy {
                StrategyArg::Manual => Strategy::Manual,
                StrategyArg::Ours => Strategy::Ours,
                StrategyArg::Theirs => Strategy::Theirs,
            };
            let out = vcs.merge(&p.ws, &target, strategy, Some(tree))?;
            if json {
                println!("{}", serde_json::to_string(&out)?);
            } else {
                match &out {
                    MergeOutcome::UpToDate => say!("Already up to date."),
                    MergeOutcome::FastForward { to } => {
                        say!("Fast-forwarded to {}", to.short())
                    }
                    MergeOutcome::Merged {
                        version,
                        auto_merged,
                    } => {
                        say!("Merged as version {}", version.short());
                        for f in auto_merged {
                            say!("  combined changes in {f}");
                        }
                    }
                    MergeOutcome::Conflicts { conflicts, .. } => {
                        say!(
                            "Conflicts to resolve (edit the files, then `director versions merge --continue`):"
                        );
                        for f in conflicts {
                            say!("  {f}");
                        }
                    }
                }
            }
            if matches!(out, MergeOutcome::Conflicts { .. }) {
                return Ok(std::process::ExitCode::from(1));
            }
        }
        VersionsCommand::Label { version, name } => {
            let id = open(&p)?.label(&version, &name)?;
            say!("{} is now \"{name}\"", id.short());
        }
        VersionsCommand::Pin { version, off } => {
            let id = open(&p)?.pin(&version, !off)?;
            say!("{} {}", id.short(), if off { "unpinned" } else { "pinned" });
        }
        VersionsCommand::Verify => {
            let r = open(&p)?.verify()?;
            if json {
                println!("{}", serde_json::to_string(&r)?);
            } else {
                say!(
                    "{} objects checked; {} corrupt, {} missing",
                    r.objects,
                    r.corrupt.len(),
                    r.missing.len()
                );
                for c in r.corrupt.iter().chain(&r.missing) {
                    say!("  {c}");
                }
            }
            if !r.corrupt.is_empty() || !r.missing.is_empty() {
                return Ok(std::process::ExitCode::from(1));
            }
        }
        VersionsCommand::Gc { keep_days } => {
            let r = open(&p)?.gc(std::time::Duration::from_secs(keep_days * 86_400))?;
            if json {
                println!("{}", serde_json::to_string(&r)?);
            } else {
                say!(
                    "Kept {} version(s); removed {} version(s) and {} object(s)",
                    r.kept_versions,
                    r.dropped_versions,
                    r.removed_objects
                );
            }
        }
        VersionsCommand::Export { file } => {
            let n = open(&p)?.export(&file)?;
            say!(
                "Wrote {n} objects to {} (it can read every version: keep it private)",
                file.display()
            );
        }
        VersionsCommand::Import { file } => {
            let (vcs, n) = Vcs::import(&versions::vcs_dir(&p.state), &file)?;
            say!(
                "Imported {n} objects; HEAD is {}",
                vcs.head()?.map_or_else(|| "empty".into(), |h| h.short())
            );
        }
    }
    Ok(std::process::ExitCode::SUCCESS)
}

/// Before a run: if the project keeps versions and has unsaved changes,
/// record them, so the run's work can always be told apart and undone.
pub async fn before_run(repo: &Path, state: &Path, objective: &str) {
    let Ok(Some(vcs)) = versions::open(state) else {
        return;
    };
    let Ok(ws) = Workspace::new(repo) else { return };
    if vcs.head().ok().flatten().is_some() && vcs.status(&ws).is_ok_and(|c| c.is_empty()) {
        return;
    }
    let mut o = Options::new(
        CheckpointKind::PreRisk,
        format!("Before task: {}", crate::short(objective, 80)),
    );
    o.created_by = "director".into();
    if let Err(e) = versions::checkpoint(&vcs, repo, state, o).await {
        eprintln!("warning: no checkpoint before the run: {e}");
    }
}

/// After a run: record what it left, bound to the task and its outcome.
pub async fn after_run(
    repo: &Path,
    state: &Path,
    objective: &str,
    task_id: &str,
    verified: bool,
    by: String,
) -> Option<ObjectId> {
    let vcs = versions::open(state).ok().flatten()?;
    let kind = if verified {
        CheckpointKind::Verified
    } else {
        CheckpointKind::Milestone
    };
    let mut o = Options::new(kind, format!("Task: {}", crate::short(objective, 80)));
    o.created_by = by;
    o.tasks = vec![task_id.to_owned()];
    match versions::checkpoint(&vcs, repo, state, o).await {
        Ok(r) => Some(r.id),
        Err(e) => {
            eprintln!("warning: no checkpoint after the run: {e}");
            None
        }
    }
}
