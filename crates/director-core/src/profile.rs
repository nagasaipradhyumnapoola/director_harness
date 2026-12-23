//! Execution profiles (spec §17, §122): how much of Director's scaffolding a
//! run uses. Each profile is data, a version and a list of elements, so a
//! run records exactly what it used, each element can be removed to measure
//! what it is worth, and the selector can start with the least that is
//! enough.

use std::path::Path;

use serde::Serialize;

use crate::review::ReviewMode;

/// A named profile. `Bare` is the ablation baseline (Config A).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Profile {
    /// Small, well-checked changes: the task and its checks, nothing more.
    Direct,
    /// Ordinary development: compiled context, baseline, diagnosis.
    #[default]
    Standard,
    /// Hard bugs: reproduction, diagnosis and more repair rounds.
    Diagnostic,
    /// Sensitive work: everything, a blocking review, regression protection.
    HighAssurance,
    /// The benchmark baseline: one shell tool, no repair rounds.
    Bare,
}

/// One piece of scaffolding that can be switched off (`--without`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Element {
    /// Project memory, skills and the project description in the first message.
    Context,
    /// Running every check once before any work.
    Baseline,
    /// Running failed checks again before diagnosing them.
    Reproduce,
    /// Root-cause diagnosis of failures before a repair round.
    Diagnosis,
    /// Repair rounds after a failed verification.
    Repairs,
    /// Code review of the diff after the checks pass.
    Review,
    /// Masking old tool output in long conversations.
    Masking,
}

impl Element {
    pub const ALL: [Self; 7] = [
        Self::Context,
        Self::Baseline,
        Self::Reproduce,
        Self::Diagnosis,
        Self::Repairs,
        Self::Review,
        Self::Masking,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Context => "context",
            Self::Baseline => "baseline",
            Self::Reproduce => "reproduce",
            Self::Diagnosis => "diagnosis",
            Self::Repairs => "repairs",
            Self::Review => "review",
            Self::Masking => "masking",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.as_str() == s)
    }
}

/// A set of elements, small enough to keep run settings `Copy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Elements(u8);

impl Elements {
    pub const fn empty() -> Self {
        Self(0)
    }

    #[must_use]
    pub const fn with(self, e: Element) -> Self {
        Self(self.0 | (1 << e as u8))
    }

    pub const fn contains(self, e: Element) -> bool {
        self.0 & (1 << e as u8) != 0
    }

    pub fn iter(self) -> impl Iterator<Item = Element> {
        Element::ALL.into_iter().filter(move |e| self.contains(*e))
    }
}

impl FromIterator<Element> for Elements {
    fn from_iter<I: IntoIterator<Item = Element>>(it: I) -> Self {
        it.into_iter().fold(Self::empty(), Self::with)
    }
}

/// How much compiled context the first message carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContextLevel {
    /// The task alone: the ablation baseline.
    None,
    /// The task and the user's pinned rules, which only the baseline drops.
    Pinned,
    /// Memory, skills, the project description and places to look.
    Full,
}

/// Which tools the agent gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tools {
    /// Director's file, search and command tools.
    Full,
    /// As `Full`, but `write_file` only creates files: existing files change
    /// through `edit_file`. For light models (see [`ModelTier`]).
    Strict,
    /// `run_command` only (the baseline).
    ShellOnly,
}

/// How much help a model needs, from a table of known families (spec
/// §122: model-aware scaffolding).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelTier {
    /// A frontier-class coding model: the profile as chosen.
    #[default]
    Strong,
    /// A small or unknown model: never `direct`, and the strict tool set.
    Light,
}

impl ModelTier {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Strong => "strong",
            Self::Light => "light",
        }
    }
}

/// Small variants, checked first: `gpt-5-mini` is light although `gpt-5`
/// is strong.
const LIGHT_MODELS: &[&str] = &[
    "mini",
    "nano",
    "haiku",
    "flash-lite",
    "lite",
    "small",
    "tiny",
    "gemma",
    "phi-",
    "1b",
    "3b",
    "7b",
    "8b",
    "13b",
    "14b",
];

const STRONG_MODELS: &[&str] = &[
    "opus",
    "sonnet",
    "fable",
    "gpt-5",
    "gpt-4.1",
    "o3",
    "o4",
    "gemini-2.5-pro",
    "gemini-3",
    "qwen3-coder",
    "deepseek",
    "kimi-k2",
    "glm-4.5",
    "glm-4.6",
    "glm-5",
    "grok-4",
    "devstral",
    "codestral",
];

