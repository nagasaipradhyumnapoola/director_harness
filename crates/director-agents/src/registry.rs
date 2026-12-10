//! Registry of external agent CLIs (ADR-012): the agents Orca supports.
//!
//! `verified: true` means the headless flags were checked against the
//! vendor's docs. Unverified entries are probed by `director doctor`
//! (`--help` must mention every flag) before Director runs them. CLI flags
//! drift between releases, so this table is data, not code paths.
//!
//! `tui` says how to start the agent's own interactive interface in a
//! terminal and hand it the first prompt. The command names and prompt
//! modes follow Orca's agent catalogue (v1.4.304, MIT), which runs every
//! agent this way; Director uses them for agents with no headless or ACP
//! mode, and for terminal sessions the user opens.

use serde::Serialize;

/// How the CLI's stdout is read in headless mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputDialect {
    /// Claude Code `--output-format stream-json`: final `{"type":"result"}` line.
    ClaudeStreamJson,
    /// Codex `exec --json`: `item.completed` and `turn.completed` events.
    CodexJsonl,
    /// Some JSON-lines format we forward as-is and read best-effort.
    GenericJsonl,
    /// Plain text.
    Text,
}

/// Non-interactive invocation. `{prompt}` and `{model}` are placeholders.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Headless {
    pub args: &'static [&'static str],
    /// Added only when a model is chosen.
    pub model_args: &'static [&'static str],
    /// Lets the agent edit files in the workspace without asking.
    pub edit_args: &'static [&'static str],
    /// Lets the agent do anything (commands included) without asking.
    /// Only used when the user passes `--agent-permissions full`.
    pub full_args: &'static [&'static str],
    /// Read-only mode, for reviewing: the agent may read and think but not
    /// change files. Empty when the CLI has no such mode.
    pub review_args: &'static [&'static str],
    /// Send the prompt on stdin, putting these arguments where `{prompt}`
    /// was. Avoids argument-length limits (32 KiB on Windows) and quoting.
    pub stdin_prompt: Option<&'static [&'static str]>,
    pub output: OutputDialect,
}

/// How the first prompt reaches an agent's interactive interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "mode", content = "value")]
pub enum PromptInput {
    /// As the last argument; `separated` puts `--` before it, so a prompt
    /// that starts with `-` is not read as a flag.
    Argv { separated: bool },
    /// After this flag, e.g. Gemini's `-i <prompt>`.
    Flag(&'static str),
    /// Typed into the interface once it is up, as one bracketed paste
    /// followed by Enter.
    Paste,
}

/// Interactive launch in a terminal.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Tui {
    /// Executable when it differs from the detected one (DeepSeek Harness
    /// ships its interface as `dsh-tui`).
    pub binary: Option<&'static str>,
    /// Arguments before the prompt, e.g. Kiro's `chat --tui`.
    pub args: &'static [&'static str],
    pub prompt: PromptInput,
}

impl Tui {
    /// How to start this interface with `prompt`: the arguments that follow
    /// the executable, and the text to paste once the interface is up when
    /// the prompt cannot go on the command line. A prompt that starts with
    /// `-` goes on the command line only after `--`; where the agent takes no
    /// `--`, it is pasted instead, so it can never be read as a flag.
    pub fn start(&self, prompt: &str) -> (Vec<String>, Option<String>) {
        let mut args: Vec<String> = self.args.iter().map(|a| (*a).to_owned()).collect();
        let flag_like = prompt.trim_start().starts_with('-');
        match self.prompt {
            PromptInput::Argv { separated: true } => {
                args.push("--".to_owned());
                args.push(prompt.to_owned());
                (args, None)
            }
            PromptInput::Argv { separated: false } | PromptInput::Flag(_) if flag_like => {
                (args, Some(prompt.to_owned()))
            }
            PromptInput::Argv { separated: false } => {
                args.push(prompt.to_owned());
                (args, None)
            }
            PromptInput::Flag(f) => {
                args.push(f.to_owned());
                args.push(prompt.to_owned());
                (args, None)
            }
            PromptInput::Paste => (args, Some(prompt.to_owned())),
        }
    }
}

const fn tui(args: &'static [&'static str], prompt: PromptInput) -> Option<Tui> {
    Some(Tui {
        binary: None,
        args,
        prompt,
    })
}

