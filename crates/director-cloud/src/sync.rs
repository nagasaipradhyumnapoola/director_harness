//! Push to Cloud and Catch Up (spec §71, §75, §76).
//!
//! Layout in storage, per project, every value sealed (see [`crate::seal`]):
//!
//! - `p/<project>/o/<id>`: one version-store object, as its raw file.
//! - `p/<project>/head`: the cloud head, the version paired devices see.
//! - `p/<project>/j/...`: jobs for remote compute ([`crate::jobs`]).
//!
//! A push uploads the objects the cloud lacks, then the versions, and only
//! then moves the head, by a conditional write from the head it read. An
//! interrupted push therefore publishes nothing, a retry sends only what is
//! still missing, and two devices pushing at once cannot overwrite each
//! other: the second is told to Catch Up first. Nothing is last-write-wins.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::Path,
    sync::Arc,
};

use chrono::{DateTime, Utc};
use director_core::versions::{Options, StateMerge, checkpoint, merge_state, state_tree};
use director_tools::Workspace;
use director_vcs::{CheckpointKind, MergeOutcome, ObjectId, Strategy, Vcs, VcsError};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    seal::Sealer,
    store::{Etag, ObjectStore, Put, StoreError},
};

/// How many transfers run at once.
const PARALLEL: usize = 16;

#[derive(Debug, thiserror::Error)]
pub enum CloudError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Vcs(#[from] VcsError),
    #[error(transparent)]
    Versions(#[from] director_core::versions::VersionsError),
    #[error(
        "the cloud has version {cloud}, which this device has not caught up on: run Catch Up first"
    )]
    Behind { cloud: String },
    #[error("another device moved the cloud head during this push: run Catch Up, then push again")]
    Raced,
    #[error("{}", secrets_text(files, earlier))]
    Secrets {
        /// In the project now.
        files: Vec<String>,
        /// What versions before it hold besides, as `path@content`. They
        /// are uploaded with it.
        earlier: Vec<String>,
    },
    #[error(
        "job {job}: this worker's lease ({token}) was taken over ({current}); its work is not published"
    )]
    Fenced {
        job: String,
        token: u64,
        current: u64,
    },
    #[error(
        "storage served cloud head #{served}, older than #{seen} this device already saw; \
         it may be restoring an old copy, so nothing was changed"
    )]
    Rollback { served: u64, seen: u64 },
    #[error("the cloud copy is missing object {0}")]
    MissingRemote(String),
    #[error("{0}")]
    Invalid(String),
}

/// What a head says, for telling two heads at one position apart.
fn digest(h: &Head) -> String {
    let fences: Vec<String> = h.fences.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let text = format!(
        "{}|{}|{}",
        h.seq,
        h.version.as_deref().unwrap_or(""),
        fences.join(",")
    );
    blake3::hash(text.as_bytes()).to_hex()[..32].to_owned()
}

/// The cloud's current version, as paired devices see it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Head {
    /// `None` until the first push (a fence can exist before it).
    pub version: Option<String>,
    /// Counts moves of the head; each write adds one.
    pub seq: u64,
    pub device: String,
    pub at: DateTime<Utc>,
    /// The newest lease token seen per job. A worker holding an older one
    /// lost its lease and may not publish (spec §76 fencing).
    #[serde(default)]
    pub fences: BTreeMap<String, u64>,
}

/// A job's lease token, carried by the worker that pushes for it.
#[derive(Debug, Clone, Copy)]
pub struct Fence<'a> {
    pub job: &'a str,
    pub token: u64,
}