/// The tier of a model id such as `anthropic/claude-sonnet-5-5` or
/// `openrouter/qwen/qwen3-coder`. An unknown model is `Light`: assuming it
/// needs help costs a little scaffolding; assuming it does not can cost
/// the task.
pub fn model_tier(model: &str) -> ModelTier {
    let name = model.rsplit('/').next().unwrap_or(model).to_lowercase();
    let has = |pat: &str| name.contains(pat);
    if LIGHT_MODELS.iter().any(|p| has(p)) {
        ModelTier::Light
    } else if STRONG_MODELS.iter().any(|p| has(p)) {
        ModelTier::Strong
    } else {
        ModelTier::Light
    }
}

/// What a profile switches on. The runner reads only this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Scaffold {
    pub context: ContextLevel,
    pub baseline: bool,
    pub reproduce: bool,
    pub diagnosis: bool,
    pub max_repairs: u32,
    /// `Off`, or the strongest review the profile asks for.
    pub review: ReviewMode,
    pub masking: bool,
    pub tools: Tools,
}

impl Scaffold {
    /// The elements that are on.
    pub fn elements(&self) -> Vec<Element> {
        Element::ALL
            .into_iter()
            .filter(|e| match e {
                Element::Context => self.context == ContextLevel::Full,
                Element::Baseline => self.baseline,
                Element::Reproduce => self.reproduce,
                Element::Diagnosis => self.diagnosis,
                Element::Repairs => self.max_repairs > 0,
                Element::Review => self.review != ReviewMode::Off,
                Element::Masking => self.masking,
            })
            .collect()
    }

    /// This scaffold with `e` switched off.
    #[must_use]
    pub fn without(mut self, e: Element) -> Self {
        match e {
            // Removing the context keeps the user's pinned rules.
            Element::Context => {
                if self.context == ContextLevel::Full {
                    self.context = ContextLevel::Pinned;
                }
            }
            Element::Baseline => self.baseline = false,
            Element::Reproduce => self.reproduce = false,
            Element::Diagnosis => self.diagnosis = false,
            Element::Repairs => self.max_repairs = 0,
            Element::Review => self.review = ReviewMode::Off,
            Element::Masking => self.masking = false,
        }
        self
    }
}

/// Where a project keeps its default profile, in its state folder.
const DEFAULT_FILE: &str = "profile.json";

/// The project's default profile for runs that choose one automatically,
/// and who set it: promoting an RSI profile change does.
pub fn saved_default(state_dir: &Path) -> Option<(Profile, String)> {
    let b = std::fs::read(state_dir.join(DEFAULT_FILE)).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&b).ok()?;
    let name = v["profile"].as_str()?;
    let p = Profile::ALL.into_iter().find(|p| p.as_str() == name)?;
    Some((p, v["set_by"].as_str().unwrap_or("").to_owned()))
}

pub fn save_default(state_dir: &Path, p: Profile, set_by: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(state_dir)?;
    let v = serde_json::json!({
        "profile": p.as_str(),
        "set_by": set_by,
        "at": chrono::Utc::now().to_rfc3339(),
    });
    std::fs::write(state_dir.join(DEFAULT_FILE), serde_json::to_vec_pretty(&v)?)
}

