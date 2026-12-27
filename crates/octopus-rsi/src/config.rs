//! What RSI works towards and within (spec §48–49): the objective, how
//! progress is measured, what must never get worse, what candidates may not
//! touch, and the budget.
//!
//! The configuration lives in the project's state folder. Only the user
//! changes it (`octopus rsi`, the app): RSI's model has no tool that
//! writes it, so it cannot loosen an evaluator, raise its own budget or
//! widen what it may touch.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::RsiError;

/// The folder of RSI's state: configuration and archive.
pub fn dir(state_dir: &Path) -> PathBuf {
    state_dir.join("rsi")
}

const FILE: &str = "config.json";

/// Paths no candidate may change, whatever the configuration says: the
/// project's policies, recipes and workspace setup, which hold its
/// protected security rules.
pub const ALWAYS_PROTECTED: &[&str] = &[".octopus/", ".director/"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    #[default]
    Higher,
    Lower,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum MetricKind {
    /// The command exiting 0 is a pass (1), anything else a fail (0).
    Pass,
    /// A number the command prints: the first capture of `pattern`, or the
    /// last number in its output.
    Number {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Metric {
    pub name: String,
    /// Run in a fresh copy of the version being measured.
    pub command: String,
    pub kind: MetricKind,
    #[serde(default)]
    pub direction: Direction,
    /// The objective's own measure. Exactly one metric is primary.
    #[serde(default)]
    pub primary: bool,
    /// A property that may never get worse: tests passing, a security scan,
    /// a size limit. A candidate that breaks one is rejected or escalated.
    #[serde(default)]
    pub mandatory: bool,
    /// The smallest change of the primary metric that counts.
    #[serde(default)]
    pub min_effect: f64,
    /// How much this metric may get worse before it counts as a regression.
    #[serde(default)]
    pub tolerance: f64,
    /// Reaching this ends the cycle: the objective is met.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<f64>,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
}

const fn default_timeout() -> u64 {
    600
}

/// What happens to a candidate that breaks a mandatory property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum OnBreak {
    #[default]
    Reject,
    /// Kept apart for the user (or the Orchestrator) to decide.
    Escalate,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Budget {
    /// Experiments in all.
    pub max_iterations: u32,
    /// Rounds of hypotheses, each built on the best preserved candidate.
    pub max_generations: u32,
    /// Experiments per generation.
    pub per_generation: u32,
    /// Experiments at the same time.
    pub concurrency: u32,
    /// Model calls of one experiment's worker.
    pub worker_calls: u32,
    /// Minutes of one experiment's worker.
    pub worker_minutes: u64,
    /// Minutes of a whole cycle.
    pub max_minutes: u64,
    /// Tokens of a whole cycle, RSI's own calls and its workers'.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    /// Generations in a row with no gain of at least `min_gain` before the
    /// cycle stops: returns have diminished.
    pub patience: u32,
    pub min_gain: f64,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            max_iterations: 9,
            max_generations: 3,
            per_generation: 3,
            concurrency: 1,
            worker_calls: 40,
            worker_minutes: 30,
            max_minutes: 240,
            max_tokens: None,
            patience: 2,
            min_gain: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub enabled: bool,
    /// The objective in the user's words: "Reduce token consumption".
    pub objective: String,
    pub metrics: Vec<Metric>,
    /// Path prefixes, relative to the project, candidates may not change:
    /// the tests and benchmarks the metrics run, for instance.
    #[serde(default)]
    pub protected: Vec<String>,
    #[serde(default)]
    pub on_break: OnBreak,
    /// Measurements of each metric per version, for noise.
    #[serde(default = "default_repeats")]
    pub repeats: u32,
    #[serde(default)]
    pub budget: Budget,
    /// RSI's own model, `account@preset/model`, or an agent CLI that can be
    /// kept from writing while it thinks, as `agent/claude` (ADR-101).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Whether research may read the web; the project alone otherwise.
    #[serde(default)]
    pub web_research: bool,
    /// Tasks held out from research, never shown to the strategist: skill
    /// and profile changes are judged on them.
    #[serde(default)]
    pub held_out: Vec<crate::evolve::HeldOutTask>,
    /// Cycles a new strategy runs on trial before it is judged.
    #[serde(default = "default_trial_cycles")]
    pub strategy_trial_cycles: u32,
    /// Persistent mode (ADR-104): starting it sets a goal it keeps at by
    /// itself, not one cycle.
    #[serde(default)]
    pub persistent: bool,
}

const fn default_trial_cycles() -> u32 {
    3
}

const fn default_repeats() -> u32 {
    3
}

impl Config {
    pub fn new(objective: impl Into<String>) -> Self {
        Self {
            enabled: false,
            objective: objective.into(),
            metrics: Vec::new(),
            protected: Vec::new(),
            on_break: OnBreak::default(),
            repeats: default_repeats(),
            budget: Budget::default(),
            model: None,
            web_research: false,
            held_out: Vec::new(),
            strategy_trial_cycles: default_trial_cycles(),
            persistent: false,
        }
    }

    pub fn primary(&self) -> Option<&Metric> {
        self.metrics.iter().find(|m| m.primary)
    }

    /// Whether RSI can work with it.
    pub fn check(&self) -> Result<(), RsiError> {
        let bad = |s: String| Err(RsiError::Config(s));
        if self.objective.trim().is_empty() {
            return bad("the objective is empty".into());
        }
        if let Some(m) = &self.model {
            octopus_orchestrator::who::check_planner(m).map_err(RsiError::Config)?;
        }
        match self.metrics.iter().filter(|m| m.primary).count() {
            1 => {}
            0 => return bad("one metric must be primary: the objective's own measure".into()),
            _ => return bad("only one metric can be primary".into()),
        }
        let mut seen = std::collections::BTreeSet::new();
        for m in &self.metrics {
            if m.name.trim().is_empty() || !seen.insert(m.name.as_str()) {
                return bad(format!(
                    "{:?}: metric names are given and different",
                    m.name
                ));
            }
            if m.command.trim().is_empty() {
                return bad(format!("{}: the command is empty", m.name));
            }
            if let MetricKind::Number { pattern: Some(p) } = &m.kind {
                regex::Regex::new(p).map_err(|e| RsiError::Config(format!("{}: {e}", m.name)))?;
            }
            if m.min_effect < 0.0
                || m.tolerance < 0.0
                || !m.min_effect.is_finite()
                || !m.tolerance.is_finite()
            {
                return bad(format!(
                    "{}: min_effect and tolerance are 0 or more",
                    m.name
                ));
            }
        }
        if !(1..=20).contains(&self.repeats) {
            return bad("repeats is 1 to 20".into());
        }
        let b = &self.budget;
        if b.max_iterations == 0
            || b.max_generations == 0
            || b.per_generation == 0
            || b.concurrency == 0
        {
            return bad("the budget's counts are at least 1".into());
        }
        for p in &self.protected {
            if p.starts_with('/') || p.split(['/', '\\']).any(|c| c == "..") {
                return bad(format!("{p}: a protected path is inside the project"));
            }
        }
        Ok(())
    }

    /// The paths no candidate may change: the configuration's, the
    /// project's protected policy paths and [`ALWAYS_PROTECTED`].
    pub fn protected_paths(&self, policy: &[String]) -> Vec<String> {
        let mut all: Vec<String> = ALWAYS_PROTECTED
            .iter()
            .map(|p| (*p).to_owned())
            .chain(self.protected.iter().cloned())
            .chain(policy.iter().cloned())
            .map(|p| p.replace('\\', "/").trim_start_matches("./").to_owned())
            .filter(|p| !p.is_empty())
            .collect();
        all.sort();
        all.dedup();
        all
    }

    /// SHA-256 over what decides a verdict: the metrics, protected paths,
    /// repeats and what a break does. A baseline is compared only with
    /// candidates measured under the same one, so changing an evaluator
    /// never turns an old failure into a pass.
    pub fn fingerprint(&self) -> String {
        let v = serde_json::json!({
            "metrics": self.metrics,
            "protected": self.protected,
            "repeats": self.repeats,
            "on_break": self.on_break,
            // What was measured without the project's installed packages is
            // not compared with what has them.
            "packages": true,
        });
        octopus_tools::sha256_bytes(v.to_string().as_bytes())
    }
}

/// The configuration, if RSI was set up for the project.
pub fn load(state_dir: &Path) -> Result<Option<Config>, RsiError> {
    match std::fs::read(dir(state_dir).join(FILE)) {
        Ok(b) => serde_json::from_slice(&b)
            .map(Some)
            .map_err(|e| RsiError::Config(format!("{FILE}: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn save(state_dir: &Path, c: &Config) -> Result<(), RsiError> {
    let d = dir(state_dir);
    std::fs::create_dir_all(&d)?;
    let tmp = d.join(format!("{FILE}.tmp"));
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(c).map_err(|e| RsiError::Config(e.to_string()))?,
    )?;
    std::fs::rename(tmp, d.join(FILE))?;
    Ok(())
}