const ARGV: PromptInput = PromptInput::Argv { separated: false };
const ARGV_SEP: PromptInput = PromptInput::Argv { separated: true };
const PASTE: PromptInput = PromptInput::Paste;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct AgentSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub vendor: &'static str,
    pub docs: &'static str,
    /// Executable names to look for on PATH, in order.
    pub binaries: &'static [&'static str],
    pub headless: Option<Headless>,
    /// Arguments that start the CLI as an ACP (Agent Client Protocol) server.
    pub acp_args: Option<&'static [&'static str]>,
    pub tui: Option<Tui>,
    pub verified: bool,
}

/// How Director talks to an agent CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentTransport {
    /// One non-interactive run; output read from stdout.
    Headless,
    /// Agent Client Protocol session over stdio.
    Acp,
}

impl AgentSpec {
    /// Headless when the registry has it (more agents verified), else ACP.
    pub const fn default_transport(&self) -> Option<AgentTransport> {
        if self.headless.is_some() {
            Some(AgentTransport::Headless)
        } else if self.acp_args.is_some() {
            Some(AgentTransport::Acp)
        } else {
            None
        }
    }

    pub const fn supports(&self, t: AgentTransport) -> bool {
        match t {
            AgentTransport::Headless => self.headless.is_some(),
            AgentTransport::Acp => self.acp_args.is_some(),
        }
    }

    pub const fn tier(&self) -> &'static str {
        match (self.headless.is_some(), self.acp_args.is_some()) {
            (true, true) => "headless+acp",
            (true, false) => "headless",
            (false, true) => "acp",
            (false, false) if self.tui.is_some() => "tui",
            (false, false) => "detect-only",
        }
    }
}

/// An agent Director reaches only through its interactive interface.
const fn tui_only(
    id: &'static str,
    name: &'static str,
    vendor: &'static str,
    docs: &'static str,
    binaries: &'static [&'static str],
    tui: Option<Tui>,
) -> AgentSpec {
    AgentSpec {
        id,
        name,
        vendor,
        docs,
        binaries,
        headless: None,
        acp_args: None,
        tui,
        verified: false,
    }
}

const NONE: &[&str] = &[];

