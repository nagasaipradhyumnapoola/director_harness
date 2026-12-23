//! Scheduled automations (parity row O-G03, ADR-046): a task that runs on a
//! schedule, after an optional check that there is something to do.
//!
//! Automations live in the project's state folder, not in the repository:
//! a cloned repository cannot schedule work. The schedule is a five-field
//! cron line in local time. A run missed while the computer slept runs
//! once on waking if the window was no longer ago than the grace period,
//! and is recorded as missed otherwise; several missed windows give one run.

use std::path::Path;

use chrono::{DateTime, Datelike, Duration, Local, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};

pub const FILE: &str = "automations.json";
/// How far back a schedule is searched for its latest window.
const LOOK_BACK_DAYS: i64 = 400;

/// A five-field cron schedule: minute, hour, day of month, month, day of
/// week (0 or 7 is Sunday). Each field takes `*`, numbers, `a-b` ranges,
/// lists and `/step`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    minute: u64,
    hour: u32,
    dom: u32,
    month: u16,
    dow: u8,
    dom_any: bool,
    dow_any: bool,
}

fn field(text: &str, lo: u32, hi: u32, what: &str) -> Result<(u64, bool), String> {
    let mut bits = 0u64;
    let any = text == "*";
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => (
                r,
                s.parse::<u32>()
                    .map_err(|_| format!("{what}: bad step in {part:?}"))?,
            ),
            None => (part, 1),
        };
        if step == 0 {
            return Err(format!("{what}: a step of 0"));
        }
        let (a, b) = if range == "*" {
            (lo, hi)
        } else if let Some((a, b)) = range.split_once('-') {
            let a = a.parse::<u32>().map_err(|_| format!("{what}: {part:?}"))?;
            let b = b.parse::<u32>().map_err(|_| format!("{what}: {part:?}"))?;
            (a, b)
        } else {
            let a = range
                .parse::<u32>()
                .map_err(|_| format!("{what}: {part:?}"))?;
            // `5/15` means from 5 to the end, every 15.
            (a, if part.contains('/') { hi } else { a })
        };
        if a < lo || b > hi || a > b {
            return Err(format!("{what}: {part:?} is outside {lo}-{hi}"));
        }
        let mut v = a;
        while v <= b {
            bits |= 1 << v;
            v += step;
        }
    }
    Ok((bits, any))
}

impl Cron {
    pub fn parse(line: &str) -> Result<Self, String> {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() != 5 {
            return Err(format!(
                "{line:?}: a schedule has five fields: minute hour day-of-month month day-of-week"
            ));
        }
        let (minute, _) = field(f[0], 0, 59, "minute")?;
        let (hour, _) = field(f[1], 0, 23, "hour")?;
        let (dom, dom_any) = field(f[2], 1, 31, "day of month")?;
        let (month, _) = field(f[3], 1, 12, "month")?;
        let (mut dow, dow_any) = field(f[4], 0, 7, "day of week")?;
        if dow & (1 << 7) != 0 {
            dow |= 1;
        }
        Ok(Self {
            minute,
            hour: hour as u32,
            dom: dom as u32,
            month: month as u16,
            dow: (dow & 0x7f) as u8,
            dom_any,
            dow_any,
        })
    }

    /// Whether the schedule fires at this minute.
    pub fn matches<Tz: TimeZone>(&self, t: &DateTime<Tz>) -> bool {
        let day_dom = self.dom & (1 << t.day()) != 0;
        let day_dow = self.dow & (1 << t.weekday().num_days_from_sunday()) != 0;
        // As cron does: when both days are given, either one will do.
        let day = match (self.dom_any, self.dow_any) {
            (true, true) => true,
            (false, true) => day_dom,
            (true, false) => day_dow,
            (false, false) => day_dom || day_dow,
        };
        self.minute & (1 << t.minute()) != 0
            && self.hour & (1 << t.hour()) != 0
            && self.month & (1 << t.month()) != 0
            && day
    }

