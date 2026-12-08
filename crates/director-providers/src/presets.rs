//! Vendor presets on top of the three protocol families (ADR-008).
//!
//! Base URLs can be overridden with `DIRECTOR_<PRESET>_BASE_URL`, e.g.
//! `DIRECTOR_OPENAI_BASE_URL`. Any OpenAI-compatible server not listed here
//! works through the `openai-compatible` preset plus `--base-url`.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Anthropic,
    OpenAiChat,
    Gemini,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub protocol: Protocol,
    pub base_url: &'static str,
    /// Env vars checked in order for the API key. Empty = no key needed.
    pub key_env: &'static [&'static str],
    /// Whether a key is required (local servers usually do not need one).
    pub key_required: bool,
    /// Field name for the output-token limit.
    pub max_tokens_field: &'static str,
}

const fn openai_like(
    id: &'static str,
    label: &'static str,
    base_url: &'static str,
    key_env: &'static [&'static str],
) -> Preset {
    Preset {
        id,
        label,
        protocol: Protocol::OpenAiChat,
        base_url,
        key_env,
        key_required: true,
        max_tokens_field: "max_tokens",
    }
}

const fn local(
    id: &'static str,
    label: &'static str,
    base_url: &'static str,
    key_env: &'static [&'static str],
) -> Preset {
    Preset {
        id,
        label,
        protocol: Protocol::OpenAiChat,
        base_url,
        key_env,
        key_required: false,
        max_tokens_field: "max_tokens",
    }
}

pub const PRESETS: &[Preset] = &[
    Preset {
        id: "anthropic",
        label: "Anthropic",
        protocol: Protocol::Anthropic,
        base_url: "https://api.anthropic.com",
        key_env: &["ANTHROPIC_API_KEY"],
        key_required: true,
        max_tokens_field: "max_tokens",
    },
    Preset {
        id: "openai",
        label: "OpenAI",
        protocol: Protocol::OpenAiChat,
        base_url: "https://api.openai.com/v1",
        key_env: &["OPENAI_API_KEY"],
        key_required: true,
        max_tokens_field: "max_completion_tokens",
    },
    Preset {
        id: "gemini",
        label: "Google Gemini",
        protocol: Protocol::Gemini,
        base_url: "https://generativelanguage.googleapis.com",
        key_env: &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        key_required: true,
        max_tokens_field: "maxOutputTokens",
    },
    openai_like(
        "openrouter",
        "OpenRouter",
        "https://openrouter.ai/api/v1",
        &["OPENROUTER_API_KEY"],
    ),
    openai_like(
        "groq",
        "Groq",
        "https://api.groq.com/openai/v1",
        &["GROQ_API_KEY"],
    ),
    openai_like(
        "deepseek",
        "DeepSeek",
        "https://api.deepseek.com/v1",
        &["DEEPSEEK_API_KEY"],
    ),
    openai_like("xai", "xAI Grok", "https://api.x.ai/v1", &["XAI_API_KEY"]),
    openai_like(
        "mistral",
        "Mistral",
        "https://api.mistral.ai/v1",
        &["MISTRAL_API_KEY"],
    ),
    openai_like(
        "together",
        "Together AI",
        "https://api.together.xyz/v1",
        &["TOGETHER_API_KEY"],
    ),
    openai_like(
        "fireworks",
        "Fireworks",
        "https://api.fireworks.ai/inference/v1",
        &["FIREWORKS_API_KEY"],
    ),
    openai_like(
        "cerebras",
        "Cerebras",
        "https://api.cerebras.ai/v1",
        &["CEREBRAS_API_KEY"],
    ),
    openai_like(
        "moonshot",
        "Moonshot Kimi",
        "https://api.moonshot.ai/v1",
        &["MOONSHOT_API_KEY"],
    ),
    openai_like(
        "qwen",
        "Alibaba Qwen (DashScope)",
        "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
        &["DASHSCOPE_API_KEY"],
    ),
    openai_like(
        "zai",
        "Z.ai GLM",
        "https://api.z.ai/api/paas/v4",
        &["ZAI_API_KEY"],
    ),
    openai_like(
        "minimax",
        "MiniMax",
        "https://api.minimax.io/v1",
        &["MINIMAX_API_KEY"],
    ),
    local("ollama", "Ollama (local)", "http://localhost:11434/v1", &[]),
    local(
        "lmstudio",
        "LM Studio (local)",
        "http://localhost:1234/v1",
        &[],
    ),
    local(
        "vllm",
        "vLLM (local)",
        "http://localhost:8000/v1",
        &["VLLM_API_KEY"],
    ),
    local(
        "llamacpp",
        "llama.cpp server (local)",
        "http://localhost:8080/v1",
        &[],
    ),
    local(
        "openai-compatible",
        "Any OpenAI-compatible server (set --base-url)",
        "http://localhost:8000/v1",
        &["OPENAI_COMPATIBLE_API_KEY"],
    ),
];

pub fn find(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id.eq_ignore_ascii_case(id))
}

impl Preset {
    /// Base URL after the `DIRECTOR_<ID>_BASE_URL` override.
    pub fn effective_base_url(&self) -> String {
        let var = format!(
            "DIRECTOR_{}_BASE_URL",
            self.id.to_ascii_uppercase().replace('-', "_")
        );
        std::env::var(var).unwrap_or_else(|_| self.base_url.to_owned())
    }

    /// The first configured key, and the env var it came from.
    pub fn api_key(&self) -> Option<(String, &'static str)> {
        self.key_env.iter().find_map(|name| {
            std::env::var(name)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .map(|v| (v, *name))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_findable() {
        let mut ids: Vec<_> = PRESETS.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), PRESETS.len());
        assert_eq!(
            find("OpenRouter").map(|p| p.protocol),
            Some(Protocol::OpenAiChat)
        );
    }
}
