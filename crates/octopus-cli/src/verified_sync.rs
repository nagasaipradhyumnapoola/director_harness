//! Sync after verified work (spec §72, ADR-036): the version Octopus
//! verified is pushed, and nothing that changed since.
//!
//! The version is written down before the push starts
//! (`cloud/verified.json`), so one that could not be sent is tried again by
//! the app or `octopus serve`, and by hand with
//! `octopus cloud push --verified`.

use std::{
    future::Future,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use octopus_cloud::{Cloud, PushReport};
use octopus_core::versions;
use octopus_vcs::{ObjectId, Vcs};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_util::sync::CancellationToken;

use crate::cloud_cmd::{self, Project};

/// The value of `sync` in the cloud settings that turns this on.
pub const MODE: &str = "verified";
/// The value that pushes after agent work, verified or not (spec §72).
pub const DONE: &str = "done";

/// Whether the project syncs whenever an agent finishes.
pub fn on_done(state: &Path) -> bool {
    cloud_cmd::load_config(state).is_ok_and(|c| c.sync == DONE)
}

/// The last version that verified here, and what became of pushing it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Verified {
    version: String,
    at: DateTime<Utc>,
    /// The project synced after verified work when this one verified, or
    /// after agent work when it was left. Only then may it be pushed
    /// without being asked for.
    automatic: bool,
    /// Its checks passed. Without, it is only the last work an agent left.
    #[serde(default = "yes")]
    verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tried: Option<Tried>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Tried {
    at: DateTime<Utc>,
    ok: bool,
    message: String,
}

const fn yes() -> bool {
    true
}

fn file(state: &Path) -> PathBuf {
    state.join("cloud").join("verified.json")
}

fn load(state: &Path) -> Option<Verified> {
    serde_json::from_slice(&std::fs::read(file(state)).ok()?).ok()
}

/// Written beside and moved into place: the server reads it meanwhile.
fn save(state: &Path, v: &Verified) -> Result<()> {
    let to = file(state);
    // Two runs of a project may share a process.
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let tmp = to.with_extension(format!("{}-{n}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(v)?)?;
    std::fs::rename(&tmp, &to)?;
    Ok(())
}

/// Forgets the version: it verified for storage the project has left.
pub fn forget(state: &Path) {
    let _ = std::fs::remove_file(file(state));
}

/// After work verified as `version`: remembers it and, when the project
/// syncs after verified work, pushes it. The work stands whatever happens
/// here, so trouble is told on stderr and never fails the caller. `stop`
/// ends a push the user will not wait for.
///
/// With `verified` false it is work an agent left that did not verify: it
/// is noted and pushed only when the project syncs after agent work.
pub async fn after(
    repo: &Path,
    state: &Path,
    version: ObjectId,
    verified: bool,
    stop: impl Future<Output = ()>,
) {
    let Ok(cfg) = cloud_cmd::load_config(state) else {
        return; // Not connected to a cloud.
    };
    let automatic = (cfg.sync == MODE && verified) || cfg.sync == DONE;
    if !verified && !automatic {
        return; // The last verified version stays the one noted.
    }
    let record = Verified {
        version: version.to_hex(),
        at: Utc::now(),
        automatic,
        verified,
        tried: None,
    };
    if let Err(e) = save(state, &record) {
        tell!("warning: the verified version was not noted for syncing: {e:#}");
    }
    if !automatic {
        return;
    }
    let p = Project {
        repo: repo.to_path_buf(),
        state: state.to_path_buf(),
    };
    let push = async {
        let vcs = cloud_cmd::open_vcs(&p)?;
        let (cloud, _) = cloud_cmd::open_cloud(&p, &vcs)?;
        send(&p, &vcs, &cloud, version, &[]).await
    };
    let short = version.short();
    let what = if verified {
        "verified version"
    } else {
        "version the agent left"
    };
    tokio::select! {
        r = push => match r {
            Ok(r) if r.up_to_date => {}
            Ok(r) => tell!("pushed the {what} {short} (cloud #{})", r.head_seq),
            Err(e) => {
                note(state, Some(&version), false, format!("{e:#}"));
                tell!(
                    "warning: the {what} {short} was not pushed: {}",
                    octopus_core::skill_assist::printable(&format!("{e:#}"), true)
                );
            }
        },
        () = stop => tell!(
            "the push of the {what} {short} was stopped; it is sent again while the desktop app \
             or `octopus serve` runs"
        ),
    }
}

/// [`after`] for each version the Orchestrator integrates, until the sender
/// is gone. Versions that pile up during a push go with the newest of them,
/// which holds them all.
pub async fn follow(
    repo: PathBuf,
    state: PathBuf,
    mut versions: UnboundedReceiver<ObjectId>,
    cancel: CancellationToken,
) {
    while let Some(mut v) = versions.recv().await {
        while let Ok(newer) = versions.try_recv() {
            v = newer;
        }
        after(&repo, &state, v, true, cancel.cancelled()).await;
    }
}

/// The version `octopus cloud push --verified` is about.
pub fn latest(p: &Project, vcs: &Vcs) -> Result<ObjectId> {
    let v = load(&p.state)
        .context("nothing has verified here since this project was connected to the cloud")?;
    if !v.verified && !on_done(&p.state) {
        bail!("the last work noted did not verify, and this project syncs after verified work");
    }
    let id: ObjectId = v.version.parse().context("cloud/verified.json")?;
    if !vcs.knows_version(&id)? {
        bail!("the verified version {} is not in this copy", id.short());
    }
    // After a switch to other work, pushing it would make the cloud follow
    // the work that was left.
    let current = match vcs.head()? {
        Some(h) => vcs.merge_base(h, id)? == Some(id),
        None => false,
    };
    if !current {
        bail!(
            "this copy has moved to other work since version {} verified",
            id.short()
        );
    }
    Ok(id)
}

/// Pushes `version` as it is, and notes that it arrived.
pub async fn send(
    p: &Project,
    vcs: &Vcs,
    cloud: &Cloud,
    version: ObjectId,
    allow_secrets: &[String],
) -> Result<PushReport> {
    let r = match there(vcs, cloud, version).await {
        Ok(Some(r)) => Ok(r),
        Ok(None) => cloud_cmd::send(vcs, cloud, &version, allow_secrets).await,
        Err(e) => Err(e),
    };
    if let Ok(r) = &r {
        let message = if r.up_to_date {
            "the cloud has the verified version".to_owned()
        } else {
            format!("pushed verified work as #{}", r.head_seq)
        };
        note(&p.state, Some(&version), true, message);
    }
    r
}

/// Notes why a push of the verified version failed, wherever it did: the
/// app shows it, and the server waits a while before it tries again.
pub fn noted<T>(state: &Path, r: Result<T>) -> Result<T> {
    if let Err(e) = &r {
        note(state, None, false, format!("{e:#}"));
    }
    r
}

/// Notes a push of `version`. A newer one may have verified meanwhile: its
/// record stays as it is.
fn note(state: &Path, version: Option<&ObjectId>, ok: bool, message: String) {
    let Some(mut v) =
        load(state).filter(|v| version.is_none_or(|version| v.version == version.to_hex()))
    else {
        return;
    };
    v.tried = Some(Tried {
        at: Utc::now(),
        ok,
        message,
    });
    if let Err(e) = save(state, &v) {
        tell!("warning: the push was not noted: {e:#}");
    }
}

/// Says so when the cloud already holds `version`, as its current version
/// or under a newer one: pushing it then would look like falling behind.
async fn there(vcs: &Vcs, cloud: &Cloud, version: ObjectId) -> Result<Option<PushReport>> {
    let Some((head, _)) = cloud.head().await? else {
        return Ok(None);
    };
    let Some(c) = &head.version else {
        return Ok(None);
    };
    let c: ObjectId = c.parse().context("the cloud's version")?;
    if !vcs.knows_version(&c)? || vcs.merge_base(c, version)? != Some(version) {
        return Ok(None);
    }
    Ok(Some(PushReport {
        version: version.to_hex(),
        uploaded: 0,
        bytes: 0,
        head_seq: head.seq,
        up_to_date: true,
        browsable: false,
    }))
}

/// Whether `version` holds exactly the files whose digest is `digest`. A
/// file saved between the last check and the checkpoint makes it differ.
pub fn holds(state: &Path, version: &ObjectId, digest: Option<&str>) -> bool {
    versions::open(state)
        .ok()
        .flatten()
        .and_then(|vcs| vcs.version(version).ok())
        .is_some_and(|v| digest == Some(v.content_digest.as_str()))
}