    /// The latest minute in `(after, until]` the schedule fires at.
    pub fn latest(&self, after: DateTime<Utc>, until: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let floor = after.max(until - Duration::days(LOOK_BACK_DAYS));
        let mut t = until.with_second(0)?.with_nanosecond(0)?;
        while t > floor {
            if self.matches(&t.with_timezone(&Local)) {
                return Some(t);
            }
            t -= Duration::minutes(1);
        }
        None
    }

    /// The next minute after `from` the schedule fires at.
    pub fn next(&self, from: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let mut t = from.with_second(0)?.with_nanosecond(0)? + Duration::minutes(1);
        let end = from + Duration::days(LOOK_BACK_DAYS);
        while t < end {
            if self.matches(&t.with_timezone(&Local)) {
                return Some(t);
            }
            t += Duration::minutes(1);
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Automation {
    pub name: String,
    pub schedule: String,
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
}

const fn default_grace() -> u32 {
    60
}
const fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub at: DateTime<Utc>,
    /// `started`, `nothing to do`, `missed` or `failed`.
    pub what: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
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
    pub fn check(&self) -> Result<Cron, String> {
        check_name(&self.name)?;
        if self.rsi {
            // RSI's own model and budget apply.
            return Cron::parse(&self.schedule);
        }
        if self.task.trim().is_empty() {
            return Err("the task is empty".into());
        }
        if self.model.is_some() == self.agent.is_some() {
            return Err("give exactly one of a model or an agent".into());
        }
        Cron::parse(&self.schedule)
    }

    /// What is due now.
    pub fn due(&self, now: DateTime<Utc>) -> Due {
        let Ok(c) = Cron::parse(&self.schedule) else {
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
        Cron::parse(&self.schedule).ok()?.next(now)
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
    let mut all = load(state)?;
    let a = all
        .iter_mut()
        .find(|a| a.name == name)
        .ok_or_else(|| format!("there is no automation called {name}"))?;
    a.handled = Some(window);
    a.last = Some(outcome);
    save(state, &all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        Local
            .from_local_datetime(
                &chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").expect("time"),
            )
            .single()
            .expect("local")
            .with_timezone(&Utc)
    }

    #[test]
    fn cron_lines_mean_what_cron_means() {
        let c = Cron::parse("30 9 * * 1-5").expect("weekdays");
        assert!(
            c.matches(&at("2026-12-21 09:30").with_timezone(&Local)),
            "a Monday"
        );
        assert!(
            !c.matches(&at("2026-12-20 09:30").with_timezone(&Local)),
            "a Sunday"
        );
        let c = Cron::parse("*/15 * * * *").expect("quarters");
        assert!(c.matches(&at("2026-12-21 10:45").with_timezone(&Local)));
        assert!(!c.matches(&at("2026-12-21 10:46").with_timezone(&Local)));
        assert!(
            Cron::parse("0 0 * * 7")
                .expect("sun")
                .matches(&at("2026-12-20 00:00").with_timezone(&Local))
        );
        for bad in [
            "* * * *",
            "60 * * * *",
            "* * 0 * *",
            "*/0 * * * *",
            "a * * * *",
            "5-1 * * * *",
        ] {
            assert!(Cron::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(
            Cron::parse("0 6 * * *")
                .expect("daily")
                .next(at("2026-12-21 07:00")),
            Some(at("2026-12-22 06:00"))
        );
    }

    #[test]
    fn a_missed_window_runs_once_within_grace_and_is_missed_after() {
        let mut a = Automation {
            name: "nightly".into(),
            schedule: "0 2 * * *".into(),
            task: "update dependencies".into(),
            rsi: false,
            checks: vec![],
            model: None,
            agent: Some("claude".into()),
            precheck: None,
            grace_minutes: 120,
            enabled: true,
            created_at: at("2026-12-01 00:00"),
            handled: None,
            last: None,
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
        assert!(a.check().is_err(), "a model or an agent");
    }
}
