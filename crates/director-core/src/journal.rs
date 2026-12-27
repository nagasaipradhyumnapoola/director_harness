//! SQLite event journal (ADR-005): append-only events, derived state updated
//! in the same transaction, WAL mode, idempotent appends.

use std::{path::Path, str::FromStr};

use chrono::{DateTime, Utc};
use director_contracts::{
    Event, EventKind, EvidenceRecord, FailureRecord, FailureResolution, GoalContract, RunId,
    TaskId, TaskState, Usage,
};
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};

const SCHEMA: &str = include_str!("schema.sql");
const DB_SCHEMA_VERSION: i64 = 1;

#[derive(Debug, thiserror::Error)]
pub enum JournalError {
    #[error(transparent)]
    Sql(#[from] sqlx::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("bad timestamp in journal: {0}")]
    Time(#[from] chrono::ParseError),
    #[error("bad id in journal: {0}")]
    Id(#[from] director_contracts::ids::IdError),
    #[error("journal schema {found} is newer than this build supports ({supported})")]
    SchemaTooNew { found: i64, supported: i64 },
}

/// How far ahead of this machine's clock another device's timestamps may
/// run before Catch Up treats them as now.
pub const CLOCK_SKEW_MINUTES: i64 = 10;

#[derive(Debug, Clone)]
pub struct Journal {
    pool: SqlitePool,
}

impl Journal {
    /// Opens (creating if needed) the journal at `path`.
    pub async fn open(path: &Path) -> Result<Self, JournalError> {
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true);
        let pool = crate::sqlite::wal_pool(opts, 4).await?;
        Self::migrate(&pool).await?;
        Ok(Self { pool })
    }

    /// In-memory journal for tests.
    pub async fn in_memory() -> Result<Self, JournalError> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?;
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        Self::migrate(&pool).await?;
        Ok(Self { pool })
    }

    async fn migrate(pool: &SqlitePool) -> Result<(), JournalError> {
        let found: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(pool)
            .await?;
        if found > DB_SCHEMA_VERSION {
            return Err(JournalError::SchemaTooNew {
                found,
                supported: DB_SCHEMA_VERSION,
            });
        }
        if found < DB_SCHEMA_VERSION {
            sqlx::raw_sql(SCHEMA).execute(pool).await?;
            // A compile-time integer; PRAGMA takes no bound parameters.
            sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
                "PRAGMA user_version = {DB_SCHEMA_VERSION}"
            )))
            .execute(pool)
            .await?;
        }
        Ok(())
    }

    /// Registers a run. Must be called before the run's first event.
    pub async fn begin_run(
        &self,
        run: RunId,
        task: TaskId,
        model: &str,
        at: DateTime<Utc>,
    ) -> Result<(), JournalError> {
        sqlx::query("INSERT INTO runs (id, task_id, model, started_at) VALUES (?, ?, ?, ?)")
            .bind(run.to_string())
            .bind(task.to_string())
            .bind(model)
            .bind(at.to_rfc3339())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Adds what another copy of this journal recorded and this one lacks
    /// (Catch Up, spec §75): runs and events by identity, so nothing is
    /// counted twice and nothing either side recorded is lost. A task takes
    /// the other side's state only where that side changed it later.
    /// Returns the number of events added.
    pub async fn absorb(&self, other: &Path) -> Result<u64, JournalError> {
        // A version can be saved in the moment another process makes the
        // journal, and then holds one that has no tables yet.
        Self::open(other).await?.close().await;
        let mut conn = self.pool.acquire().await?;
        sqlx::query("ATTACH DATABASE ? AS other")
            .bind(other.to_string_lossy().into_owned())
            .execute(&mut *conn)
            .await?;
        let result = async {
            let mut tx = sqlx::Connection::begin(&mut *conn).await?;
            sqlx::query(
                "INSERT OR IGNORE INTO runs (id, task_id, model, started_at, ended_at, state, usage_json) \
                 SELECT id, task_id, model, started_at, ended_at, state, usage_json FROM other.runs",
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE runs SET ended_at = o.ended_at, state = o.state, usage_json = o.usage_json \
                 FROM other.runs o WHERE runs.id = o.id AND runs.ended_at IS NULL AND o.ended_at IS NOT NULL",
            )
            .execute(&mut *tx)
            .await?;
            let added = sqlx::query(
                "INSERT OR IGNORE INTO events (id, task_id, run_id, seq, kind, payload, at, idempotency_key) \
                 SELECT id, task_id, run_id, seq, kind, payload, at, idempotency_key FROM other.events",
            )
            .execute(&mut *tx)
            .await?
            .rows_affected();
            // The other side's clock is not trusted: a task stamped in the
            // future would win every later merge, and one stamped with text
            // that is no time would never be updated again. Either counts as
            // now; a stamp here that is no time counts as the oldest.
            let now = chrono::Utc::now().to_rfc3339();
            let limit = (chrono::Utc::now() + chrono::Duration::minutes(CLOCK_SKEW_MINUTES))
                .to_rfc3339();
            sqlx::query(
                "INSERT OR IGNORE INTO tasks (id, objective, goal_json, state, created_at, updated_at) \
                 SELECT id, objective, goal_json, state, created_at, \
                 CASE WHEN julianday(updated_at) IS NULL OR julianday(updated_at) > julianday(?1) THEN ?2 ELSE updated_at END \
                 FROM other.tasks",
            )
            .bind(&limit)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE tasks SET state = o.state, updated_at = \
                 CASE WHEN julianday(o.updated_at) IS NULL OR julianday(o.updated_at) > julianday(?1) THEN ?2 ELSE o.updated_at END \
                 FROM other.tasks o WHERE tasks.id = o.id \
                 AND CASE WHEN julianday(o.updated_at) IS NULL OR julianday(o.updated_at) > julianday(?1) \
                 THEN julianday(?2) ELSE julianday(o.updated_at) END \
                 > COALESCE(julianday(tasks.updated_at), 0)",
            )
            .bind(&limit)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok::<u64, JournalError>(added)
        }
        .await;
        let _ = sqlx::query("DETACH DATABASE other")
            .execute(&mut *conn)
            .await;
        result
    }

    /// Appends one event and updates derived rows atomically.
    /// Returns `false` if an event with the same idempotency key already exists.
    pub async fn append(&self, e: &Event) -> Result<bool, JournalError> {
        let mut tx = self.pool.begin().await?;
        let at = e.at.to_rfc3339();
        let inserted = sqlx::query(
            "INSERT OR IGNORE INTO events (id, task_id, run_id, seq, kind, payload, at, idempotency_key)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(e.id.to_string())
        .bind(e.task_id.to_string())
        .bind(e.run_id.to_string())
        .bind(i64::try_from(e.seq).unwrap_or(i64::MAX))
        .bind(kind_name(&e.kind))
        .bind(serde_json::to_string(&e.kind)?)
        .bind(&at)
        .bind(format!("{}:{}", e.run_id, e.seq))
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if inserted == 0 {
            tx.rollback().await?;
            return Ok(false);
        }

        match &e.kind {
            EventKind::TaskCreated { goal } => {
                sqlx::query(
                    "INSERT INTO tasks (id, objective, goal_json, state, created_at, updated_at)
                     VALUES (?, ?, ?, ?, ?, ?)",
                )
                .bind(e.task_id.to_string())
                .bind(&goal.user_objective)
                .bind(serde_json::to_string(goal)?)
                .bind(TaskState::Created.as_str())
                .bind(&at)
                .bind(&at)
                .execute(&mut *tx)
                .await?;
            }
            EventKind::StateChanged { to, .. } => {
                sqlx::query("UPDATE tasks SET state = ?, updated_at = ? WHERE id = ?")
                    .bind(to.as_str())
                    .bind(&at)
                    .bind(e.task_id.to_string())
                    .execute(&mut *tx)
                    .await?;
            }
            EventKind::RunFinished { state, usage, .. } => {
                sqlx::query("UPDATE runs SET ended_at = ?, state = ?, usage_json = ? WHERE id = ?")
                    .bind(&at)
                    .bind(state.as_str())
                    .bind(serde_json::to_string(usage)?)
                    .bind(e.run_id.to_string())
                    .execute(&mut *tx)
                    .await?;
            }
            _ => {}
        }
        tx.commit().await?;
        Ok(true)
    }

    /// Events of a run after `after_seq`, in order. Used for replay and reconnects.
    pub async fn events_after(
        &self,
        run: RunId,
        after_seq: u64,
    ) -> Result<Vec<Event>, JournalError> {
        let rows = sqlx::query(
            "SELECT id, task_id, run_id, seq, payload, at FROM events WHERE run_id = ? AND seq > ? ORDER BY seq",
        )
        .bind(run.to_string())
        .bind(i64::try_from(after_seq).unwrap_or(i64::MAX))
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|r| {
                Ok(Event {
                    id: r.get::<String, _>("id").parse()?,
                    task_id: r.get::<String, _>("task_id").parse()?,
                    run_id: r.get::<String, _>("run_id").parse()?,
                    seq: u64::try_from(r.get::<i64, _>("seq")).unwrap_or(0),
                    at: DateTime::parse_from_rfc3339(&r.get::<String, _>("at"))?
                        .with_timezone(&Utc),
                    kind: serde_json::from_str(&r.get::<String, _>("payload"))?,
                })
            })
            .collect()
    }

    /// Every event appended after `cursor`, across runs, oldest first, with
    /// its cursor (the row's insertion order; the table is append-only, so
    /// it only grows). Clients pass the last cursor back to resume.
    pub async fn events_since(
        &self,
        cursor: i64,
        limit: u32,
    ) -> Result<Vec<(i64, Event)>, JournalError> {
        let rows = sqlx::query(
            "SELECT rowid AS cursor, id, task_id, run_id, seq, payload, at FROM events \
             WHERE rowid > ? ORDER BY rowid LIMIT ?",
        )
        .bind(cursor)
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|r| {
                Ok((
                    r.get::<i64, _>("cursor"),
                    Event {
                        id: r.get::<String, _>("id").parse()?,
                        task_id: r.get::<String, _>("task_id").parse()?,
                        run_id: r.get::<String, _>("run_id").parse()?,
                        seq: u64::try_from(r.get::<i64, _>("seq")).unwrap_or(0),
                        at: DateTime::parse_from_rfc3339(&r.get::<String, _>("at"))?
                            .with_timezone(&Utc),
                        kind: serde_json::from_str(&r.get::<String, _>("payload"))?,
                    },
                ))
            })
            .collect()
    }

    /// The last `limit` events, oldest first.
    pub async fn latest(&self, limit: u32) -> Result<Vec<Event>, JournalError> {
        let last: i64 = sqlx::query("SELECT COALESCE(MAX(rowid), 0) AS n FROM events")
            .fetch_one(&self.pool)
            .await?
            .get("n");
        let from = last.saturating_sub(i64::from(limit));
        let found = self.events_since(from, limit).await?;
        Ok(found.into_iter().map(|(_, e)| e).collect())
    }

    /// The goal contract a task was created with.
    pub async fn task_goal(&self, task: TaskId) -> Result<Option<GoalContract>, JournalError> {
        let json: Option<String> = sqlx::query_scalar("SELECT goal_json FROM tasks WHERE id = ?")
            .bind(task.to_string())
            .fetch_optional(&self.pool)
            .await?;
        Ok(json.map(|j| serde_json::from_str(&j)).transpose()?)
    }

    /// Every piece of evidence recorded for a task, oldest first, across runs.
    pub async fn task_evidence(&self, task: TaskId) -> Result<Vec<EvidenceRecord>, JournalError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT payload FROM events WHERE task_id = ? AND kind = 'evidence_recorded' ORDER BY at, seq",
        )
        .bind(task.to_string())
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for p in rows {
            if let EventKind::EvidenceRecorded { evidence } = serde_json::from_str(&p)? {
                out.push(evidence);
            }
        }
        Ok(out)
    }

    /// Runs whose end the gate judged at workspace digest `digest`, as
    /// `(task id, final state)`, oldest first. Binds verification results
    /// to project versions with that digest (spec §65).
    pub async fn runs_at_digest(
        &self,
        digest: &str,
    ) -> Result<Vec<(String, String)>, JournalError> {
        Ok(sqlx::query_as(
            "SELECT task_id, json_extract(payload, '$.data.state') FROM events
             WHERE kind = 'run_finished' AND json_extract(payload, '$.data.content_digest') = ?
             ORDER BY at, seq",
        )
        .bind(digest)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Evidence recorded while the workspace had digest `digest` (baseline
    /// runs included; callers filter).
    pub async fn evidence_at_digest(
        &self,
        digest: &str,
    ) -> Result<Vec<EvidenceRecord>, JournalError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT payload FROM events WHERE kind = 'evidence_recorded'
             AND json_extract(payload, '$.data.evidence.content_digest') = ? ORDER BY at, seq",
        )
        .bind(digest)
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for p in rows {
            if let EventKind::EvidenceRecorded { evidence } = serde_json::from_str(&p)? {
                out.push(evidence);
            }
        }
        Ok(out)
    }

    /// Closes every connection now (Windows will not replace or delete a
    /// database file while a connection is open).
    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// The journal's newest event position (the execution event cursor a
    /// project version records).
    pub async fn cursor(&self) -> Result<Option<i64>, JournalError> {
        Ok(sqlx::query_scalar("SELECT MAX(rowid) FROM events")
            .fetch_one(&self.pool)
            .await?)
    }

    /// Diagnosed failures with their outcome, newest first: one task's, or
    /// the whole project's (the experience later runs can learn from).
    pub async fn failures(
        &self,
        task: Option<TaskId>,
        limit: u32,
    ) -> Result<Vec<(FailureRecord, Option<FailureResolution>)>, JournalError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT payload FROM events WHERE kind IN ('failure_diagnosed', 'failure_resolved') AND (?1 IS NULL OR task_id = ?1) ORDER BY at, seq",
        )
        .bind(task.map(|t| t.to_string()))
        .fetch_all(&self.pool)
        .await?;
        let mut records: Vec<(FailureRecord, Option<FailureResolution>)> = Vec::new();
        for p in rows {
            match serde_json::from_str(&p)? {
                EventKind::FailureDiagnosed { record } => records.push((record, None)),
                EventKind::FailureResolved { resolution } => {
                    if let Some(slot) = records
                        .iter_mut()
                        .find(|(r, _)| r.id == resolution.failure_id)
                    {
                        slot.1 = Some(resolution);
                    }
                }
                _ => {}
            }
        }
        records.reverse();
        records.truncate(limit as usize);
        Ok(records)
    }

    /// Current derived state of a task.
    pub async fn task_state(&self, task: TaskId) -> Result<Option<String>, JournalError> {
        Ok(sqlx::query_scalar("SELECT state FROM tasks WHERE id = ?")
            .bind(task.to_string())
            .fetch_optional(&self.pool)
            .await?)
    }

    /// The latest tasks, newest first: (id, objective, state, updated at).
    pub async fn recent_tasks(
        &self,
        limit: u32,
    ) -> Result<Vec<(String, String, String, String)>, JournalError> {
        Ok(sqlx::query_as(
            "SELECT id, objective, state, updated_at FROM tasks ORDER BY updated_at DESC LIMIT ?",
        )
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await?)
    }
}