impl Profile {
    pub const ALL: [Self; 5] = [
        Self::Direct,
        Self::Standard,
        Self::Diagnostic,
        Self::HighAssurance,
        Self::Bare,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Standard => "standard",
            Self::Diagnostic => "diagnostic",
            Self::HighAssurance => "high-assurance",
            Self::Bare => "bare",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            // The Phase 1-4 name for what is now `standard`.
            "full" => Some(Self::Standard),
            _ => Self::ALL.into_iter().find(|p| p.as_str() == s),
        }
    }

    /// Bumped whenever the profile's scaffold changes, so results measured
    /// under one version are never mixed with another's (spec §122:
    /// versioned strategies).
    pub const fn version(self) -> u32 {
        1
    }

    pub const fn describe(self) -> &'static str {
        match self {
            Self::Direct => {
                "the task, its checks and your pinned rules; one repair round; no memory search, skills, baseline, diagnosis or review"
            }
            Self::Standard => {
                "compiled context, baseline, reproduction, diagnosis, two repair rounds, advisory review"
            }
            Self::Diagnostic => {
                "standard plus a third repair round; for failures that need reproducing and localizing"
            }
            Self::HighAssurance => {
                "diagnostic plus a blocking review; warns when no regression check protects the change"
            }
            Self::Bare => {
                "benchmark baseline: run_command only, no masking, no repair rounds, checks only score"
            }
        }
    }

    pub const fn scaffold(self) -> Scaffold {
        let standard = Scaffold {
            context: ContextLevel::Full,
            baseline: true,
            reproduce: true,
            diagnosis: true,
            max_repairs: 2,
            review: ReviewMode::Advisory,
            masking: true,
            tools: Tools::Full,
        };
        match self {
            Self::Direct => Scaffold {
                context: ContextLevel::Pinned,
                baseline: false,
                reproduce: false,
                diagnosis: false,
                max_repairs: 1,
                review: ReviewMode::Off,
                ..standard
            },
            Self::Standard => standard,
            Self::Diagnostic => Scaffold {
                max_repairs: 3,
                ..standard
            },
            Self::HighAssurance => Scaffold {
                max_repairs: 3,
                review: ReviewMode::Blocking,
                ..standard
            },
            Self::Bare => Scaffold {
                context: ContextLevel::None,
                baseline: false,
                reproduce: false,
                diagnosis: false,
                max_repairs: 0,
                review: ReviewMode::Off,
                masking: false,
                tools: Tools::ShellOnly,
            },
        }
    }

    /// The next profile up, for bounded escalation: only along the ladder a
    /// run can climb on evidence (`direct`, `standard`, `diagnostic`).
    pub const fn escalation(self) -> Option<Self> {
        match self {
            Self::Direct => Some(Self::Standard),
            Self::Standard => Some(Self::Diagnostic),
            Self::Diagnostic | Self::HighAssurance | Self::Bare => None,
        }
    }
}

/// What the selector knows before a run starts: facts from the Goal
/// Contract, never a guess about the model.
#[derive(Debug, Clone, Copy)]
pub struct Signals<'a> {
    pub objective: &'a str,
    /// Acceptance criteria in all.
    pub criteria: usize,
    /// Of them, the ones with a command Director can run.
    pub checks: usize,
    /// Paths the goal or the project's policies protect.
    pub protected: usize,
    /// Failures Director diagnosed in this project and has not seen fixed.
    pub open_failures: usize,
    pub tier: ModelTier,
}

/// The chosen profile and the reasons, journaled with the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub profile: Profile,
    pub reasons: Vec<String>,
    /// The kind of task, for measuring which profile helps which kind:
    /// `sensitive`, `failure`, `small` or `ordinary`.
    pub category: &'static str,
}

/// Words that mark consequential work: a mistake here costs more than the
/// extra verification does.
const SENSITIVE: &[&str] = &[
    "auth",
    "authentication",
    "authorization",
    "login",
    "password",
    "passwords",
    "credential",
    "credentials",
    "secret",
    "secrets",
    "permission",
    "permissions",
    "encrypt",
    "encryption",
    "crypto",
    "payment",
    "payments",
    "billing",
    "security",
    "vulnerability",
    "cve",
    "injection",
    "privacy",
    "pii",
    "production",
    "migration",
    "migrations",
];

/// Words that describe something going wrong: the work starts by finding out
/// why, so reproduction and diagnosis pay for themselves.
const FAILURE: &[&str] = &[
    "bug",
    "bugs",
    "crash",
    "crashes",
    "crashing",
    "regression",
    "traceback",
    "exception",
    "panic",
    "panics",
    "fails",
    "failing",
    "failure",
    "failed",
    "broken",
    "flaky",
    "error",
    "errors",
    "incorrect",
    "wrong",
    "hang",
    "hangs",
    "deadlock",
    "leak",
];

