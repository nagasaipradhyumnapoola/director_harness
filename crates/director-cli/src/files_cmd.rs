//! `director files`, `director terminal` and `director ports` (O-G01): the
//! same command for the project on this computer, or with `--host` for its
//! copy on one of your machines (`director host deploy`).

use std::io::{Read, Write};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use director_cloud::host::{Host, Port, RemoteFile};
use director_tools::project_files as files;
use serde::Serialize;
use serde_json::json;

use crate::host_cmd::{self, LentTo};

macro_rules! say {
    ($($t:tt)*) => {
        println!("{}", director_core::skill_assist::printable(&format!($($t)*), true))
    };
}

/// Where the command acts: this computer, or the project's copy on a host.
#[derive(Args, Clone)]
pub struct Place {
    /// The project's copy on this machine (`director host list`).
    #[arg(long, global = true)]
    host: Option<String>,
    #[arg(long, global = true, default_value = ".")]
    repo: PathBuf,
    #[arg(long, global = true)]
    state_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Args)]
pub struct FilesArgs {
    #[command(flatten)]
    at: Place,
    #[command(subcommand)]
    command: FilesCommand,
}

#[derive(Subcommand)]
enum FilesCommand {
    /// A folder of the project (default: the project itself), with what git
    /// says about each.
    Ls { path: Option<String> },
    /// Copy a file of the project here; `-` for standard output.
    Get {
        path: String,
        local: PathBuf,
        /// Refuse a larger file.
        #[arg(long, default_value_t = MAX)]
        max_bytes: u64,
    },
    /// Copy a file into the project; `-` for standard input.
    Put {
        local: PathBuf,
        path: String,
        /// Refuse to replace a file.
        #[arg(long)]
        new: bool,
    },
    /// Files by name, or with --text the lines that hold the text.
    Find {
        query: String,
        #[arg(long)]
        text: bool,
        /// The query is a pattern (a regular expression).
        #[arg(long)]
        pattern: bool,
    },
    /// Move or rename a file or folder.
    Mv { from: String, to: String },
    /// Delete a file, or with --recursive a folder.
    Rm {
        path: String,
        #[arg(long)]
        recursive: bool,
    },
}

/// Files copied whole through memory.
const MAX: u64 = 512 * 1024 * 1024;

#[derive(Args)]
pub struct TerminalArgs {
    #[command(flatten)]
    at: Place,
    /// With the secrets of the project that may go to your machines: all of
    /// them, or with `=agents` those agents may have. Only with --host; here
    /// `director secrets run` does it.
    #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "all", requires = "host")]
    secrets: Option<LentTo>,
    /// The most memory, in MB, that what runs there may use together. Only
    /// with --host, which needs systemd.
    #[arg(long, requires = "host", value_parser = clap::value_parser!(u64).range(32..=1_048_576))]
    memory: Option<u64>,
    /// The command; without one, a shell.
    #[arg(last = true)]
    command: Vec<String>,
}

#[derive(Args)]
pub struct PortsArgs {
    #[command(flatten)]
    at: Place,
    #[command(subcommand)]
    command: Option<PortsCommand>,
}

#[derive(Subcommand)]
enum PortsCommand {
    /// Ports something listens on (the default).
    List,
    /// Open a port of the host on this computer until Ctrl-C.
    Forward {
        port: u16,
        /// The port here (default: the same).
        #[arg(long)]
        local: Option<u16>,
    },
}

/// The host, and the project's folder on it.
fn remote(at: &Place, name: &str) -> Result<(Host, String)> {
    let state = crate::cloud_cmd::project_state(&at.repo, at.state_dir.clone())?;
    let d = host_cmd::deployments(&state)?
        .into_iter()
        .find(|d| d.host == name)
        .with_context(|| {
            format!("this project is not on {name}: `director host deploy {name}` puts it there")
        })?;
    Ok((host_cmd::find(name)?, d.dir))
}

fn root(at: &Place) -> Result<PathBuf> {
    at.repo
        .canonicalize()
        .with_context(|| format!("{}", at.repo.display()))
}

