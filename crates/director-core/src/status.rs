//! What the status island shows (ADR-009): the one thing that most needs
//! attention across projects, in the order needs you > limit or error >
//! done > working.

use chrono::{DateTime, Duration, Utc};
use director_contracts::TaskState;
use serde::Serialize;

/// Island buckets, highest priority first (the derived order is the
/// priority order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Bucket {
    /// Waiting on the user: approval, acceptance, or blocked.
    NeedsYou,
    /// Stopped short: failed, or finished with limitations.
    Problem,
    /// Finished and verified, recently.
    Done,
    /// Running.
    Working,
}

/// How long a finished task stays on the island.
pub const RECENT: Duration = Duration::hours(2);

/// The bucket of a task in `state` last updated at `at`, or `None` when it
/// should not show (cancelled, paused, or finished long ago).
pub fn bucket(state: TaskState, at: DateTime<Utc>, now: DateTime<Utc>) -> Option<Bucket> {
    use TaskState as S;
    let recent = now - at <= RECENT;
    match state {
        S::AwaitingApproval | S::AwaitingAcceptance | S::Blocked => Some(Bucket::NeedsYou),
        S::Failed | S::CompletedWithLimitations | S::PartiallyVerified if recent => {
            Some(Bucket::Problem)
        }
        S::Verified if recent => Some(Bucket::Done),
        S::Created
        | S::Understanding
        | S::Ready
        | S::Planning
        | S::Executing
        | S::Verifying
        | S::Diagnosing
        | S::Repairing => Some(Bucket::Working),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    pub project: String,
    pub task_id: String,
    pub objective: String,
    pub state: String,
    pub bucket: Bucket,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Island {
    /// What the island shows; `None` when there is nothing to show.
    pub top: Option<Item>,
    pub needs_you: usize,
    pub problems: usize,
    pub done: usize,
    pub working: usize,
    /// Every item, most urgent first, newest first within a bucket.
    pub items: Vec<Item>,
}

/// A task as `Journal::recent_tasks` returns it: id, objective, state,
/// updated at.
pub type TaskRow = (String, String, String, String);

/// Builds the island from `(project, [(task id, objective, state, updated
/// at)])`, as `Journal::recent_tasks` returns them.
pub fn island(projects: &[(String, Vec<TaskRow>)], now: DateTime<Utc>) -> Island {
    let mut items = Vec::new();
    for (project, tasks) in projects {
        for (id, objective, state, at) in tasks {
            let Ok(st) =
                serde_json::from_value::<TaskState>(serde_json::Value::String(state.clone()))
            else {
                continue;
            };
            let Ok(when) = DateTime::parse_from_rfc3339(at) else {
                continue;
            };
            if let Some(b) = bucket(st, when.with_timezone(&Utc), now) {
                items.push(Item {
                    project: project.clone(),
                    task_id: id.clone(),
                    objective: objective.clone(),
                    state: state.clone(),
                    bucket: b,
                    updated_at: at.clone(),
                });
            }
        }
    }
    items.sort_by(|a, b| {
        a.bucket
            .cmp(&b.bucket)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    let count = |k: Bucket| items.iter().filter(|i| i.bucket == k).count();
    Island {
        top: items.first().cloned(),
        needs_you: count(Bucket::NeedsYou),
        problems: count(Bucket::Problem),
        done: count(Bucket::Done),
        working: count(Bucket::Working),
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(
        id: &str,
        state: &str,
        mins_ago: i64,
        now: DateTime<Utc>,
    ) -> (String, String, String, String) {
        (
            id.into(),
            format!("task {id}"),
            state.into(),
            (now - Duration::minutes(mins_ago)).to_rfc3339(),
        )
    }

    #[test]
    fn needs_you_beats_errors_beats_done_beats_working() {
        let now = Utc::now();
        let mut tasks = vec![
            t("w", "EXECUTING", 1, now),
            t("d", "VERIFIED", 2, now),
            t("f", "FAILED", 3, now),
        ];
        let i = island(&[("app".into(), tasks.clone())], now);
        assert_eq!(i.top.as_ref().map(|x| x.task_id.as_str()), Some("f"));
        tasks.push(t("a", "AWAITING_APPROVAL", 30, now));
        let i = island(&[("app".into(), tasks)], now);
        assert_eq!(i.top.as_ref().map(|x| x.bucket), Some(Bucket::NeedsYou));
        assert_eq!((i.needs_you, i.problems, i.done, i.working), (1, 1, 1, 1));
    }

    #[test]
    fn old_finished_and_cancelled_tasks_leave_the_island() {
        let now = Utc::now();
        let tasks = vec![
            t("old", "VERIFIED", 600, now),
            t("oldfail", "FAILED", 600, now),
            t("c", "CANCELLED", 1, now),
            t("p", "PAUSED", 1, now),
            t("junk", "NOT_A_STATE", 1, now),
        ];
        let i = island(&[("app".into(), tasks)], now);
        assert!(i.top.is_none(), "{i:?}");
        // Waiting on the user never ages out.
        let i = island(&[("app".into(), vec![t("b", "BLOCKED", 6000, now)])], now);
        assert_eq!(i.needs_you, 1);
    }
}
