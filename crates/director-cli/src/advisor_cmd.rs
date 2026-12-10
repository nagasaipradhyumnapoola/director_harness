//! `director advisor`: the Project Advisor (§44). A read-only conversation
//! about the project, side chats attached to a session or task, and
//! explicit handoffs: nothing it proposes happens until `apply`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use director_core::advisor::{self, AdvisorBudget, AdvisorEnv, Applied, Attached, Thread};
use director_core::memory::{Filter, MemoryStore};
use director_core::skill_assist::printable;

/// Model-written text for one line of the terminal.
fn line(s: &str) -> String {
    printable(s, false)
}

#[derive(Args)]
pub struct AdvisorArgs {
    #[command(subcommand)]
    pub command: AdvisorCommand,
    #[arg(long, default_value = ".", global = true)]
    pub repo: PathBuf,
    #[arg(long, global = true)]
    pub state_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    pub json: bool,
}

#[derive(Subcommand)]
pub enum AdvisorCommand {
    /// Ask the Advisor. Starts a thread, or continues one with --thread.
    Ask {
        message: String,
        /// `preset/model` or `account@preset/model`; required for a new
        /// thread, and kept for the thread after that.
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        thread: Option<String>,
        /// Side chat: attach to `claude:<id>`, `codex:<id>` or `task:<id>`.
        #[arg(long)]
        attach: Option<String>,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long, default_value_t = 16)]
        max_turns: u32,
        #[arg(long, default_value_t = 300_000)]
        max_tokens: u64,
    },
    /// Advisor threads, newest first.
    List,
    /// A thread's conversation and its handoffs.
    Show { thread: String },
    /// Apply handoff N (from `show`): print a prompt, save a draft or
    /// proposal, or start the task it describes.
    Apply {
        thread: String,
        /// 1-based, as `show` numbers them.
        n: usize,
        /// Agent to send to, overriding the Advisor's suggestion.
        #[arg(long, conflicts_with = "model")]
        agent: Option<String>,
        /// Model to send to (`preset/model`), overriding the suggestion.
        #[arg(long)]
        model: Option<String>,
        /// Run as a side agent in its own git worktree and branch.
        #[arg(long)]
        worktree: bool,
        /// Start without asking (sending only).
        #[arg(long)]
        yes: bool,
        #[arg(long = "check")]
        checks: Vec<String>,
    },
}

async fn gather(repo: &Path, state: &Path, attach: Option<&str>) -> Result<AdvisorEnv> {
    let memory = match MemoryStore::open(&state.join("memory.db")).await {
        Ok(m) => m
            .list(&Filter::default())
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|r| format!("[{:?}] {}", r.category, r.statement))
            .collect(),
        Err(_) => Vec::new(),
    };
    let db = state.join("director.db");
    let journal = director_core::Journal::open(&db).await?;
    let tasks = journal.recent_tasks(50).await.unwrap_or_default();
    let attached = match attach {
        None => None,
        Some(r) if r.starts_with("task:") => {
            let id = r.trim_start_matches("task:");
            let tid: director_contracts::TaskId = id
                .parse()
                .map_err(|_| anyhow::anyhow!("bad task id `{id}`"))?;
            let goal = journal
                .task_goal(tid)
                .await?
                .with_context(|| format!("no task {id}"))?;
            let state = journal.task_state(tid).await?.unwrap_or_default();
            let evidence = journal.task_evidence(tid).await.unwrap_or_default();
            Some(Attached {
                reference: r.to_owned(),
                text: format!(
                    "Task {id} [{state}]\nGoal:\n{}\nEvidence:\n{}",
                    serde_json::to_string_pretty(&goal)?,
                    serde_json::to_string_pretty(&evidence)?
                ),
            })
        }
        Some(r) => {
            let s = crate::sessions_cmd::find(r)?;
            Some(Attached {
                reference: s.summary.reference(),
                text: director_agents::sessions::to_markdown(&s),
            })
        }
    };
    Ok(AdvisorEnv {
        repo: repo.to_owned(),
        memory,
        tasks,
        attached,
    })
}