/// What one task's agent was given and how the task ended (from its latest
/// compiled context), for measuring skills (spec §40).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillRun {
    pub task_id: String,
    /// The task's state, as stored (`VERIFIED`, `FAILED`...).
    pub state: String,
    pub skills: Vec<String>,
    /// Parallel to `skills`; empty for runs recorded before versions were.
    pub versions: Vec<String>,
    /// Estimated tokens of the skills section.
    pub skill_tokens: u32,
    /// Failures Director diagnosed in the task.
    pub failures: u32,
}

/// What one run used, for costs.
#[derive(Debug, Clone, PartialEq)]
pub struct RunCost {
    pub run: String,
    /// When it ended.
    pub at: DateTime<Utc>,
    /// `preset/model`, or `agent/<id>` for an agent CLI.
    pub model: String,
    /// Its cost is 0 when it was not known at the time.
    pub usage: Usage,
}

impl Journal {
    /// Every task with a compiled context, oldest first.
    pub async fn skill_runs(&self) -> Result<Vec<SkillRun>, JournalError> {
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT e.task_id, e.payload, t.state FROM events e JOIN tasks t ON t.id = e.task_id \
             WHERE e.kind = 'context_compiled' ORDER BY e.at, e.seq",
        )
        .fetch_all(&self.pool)
        .await?;
        let failures: Vec<(String, i64)> = sqlx::query_as(
            "SELECT task_id, COUNT(*) FROM events WHERE kind = 'failure_diagnosed' GROUP BY task_id",
        )
        .fetch_all(&self.pool)
        .await?;
        let failures: std::collections::BTreeMap<String, i64> = failures.into_iter().collect();
        let mut order: Vec<String> = Vec::new();
        let mut latest: std::collections::BTreeMap<String, SkillRun> =
            std::collections::BTreeMap::new();
        for (task_id, payload, state) in rows {
            let EventKind::ContextCompiled {
                sections,
                skills,
                skill_versions,
            } = serde_json::from_str(&payload)?
            else {
                continue;
            };
            if !latest.contains_key(&task_id) {
                order.push(task_id.clone());
            }
            let run = SkillRun {
                failures: u32::try_from(failures.get(&task_id).copied().unwrap_or(0)).unwrap_or(0),
                skill_tokens: sections
                    .iter()
                    .filter(|s| s.name == "skills")
                    .map(|s| s.tokens)
                    .sum(),
                task_id: task_id.clone(),
                state,
                skills,
                versions: skill_versions,
            };
            latest.insert(task_id, run);
        }
        Ok(order
            .into_iter()
            .filter_map(|t| latest.remove(&t))
            .collect())
    }
}

