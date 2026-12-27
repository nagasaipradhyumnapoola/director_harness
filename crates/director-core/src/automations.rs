//! Scheduled automations (parity row O-G03, ADR-046): a task that runs on a
//! schedule, after an optional check that there is something to do.
//!
//! Automations live in the project's state folder, not in the repository:
//! a cloned repository cannot schedule work. When it runs is a [`Schedule`],
//! in its own timezone or the computer's. A run missed while the computer slept runs
//! once on waking if the window was no longer ago than the grace period,
//! and is recorded as missed otherwise; several missed windows give one run.

use std::path::Path;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::schedule::Schedule;
use crate::turn::{self, Held};

pub const FILE: &str = "automations.json";
/// How many past runs are kept with each automation.
const KEPT: usize = 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Automation {
    pub name: String,
    /// See [`Schedule::parse`].
    pub schedule: String,
    /// An IANA timezone; the computer's own without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tz: Option<String>,
    /// The task; for an RSI cycle, a label.
    #[serde(default)]
    pub task: String,
    /// Runs an RSI cycle (`director rsi run`) instead of a task.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rsi: bool,
    #[serde(default)]
    pub checks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// A bot of the project that gets the task, instead of a model or an
    /// agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    /// Each run goes on in the agent's session of the one before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reuse_session: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cost_usd: Option<f64>,
    /// Run first in the project; the task runs only when it exits 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precheck: Option<String>,
    /// How long after a missed window it still runs.
    #[serde(default = "default_grace")]
    pub grace_minutes: u32,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    /// The last window that was handled, run or not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handled: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Outcome>,
    /// Where it is called, when its schedule is `webhook`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook: Option<crate::hooks::Hook>,
    /// The mails and events it ran for last, when it waits for those.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seen: Vec<String>,
    /// How the last ones went, newest last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<Outcome>,
}

const fn default_grace() -> u32 {
    60
}
const fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub at: DateTime<Utc>,
    /// `started`, `asked`, `nothing to do`, `still running`, `missed` or
    /// `failed`; once its run is over, `done` or `failed`.
    pub what: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// When it was to be. Only there while it can be made up for: it was
    /// missed, or failed before anything ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<DateTime<Utc>>,
    /// What came with it then: words of others.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
}

/// The task of a run that comes later than it was due, which says so:
/// "yesterday" in a daily report is the day before the one it is for.
pub fn late(task: &str, tz: Option<&str>, due: DateTime<Utc>) -> String {
    let there = crate::schedule::local(due, tz);
    format!(
        "{task}\n\nThis was due at {there} and is made up for now. Words such as today and \
         yesterday count from then."
    )
}

/// How the run of an automation ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunEnd {
    pub ok: bool,
    pub detail: String,
    pub session: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Due {
    /// Its window `at` came and is within the grace period.
    Run(DateTime<Utc>),
    /// Its latest window is older than the grace period.
    Missed(DateTime<Utc>),
    Not,
}

impl Automation {
    pub fn when(&self) -> Result<Schedule, String> {
        Schedule::parse(&self.schedule, self.tz.as_deref(), self.created_at)
    }

    pub fn check(&self) -> Result<Schedule, String> {
        check_name(&self.name)?;
        if self.max_minutes == Some(0)
            || self
                .max_cost_usd
                .is_some_and(|c| !c.is_finite() || c <= 0.0)
        {
            return Err("a limit must be more than 0".into());
        }
        if self.rsi {
            // RSI's own model and budget apply.
            return self.when();
        }
        if self.task.trim().is_empty() {
            return Err("the task is empty".into());
        }
        let who = [&self.model, &self.agent, &self.bot];
        if who.into_iter().flatten().count() != 1 {
            return Err("give exactly one of a model, an agent or a bot".into());
        }
        if let Some(b) = &self.bot {
            crate::bots::check_name(b)?;
        }
        let resumes = self
            .agent
            .as_deref()
            .is_some_and(director_agents::can_resume);
        if self.reuse_session && !resumes {
            return Err("only claude and codex can go on with their last session".into());
        }
        self.when()
    }

    /// What is due now.
    pub fn due(&self, now: DateTime<Utc>) -> Due {
        let Ok(c) = self.when() else {
            return Due::Not;
        };
        if !self.enabled {
            return Due::Not;
        }
        let after = self.handled.unwrap_or(self.created_at);
        match c.latest(after, now) {
            Some(at) if now - at <= Duration::minutes(i64::from(self.grace_minutes)) => {
                Due::Run(at)
            }
            Some(at) => Due::Missed(at),
            None => Due::Not,
        }
    }

    pub fn next(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.when().ok()?.next(now)
    }
}