fn print_handoffs(t: &Thread, only: Option<&[usize]>) {
    for (i, h) in t.handoffs.iter().enumerate() {
        if only.is_some_and(|o| !o.contains(&i)) {
            continue;
        }
        let state = match (&h.applied_at, &h.applied_to) {
            (Some(_), Some(to)) => format!("applied: {}", line(to)),
            _ => "proposed".into(),
        };
        println!(
            "  [{}] {} - {}{} ({state})",
            i + 1,
            h.kind.label(),
            line(&h.title),
            h.target
                .as_deref()
                .map(|t| format!(" -> {}", line(t)))
                .unwrap_or_default()
        );
    }
}

fn confirm(what: &str) -> bool {
    use std::io::{BufRead, IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        eprintln!("{what}: not started (no terminal to confirm on; pass --yes)");
        return false;
    }
    eprint!("{what}\nStart it? [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim(), "y" | "Y" | "yes")
}

/// A git worktree on a new branch, for a side agent.
fn side_worktree(repo: &Path, state: &Path, name: &str) -> Result<(PathBuf, String)> {
    let path = state.join("worktrees").join(name);
    let branch = format!("director/side-{name}");
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["worktree", "add", "-b", &branch])
        .arg(&path)
        .output()
        .context("running git")?;
    if !out.status.success() {
        bail!(
            "git worktree add failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok((path, branch))
}

pub async fn run(args: AdvisorArgs) -> Result<ExitCode> {
    let repo = args
        .repo
        .canonicalize()
        .with_context(|| format!("repo {}", args.repo.display()))?;
    let state = crate::state_dir(&repo, args.state_dir.clone())?;
    match args.command {
        AdvisorCommand::Ask {
            message,
            model,
            thread,
            attach,
            base_url,
            max_turns,
            max_tokens,
        } => {
            let mut t = match &thread {
                Some(id) => advisor::load(&state, id).with_context(|| format!("thread {id}"))?,
                None => Thread::new(
                    model
                        .clone()
                        .context("a new thread needs --model (preset/model)")?,
                    attach.clone(),
                ),
            };
            if let Some(m) = &model {
                t.model.clone_from(m);
            }
            let attach = attach.or_else(|| t.attached.clone());
            let env = gather(&repo, &state, attach.as_deref()).await?;
            if t.attached.is_none() {
                t.attached = env.attached.as_ref().map(|a| a.reference.clone());
            }
            let provider =
                director_providers::HttpProvider::from_ref(&t.model, base_url.as_deref())
                    .context("--model")?;
            let budget = AdvisorBudget {
                max_turns,
                max_total_tokens: max_tokens,
                ..AdvisorBudget::default()
            };
            let reply = advisor::converse(&provider, &mut t, &message, &env, budget).await;
            advisor::save(&state, &t)?;
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "thread": t.id,
                        "reply": reply.text,
                        "handoffs": reply.new_handoffs.iter().map(|i| &t.handoffs[*i]).collect::<Vec<_>>(),
                        "refused": reply.refused,
                        "stopped": reply.stopped,
                    }))?
                );
            } else {
                println!(
                    "{}",
                    director_core::skill_assist::printable(reply.text.trim(), true)
                );
                if !reply.new_handoffs.is_empty() {
                    println!("\nProposed (nothing happens until you apply one):");
                    print_handoffs(&t, Some(&reply.new_handoffs));
                    println!("  director advisor apply {} <n>", t.id);
                }
                for r in &reply.refused {
                    eprintln!(
                        "refused: the Advisor asked for `{}`, which it does not have",
                        line(r)
                    );
                }
                eprintln!(
                    "thread {} ({} model call(s), {} tokens in, {} out)",
                    t.id, reply.usage.model_calls, reply.usage.tokens_in, reply.usage.tokens_out
                );
            }
            if let Some(why) = reply.stopped {
                bail!("{why}");
            }
        }
        AdvisorCommand::List => {
            let threads = advisor::list(&state);
            if args.json {
                let v: Vec<_> = threads
                    .iter()
                    .map(|t| serde_json::json!({"id": t.id, "title": t.title, "model": t.model,
                        "attached": t.attached, "updated_at": t.updated_at, "handoffs": t.handoffs.len()}))
                    .collect();
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else if threads.is_empty() {
                println!("no Advisor threads");
            } else {
                for t in threads {
                    println!(
                        "{}  {:<24} {}{}",
                        t.id,
                        line(&t.model),
                        line(t.title.as_deref().unwrap_or("")),
                        t.attached
                            .as_deref()
                            .map(|a| format!("  (side chat: {})", line(a)))
                            .unwrap_or_default()
                    );
                }
            }
        }
        AdvisorCommand::Show { thread } => {
            let t = advisor::load(&state, &thread).with_context(|| format!("thread {thread}"))?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&t)?);
            } else {
                print!(
                    "{}",
                    director_core::skill_assist::printable(&advisor::transcript(&t), true)
                );
                if !t.handoffs.is_empty() {
                    println!("Handoffs:");
                    print_handoffs(&t, None);
                }
            }
        }
        AdvisorCommand::Apply {
            thread,
            n,
            agent,
            model,
            worktree,
            yes,
            checks,
        } => {
            let mut t =
                advisor::load(&state, &thread).with_context(|| format!("thread {thread}"))?;
            let index = n.checked_sub(1).context("handoffs are numbered from 1")?;
            match advisor::apply(&state, &mut t, index)? {
                Applied::Prompt(p) => {
                    advisor::save(&state, &t)?;
                    println!("{}", printable(&p, true));
                }
                Applied::Saved(p) => {
                    advisor::save(&state, &t)?;
                    println!("saved to {}", p.display());
                }
                Applied::Send { target, prompt } => {
                    let (agent, model) = match (agent, model, target) {
                        (Some(a), _, _) => (Some(a), None),
                        (None, Some(m), _) => (None, Some(m)),
                        (None, None, Some(t)) if t.contains('/') => (None, Some(t)),
                        (None, None, Some(t)) => (Some(t), None),
                        (None, None, None) => {
                            bail!("this handoff names no agent or model; pass --agent or --model")
                        }
                    };
                    let to = agent.clone().or(model.clone()).unwrap_or_default();
                    // The whole task is shown, not only its title: the model
                    // wrote it, and the user is about to run it.
                    let what = format!(
                        "The Advisor's handoff \"{}\" will run as a task on {}{} in {}.\n\
                         --- task ---\n{}\n--- end of task ---",
                        line(&t.handoffs[index].title),
                        line(&to),
                        if worktree {
                            ", in a new git worktree"
                        } else {
                            ""
                        },
                        repo.display(),
                        printable(prompt.trim(), true)
                    );
                    if !yes && !confirm(&what) {
                        return Ok(ExitCode::from(3));
                    }
                    let (dir, place) = if worktree {
                        let name = format!("{}-{n}", t.id);
                        let (p, b) = side_worktree(&repo, &state, &name)?;
                        let place = format!("{to}, worktree {} on {b}", p.display());
                        (p, place)
                    } else {
                        (repo.clone(), to.clone())
                    };
                    advisor::mark_sent(&mut t, index, &place);
                    advisor::save(&state, &t)?;
                    eprintln!("starting: {}", line(&place));
                    let mut cmd = tokio::process::Command::new(std::env::current_exe()?);
                    cmd.arg("run")
                        .arg("--repo")
                        .arg(&dir)
                        // `--task=` keeps a task that starts with `-` a value.
                        .arg(format!("--task={prompt}"));
                    if let Some(a) = &agent {
                        cmd.args(["--agent", a]);
                    }
                    if let Some(m) = &model {
                        cmd.args(["--model", m]);
                    }
                    for c in &checks {
                        cmd.args(["--check", c]);
                    }
                    let status = cmd.status().await?;
                    return Ok(ExitCode::from(
                        u8::try_from(status.code().unwrap_or(1)).unwrap_or(1),
                    ));
                }
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}
