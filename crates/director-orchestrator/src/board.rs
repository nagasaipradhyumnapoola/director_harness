//! The durable board (spec §52): work items with their dependencies,
//! workers and their leases, messages between agents, and the
//! orchestration event log (spec §46). One SQLite file in the project's
//! private state, so a restarted supervisor finds everything where its
//! predecessor left it, and the CLI, the server and the supervisor can all
//! read and change it at once.

use std::{collections::BTreeMap, path::Path, str::FromStr};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteRow},
};

use crate::{OrchestratorError, Result, settings::Settings};

/// Where a work item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Waiting for its dependencies or a free worker slot.
    Pending,
    /// A worker has it.
    Running,
    /// Verified by its worker; integration needs the user's approval.
    AwaitingApproval,
    /// Approved by the user, to be integrated.
    Approved,
    /// Merged into the project and recorded as a version.
    Integrated,
    /// Every attempt failed verification.
    Failed,
    /// Its changes overlap changes the project made since: kept out.
    Conflict,
    /// Integration checks failed on the merged result: kept out.
    Rejected,
    Cancelled,
    /// A dependency can no longer be integrated.
    Blocked,
}

impl Status {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Approved => "approved",
            Self::Integrated => "integrated",
            Self::Failed => "failed",
            Self::Conflict => "conflict",
            Self::Rejected => "rejected",
            Self::Cancelled => "cancelled",
            Self::Blocked => "blocked",
        }
    }

    /// Ends the item: nothing more will happen to it unless it is retried.
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Integrated
                | Self::Failed
                | Self::Conflict
                | Self::Rejected
                | Self::Cancelled
                | Self::Blocked
        )
    }

    /// Ended without reaching the project, so what depends on it cannot
    /// run.
    pub const fn is_dead(self) -> bool {
        self.is_terminal() && !matches!(self, Self::Integrated)
    }
}

impl FromStr for Status {
    type Err = OrchestratorError;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "pending" => Self::Pending,
            "running" => Self::Running,
            "awaiting_approval" => Self::AwaitingApproval,
            "approved" => Self::Approved,
            "integrated" => Self::Integrated,
            "failed" => Self::Failed,
            "conflict" => Self::Conflict,
            "rejected" => Self::Rejected,
            "cancelled" => Self::Cancelled,
            "blocked" => Self::Blocked,
            other => {
                return Err(OrchestratorError::Invalid(format!(
                    "unknown status `{other}`"
                )));
            }
        })
    }
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A unit of delegated work.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    /// The item that delegated this one, for a subagent's work.
    pub parent: Option<String>,
    /// `orchestrator`, `user` or the worker that delegated it.
    pub created_by: String,
    pub title: String,
    pub objective: String,
    /// Commands that must pass in the worker's copy and, again, on the
    /// merged result before it reaches the project.
    pub checks: Vec<String>,
    pub depends_on: Vec<String>,
    /// The files and folders it says it will change, or was seen to.
    /// Items that share one never run at the same time.
    #[serde(default)]
    pub touches: Vec<String>,
    pub status: Status,
    pub attempts: u32,
    /// How often it was done again because other work landed first.
    /// Those attempts do not count against it.
    #[serde(default)]
    pub redone: u32,
    /// Items whose work it met; their checks must still pass with it.
    #[serde(default)]
    pub beside: Vec<String>,
    pub depth: u32,
    /// The current or last worker.
    pub worker: Option<String>,
    /// The version the current or last worker started from.
    pub base_version: Option<String>,
    /// The version that integrated it.
    pub version: Option<String>,
    /// Why it is where it is: the last failure, conflict or rejection.
    pub note: Option<String>,
    /// Extra direction for the next attempt, from a redirect or retry.
    pub guidance: Option<String>,
    /// Who does it, as [`crate::who`] writes it; whoever does the rest,
    /// without one.
    #[serde(default)]
    pub who: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Item {
    /// Whether it ended as a part of a goal before the one given `since`.
    pub fn is_earlier(&self, since: Option<DateTime<Utc>>) -> bool {
        self.status.is_terminal() && since.is_some_and(|t| self.created_at < t)
    }
}

/// What [`Board::add_items`] takes.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewItem {
    /// A name other items of the same batch use in `depends_on`.
    #[serde(default)]
    pub key: Option<String>,
    pub title: String,
    pub objective: String,
    #[serde(default)]
    pub checks: Vec<String>,
    /// Existing item ids or keys of the same batch.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Files and folders it will change, relative to the project.
    #[serde(default)]
    pub touches: Vec<String>,
    /// Who does it, when it is not whoever does the rest.
    #[serde(default)]
    pub who: Option<String>,
}