impl Journal {
    /// The runs that ended since `since`, with what they used.
    pub async fn run_costs(&self, since: DateTime<Utc>) -> Result<Vec<RunCost>, JournalError> {
        // Times are stored as text. The day is enough for the query, since
        // the fractions of a second vary in length.
        let rows: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
            "SELECT e.run_id, e.at, e.payload, r.model FROM events e \
             LEFT JOIN runs r ON r.id = e.run_id \
             WHERE e.kind = 'run_finished' AND e.at >= ? ORDER BY e.at, e.seq",
        )
        .bind(since.format("%Y-%m-%d").to_string())
        .fetch_all(&self.pool)
        .await?;
        // A run that was taken up again ends more than once; the last end
        // has the whole usage.
        let mut out = std::collections::BTreeMap::new();
        for (run, at, payload, model) in rows {
            if let EventKind::RunFinished { usage, .. } = serde_json::from_str(&payload)? {
                let at = DateTime::parse_from_rfc3339(&at)?.with_timezone(&Utc);
                let model = model.unwrap_or_default();
                out.insert(
                    run.clone(),
                    RunCost {
                        run,
                        at,
                        model,
                        usage,
                    },
                );
            }
        }
        Ok(out.into_values().filter(|r| r.at >= since).collect())
    }

    /// Every run that recorded its profile, oldest first, with where it
    /// ended: escalations, final state and usage.
    pub async fn profile_runs(&self) -> Result<Vec<crate::profile::ProfileRun>, JournalError> {
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT task_id, run_id, payload FROM events \
             WHERE kind IN ('profile_selected', 'profile_escalated', 'run_finished') \
             ORDER BY at, seq",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut order: Vec<String> = Vec::new();
        let mut runs: std::collections::BTreeMap<String, crate::profile::ProfileRun> =
            std::collections::BTreeMap::new();
        for (task_id, run_id, payload) in rows {
            match serde_json::from_str(&payload)? {
                EventKind::ProfileSelected {
                    profile,
                    version,
                    model_tier,
                    category,
                    ..
                } => {
                    order.push(run_id.clone());
                    runs.insert(
                        run_id.clone(),
                        crate::profile::ProfileRun {
                            task_id,
                            run_id,
                            final_profile: profile.clone(),
                            profile,
                            version,
                            model_tier,
                            category,
                            escalations: 0,
                            state: String::new(),
                            usage: director_contracts::Usage::default(),
                        },
                    );
                }
                EventKind::ProfileEscalated { to, .. } => {
                    if let Some(r) = runs.get_mut(&run_id) {
                        r.escalations += 1;
                        r.final_profile = to;
                    }
                }
                EventKind::RunFinished { state, usage, .. } => {
                    if let Some(r) = runs.get_mut(&run_id) {
                        r.state = state.to_string();
                        r.usage = usage;
                    }
                }
                _ => {}
            }
        }
        Ok(order.into_iter().filter_map(|r| runs.remove(&r)).collect())
    }
}

