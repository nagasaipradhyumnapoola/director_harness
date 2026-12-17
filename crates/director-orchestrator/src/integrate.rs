//! Controlled integration (spec §156): verified work reaches the project
//! only if it merges cleanly with what the project became meanwhile and
//! the merged result passes the item's checks and the project's
//! integration checks. Until then the project is not touched.

use std::{path::Path, time::Duration};

use director_tools::{SecretEnv, Workspace, run_check};
use director_vcs::{Checkpoint, CheckpointKind, ObjectId, Vcs};

/// What integration did.
#[derive(Debug, Clone)]
pub enum Integration {
    /// Merged and recorded as `version`.
    Integrated {
        version: ObjectId,
        changed: Vec<String>,
        auto_merged: Vec<String>,
        /// Set when the project had changes no version held: they were
        /// kept in this recovery version first.
        outside: Option<ObjectId>,
    },
    /// The work changed nothing.
    Empty,
    /// Both sides changed the same lines: nothing reached the project.
    Conflict { paths: Vec<String> },
    /// A check failed on the merged result: nothing reached the project.
    Regression { failed: Vec<(String, String)> },
}

/// Integrates the files of `worker_dir`, work started from `base`, into
/// the project at `repo`. `staging` is a scratch folder for the merged
/// result. `checks` run on the merged result first.
#[allow(clippy::too_many_arguments)]
pub async fn integrate(
    vcs: &Vcs,
    repo: &Path,
    worker_dir: &Path,
    staging: &Path,
    base: &ObjectId,
    checks: &[String],
    check_timeout: Duration,
    secrets: &SecretEnv,
    cp: Checkpoint,
    label: &str,
    outside: &mut Option<ObjectId>,
) -> Result<Integration, String> {
    let ws = Workspace::new(repo).map_err(|e| e.to_string())?;
    let worker_ws = Workspace::new(worker_dir).map_err(|e| e.to_string())?;
    let theirs = vcs.capture(&worker_ws).map_err(|e| e.to_string())?.files;
    let plan = vcs
        .plan_integration(&ws, base, &theirs, label)
        .map_err(|e| e.to_string())?;
    *outside = plan.recovery;
    if plan.changed.is_empty() {
        return Ok(Integration::Empty);
    }
    if !plan.conflicts.is_empty() {
        return Ok(Integration::Conflict {
            paths: plan.conflicts,
        });
    }
    if staging.exists() {
        std::fs::remove_dir_all(staging).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(staging).map_err(|e| e.to_string())?;
    let staged = Workspace::new(staging).map_err(|e| e.to_string())?;
    vcs.materialize_files(&plan.result, &staged)
        .map_err(|e| e.to_string())?;
    let mut failed = Vec::new();
    for c in checks {
        let out = run_check(c, staged.root(), check_timeout, secrets)
            .await
            .map_err(|e| format!("running `{c}`: {e}"))?;
        if out.timed_out || out.exit_code != Some(0) {
            let tail: String = {
                let t = out.output.trim_end();
                let start = t.len().saturating_sub(1_500);
                let start = (start..=t.len())
                    .find(|i| t.is_char_boundary(*i))
                    .unwrap_or(t.len());
                t[start..].to_owned()
            };
            failed.push((c.clone(), tail));
        }
    }
    let _ = std::fs::remove_dir_all(staging);
    if !failed.is_empty() {
        return Ok(Integration::Regression { failed });
    }
    let changed: Vec<String> = plan
        .changed
        .added
        .iter()
        .chain(&plan.changed.modified)
        .chain(&plan.changed.removed)
        .cloned()
        .collect();
    let mut cp = cp;
    cp.kind = CheckpointKind::Merge;
    let version = vcs
        .apply_integration(&ws, &plan, cp)
        .map_err(|e| e.to_string())?;
    Ok(Integration::Integrated {
        version,
        changed,
        auto_merged: plan.auto_merged,
        outside: plan.recovery,
    })
}
