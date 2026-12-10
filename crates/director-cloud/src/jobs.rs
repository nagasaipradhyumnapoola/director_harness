//! Work for remote compute, and who may do it (spec §76, §154).
//!
//! A job is written once under an id its creator chose and kept, so a
//! device that reconnects and sends again cannot queue it twice; messages
//! to a job work the same way. A runtime does a job only while it holds
//! the job's lease. Taking a lease over (after the holder's expiry) gives a
//! larger fencing token, which the runtime records in the cloud head before
//! working; a worker holding a smaller token can then neither publish a
//! version ([`crate::sync::Cloud::push`]) nor complete the job.
//!
//! Lease expiry compares wall clocks of different machines: leases last
//! [`LEASE`] and are renewed every third of it, so clocks may drift by tens
//! of seconds without two holders overlapping.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    store::{Etag, Put, StoreError},
    sync::{Cloud, CloudError},
};

pub const LEASE: Duration = Duration::from_secs(90);

/// Work a device asks remote compute to do: a task, as `director run` takes it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Job {
    pub id: String,
    pub objective: String,
    /// Checks that must pass for the work to count as done.
    #[serde(default)]
    pub checks: Vec<String>,
    /// `provider/model`; the runtime's default when empty.
    #[serde(default)]
    pub model: Option<String>,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Lease {
    pub holder: String,
    pub token: u64,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JobResult {
    pub holder: String,
    pub token: u64,
    /// The task's end state, as `director run` reports it.
    pub state: String,
    pub summary: String,
    /// The cloud version holding the work, when there was any.
    pub version: Option<String>,
    pub finished_at: DateTime<Utc>,
    /// Estimated model spend in USD, when known.
    #[serde(default)]
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Message {
    pub id: String,
    pub from: String,
    pub text: String,
    pub at: DateTime<Utc>,
}

/// A job as a client sees it.
#[derive(Debug, Clone, Serialize)]
pub struct JobView {
    pub job: Job,
    pub lease: Option<Lease>,
    pub result: Option<JobResult>,
    pub messages: Vec<Message>,
}

/// Whether [`Cloud::queue`] created the job or found it already queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Queued {
    Created,
    AlreadyQueued,
}

/// An id for a job or message: 16 random bytes in hex. The client keeps it
/// and sends it again on retry.
pub fn new_id() -> Result<String, CloudError> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| CloudError::Invalid(e.to_string()))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

fn check_id(id: &str) -> Result<(), CloudError> {
    if (8..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        Ok(())
    } else {
        Err(CloudError::Invalid(format!(
            "{id:?} is not a job or message id"
        )))
    }
}

impl Cloud {
    /// Queues `job` once: sending the same id again changes nothing.
    pub async fn queue(&self, job: &Job) -> Result<Queued, CloudError> {
        check_id(&job.id)?;
        match self
            .write(&format!("j/{}/job", job.id), job, Put::IfAbsent)
            .await
        {
            Ok(_) => Ok(Queued::Created),
            Err(CloudError::Store(StoreError::Conflict)) => Ok(Queued::AlreadyQueued),
            Err(e) => Err(e),
        }
    }

    /// Ids of every job, oldest key first.
    pub async fn job_ids(&self) -> Result<Vec<String>, CloudError> {
        let mut ids: Vec<String> = self
            .list("j/")
            .await?
            .into_iter()
            .filter_map(|k| k.strip_suffix("/job").map(str::to_owned))
            .collect();
        ids.sort();
        ids.dedup();
        Ok(ids)
    }

    pub async fn job(&self, id: &str) -> Result<Option<JobView>, CloudError> {
        check_id(id)?;
        let Some((job, _)) = self.read::<Job>(&format!("j/{id}/job")).await? else {
            return Ok(None);
        };
        Ok(Some(JobView {
            job,
            lease: self.read(&format!("j/{id}/lease")).await?.map(|(l, _)| l),
            result: self.read(&format!("j/{id}/result")).await?.map(|(r, _)| r),
            messages: self.messages(id).await?,
        }))
    }

    /// Sends `text` to job `job` once under `msg_id`.
    pub async fn message(&self, job: &str, msg_id: &str, text: &str) -> Result<Queued, CloudError> {
        check_id(job)?;
        check_id(msg_id)?;
        let m = Message {
            id: msg_id.to_owned(),
            from: self.device().to_owned(),
            text: text.to_owned(),
            at: Utc::now(),
        };
        match self
            .write(&format!("j/{job}/m/{msg_id}"), &m, Put::IfAbsent)
            .await
        {
            Ok(_) => Ok(Queued::Created),
            Err(CloudError::Store(StoreError::Conflict)) => Ok(Queued::AlreadyQueued),
            Err(e) => Err(e),
        }
    }