pub const AGENTS: &[AgentSpec] = &[
    AgentSpec {
        id: "claude",
        name: "Claude Code",
        vendor: "Anthropic",
        docs: "https://docs.anthropic.com/claude/docs/claude-code",
        binaries: &["claude"],
        headless: Some(Headless {
            args: &[
                "-p",
                "{prompt}",
                "--output-format",
                "stream-json",
                "--verbose",
            ],
            model_args: &["--model", "{model}"],
            edit_args: &["--permission-mode", "acceptEdits"],
            full_args: &["--dangerously-skip-permissions"],
            // The repo under review is untrusted: only read tools exist, no
            // MCP servers start, and the repo's own `.claude/` settings
            // (hooks, permissions) are not loaded. The user's settings are.
            review_args: &[
                "--permission-mode",
                "default",
                "--setting-sources",
                "user",
                "--strict-mcp-config",
                "--disable-slash-commands",
                "--tools",
                "Read,Grep,Glob",
            ],
            stdin_prompt: Some(&[]),
            output: OutputDialect::ClaudeStreamJson,
        }),
        acp_args: None,
        tui: tui(NONE, ARGV_SEP),
        verified: true,
    },
    AgentSpec {
        id: "codex",
        name: "Codex",
        vendor: "OpenAI",
        docs: "https://github.com/openai/codex",
        binaries: &["codex"],
        headless: Some(Headless {
            args: &["exec", "--json", "--skip-git-repo-check", "{prompt}"],
            model_args: &["-m", "{model}"],
            edit_args: &["--sandbox", "workspace-write"],
            full_args: &["--dangerously-bypass-approvals-and-sandbox"],
            // OS-enforced read-only sandbox; the repo's execpolicy `.rules`
            // files are ignored so they cannot pre-approve commands.
            review_args: &["--sandbox", "read-only", "--ignore-rules"],
            stdin_prompt: Some(&["-"]),
            output: OutputDialect::CodexJsonl,
        }),
        acp_args: None,
        tui: tui(NONE, ARGV_SEP),
        verified: true,
    },
    AgentSpec {
        id: "gemini",
        name: "Gemini CLI",
        vendor: "Google",
        docs: "https://github.com/google-gemini/gemini-cli",
        binaries: &["gemini"],
        headless: Some(Headless {
            args: &["-p", "{prompt}", "--output-format", "stream-json"],
            model_args: &["-m", "{model}"],
            edit_args: &["--approval-mode", "auto_edit"],
            full_args: &["--yolo"],
            review_args: &[],
            stdin_prompt: None,
            output: OutputDialect::GenericJsonl,
        }),
        acp_args: Some(&["--experimental-acp"]),
        tui: tui(NONE, PromptInput::Flag("-i")),
        verified: false,
    },
    AgentSpec {
        id: "qwen",
        name: "Qwen Code",
        vendor: "Alibaba Qwen",
        docs: "https://github.com/QwenLM/qwen-code",
        binaries: &["qwen"],
        headless: Some(Headless {
            args: &["-p", "{prompt}", "--output-format", "stream-json"],
            model_args: &["-m", "{model}"],
            edit_args: &["--approval-mode", "auto_edit"],
            full_args: &["--yolo"],
            review_args: &[],
            stdin_prompt: None,
            output: OutputDialect::GenericJsonl,
        }),
        acp_args: Some(&["--experimental-acp"]),
        tui: tui(NONE, PASTE),
        verified: false,
    },
    AgentSpec {
        id: "cursor",
        name: "Cursor CLI",
        vendor: "Cursor",
        docs: "https://cursor.com/cli",
        binaries: &["cursor-agent"],
        headless: Some(Headless {
            args: &["-p", "{prompt}", "--output-format", "stream-json"],
            model_args: &["--model", "{model}"],
            edit_args: NONE,
            full_args: &["--force"],
            review_args: &[],
            stdin_prompt: None,
            output: OutputDialect::GenericJsonl,
        }),
        acp_args: None,
        tui: tui(NONE, ARGV),
        verified: false,
    },
    AgentSpec {
        id: "opencode",
        name: "OpenCode",
        vendor: "OpenCode",
        docs: "https://opencode.ai/docs/cli/",
        binaries: &["opencode"],
        headless: Some(Headless {
            args: &["run", "--format", "json", "{prompt}"],
            model_args: &["-m", "{model}"],
            edit_args: NONE,
            full_args: NONE,
            review_args: &[],
            stdin_prompt: None,
            output: OutputDialect::GenericJsonl,
        }),
        acp_args: Some(&["acp"]),
        tui: tui(NONE, PromptInput::Flag("--prompt")),
        verified: false,
    },
    AgentSpec {
        id: "copilot",
        name: "GitHub Copilot CLI",
        vendor: "GitHub",
        docs: "https://docs.github.com/en/copilot/how-tos/set-up/install-copilot-cli",
        binaries: &["copilot"],
        headless: Some(Headless {
            args: &["-p", "{prompt}"],
            model_args: &["--model", "{model}"],
            edit_args: NONE,
            full_args: &["--allow-all-tools"],
            review_args: &[],
            stdin_prompt: None,
            output: OutputDialect::Text,
        }),
        acp_args: None,
        tui: tui(NONE, PromptInput::Flag("-i")),
        verified: false,
    },
    AgentSpec {
        id: "aider",
        name: "Aider",
        vendor: "Aider",
        docs: "https://aider.chat/docs/",
        binaries: &["aider"],
        headless: Some(Headless {
            args: &[
                "--message",
                "{prompt}",
                "--no-auto-commits",
                "--no-pretty",
                "--yes-always",
            ],
            model_args: &["--model", "{model}"],
            edit_args: NONE,
            full_args: NONE,
            review_args: &[],
            stdin_prompt: None,
            output: OutputDialect::Text,
        }),
        acp_args: None,
        tui: tui(NONE, PASTE),
        verified: true,
    },
    AgentSpec {
        id: "goose",
        name: "Goose",
        vendor: "Block",
        docs: "https://goose-docs.ai/docs/quickstart/",
        binaries: &["goose"],
        headless: Some(Headless {
            args: &["run", "-t", "{prompt}"],
            model_args: NONE,
            edit_args: NONE,
            full_args: NONE,
            review_args: &[],
            stdin_prompt: None,
            output: OutputDialect::Text,
        }),
        acp_args: Some(&["acp"]),
        tui: tui(NONE, PASTE),
        verified: false,
    },
    AgentSpec {
        id: "amp",
        name: "Amp",
        vendor: "Amp",
        docs: "https://ampcode.com/manual#install",
        binaries: &["amp"],
        headless: Some(Headless {
            args: &["-x", "{prompt}"],
            model_args: NONE,
            edit_args: NONE,
            full_args: &["--dangerously-allow-all"],
            review_args: &[],
            stdin_prompt: None,
            output: OutputDialect::Text,
        }),
        acp_args: None,
        tui: tui(NONE, PASTE),
        verified: false,
    },
    AgentSpec {
        id: "droid",
        name: "Droid",
        vendor: "Factory",
        docs: "https://docs.factory.ai/cli/getting-started/quickstart",
        binaries: &["droid"],
        headless: Some(Headless {
            args: &["exec", "{prompt}"],
            model_args: &["-m", "{model}"],
            edit_args: &["--auto", "low"],
            full_args: &["--auto", "high"],
            review_args: &[],
            stdin_prompt: None,
            output: OutputDialect::Text,
        }),
        acp_args: None,
        tui: tui(NONE, ARGV),
        verified: false,
    },
    AgentSpec {
        id: "crush",
        name: "Charm Crush",
        vendor: "Charm",
        docs: "https://github.com/charmbracelet/crush",
        binaries: &["crush"],
        headless: Some(Headless {
            args: &["run", "{prompt}"],
            model_args: NONE,
            edit_args: NONE,
            full_args: NONE,
            review_args: &[],
            stdin_prompt: None,
            output: OutputDialect::Text,
        }),
        acp_args: None,
        tui: tui(NONE, PASTE),
        verified: false,
    },
    AgentSpec {
        id: "auggie",
        name: "Auggie",
        vendor: "Augment",
        docs: "https://docs.augmentcode.com/cli/overview",
        binaries: &["auggie"],
        headless: Some(Headless {
            args: &["--print", "{prompt}"],
            model_args: NONE,
            edit_args: NONE,
            full_args: NONE,
            review_args: &[],
            stdin_prompt: None,
            output: OutputDialect::Text,
        }),
        acp_args: None,
        tui: tui(NONE, PASTE),
        verified: false,
    },
    AgentSpec {
        id: "deepseek-harness",
        name: "DeepSeek Harness",
        vendor: "DeepSeek",
        docs: "https://deepseek-harness.github.io/deepseek-harness/",
        binaries: &["dsh"],
        headless: None,
        acp_args: Some(&["--profile", "acp"]),
        tui: Some(Tui {
            binary: Some("dsh-tui"),
            args: &["."],
            prompt: PASTE,
        }),
        verified: false,
    },
    tui_only(
        "muse",
        "Muse Code",
        "Meta",
        "https://dev.meta.ai/docs/muse-code",
        &["muse"],
        // No `--trust-workspace`: whether this folder may be trusted is the
        // user's answer to the agent's own question, not Director's.
        tui(NONE, PASTE),
    ),
    tui_only(
        "grok",
        "Grok CLI",
        "xAI",
        "https://x.ai/cli",
        &["grok"],
        tui(NONE, ARGV_SEP),
    ),
    tui_only("pi", "Pi", "Pi", "https://pi.dev", &["pi"], tui(NONE, ARGV)),
    tui_only(
        "omp",
        "OMP",
        "OMP",
        "https://omp.sh",
        &["omp"],
        tui(NONE, ARGV),
    ),
    tui_only(
        "prime-agent",
        "Prime Agent",
        "Prime Intellect",
        "https://github.com/PrimeIntellect-ai/prime-agent",
        &["prime-agent", "prime"],
        tui(NONE, ARGV_SEP),
    ),
    tui_only(
        "antigravity",
        "Antigravity",
        "Google",
        "https://antigravity.google/docs/getting-started?tab=cli",
        &["agy", "antigravity"],
        tui(NONE, PASTE),
    ),
    tui_only(
        "ante",
        "Ante",
        "Antigma Labs",
        "https://github.com/AntigmaLabs/ante-preview",
        &["ante"],
        tui(NONE, PASTE),
    ),
    tui_only(
        "kilocode",
        "Kilocode",
        "Kilo",
        "https://kilo.ai/docs/cli",
        &["kilo", "kilocode"],
        tui(NONE, PASTE),
    ),
    tui_only(
        "kiro",
        "Kiro",
        "Kiro",
        "https://kiro.dev/docs/cli/",
        &["kiro-cli", "kiro"],
        tui(&["chat", "--tui"], PASTE),
    ),
    tui_only(
        "autohand",
        "Autohand",
        "Autohand",
        "https://github.com/autohandai/code-cli",
        &["autohand"],
        tui(NONE, PASTE),
    ),
    tui_only(
        "cline",
        "Cline",
        "Cline",
        "https://docs.cline.bot/cline-cli/overview",
        &["cline"],
        tui(NONE, PASTE),
    ),
    tui_only(
        "codebuddy",
        "CodeBuddy",
        "Tencent",
        "https://www.codebuddy.ai/cli",
        &["codebuddy", "cbc"],
        tui(NONE, ARGV),
    ),
    tui_only(
        "codebuff",
        "Codebuff",
        "Codebuff",
        "https://www.codebuff.com/docs/help/quick-start",
        &["codebuff"],
        tui(NONE, PASTE),
    ),
    tui_only(
        "freebuff",
        "Freebuff",
        "Freebuff",
        "https://freebuff.com/cli",
        &["freebuff"],
        tui(NONE, PASTE),
    ),
    tui_only(
        "command-code",
        "Command Code",
        "Command Code",
        "https://commandcode.ai/docs/quickstart",
        &["command-code", "commandcode"],
        // No `--trust`, for the same reason as Muse's.
        tui(NONE, ARGV),
    ),
    tui_only(
        "reasonix",
        "Reasonix",
        "Reasonix",
        "https://github.com/esengine/DeepSeek-Reasonix",
        &["reasonix"],
        tui(NONE, PASTE),
    ),
    tui_only(
        "zcode",
        "ZCode",
        "Z.ai",
        "https://zcode.z.ai/en/docs",
        &["zcode"],
        tui(NONE, PASTE),
    ),
    tui_only(
        "continue",
        "Continue",
        "Continue",
        "https://docs.continue.dev/cli/quickstart",
        &["cn"],
        tui(NONE, PASTE),
    ),
    tui_only(
        "devin",
        "Devin",
        "Cognition",
        "https://devin.ai/cli",
        &["devin"],
        tui(NONE, ARGV_SEP),
    ),
    tui_only(
        "kimi",
        "Kimi Code",
        "Moonshot",
        "https://www.kimi.com/code/docs/en/kimi-code-cli/getting-started.html",
        &["kimi", "kimi-code"],
        tui(NONE, PASTE),
    ),
    tui_only(
        "mistral-vibe",
        "Mistral Vibe",
        "Mistral",
        "https://github.com/mistralai/mistral-vibe",
        &["vibe", "mistral-vibe"],
        tui(NONE, PASTE),
    ),
    tui_only(
        "minimax",
        "MiniMax",
        "MiniMax",
        "https://www.minimax.chat",
        &["mcode", "minimax"],
        tui(NONE, ARGV_SEP),
    ),
    tui_only(
        "qoder",
        "Qoder CLI",
        "Qoder",
        "https://docs.qoder.com/cli",
        &["qodercli", "qoder"],
        tui(NONE, PASTE),
    ),
    tui_only(
        "rovo",
        "Rovo Dev",
        "Atlassian",
        "https://support.atlassian.com/rovo/docs/install-and-run-rovo-dev-cli-on-your-device/",
        &["acli"],
        tui(&["rovodev", "run"], PASTE),
    ),
    tui_only(
        "hermes",
        "Hermes",
        "Nous Research",
        "https://hermes-agent.nousresearch.com/docs/",
        &["hermes"],
        tui(&["--tui"], PASTE),
    ),
    tui_only(
        "openclaw",
        "OpenClaw",
        "OpenClaw",
        "https://github.com/openclaw/openclaw",
        &["openclaw"],
        tui(NONE, PASTE),
    ),
    tui_only(
        "trae",
        "Trae",
        "Trae",
        "https://www.trae.ai/",
        &["traecli"],
        tui(NONE, ARGV_SEP),
    ),
    tui_only(
        "openclaude",
        "OpenClaude",
        "OpenClaude",
        "https://www.npmjs.com/package/@gitlawb/openclaude",
        &["openclaude"],
        tui(NONE, ARGV),
    ),
    tui_only(
        "opencode2",
        "OpenCode 2",
        "SST",
        "https://opencode.ai/docs/",
        &["opencode2"],
        tui(&["--standalone"], PromptInput::Flag("--prompt")),
    ),
    tui_only(
        "mimo-code",
        "MiMo Code",
        "Xiaomi",
        "https://mimo.xiaomi.com",
        &["mimo"],
        tui(NONE, PromptInput::Flag("--prompt")),
    ),
    tui_only(
        "qoder-cn",
        "Qoder CLI China",
        "Qoder",
        "https://qoder.cn",
        &["qoderclicn", "qodercn"],
        tui(NONE, PASTE),
    ),
    tui_only(
        "jcode",
        "Jcode",
        "Jcode",
        "https://jcode.sh",
        &["jcode"],
        tui(NONE, PASTE),
    ),
];

