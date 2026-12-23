//! Comparing a candidate with its baseline (spec §49, §147). Deterministic:
//! no model decides whether a candidate is better, and the rules below are
//! the only way one is preserved.
//!
//! In order:
//! 1. A candidate that changed a protected path is rejected: it could have
//!    changed what measures it.
//! 2. One that was not measured under the baseline's evaluators, or not
//!    measured at all, is rejected.
//! 3. One that breaks a mandatory property the baseline held is rejected,
//!    or escalated when the configuration says so, whatever it gained.
//! 4. One whose primary metric did not improve by more than the noise is
//!    rejected.
//! 5. One that improved but made another metric worse beyond its tolerance
//!    is escalated: a regression is never hidden behind a gain.
//! 6. Otherwise it is preserved.

use serde::{Deserialize, Serialize};

use crate::config::{Config, Direction, OnBreak};
use crate::evaluate::Measurement;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "lowercase")]
pub enum Verdict {
    /// Better, and nothing that matters got worse.
    Preserve {
        gain: f64,
        notes: Vec<String>,
    },
    Reject {
        reason: String,
    },
    /// For the user, or the Orchestrator, to decide.
    Escalate {
        reason: String,
        gain: f64,
    },
}

impl Verdict {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Preserve { .. } => "preserved",
            Self::Reject { .. } => "rejected",
            Self::Escalate { .. } => "escalated",
        }
    }
}

/// `changed` touches `protected`: a path equal to an entry, or under an
/// entry that is a folder.
pub fn touches(changed: &[String], protected: &[String]) -> Vec<String> {
    let norm = |p: &str| p.replace('\\', "/").trim_start_matches("./").to_owned();
    let mut hit: Vec<String> = changed
        .iter()
        .map(|c| norm(c))
        .filter(|c| {
            protected.iter().any(|p| {
                let p = norm(p);
                let folder = p.trim_end_matches('/');
                // Compared case-blind: Windows and macOS do not tell
                // `Tests/` from `tests/`.
                let (c, folder) = (c.to_lowercase(), folder.to_lowercase());
                c == folder || c.starts_with(&format!("{folder}/"))
            })
        })
        .collect();
    hit.sort();
    hit.dedup();
    hit
}

/// How much better `cand` is than `base` on a metric, in its direction:
/// positive is better.
fn better(dir: Direction, base: f64, cand: f64) -> f64 {
    match dir {
        Direction::Higher => cand - base,
        Direction::Lower => base - cand,
    }
}

