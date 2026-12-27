//! The candidate archive (spec §49): baselines, every candidate with its
//! lineage and measurements, cycles and what they taught, positive and
//! negative. Nothing is deleted: a rejected candidate is knowledge too.

use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::Row;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqliteRow};

use crate::RsiError;
use crate::evaluate::Measurement;
use crate::verdict::Verdict;

type Result<T> = std::result::Result<T, RsiError>;

const SCHEMA: &str = r"
CREATE TABLE IF NOT EXISTS baselines (
    id TEXT PRIMARY KEY,
    at TEXT NOT NULL,
    version TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    measurements TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS cycles (
    id TEXT PRIMARY KEY,
    started_at TEXT NOT NULL,
    ended_at TEXT,
    objective TEXT NOT NULL,
    mode TEXT NOT NULL,
    baseline TEXT NOT NULL,
    stop TEXT,
    spent TEXT,
    strategy TEXT
);
CREATE TABLE IF NOT EXISTS candidates (
    id TEXT PRIMARY KEY,
    cycle TEXT NOT NULL,
    generation INTEGER NOT NULL,
    parent TEXT,
    kind TEXT NOT NULL,
    hypothesis TEXT NOT NULL,
    base_version TEXT NOT NULL,
    version TEXT,
    status TEXT NOT NULL,
    changed TEXT NOT NULL DEFAULT '[]',
    measurements TEXT NOT NULL DEFAULT '[]',
    fingerprint TEXT,
    verdict TEXT,
    usage TEXT,
    started_at TEXT NOT NULL,
    ended_at TEXT
);
CREATE TABLE IF NOT EXISTS knowledge (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at TEXT NOT NULL,
    candidate TEXT,
    positive INTEGER NOT NULL,
    statement TEXT NOT NULL
);
";

/// What a candidate improves (spec §49 tells these apart).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The project itself.
    Project,
    /// A skill's instructions.
    Skill,
    /// How work is run: an execution profile.
    Profile,
    /// RSI's own way of finding improvements: meta-level.
    Strategy,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Skill => "skill",
            Self::Profile => "profile",
            Self::Strategy => "strategy",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "skill" => Self::Skill,
            "profile" => Self::Profile,
            "strategy" => Self::Strategy,
            _ => Self::Project,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Baseline {
    pub id: String,
    pub at: DateTime<Utc>,
    pub version: String,
    pub fingerprint: String,
    pub measurements: Vec<Measurement>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub id: String,
    pub cycle: String,
    pub generation: u32,
    /// The preserved candidate it was built on; the baseline when `None`.
    pub parent: Option<String>,
    pub kind: Kind,
    pub hypothesis: String,
    pub base_version: String,
    pub version: Option<String>,
    /// `running`, `preserved`, `rejected`, `escalated`, `failed`,
    /// `interrupted` (not judged), `recommended` (sent for promotion) or `promoted`.
    pub status: String,
    pub changed: Vec<String>,
    pub measurements: Vec<Measurement>,
    pub fingerprint: Option<String>,
    pub verdict: Option<Verdict>,
    pub usage: Option<Value>,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Cycle {
    pub id: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub objective: String,
    /// `independent` or `orchestrated` (spec §50).
    pub mode: String,
    pub baseline: String,
    pub stop: Option<String>,
    pub spent: Option<Value>,
    /// The strategy it ran with.
    pub strategy: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Lesson {
    pub at: DateTime<Utc>,
    pub candidate: Option<String>,
    pub positive: bool,
    pub statement: String,
}

#[derive(Clone, Debug)]
pub struct Archive {
    pub(crate) pool: SqlitePool,
}

pub(crate) fn ts(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).map_or_else(|_| Utc::now(), |t| t.with_timezone(&Utc))
}

pub(crate) fn id(prefix: &str) -> Result<String> {
    let mut b = [0u8; 6];
    getrandom::fill(&mut b).map_err(|e| RsiError::Other(e.to_string()))?;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "{prefix}-{}-{hex}",
        Utc::now().format("%Y%m%d%H%M%S")
    ))
}

fn json<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

impl Archive {
    pub async fn open(state_dir: &Path) -> Result<Self> {
        let dir = crate::config::dir(state_dir);
        std::fs::create_dir_all(&dir)?;
        let opts = SqliteConnectOptions::new()
            .filename(dir.join("archive.db"))
            .create_if_missing(true);
        let pool = octopus_core::sqlite::wal_pool(opts, 2).await?;
        sqlx::raw_sql(SCHEMA).execute(&pool).await?;
        sqlx::raw_sql(crate::persist::SCHEMA).execute(&pool).await?;
        // Archives from before strategies; the column exists otherwise.
        let _ = sqlx::query("ALTER TABLE cycles ADD COLUMN strategy TEXT")
            .execute(&pool)
            .await;
        Ok(Self { pool })
    }