fn print_json(v: &impl Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

pub async fn files(a: FilesArgs) -> Result<()> {
    let at = &a.at;
    let there = match &at.host {
        Some(h) => Some(remote(at, h)?),
        None => None,
    };
    let here = || root(at);
    match a.command {
        FilesCommand::Ls { path } => {
            let path = path.unwrap_or_default();
            let listed: Vec<RemoteFile> = match &there {
                Some((h, dir)) => {
                    let mut l = h
                        .list(Some(dir), if path.is_empty() { "." } else { &path })
                        .await?;
                    if let Some(g) = h.git_status(dir).await? {
                        let at = path.trim_matches('/');
                        for f in &mut l {
                            let p = if at.is_empty() || at == "." {
                                f.name.clone()
                            } else {
                                format!("{at}/{}", f.name)
                            };
                            f.git = g.of(&p, f.kind == "dir");
                        }
                    }
                    files::sort(&mut l);
                    l
                }
                None => {
                    let root = here()?;
                    let mut l = files::list(&root, &path)?;
                    if let Some(g) = director_tools::git_status(&root).await {
                        files::mark(&mut l, &path, &g);
                    }
                    l.into_iter()
                        .map(|e| RemoteFile {
                            name: e.name,
                            kind: e.kind,
                            size: e.size,
                            git: e.git,
                        })
                        .collect()
                }
            };
            if at.json {
                return print_json(&listed);
            }
            for f in listed {
                let git = f
                    .git
                    .map(|g| format!("  ({})", git_word(g)))
                    .unwrap_or_default();
                match f.kind.as_str() {
                    "dir" => say!("{:>12}  {}/{git}", "", f.name),
                    "link" => say!("{:>12}  {} (link){git}", "", f.name),
                    _ => say!("{:>12}  {}{git}", f.size, f.name),
                }
            }
        }
        FilesCommand::Get {
            path,
            local,
            max_bytes,
        } => {
            let b = match &there {
                Some((h, dir)) => h.read(Some(dir), &path, max_bytes).await?,
                None => files::read(&here()?, &path, max_bytes)?,
            };
            if local.as_os_str() == "-" {
                std::io::stdout().lock().write_all(&b)?;
                return Ok(());
            }
            std::fs::write(&local, &b).with_context(|| format!("{}", local.display()))?;
            if at.json {
                return print_json(&json!({ "bytes": b.len(), "to": local }));
            }
            say!("{} bytes to {}", b.len(), local.display());
        }
        FilesCommand::Put { local, path, new } => {
            let b = if local.as_os_str() == "-" {
                let mut b = Vec::new();
                std::io::stdin().lock().read_to_end(&mut b)?;
                b
            } else {
                std::fs::read(&local).with_context(|| format!("{}", local.display()))?
            };
            match &there {
                Some((h, dir)) => {
                    h.write(Some(dir), &path, &b, !new).await?;
                }
                None => files::write(&here()?, &path, &b, !new)?,
            }
            if at.json {
                return print_json(&json!({ "bytes": b.len(), "to": path }));
            }
            say!("{} bytes to {path}", b.len());
        }
        FilesCommand::Find {
            query,
            text,
            pattern,
        } => {
            let wanted =
                director_tools::Wanted::new(&query, pattern).map_err(anyhow::Error::msg)?;
            let mut found = match &there {
                Some((h, dir)) => h.find(dir, &query, &wanted, text).await?,
                None => {
                    let root = here()?;
                    tokio::task::spawn_blocking(move || {
                        director_tools::find_files(&root, &wanted, text)
                    })
                    .await?
                }
            };
            found.truncate(director_tools::MAX_FOUND);
            if at.json {
                return print_json(&found);
            }
            for f in found {
                match (f.line, f.text) {
                    (Some(n), Some(t)) => say!("{}:{n}: {t}", f.path),
                    _ => say!("{}", f.path),
                }
            }
        }
        FilesCommand::Mv { from, to } => {
            files::entry_path(&from)?;
            files::entry_path(&to)?;
            match &there {
                Some((h, dir)) => h.rename(dir, &from, &to).await?,
                None => files::rename(&here()?, &from, &to)?,
            }
            if at.json {
                return print_json(&json!({ "from": from, "to": to }));
            }
            say!("{from} is now {to}");
        }
        FilesCommand::Rm { path, recursive } => {
            files::entry_path(&path)?;
            match &there {
                Some((h, dir)) => h.remove(dir, &path, recursive).await?,
                None => files::remove(&here()?, &path, recursive)?,
            }
            if at.json {
                return print_json(&json!({ "removed": path }));
            }
            say!("{path} deleted");
        }
    }
    Ok(())
}

/// Runs the command in the project's folder, or opens a shell there, and
/// ends as it ends.
pub async fn terminal(a: TerminalArgs) -> Result<()> {
    let code = match &a.at.host {
        Some(name) => {
            let (h, dir) = remote(&a.at, name)?;
            let lent = match a.secrets {
                None => None,
                Some(to) => {
                    let state =
                        crate::cloud_cmd::project_state(&a.at.repo, a.at.state_dir.clone())?;
                    let vars = host_cmd::machine_secrets(&state, to)?;
                    h.lend(&vars).await?
                }
            };
            h.terminal(
                Some(&dir),
                &a.command,
                lent.as_deref(),
                a.memory.map(|mb| mb * 1024 * 1024),
                host_cmd::terminal_here().as_deref(),
            )?
            .status()
            .await?
            .code()
        }
        None => {
            let dir = root(&a.at)?;
            let mut c = match a.command.split_first() {
                Some((program, args)) => {
                    let mut c = tokio::process::Command::new(program);
                    c.args(args);
                    c
                }
                None => tokio::process::Command::new(shell()),
            };
            c.current_dir(&dir)
                .status()
                .await
                .with_context(|| format!("running {:?}", a.command))?
                .code()
        }
    };
    match code {
        Some(0) => Ok(()),
        // As `ssh` does, so that a script learns how the command ended.
        c => std::process::exit(c.unwrap_or(255)),
    }
}

fn git_word(g: director_tools::GitState) -> &'static str {
    use director_tools::GitState as G;
    match g {
        G::Ignored => "ignored",
        G::Untracked => "new",
        G::Added => "added",
        G::Modified => "changed",
        G::Conflict => "conflict",
    }
}

