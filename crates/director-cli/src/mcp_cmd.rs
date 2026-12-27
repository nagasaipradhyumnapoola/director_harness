//! `director mcp`: MCP servers added once, for every agent (ADR-045,
//! ADR-070).

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand, ValueEnum};
use director_agents::mcp::{self, McpServer};
use director_agents::mcp_from::{self, Read};
use director_agents::settings;
use director_connect::mcp::list::{Row, Servers, State, Who};
use director_connect::mcp::{bridge, note, sign_in, vault};
use director_core::home::Project;
use director_providers::keys::{KeyStore, default_store};

#[derive(Debug, Args)]
pub struct McpArgs {
    #[command(subcommand)]
    command: McpCommand,
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Switch {
    On,
    Off,
}

#[derive(Debug, Subcommand)]
enum McpCommand {
    /// Adds a server: `director mcp add NAME -- COMMAND ARGS...` or
    /// `director mcp add NAME --url https://...`.
    Add {
        name: String,
        #[arg(long)]
        url: Option<String>,
        /// A variable the server needs, passed from Director's environment
        /// by name (repeatable). Its value is never written down.
        #[arg(long = "env")]
        env: Vec<String>,
        /// A variable of the command, or a header for the URL, whose value
        /// is asked for and kept in the OS keychain (repeatable). Agents
        /// do not get it.
        #[arg(long)]
        private: Vec<String>,
        /// It is signed in to in the browser, with `director mcp sign-in`.
        #[arg(long)]
        sign_in: bool,
        /// The app to sign in as, for a server that registers none itself.
        #[arg(long, requires = "sign_in")]
        client_id: Option<String>,
        /// Replace a server of that name.
        #[arg(long)]
        replace: bool,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Adds what a server's documentation shows: an address, a command,
    /// `mcpServers` settings, or a line like `claude mcp add ...`. Without
    /// TEXT it is read from standard input, and stays out of the history of
    /// your shell.
    Paste {
        text: Option<String>,
        #[arg(long)]
        replace: bool,
    },
    /// The servers, and whether they can be used.
    List,
    Remove {
        name: String,
    },
    /// Starts or reaches a server as an agent would, and lists its tools.
    Check {
        name: String,
    },
    /// Signs in to a server in the browser, once for every agent.
    SignIn {
        name: String,
        /// Only print the address.
        #[arg(long)]
        no_browser: bool,
    },
    SignOut {
        name: String,
    },
    /// Says whether an agent, or the agents of a project, get a server.
    Switch {
        name: String,
        to: Switch,
        #[arg(long, required_unless_present = "project")]
        agent: Vec<String>,
        /// A folder of the project.
        #[arg(long)]
        project: Vec<PathBuf>,
    },
    /// The servers your agents have in their own settings.
    Find,
    /// Takes one of these over, for every agent.
    Copy {
        agent: String,
        name: String,
    },
    /// Keeps the servers in the file of an agent that reads only its own.
    /// What you wrote there stays.
    Keep {
        agent: String,
        to: Switch,
    },
    /// What agents start instead of a server with a sign-in or private
    /// values.
    #[command(hide = true)]
    Bridge {
        #[arg(long)]
        home: PathBuf,
        /// The chat's folder for what the server shows.
        #[arg(long)]
        views: Option<PathBuf>,
        name: String,
    },
}

fn e(s: String) -> anyhow::Error {
    anyhow!(s)
}

/// The id of the project `repo` is, or is a workspace of.
pub fn project_of(home: &Path, repo: &Path) -> String {
    if let Some((p, _)) = director_core::worktrees::owner(home, repo) {
        return p.id();
    }
    let dir = director_core::home::project_state_dir(home, repo);
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned());
    name.unwrap_or_default()
}

fn projects(home: &Path) -> Vec<(String, PathBuf)> {
    director_core::home::projects(home)
        .into_iter()
        .filter(|p| director_core::worktrees::owner(home, &p.repo).is_none())
        .map(|p: Project| (p.id(), p.repo))
        .collect()
}

pub async fn run(args: McpArgs) -> Result<ExitCode> {
    let keys: Arc<dyn KeyStore> = Arc::from(default_store());
    let home = match &args.command {
        McpCommand::Bridge { home, views, name } => {
            let run = bridge::run(home, keys, name, views.clone());
            let code = run.await.map_err(e)?;
            return Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)));
        }
        _ => director_core::home::director_home()
            .context("no home directory for Director's state; set DIRECTOR_HOME")?,
    };
    let m = Servers {
        home: &home,
        user: settings::user_folder(),
        exe: std::env::current_exe()?,
        keys: keys.as_ref(),
    };
    match args.command {
        McpCommand::Bridge { .. } => {}
        McpCommand::Add {
            name,
            url,
            env,
            private,
            sign_in,
            client_id,
            replace,
            command,
        } => {
            let mut words = command.into_iter();
            let mut r = Read {
                name: name.clone(),
                server: McpServer {
                    command: words.next(),
                    args: words.collect(),
                    env,
                    url,
                    private,
                    sign_in,
                    client: client_id,
                    ..McpServer::default()
                },
                ..Read::default()
            };
            // Before anything is asked for.
            mcp::check_name(&name).map_err(e)?;
            r.server.check().map_err(e)?;
            if !replace && m.get(&name).is_ok() {
                bail!("there is already a server called {name} (--replace replaces it)");
            }
            for p in &r.server.private {
                if std::env::var_os(mcp::variable(&name, p)).is_none() {
                    let v = crate::secrets_cmd::read_value(p, None)?;
                    r.values.insert(p.clone(), v);
                }
            }
            m.add(vec![r], replace).map_err(e)?;
            println!("{name} reaches every agent from its next run.");
            if sign_in {
                println!("Sign in with `director mcp sign-in {name}`.");
            }
        }
        McpCommand::Paste { text, replace } => {
            let text = match text {
                Some(t) => t,
                None => std::io::read_to_string(std::io::stdin())?,
            };
            let all = mcp_from::pasted(&text).map_err(e)?;
            let names = m.add(all, replace).map_err(e)?;
            println!(
                "Added: {}. They reach agents from their next run.",
                names.join(", ")
            );
        }
        McpCommand::List => list(&m.rows().map_err(e)?, args.json)?,
        McpCommand::Remove { name } => {
            m.remove(&name).map_err(e)?;
            println!("{name} was removed.");
        }
        McpCommand::Check { name } => {
            let s = m.get(&name).map_err(e)?;
            let tools = bridge::tools(&home, Arc::clone(&keys), &name, &s)
                .await
                .map_err(e)?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&tools)?);
            } else {
                println!("{name} answers. Its {} tools:", tools.len());
                for t in tools {
                    println!("  {t}");
                }
            }
        }
        McpCommand::SignIn { name, no_browser } => {
            sign_in_to(&m, &name, no_browser).await?;
        }
        McpCommand::SignOut { name } => {
            m.sign_out(&name).map_err(e)?;
            println!(
                "Signed out of {name}. The server may still list Director as an app of yours."
            );
        }
        McpCommand::Switch {
            name,
            to,
            agent,
            project,
        } => {
            let s = m.get(&name).map_err(e)?;
            let mut who = Who {
                not_for: s.not_for,
                not_in: s.not_in,
                only_in: s.only_in,
            };
            let set = |l: &mut Vec<String>, x: String, there: bool| {
                l.retain(|y| *y != x);
                if there {
                    l.push(x);
                }
            };
            for a in agent {
                if director_agents::registry::find(&a).is_none() {
                    bail!("no agent is called {a}");
                }
                set(&mut who.not_for, a, to == Switch::Off);
            }
            for p in project {
                let id = project_of(&home, &p);
                match &mut who.only_in {
                    Some(only) => set(only, id, to == Switch::On),
                    None => set(&mut who.not_in, id, to == Switch::Off),
                }
            }
            m.who(&name, who).map_err(e)?;
            println!("Saved. It holds from each agent's next run.");
        }
        McpCommand::Find => {
            let all = m.found(&projects(&home)).map_err(e)?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&all)?);
            } else if all.is_empty() {
                println!("Your agents have no servers of their own.");
            } else {
                for f in all {
                    let of = f
                        .project
                        .map_or(String::new(), |p| format!("  (only in {p})"));
                    println!(
                        "{:<8} {:<16} {}{of}",
                        f.agent,
                        f.read.name,
                        what(&f.read.server)
                    );
                }
                println!("`director mcp copy AGENT NAME` takes one over for every agent.");
            }
        }
        McpCommand::Copy { agent, name } => {
            let projects = projects(&home);
            let all = m.found(&projects).map_err(e)?;
            let one = all.iter().find(|f| f.agent == agent && f.read.name == name);
            let project = one.and_then(|f| f.project.clone());
            m.copy(&agent, &name, project.as_deref(), &projects)
                .map_err(e)?;
            println!("{name} reaches every agent from its next run.");
        }
        McpCommand::Keep { agent, to } => {
            m.keep(&agent, to == Switch::On).map_err(e)?;
            println!("Saved.");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn what(s: &McpServer) -> String {
    match (&s.command, &s.url) {
        (_, Some(u)) => u.clone(),
        (Some(c), None) => std::iter::once(c.as_str())
            .chain(s.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" "),
        (None, None) => String::new(),
    }
}

fn list(rows: &[Row], json: bool) -> Result<()> {
    if json {
        // The names are the keys, as in the file.
        let all: serde_json::Map<_, _> = rows
            .iter()
            .map(|r| Ok((r.name.clone(), serde_json::to_value(r)?)))
            .collect::<Result<_>>()?;
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({"servers": all}))?
        );
        return Ok(());
    }
    if rows.is_empty() {
        println!("No MCP servers. `director mcp add NAME -- COMMAND` adds one.");
    }
    for r in rows {
        let state = match r.state {
            State::Ready => "ready",
            State::NeedsSignIn => "needs sign-in",
            State::NeedsValue => "needs a value",
            State::NotFound => "command not found",
            State::Failed => "failed",
        };
        let env = if r.server.env.is_empty() {
            String::new()
        } else {
            format!("  (env: {})", r.server.env.join(", "))
        };
        println!("{:<16} {state:<18} {}{env}", r.name, what(&r.server));
        if let Some(w) = &r.why {
            println!("{:<16} {w}", "");
        }
    }
    Ok(())
}

