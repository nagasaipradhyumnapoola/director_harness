//! The headless runtime (spec §66 "compute", §70, §76): runs on remote
//! compute the user owns (a VPS, a home server, WSL, a cloud VM) and keeps
//! work going while the laptop is off.
//!
//! It takes jobs from storage, leases one, catches its own working copy up
//! with the cloud, runs `director run` on it, then publishes the resulting
//! version under the job's fence and records the result. A cost governor
//! caps jobs and estimated spend per day; an idle timer lets a machine stop
//! itself when nothing is left to do.
//!
//! Commands that run on this machine are the runtime owner's to decide: a
//! job's checks must match ones the runtime was started with word for word,
//! and a job may name a model only when the runtime allows it.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use director_contracts::Pricing;
use director_core::spending::Prices;
use director_vcs::{MergeOutcome, ObjectId, Strategy, Vcs};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;

use crate::{
    jobs::{Job, JobResult, LEASE, Lease},
    store::Put,
    sync::{Cloud, CloudError, Fence},
};

/// Daily limits (spec §70 cost governor). `None` is no limit.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Budget {
    pub max_jobs_per_day: Option<u32>,
    pub max_usd_per_day: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    /// The `director` binary that runs each job.
    pub exe: PathBuf,
    /// The runtime's own working copy and state folder.
    pub repo: PathBuf,
    pub state: PathBuf,
    /// Names this runtime in leases and results.
    pub holder: String,
    /// The model jobs use, as `preset/model`.
    pub model: Option<String>,
    /// What models cost. The daily spending limit is only as good as this:
    /// a run on a model without a price reports no cost.
    pub prices: Prices,
    /// Other arguments added to every `director run`.
    pub run_args: Vec<String>,
    /// Checks a job may ask for, exactly as written.
    pub allowed_checks: Vec<String>,
    /// Whether a job's `model` replaces the runtime's.
    pub allow_job_model: bool,
    pub budget: Budget,
    /// How often to look for work.
    pub poll: Duration,
    /// Exit after this long with nothing to do.
    pub idle_exit: Option<Duration>,
    /// Work through what is queued now, then return.
    pub once: bool,
    /// A job running longer than this is stopped.
    pub max_job: Duration,
}

/// What the runtime tells paired devices about itself, at `rt/<holder>`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RuntimeStatus {
    pub holder: String,
    /// `idle`, `working`, `paused` (budget reached) or `stopped`.
    pub state: String,
    pub job: Option<String>,
    pub at: DateTime<Utc>,
    pub jobs_today: u32,
    pub usd_today: f64,
    pub budget: Budget,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Ledger {
    day: String,
    jobs: u32,
    usd: f64,
}

/// One pass over the queue.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Pass {
    pub ran: Vec<String>,
    pub refused: Vec<String>,
    /// A job was waiting but the daily budget was reached.
    pub paused: bool,
}

pub struct Runtime {
    cloud: Cloud,
    vcs: Vcs,
    cfg: RuntimeConfig,
    /// How often each job failed here before its run could start or be
    /// published.
    broken: Mutex<HashMap<String, u32>>,
}

/// The longest pause between tries while storage cannot be reached.
const MAX_WAIT: Duration = Duration::from_secs(300);

/// A job that cannot be started or published this many times ends FAILED
/// instead of being tried forever.
const ATTEMPTS: u32 = 3;

fn today() -> String {
    Utc::now().format("%Y-%m-%d").to_string()
}

impl Runtime {
    pub fn new(cloud: Cloud, vcs: Vcs, cfg: RuntimeConfig) -> Self {
        Self {
            cloud,
            vcs,
            cfg,
            broken: Mutex::default(),
        }
    }

    fn ledger_path(&self) -> PathBuf {
        self.cfg.state.join("runtime").join("ledger.json")
    }