fn shell() -> String {
    if cfg!(windows) {
        std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
    } else {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
    }
}

pub async fn ports(a: PortsArgs) -> Result<()> {
    match a.command.unwrap_or(PortsCommand::List) {
        PortsCommand::Forward { port, local } => {
            let Some(name) = &a.at.host else {
                bail!("--host: the machine whose port to open here");
            };
            host_cmd::forward(name, port, local).await
        }
        PortsCommand::List => {
            let found = match &a.at.host {
                Some(name) => host_cmd::find(name)?.ports().await?,
                None => listening_here().await?,
            };
            if a.at.json {
                return print_json(&found);
            }
            if found.is_empty() {
                say!("Nothing listens.");
            }
            for p in found {
                say!("{:>6}  {}", p.port, p.address);
            }
            Ok(())
        }
    }
}

/// TCP ports something on this computer listens on.
async fn listening_here() -> Result<Vec<Port>> {
    let (program, args): (&str, &[&str]) = if cfg!(windows) {
        ("netstat", &["-ano", "-p", "TCP"])
    } else {
        ("sh", &["-c", director_cloud::host::LISTENING])
    };
    let mut c = tokio::process::Command::new(program);
    c.args(args).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    let out = c
        .output()
        .await
        .with_context(|| format!("running {program}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut ports = if cfg!(windows) {
        let mut v6 = tokio::process::Command::new("netstat");
        v6.args(["-ano", "-p", "TCPv6"])
            .stdin(std::process::Stdio::null());
        #[cfg(windows)]
        v6.creation_flags(0x0800_0000);
        let more = v6.output().await.map(|o| o.stdout).unwrap_or_default();
        let mut p = netstat_windows(&text);
        p.extend(netstat_windows(&String::from_utf8_lossy(&more)));
        p
    } else {
        director_cloud::host::listening(&text)
    };
    ports.sort_by(|a, b| (a.port, &a.address).cmp(&(b.port, &b.address)));
    ports.dedup();
    Ok(ports)
}

/// `TCP  127.0.0.1:1420  0.0.0.0:0  LISTENING  1234`, in any language: the
/// state is the only word that changes, and a listener's peer port is 0.
fn netstat_windows(text: &str) -> Vec<Port> {
    text.lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            let [proto, local, peer, ..] = w[..] else {
                return None;
            };
            if !proto.eq_ignore_ascii_case("tcp") || !peer.ends_with(":0") {
                return None;
            }
            let (address, port) = local.rsplit_once(':')?;
            Some(Port {
                address: address.to_owned(),
                port: port.parse().ok()?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_listeners() {
        let t = "\n  Proto  Local Address  Foreign Address  State  PID\n  \
                 TCP    127.0.0.1:1420  0.0.0.0:0  LISTENING  10\n  \
                 TCP    127.0.0.1:50000  127.0.0.1:1420  ESTABLISHED  11\n  \
                 TCP    [::1]:7860  [::]:0  LISTENING  12\n";
        let p = netstat_windows(t);
        assert_eq!(
            p,
            [
                Port {
                    address: "127.0.0.1".into(),
                    port: 1420
                },
                Port {
                    address: "[::1]".into(),
                    port: 7860
                },
            ]
        );
    }
}
