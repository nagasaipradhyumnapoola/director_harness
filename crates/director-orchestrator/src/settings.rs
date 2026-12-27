//! The Orchestrator's own settings (spec §45, independent settings).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Off by default: a project without an Orchestrator is managed by
    /// hand (spec §50).
    pub enabled: bool,
    /// Paused: running workers finish, nothing new starts.
    pub paused: bool,
    /// Who plans: a model as `preset/model`, or an agent CLI that can be
    /// kept from writing, as `agent/claude` (ADR-101).
    pub model: Option<String>,
    /// Who does the work: a model as `preset/model`, or an agent CLI of
    /// this computer as `agent/codex:model@effort` (see [`crate::who`]).
    /// The Orchestrator's model when unset.
    pub worker_model: Option<String>,
    /// Who else may do a piece of work. The Orchestrator chooses among
    /// them; only the user says who is on the list.
    pub other_workers: Vec<String>,
    /// An OpenAI-compatible endpoint for both, if not the preset's.
    pub base_url: Option<String>,
    /// Workers at once.
    pub max_workers: u32,
    /// Other machines that run workers, by their name in `director host
    /// list`. Set by the user only.
    pub machines: Vec<String>,
    /// Whether this computer runs workers too.
    pub work_here: bool,
    /// Work items for one goal, subagents' included.
    pub max_items: u32,
    /// How deep subagents may delegate: 0 lets only the Orchestrator
    /// create work.
    pub max_depth: u32,
    /// Attempts per item before it fails; a replacement worker takes each
    /// further attempt.
    pub max_attempts: u32,
    /// A worker's lease: past it the worker is stopped and replaced.
    pub worker_minutes: u64,
    /// Model calls per worker.
    pub worker_max_calls: u32,
    /// Tokens the Orchestrator may use in one orchestration.
    pub max_tokens: u64,
    /// Output tokens per Orchestrator turn.
    pub max_output_tokens: u32,
    /// Model turns per Orchestrator invocation.
    pub max_turns: u32,
    /// Orchestrator invocations per orchestration.
    pub max_invocations: u32,
    /// Messages each worker may send (loop protection, spec §51).
    pub max_messages_per_worker: u32,
    /// Commands that must pass on the merged result before work reaches
    /// the project, on top of the item's own checks (spec §156). Set by
    /// the user only: the Orchestrator cannot change them.
    pub integration_checks: Vec<String>,
    /// The only commands the Orchestrator may give work items as checks,
    /// on top of the integration checks. Set by the user only: nothing the
    /// Orchestrator writes is ever run as a command (spec §45).
    pub allowed_checks: Vec<String>,
    /// Seconds each check may run.
    pub check_seconds: u64,
    /// Verified work waits for the user's approval before integration.
    pub require_approval: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            paused: false,
            model: None,
            worker_model: None,
            other_workers: Vec::new(),
            base_url: None,
            max_workers: 4,
            machines: Vec::new(),
            work_here: true,
            max_items: 20,
            max_depth: 1,
            max_attempts: 2,
            worker_minutes: 30,
            worker_max_calls: 40,
            max_tokens: 1_500_000,
            max_output_tokens: 4_096,
            max_turns: 12,
            max_invocations: 60,
            max_messages_per_worker: 20,
            integration_checks: Vec::new(),
            allowed_checks: Vec::new(),
            check_seconds: 600,
            require_approval: false,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        if self.max_workers == 0 || self.max_workers > 16 {
            return Err("max_workers must be 1 to 16".into());
        }
        if self.machines.is_empty() && !self.work_here {
            return Err("workers need a machine, or this computer".into());
        }
        if self.max_items == 0 || self.max_items > 500 {
            return Err("max_items must be 1 to 500".into());
        }
        if self.max_depth > 4 {
            return Err("max_depth must be 0 to 4".into());
        }
        if self.max_attempts == 0 || self.max_attempts > 10 {
            return Err("max_attempts must be 1 to 10".into());
        }
        if self.worker_minutes == 0 || self.worker_minutes > 24 * 60 {
            return Err("worker_minutes must be 1 to 1440".into());
        }
        if self.max_turns == 0 || self.max_invocations == 0 || self.worker_max_calls == 0 {
            return Err("turn, invocation and call limits must be at least 1".into());
        }
        if let Some(m) = &self.model {
            crate::who::check_planner(m)?;
        }
        for w in self.worker_model.iter().chain(&self.other_workers) {
            crate::Who::parse(w)?;
        }
        if self.other_workers.len() > crate::who::MAX_OTHERS {
            return Err(format!(
                "at most {} other kinds of worker",
                crate::who::MAX_OTHERS
            ));
        }
        if self.check_seconds == 0 {
            return Err("check_seconds must be at least 1".into());
        }
        if self
            .integration_checks
            .iter()
            .chain(&self.allowed_checks)
            .any(|c| c.trim().is_empty() || c.contains(['\n', '\r', '\0']))
        {
            return Err("a check must be one non-empty line".into());
        }
        Ok(())
    }

    /// Whether `check` may be given to a work item by the Orchestrator:
    /// exactly one of the commands the user allowed.
    pub fn check_allowed(&self, check: &str) -> bool {
        let c = check.trim();
        self.allowed_checks
            .iter()
            .chain(&self.integration_checks)
            .any(|a| a.trim() == c)
    }

    /// Whether the Orchestrator may give work to `who`: exactly one of
    /// those the user named.
    pub fn worker_allowed(&self, who: &str) -> bool {
        self.other_workers
            .iter()
            .map(String::as_str)
            .chain(self.worker_model())
            .any(|w| w == who)
    }

    /// Who does work that names nobody.
    pub fn worker_model(&self) -> Option<&str> {
        self.worker_model.as_deref().or(self.model.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_plans_and_the_user_says_who_works() {
        let s = Settings {
            model: Some("deepseek/deepseek-chat".into()),
            worker_model: Some("agent/codex".into()),
            other_workers: vec!["agent/claude:opus".into()],
            ..Settings::default()
        };
        s.validate().expect("valid");
        assert!(s.worker_allowed("agent/codex") && s.worker_allowed("agent/claude:opus"));
        // Not the same agent with another model, nor the planner's.
        assert!(!s.worker_allowed("agent/claude") && !s.worker_allowed("deepseek/deepseek-chat"));
        let with = |f: &dyn Fn(&mut Settings)| {
            let mut s = s.clone();
            f(&mut s);
            s.validate()
        };
        with(&|s| s.model = Some("agent/codex:gpt-5@high".into())).expect("it reads only");
        with(&|s| s.model = Some("agent/gemini".into())).expect_err("it could write");
        with(&|s| s.other_workers = vec!["agent/nobody".into()]).expect_err("unknown");
        with(&|s| s.other_workers = vec!["agent/codex".into(); 9]).expect_err("too many");
    }
}