/// A task this short, with a check to prove it, needs no more than `direct`.
const DIRECT_MAX_WORDS: usize = 25;

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn found<'w>(words: &'w [String], list: &[&str]) -> Vec<&'w str> {
    let mut out: Vec<&str> = words
        .iter()
        .map(String::as_str)
        .filter(|w| list.contains(w))
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The simplest sufficient profile for a task (spec §17). Deterministic:
/// the same signals always give the same profile and the same reasons.
pub fn select(s: &Signals<'_>) -> Selection {
    let w = words(s.objective);
    let sensitive = found(&w, SENSITIVE);
    if !sensitive.is_empty() {
        return Selection {
            category: "sensitive",
            profile: Profile::HighAssurance,
            reasons: vec![format!(
                "the task touches consequential ground ({})",
                sensitive.join(", ")
            )],
        };
    }
    let failure = found(&w, FAILURE);
    if !failure.is_empty() {
        return Selection {
            category: "failure",
            profile: Profile::Diagnostic,
            reasons: vec![format!(
                "the task describes a failure ({}), so it starts by reproducing and localizing it",
                failure.join(", ")
            )],
        };
    }
    let mut why_not_direct = Vec::new();
    if s.checks == 0 {
        why_not_direct.push("no runnable check proves the result".to_owned());
    }
    if w.len() > DIRECT_MAX_WORDS {
        why_not_direct.push(format!(
            "the task is {} words, more than {DIRECT_MAX_WORDS}",
            w.len()
        ));
    }
    if s.criteria > 2 {
        why_not_direct.push(format!("{} acceptance criteria", s.criteria));
    }
    if s.protected > 0 {
        why_not_direct.push(format!("{} protected path(s)", s.protected));
    }
    if s.open_failures > 0 {
        why_not_direct.push(format!(
            "{} failure(s) in this project are still open",
            s.open_failures
        ));
    }
    if s.tier == ModelTier::Light {
        why_not_direct.push("a light model starts with the full context".to_owned());
    }
    if why_not_direct.is_empty() {
        return Selection {
            category: "small",
            profile: Profile::Direct,
            reasons: vec![format!(
                "a short task ({} words) with {} runnable check(s) and nothing that marks it as hard",
                w.len(),
                s.checks
            )],
        };
    }
    Selection {
        category: "ordinary",
        profile: Profile::Standard,
        reasons: vec![format!(
            "ordinary development: {}",
            why_not_direct.join("; ")
        )],
    }
}

/// One run as the journal recorded it (see `Journal::profile_runs`).
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileRun {
    pub task_id: String,
    pub run_id: String,
    /// The profile the run started with, and its version.
    pub profile: String,
    pub version: u32,
    pub model_tier: String,
    pub category: String,
    /// Where it ended after escalations (the start if none).
    pub final_profile: String,
    pub escalations: u32,
    /// The run's final state, empty if it never finished.
    pub state: String,
    pub usage: director_contracts::Usage,
}

/// Results of one profile version on one kind of task.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProfileStats {
    pub profile: String,
    pub version: u32,
    pub category: String,
    pub runs: u32,
    pub verified: u32,
    pub escalated: u32,
    pub model_calls: u64,
    pub tokens: u64,
    pub cost_usd: f64,
}

impl ProfileStats {
    pub fn verified_rate(&self) -> f64 {
        if self.runs == 0 {
            0.0
        } else {
            f64::from(self.verified) / f64::from(self.runs)
        }
    }
}

