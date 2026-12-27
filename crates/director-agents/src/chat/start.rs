//! How each agent is started to talk over ACP. Some speak it themselves,
//! for others there is a program that does.

use std::path::PathBuf;

use crate::registry::{AgentSpec, OutputDialect};
use crate::{detect, registry};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Speaks {
    /// A program of its own, instead of the agent's.
    pub program: Option<&'static str>,
    pub args: &'static [&'static str],
    /// What installs that program.
    pub install: Option<&'static str>,
}

const fn by(program: &'static str, install: &'static str) -> Speaks {
    Speaks {
        program: Some(program),
        args: &[],
        install: Some(install),
    }
}

/// A program that comes with the agent's own.
const fn beside(program: &'static str) -> Speaks {
    Speaks {
        program: Some(program),
        args: &[],
        install: None,
    }
}

const fn itself(args: &'static [&'static str]) -> Speaks {
    Speaks {
        program: None,
        args,
        install: None,
    }
}

/// From the public ACP registry and the agents' own documentation.
const ALL: &[(&str, Speaks)] = &[
    (
        "claude",
        by(
            "claude-agent-acp",
            "npm install -g @agentclientprotocol/claude-agent-acp",
        ),
    ),
    (
        "codex",
        by("codex-acp", "npm install -g @agentclientprotocol/codex-acp"),
    ),
    ("pi", by("pi-acp", "npm install -g pi-acp")),
    ("mistral-vibe", beside("vibe-acp")),
    ("grok", itself(&["agent", "stdio"])),
    ("droid", itself(&["exec", "--output-format", "acp-daemon"])),
    ("autohand", itself(&["--acp"])),
    ("codebuddy", itself(&["--acp"])),
    ("qoder", itself(&["--acp"])),
    ("muse", itself(&["acp"])),
    ("copilot", itself(&["--acp"])),
    ("auggie", itself(&["--acp"])),
    ("cline", itself(&["--acp"])),
    ("cursor", itself(&["acp"])),
    ("kilocode", itself(&["acp"])),
    ("kimi", itself(&["acp"])),
    ("kiro", itself(&["acp"])),
    ("devin", itself(&["acp"])),
    ("hermes", itself(&["acp"])),
    ("antigravity", itself(&["acp"])),
    ("omp", itself(&["acp"])),
    ("mimo-code", itself(&["acp"])),
];

/// How `agent` talks, if it does.
#[must_use]
pub fn speaks(agent: &str) -> Option<Speaks> {
    let known = ALL.iter().find(|(id, _)| *id == agent).map(|(_, s)| *s);
    known.or_else(|| registry::find(agent)?.acp_args.map(itself))
}

/// Whether Director can speak ACP for `a`: it runs the agent once for each
/// message, and tells what that prints (see [`super::bridge`]).
#[must_use]
pub fn bridged(a: &AgentSpec) -> bool {
    a.headless
        .is_some_and(|h| h.output != OutputDialect::GenericJsonl)
}

/// How a chat with an agent is started on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Way {
    /// This program speaks ACP.
    Speaks(PathBuf),
    /// The agent's own program, which Director speaks for.
    Bridged(PathBuf),
}

/// The way to talk with `a` in the app, when what that takes is here. A
/// program that speaks for itself comes first: it can ask while it works.
#[must_use]
pub fn way(a: &AgentSpec) -> Option<Way> {
    let own = speaks(a.id).and_then(|s| match s.program {
        Some(p) => detect::which(p),
        None => detect::locate(a),
    });
    own.map(Way::Speaks).or_else(|| {
        let exe = bridged(a).then(|| detect::locate(a)).flatten();
        exe.map(Way::Bridged)
    })
}

/// Whether `a` can be talked to in the app, once it is installed.
#[must_use]
pub fn talks(a: &AgentSpec) -> bool {
    speaks(a.id).is_some() || bridged(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_agent_that_talks_is_one_director_knows() {
        for (id, s) in ALL {
            assert!(registry::find(id).is_some(), "{id}");
            assert!(s.program.is_some() || s.install.is_none(), "{id}");
            assert!(s.program.is_some() || !s.args.is_empty(), "{id}");
        }
        assert_eq!(
            speaks("gemini").map(|s| s.args),
            Some(["--acp"].as_slice()),
            "as the registry has it"
        );
        assert!(speaks("aider").is_none());
        let talks = |id: &str| talks(registry::find(id).expect(id));
        for id in ["claude", "codex", "aider", "amp", "crush", "cursor", "pi"] {
            assert!(talks(id), "{id}");
        }
        assert!(!talks("ante"), "it has only its terminal");
    }
}
