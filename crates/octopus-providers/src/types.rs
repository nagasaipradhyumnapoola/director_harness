//! Provider-neutral conversation types. Adapters translate these to and from
//! each wire protocol.

use octopus_contracts::{ToolSpec, Usage};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Text {
        text: String,
    },
    ToolUse {
        id: String,
        name: String,
        input: Value,
        /// Opaque provider data that must be echoed back on later turns
        /// (e.g. Gemini thought signatures).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        meta: Option<Value>,
    },
    ToolResult {
        id: String,
        /// Tool name; Gemini needs it on function responses.
        name: String,
        content: String,
        is_error: bool,
    },
    /// What the model thought, sealed by its provider. It goes back to that
    /// provider unchanged or not at all, and is never shown: it is not part
    /// of the answer.
    Thinking {
        data: Value,
        /// Of everything that was sent before it, and of the message it is
        /// in. It is refused behind anything else.
        seal: String,
    },
}

impl Block {
    /// About how many characters it adds to a request.
    pub fn size(&self) -> usize {
        match self {
            Self::Text { text } => text.len(),
            Self::ToolUse { input, .. } => input.to_string().len(),
            Self::ToolResult { content, .. } => content.len(),
            Self::Thinking { data, .. } => data
                .as_object()
                .into_iter()
                .flat_map(|o| o.values())
                .filter_map(Value::as_str)
                .map(str::len)
                .sum(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Vec<Block>,
}

impl Message {
    pub fn user_text(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: vec![Block::Text { text: text.into() }],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelRequest {
    pub system: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
    pub max_output_tokens: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderToolCall {
    pub id: String,
    pub name: String,
    pub args: Value,
    pub meta: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelResponse {
    pub text: String,
    pub tool_calls: Vec<ProviderToolCall>,
    pub stop: StopReason,
    pub usage: Usage,
    /// The answer as the provider wrote it, block by block, where it has to
    /// go back like that. Empty where `text` and `tool_calls` are all of it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub content: Vec<Block>,
    /// Something the user should be told about this call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// What the model is told of a call that was `cut`.
pub const CUT: &str = "Not carried out: your reply reached the most you can say at once, so \
    this call may be incomplete. Make it again in smaller steps, such as a long file in parts.";

impl ModelResponse {
    /// Whether the reply ended at its limit in the middle of this call. What
    /// came before the last one is whole.
    pub fn cut(&self, call: &ProviderToolCall) -> bool {
        self.stop == StopReason::MaxTokens
            && self
                .tool_calls
                .last()
                .is_some_and(|l| std::ptr::eq(l, call))
    }

    /// The assistant message to append to the conversation.
    pub fn to_message(&self) -> Message {
        if !self.content.is_empty() {
            return Message {
                role: Role::Assistant,
                content: self.content.clone(),
            };
        }
        let mut content = Vec::new();
        if !self.text.is_empty() {
            content.push(Block::Text {
                text: self.text.clone(),
            });
        }
        for c in &self.tool_calls {
            content.push(Block::ToolUse {
                id: c.id.clone(),
                name: c.name.clone(),
                input: c.args.clone(),
                meta: c.meta.clone(),
            });
        }
        Message {
            role: Role::Assistant,
            content,
        }
    }
}
