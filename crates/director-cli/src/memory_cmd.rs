//! `director memory`: inspect and correct project memory (spec §33).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use director_contracts::{MemoryCategory, MemoryId, MemoryKind, MemoryRecord};
use director_core::memory::{Added, Filter, MemoryStore, NewMemory};

#[derive(Args)]
pub struct MemoryArgs {
    #[command(subcommand)]
    pub command: MemoryCommand,
    #[arg(long, default_value = ".", global = true)]
    pub repo: PathBuf,
    #[arg(long, global = true)]
    pub state_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    pub json: bool,
}

#[derive(Subcommand)]
pub enum MemoryCommand {
    /// Remember a statement (a confirmed instruction by default).
    Add {
        statement: String,
        /// requirement, preference, architecture, design_system,
        /// coding_standard, security, decision, policy, research, other...
        #[arg(long, default_value = "requirement")]
        category: String,
        /// Always include it in the agent's context.
        #[arg(long)]
        pin: bool,
        /// Paths or keywords it applies to (repeatable).
        #[arg(long = "applies-to")]
        applies_to: Vec<String>,
    },
    /// List records, pinned first.
    List {
        #[arg(long)]
        category: Option<String>,
        /// Include forgotten and superseded records.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        pinned: bool,
    },
    /// Keyword search.
    Search {
        query: String,
        #[arg(long, default_value_t = 10)]
        limit: u32,
    },
    /// One record with its revisions.
    Show {
        id: String,
    },
    /// Replace a record's statement (the old one stays as a revision).
    Edit {
        id: String,
        statement: String,
    },
    Pin {
        id: String,
    },
    Unpin {
        id: String,
    },
    /// Hide a record from the agent; `--hard` deletes it and its history.
    Forget {
        id: String,
        #[arg(long)]
        hard: bool,
    },
    /// Mark OLD as replaced by NEW.
    Supersede {
        old: String,
        new: String,
    },
    /// Restore an earlier revision's statement.
    Rollback {
        id: String,
        revision: u32,
    },
    /// Write every record as JSON lines (stdout, or --out).
    Export {
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Read records exported by `memory export`. Pins and confirmations in
    /// the file are dropped (a file can claim anything) unless
    /// --keep-confirmations says you wrote it.
    Import {
        file: PathBuf,
        #[arg(long)]
        keep_confirmations: bool,
    },
    /// Use this store in your runs although Director did not create it here
    /// (it came with the repository, or from before stores were registered).
    /// Read it first with `director memory list`.
    Trust,
}

/// Stores this user owns, in their Director home: "<db path>\t<store id>".
const OWNED_FILE: &str = "owned_memory.txt";

/// The project memory store under the state directory, and whether it is
/// the user's own: created by Director here, or trusted with `memory trust`.
/// A store that arrived with the repository is someone else's words, so it
/// stays out of the agent's context until the user trusts it.
pub async fn open(repo: &Path, state: Option<PathBuf>) -> Result<(MemoryStore, bool)> {
    let dir = state.unwrap_or_else(|| repo.join(".director"));
    let path = dir.join("memory.db");
    let existed = path.exists();
    let store = MemoryStore::open(&path)
        .await
        .with_context(|| format!("opening project memory in {}", dir.display()))?;
    let line = owned_line(&path, &store).await?;
    let home = director_core::home::director_home();
    if !existed {
        if let Some(h) = &home {
            director_core::home::add_trusted(h, OWNED_FILE, &line)
                .with_context(|| format!("recording {} as yours", path.display()))?;
        }
    }
    Ok((
        store,
        director_core::home::is_trusted(home.as_deref(), OWNED_FILE, &line),
    ))
}

async fn owned_line(path: &Path, store: &MemoryStore) -> Result<String> {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    Ok(format!(
        "{}\t{}",
        canonical.to_string_lossy(),
        store.store_id().await?
    ))
}

fn id(s: &str) -> Result<MemoryId> {
    s.parse().with_context(|| format!("memory id {s}"))
}

fn category(s: &str) -> Result<MemoryCategory> {
    MemoryCategory::parse(s).with_context(|| {
        let all: Vec<_> = MemoryCategory::ALL.iter().map(|c| c.as_str()).collect();
        format!("unknown category `{s}`; one of: {}", all.join(", "))
    })
}

pub async fn run(args: MemoryArgs) -> Result<std::process::ExitCode> {
    let (store, owned) = open(&args.repo, args.state_dir.clone()).await?;
    let json = args.json;
    if !owned && !matches!(args.command, MemoryCommand::Trust) {
        eprintln!(
            "note: Director did not create this memory store, so runs do not use it; \
             read it, then `director memory trust`"
        );
    }
    match args.command {
        MemoryCommand::Add {
            statement,
            category: c,
            pin,
            applies_to,
        } => {
            let mut new = NewMemory::from_user(category(&c)?, statement);
            new.pinned = pin;
            new.applies_to = applies_to;
            match store.add(new).await? {
                Added::New(id) => println!("remembered {id}"),
                Added::Duplicate(id) => println!("already remembered as {id}"),
                Added::Conflict { id, with } => {
                    println!("remembered {id}");
                    for w in with {
                        let other = store.get(w).await?;
                        eprintln!(
                            "warning: this may contradict {w}: \"{}\"\n  keep both, or run `director memory supersede {w} {id}`",
                            other.statement
                        );
                    }
                }
            }
        }
        MemoryCommand::List {
            category: c,
            all,
            pinned,
        } => {
            let f = Filter {
                category: c.as_deref().map(category).transpose()?,
                kind: None,
                include_invalid: all,
                pinned_only: pinned,
            };
            print_records(&store.list(&f).await?, json)?;
        }
        MemoryCommand::Search { query, limit } => {
            print_records(&store.search(&query, limit).await?, json)?;
        }
        MemoryCommand::Show { id: raw } => {
            let id = id(&raw)?;
            let rec = store.get(id).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&rec)?);
            } else {
                print_records(std::slice::from_ref(&rec), false)?;
                println!("  source:   {}", rec.source);
                if !rec.evidence.is_empty() {
                    println!("  evidence: {}", rec.evidence.join(", "));
                }
                if let Some(s) = rec.supersedes {
                    println!("  replaces: {s}");
                }
                if let Some(s) = rec.superseded_by {
                    println!("  replaced by: {s}");
                }
                for r in store.revisions(id).await? {
                    println!("  revision {}: {}", r.revision, r.statement);
                }
            }
        }
        MemoryCommand::Edit { id: raw, statement } => {
            let rec = store.edit(id(&raw)?, &statement).await?;
            println!("{} is now revision {}", rec.id, rec.revision);
        }
        MemoryCommand::Pin { id: raw } => store.set_pinned(id(&raw)?, true).await?,
        MemoryCommand::Unpin { id: raw } => store.set_pinned(id(&raw)?, false).await?,
        MemoryCommand::Forget { id: raw, hard } => {
            store.forget(id(&raw)?, hard).await?;
            println!(
                "{}",
                if hard {
                    "deleted, with its history"
                } else {
                    "forgotten (kept for provenance; `--hard` deletes it)"
                }
            );
        }
        MemoryCommand::Supersede { old, new } => store.supersede(id(&old)?, id(&new)?).await?,
        MemoryCommand::Rollback { id: raw, revision } => {
            let rec = store.rollback(id(&raw)?, revision).await?;
            println!("{} restored as revision {}", rec.id, rec.revision);
        }
        MemoryCommand::Export { out } => {
            let mut text = String::new();
            for r in store.export().await? {
                text.push_str(&serde_json::to_string(&r)?);
                text.push('\n');
            }
            match out {
                Some(p) => {
                    std::fs::write(&p, text).with_context(|| format!("writing {}", p.display()))?
                }
                None => print!("{text}"),
            }
        }
        MemoryCommand::Trust => {
            let path = args
                .state_dir
                .clone()
                .unwrap_or_else(|| args.repo.join(".director"))
                .join("memory.db");
            let home = director_core::home::director_home()
                .context("no home directory to record trust in; set DIRECTOR_HOME")?;
            director_core::home::add_trusted(&home, OWNED_FILE, &owned_line(&path, &store).await?)?;
            println!("runs in this repository now use {}", path.display());
        }
        MemoryCommand::Import {
            file,
            keep_confirmations,
        } => {
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("reading {}", file.display()))?;
            let mut records = Vec::new();
            for (n, line) in text
                .lines()
                .enumerate()
                .filter(|(_, l)| !l.trim().is_empty())
            {
                let mut rec: MemoryRecord = serde_json::from_str(line)
                    .with_context(|| format!("{} line {}", file.display(), n + 1))?;
                if !keep_confirmations {
                    // The file says who confirmed what; only you can.
                    rec.pinned = false;
                    rec.user_confirmed = false;
                    if rec.kind == MemoryKind::Instruction {
                        rec.kind = MemoryKind::Hypothesis;
                    }
                }
                records.push(rec);
            }
            if records.is_empty() {
                bail!("{} has no memory records", file.display());
            }
            let total = records.len();
            let added = store.import(records).await?;
            println!("imported {added} of {total} (the rest were already known)");
            if !keep_confirmations {
                println!(
                    "imported records are unconfirmed and unpinned; pin or confirm the ones you agree with \
                     (or re-import your own export with --keep-confirmations)"
                );
            }
        }
    }
    Ok(std::process::ExitCode::SUCCESS)
}

fn print_records(records: &[MemoryRecord], json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(records)?);
        return Ok(());
    }
    if records.is_empty() {
        println!("no memory records");
    }
    for r in records {
        let mut tags = vec![r.category.as_str(), kind_label(r.kind)];
        if r.pinned {
            tags.push("pinned");
        }
        if !r.valid {
            tags.push(if r.superseded_by.is_some() {
                "superseded"
            } else {
                "forgotten"
            });
        }
        println!("{} [{}] {}", r.id, tags.join(", "), r.statement);
        if !r.applies_to.is_empty() {
            println!("  applies to: {}", r.applies_to.join(", "));
        }
    }
    Ok(())
}

const fn kind_label(k: MemoryKind) -> &'static str {
    match k {
        MemoryKind::Instruction => "confirmed",
        MemoryKind::Observation => "verified",
        MemoryKind::Hypothesis => "unverified",
        MemoryKind::Exploratory => "exploratory",
    }
}