/// What a push would send (spec §72: "inspect what will be uploaded").
#[derive(Debug, Clone, Default, Serialize)]
pub struct PushPlan {
    pub version: String,
    pub cloud_version: Option<String>,
    pub objects_needed: usize,
    pub objects_missing: usize,
    pub bytes_missing: u64,
    pub versions_missing: usize,
    /// Secret-looking files in the version that the cloud does not have.
    pub secrets: Vec<String>,
    /// What the versions before it hold besides, as `path@content`.
    pub secrets_earlier: Vec<String>,
    pub up_to_date: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PushReport {
    pub version: String,
    pub uploaded: usize,
    pub bytes: u64,
    pub head_seq: u64,
    pub up_to_date: bool,
    /// A phone can look at the version's files (ADR-042).
    pub browsable: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CatchUp {
    pub cloud_version: Option<String>,
    /// Objects downloaded.
    pub fetched: usize,
    pub up_to_date: bool,
    /// This device had no version yet and started from the cloud's.
    pub started: bool,
    pub outcome: Option<MergeOutcome>,
    pub state: StateMerge,
}

pub struct Cloud {
    store: Arc<dyn ObjectStore>,
    sealer: Sealer,
    project: String,
    device: String,
    /// Where this device remembers the newest head it has seen.
    seen: Option<std::path::PathBuf>,
}

fn secrets_text(files: &[String], earlier: &[String]) -> String {
    let mut t = String::new();
    if !files.is_empty() {
        t.push_str(&format!(
            "these look like secrets and are not uploaded unless named: {}",
            files.join(", ")
        ));
    }
    if !earlier.is_empty() {
        if !t.is_empty() {
            t.push_str(". ");
        }
        t.push_str(&format!(
            "earlier versions, which are uploaded too, hold files that look like secrets: {}. \
             Push without the earlier versions, or name each one as written here",
            earlier.join(", ")
        ));
    }
    t
}

/// Secret-looking files that pushing `version` would upload for the first
/// time: those in `version` itself, by path, and what the versions before
/// it hold besides, as `path@content`. Deleting or changing a file does not
/// take it out of earlier versions, and every device that joins can read
/// them. Each earlier content is named on its own, so that allowing a
/// harmless file of today does not also allow the key it once held. Content
/// the cloud already has was allowed before and is not asked about again.
fn new_secrets(
    vcs: &Vcs,
    version: &ObjectId,
    closure: &director_vcs::Closure,
    remote: &HashSet<String>,
) -> Result<(Vec<String>, Vec<String>), CloudError> {
    let new_in = |v: &ObjectId| -> Result<BTreeSet<(String, ObjectId)>, CloudError> {
        if remote.contains(&v.to_hex()) {
            return Ok(BTreeSet::new());
        }
        Ok(vcs
            .files(v)?
            .into_iter()
            .filter(|(path, f)| {
                director_tools::is_secret_path(path) && !remote.contains(&f.id.to_hex())
            })
            .map(|(path, f)| (path, f.id))
            .collect())
    };
    let now = new_in(version)?;
    let mut earlier = BTreeSet::new();
    for v in closure.versions.iter().filter(|v| *v != version) {
        earlier.extend(new_in(v)?);
    }
    let earlier = earlier
        .difference(&now)
        .map(|(path, id)| format!("{path}@{}", id.short()))
        .collect();
    Ok((now.into_iter().map(|(path, _)| path).collect(), earlier))
}

impl Cloud {
    /// Binds `store` to the project of `vcs`. `device` names this machine
    /// in what it writes.
    pub fn new(
        store: Arc<dyn ObjectStore>,
        vcs: &Vcs,
        device: impl Into<String>,
    ) -> Result<Self, CloudError> {
        let (project, key) = vcs.identity()?;
        Ok(Self {
            store,
            sealer: Sealer::new(&key)?,
            project,
            device: device.into(),
            seen: None,
        })
    }

    pub fn project(&self) -> &str {
        &self.project
    }

    pub fn device(&self) -> &str {
        &self.device
    }

    pub fn store(&self) -> &Arc<dyn ObjectStore> {
        &self.store
    }

    pub(crate) fn key(&self, rest: &str) -> String {
        format!("p/{}/{rest}", self.project)
    }

    pub(crate) async fn read<T: DeserializeOwned>(
        &self,
        rest: &str,
    ) -> Result<Option<(T, Etag)>, CloudError> {
        let key = self.key(rest);
        let Some((sealed, tag)) = self.store.get(&key).await? else {
            return Ok(None);
        };
        let plain = self.sealer.open(&key, &sealed)?;
        let v = serde_json::from_slice(&plain)
            .map_err(|e| CloudError::Invalid(format!("{key}: {e}")))?;
        Ok(Some((v, tag)))
    }

    pub(crate) async fn write<T: Serialize>(
        &self,
        rest: &str,
        value: &T,
        cond: Put,
    ) -> Result<Etag, CloudError> {
        let key = self.key(rest);
        let plain = serde_json::to_vec(value).map_err(|e| CloudError::Invalid(e.to_string()))?;
        Ok(self
            .store
            .put(&key, self.sealer.seal(&key, &plain)?, cond)
            .await?)
    }

    pub(crate) async fn list(&self, rest: &str) -> Result<Vec<String>, CloudError> {
        let prefix = self.key(rest);
        Ok(self
            .store
            .list(&prefix)
            .await?
            .into_iter()
            .filter_map(|k| k.strip_prefix(&prefix).map(str::to_owned))
            .collect())
    }

    /// Remembers the newest cloud head this device saw in `path`, and from
    /// then on refuses a head older than it. Storage cannot forge a head,
    /// but it could serve an old one it kept; that would undo fences and
    /// hide work, so a device notices instead of going back.
    pub fn remembering(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.seen = Some(path.into());
        self
    }

    /// The newest head this device saw: its sequence and a digest of what
    /// it said.
    fn seen(&self) -> (u64, String) {
        self.seen
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| {
                let (seq, digest) = s.trim().split_once(' ').unwrap_or((s.trim(), ""));
                Some((seq.parse().ok()?, digest.to_owned()))
            })
            .unwrap_or((0, String::new()))
    }

    fn saw(&self, h: &Head) {
        let Some(p) = &self.seen else { return };
        if h.seq <= self.seen().0 {
            return;
        }
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let tmp = p.with_extension("tmp");
        if std::fs::write(&tmp, format!("{} {}", h.seq, digest(h))).is_ok() {
            let _ = std::fs::rename(&tmp, p);
        }
    }

    pub async fn head(&self) -> Result<Option<(Head, Etag)>, CloudError> {
        let head: Option<(Head, Etag)> = self.read("head").await?;
        let (seen, seen_digest) = self.seen();
        match &head {
            Some((h, _)) if h.seq < seen => Err(CloudError::Rollback {
                served: h.seq,
                seen,
            }),
            // The same position with other content: storage is showing
            // this device a different history than the one it saw.
            Some((h, _))
                if h.seq == seen && !seen_digest.is_empty() && digest(h) != seen_digest =>
            {
                Err(CloudError::Rollback {
                    served: h.seq,
                    seen,
                })
            }
            None if seen > 0 => Err(CloudError::Rollback { served: 0, seen }),
            Some((h, _)) => {
                self.saw(h);
                Ok(head)
            }
            None => Ok(head),
        }
    }

    async fn remote_objects(&self) -> Result<HashSet<String>, CloudError> {
        Ok(self.list("o/").await?.into_iter().collect())
    }

    /// What pushing `version` would send.
    pub async fn plan_push(&self, vcs: &Vcs, version: &ObjectId) -> Result<PushPlan, CloudError> {
        let head = self.head().await?.map(|(h, _)| h);
        let cloud_version = head.and_then(|h| h.version);
        let closure = vcs.closure(&[*version])?;
        let remote = self.remote_objects().await?;
        let mut plan = PushPlan {
            version: version.to_hex(),
            up_to_date: cloud_version.as_deref() == Some(&version.to_hex()),
            cloud_version,
            objects_needed: closure.objects.len() + closure.versions.len(),
            ..PushPlan::default()
        };
        (plan.secrets, plan.secrets_earlier) = new_secrets(vcs, version, &closure, &remote)?;
        for id in closure.objects.iter().chain(&closure.versions) {
            if !remote.contains(&id.to_hex()) {
                plan.objects_missing += 1;
                plan.bytes_missing += vcs.store().raw(id)?.len() as u64;
            }
        }
        plan.versions_missing = closure
            .versions
            .iter()
            .filter(|v| !remote.contains(&v.to_hex()))
            .count();
        Ok(plan)
    }

    /// Push to Cloud (spec §71): makes `version` the cloud head. Refused
    /// when the cloud holds work this device has not caught up on, when any
    /// version that would be uploaded holds secret-looking files not named in
    /// `allow_secrets` (see [`new_secrets`]), and when `fence` is older than the newest lease of its job.
    pub async fn push(
        &self,
        vcs: &Vcs,
        version: &ObjectId,
        allow_secrets: &[String],
        fence: Option<Fence<'_>>,
    ) -> Result<PushReport, CloudError> {
        // A taker writes the job's lease before it fences the head, so the
        // lease is checked as well: between the two writes the head alone
        // would still let the previous holder in.
        if let Some(f) = fence {
            let lease: Option<(crate::jobs::Lease, Etag)> =
                self.read(&format!("j/{}/lease", f.job)).await?;
            let current = lease.map_or(0, |(l, _)| l.token);
            if current != f.token {
                return Err(CloudError::Fenced {
                    job: f.job.to_owned(),
                    token: f.token,
                    current,
                });
            }
        }
        let head = self.head().await?;
        if let (Some((h, _)), Some(f)) = (&head, fence) {
            let current = h.fences.get(f.job).copied().unwrap_or(0);
            if current > f.token {
                return Err(CloudError::Fenced {
                    job: f.job.to_owned(),
                    token: f.token,
                    current,
                });
            }
        }
        if let Some(cv) = head.as_ref().and_then(|(h, _)| h.version.as_deref()) {
            let cloud: ObjectId = cv
                .parse()
                .map_err(|_| CloudError::Invalid(format!("cloud head {cv} is not a version id")))?;
            if cloud == *version && fence.is_none() {
                let (h, _) = head.as_ref().expect("head");
                let browsable = self.publish_browse(vcs, version).await;
                return Ok(PushReport {
                    version: cv.to_owned(),
                    uploaded: 0,
                    bytes: 0,
                    head_seq: h.seq,
                    up_to_date: true,
                    browsable,
                });
            }
            let descends =
                vcs.knows_version(&cloud)? && vcs.merge_base(*version, cloud)? == Some(cloud);
            if !descends {
                return Err(CloudError::Behind {
                    cloud: cv.to_owned(),
                });
            }
        }
        let closure = vcs.closure(&[*version])?;
        let remote = self.remote_objects().await?;
        let (mut files, mut earlier) = new_secrets(vcs, version, &closure, &remote)?;
        files.retain(|p| !allow_secrets.contains(p));
        earlier.retain(|p| !allow_secrets.contains(p));
        if !files.is_empty() || !earlier.is_empty() {
            return Err(CloudError::Secrets { files, earlier });
        }
        let mut uploaded = 0;
        let mut bytes = 0;
        // Files and state in parallel, then the versions, oldest first.
        let objects: Vec<ObjectId> = closure
            .objects
            .iter()
            .filter(|id| !remote.contains(&id.to_hex()))
            .copied()
            .collect();
        for chunk in objects.chunks(PARALLEL) {
            let mut set = tokio::task::JoinSet::new();
            for id in chunk {
                let raw = vcs.store().raw(id)?;
                bytes += raw.len() as u64;
                let key = self.key(&format!("o/{}", id.to_hex()));
                let sealed = self.sealer.seal(&key, &raw)?;
                let store = Arc::clone(&self.store);
                set.spawn(async move { store.put(&key, sealed, Put::IfAbsent).await });
            }
            while let Some(r) = set.join_next().await {
                match r.map_err(|e| CloudError::Invalid(e.to_string()))? {
                    Ok(_) | Err(StoreError::Conflict) => uploaded += 1,
                    Err(e) => return Err(e.into()),
                }
            }
        }
        for id in closure
            .versions
            .iter()
            .filter(|v| !remote.contains(&v.to_hex()))
        {
            let raw = vcs.store().raw(id)?;
            bytes += raw.len() as u64;
            let key = self.key(&format!("o/{}", id.to_hex()));
            match self
                .store
                .put(&key, self.sealer.seal(&key, &raw)?, Put::IfAbsent)
                .await
            {
                Ok(_) | Err(StoreError::Conflict) => uploaded += 1,
                Err(e) => return Err(e.into()),
            }
        }
        // Verify: every object the version needs is in the cloud now.
        let remote = self.remote_objects().await?;
        if let Some(missing) = closure
            .objects
            .iter()
            .chain(&closure.versions)
            .find(|id| !remote.contains(&id.to_hex()))
        {
            return Err(CloudError::MissingRemote(missing.to_hex()));
        }
        // Before the head moves, so a phone that sees it finds the files.
        let browsable = self.publish_browse(vcs, version).await;
        let (mut next, cond) = match head {
            Some((h, tag)) => (h, Put::IfMatch(tag)),
            None => (
                Head {
                    version: None,
                    seq: 0,
                    device: String::new(),
                    at: Utc::now(),
                    fences: BTreeMap::new(),
                },
                Put::IfAbsent,
            ),
        };
        next.version = Some(version.to_hex());
        next.seq += 1;
        next.device.clone_from(&self.device);
        next.at = Utc::now();
        if let Some(f) = fence {
            let e = next.fences.entry(f.job.to_owned()).or_insert(0);
            *e = (*e).max(f.token);
        }
        match self.write("head", &next, cond).await {
            Ok(_) => self.saw(&next),
            Err(CloudError::Store(StoreError::Conflict)) => return Err(CloudError::Raced),
            Err(e) => return Err(e),
        }
        Ok(PushReport {
            version: version.to_hex(),
            uploaded,
            bytes,
            head_seq: next.seq,
            up_to_date: false,
            browsable,
        })
    }

    /// Writes what a phone needs to look at `version` and its first parent:
    /// an index of the files and copies of the small text ones (ADR-042).
    /// Best effort: a relay that refuses it leaves the push as it was, and
    /// the phone says the files were not sent.
    async fn publish_browse(&self, vcs: &Vcs, version: &ObjectId) -> bool {
        self.try_browse(vcs, version).await.is_ok()
    }

    async fn try_browse(&self, vcs: &Vcs, version: &ObjectId) -> Result<(), CloudError> {
        let mut have: BTreeSet<String> = self.list("t/").await?.into_iter().collect();
        let indexed: BTreeSet<String> = self.list("b/").await?.into_iter().collect();
        let mut budget = crate::browse::PUSH_TEXT_MAX;
        let parent = vcs
            .version(version)?
            .parents
            .first()
            .copied()
            .filter(|p| vcs.knows_version(p).unwrap_or(false));
        for v in std::iter::once(*version).chain(parent) {
            if indexed.contains(&v.to_hex()) {
                continue;
            }
            let b = crate::browse::prepare(vcs, &v, &have, &mut budget)?;
            for (blob, bytes) in b.copies {
                let key = self.key(&format!("t/{blob}"));
                match self
                    .store
                    .put(&key, self.sealer.seal(&key, &bytes)?, Put::IfAbsent)
                    .await
                {
                    Ok(_) | Err(StoreError::Conflict) => {
                        have.insert(blob);
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            match self
                .write(&format!("b/{}", v.to_hex()), &b.index, Put::IfAbsent)
                .await
            {
                Ok(_) | Err(CloudError::Store(StoreError::Conflict)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Records `token` as the newest lease of `job`, so a worker holding an
    /// older one cannot publish. Called by a runtime as soon as it takes a
    /// lease over, before it does any work.
    pub async fn fence(&self, job: &str, token: u64) -> Result<(), CloudError> {
        for _ in 0..16 {
            let head = self.head().await?;
            let (mut next, cond) = match head {
                Some((h, tag)) => (h, Put::IfMatch(tag)),
                None => (
                    Head {
                        version: None,
                        seq: 0,
                        device: self.device.clone(),
                        at: Utc::now(),
                        fences: BTreeMap::new(),
                    },
                    Put::IfAbsent,
                ),
            };
            let current = next.fences.get(job).copied().unwrap_or(0);
            if current > token {
                return Err(CloudError::Fenced {
                    job: job.to_owned(),
                    token,
                    current,
                });
            }
            if current == token {
                return Ok(());
            }
            next.fences.insert(job.to_owned(), token);
            next.seq += 1;
            next.at = Utc::now();
            match self.write("head", &next, cond).await {
                Ok(_) => {
                    self.saw(&next);
                    return Ok(());
                }
                Err(CloudError::Store(StoreError::Conflict)) => continue,
                Err(e) => return Err(e),
            }
        }
        Err(CloudError::Raced)
    }

    /// Downloads what `version` needs that this device lacks, checks every
    /// object against its id as it arrives, and registers the version. An
    /// interrupted download leaves only checked objects behind and no new
    /// version; a retry fetches the rest. Returns the objects downloaded.
    pub async fn fetch(&self, vcs: &Vcs, version: &ObjectId) -> Result<usize, CloudError> {
        let known: HashSet<ObjectId> = vcs.all_versions()?.into_iter().collect();
        let mut seen = HashSet::new();
        let mut frontier = vec![*version];
        let mut fetched = 0;
        while !frontier.is_empty() {
            let mut next = Vec::new();
            let mut wanted = Vec::new();
            for id in frontier {
                if known.contains(&id) || !seen.insert(id) {
                    continue;
                }
                if vcs.store().contains(&id) {
                    next.extend(vcs.children(&id)?);
                } else {
                    wanted.push(id);
                }
            }
            for chunk in wanted.chunks(PARALLEL) {
                let mut set = tokio::task::JoinSet::new();
                for id in chunk {
                    let key = self.key(&format!("o/{}", id.to_hex()));
                    let store = Arc::clone(&self.store);
                    let id = *id;
                    set.spawn(async move { (id, store.get(&key).await, key) });
                }
                while let Some(r) = set.join_next().await {
                    let (id, got, key) = r.map_err(|e| CloudError::Invalid(e.to_string()))?;
                    let Some((sealed, _)) = got? else {
                        return Err(CloudError::MissingRemote(id.to_hex()));
                    };
                    let raw = self.sealer.open(&key, &sealed)?;
                    vcs.store().put_raw(&id, &raw)?;
                    fetched += 1;
                    next.extend(vcs.children(&id)?);
                }
            }
            frontier = next;
        }
        vcs.adopt(version)?;
        Ok(fetched)
    }

    /// Catch Up (spec §75): brings the cloud's version into the original
    /// project folder `repo`. A recovery version is taken first when the
    /// folder has unsaved changes. Files merge three ways; conflicting
    /// lines keep both sides as markers unless `strategy` picks one.
    /// Director's state (conversations, tasks, evidence, memory) is merged
    /// too, record by record. Unsynchronised local work is never
    /// overwritten.
    pub async fn catch_up(
        &self,
        vcs: &Vcs,
        repo: &Path,
        state_dir: &Path,
        strategy: Strategy,
    ) -> Result<CatchUp, CloudError> {
        let mut out = CatchUp::default();
        let Some(cv) = self.head().await?.and_then(|(h, _)| h.version) else {
            out.up_to_date = true;
            return Ok(out);
        };
        let cloud: ObjectId = cv
            .parse()
            .map_err(|_| CloudError::Invalid(format!("cloud head {cv} is not a version id")))?;
        out.cloud_version = Some(cv.clone());
        out.fetched = self.fetch(vcs, &cloud).await?;
        let ws = Workspace::new(repo).map_err(|e| CloudError::Invalid(e.to_string()))?;
        let theirs_state = match vcs.version(&cloud)?.state {
            Some(s) => vcs.state_files(&s)?,
            None => BTreeMap::new(),
        };
        let apart = state_dir.join("cloud").join("apart").join(cloud.short());
        if vcs.head()?.is_none() {
            vcs.start_from(&ws, &cloud)?;
            out.state = merge_state(state_dir, &BTreeMap::new(), &theirs_state, &apart).await?;
            out.started = true;
            return Ok(out);
        }
        // Unsaved local work becomes a version first, so the merge keeps it
        // as "ours" rather than replacing it.
        let mut opts = Options::new(CheckpointKind::Recovery, "Local work before Catch Up");
        opts.created_by = "director".to_owned();
        let local = checkpoint(vcs, repo, state_dir, opts).await?.id;
        let base = vcs.merge_base(local, cloud)?;
        if local == cloud || base == Some(cloud) {
            out.up_to_date = true;
            return Ok(out);
        }
        let base_state = match base
            .map(|b| vcs.version(&b))
            .transpose()?
            .and_then(|v| v.state)
        {
            Some(s) => vcs.state_files(&s)?,
            None => BTreeMap::new(),
        };
        out.state = merge_state(state_dir, &base_state, &theirs_state, &apart).await?;
        let (state, _) = state_tree(vcs, state_dir).await?;
        out.outcome = Some(vcs.merge(&ws, &cv, strategy, Some(state))?);
        Ok(out)
    }
}
