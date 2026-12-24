//! `director sessions`: Agent Session History (§58). Find, search,
//! preview, import and export other harnesses' sessions, resume them with
//! their own harness and model, or continue them, labelled reconstructed,
//! on a model the user names.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand, ValueEnum};
use director_agents::sessions::{self, Continuation, Harness, Role, Session};
use serde_json::json;

#[derive(Args)]
pub struct SessionsArgs {
    #[command(subcommand)]
    pub command: SessionsCommand,
    #[arg(long, global = true)]
    pub json: bool,
    /// Those on this machine (`director host list`), to list, search and
    /// show.
    #[arg(long, global = true)]
    pub host: Option<String>,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum HarnessArg {
    All,
    Claude,
    Codex,
    Gemini,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Format {
    Markdown,
    Json,
}

#[derive(Subcommand)]
pub enum SessionsCommand {
    /// Recent sessions of Claude Code, Codex and Gemini CLI, and imported ones.
    List {
        #[arg(long, value_enum, default_value = "all")]
        harness: HarnessArg,
        /// Only sessions whose folder contains this text.
        #[arg(long)]
        project: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Sessions whose title, folder or messages contain the text.
    Search {
        query: String,
        #[arg(long, value_enum, default_value = "all")]
        harness: HarnessArg,
        #[arg(long, default_value_t = 200)]
        scan: usize,
    },
    /// One session: model, folder, files, and its last turns.
    Show {
        /// `claude:<id>`, `codex:<id>` or `gemini:<id>`; a unique id prefix is enough.
        session: String,
        #[arg(long, default_value_t = 12)]
        turns: usize,
    },
    /// Keep a copy in Director's session history (no credentials).
    Import { session: String },
    Export {
        session: String,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, value_enum, default_value = "markdown")]
        format: Format,
    },
    /// Resume with the original harness and model. Interactive, or one
    /// headless turn with --prompt. Refuses, with the reason, when exact
    /// continuation is impossible.
    Resume {
        session: String,
        #[arg(long)]
        prompt: Option<String>,
        /// Only print the command.
        #[arg(long)]
        dry_run: bool,
    },
    /// Continue from the transcript on a model or agent you name, as a
    /// Director run labelled reconstructed. Never picks a model for you.
    Continue {
        session: String,
        /// What to do next.
        #[arg(long)]
        task: String,
        #[arg(long, conflicts_with = "agent", required_unless_present = "agent")]
        model: Option<String>,
        #[arg(long)]
        agent: Option<String>,
        /// Checks for the Completion Gate, as in `director run`.
        #[arg(long = "check")]
        checks: Vec<String>,
        /// Transcript characters to carry over.
        #[arg(long, default_value_t = 40_000)]
        budget: usize,
    },
}

const fn harnesses(h: HarnessArg) -> &'static [Harness] {
    match h {
        HarnessArg::All => &Harness::ALL,
        HarnessArg::Claude => &[Harness::ClaudeCode],
        HarnessArg::Codex => &[Harness::Codex],
        HarnessArg::Gemini => &[Harness::Gemini],
    }
}

/// The same question for the `director` on another machine.
fn there(c: &SessionsCommand, json: bool) -> Result<Vec<String>> {
    let mut a = vec!["sessions".to_owned()];
    if json {
        a.push("--json".into());
    }
    let only = |h: HarnessArg| match h {
        // An older one there may know fewer.
        HarnessArg::All => None,
        h => h
            .to_possible_value()
            .map(|v| format!("--harness={}", v.get_name())),
    };
    match c {
        SessionsCommand::List {
            harness,
            project,
            limit,
        } => {
            a.extend(["list".into(), format!("--limit={limit}")]);
            a.extend(only(*harness));
            a.extend(project.as_ref().map(|p| format!("--project={p}")));
        }
        SessionsCommand::Search {
            query,
            harness,
            scan,
        } => {
            a.extend(["search".into(), format!("--scan={scan}")]);
            a.extend(only(*harness));
            a.extend(["--".into(), query.clone()]);
        }
        SessionsCommand::Show { session, turns } => a.extend([
            "show".into(),
            format!("--turns={turns}"),
            "--".into(),
            session.clone(),
        ]),
        _ => bail!("--host is for list, search and show: the rest is done on the machine itself"),
    }
    Ok(a)
}

fn home() -> Option<PathBuf> {
    director_core::home::director_home()
}

