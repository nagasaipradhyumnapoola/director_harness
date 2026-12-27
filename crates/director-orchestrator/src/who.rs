//! Who does a piece of work: a model in Director's own runtime, or an agent
//! CLI of this computer (ADR-099). Both are one line of text, so settings,
//! a work item and a command line say it alike: `preset/model`, or
//! `agent/codex`, `agent/codex:gpt-5@high`.

use std::sync::Arc;

use director_agents::choices;
use director_core::runner::Backend;
use director_providers::ModelProvider;

/// The efforts agents know. Only these are taken from the end of a model's
/// name, which may have an `@` of its own.
const EFFORTS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

/// The most kinds of worker there are to choose from.
pub const MAX_OTHERS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub id: &'static str,
    /// The agent's usual one, without it.
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    /// As `preset/model` or `account@preset/model`.
    Model(String),
    Agent(Agent),
}

impl Who {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let Some(rest) = text.strip_prefix("agent/") else {
            return if text.contains('/') && director_core::advisor::valid_target(text) {
                Ok(Self::Model(text.to_owned()))
            } else {
                Err(format!(
                    "`{text}` is neither a model (`preset/model`) nor an agent (`agent/codex`)"
                ))
            };
        };
        let (rest, effort) = match rest.rsplit_once('@') {
            Some((r, e)) if EFFORTS.contains(&e) => (r, Some(e.to_owned())),
            _ => (rest, None),
        };
        let (id, model) = match rest.split_once(':') {
            Some((id, m)) => (id, Some(m.to_owned())),
            None => (rest, None),
        };
        let spec = director_agents::find(id).ok_or_else(|| format!("there is no agent `{id}`"))?;
        if spec.default_transport().is_none() {
            return Err(format!(
                "{} works only with somebody at its terminal, so it cannot be a worker",
                spec.name
            ));
        }
        if let Some(m) = &model {
            choices::check_model(m)?;
        }
        if let Some(e) = &effort {
            choices::effort_args(spec, e)?;
        }
        Ok(Self::Agent(Agent {
            id: spec.id,
            model,
            effort,
        }))
    }
}

/// Whether `text` can plan: a model, or an agent with a mode in which it
/// can only read.
pub fn check_planner(text: &str) -> Result<(), String> {
    match Who::parse(text)? {
        Who::Model(_) => Ok(()),
        Who::Agent(a) => match director_agents::find(a.id) {
            Some(s) if director_core::agent_model::can_think(s) => Ok(()),
            _ => Err(format!(
                "{} has no mode in which it can only read, so it cannot plan; Claude Code and \
                 Codex can",
                a.id
            )),
        },
    }
}

/// Makes what does the work, from what the user has connected and
/// installed.
pub trait Hands: Send + Sync {
    /// The model called `name`.
    fn model(&self, name: &str) -> Result<Arc<dyn ModelProvider>, String>;
    fn agent(&self, agent: &Agent) -> Result<Backend<'static>, String>;
}

/// One model for all work, whatever is asked for.
pub struct OneModel(pub Arc<dyn ModelProvider>);

impl Hands for OneModel {
    fn model(&self, _: &str) -> Result<Arc<dyn ModelProvider>, String> {
        Ok(self.0.clone())
    }

    fn agent(&self, agent: &Agent) -> Result<Backend<'static>, String> {
        Err(format!("{} cannot work here", agent.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &'static str, model: Option<&str>, effort: Option<&str>) -> Who {
        Who::Agent(Agent {
            id,
            model: model.map(Into::into),
            effort: effort.map(Into::into),
        })
    }

    #[test]
    fn a_worker_is_a_model_or_an_agent() {
        let ok = |t: &str| Who::parse(t).expect(t);
        assert_eq!(ok("agent/codex"), agent("codex", None, None));
        assert_eq!(ok("agent/codex@high"), agent("codex", None, Some("high")));
        assert_eq!(
            ok(" agent/claude:opus@max "),
            agent("claude", Some("opus"), Some("max"))
        );
        // A model's own signs stay with it.
        assert_eq!(
            ok("agent/codex:local/qwen3:8b@q4"),
            agent("codex", Some("local/qwen3:8b@q4"), None)
        );
        for m in ["deepseek/deepseek-chat", "work@openai/gpt-5"] {
            assert_eq!(ok(m), Who::Model(m.into()));
        }
        for bad in [
            "",
            "codex",
            "agent/",
            "agent/nobody",
            "agent/codex:-x",
            "agent/codex:a b",
            "agent/claude:",
            "a/b; rm",
        ] {
            assert!(Who::parse(bad).is_err(), "{bad}");
        }
    }
}