async fn sign_in_to(m: &Servers<'_>, name: &str, no_browser: bool) -> Result<()> {
    let s = m.get(name).map_err(e)?;
    let begun = sign_in::begin(&s).await.map_err(e)?;
    m.signs_in(name).map_err(e)?;
    let done = in_the_browser(name, begun, no_browser)
        .await
        .and_then(|session| vault::set_session(m.keys, name, &session));
    note(m.home, name, &done.clone().map(|()| None));
    done.map_err(e)?;
    println!("Signed in. Every agent can use {name} from its next run.");
    Ok(())
}

/// Shows the page to sign in at and waits for it, or for the address that a
/// browser elsewhere ended at.
pub async fn in_the_browser(
    name: &str,
    begun: sign_in::Begun,
    no_browser: bool,
) -> Result<sign_in::Session, String> {
    println!("Sign in to {name} in your browser:\n\n  {}\n", begun.url);
    if !no_browser && director_server::show_page(&begun.url).is_err() {
        println!("No browser could be opened here: open the address yourself.");
    }
    println!(
        "If the browser is on another computer, it ends at a page that cannot be shown: paste\n\
         that page's address here."
    );
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    // A thread of its own: a read of the terminal cannot be stopped.
    std::thread::spawn(move || {
        let mut l = String::new();
        while std::io::stdin().read_line(&mut l).is_ok_and(|n| n > 0) {
            if !l.trim().is_empty() {
                let _ = tx.blocking_send(l);
                return;
            }
            l.clear();
        }
    });
    begun.wait(rx).await
}