fn all_sessions(hs: &[Harness], limit: usize) -> Vec<(Session, bool)> {
    sessions::all_sessions(hs, limit, home().as_deref())
}

pub(crate) fn find(reference: &str) -> Result<Session> {
    sessions::find(reference, home().as_deref())
        .map_err(|e| anyhow::anyhow!("{e} (director sessions list)"))
}

fn row(s: &Session, imported: bool) -> String {
    format!(
        "{:<48} {:<20} {:<18} {} {}",
        s.summary.reference(),
        s.summary.model.as_deref().unwrap_or("?"),
        s.summary
            .updated_at
            .as_deref()
            .map_or("?", |t| t.get(..16).unwrap_or(t)),
        if imported { "*" } else { " " },
        s.summary.title.as_deref().unwrap_or("(untitled)")
    )
}

fn print_list(rows: &[(Session, bool)], json_out: bool) -> Result<()> {
    if json_out {
        let v: Vec<_> = rows
            .iter()
            .map(|(s, i)| json!({"reference": s.summary.reference(), "summary": s.summary, "imported": i}))
            .collect();
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    if rows.is_empty() {
        println!("no sessions found");
        return Ok(());
    }
    println!(
        "{:<48} {:<20} {:<18}   TITLE   (* = imported)",
        "SESSION", "MODEL", "UPDATED"
    );
    for (s, i) in rows {
        println!("{}", row(s, *i));
    }
    Ok(())
}

pub async fn run(args: SessionsArgs) -> Result<ExitCode> {
    let json_out = args.json;
    if let Some(name) = &args.host {
        let host = crate::host_cmd::find(name)?;
        let ask = there(&args.command, json_out)?;
        let ask: Vec<&str> = ask.iter().map(String::as_str).collect();
        let out = host.ask(&ask, std::time::Duration::from_secs(90)).await?;
        let text = String::from_utf8_lossy(&out);
        print!("{}", director_core::skill_assist::printable(&text, true));
        return Ok(ExitCode::SUCCESS);
    }
    match args.command {
        SessionsCommand::List {
            harness,
            project,
            limit,
        } => {
            let mut rows = all_sessions(harnesses(harness), limit.max(1) * 4);
            if let Some(p) = &project {
                let p = p.to_lowercase();
                rows.retain(|(s, _)| {
                    s.summary
                        .cwd
                        .as_deref()
                        .is_some_and(|c| c.to_string_lossy().to_lowercase().contains(&p))
                });
            }
            rows.truncate(limit);
            print_list(&rows, json_out)?;
        }
        SessionsCommand::Search {
            query,
            harness,
            scan,
        } => {
            let rows: Vec<_> = all_sessions(harnesses(harness), scan)
                .into_iter()
                .filter(|(s, _)| sessions::matches(s, &query))
                .collect();
            print_list(&rows, json_out)?;
        }
        SessionsCommand::Show { session, turns } => {
            let s = find(&session)?;
            let below = sessions::subagents(&s);
            if json_out {
                let mut v = json!(s);
                v["subagents"] = below
                    .iter()
                    .map(|b| json!({"reference": b.summary.reference(), "summary": b.summary}))
                    .collect();
                println!("{}", serde_json::to_string_pretty(&v)?);
                return Ok(ExitCode::SUCCESS);
            }
            let m = &s.summary;
            println!("{}  {}", m.reference(), m.title.as_deref().unwrap_or(""));
            println!(
                "  harness:  {} {}",
                m.harness.map_or("?", Harness::label),
                m.harness_version.as_deref().unwrap_or("")
            );
            println!("  model:    {}", m.model.as_deref().unwrap_or("unknown"));
            if let Some(r) = &m.reasoning {
                println!("  effort:   {r}");
            }
            println!(
                "  folder:   {}",
                m.cwd
                    .as_deref()
                    .map_or_else(|| "unknown".into(), |c| c.display().to_string())
            );
            if let Some(b) = &m.git_branch {
                println!("  branch:   {b}");
            }
            println!(
                "  when:     {} .. {}",
                m.started_at.as_deref().unwrap_or("?"),
                m.updated_at.as_deref().unwrap_or("?")
            );
            println!("  messages: {}", m.messages);
            if !s.files.is_empty() {
                println!("  files:    {}", s.files.join(", "));
            }
            for (n, b) in below.iter().enumerate() {
                println!(
                    "  {}  {}  {}",
                    if n == 0 { "agents: " } else { "        " },
                    b.summary.reference(),
                    b.summary.title.as_deref().unwrap_or("")
                );
            }
            println!();
            let skip = s.turns.len().saturating_sub(turns);
            for t in &s.turns[skip..] {
                let who = match t.role {
                    Role::User => "user".to_owned(),
                    Role::Assistant => "assistant".to_owned(),
                    Role::Tool => format!("tool {}", t.tool.as_deref().unwrap_or("")),
                    Role::ToolResult => "result".to_owned(),
                };
                let text: String = t.text.trim().chars().take(400).collect();
                println!("[{who}] {text}\n");
            }
            match sessions::plan_installed(m, None) {
                Continuation::Native { .. } => println!(
                    "resume: director sessions resume {} (same harness, {})",
                    m.reference(),
                    m.model.as_deref().unwrap_or("its default model")
                ),
                Continuation::Reconstructed { reason } => println!(
                    "exact resume is not possible: {reason}\n\
                     continue instead: director sessions continue {} --model <preset/model> --task ...",
                    m.reference()
                ),
            }
        }
        SessionsCommand::Import { session } => {
            let s = find(&session)?;
            let h = home().context("no home directory; set DIRECTOR_HOME")?;
            let p = sessions::import(&h, &s)?;
            println!(
                "imported {} ({} messages, {} turns) to {}",
                s.summary.reference(),
                s.summary.messages,
                s.turns.len(),
                p.display()
            );
        }
        SessionsCommand::Export {
            session,
            out,
            format,
        } => {
            let s = find(&session)?;
            let text = match format {
                Format::Markdown => sessions::to_markdown(&s),
                Format::Json => serde_json::to_string_pretty(&s)?,
            };
            std::fs::write(&out, text).with_context(|| format!("writing {}", out.display()))?;
            println!("exported {} to {}", s.summary.reference(), out.display());
        }
        SessionsCommand::Resume {
            session,
            prompt,
            dry_run,
        } => {
            let s = find(&session)?;
            let c = sessions::plan_installed(&s.summary, prompt.as_deref());
            if json_out && dry_run {
                println!("{}", serde_json::to_string_pretty(&c)?);
                return Ok(ExitCode::SUCCESS);
            }
            match &c {
                Continuation::Reconstructed { reason } => {
                    eprintln!(
                        "cannot resume {} exactly: {reason}.\n\
                         The original session is untouched. To continue from its transcript on a \
                         model you choose, labelled reconstructed:\n  \
                         director sessions continue {} --model <preset/model> --task \"...\"",
                        s.summary.reference(),
                        s.summary.reference()
                    );
                    return Ok(ExitCode::from(3));
                }
                Continuation::Native {
                    exe, args, notes, ..
                } => {
                    for n in notes {
                        eprintln!("note: {n}");
                    }
                    if dry_run {
                        println!("{} {}", exe.display(), args.join(" "));
                        return Ok(ExitCode::SUCCESS);
                    }
                }
            }
            let status = sessions::command(&c)
                .context("no command")?
                .status()
                .await
                .context("starting the harness")?;
            return Ok(if status.success() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            });
        }
        SessionsCommand::Continue {
            session,
            task,
            model,
            agent,
            checks,
            budget,
        } => {
            let s = find(&session)?;
            let prompt = sessions::reconstruct(&s, &task, budget);
            let repo = s
                .summary
                .cwd
                .clone()
                .filter(|c| c.is_dir())
                .unwrap_or_else(|| PathBuf::from("."));
            eprintln!(
                "{} {} -> {} in {} (reconstructed from the transcript; the original model was {})",
                sessions::RECONSTRUCTED,
                s.summary.reference(),
                model.as_deref().or(agent.as_deref()).unwrap_or("?"),
                repo.display(),
                s.summary.model.as_deref().unwrap_or("unknown")
            );
            let mut cmd = tokio::process::Command::new(std::env::current_exe()?);
            cmd.arg("run")
                .arg("--repo")
                .arg(&repo)
                .arg("--task")
                .arg(&prompt);
            if let Some(m) = &model {
                cmd.args(["--model", m]);
            }
            if let Some(a) = &agent {
                cmd.args(["--agent", a]);
            }
            for c in &checks {
                cmd.args(["--check", c]);
            }
            if json_out {
                cmd.arg("--json");
            }
            let status = cmd.status().await?;
            return Ok(ExitCode::from(
                u8::try_from(status.code().unwrap_or(1)).unwrap_or(1),
            ));
        }
    }
    Ok(ExitCode::SUCCESS)
}
