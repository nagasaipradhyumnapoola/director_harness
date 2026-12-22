//! `director mcp`: MCP servers added once, for every agent (ADR-045).

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand};
use director_agents::mcp::{self, McpServer};

#[derive(Debug, Args)]
pub struct McpArgs {
    #[command(subcommand)]
    command: McpCommand,
    #[arg(long, global = true)]
    json: bool,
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
        /// Replace a server of that name.
        #[arg(long)]
        replace: bool,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// The servers every agent gets.
    List,
    Remove {
        name: String,
    },
}

pub fn run(args: McpArgs) -> Result<()> {
    let home = director_core::home::director_home()
        .context("no home directory for Director's state; set DIRECTOR_HOME")?;
    let e = |s: String| anyhow!(s);
    let mut r = mcp::load(&home).map_err(e)?;
    match args.command {
        McpCommand::Add {
            name,
            url,
            env,
            replace,
            command,
        } => {
            mcp::check_name(&name).map_err(e)?;
            if r.servers.contains_key(&name) && !replace {
                bail!("there is already a server called {name} (--replace replaces it)");
            }
            let mut words = command.into_iter();
            let s = McpServer {
                command: words.next(),
                args: words.collect(),
                env,
                url,
            };
            s.check().map_err(e)?;
            r.servers.insert(name.clone(), s);
            mcp::save(&home, &r).map_err(e)?;
            println!("{name} reaches every agent from its next run.");
        }
        McpCommand::List => {
            if args.json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else if r.servers.is_empty() {
                println!("No MCP servers. `director mcp add NAME -- COMMAND` adds one.");
            } else {
                for (n, s) in &r.servers {
                    let what = match (&s.command, &s.url) {
                        (_, Some(u)) => u.clone(),
                        (Some(c), None) => std::iter::once(c.as_str())
                            .chain(s.args.iter().map(String::as_str))
                            .collect::<Vec<_>>()
                            .join(" "),
                        (None, None) => String::new(),
                    };
                    let env = if s.env.is_empty() {
                        String::new()
                    } else {
                        format!("  (env: {})", s.env.join(", "))
                    };
                    println!("{n:<16} {what}{env}");
                }
            }
        }
        McpCommand::Remove { name } => {
            if r.servers.remove(&name).is_none() {
                bail!("there is no server called {name}");
            }
            mcp::save(&home, &r).map_err(e)?;
            println!("{name} was removed.");
        }
    }
    Ok(())
}