/// Finished runs grouped by starting profile, its version and the task's
/// category (spec §122: measure which configurations improve which
/// tasks). Versions are never merged: a changed profile starts afresh.
pub fn stats(runs: &[ProfileRun]) -> Vec<ProfileStats> {
    let mut out: std::collections::BTreeMap<(String, u32, String), ProfileStats> =
        std::collections::BTreeMap::new();
    for r in runs.iter().filter(|r| !r.state.is_empty()) {
        let s = out
            .entry((r.profile.clone(), r.version, r.category.clone()))
            .or_insert_with(|| ProfileStats {
                profile: r.profile.clone(),
                version: r.version,
                category: r.category.clone(),
                runs: 0,
                verified: 0,
                escalated: 0,
                model_calls: 0,
                tokens: 0,
                cost_usd: 0.0,
            });
        s.runs += 1;
        s.verified += u32::from(r.state == "VERIFIED");
        s.escalated += u32::from(r.escalations > 0);
        s.model_calls += u64::from(r.usage.model_calls);
        s.tokens += r.usage.total_tokens();
        s.cost_usd += r.usage.cost_usd_estimate;
    }
    out.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_order_their_scaffolding() {
        let n = |p: Profile| p.scaffold().elements().len();
        assert!(n(Profile::Bare) < n(Profile::Direct));
        assert!(n(Profile::Direct) < n(Profile::Standard));
        assert_eq!(Profile::Standard.scaffold().elements(), Element::ALL);
        assert!(
            Profile::Diagnostic.scaffold().max_repairs > Profile::Standard.scaffold().max_repairs
        );
        assert_eq!(
            Profile::HighAssurance.scaffold().review,
            ReviewMode::Blocking
        );
        assert_eq!(Profile::parse("full"), Some(Profile::Standard));
        assert_eq!(
            Profile::parse("high-assurance"),
            Some(Profile::HighAssurance)
        );
        for p in Profile::ALL {
            assert_eq!(Profile::parse(p.as_str()), Some(p));
        }
    }

    #[test]
    fn elements_come_off_one_at_a_time() {
        let s = Profile::Standard.scaffold();
        for e in Element::ALL {
            let less = s.without(e);
            assert!(!less.elements().contains(&e), "{e:?}");
            assert_eq!(less.elements().len(), s.elements().len() - 1, "{e:?}");
        }
        assert_eq!(Element::parse("review"), Some(Element::Review));
    }

    #[test]
    fn the_selector_picks_the_simplest_sufficient_profile() {
        let pick = |objective: &str, checks: usize, protected: usize| {
            select(&Signals {
                objective,
                criteria: checks,
                checks,
                protected,
                open_failures: 0,
                tier: ModelTier::Strong,
            })
            .profile
        };
        assert_eq!(
            pick("Rename the helper `fmt_row` to `format_row`", 1, 0),
            Profile::Direct
        );
        assert_eq!(
            pick("Rename the helper `fmt_row` to `format_row`", 0, 0),
            Profile::Standard
        );
        assert_eq!(pick("Rename the helper", 1, 2), Profile::Standard);
        assert_eq!(
            pick("The parser crashes on empty input with a traceback", 1, 0),
            Profile::Diagnostic
        );
        assert_eq!(
            pick("Add rate limiting to the login endpoint", 1, 0),
            Profile::HighAssurance
        );
        // Word match, not substring: "authority" or "tokenizer" are not "auth".
        assert_eq!(pick("Document the authority field", 1, 0), Profile::Direct);
        let long = "word ".repeat(40);
        assert_eq!(pick(&long, 1, 0), Profile::Standard);
        let light = select(&Signals {
            objective: "Rename the helper",
            criteria: 1,
            checks: 1,
            protected: 0,
            open_failures: 0,
            tier: ModelTier::Light,
        });
        assert_eq!(light.profile, Profile::Standard, "{:?}", light.reasons);
        let s = select(&Signals {
            objective: "Fix the broken link",
            criteria: 1,
            checks: 1,
            protected: 0,
            open_failures: 0,
            tier: ModelTier::Strong,
        });
        assert_eq!(s.profile, Profile::Diagnostic);
        assert!(s.reasons[0].contains("broken"), "{:?}", s.reasons);
    }

    #[test]
    fn model_tiers_come_from_the_family_and_unknown_is_light() {
        for (m, t) in [
            ("anthropic/claude-sonnet-5-5", ModelTier::Strong),
            ("anthropic/claude-haiku-5-5", ModelTier::Light),
            ("openai/gpt-5", ModelTier::Strong),
            ("openai/gpt-5-mini", ModelTier::Light),
            ("openrouter/qwen/qwen3-coder", ModelTier::Strong),
            ("ollama/qwen2.5-coder:7b", ModelTier::Light),
            ("local/some-new-model", ModelTier::Light),
        ] {
            assert_eq!(model_tier(m), t, "{m}");
        }
    }

    #[test]
    fn stats_keep_versions_and_categories_apart() {
        let run = |profile: &str, version, category: &str, state: &str, esc| ProfileRun {
            task_id: "t".into(),
            run_id: "r".into(),
            profile: profile.into(),
            version,
            model_tier: "strong".into(),
            category: category.into(),
            final_profile: profile.into(),
            escalations: esc,
            state: state.into(),
            usage: director_contracts::Usage {
                model_calls: 2,
                tokens_in: 100,
                tokens_out: 10,
                ..Default::default()
            },
        };
        let s = stats(&[
            run("direct", 1, "small", "VERIFIED", 0),
            run("direct", 1, "small", "FAILED", 1),
            run("direct", 2, "small", "VERIFIED", 0),
            run("standard", 1, "failure", "VERIFIED", 0),
            run("standard", 1, "failure", "", 0),
        ]);
        assert_eq!(s.len(), 3);
        let d1 = &s[0];
        assert_eq!(
            (
                d1.profile.as_str(),
                d1.version,
                d1.runs,
                d1.verified,
                d1.escalated
            ),
            ("direct", 1, 2, 1, 1)
        );
        assert!((d1.verified_rate() - 0.5).abs() < 1e-9);
        assert_eq!((d1.model_calls, d1.tokens), (4, 220));
        assert_eq!(s[2].runs, 1, "an unfinished run is not counted");
    }

    #[test]
    fn escalation_is_bounded() {
        let mut p = Profile::Direct;
        let mut steps = 0;
        while let Some(next) = p.escalation() {
            p = next;
            steps += 1;
        }
        assert_eq!((p, steps), (Profile::Diagnostic, 2));
    }
}