pub fn find(id: &str) -> Option<&'static AgentSpec> {
    AGENTS.iter().find(|a| a.id.eq_ignore_ascii_case(id))
}

/// Whether the agent's headless output includes its own spend, which is what
/// lets Director enforce a cost budget on it. Only Claude Code's final
/// `result` event carries `total_cost_usd` today.
pub fn reports_cost(spec: &AgentSpec) -> bool {
    spec.headless
        .is_some_and(|h| h.output == OutputDialect::ClaudeStreamJson)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_unique_and_templates_have_prompt() {
        let mut ids: Vec<_> = AGENTS.iter().map(|a| a.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), AGENTS.len());
        for a in AGENTS {
            if let Some(h) = a.headless {
                assert!(h.args.contains(&"{prompt}"), "{} has no {{prompt}}", a.id);
                assert!(
                    h.model_args.is_empty() || h.model_args.contains(&"{model}"),
                    "{}",
                    a.id
                );
            }
        }
    }

    /// Every agent Orca v1.4.304 launches (its `tui-agent-config`), by the
    /// command Orca detects. Claude Agent Teams is left out: it is Orca's
    /// own wrapper around `claude`.
    const ORCA_AGENT_COMMANDS: &[&str] = &[
        "claude",
        "codebuddy",
        "openclaude",
        "codex",
        "autohand",
        "ante",
        "traecli",
        "opencode",
        "opencode2",
        "mimo",
        "mcode",
        "pi",
        "omp",
        "prime-agent",
        "qodercli",
        "qoderclicn",
        "gemini",
        "agy",
        "aider",
        "goose",
        "amp",
        "kilo",
        "kiro-cli",
        "crush",
        "auggie",
        "cline",
        "freebuff",
        "codebuff",
        "command-code",
        "cn",
        "cursor-agent",
        "droid",
        "kimi",
        "vibe",
        "qwen",
        "acli",
        "hermes",
        "openclaw",
        "copilot",
        "grok",
        "muse",
        "dsh",
        "zcode",
        "devin",
        "jcode",
        "reasonix",
    ];

    #[test]
    fn every_orca_agent_is_in_the_registry() {
        for cmd in ORCA_AGENT_COMMANDS {
            assert!(
                AGENTS.iter().any(|a| a.binaries.contains(cmd)),
                "no registry entry detects `{cmd}`"
            );
        }
    }

    #[test]
    fn a_prompt_like_a_flag_is_never_read_as_one() {
        let plain = Tui {
            binary: None,
            args: &["chat"],
            prompt: ARGV,
        };
        assert_eq!(
            plain.start("fix it"),
            (vec!["chat".into(), "fix it".into()], None)
        );
        assert_eq!(
            plain.start("--dangerously-skip"),
            (vec!["chat".into()], Some("--dangerously-skip".into()))
        );
        let sep = Tui {
            prompt: ARGV_SEP,
            ..plain
        };
        assert_eq!(
            sep.start("-rf"),
            (vec!["chat".into(), "--".into(), "-rf".into()], None)
        );
        let flag = Tui {
            prompt: PromptInput::Flag("-i"),
            ..plain
        };
        assert_eq!(flag.start("-x").1, Some("-x".into()));
        assert_eq!(
            flag.start("go").0,
            vec!["chat".to_owned(), "-i".into(), "go".into()]
        );
    }

    #[test]
    fn every_agent_can_be_started_some_way() {
        for a in AGENTS.iter().filter(|a| a.id != "echo") {
            assert!(
                a.headless.is_some() || a.acp_args.is_some() || a.tui.is_some(),
                "{} has no way to run",
                a.id
            );
            if let Some(t) = a.tui {
                if let PromptInput::Flag(f) = t.prompt {
                    assert!(f.starts_with('-'), "{}: {f}", a.id);
                }
                assert!(t.args.iter().all(|x| !x.contains("{prompt}")), "{}", a.id);
            }
        }
        assert_eq!(find("trae").map(AgentSpec::tier), Some("tui"));
        for a in AGENTS {
            if let Some(t) = a.tui {
                assert!(
                    t.args.iter().all(|x| !x.starts_with("--trust")),
                    "{}: Director never answers a workspace trust question",
                    a.id
                );
            }
        }
        assert_eq!(find("claude").map(AgentSpec::tier), Some("headless"));
    }
}