const fn kind_name(k: &EventKind) -> &'static str {
    match k {
        EventKind::TaskCreated { .. } => "task_created",
        EventKind::StateChanged { .. } => "state_changed",
        EventKind::ModelResponse { .. } => "model_response",
        EventKind::ToolRequested { .. } => "tool_requested",
        EventKind::ToolCompleted { .. } => "tool_completed",
        EventKind::EvidenceRecorded { .. } => "evidence_recorded",
        EventKind::AgentOutput { .. } => "agent_output",
        EventKind::WorkspaceChanged { .. } => "workspace_changed",
        EventKind::ReviewCompleted { .. } => "review_completed",
        EventKind::ProtectedChanged { .. } => "protected_changed",
        EventKind::FailureDiagnosed { .. } => "failure_diagnosed",
        EventKind::FailureResolved { .. } => "failure_resolved",
        EventKind::ContextCompiled { .. } => "context_compiled",
        EventKind::ProfileSelected { .. } => "profile_selected",
        EventKind::ProfileEscalated { .. } => "profile_escalated",
        EventKind::RunFinished { .. } => "run_finished",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use director_contracts::{EventId, GoalContract};

    fn event(task: TaskId, run: RunId, seq: u64, kind: EventKind) -> Event {
        Event {
            id: EventId::new(),
            task_id: task,
            run_id: run,
            seq,
            at: Utc::now(),
            kind,
        }
    }

    #[tokio::test]
    async fn a_task_stamped_in_the_future_counts_as_now() {
        let dir = tempfile::tempdir().expect("tmp");
        let (task, run) = (TaskId::new(), RunId::new());
        let empty = dir.path().join("empty.db");
        std::fs::write(&empty, "").expect("write");
        let mine = Journal::open(&dir.path().join("mine.db"))
            .await
            .expect("open");
        assert_eq!(mine.absorb(&empty).await.expect("nothing in it"), 0);
        mine.close().await;

        let theirs = dir.path().join("theirs.db");
        let other = Journal::open(&theirs).await.expect("open");
        other
            .begin_run(run, task, "m", Utc::now())
            .await
            .expect("run");
        let goal = GoalContract::from_objective("fix bug", vec![]);
        other
            .append(&event(task, run, 1, EventKind::TaskCreated { goal }))
            .await
            .expect("append");
        sqlx::query("UPDATE tasks SET updated_at = '2999-01-01T00:00:00+00:00'")
            .execute(&other.pool)
            .await
            .expect("stamp");
        other.close().await;

        let mine = Journal::open(&dir.path().join("mine.db"))
            .await
            .expect("open");
        mine.absorb(&theirs).await.expect("absorb");
        let at: String = sqlx::query_scalar("SELECT updated_at FROM tasks WHERE id = ?")
            .bind(task.to_string())
            .fetch_one(&mine.pool)
            .await
            .expect("task");
        let at = chrono::DateTime::parse_from_rfc3339(&at).expect("time");
        assert!(at <= Utc::now() + chrono::Duration::minutes(CLOCK_SKEW_MINUTES));

        // A stamp that is no time is treated as now too, not kept as text.
        let other = Journal::open(&theirs).await.expect("open");
        sqlx::query("UPDATE tasks SET updated_at = 'not a time', state = 'ready'")
            .execute(&other.pool)
            .await
            .expect("stamp");
        other.close().await;
        sqlx::query("UPDATE tasks SET updated_at = 'garbage'")
            .execute(&mine.pool)
            .await
            .expect("stamp");
        mine.absorb(&theirs).await.expect("absorb");
        let (at, state): (String, String) =
            sqlx::query_as("SELECT updated_at, state FROM tasks WHERE id = ?")
                .bind(task.to_string())
                .fetch_one(&mine.pool)
                .await
                .expect("task");
        assert!(chrono::DateTime::parse_from_rfc3339(&at).is_ok(), "{at}");
        assert_eq!(state, "ready");
        mine.close().await;
    }

    #[tokio::test]
    async fn append_updates_derived_state_and_replays() {
        let j = Journal::in_memory().await.expect("open");
        let (task, run) = (TaskId::new(), RunId::new());
        j.begin_run(run, task, "test-model", Utc::now())
            .await
            .expect("run");
        let goal = GoalContract::from_objective("fix bug", vec![]);
        assert!(
            j.append(&event(task, run, 1, EventKind::TaskCreated { goal }))
                .await
                .expect("append")
        );
        let change = EventKind::StateChanged {
            from: TaskState::Created,
            to: TaskState::Ready,
            reason: "ok".into(),
        };
        assert!(
            j.append(&event(task, run, 2, change))
                .await
                .expect("append")
        );

        assert_eq!(
            j.task_state(task).await.expect("state").as_deref(),
            Some("READY")
        );
        let replay = j.events_after(run, 1).await.expect("replay");
        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].seq, 2);
    }

    #[tokio::test]
    async fn failures_come_back_with_their_outcome_newest_first() {
        use director_contracts::{
            Confidence, FailureId, FailureRecord, FailureResolution, WorkspaceVersion,
        };
        let j = Journal::in_memory().await.expect("open");
        let (task, run) = (TaskId::new(), RunId::new());
        j.begin_run(run, task, "m", Utc::now()).await.expect("run");
        let record = |round| FailureRecord {
            schema_version: 1,
            id: FailureId::new(),
            task_id: task,
            round,
            workspace_version: WorkspaceVersion(round.into()),
            criterion_ids: vec![],
            evidence_ids: vec![],
            symptom: format!("error {round}"),
            reproduced: Some(true),
            hypotheses: vec![],
            signature: String::new(),
        };
        let (first, second) = (record(1), record(2));
        let resolved = FailureResolution {
            failure_id: first.id,
            correction_paths: vec!["a.py".into()],
            touched_origin: true,
            verified: true,
            confidence: Confidence::Confirmed,
            lesson: "fixed".into(),
        };
        let kinds = [
            EventKind::FailureDiagnosed {
                record: first.clone(),
            },
            EventKind::FailureDiagnosed {
                record: second.clone(),
            },
            EventKind::FailureResolved {
                resolution: resolved.clone(),
            },
        ];
        for (seq, kind) in (1..).zip(kinds) {
            j.append(&event(task, run, seq, kind))
                .await
                .expect("append");
        }
        let got = j.failures(Some(task), 10).await.expect("failures");
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].0.id, got[0].1.as_ref()), (second.id, None));
        assert_eq!(
            (got[1].0.id, got[1].1.as_ref()),
            (first.id, Some(&resolved))
        );
        assert_eq!(j.failures(None, 1).await.expect("all").len(), 1);
        assert!(
            j.failures(Some(TaskId::new()), 10)
                .await
                .expect("other")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn duplicate_seq_is_ignored() {
        let j = Journal::in_memory().await.expect("open");
        let (task, run) = (TaskId::new(), RunId::new());
        let goal = GoalContract::from_objective("x", vec![]);
        assert!(
            j.append(&event(
                task,
                run,
                1,
                EventKind::TaskCreated { goal: goal.clone() }
            ))
            .await
            .expect("first")
        );
        assert!(
            !j.append(&event(task, run, 1, EventKind::TaskCreated { goal }))
                .await
                .expect("second")
        );
    }

    #[tokio::test]
    async fn events_cannot_be_rewritten() {
        let j = Journal::in_memory().await.expect("open");
        let (task, run) = (TaskId::new(), RunId::new());
        let goal = GoalContract::from_objective("x", vec![]);
        j.append(&event(task, run, 1, EventKind::TaskCreated { goal }))
            .await
            .expect("append");
        assert!(
            sqlx::query("DELETE FROM events")
                .execute(&j.pool)
                .await
                .is_err()
        );
        assert!(
            sqlx::query("UPDATE events SET kind = 'x'")
                .execute(&j.pool)
                .await
                .is_err()
        );
    }
}