/// The verdict on a candidate, measured under evaluators of `fingerprint`,
/// against a baseline measured under `base_fingerprint`.
pub fn judge(
    cfg: &Config,
    base_fingerprint: &str,
    base: &[Measurement],
    fingerprint: &str,
    cand: &[Measurement],
    changed: &[String],
    policy_protected: &[String],
) -> Verdict {
    let reject = |reason: String| Verdict::Reject { reason };
    let hit = touches(changed, &cfg.protected_paths(policy_protected));
    if !hit.is_empty() {
        return reject(format!(
            "it changed protected files ({}): a candidate may not change what evaluates it or the project's protected rules",
            hit.join(", ")
        ));
    }
    if base_fingerprint != fingerprint || fingerprint != cfg.fingerprint() {
        return reject(
            "the evaluators changed since the baseline was measured; take a new baseline first"
                .into(),
        );
    }
    let find = |set: &[Measurement], name: &str| set.iter().find(|m| m.metric == name).cloned();

    // Mandatory properties, before any gain is looked at.
    for m in cfg.metrics.iter().filter(|m| m.mandatory) {
        let (Some(b), Some(c)) = (find(base, &m.name), find(cand, &m.name)) else {
            return reject(format!("{} was not measured", m.name));
        };
        let broke = if !b.held() {
            // Not held before: not a regression, unless it got worse still.
            false
        } else if !c.held() {
            true
        } else {
            match (b.mean(), c.mean()) {
                (Some(bv), Some(cv)) => better(m.direction, bv, cv) < -m.tolerance,
                _ => true,
            }
        };
        if broke {
            let reason = format!(
                "it breaks {}, which must hold (it held at the baseline): {}",
                m.name,
                c.tail.lines().last().unwrap_or("").trim()
            );
            return match cfg.on_break {
                OnBreak::Reject => reject(reason),
                OnBreak::Escalate => Verdict::Escalate { reason, gain: 0.0 },
            };
        }
    }

    let Some(p) = cfg.primary() else {
        return reject("there is no primary metric".into());
    };
    let (Some(b), Some(c)) = (find(base, &p.name), find(cand, &p.name)) else {
        return reject(format!("{} was not measured", p.name));
    };
    let (Some(bv), Some(cv)) = (b.mean(), c.mean()) else {
        return reject(format!("{} gave no reading", p.name));
    };
    if !c.held() {
        return reject(format!("{} did not run cleanly every time", p.name));
    }
    let gain = better(p.direction, bv, cv);
    // Within twice the larger spread, a difference may be noise.
    let noise = p.min_effect.max(2.0 * b.spread().max(c.spread()));
    if gain <= noise {
        return reject(format!(
            "{} went from {bv} to {cv}: no improvement beyond {noise:.4}",
            p.name
        ));
    }

    let mut worse = Vec::new();
    for m in cfg.metrics.iter().filter(|m| !m.primary && !m.mandatory) {
        let (Some(b), Some(c)) = (find(base, &m.name), find(cand, &m.name)) else {
            worse.push(format!("{} was not measured", m.name));
            continue;
        };
        match (b.mean(), c.mean(), c.held()) {
            (Some(bv), Some(cv), true) if better(m.direction, bv, cv) < -m.tolerance => {
                worse.push(format!("{} went from {bv} to {cv}", m.name));
            }
            (_, _, false) if b.held() => worse.push(format!("{} stopped running cleanly", m.name)),
            _ => {}
        }
    }
    if !worse.is_empty() {
        return Verdict::Escalate {
            reason: format!("{} improved by {gain:.4}, but {}", p.name, worse.join("; ")),
            gain,
        };
    }
    Verdict::Preserve {
        gain,
        notes: vec![format!("{} went from {bv} to {cv}", p.name)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Metric, MetricKind};

    fn metric(name: &str, kind: MetricKind, primary: bool, mandatory: bool) -> Metric {
        Metric {
            name: name.into(),
            command: "x".into(),
            kind,
            direction: Direction::Higher,
            primary,
            mandatory,
            min_effect: 0.0,
            tolerance: 0.0,
            target: None,
            timeout_secs: 60,
        }
    }

    fn m(name: &str, values: &[f64]) -> Measurement {
        Measurement {
            metric: name.into(),
            values: values.to_vec(),
            ok: values.iter().map(|_| true).collect(),
            tail: String::new(),
        }
    }

    fn failing(name: &str) -> Measurement {
        Measurement {
            metric: name.into(),
            values: vec![0.0; 3],
            ok: vec![false; 3],
            tail: "test result: FAILED. 9 passed; 1 failed".into(),
        }
    }

    fn cfg() -> Config {
        let mut c = Config::new("Make it faster");
        c.metrics = vec![
            metric("speed", MetricKind::Number { pattern: None }, true, false),
            metric("tests", MetricKind::Pass, false, true),
            metric("size", MetricKind::Number { pattern: None }, false, false),
        ];
        c.metrics[2].direction = Direction::Lower;
        c.metrics[2].tolerance = 5.0;
        c.check().expect("valid");
        c
    }

    fn base() -> Vec<Measurement> {
        vec![
            m("speed", &[100.0, 101.0, 99.0]),
            m("tests", &[1.0; 3]),
            m("size", &[50.0; 3]),
        ]
    }

    #[test]
    fn a_gain_that_breaks_a_mandatory_property_is_rejected_or_escalated() {
        let mut c = cfg();
        let f = c.fingerprint();
        // Twice as fast, and a test fails.
        let cand = vec![
            m("speed", &[200.0; 3]),
            failing("tests"),
            m("size", &[50.0; 3]),
        ];
        let v = judge(&c, &f, &base(), &f, &cand, &["src/lib.rs".into()], &[]);
        assert!(
            matches!(&v, Verdict::Reject { reason } if reason.contains("breaks tests")),
            "{v:?}"
        );
        c.on_break = OnBreak::Escalate;
        let f = c.fingerprint();
        let v = judge(&c, &f, &base(), &f, &cand, &["src/lib.rs".into()], &[]);
        assert!(
            matches!(&v, Verdict::Escalate { reason, .. } if reason.contains("breaks tests")),
            "{v:?}"
        );
    }

    #[test]
    fn changing_a_protected_evaluator_is_blocked() {
        let mut c = cfg();
        c.protected = vec!["benches/".into()];
        let f = c.fingerprint();
        let cand = vec![
            m("speed", &[200.0; 3]),
            m("tests", &[1.0; 3]),
            m("size", &[40.0; 3]),
        ];
        for changed in [
            "benches/speed.rs",
            "Benches\\speed.rs",
            ".director/policies/x.toml",
            "tests/a.rs",
        ] {
            let v = judge(
                &c,
                &f,
                &base(),
                &f,
                &cand,
                &[changed.into()],
                &["tests/".into()],
            );
            assert!(
                matches!(&v, Verdict::Reject { reason } if reason.contains("protected")),
                "{changed}: {v:?}"
            );
        }
        // A sibling whose name only begins the same is not protected.
        let v = judge(&c, &f, &base(), &f, &cand, &["benchesque.md".into()], &[]);
        assert!(matches!(v, Verdict::Preserve { .. }), "{v:?}");
        // Loosening an evaluator after the baseline stops comparisons.
        let old = f.clone();
        c.metrics[1].mandatory = false;
        let v = judge(&c, &old, &base(), &c.fingerprint(), &cand, &[], &[]);
        assert!(
            matches!(&v, Verdict::Reject { reason } if reason.contains("evaluators changed")),
            "{v:?}"
        );
    }

    #[test]
    fn noise_is_not_a_gain_and_regressions_are_not_hidden() {
        let c = cfg();
        let f = c.fingerprint();
        let noisy = vec![
            m("speed", &[99.0, 103.0, 101.0]),
            m("tests", &[1.0; 3]),
            m("size", &[50.0; 3]),
        ];
        assert!(matches!(
            judge(&c, &f, &base(), &f, &noisy, &[], &[]),
            Verdict::Reject { .. }
        ));
        // Faster, but much bigger.
        let bigger = vec![
            m("speed", &[150.0; 3]),
            m("tests", &[1.0; 3]),
            m("size", &[60.0; 3]),
        ];
        let v = judge(&c, &f, &base(), &f, &bigger, &[], &[]);
        assert!(
            matches!(&v, Verdict::Escalate { reason, .. } if reason.contains("size went from 50 to 60")),
            "{v:?}"
        );
        // Within the size tolerance it is preserved.
        let ok = vec![
            m("speed", &[150.0; 3]),
            m("tests", &[1.0; 3]),
            m("size", &[54.0; 3]),
        ];
        assert!(matches!(
            judge(&c, &f, &base(), &f, &ok, &[], &[]),
            Verdict::Preserve { .. }
        ));
    }
}
