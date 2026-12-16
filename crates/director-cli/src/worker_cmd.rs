//! Workers on the user's other machines (ADR-033): `director worker` is the
//! far end, started over SSH or in WSL, and [`FarHost`] is how the
//! Orchestrator here reaches it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use director_cloud::host::Host;
use director_orchestrator::remote::{self, Connection, Machine};
use tokio::sync::OnceCell;

/// Does one work item for the Director that started this program. Ends
/// with the connection.
pub async fn run() -> Result<()> {
    let base = director_core::home::director_home()
        .context("no home directory")?
        .join("workers");
    let work = remote::serve(&base, tokio::io::stdin(), tokio::io::stdout());
    let r = tokio::select! {
        r = work => r,
        () = hung_up() => Err("stopped".into()),
    };
    if let Err(e) = &r {
        eprintln!("error: {e}");
    }
    // A read of standard input cannot be cancelled, and would keep the
    // program until the other side closes it.
    std::process::exit(i32::from(r.is_err()))
}

/// The machine ends what the connection started. Returning instead of being
/// killed lets the worker's folder be removed.
async fn hung_up() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let (Ok(mut h), Ok(mut t)) = (
            signal(SignalKind::hangup()),
            signal(SignalKind::terminate()),
        ) {
            tokio::select! {
                _ = h.recv() => {}
                _ = t.recv() => {}
            }
            return;
        }
    }
    std::future::pending().await
}

pub struct FarHost {
    host: Host,
    repo: PathBuf,
    fits: OnceCell<()>,
}

impl FarHost {
    pub fn new(name: &str, repo: &Path) -> Result<Self> {
        Ok(Self {
            host: crate::host_cmd::find(name)?,
            repo: repo.to_path_buf(),
            fits: OnceCell::new(),
        })
    }
}

#[director_providers::async_trait]
impl Machine for FarHost {
    async fn connect(&self) -> Result<Connection, String> {
        // Once for each orchestration: a machine without the project's
        // tools would only fail its checks.
        self.fits
            .get_or_try_init(async || {
                crate::environment_cmd::can_work(&self.repo, &self.host).await
            })
            .await
            .map_err(|e| format!("{e:#}"))?;
        Connection::of(self.host.worker().map_err(|e| e.to_string())?)
    }
}
