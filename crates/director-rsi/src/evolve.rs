//! Harness evolution (spec §49): changes to how work is done (a skill's
//! instructions, the execution profile) and to how RSI itself finds
//! improvements, as distinct from changes to the project.
//!
//! Iterating on one project proves nothing about the harness. A harness
//! variant is judged on held-out tasks: tasks the user listed, never shown
//! to the strategist, each run in a fresh copy of the project with the
//! current harness and with the variant. The variant is accepted only when
//! it verifies at least as many tasks, verifies more or spends clearly
//! fewer tokens, and fails no task the current harness verifies.
//!
//! RSI's own strategy (meta-level) is judged on future cycles instead: a
//! new strategy runs on trial for a number of cycles and is kept only if
//! its candidates are kept as often and gain as much as the incumbent's
//! over the same number of cycles before; otherwise it is rolled back.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// A task held out from RSI's research, for judging harness variants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldOutTask {
    pub task: String,
    /// Commands that pass only when the task is done.
    pub checks: Vec<String>,
}

/// What a held-out task runs with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Variant {
    /// The harness as it is.
    Current,
    /// A skill's `SKILL.md`, in place of the one of that name.
    Skill { name: String, text: String },
    /// An execution profile: `direct`, `standard`, `diagnostic`, ...
    Profile { name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TaskResult {
    pub verified: bool,
    pub tokens: u64,
}

/// Runs one held-out task in a fresh copy with a variant: `director run`
/// in the CLI, a script in tests.
#[director_providers::async_trait]
pub trait HeldOutRunner: Send + Sync {
    async fn run(&self, copy: &Path, task: &HeldOutTask, variant: &Variant) -> TaskResult;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Comparison {
    pub current: Vec<TaskResult>,
    pub variant: Vec<TaskResult>,
    /// `accepted`, `rejected` or `escalated`.
    pub decision: String,
    pub reason: String,
    /// See [`gain`].
    pub gain: f64,
}

/// What a variant gained: held-out tasks verified beyond the current
/// harness, or, verifying as many, the share of tokens it saved.
pub fn gain(current: &[TaskResult], variant: &[TaskResult]) -> f64 {
    let n = current.len().min(variant.len());
    let count = |r: &[TaskResult]| r[..n].iter().filter(|x| x.verified).count() as f64;
    let (cv, vv) = (count(current), count(variant));
    if (vv - cv).abs() > f64::EPSILON {
        return vv - cv;
    }
    let sum = |r: &[TaskResult]| r[..n].iter().map(|x| x.tokens).sum::<u64>() as f64;
    let (ct, vt) = (sum(current), sum(variant));
    if ct == 0.0 { 0.0 } else { (ct - vt) / ct }
}

/// A variant must use at most this share of the current harness's tokens
/// to count as cheaper.
pub const CHEAPER: f64 = 0.9;

/// The decision on a variant from paired results, task by task.
pub fn decide(current: &[TaskResult], variant: &[TaskResult]) -> (String, String) {
    let n = current.len().min(variant.len());
    if n == 0 {
        return (
            "rejected".into(),
            "there are no held-out tasks to judge it on".into(),
        );
    }
    let lost: Vec<usize> = (0..n)
        .filter(|i| current[*i].verified && !variant[*i].verified)
        .collect();
    let (cv, vv) = (
        current[..n].iter().filter(|r| r.verified).count(),
        variant[..n].iter().filter(|r| r.verified).count(),
    );
    let (ct, vt): (u64, u64) = (
        current[..n].iter().map(|r| r.tokens).sum(),
        variant[..n].iter().map(|r| r.tokens).sum(),
    );
    if !lost.is_empty() {
        let which = lost
            .iter()
            .map(|i| (i + 1).to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return (
            if vv > cv { "escalated" } else { "rejected" }.into(),
            format!(
                "it fails held-out task {which}, which the current harness verifies ({vv} of {n} against {cv})"
            ),
        );
    }
    if vv > cv {
        return (
            "accepted".into(),
            format!("it verifies {vv} of {n} held-out tasks against {cv}"),
        );
    }
    if vv == cv && cv > 0 && (vt as f64) <= (ct as f64) * CHEAPER {
        return (
            "accepted".into(),
            format!("it verifies the same {vv} of {n} with {vt} tokens against {ct}"),
        );
    }
    (
        "rejected".into(),
        format!(
            "no better on held-out tasks: {vv} of {n} verified ({cv} now), {vt} tokens ({ct} now)"
        ),
    )
}

/// Runs every held-out task with the current harness and with `variant`,
/// each in its own fresh copy made by `copy`, and decides.
pub async fn compare<F>(
    tasks: &[HeldOutTask],
    runner: &dyn HeldOutRunner,
    variant: &Variant,
    mut copy: F,
) -> Result<Comparison, crate::RsiError>
where
    F: FnMut(usize, &str) -> Result<std::path::PathBuf, crate::RsiError>,
{
    let mut current = Vec::new();
    let mut tried = Vec::new();
    for (i, t) in tasks.iter().enumerate() {
        let a = copy(i, "current")?;
        current.push(runner.run(&a, t, &Variant::Current).await);
        let _ = std::fs::remove_dir_all(&a);
        let b = copy(i, "variant")?;
        tried.push(runner.run(&b, t, variant).await);
        let _ = std::fs::remove_dir_all(&b);
    }
    let (decision, reason) = decide(&current, &tried);
    Ok(Comparison {
        gain: gain(&current, &tried),
        current,
        variant: tried,
        decision,
        reason,
    })
}

/// One strategy's record over cycles: how often its candidates were kept
/// and how much they gained.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Record {
    pub cycles: u32,
    pub tried: u32,
    pub kept: u32,
    pub gain: f64,
}

impl Record {
    pub fn kept_rate(&self) -> f64 {
        if self.tried == 0 {
            0.0
        } else {
            f64::from(self.kept) / f64::from(self.tried)
        }
    }
}

/// Whether a strategy on trial keeps its place: kept at least as often as
/// the incumbent, and gaining at least as much per cycle.
pub fn strategy_holds(trial: &Record, incumbent: &Record) -> (bool, String) {
    if trial.cycles == 0 {
        return (false, "it has not run a cycle".into());
    }
    let per = |r: &Record| {
        if r.cycles == 0 {
            0.0
        } else {
            r.gain / f64::from(r.cycles)
        }
    };
    let ok = trial.kept_rate() >= incumbent.kept_rate()
        && per(trial) >= per(incumbent)
        && trial.kept > 0;
    let why = format!(
        "kept {} of {} ({:.0}%) gaining {:.4} a cycle, against {} of {} ({:.0}%) gaining {:.4}",
        trial.kept,
        trial.tried,
        trial.kept_rate() * 100.0,
        per(trial),
        incumbent.kept,
        incumbent.tried,
        incumbent.kept_rate() * 100.0,
        per(incumbent)
    );
    (ok, why)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(verified: bool, tokens: u64) -> TaskResult {
        TaskResult { verified, tokens }
    }

    #[test]
    fn a_harness_variant_must_do_better_on_held_out_tasks_and_lose_none() {
        let now = [r(true, 1000), r(false, 800), r(true, 1200)];
        let (d, _) = decide(&now, &[r(true, 900), r(true, 900), r(true, 1100)]);
        assert_eq!(d, "accepted", "one more verified");
        let (d, _) = decide(&now, &[r(true, 700), r(false, 600), r(true, 900)]);
        assert_eq!(d, "accepted", "same verified, clearly cheaper");
        let (d, _) = decide(&now, &[r(true, 990), r(false, 800), r(true, 1190)]);
        assert_eq!(d, "rejected", "same verified, barely cheaper");
        // More verified in all, but one that worked before now fails: the
        // regression is not hidden behind the gain.
        let (d, why) = decide(&now, &[r(false, 900), r(true, 900), r(true, 900)]);
        assert_eq!(d, "rejected", "{why}");
        let (d, why) = decide(
            &[r(true, 1), r(false, 1), r(false, 1)],
            &[r(false, 1), r(true, 1), r(true, 1)],
        );
        assert!(
            d == "escalated" && why.contains("held-out task 1"),
            "{d}: {why}"
        );
        assert_eq!(decide(&[], &[]).0, "rejected");
        assert_eq!(
            gain(&now, &[r(true, 900), r(true, 900), r(true, 1100)]),
            1.0
        );
        assert!((gain(&now, &[r(true, 500), r(false, 400), r(true, 600)]) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn a_strategy_on_trial_must_match_the_incumbent_over_future_cycles() {
        let incumbent = Record {
            cycles: 2,
            tried: 10,
            kept: 3,
            gain: 6.0,
        };
        assert!(
            strategy_holds(
                &Record {
                    cycles: 2,
                    tried: 8,
                    kept: 4,
                    gain: 8.0
                },
                &incumbent
            )
            .0
        );
        assert!(
            !strategy_holds(
                &Record {
                    cycles: 2,
                    tried: 10,
                    kept: 2,
                    gain: 9.0
                },
                &incumbent
            )
            .0,
            "kept less often"
        );
        assert!(
            !strategy_holds(
                &Record {
                    cycles: 2,
                    tried: 4,
                    kept: 2,
                    gain: 2.0
                },
                &incumbent
            )
            .0,
            "gained less"
        );
        assert!(!strategy_holds(&Record::default(), &incumbent).0);
    }
}