/// A worker: one attempt at one item.
#[derive(Debug, Clone, Serialize)]
pub struct WorkerRow {
    pub id: String,
    pub item: String,
    /// `running`, `verified`, `failed`, `timed_out`, `cancelled` or `lost`.
    pub status: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub lease_until: DateTime<Utc>,
    pub summary: Option<String>,
    pub task_id: Option<String>,
    /// The machine it runs or ran on; `None` is this computer.
    pub machine: Option<String>,
    /// The model or agent that did it.
    pub who: Option<String>,
}

/// A structured message between agents (spec §51).
#[derive(Debug, Clone, Serialize)]
pub struct Message {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub from: String,
    pub to: String,
    /// `question`, `answer`, `status`, `handoff`, `artifact`, `report`,
    /// `direction`, `escalation` or `said` (its words to the user).
    pub kind: String,
    pub body: String,
    pub item: Option<String>,
    pub read: bool,
}

/// One orchestration event (spec §46).
#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub seq: i64,
    pub at: DateTime<Utc>,
    pub kind: String,
    pub item: Option<String>,
    pub detail: Value,
}

#[derive(Clone, Debug)]
pub struct Board {
    pool: SqlitePool,
}

const SCHEMA: &str = r"
CREATE TABLE IF NOT EXISTS items (
  n INTEGER PRIMARY KEY AUTOINCREMENT,
  id TEXT NOT NULL UNIQUE,
  parent TEXT,
  created_by TEXT NOT NULL,
  title TEXT NOT NULL,
  objective TEXT NOT NULL,
  checks TEXT NOT NULL,
  status TEXT NOT NULL,
  attempts INTEGER NOT NULL DEFAULT 0,
  depth INTEGER NOT NULL DEFAULT 0,
  worker TEXT,
  base_version TEXT,
  version TEXT,
  note TEXT,
  guidance TEXT,
  touches TEXT NOT NULL DEFAULT '[]',
  redone INTEGER NOT NULL DEFAULT 0,
  beside TEXT NOT NULL DEFAULT '[]',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS deps (
  item TEXT NOT NULL,
  on_item TEXT NOT NULL,
  PRIMARY KEY (item, on_item)
);
CREATE TABLE IF NOT EXISTS workers (
  id TEXT PRIMARY KEY,
  item TEXT NOT NULL,
  status TEXT NOT NULL,
  started_at TEXT NOT NULL,
  ended_at TEXT,
  lease_until TEXT NOT NULL,
  summary TEXT,
  task_id TEXT,
  machine TEXT
);
CREATE TABLE IF NOT EXISTS messages (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  at TEXT NOT NULL,
  from_agent TEXT NOT NULL,
  to_agent TEXT NOT NULL,
  kind TEXT NOT NULL,
  body TEXT NOT NULL,
  item TEXT,
  read INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS events (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  at TEXT NOT NULL,
  kind TEXT NOT NULL,
  item TEXT,
  detail TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
";

fn ts(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).map_or_else(|_| Utc::now(), |d| d.with_timezone(&Utc))
}

impl Board {
    /// Opens (or creates) the board of the project whose state is in
    /// `state_dir`.
    pub async fn open(state_dir: &Path) -> Result<Self> {
        let dir = crate::dir(state_dir);
        std::fs::create_dir_all(&dir)?;
        let opts = SqliteConnectOptions::new()
            .filename(dir.join("board.db"))
            .create_if_missing(true);
        let pool = director_core::sqlite::wal_pool(opts, 4).await?;
        sqlx::raw_sql(SCHEMA).execute(&pool).await?;
        // Boards from before these were kept. Two programs may open one at the
        // same time, so what counts is that it is there.
        for (table, column, add) in [
            (
                "workers",
                "machine",
                "ALTER TABLE workers ADD COLUMN machine TEXT",
            ),
            (
                "items",
                "touches",
                "ALTER TABLE items ADD COLUMN touches TEXT NOT NULL DEFAULT '[]'",
            ),
            (
                "items",
                "redone",
                "ALTER TABLE items ADD COLUMN redone INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "items",
                "beside",
                "ALTER TABLE items ADD COLUMN beside TEXT NOT NULL DEFAULT '[]'",
            ),
            ("items", "who", "ALTER TABLE items ADD COLUMN who TEXT"),
            ("workers", "who", "ALTER TABLE workers ADD COLUMN who TEXT"),
        ] {
            let has = || {
                sqlx::query_scalar::<_, i64>(
                    "SELECT COUNT(*) FROM pragma_table_info(?) WHERE name = ?",
                )
                .bind(table)
                .bind(column)
                .fetch_one(&pool)
            };
            if has().await? == 0
                && let Err(e) = sqlx::raw_sql(add).execute(&pool).await
                && has().await? == 0
            {
                return Err(e.into());
            }
        }
        Ok(Self { pool })
    }

    /// Whether the project has a board yet, without creating one.
    pub fn exists(state_dir: &Path) -> bool {
        crate::dir(state_dir).join("board.db").exists()
    }

    async fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(sqlx::query("SELECT value FROM meta WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?
            .map(|r| r.get::<String, _>(0)))
    }

    async fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        sqlx::query("INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
            .bind(key)
            .bind(value)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn settings(&self) -> Result<Settings> {
        Ok(match self.meta("settings").await? {
            Some(s) => serde_json::from_str(&s)?,
            None => Settings::default(),
        })
    }

    pub async fn save_settings(&self, s: &Settings) -> Result<()> {
        s.validate().map_err(OrchestratorError::Invalid)?;
        self.set_meta("settings", &serde_json::to_string(s)?).await
    }

    /// The goal the Orchestrator works toward.
    pub async fn goal(&self) -> Result<Option<String>> {
        self.meta("goal").await
    }

    pub async fn set_goal(&self, goal: &str) -> Result<()> {
        self.set_meta("goal_at", &Utc::now().to_rfc3339()).await?;
        self.set_meta("goal", goal).await
    }

    /// When the goal was given. Work that ended before belongs to earlier
    /// ones.
    pub async fn goal_at(&self) -> Result<Option<DateTime<Utc>>> {
        Ok(self
            .meta("goal_at")
            .await?
            .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
            .map(|t| t.with_timezone(&Utc)))
    }

    /// The last event the Orchestrator has been shown.
    pub async fn cursor(&self) -> Result<i64> {
        Ok(self
            .meta("cursor")
            .await?
            .and_then(|s| s.parse().ok())
            .unwrap_or(0))
    }

    pub async fn set_cursor(&self, seq: i64) -> Result<()> {
        self.set_meta("cursor", &seq.to_string()).await
    }

    /// Whether the Orchestrator has said the goal is done.
    pub async fn finished(&self) -> Result<Option<String>> {
        self.meta("finished").await
    }

    pub async fn set_finished(&self, summary: Option<&str>) -> Result<()> {
        match summary {
            Some(s) => self.set_meta("finished", s).await,
            None => {
                sqlx::query("DELETE FROM meta WHERE key = 'finished'")
                    .execute(&self.pool)
                    .await?;
                Ok(())
            }
        }
    }

    fn item_from(row: &SqliteRow, deps: Vec<String>) -> Result<Item> {
        Ok(Item {
            id: row.get("id"),
            parent: row.get("parent"),
            created_by: row.get("created_by"),
            title: row.get("title"),
            objective: row.get("objective"),
            checks: serde_json::from_str(&row.get::<String, _>("checks"))?,
            depends_on: deps,
            touches: serde_json::from_str(&row.get::<String, _>("touches"))?,
            redone: u32::try_from(row.get::<i64, _>("redone")).unwrap_or(0),
            beside: serde_json::from_str(&row.get::<String, _>("beside"))?,
            status: row.get::<String, _>("status").parse()?,
            attempts: u32::try_from(row.get::<i64, _>("attempts")).unwrap_or(0),
            depth: u32::try_from(row.get::<i64, _>("depth")).unwrap_or(0),
            worker: row.get("worker"),
            base_version: row.get("base_version"),
            version: row.get("version"),
            note: row.get("note"),
            guidance: row.get("guidance"),
            who: row.get("who"),
            created_at: ts(&row.get::<String, _>("created_at")),
            updated_at: ts(&row.get::<String, _>("updated_at")),
        })
    }

    async fn deps_map(&self) -> Result<BTreeMap<String, Vec<String>>> {
        let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for r in sqlx::query("SELECT item, on_item FROM deps ORDER BY on_item")
            .fetch_all(&self.pool)
            .await?
        {
            m.entry(r.get(0)).or_default().push(r.get(1));
        }
        Ok(m)
    }

    /// Every item, in the order they were added.
    pub async fn items(&self) -> Result<Vec<Item>> {
        let mut deps = self.deps_map().await?;
        sqlx::query("SELECT * FROM items ORDER BY n")
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(|r| {
                let id: String = r.get("id");
                Self::item_from(r, deps.remove(&id).unwrap_or_default())
            })
            .collect()
    }

    pub async fn item(&self, id: &str) -> Result<Option<Item>> {
        Ok(self.items().await?.into_iter().find(|i| i.id == id))
    }

    /// Adds a batch of items atomically. Dependencies name existing items
    /// or keys of the batch; a dependency that does not exist, or a cycle
    /// within the batch, refuses the whole batch. Items depend only on
    /// items that exist before them, so the graph stays acyclic.
    pub async fn add_items(
        &self,
        batch: &[NewItem],
        created_by: &str,
        parent: Option<&str>,
        depth: u32,
        max_items: u32,
    ) -> Result<Vec<Item>> {
        if batch.is_empty() {
            return Err(OrchestratorError::Invalid("no work items given".into()));
        }
        let existing = self.items().await?;
        let since = self.goal_at().await?;
        let count = existing.iter().filter(|i| !i.is_earlier(since)).count() + batch.len();
        if count > max_items as usize {
            return Err(OrchestratorError::Invalid(format!(
                "the plan would have {count} work items; the limit is {max_items}"
            )));
        }
        let touches = batch
            .iter()
            .map(|n| crate::claims::clean(&n.touches))
            .collect::<Result<Vec<_>>>()?;
        let mut keys: BTreeMap<String, usize> = BTreeMap::new();
        for (i, n) in batch.iter().enumerate() {
            if n.title.trim().is_empty() || n.objective.trim().is_empty() {
                return Err(OrchestratorError::Invalid(
                    "every work item needs a title and an objective".into(),
                ));
            }
            if let Some(k) = n.key.as_deref().map(str::trim).filter(|k| !k.is_empty())
                && keys.insert(k.to_owned(), i).is_some()
            {
                return Err(OrchestratorError::Invalid(format!(
                    "key `{k}` is used twice"
                )));
            }
        }
        let known: std::collections::BTreeSet<&str> =
            existing.iter().map(|i| i.id.as_str()).collect();
        // Order the batch so each item comes after what it depends on.
        let mut order = Vec::with_capacity(batch.len());
        let mut state = vec![0u8; batch.len()]; // 0 new, 1 visiting, 2 done
        fn visit(
            i: usize,
            batch: &[NewItem],
            keys: &BTreeMap<String, usize>,
            known: &std::collections::BTreeSet<&str>,
            state: &mut [u8],
            order: &mut Vec<usize>,
        ) -> Result<()> {
            match state[i] {
                2 => return Ok(()),
                1 => {
                    return Err(OrchestratorError::Invalid(format!(
                        "the dependencies of `{}` form a cycle",
                        batch[i].title
                    )));
                }
                _ => {}
            }
            state[i] = 1;
            for d in &batch[i].depends_on {
                let d = d.trim();
                if let Some(&j) = keys.get(d) {
                    visit(j, batch, keys, known, state, order)?;
                } else if !known.contains(d) {
                    return Err(OrchestratorError::Invalid(format!(
                        "`{}` depends on `{d}`, which is neither an existing item nor a key of \
                         this plan",
                        batch[i].title
                    )));
                }
            }
            state[i] = 2;
            order.push(i);
            Ok(())
        }
        for i in 0..batch.len() {
            visit(i, batch, &keys, &known, &mut state, &mut order)?;
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let mut ids: BTreeMap<usize, String> = BTreeMap::new();
        let now = Utc::now().to_rfc3339();
        for &i in &order {
            let n = &batch[i];
            let row = sqlx::query(
                "INSERT INTO items (id, parent, created_by, title, objective, checks, status, \
                 depth, touches, who, created_at, updated_at) \
                 VALUES ('', ?, ?, ?, ?, ?, 'pending', ?, ?, ?, ?, ?) \
                 RETURNING n",
            )
            .bind(parent)
            .bind(created_by)
            .bind(n.title.trim())
            .bind(n.objective.trim())
            .bind(serde_json::to_string(&n.checks)?)
            .bind(i64::from(depth))
            .bind(serde_json::to_string(&touches[i])?)
            .bind(n.who.as_deref().map(str::trim).filter(|w| !w.is_empty()))
            .bind(&now)
            .bind(&now)
            .fetch_all(&mut *tx)
            .await?
            .pop()
            .ok_or(sqlx::Error::RowNotFound)?;
            let id = format!("t{}", row.get::<i64, _>(0));
            sqlx::query("UPDATE items SET id = ? WHERE n = ?")
                .bind(&id)
                .bind(row.get::<i64, _>(0))
                .execute(&mut *tx)
                .await?;
            for d in &n.depends_on {
                let d = d.trim();
                let on = keys.get(d).map_or_else(|| d.to_owned(), |j| ids[j].clone());
                sqlx::query("INSERT OR IGNORE INTO deps (item, on_item) VALUES (?, ?)")
                    .bind(&id)
                    .bind(on)
                    .execute(&mut *tx)
                    .await?;
            }
            ids.insert(i, id);
        }
        tx.commit().await?;
        let all = self.items().await?;
        let new: Vec<Item> = (0..batch.len())
            .filter_map(|i| all.iter().find(|it| it.id == ids[&i]).cloned())
            .collect();
        for it in &new {
            self.event(
                "task_created",
                Some(&it.id),
                serde_json::json!({"title": it.title, "by": created_by, "depends_on": it.depends_on}),
            )
            .await?;
        }
        Ok(new)
    }

    /// Moves `id` to `to` if it is in one of `from`. Returns whether it
    /// moved: a conditional update, so two supervisors cannot both act on
    /// the same transition.
    pub async fn transition(
        &self,
        id: &str,
        from: &[Status],
        to: Status,
        note: Option<&str>,
    ) -> Result<bool> {
        if from.is_empty() {
            return Ok(false);
        }
        // Only the number of placeholders varies; every value is bound.
        let q = format!(
            "UPDATE items SET status = ?, note = COALESCE(?, note), updated_at = ? \
             WHERE id = ? AND status IN ({})",
            vec!["?"; from.len()].join(",")
        );
        let mut query = sqlx::query(sqlx::AssertSqlSafe(q))
            .bind(to.as_str())
            .bind(note)
            .bind(Utc::now().to_rfc3339())
            .bind(id);
        for s in from {
            query = query.bind(s.as_str());
        }
        let r = query.execute(&self.pool).await?;
        Ok(r.rows_affected() == 1)
    }

    /// Hands a pending item to a new worker: at most once (spec §52,
    /// duplicate-dispatch prevention). Returns the worker's id when this
    /// call got the item.
    pub async fn claim(
        &self,
        id: &str,
        base_version: &str,
        lease: chrono::Duration,
    ) -> Result<Option<String>> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let now = Utc::now();
        let r = sqlx::query(
            "UPDATE items SET status = 'running', attempts = attempts + 1, base_version = ?, \
             updated_at = ? WHERE id = ? AND status = 'pending' RETURNING attempts",
        )
        .bind(base_version)
        .bind(now.to_rfc3339())
        .bind(id)
        .fetch_all(&mut *tx)
        .await?
        .pop();
        let Some(r) = r else {
            return Ok(None);
        };
        let worker = format!("{id}-w{}", r.get::<i64, _>(0));
        sqlx::query("UPDATE items SET worker = ? WHERE id = ?")
            .bind(&worker)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO workers (id, item, status, started_at, lease_until) \
             VALUES (?, ?, 'running', ?, ?)",
        )
        .bind(&worker)
        .bind(id)
        .bind(now.to_rfc3339())
        .bind((now + lease).to_rfc3339())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(worker))
    }

    /// Records which machine a worker runs on; `None` is this computer.
    pub async fn place_worker(&self, worker: &str, machine: Option<&str>) -> Result<()> {
        sqlx::query("UPDATE workers SET machine = ? WHERE id = ?")
            .bind(machine)
            .bind(worker)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Records which model or agent a worker is.
    pub async fn worker_is(&self, worker: &str, who: Option<&str>) -> Result<()> {
        sqlx::query("UPDATE workers SET who = ? WHERE id = ?")
            .bind(who)
            .bind(worker)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Says who does an item from its next attempt on.
    pub async fn assign(&self, id: &str, who: &str) -> Result<()> {
        sqlx::query("UPDATE items SET who = ?, updated_at = ? WHERE id = ?")
            .bind(who)
            .bind(Utc::now().to_rfc3339())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Records how a worker ended.
    pub async fn end_worker(
        &self,
        worker: &str,
        status: &str,
        summary: &str,
        task_id: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE workers SET status = ?, summary = ?, task_id = COALESCE(?, task_id), \
             ended_at = ? WHERE id = ? AND status = 'running'",
        )
        .bind(status)
        .bind(summary)
        .bind(task_id)
        .bind(Utc::now().to_rfc3339())
        .bind(worker)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn workers(&self) -> Result<Vec<WorkerRow>> {
        Ok(sqlx::query("SELECT * FROM workers ORDER BY started_at, id")
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(|r| WorkerRow {
                id: r.get("id"),
                item: r.get("item"),
                status: r.get("status"),
                started_at: ts(&r.get::<String, _>("started_at")),
                ended_at: r.get::<Option<String>, _>("ended_at").map(|s| ts(&s)),
                lease_until: ts(&r.get::<String, _>("lease_until")),
                summary: r.get("summary"),
                task_id: r.get("task_id"),
                machine: r.get("machine"),
                who: r.get("who"),
            })
            .collect())
    }

    /// Sets fields of an item that are not its status.
    pub async fn update(
        &self,
        id: &str,
        guidance: Option<Option<&str>>,
        version: Option<&str>,
    ) -> Result<()> {
        if let Some(g) = guidance {
            sqlx::query("UPDATE items SET guidance = ?, updated_at = ? WHERE id = ?")
                .bind(g)
                .bind(Utc::now().to_rfc3339())
                .bind(id)
                .execute(&self.pool)
                .await?;
        }
        if let Some(v) = version {
            sqlx::query("UPDATE items SET version = ?, updated_at = ? WHERE id = ?")
                .bind(v)
                .bind(Utc::now().to_rfc3339())
                .bind(id)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    /// Gives an ended item another attempt; `extra` attempts are added to
    /// what it may still use, up to `cap` attempts in all.
    pub async fn retry(&self, id: &str, guidance: Option<&str>, cap: u32) -> Result<bool> {
        let Some(it) = self.item(id).await? else {
            return Err(OrchestratorError::Invalid(format!("no work item `{id}`")));
        };
        if it.attempts.saturating_sub(it.redone) >= cap {
            return Err(OrchestratorError::Invalid(format!(
                "`{id}` has had {} attempts; the limit is {cap}",
                it.attempts
            )));
        }
        let moved = self
            .transition(
                id,
                &[
                    Status::Failed,
                    Status::Conflict,
                    Status::Rejected,
                    Status::Cancelled,
                    Status::Blocked,
                ],
                Status::Pending,
                None,
            )
            .await?;
        if moved {
            self.update(id, Some(guidance), None).await?;
            self.unblock_after(id).await?;
        }
        Ok(moved)
    }

    /// What was blocked because `id` did not make it waits for it again.
    /// Work that is blocked by something else too is blocked once more by
    /// [`Self::block_dependents`].
    pub async fn unblock_after(&self, id: &str) -> Result<()> {
        let items = self.items().await?;
        let mut after = vec![id.to_owned()];
        let mut n = 0;
        while let Some(at) = after.get(n).cloned() {
            n += 1;
            for i in &items {
                if i.status == Status::Blocked
                    && i.depends_on.contains(&at)
                    && !after.contains(&i.id)
                {
                    self.transition(&i.id, &[Status::Blocked], Status::Pending, None)
                        .await?;
                    after.push(i.id.clone());
                }
            }
        }
        Ok(())
    }

    /// Puts an item whose work met other work back in line, to be done
    /// again from the project as it is now. Returns whether it moved.
    pub async fn redo(
        &self,
        id: &str,
        guidance: &str,
        note: &str,
        touches: &[String],
        beside: &[String],
    ) -> Result<bool> {
        let r = sqlx::query(
            "UPDATE items SET status = 'pending', redone = redone + 1, guidance = ?, note = ?, \
             touches = ?, beside = ?, updated_at = ? \
             WHERE id = ? AND status IN ('running', 'approved')",
        )
        .bind(guidance)
        .bind(note)
        .bind(serde_json::to_string(touches)?)
        .bind(serde_json::to_string(beside)?)
        .bind(Utc::now().to_rfc3339())
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected() == 1)
    }

    /// Pending items whose dependencies are all integrated, oldest first.
    pub async fn ready(&self) -> Result<Vec<Item>> {
        let items = self.items().await?;
        let status: BTreeMap<&str, Status> =
            items.iter().map(|i| (i.id.as_str(), i.status)).collect();
        Ok(items
            .iter()
            .filter(|i| {
                i.status == Status::Pending
                    && i.depends_on
                        .iter()
                        .all(|d| status.get(d.as_str()) == Some(&Status::Integrated))
            })
            .cloned()
            .collect())
    }

    /// Blocks pending items with a dependency that can no longer be
    /// integrated, transitively. Returns the items blocked.
    pub async fn block_dependents(&self) -> Result<Vec<String>> {
        let mut blocked = Vec::new();
        loop {
            let items = self.items().await?;
            let status: BTreeMap<&str, Status> =
                items.iter().map(|i| (i.id.as_str(), i.status)).collect();
            let mut changed = false;
            for i in items.iter().filter(|i| i.status == Status::Pending) {
                if let Some(dead) = i
                    .depends_on
                    .iter()
                    .find(|d| status.get(d.as_str()).is_none_or(|s| s.is_dead()))
                {
                    let note = format!("its dependency {dead} will not be integrated");
                    if self
                        .transition(&i.id, &[Status::Pending], Status::Blocked, Some(&note))
                        .await?
                    {
                        self.event(
                            "dependency_changed",
                            Some(&i.id),
                            serde_json::json!({"blocked_by": dead}),
                        )
                        .await?;
                        blocked.push(i.id.clone());
                        changed = true;
                    }
                }
            }
            if !changed {
                return Ok(blocked);
            }
        }
    }

    /// Appends an event; returns its sequence number.
    pub async fn event(&self, kind: &str, item: Option<&str>, detail: Value) -> Result<i64> {
        let r = sqlx::query(
            "INSERT INTO events (at, kind, item, detail) VALUES (?, ?, ?, ?) RETURNING seq",
        )
        .bind(Utc::now().to_rfc3339())
        .bind(kind)
        .bind(item)
        .bind(detail.to_string())
        .fetch_all(&self.pool)
        .await?
        .pop()
        .ok_or(sqlx::Error::RowNotFound)?;
        Ok(r.get(0))
    }

    /// Events after `seq`, oldest first, at most `limit`.
    pub async fn events_since(&self, seq: i64, limit: u32) -> Result<Vec<Event>> {
        Ok(
            sqlx::query("SELECT * FROM events WHERE seq > ? ORDER BY seq LIMIT ?")
                .bind(seq)
                .bind(i64::from(limit))
                .fetch_all(&self.pool)
                .await?
                .iter()
                .map(|r| Event {
                    seq: r.get("seq"),
                    at: ts(&r.get::<String, _>("at")),
                    kind: r.get("kind"),
                    item: r.get("item"),
                    detail: serde_json::from_str(&r.get::<String, _>("detail"))
                        .unwrap_or(Value::Null),
                })
                .collect(),
        )
    }

    /// The latest `limit` events, oldest first.
    pub async fn recent_events(&self, limit: u32) -> Result<Vec<Event>> {
        let last: i64 = sqlx::query("SELECT COALESCE(MAX(seq), 0) FROM events")
            .fetch_one(&self.pool)
            .await?
            .get(0);
        self.events_since((last - i64::from(limit)).max(0), limit)
            .await
    }

    /// Sends a message; returns its id.
    pub async fn send(
        &self,
        from: &str,
        to: &str,
        kind: &str,
        body: &str,
        item: Option<&str>,
    ) -> Result<i64> {
        let r = sqlx::query(
            "INSERT INTO messages (at, from_agent, to_agent, kind, body, item) \
             VALUES (?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(Utc::now().to_rfc3339())
        .bind(from)
        .bind(to)
        .bind(kind)
        .bind(body)
        .bind(item)
        .fetch_all(&self.pool)
        .await?
        .pop()
        .ok_or(sqlx::Error::RowNotFound)?;
        Ok(r.get(0))
    }

    fn message_from(r: &SqliteRow) -> Message {
        Message {
            id: r.get("id"),
            at: ts(&r.get::<String, _>("at")),
            from: r.get("from_agent"),
            to: r.get("to_agent"),
            kind: r.get("kind"),
            body: r.get("body"),
            item: r.get("item"),
            read: r.get::<i64, _>("read") != 0,
        }
    }

    /// Unread messages to `to`, oldest first, now marked read.
    pub async fn take_inbox(&self, to: &str) -> Result<Vec<Message>> {
        // The write lock from the start. SQLite does not wait for it once a
        // transaction has read: it fails at once while another writes.
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let rows =
            sqlx::query("SELECT * FROM messages WHERE to_agent = ? AND read = 0 ORDER BY id")
                .bind(to)
                .fetch_all(&mut *tx)
                .await?;
        sqlx::query("UPDATE messages SET read = 1 WHERE to_agent = ? AND read = 0")
            .bind(to)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(rows.iter().map(Self::message_from).collect())
    }

    /// Messages that were taken and then not used are unread again.
    pub async fn put_back(&self, messages: &[Message]) -> Result<()> {
        for m in messages {
            sqlx::query("UPDATE messages SET read = 0 WHERE id = ?")
                .bind(m.id)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    /// Whether `to` has unread messages.
    pub async fn has_unread(&self, to: &str) -> Result<bool> {
        let n: i64 = sqlx::query("SELECT COUNT(*) FROM messages WHERE to_agent = ? AND read = 0")
            .bind(to)
            .fetch_one(&self.pool)
            .await?
            .get(0);
        Ok(n > 0)
    }

    /// How many messages `from` has sent.
    pub async fn sent_by(&self, from: &str) -> Result<u32> {
        let n: i64 = sqlx::query("SELECT COUNT(*) FROM messages WHERE from_agent = ?")
            .bind(from)
            .fetch_one(&self.pool)
            .await?
            .get(0);
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// The latest `limit` messages, oldest first.
    pub async fn messages(&self, limit: u32) -> Result<Vec<Message>> {
        let mut v: Vec<Message> = sqlx::query("SELECT * FROM messages ORDER BY id DESC LIMIT ?")
            .bind(i64::from(limit))
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(Self::message_from)
            .collect();
        v.reverse();
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(key: &str, deps: &[&str]) -> NewItem {
        NewItem {
            key: Some(key.into()),
            title: key.into(),
            objective: format!("do {key}"),
            checks: vec![],
            depends_on: deps.iter().map(|d| (*d).to_owned()).collect(),
            touches: vec![],
            who: None,
        }
    }

    #[tokio::test]
    async fn a_board_from_before_machines_opens() {
        let d = tempfile::tempdir().expect("test");
        let b = Board::open(d.path()).await.expect("test");
        sqlx::raw_sql("ALTER TABLE workers DROP COLUMN machine")
            .execute(&b.pool)
            .await
            .expect("old");
        drop(b);
        let b = Board::open(d.path()).await.expect("opens");
        b.add_items(&[item("a", &[])], "user", None, 0, 10)
            .await
            .expect("item");
        let w = b
            .claim("t1", "v", chrono::Duration::minutes(1))
            .await
            .expect("claim")
            .expect("worker");
        b.place_worker(&w, Some("box")).await.expect("place");
        let row = b.workers().await.expect("workers").remove(0);
        assert_eq!(row.machine.as_deref(), Some("box"));
    }

    /// Workers and the Orchestrator read and write the board at once, each
    /// through its own connections.
    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn many_agents_use_the_inbox_at_once() {
        let d = tempfile::tempdir().expect("test");
        let mut all = Vec::new();
        for w in 0..8 {
            let b = Board::open(d.path()).await.expect("test");
            all.push(tokio::spawn(async move {
                let mut got = 0;
                for i in 0..40 {
                    b.send("me", "everyone", "note", &format!("{w}-{i}"), None)
                        .await
                        .expect("send");
                    got += b.take_inbox("everyone").await.expect("take").len();
                }
                got
            }));
        }
        let mut got = 0;
        for t in all {
            got += t.await.expect("agent");
        }
        let b = Board::open(d.path()).await.expect("test");
        got += b.take_inbox("everyone").await.expect("take").len();
        assert_eq!(got, 8 * 40, "each message is taken once");
    }

    #[tokio::test]
    async fn plans_dispatch_once_and_block_dependents() {
        let d = tempfile::tempdir().expect("test");
        let b = Board::open(d.path()).await.expect("test");
        // A cycle refuses the whole batch.
        let err = b
            .add_items(
                &[item("a", &["b"]), item("b", &["a"])],
                "orchestrator",
                None,
                0,
                10,
            )
            .await
            .expect_err("should fail");
        assert!(err.to_string().contains("cycle"), "{err}");
        // So does a dependency on nothing.
        assert!(
            b.add_items(&[item("a", &["t99"])], "orchestrator", None, 0, 10)
                .await
                .is_err()
        );
        assert!(b.items().await.expect("test").is_empty());
        // Keys resolve to ids, whatever order the batch is in.
        let added = b
            .add_items(
                &[item("c", &["b"]), item("a", &[]), item("b", &["a"])],
                "orchestrator",
                None,
                0,
                10,
            )
            .await
            .expect("test");
        let id = |k: &str| {
            added
                .iter()
                .find(|i| i.title == k)
                .expect("test")
                .id
                .clone()
        };
        assert_eq!(
            b.item(&id("b"))
                .await
                .expect("test")
                .expect("test")
                .depends_on,
            vec![id("a")]
        );
        let ready: Vec<String> = b
            .ready()
            .await
            .expect("test")
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(ready, vec![id("a")]);
        // The limit counts what exists.
        assert!(
            b.add_items(&[item("x", &[])], "orchestrator", None, 0, 3)
                .await
                .is_err()
        );
        // A second claim of the same item gets nothing.
        let w = b
            .claim(&id("a"), "v1", chrono::Duration::minutes(5))
            .await
            .expect("test");
        assert_eq!(w.as_deref(), Some(format!("{}-w1", id("a")).as_str()));
        assert!(
            b.claim(&id("a"), "v1", chrono::Duration::minutes(5))
                .await
                .expect("test")
                .is_none()
        );
        // A failed dependency blocks what waits on it, transitively.
        assert!(
            b.transition(
                &id("a"),
                &[Status::Running],
                Status::Failed,
                Some("checks failed")
            )
            .await
            .expect("test")
        );
        let mut blocked = b.block_dependents().await.expect("test");
        blocked.sort();
        let mut want = vec![id("b"), id("c")];
        want.sort();
        assert_eq!(blocked, want);
        // A retry within the cap returns it to the queue.
        assert!(
            b.retry(&id("a"), Some("try smaller steps"), 3)
                .await
                .expect("test")
        );
        assert_eq!(
            b.item(&id("a"))
                .await
                .expect("test")
                .expect("test")
                .guidance
                .as_deref(),
            Some("try smaller steps")
        );
        assert!(b.retry(&id("a"), None, 1).await.is_err());
    }

    #[tokio::test]
    async fn messages_are_delivered_once() {
        let d = tempfile::tempdir().expect("test");
        let b = Board::open(d.path()).await.expect("test");
        b.send("t1", "orchestrator", "question", "which API?", Some("t1"))
            .await
            .expect("test");
        assert!(b.has_unread("orchestrator").await.expect("test"));
        assert_eq!(b.take_inbox("orchestrator").await.expect("test").len(), 1);
        assert!(b.take_inbox("orchestrator").await.expect("test").is_empty());
        assert_eq!(b.sent_by("t1").await.expect("test"), 1);
    }
}