    /// Messages to a job, oldest first.
    pub async fn messages(&self, job: &str) -> Result<Vec<Message>, CloudError> {
        let mut out = Vec::new();
        for k in self.list(&format!("j/{job}/m/")).await? {
            if let Some((m, _)) = self.read::<Message>(&format!("j/{job}/m/{k}")).await? {
                out.push(m);
            }
        }
        out.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
        Ok(out)
    }

    /// Takes the job's lease for `holder` when it is free or expired, and
    /// fences the job in the cloud head. `None` while another holder's
    /// lease runs, or when the job is already done.
    pub async fn acquire(&self, job: &str, holder: &str) -> Result<Option<Lease>, CloudError> {
        self.acquire_for(job, holder, LEASE).await
    }

    /// [`Cloud::acquire`] with a lease of `ttl` instead of [`LEASE`].
    pub async fn acquire_for(
        &self,
        job: &str,
        holder: &str,
        ttl: Duration,
    ) -> Result<Option<Lease>, CloudError> {
        check_id(job)?;
        if self
            .read::<JobResult>(&format!("j/{job}/result"))
            .await?
            .is_some()
        {
            return Ok(None);
        }
        let key = format!("j/{job}/lease");
        let (token, cond) = match self.read::<Lease>(&key).await? {
            None => (1, Put::IfAbsent),
            Some((l, _)) if l.expires_at > Utc::now() && l.holder != holder => return Ok(None),
            Some((l, tag)) => (l.token + 1, Put::IfMatch(tag)),
        };
        let lease = Lease {
            holder: holder.to_owned(),
            token,
            expires_at: Utc::now() + ttl,
        };
        match self.write(&key, &lease, cond).await {
            Ok(_) => {}
            Err(CloudError::Store(StoreError::Conflict)) => return Ok(None),
            Err(e) => return Err(e),
        }
        self.fence(job, token).await?;
        Ok(Some(lease))
    }

    /// Extends a lease this holder still has. Fails with
    /// [`CloudError::Fenced`] when it was taken over.
    pub async fn renew(&self, job: &str, lease: &Lease) -> Result<Lease, CloudError> {
        let key = format!("j/{job}/lease");
        let tag = self.held(job, lease).await?;
        let next = Lease {
            expires_at: Utc::now() + LEASE,
            ..lease.clone()
        };
        match self.write(&key, &next, Put::IfMatch(tag)).await {
            Ok(_) => Ok(next),
            Err(CloudError::Store(StoreError::Conflict)) => Err(self.lost(job, lease).await),
            Err(e) => Err(e),
        }
    }

    /// The lease's tag when `lease` is still the job's lease.
    async fn held(&self, job: &str, lease: &Lease) -> Result<Etag, CloudError> {
        match self.read::<Lease>(&format!("j/{job}/lease")).await? {
            Some((l, tag)) if l.holder == lease.holder && l.token == lease.token => Ok(tag),
            _ => Err(self.lost(job, lease).await),
        }
    }

    async fn lost(&self, job: &str, lease: &Lease) -> CloudError {
        let current = match self.read::<Lease>(&format!("j/{job}/lease")).await {
            Ok(Some((l, _))) => l.token,
            _ => lease.token + 1,
        };
        CloudError::Fenced {
            job: job.to_owned(),
            token: lease.token,
            current,
        }
    }

    /// Records the job's result, once, for the holder of its current lease.
    pub async fn complete(
        &self,
        job: &str,
        lease: &Lease,
        result: &JobResult,
    ) -> Result<(), CloudError> {
        self.held(job, lease).await?;
        if let Some((h, _)) = self.head().await? {
            let current = h.fences.get(job).copied().unwrap_or(0);
            if current > lease.token {
                return Err(CloudError::Fenced {
                    job: job.to_owned(),
                    token: lease.token,
                    current,
                });
            }
        }
        match self
            .write(&format!("j/{job}/result"), result, Put::IfAbsent)
            .await
        {
            Ok(_) => Ok(()),
            Err(CloudError::Store(StoreError::Conflict)) => Err(CloudError::Invalid(format!(
                "job {job} already has a result"
            ))),
            Err(e) => Err(e),
        }
    }
}