pub fn check_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 60
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{name:?}: an automation name is letters, digits, . _ and -"
        ))
    }
}

pub fn load(state: &Path) -> Result<Vec<Automation>, String> {
    match std::fs::read(state.join(FILE)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{FILE}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{FILE}: {e}")),
    }
}

/// Waits for a turn: the server notes how runs went while the user or a
/// command edits. Whoever has it loads what there is then, and saves.
pub fn hold(state: &Path) -> Result<Held, String> {
    turn::hold(state, "automations.lock")
}

/// Changes what there is, in one turn.
pub fn change<T>(state: &Path, f: impl FnOnce(&mut Vec<Automation>) -> T) -> Result<T, String> {
    let _held = hold(state)?;
    let mut all = load(state)?;
    let r = f(&mut all);
    save(state, &all)?;
    Ok(r)
}

/// Writes them all; whoever changes some has a turn from [`hold`].
pub fn save(state: &Path, all: &[Automation]) -> Result<(), String> {
    std::fs::create_dir_all(state).map_err(|e| e.to_string())?;
    let tmp = state.join(format!("{FILE}.tmp"));
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(all).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, state.join(FILE)).map_err(|e| e.to_string())
}

/// Records how a window went: it is handled, and not run again.
pub fn record(
    state: &Path,
    name: &str,
    window: DateTime<Utc>,
    outcome: Outcome,
) -> Result<(), String> {
    let _held = hold(state)?;
    let mut all = load(state)?;
    let a = all
        .iter_mut()
        .find(|a| a.name == name)
        .ok_or_else(|| format!("there is no automation called {name}"))?;
    a.handled = Some(window);
    if outcome.what != "starting" {
        a.history.push(outcome.clone());
        let over = a.history.len().saturating_sub(KEPT);
        a.history.drain(..over);
    }
    a.last = Some(outcome);
    save(state, &all)
}

/// Takes the outcome of `at` that can be made up for, so that it is once.
pub fn make_up(state: &Path, name: &str, at: DateTime<Utc>) -> Result<Outcome, String> {
    let _held = hold(state)?;
    let mut all = load(state)?;
    let a = all
        .iter_mut()
        .find(|a| a.name == name)
        .ok_or_else(|| format!("there is no automation called {name}"))?;
    let was = a
        .history
        .iter()
        .find(|o| o.at == at && o.due.is_some())
        .cloned()
        .ok_or("that run cannot be made up for")?;
    for o in a.last.iter_mut().chain(a.history.iter_mut()) {
        if o.at == at {
            (o.due, o.data) = (None, None);
        }
    }
    save(state, &all)?;
    Ok(was)
}

/// Remembers the mails and events an automation runs for now, so that it does
/// so once.
pub fn notice(state: &Path, name: &str, ids: Vec<String>) -> Result<(), String> {
    let _held = hold(state)?;
    let mut all = load(state)?;
    let a = all
        .iter_mut()
        .find(|a| a.name == name)
        .ok_or_else(|| format!("there is no automation called {name}"))?;
    a.seen.extend(ids);
    let over = a.seen.len().saturating_sub(200);
    a.seen.drain(..over);
    save(state, &all)
}

