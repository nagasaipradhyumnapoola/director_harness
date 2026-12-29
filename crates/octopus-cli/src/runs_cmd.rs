//! The runs of a server, side by side in one process (ADR-107). A process
//! for each would need the memory of a whole program again and again; here
//! a further run costs only its own conversation.
//!
//! The server says what to do on stdin, a line of JSON for each word, and
//! hears on stdout when a run is over. When the server is gone, what runs is
//! finished, and the program ends after it.

use std::{collections::HashMap, io::Write, path::PathBuf};

use anyhow::{Context, Result, bail};
use clap::Parser;
use octopus_core::say::Log;
use serde_json::json;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    task::{AbortHandle, JoinError, JoinSet},
};

use crate::{Cli, Command};

/// What a server says.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Word {
    Start(Start),
    /// Drops the run at once, as the end of its process would.
    Stop {
        id: String,
    },
}

#[derive(Debug, serde::Deserialize)]
struct Start {
    id: String,
    /// As on a command line, without the program.
    args: Vec<String>,
    /// Made by the server; this run alone writes to it.
    log: PathBuf,
}

/// The exit code of a run that broke, as a process of its own would have it.
const BROKE: u8 = 101;
#[cfg(unix)]
const FILES: u64 = 10_240;

pub async fn serve() -> Result<()> {
    let home = octopus_core::home::octopus_home().context("no home directory")?;
    octopus_core::support::log_panics(&home);
    room_for_files();
    let mut words = BufReader::new(tokio::io::stdin()).lines();
    let mut running: HashMap<String, AbortHandle> = HashMap::new();
    let mut runs: JoinSet<(String, Option<u8>)> = JoinSet::new();
    let mut heard = true;
    while heard || !runs.is_empty() {
        tokio::select! {
            line = words.next_line(), if heard => match line {
                Ok(Some(l)) => match serde_json::from_str(&l) {
                    Ok(Word::Start(s)) => {
                        let (id, log) = (s.id, Log::to(&s.log));
                        let run = tokio::spawn(log.clone().of(Box::pin(one(s.args))));
                        running.insert(id.clone(), run.abort_handle());
                        runs.spawn(async move { (id, code(run.await, &log)) });
                    }
                    Ok(Word::Stop { id }) => {
                        if let Some(r) = running.get(&id) {
                            r.abort();
                        }
                    }
                    Err(e) => eprintln!("error: {e}"),
                },
                // The server is gone. Its runs are not.
                Ok(None) | Err(_) => heard = false,
            },
            Some(Ok((id, code))) = runs.join_next() => {
                running.remove(&id);
                let mut to = std::io::stdout().lock();
                // Nobody listening is fine.
                let _ = writeln!(to, "{}", json!({"ended": id, "code": code}))
                    .and_then(|()| to.flush());
            }
        }
    }
    Ok(())
}

/// One `octopus run`, from its arguments to its exit code.
async fn one(args: Vec<String>) -> u8 {
    let run = async {
        // As at the start of a program of its own: the policy may be new.
        octopus_contracts::managed::Managed::now().map_err(anyhow::Error::msg)?;
        let line = std::iter::once("octopus".to_owned()).chain(args);
        match Cli::try_parse_from(line)?.command {
            Command::Run(args) => crate::run(*args).await,
            _ => bail!("only runs are done here"),
        }
    };
    run.await.unwrap_or_else(|e| {
        tell!("{}", crate::why(&e));
        2
    })
}

/// `None` is a run that was stopped. One that broke takes no other along,
/// and says so where it would have said its result.
fn code(ended: Result<u8, JoinError>, log: &Log) -> Option<u8> {
    match ended {
        Ok(c) => Some(c),
        Err(e) if e.is_cancelled() => None,
        Err(e) => {
            log.line(format_args!("error: the run broke: {e}"));
            Some(BROKE)
        }
    }
}

/// Every run has files open, and all of them count for this one process
/// now. A Mac allows a program that a window started 256.
fn room_for_files() {
    #[cfg(unix)]
    {
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        let has = getrlimit(Resource::Nofile);
        // More than this a Mac refuses, whatever it says it allows.
        let want = has.maximum.unwrap_or(FILES).min(FILES);
        if has.current.is_some_and(|c| c < want) {
            let _ = setrlimit(
                Resource::Nofile,
                Rlimit {
                    current: Some(want),
                    maximum: has.maximum,
                },
            );
        }
    }
}
