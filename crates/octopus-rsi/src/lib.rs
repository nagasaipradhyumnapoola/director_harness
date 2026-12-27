//! RSI, the goal-oriented improvement strategist (spec §47–50, Phase 11).
//!
//! RSI is not the project head. It researches a goal the user gave, measures
//! where the project stands, proposes and tries improvements in isolated
//! copies, and keeps only what independent evaluation shows is better. When
//! the Orchestrator is on, RSI recommends and the Orchestrator decides.
//!
//! As with the Orchestrator, deterministic code holds the authority: the
//! [`config`] is the user's alone, [`evaluate`] runs the metrics itself in a
//! fresh copy, [`verdict`] decides by fixed rules, [`budget`] bounds every
//! cycle and the [`archive`] records every candidate, its lineage and what
//! it taught. The model only reads, researches and proposes.

pub mod archive;
pub mod budget;
pub mod config;
pub mod cycle;
pub mod evaluate;
pub mod evolve;
pub mod persist;
pub mod strategist;
pub mod strategy;
pub mod verdict;

use std::path::{Path, PathBuf};

use octopus_tools::Workspace;
use octopus_vcs::{Checkpoint, CheckpointKind, ObjectId, Vcs};

pub use archive::{Archive, Baseline, Candidate, Kind};
pub use config::Config;
pub use evaluate::Measurement;
pub use persist::Goal;
pub use verdict::Verdict;

#[derive(Debug, thiserror::Error)]
pub enum RsiError {
    #[error("{0}")]
    Config(String),
    #[error("archive: {0}")]
    Db(#[from] sqlx::Error),
    #[error("versions: {0}")]
    Vcs(#[from] octopus_vcs::VcsError),
    #[error("versions: {0}")]
    Versions(#[from] octopus_core::versions::VersionsError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

/// The project's version store, made with a first version when missing.
pub fn versions(repo: &Path, state_dir: &Path) -> Result<Vcs, RsiError> {
    let dir = octopus_core::versions::vcs_dir(state_dir);
    let vcs = if Vcs::exists(&dir) {
        Vcs::open(&dir)?
    } else {
        Vcs::init(&dir)?
    };
    if vcs.head()?.is_none() {
        let ws = Workspace::new(repo).map_err(|e| RsiError::Other(e.to_string()))?;
        let mut cp = Checkpoint::new(CheckpointKind::Baseline, "Before RSI");
        cp.created_by = "octopus".into();
        vcs.checkpoint(&ws, cp)?;
    }
    Ok(vcs)
}

/// A fresh, empty folder for one evaluation or experiment.
pub fn scratch(state_dir: &Path, what: &str) -> Result<PathBuf, RsiError> {
    let d = config::dir(state_dir).join("work").join(what);
    if d.exists() {
        std::fs::remove_dir_all(&d)?;
    }
    std::fs::create_dir_all(&d)?;
    Ok(d)
}

/// The metrics of `version`, measured in a fresh copy of it that nothing
/// else uses, which is removed afterwards.
pub async fn measure_version(
    repo: &Path,
    vcs: &Vcs,
    version: &ObjectId,
    cfg: &Config,
    state_dir: &Path,
) -> Result<Vec<Measurement>, RsiError> {
    let dir = scratch(state_dir, &format!("eval-{}", version.short()))?;
    let ws = Workspace::new(&dir).map_err(|e| RsiError::Other(e.to_string()))?;
    vcs.materialize(version, &ws)?;
    equip(repo, &dir).await;
    let m = evaluate::measure(cfg, &dir).await;
    let _ = std::fs::remove_dir_all(&dir);
    Ok(m)
}

/// Gives a copy that is measured the packages the project works with. What
/// is missing shows in what is measured; why is said here.
pub async fn equip(repo: &Path, copy: &Path) {
    if let Err(e) = octopus_orchestrator::integrate::equip(repo, copy).await {
        eprintln!("warning: the copy that is measured is not complete: {e}");
    }
}

/// Whether the project's files are those of `version`.
pub(crate) fn unchanged(repo: &Path, vcs: &Vcs, version: &str) -> Result<bool, RsiError> {
    let ws = Workspace::new(repo).map_err(|e| RsiError::Other(e.to_string()))?;
    // A version that was cleaned away is measured again too.
    let Ok(then) = vcs.resolve(version).and_then(|id| vcs.files(&id)) else {
        return Ok(false);
    };
    Ok(octopus_vcs::tree::changes(&then, &vcs.capture(&ws)?.files).is_empty())
}

/// Records the project as it is now as a version, measures it and keeps it
/// as the baseline candidates are compared with.
pub async fn take_baseline(
    repo: &Path,
    state_dir: &Path,
    cfg: &Config,
) -> Result<Baseline, RsiError> {
    cfg.check()?;
    let vcs = versions(repo, state_dir)?;
    let ws = Workspace::new(repo).map_err(|e| RsiError::Other(e.to_string()))?;
    let mut cp = Checkpoint::new(CheckpointKind::Experiment, "RSI baseline");
    cp.created_by = "octopus".into();
    let v = vcs.checkpoint(&ws, cp)?.id;
    let m = measure_version(repo, &vcs, &v, cfg, state_dir).await?;
    let a = Archive::open(state_dir).await?;
    let b = a.add_baseline(&v.to_string(), &cfg.fingerprint(), &m).await;
    a.close().await;
    b
}