/// Records how the run `run_id` ended. A session that did not work out is
/// not gone on with.
pub fn finish(state: &Path, name: &str, run_id: &str, end: RunEnd) -> Result<(), String> {
    let _held = hold(state)?;
    let mut all = load(state)?;
    let Some(a) = all.iter_mut().find(|a| a.name == name) else {
        return Ok(());
    };
    let its = |o: &&mut Outcome| o.run_id.as_deref() == Some(run_id);
    for o in a.last.iter_mut().chain(a.history.iter_mut()).filter(its) {
        o.what = if end.ok { "done" } else { "failed" }.into();
        o.detail = crate::prompt::clip(&end.detail, 2000);
    }
    if a.reuse_session {
        a.session = end.session.filter(|_| end.ok);
    }
    save(state, &all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_did_not_run_is_made_up_for_once_and_knows_its_day() {
        let t = tempfile::tempdir().expect("tmp");
        let a: Automation = serde_json::from_value(serde_json::json!({
            "name": "n", "schedule": "0 9 * * *", "tz": "Asia/Tokyo", "task": "Report on yesterday.",
            "agent": "codex", "created_at": "2026-12-01T00:00:00Z",
        }))
        .expect("an automation");
        save(t.path(), &[a]).expect("save");
        let due: DateTime<Utc> = "2026-12-02T00:00:00Z".parse().expect("time");
        let o = Outcome {
            at: due,
            what: "failed".into(),
            due: Some(due),
            data: Some("event".into()),
            ..Outcome::default()
        };
        record(t.path(), "n", due, o).expect("record");
        let was = make_up(t.path(), "n", due).expect("once");
        assert_eq!((was.due, was.data.as_deref()), (Some(due), Some("event")));
        make_up(t.path(), "n", due).expect_err("not twice");
        let task = late("Report.", Some("Asia/Tokyo"), due);
        assert!(task.contains("2026-12-02 09:00 (Asia/Tokyo)"), "{task}");
    }

    #[test]
    fn those_who_change_it_at_once_all_count() {
        let d = tempfile::tempdir().expect("dir");
        let one = |name: String| -> Automation {
            serde_json::from_value(serde_json::json!({
                "name": name, "schedule": "daily 09:00", "enabled": true, "created_at": Utc::now(),
            }))
            .expect("an automation")
        };
        save(d.path(), &[one("first".into())]).expect("save");
        std::thread::scope(|s| {
            for t in 0..6 {
                let (state, one) = (d.path(), &one);
                s.spawn(move || {
                    for i in 0..10 {
                        change(state, |all| all.push(one(format!("a-{t}-{i}")))).expect("change");
                        notice(state, "first", vec![format!("{t}-{i}")]).expect("notice");
                    }
                });
            }
        });
        let all = load(d.path()).expect("load");
        assert_eq!((all.len(), all[0].seen.len()), (61, 60));
    }

    fn at(s: &str) -> DateTime<Utc> {
        chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M")
            .expect("time")
            .and_utc()
    }

    #[test]
    fn a_missed_window_runs_once_within_grace_and_is_missed_after() {
        let mut a = Automation {
            name: "nightly".into(),
            schedule: "0 2 * * *".into(),
            tz: Some("UTC".into()),
            task: "update dependencies".into(),
            rsi: false,
            checks: vec![],
            model: None,
            agent: Some("claude".into()),
            bot: None,
            reuse_session: true,
            session: None,
            max_minutes: None,
            max_cost_usd: None,
            precheck: None,
            grace_minutes: 120,
            enabled: true,
            created_at: at("2026-12-01 00:00"),
            handled: None,
            last: None,
            hook: None,
            seen: vec![],
            history: vec![],
        };
        a.check().expect("valid");
        // Asleep from 01:00 to 03:30: the 02:00 window runs once on waking.
        assert_eq!(
            a.due(at("2026-12-01 03:30")),
            Due::Run(at("2026-12-01 02:00"))
        );
        a.handled = Some(at("2026-12-01 02:00"));
        assert_eq!(a.due(at("2026-12-01 03:31")), Due::Not, "once");
        // Asleep for three nights: one window, the latest, and too late.
        assert_eq!(
            a.due(at("2026-12-04 05:00")),
            Due::Missed(at("2026-12-04 02:00"))
        );
        a.enabled = false;
        assert_eq!(a.due(at("2026-12-05 02:00")), Due::Not);
        a.agent = None;
        assert!(a.check().is_err(), "a model, an agent or a bot");
        a.bot = Some("scout".into());
        assert!(a.check().is_err(), "a bot has no session to reuse");
        a.reuse_session = false;
        a.check().expect("a bot");
    }

    #[test]
    fn a_run_that_worked_leaves_its_session_and_a_failed_one_does_not() {
        let t = tempfile::tempdir().expect("tmp");
        let a: Automation = serde_json::from_value(serde_json::json!({
            "name": "n", "schedule": "0 2 * * *", "task": "t", "agent": "codex",
            "reuse_session": true, "created_at": "2026-12-01T00:00:00Z",
        }))
        .expect("old files still load");
        save(t.path(), &[a]).expect("save");
        let now = at("2026-12-02 02:00");
        let started = |id: &str| Outcome {
            at: now,
            what: "started".into(),
            run_id: Some(id.into()),
            ..Outcome::default()
        };
        let end = |ok| RunEnd {
            ok,
            detail: "said".into(),
            session: Some("s-1".into()),
        };
        record(t.path(), "n", now, started("r1")).expect("record");
        finish(t.path(), "n", "r1", end(true)).expect("finish");
        let a = load(t.path()).expect("load").remove(0);
        assert_eq!(a.session.as_deref(), Some("s-1"));
        assert_eq!(a.last.expect("last").what, "done");
        record(t.path(), "n", now, started("r2")).expect("record");
        finish(t.path(), "n", "r2", end(false)).expect("finish");
        let a = load(t.path()).expect("load").remove(0);
        assert_eq!(a.session, None);
        let went: Vec<_> = a.history.iter().map(|o| o.what.as_str()).collect();
        assert_eq!(went, ["done", "failed"]);
    }
}