    fn ledger(&self) -> Ledger {
        let l: Ledger = std::fs::read(self.ledger_path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if l.day == today() {
            l
        } else {
            Ledger {
                day: today(),
                ..Ledger::default()
            }
        }
    }

    fn record(&self, usd: f64) -> Result<(), CloudError> {
        let mut l = self.ledger();
        l.jobs += 1;
        l.usd += usd.max(0.0);
        let p = self.ledger_path();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| CloudError::Invalid(e.to_string()))?;
        }
        std::fs::write(&p, serde_json::to_vec(&l).unwrap_or_default())
            .map_err(|e| CloudError::Invalid(e.to_string()))
    }

    fn over_budget(&self) -> bool {
        let l = self.ledger();
        self.cfg
            .budget
            .max_jobs_per_day
            .is_some_and(|m| l.jobs >= m)
            || self.cfg.budget.max_usd_per_day.is_some_and(|m| l.usd >= m)
    }

    async fn status(&self, state: &str, job: Option<&str>) {
        let l = self.ledger();
        let s = RuntimeStatus {
            holder: self.cfg.holder.clone(),
            state: state.to_owned(),
            job: job.map(str::to_owned),
            at: Utc::now(),
            jobs_today: l.jobs,
            usd_today: l.usd,
            budget: self.cfg.budget.clone(),
        };
        // Status is advisory: losing one write only delays what a phone shows.
        let _ = self
            .cloud
            .write(&format!("rt/{}", self.cfg.holder), &s, Put::Any)
            .await;
    }

    /// Runs until stopped: `once`, idle for `idle_exit`, or `stop` resolves.
    /// Stopping ends the run in progress; its job goes back to the queue
    /// when the lease runs out. Losing the storage for a while does not end
    /// the runtime: it waits longer each time and tries again.
    pub async fn serve(
        &self,
        stop: impl std::future::Future<Output = ()>,
    ) -> Result<(), CloudError> {
        tokio::pin!(stop);
        let mut idle_since = Instant::now();
        let mut wait = self.cfg.poll;
        loop {
            let pass = tokio::select! {
                biased;
                () = &mut stop => break,
                p = self.pass() => p,
            };
            if self.cfg.once {
                pass?;
                break;
            }
            match pass {
                Ok(p) => {
                    wait = self.cfg.poll;
                    if !p.ran.is_empty() {
                        idle_since = Instant::now();
                    }
                }
                Err(e) => {
                    wait = (wait * 2).min(MAX_WAIT.max(self.cfg.poll));
                    eprintln!("{} {e}; trying again in {} s", Utc::now(), wait.as_secs());
                }
            }
            if self
                .cfg
                .idle_exit
                .is_some_and(|d| idle_since.elapsed() >= d)
            {
                break;
            }
            tokio::select! {
                () = &mut stop => break,
                () = tokio::time::sleep(wait) => {}
            }
        }
        self.status("stopped", None).await;
        Ok(())
    }

    /// Takes every job that is free now, oldest first, one after another.
    pub async fn pass(&self) -> Result<Pass, CloudError> {
        let mut out = Pass::default();
        let mut open = Vec::new();
        for id in self.cloud.job_ids().await? {
            if let Some(view) = self.cloud.job(&id).await?
                && view.result.is_none()
            {
                open.push(view);
            }
        }
        open.sort_by(|a, b| (a.job.created_at, &a.job.id).cmp(&(b.job.created_at, &b.job.id)));
        for view in open {
            let id = view.job.id.clone();
            if view
                .lease
                .as_ref()
                .is_some_and(|l| l.expires_at > Utc::now() && l.holder != self.cfg.holder)
            {
                continue;
            }
            if self.over_budget() {
                out.paused = true;
                self.status("paused", None).await;
                break;
            }
            let Some(lease) = self.cloud.acquire(&id, &self.cfg.holder).await? else {
                continue;
            };
            if let Some(why) = self.refusal(&view.job) {
                let r = JobResult {
                    holder: self.cfg.holder.clone(),
                    token: lease.token,
                    state: "REFUSED".into(),
                    summary: why,
                    version: None,
                    finished_at: Utc::now(),
                    cost_usd: None,
                };
                self.cloud.complete(&id, &lease, &r).await?;
                out.refused.push(id);
                continue;
            }
            self.status("working", Some(&id)).await;
            match self.run_job(&view.job, lease).await {
                Ok(()) => out.ran.push(id),
                // Someone else holds the job now; their result counts.
                Err(CloudError::Fenced { .. }) => {}
                // Storage is away: not the job's fault.
                Err(e @ CloudError::Store(_)) => return Err(e),
                Err(e) => {
                    eprintln!("{} job {id}: {e}", Utc::now());
                    if self.gave_up(&id) {
                        self.fail(&id, &e.to_string()).await?;
                        out.ran.push(id);
                    }
                }
            }
        }
        if !out.paused {
            self.status("idle", None).await;
        }
        Ok(out)
    }

    /// Counts one more failure of `id`; whether that was the last try.
    fn gave_up(&self, id: &str) -> bool {
        let Ok(mut b) = self.broken.lock() else {
            return true;
        };
        let n = b.entry(id.to_owned()).or_default();
        *n += 1;
        *n >= ATTEMPTS
    }

    async fn fail(&self, id: &str, why: &str) -> Result<(), CloudError> {
        let Some(lease) = self.cloud.acquire(id, &self.cfg.holder).await? else {
            return Ok(());
        };
        let r = JobResult {
            holder: self.cfg.holder.clone(),
            token: lease.token,
            state: "FAILED".into(),
            summary: format!("the runtime could not run this job: {why}"),
            version: None,
            finished_at: Utc::now(),
            cost_usd: None,
        };
        self.cloud.complete(id, &lease, &r).await
    }

    fn refusal(&self, job: &Job) -> Option<String> {
        let bad: Vec<&String> = job
            .checks
            .iter()
            .filter(|c| !self.cfg.allowed_checks.iter().any(|a| a == *c))
            .collect();
        if !bad.is_empty() {
            return Some(format!(
                "this runtime was not started with these checks allowed: {}",
                bad.iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if job.model.is_some() && !self.cfg.allow_job_model {
            return Some("this runtime does not let a task choose its model".into());
        }
        if self.cfg.budget.max_usd_per_day.is_some()
            && let Some(m) = &job.model
            && self.cfg.prices.get(m).is_none()
        {
            return Some(format!(
                "this runtime has a daily spending limit and does not know what {m} costs"
            ));
        }
        None
    }

    async fn run_job(&self, job: &Job, mut lease: Lease) -> Result<(), CloudError> {
        // A merge left by a stopped attempt would block this one.
        self.drop_merge()?;
        let caught = self
            .cloud
            .catch_up(&self.vcs, &self.cfg.repo, &self.cfg.state, Strategy::Theirs)
            .await?;
        self.start_at_cloud(caught.cloud_version.as_deref()).await?;
        let before = self.vcs.head()?;
        let mut task = job.objective.clone();
        let messages = self.cloud.messages(&job.id).await?;
        if !messages.is_empty() {
            task.push_str("\n\nMessages from the user:\n");
            for m in &messages {
                task.push_str(&format!("- {}\n", m.text));
            }
        }
        let dir = self.cfg.state.join("runtime");
        std::fs::create_dir_all(&dir).map_err(|e| CloudError::Invalid(e.to_string()))?;
        let task_file = dir.join(format!("{}.task.txt", job.id));
        std::fs::write(&task_file, &task).map_err(|e| CloudError::Invalid(e.to_string()))?;

        let mut cmd = tokio::process::Command::new(&self.cfg.exe);
        cmd.arg("run")
            .arg("--task-file")
            .arg(&task_file)
            .arg("--repo")
            .arg(&self.cfg.repo)
            .arg("--state-dir")
            .arg(&self.cfg.state)
            // This runtime pushes the result itself, fenced by its lease.
            .arg("--no-sync")
            .arg("--json");
        for c in &job.checks {
            cmd.arg("--check").arg(c);
        }
        let own = job.model.as_ref().filter(|_| self.cfg.allow_job_model);
        if let Some(m) = own.or(self.cfg.model.as_ref()) {
            cmd.arg(format!("--model={m}"));
            cmd.args(
                self.cfg
                    .prices
                    .get(m)
                    .map(|p| price_args(&p))
                    .unwrap_or_default(),
            );
        }
        cmd.args(&self.cfg.run_args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| {
            CloudError::Invalid(format!("cannot start {}: {e}", self.cfg.exe.display()))
        })?;
        let mut stdout = child.stdout.take();
        let out = Arc::new(Mutex::new(Vec::new()));
        let into = out.clone();
        let reader = tokio::spawn(async move {
            let mut buf = Vec::with_capacity(8192);
            while let Some(s) = stdout.as_mut() {
                buf.clear();
                match s.read_buf(&mut buf).await {
                    Ok(n) if n > 0 => {
                        if let Ok(mut all) = into.lock() {
                            all.extend_from_slice(&buf);
                        }
                    }
                    _ => break,
                }
            }
        });
        let started = Instant::now();
        let mut tick = tokio::time::interval(LEASE / 3);
        tick.tick().await;
        let mut lost = None;
        let exit = loop {
            tokio::select! {
                status = child.wait() => break status.ok(),
                _ = tick.tick() => {
                    match self.cloud.renew(&job.id, &lease).await {
                        Ok(l) => lease = l,
                        Err(e) => {
                            let _ = child.kill().await;
                            lost = Some(e);
                            break None;
                        }
                    }
                    if started.elapsed() > self.cfg.max_job {
                        let _ = child.kill().await;
                        break None;
                    }
                }
            }
        };
        let _ = std::fs::remove_file(&task_file);
        // A program the run left behind can hold its output open.
        let _ = tokio::time::timeout(Duration::from_secs(10), reader).await;
        let out = out
            .lock()
            .map(|mut all| std::mem::take(&mut *all))
            .unwrap_or_default();
        let parsed = last_result(&out);
        // Recorded before anything else can fail: the money is spent whether
        // or not the result gets published.
        let cost = parsed.as_ref().map(|r| r.usage.cost_usd_estimate);
        self.record(cost.unwrap_or_else(|| spent(&out)))?;
        if let Some(e) = lost {
            return Err(e);
        }
        let mut state = match (&parsed, exit) {
            (Some(r), _) => r.state.clone(),
            (None, None) => "STOPPED".into(),
            (None, Some(_)) => "FAILED".into(),
        };
        let mut summary = parsed
            .as_ref()
            .map(|r| r.summary.clone())
            .unwrap_or_else(|| "the run ended without a result".into());

        // Publish what the run recorded, under this job's fence.
        let lease = self.cloud.renew(&job.id, &lease).await?;
        let after = self.vcs.head()?;
        let mut version = None;
        if let Some(v) = after.filter(|a| Some(*a) != before) {
            let (published, merged) = self.publish(&job.id, &lease, v).await?;
            version = Some(published.to_hex());
            if merged {
                // The checks ran on this job's version, not on the merged
                // one, so they are no evidence for it.
                if state == "VERIFIED" {
                    state = "COMPLETED_WITH_LIMITATIONS".into();
                }
                summary.push_str(
                    "\n\nOther work reached the cloud meanwhile and was merged in without \
                     conflicts. The checks ran before that merge.",
                );
            }
        }
        let news = crate::Notice {
            title: crate::push::first_line(&job.objective, 120),
            body: format!(
                "{} on {}",
                state.to_lowercase().replace('_', " "),
                self.cfg.holder
            ),
            tag: format!("job:{}", job.id),
        };
        self.cloud
            .complete(
                &job.id,
                &lease,
                &JobResult {
                    holder: self.cfg.holder.clone(),
                    token: lease.token,
                    state,
                    summary,
                    version,
                    finished_at: Utc::now(),
                    cost_usd: cost,
                },
            )
            .await?;
        // The work is done and kept, whether or not a phone hears of it.
        match self.cloud.notify_phones(&news).await {
            Ok(t) => {
                for why in t.failed {
                    eprintln!("{} notifying {why}", Utc::now());
                }
            }
            Err(e) => eprintln!("{} notifying: {e}", Utc::now()),
        }
        Ok(())
    }
}

impl Runtime {
    /// Pushes `v` as the result of a job. When the cloud moved on during
    /// the job, the two are merged and the merge is pushed, rather than
    /// paying for the work again; `true` says that happened. Overlapping
    /// changes are an error: the job starts over from what is there now.
    async fn publish(
        &self,
        job: &str,
        lease: &Lease,
        mut v: ObjectId,
    ) -> Result<(ObjectId, bool), CloudError> {
        let mut merged = false;
        for _ in 0..10 {
            let fence = Fence {
                job,
                token: lease.token,
            };
            match self.cloud.push(&self.vcs, &v, &[], Some(fence)).await {
                Ok(_) => return Ok((v, merged)),
                // The cloud moved on before this push, or during it.
                Err(CloudError::Behind { .. } | CloudError::Raced) => {}
                Err(e) => return Err(e),
            }
            let out = self
                .cloud
                .catch_up(&self.vcs, &self.cfg.repo, &self.cfg.state, Strategy::Manual)
                .await?;
            if let Some(MergeOutcome::Conflicts { conflicts, .. }) = out.outcome {
                self.drop_merge()?;
                return Err(CloudError::Invalid(format!(
                    "its changes overlap with work that reached the cloud meanwhile, in {}",
                    conflicts.join(", ")
                )));
            }
            // Only another job's lease may have moved the head: then there was
            // nothing to merge.
            merged |= out.outcome.is_some();
            v = self
                .vcs
                .head()?
                .ok_or_else(|| CloudError::Invalid("the merge left no version".into()))?;
        }
        Err(CloudError::Invalid(
            "the cloud kept moving on while publishing".into(),
        ))
    }

    fn drop_merge(&self) -> Result<(), CloudError> {
        if self.vcs.merge_state()?.is_some() {
            let ws = director_tools::Workspace::new(&self.cfg.repo)
                .map_err(|e| CloudError::Invalid(e.to_string()))?;
            self.vcs.merge_abort(&ws)?;
        }
        Ok(())
    }

    /// Makes the working copy's files exactly the cloud version's. Anything
    /// left from a job that was stopped or lost its lease stays in this
    /// copy's history only; its files never reach the next job.
    async fn start_at_cloud(&self, cloud: Option<&str>) -> Result<(), CloudError> {
        let Some(cv) = cloud else { return Ok(()) };
        let ws = director_tools::Workspace::new(&self.cfg.repo)
            .map_err(|e| CloudError::Invalid(e.to_string()))?;
        let head = self.vcs.head()?.map(|h| h.to_hex());
        if head.as_deref() == Some(cv) && self.vcs.status(&ws)?.is_empty() {
            return Ok(());
        }
        let (state, _) = director_core::versions::state_tree(&self.vcs, &self.cfg.state).await?;
        self.vcs.restore(&ws, cv, &[], Some(state))?;
        Ok(())
    }
}

impl crate::sync::Cloud {
    /// What each runtime last said about itself.
    pub async fn runtimes(&self) -> Result<Vec<RuntimeStatus>, CloudError> {
        let mut out = Vec::new();
        for holder in self.list("rt/").await? {
            if let Some((s, _)) = self.read::<RuntimeStatus>(&format!("rt/{holder}")).await? {
                out.push(s);
            }
        }
        Ok(out)
    }
}

#[derive(Deserialize)]
struct RunOutcome {
    state: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    usage: Usage,
}

#[derive(Deserialize, Default)]
struct Usage {
    #[serde(default)]
    cost_usd_estimate: f64,
}

/// The final `{"type":"result"}` line `director run --json` prints.
fn last_result(stdout: &[u8]) -> Option<RunOutcome> {
    #[derive(Deserialize)]
    struct Line {
        #[serde(rename = "type")]
        kind: String,
        result: Option<RunOutcome>,
    }
    String::from_utf8_lossy(stdout)
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Line>(l).ok())
        .find(|l| l.kind == "result")
        .and_then(|l| l.result)
}

/// What a run that was stopped before its result had spent by then: the
/// calls it reported.
fn spent(stdout: &[u8]) -> f64 {
    String::from_utf8_lossy(stdout)
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v["event"]["kind"] == "model_response")
        .filter_map(|v| v["event"]["data"]["usage"]["cost_usd_estimate"].as_f64())
        .filter(|c| c.is_finite() && *c > 0.0)
        .sum()
}