    pub async fn close(self) {
        self.pool.close().await;
    }

    pub async fn add_baseline(
        &self,
        version: &str,
        fingerprint: &str,
        measurements: &[Measurement],
    ) -> Result<Baseline> {
        let b = Baseline {
            id: id("b")?,
            at: Utc::now(),
            version: version.into(),
            fingerprint: fingerprint.into(),
            measurements: measurements.to_vec(),
        };
        sqlx::query("INSERT INTO baselines (id, at, version, fingerprint, measurements) VALUES (?, ?, ?, ?, ?)")
            .bind(&b.id)
            .bind(b.at.to_rfc3339())
            .bind(&b.version)
            .bind(&b.fingerprint)
            .bind(json(&b.measurements))
            .execute(&self.pool)
            .await?;
        Ok(b)
    }

    fn baseline_from(r: &SqliteRow) -> Baseline {
        Baseline {
            id: r.get("id"),
            at: ts(&r.get::<String, _>("at")),
            version: r.get("version"),
            fingerprint: r.get("fingerprint"),
            measurements: serde_json::from_str(&r.get::<String, _>("measurements"))
                .unwrap_or_default(),
        }
    }

    pub async fn baseline(&self, id: &str) -> Result<Option<Baseline>> {
        let r = sqlx::query("SELECT * FROM baselines WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(r.as_ref().map(Self::baseline_from))
    }

    pub async fn latest_baseline(&self) -> Result<Option<Baseline>> {
        let r = sqlx::query("SELECT * FROM baselines ORDER BY at DESC, rowid DESC LIMIT 1")
            .fetch_optional(&self.pool)
            .await?;
        Ok(r.as_ref().map(Self::baseline_from))
    }

    pub async fn start_cycle(
        &self,
        objective: &str,
        mode: &str,
        baseline: &str,
        strategy: Option<&str>,
    ) -> Result<String> {
        let c = id("c")?;
        sqlx::query(
            "INSERT INTO cycles (id, started_at, objective, mode, baseline, strategy) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&c)
        .bind(Utc::now().to_rfc3339())
        .bind(objective)
        .bind(mode)
        .bind(baseline)
        .bind(strategy)
        .execute(&self.pool)
        .await?;
        Ok(c)
    }

    pub async fn end_cycle(&self, cycle: &str, stop: &str, spent: &impl Serialize) -> Result<()> {
        sqlx::query("UPDATE cycles SET ended_at = ?, stop = ?, spent = ? WHERE id = ?")
            .bind(Utc::now().to_rfc3339())
            .bind(stop)
            .bind(json(spent))
            .bind(cycle)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Before a cycle starts. One that never ended and started longer ago
    /// than `stale` was interrupted (a crash, a closed laptop): it is closed
    /// as such and its running candidates failed, so the archive and the
    /// lessons stay true. One that started more recently is still running
    /// and is returned: two cycles never run at once.
    pub async fn recover(&self, stale: chrono::Duration) -> Result<Option<Cycle>> {
        let now = Utc::now();
        let open: Vec<Cycle> = self
            .cycles()
            .await?
            .into_iter()
            .filter(|c| c.ended_at.is_none())
            .collect();
        for c in &open {
            if now - c.started_at < stale {
                return Ok(Some(c.clone()));
            }
        }
        for c in &open {
            self.interrupted(&c.id).await?;
        }
        Ok(None)
    }

    /// Closes a cycle that was cut off, unless it ended. What it was trying
    /// was not judged, so it may be tried again.
    pub(crate) async fn interrupted(&self, cycle: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let r = sqlx::query(
            "UPDATE cycles SET ended_at = ?, stop = 'interrupted' WHERE id = ? AND ended_at IS NULL",
        )
        .bind(&now)
        .bind(cycle)
        .execute(&self.pool)
        .await?;
        if r.rows_affected() == 0 {
            return Ok(());
        }
        sqlx::query(
            "UPDATE candidates SET status = 'interrupted', ended_at = ?, \
             verdict = '{\"verdict\":\"reject\",\"reason\":\"interrupted\"}' \
             WHERE cycle = ? AND status = 'running'",
        )
        .bind(&now)
        .bind(cycle)
        .execute(&self.pool)
        .await?;
        self.learn(
            None,
            false,
            &format!("Cycle {cycle} was interrupted before it ended"),
        )
        .await
    }

    /// One experiment was cut off before it could be judged.
    pub(crate) async fn cut_off(&self, candidate: &str) -> Result<()> {
        let v = Verdict::Reject {
            reason: "interrupted".into(),
        };
        sqlx::query(
            "UPDATE candidates SET status = 'interrupted', verdict = ?, ended_at = ? WHERE id = ?",
        )
        .bind(json(&v))
        .bind(Utc::now().to_rfc3339())
        .bind(candidate)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The last candidates and how each ended, for the strategist.
    pub(crate) async fn tried(&self, last: usize) -> Result<String> {
        let all = self.candidates(None).await?;
        let line = |c: &Candidate| {
            let title = c.hypothesis.lines().next().unwrap_or("");
            format!("- {title} [{}]", c.status)
        };
        let lines: Vec<_> = all.iter().rev().take(last).map(line).collect();
        Ok(lines.join("\n"))
    }

    /// The last lessons, for the strategist.
    pub(crate) async fn lessons(&self, last: u32) -> Result<String> {
        let line = |l: &Lesson| {
            let sign = if l.positive { "" } else { "(negative) " };
            format!("- {sign}{}", l.statement)
        };
        let all = self.knowledge(last).await?;
        Ok(all.iter().map(line).collect::<Vec<_>>().join("\n"))
    }

    pub async fn cycles(&self) -> Result<Vec<Cycle>> {
        let rows = sqlx::query("SELECT * FROM cycles ORDER BY started_at DESC")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .iter()
            .map(|r| Cycle {
                id: r.get("id"),
                started_at: ts(&r.get::<String, _>("started_at")),
                ended_at: r.get::<Option<String>, _>("ended_at").as_deref().map(ts),
                objective: r.get("objective"),
                mode: r.get("mode"),
                baseline: r.get("baseline"),
                stop: r.get("stop"),
                spent: r
                    .get::<Option<String>, _>("spent")
                    .and_then(|s| serde_json::from_str(&s).ok()),
                strategy: r.get("strategy"),
            })
            .collect())
    }

    /// Records a strategy a cycle proposed; it is not run.
    pub async fn propose_strategy(
        &self,
        cycle: &str,
        generation: u32,
        hypothesis: &str,
        base_version: &str,
    ) -> Result<String> {
        let c = id("k")?;
        sqlx::query(
            "INSERT INTO candidates (id, cycle, generation, kind, hypothesis, base_version, status, started_at) \
             VALUES (?, ?, ?, 'strategy', ?, ?, 'proposed', ?)",
        )
        .bind(&c)
        .bind(cycle)
        .bind(i64::from(generation))
        .bind(hypothesis)
        .bind(base_version)
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(c)
    }

    /// A strategy's status: `proposed`, `on trial`, `accepted`, `rolled
    /// back` or `replaced`.
    pub async fn mark(&self, strategy: &str, status: &str) -> Result<bool> {
        let r = sqlx::query("UPDATE candidates SET status = ? WHERE id = ? AND kind = 'strategy'")
            .bind(status)
            .bind(strategy)
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected() == 1)
    }

    /// How the latest `last` finished cycles run with a strategy (none: no
    /// strategy) did: project candidates tried and kept, and their gain.
    pub async fn record(&self, strategy: Option<&str>, last: u32) -> Result<crate::evolve::Record> {
        let cycles: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM cycles WHERE ended_at IS NOT NULL AND strategy IS ? \
             ORDER BY started_at DESC LIMIT ?",
        )
        .bind(strategy)
        .bind(i64::from(last))
        .fetch_all(&self.pool)
        .await?;
        let mut rec = crate::evolve::Record {
            cycles: u32::try_from(cycles.len()).unwrap_or(u32::MAX),
            ..Default::default()
        };
        for c in &cycles {
            for k in self.candidates(Some(c)).await? {
                if k.kind != Kind::Project || k.status == "running" {
                    continue;
                }
                rec.tried += 1;
                if matches!(k.status.as_str(), "preserved" | "recommended" | "promoted") {
                    rec.kept += 1;
                    if let Some(Verdict::Preserve { gain, .. }) = k.verdict {
                        rec.gain += gain;
                    }
                }
            }
        }
        Ok(rec)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn add_candidate(
        &self,
        cycle: &str,
        generation: u32,
        parent: Option<&str>,
        kind: Kind,
        hypothesis: &str,
        base_version: &str,
    ) -> Result<String> {
        let c = id("k")?;
        sqlx::query(
            "INSERT INTO candidates (id, cycle, generation, parent, kind, hypothesis, base_version, status, started_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, 'running', ?)",
        )
        .bind(&c)
        .bind(cycle)
        .bind(i64::from(generation))
        .bind(parent)
        .bind(kind.as_str())
        .bind(hypothesis)
        .bind(base_version)
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(c)
    }

    /// Records how a candidate was judged. Its status is the verdict's.
    #[allow(clippy::too_many_arguments)]
    pub async fn judged(
        &self,
        candidate: &str,
        version: &str,
        changed: &[String],
        fingerprint: &str,
        measurements: &[Measurement],
        verdict: &Verdict,
        usage: &impl Serialize,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE candidates SET version = ?, changed = ?, fingerprint = ?, measurements = ?, \
             verdict = ?, usage = ?, status = ?, ended_at = ? WHERE id = ?",
        )
        .bind(version)
        .bind(json(&changed))
        .bind(fingerprint)
        .bind(json(&measurements))
        .bind(json(verdict))
        .bind(json(usage))
        .bind(verdict.name())
        .bind(Utc::now().to_rfc3339())
        .bind(candidate)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// A candidate that produced nothing to judge.
    pub async fn failed(&self, candidate: &str, why: &str, usage: &impl Serialize) -> Result<()> {
        let v = Verdict::Reject { reason: why.into() };
        sqlx::query("UPDATE candidates SET status = 'failed', verdict = ?, usage = ?, ended_at = ? WHERE id = ?")
            .bind(json(&v))
            .bind(json(usage))
            .bind(Utc::now().to_rfc3339())
            .bind(candidate)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// `recommended` or `promoted`; only a preserved or escalated candidate
    /// moves on.
    pub async fn set_status(&self, candidate: &str, status: &str) -> Result<bool> {
        let r = sqlx::query(
            "UPDATE candidates SET status = ? WHERE id = ? \
             AND status IN ('preserved', 'escalated', 'recommended')",
        )
        .bind(status)
        .bind(candidate)
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected() == 1)
    }

    fn candidate_from(r: &SqliteRow) -> Candidate {
        fn parse<T: serde::de::DeserializeOwned>(r: &SqliteRow, col: &str) -> Option<T> {
            r.get::<Option<String>, _>(col)
                .and_then(|s| serde_json::from_str(&s).ok())
        }
        Candidate {
            id: r.get("id"),
            cycle: r.get("cycle"),
            generation: u32::try_from(r.get::<i64, _>("generation")).unwrap_or(0),
            parent: r.get("parent"),
            kind: Kind::parse(&r.get::<String, _>("kind")),
            hypothesis: r.get("hypothesis"),
            base_version: r.get("base_version"),
            version: r.get("version"),
            status: r.get("status"),
            changed: parse(r, "changed").unwrap_or_default(),
            measurements: parse(r, "measurements").unwrap_or_default(),
            fingerprint: r.get("fingerprint"),
            verdict: parse(r, "verdict"),
            usage: parse(r, "usage"),
            started_at: ts(&r.get::<String, _>("started_at")),
            ended_at: r.get::<Option<String>, _>("ended_at").as_deref().map(ts),
        }
    }

    pub async fn candidate(&self, id: &str) -> Result<Option<Candidate>> {
        let r = sqlx::query("SELECT * FROM candidates WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(r.as_ref().map(Self::candidate_from))
    }

    /// A cycle's candidates, or every one, oldest first.
    pub async fn candidates(&self, cycle: Option<&str>) -> Result<Vec<Candidate>> {
        let rows = match cycle {
            Some(c) => {
                sqlx::query("SELECT * FROM candidates WHERE cycle = ? ORDER BY started_at, rowid")
                    .bind(c)
                    .fetch_all(&self.pool)
                    .await?
            }
            None => {
                sqlx::query("SELECT * FROM candidates ORDER BY started_at, rowid")
                    .fetch_all(&self.pool)
                    .await?
            }
        };
        Ok(rows.iter().map(Self::candidate_from).collect())
    }

    /// The candidate and every one it was built on, the first first.
    pub async fn lineage(&self, id: &str) -> Result<Vec<Candidate>> {
        let mut out = Vec::new();
        let mut next = Some(id.to_owned());
        while let Some(i) = next {
            // A loop cannot be made through the API; a hand-edited one
            // still ends.
            if out.len() > 1000 || out.iter().any(|c: &Candidate| c.id == i) {
                break;
            }
            let Some(c) = self.candidate(&i).await? else {
                break;
            };
            next = c.parent.clone();
            out.push(c);
        }
        out.reverse();
        Ok(out)
    }

    pub async fn learn(
        &self,
        candidate: Option<&str>,
        positive: bool,
        statement: &str,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO knowledge (at, candidate, positive, statement) VALUES (?, ?, ?, ?)",
        )
        .bind(Utc::now().to_rfc3339())
        .bind(candidate)
        .bind(i64::from(positive))
        .bind(statement)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// What was learned, the latest first.
    pub async fn knowledge(&self, limit: u32) -> Result<Vec<Lesson>> {
        let rows = sqlx::query("SELECT * FROM knowledge ORDER BY id DESC LIMIT ?")
            .bind(i64::from(limit))
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .iter()
            .map(|r| Lesson {
                at: ts(&r.get::<String, _>("at")),
                candidate: r.get("candidate"),
                positive: r.get::<i64, _>("positive") != 0,
                statement: r.get("statement"),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn candidates_keep_their_lineage_and_lessons_both_ways() {
        let t = tempfile::tempdir().expect("tmp");
        let a = Archive::open(t.path()).await.expect("open");
        let b = a.add_baseline("v0", "f", &[]).await.expect("baseline");
        assert_eq!(
            a.latest_baseline().await.expect("latest").map(|x| x.id),
            Some(b.id.clone())
        );
        let c = a
            .start_cycle("faster", "independent", &b.id, None)
            .await
            .expect("cycle");
        let first = a
            .add_candidate(&c, 1, None, Kind::Project, "cache parses", "v0")
            .await
            .expect("k1");
        let keep = Verdict::Preserve {
            gain: 3.0,
            notes: vec![],
        };
        a.judged(&first, "v1", &["src/a.rs".into()], "f", &[], &keep, &())
            .await
            .expect("judged");
        let second = a
            .add_candidate(&c, 2, Some(&first), Kind::Project, "and batch writes", "v1")
            .await
            .expect("k2");
        let no = Verdict::Reject {
            reason: "no gain".into(),
        };
        a.judged(&second, "v2", &[], "f", &[], &no, &())
            .await
            .expect("judged");
        let line: Vec<String> = a
            .lineage(&second)
            .await
            .expect("lineage")
            .into_iter()
            .map(|k| k.id)
            .collect();
        assert_eq!(line, vec![first.clone(), second.clone()]);
        // Only a preserved or escalated candidate moves on.
        assert!(!a.set_status(&second, "recommended").await.expect("status"));
        assert!(a.set_status(&first, "recommended").await.expect("status"));
        a.learn(Some(&second), false, "batching writes did not help")
            .await
            .expect("learn");
        a.learn(Some(&first), true, "caching parses helped")
            .await
            .expect("learn");
        let k = a.knowledge(10).await.expect("knowledge");
        assert_eq!((k.len(), k[0].positive, k[1].positive), (2, true, false));
        a.end_cycle(&c, "iterations", &serde_json::json!({"iterations": 2}))
            .await
            .expect("end");
        assert_eq!(
            a.cycles().await.expect("cycles")[0].stop.as_deref(),
            Some("iterations")
        );
        a.close().await;
    }
    #[tokio::test]
    async fn an_interrupted_cycle_is_closed_and_a_live_one_blocks_another() {
        let t = tempfile::tempdir().expect("tmp");
        let a = Archive::open(t.path()).await.expect("open");
        let c = a
            .start_cycle("faster", "independent", "b-1", None)
            .await
            .expect("cycle");
        let k = a
            .add_candidate(&c, 1, None, Kind::Project, "cache\n\ndo it", "v1")
            .await
            .expect("candidate");
        // Recent: still running, and it blocks another cycle.
        let live = a
            .recover(chrono::Duration::minutes(30))
            .await
            .expect("recover");
        assert_eq!(live.map(|l| l.id), Some(c.clone()));
        assert_eq!(
            a.candidate(&k).await.expect("k").expect("k").status,
            "running"
        );
        // Long gone: closed as interrupted, its candidate failed.
        assert!(
            a.recover(chrono::Duration::zero())
                .await
                .expect("recover")
                .is_none()
        );
        let k = a.candidate(&k).await.expect("k").expect("k");
        assert_eq!(k.status, "interrupted");
        assert!(
            matches!(k.verdict, Some(Verdict::Reject { ref reason }) if reason == "interrupted")
        );
        let cy = a.cycles().await.expect("cycles");
        assert_eq!(cy[0].stop.as_deref(), Some("interrupted"));
        assert!(
            a.knowledge(5).await.expect("l")[0]
                .statement
                .contains("interrupted")
        );
        assert!(
            a.recover(chrono::Duration::zero())
                .await
                .expect("again")
                .is_none()
        );
        a.close().await;
    }
}