/// A price as `director run` and `director runtime serve` take it.
pub fn price_args(p: &Pricing) -> Vec<String> {
    let mut a = vec![
        format!("--price-in={}", p.input_per_mtok),
        format!("--price-out={}", p.output_per_mtok),
    ];
    a.extend(
        p.cached_input_per_mtok
            .map(|c| format!("--price-cached={c}")),
    );
    a
}

/// Where a runtime keeps its working copy for a project under `root`.
pub fn working_copy(root: &Path, project: &str) -> (PathBuf, PathBuf) {
    let base = root.join(project);
    (base.join("repo"), base.join("state"))
}

#[cfg(test)]
mod tests {
    use director_contracts::{Event, EventId, EventKind, RunId, TaskId};

    use super::*;

    #[test]
    fn what_a_run_spent_is_read_from_its_output() {
        let out = b"{\"type\":\"event\"}\n{\"type\":\"result\",\"result\":{\"state\":\"verified\",\"summary\":\"ok\",\"usage\":{\"cost_usd_estimate\":0.25}}}\n";
        let r = last_result(out).expect("result");
        assert_eq!(
            (r.state.as_str(), r.usage.cost_usd_estimate),
            ("verified", 0.25)
        );
        assert!(last_result(b"garbage").is_none());
        // Stopped before its result: the calls it made still cost money.
        let call = |cost_usd_estimate: f64| {
            let event = Event {
                id: EventId::new(),
                task_id: TaskId::new(),
                run_id: RunId::new(),
                seq: 1,
                at: Utc::now(),
                kind: EventKind::ModelResponse {
                    text: String::new(),
                    tool_calls: 0,
                    usage: director_contracts::Usage {
                        cost_usd_estimate,
                        ..Default::default()
                    },
                },
            };
            serde_json::json!({"type": "event", "event": event})
        };
        let out = format!("{}\ngarbage\n{}\n{{\"type\":\"ev", call(0.25), call(0.5));
        assert!((spent(out.as_bytes()) - 0.75).abs() < 1e-12);
    }
}
