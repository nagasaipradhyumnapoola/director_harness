//! Anthropic Messages API.
//!
//! Claude's thinking comes back in sealed blocks. A block is good only behind
//! exactly what was sent before it (the system prompt, the tools, every
//! earlier message and thinking block); behind anything else the API refuses
//! the request. So each block is kept with a seal of its own over all that,
//! and goes back only where the seal still fits. Nobody who changes a
//! conversation, its tools or its model has to know about it (ADR-108).

use octopus_contracts::Usage;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::{
    ProviderError,
    types::{Block, ModelRequest, ModelResponse, ProviderToolCall, Role, StopReason},
};

pub(crate) const API_VERSION: &str = "2023-06-01";

/// What has been sent so far, in the order the API reads it.
#[derive(Clone)]
pub(crate) struct Seal(Sha256);

impl Seal {
    fn with(&self, v: &Value) -> Self {
        let mut h = self.0.clone();
        h.update(v.to_string());
        h.update(b"\n");
        Self(h)
    }

    fn text(&self) -> String {
        format!("{:x}", self.0.clone().finalize())
    }
}

/// A request, and the seal of all that the answer will be an answer to.
pub(crate) struct Sent {
    pub body: Value,
    pub seal: Seal,
    /// Whether thinking goes back with it.
    pub thinking: bool,
}

/// `endpoint` is where it goes: what was sealed there is for nobody else.
/// Without `thinking`, none is sent.
pub(crate) fn build_body(endpoint: &str, model: &str, req: &ModelRequest, thinking: bool) -> Sent {
    let tools: Vec<Value> = req
        .tools
        .iter()
        .map(
            |t| json!({"name": t.name, "description": t.description, "input_schema": t.input_schema}),
        )
        .collect();
    let mut seal = Seal(Sha256::new()).with(&json!([endpoint, req.system, tools]));
    let mut kept = false;
    let mut messages: Vec<Value> = Vec::with_capacity(req.messages.len());
    for m in &req.messages {
        let role = match m.role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        let mut seals = m.content.iter().filter_map(|b| match b {
            Block::Thinking { seal, .. } => Some(seal),
            _ => None,
        });
        let mut whole = false;
        if thinking && m.role == Role::Assistant && seals.clone().next().is_some() {
            let all = message(role, &m.content, true);
            let next = seal.with(&all);
            let fits = next.text();
            // All of a message's thinking, or none: a gap is refused too.
            if seals.all(|s| *s == fits) {
                messages.push(all);
                seal = next;
                whole = true;
                kept = true;
            }
        }
        if !whole {
            let rest = message(role, &m.content, false);
            // A message that was all thinking is not there without it.
            if rest["content"].as_array().is_some_and(|c| !c.is_empty()) {
                seal = seal.with(&rest);
                messages.push(rest);
            }
        }
    }
    // The system prompt is the same on every turn, and a conversation only
    // grows: each call reads what the one before it wrote to the cache. A
    // single question is not asked again, and writing costs extra.
    if !tools.is_empty() || messages.len() > 1 {
        keep_to_here(&mut messages);
    }
    let mut body = json!({
        "model": model,
        "max_tokens": req.max_output_tokens,
        "system": [{"type": "text", "text": req.system, "cache_control": {"type": "ephemeral"}}],
        "messages": messages,
    });
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools);
    }
    Sent {
        body,
        seal,
        thinking: kept,
    }
}

/// Marks the end of the conversation for the cache: its last block that may
/// be marked. Thinking and empty text may not. The mark is not content, and
/// is in no seal.
fn keep_to_here(messages: &mut [Value]) {
    let last = messages
        .iter_mut()
        .rev()
        .filter_map(|m| m["content"].as_array_mut())
        .flat_map(|c| c.iter_mut().rev())
        .find(|b| match b["type"].as_str() {
            Some("text") => b["text"].as_str().is_some_and(|t| !t.trim().is_empty()),
            Some("tool_use" | "tool_result") => true,
            _ => false,
        });
    if let Some(b) = last {
        b["cache_control"] = json!({"type": "ephemeral"});
    }
}

fn message(role: &str, content: &[Block], thinking: bool) -> Value {
    let content: Vec<Value> = content
        .iter()
        .filter(|b| match b {
            Block::Thinking { .. } => thinking,
            // Refused by the API.
            Block::Text { text } => !text.is_empty(),
            _ => true,
        })
        .map(block)
        .collect();
    json!({"role": role, "content": content})
}

/// Whether the API refused thinking that was sent back. It is told by its
/// words only: the kind of error is that of every bad request.
pub(crate) fn thinking_refused(e: &ProviderError) -> bool {
    matches!(e, ProviderError::Status { status: 400, body }
        if body.contains("bound to a different conversation")
            || (body.contains("thinking")
                && (body.contains("signature") || body.contains("cannot be modified"))))
}

fn block(b: &Block) -> Value {
    match b {
        Block::Thinking { data, .. } => data.clone(),
        Block::Text { text } => json!({"type": "text", "text": text}),
        Block::ToolUse {
            id, name, input, ..
        } => json!({"type": "tool_use", "id": id, "name": name, "input": input}),
        Block::ToolResult {
            id,
            content,
            is_error,
            ..
        } => {
            json!({"type": "tool_result", "tool_use_id": id, "content": content, "is_error": is_error})
        }
    }
}

/// `sent` is the seal of the request this answers.
pub(crate) fn parse_response(v: &Value, sent: &Seal) -> Result<ModelResponse, ProviderError> {
    let content = v["content"]
        .as_array()
        .ok_or_else(|| ProviderError::Decode("missing `content`".into()))?;
    let mut text = String::new();
    let mut tool_calls: Vec<ProviderToolCall> = Vec::new();
    let mut blocks = Vec::with_capacity(content.len());
    let mut thought = false;
    for b in content {
        match b["type"].as_str() {
            Some("text") => {
                let t = b["text"].as_str().unwrap_or_default();
                text.push_str(t);
                blocks.push(Block::Text { text: t.to_owned() });
            }
            Some("tool_use") => {
                let call = ProviderToolCall {
                    id: b["id"].as_str().unwrap_or_default().to_owned(),
                    name: b["name"].as_str().unwrap_or_default().to_owned(),
                    args: b["input"].clone(),
                    meta: None,
                };
                blocks.push(Block::ToolUse {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    input: call.args.clone(),
                    meta: None,
                });
                tool_calls.push(call);
            }
            // Also one without a word in it: the thinking is in its seal.
            Some("thinking" | "redacted_thinking") => {
                thought = true;
                blocks.push(Block::Thinking {
                    data: b.clone(),
                    seal: String::new(),
                });
            }
            _ => {}
        }
    }
    if thought {
        let fits = sent.with(&message("assistant", &blocks, true)).text();
        for b in &mut blocks {
            if let Block::Thinking { seal, .. } = b {
                seal.clone_from(&fits);
            }
        }
    } else {
        blocks = Vec::new();
    }
    let stop = match v["stop_reason"].as_str() {
        Some("end_turn" | "stop_sequence") => StopReason::EndTurn,
        Some("tool_use") => StopReason::ToolUse,
        Some("max_tokens") => StopReason::MaxTokens,
        other => StopReason::Other(other.unwrap_or("unknown").to_owned()),
    };
    let u = &v["usage"];
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let usage = Usage {
        model_calls: 1,
        tokens_in: n("input_tokens")
            + n("cache_read_input_tokens")
            + n("cache_creation_input_tokens"),
        tokens_out: n("output_tokens"),
        tokens_cached: n("cache_read_input_tokens"),
        tokens_written: n("cache_creation_input_tokens"),
        ..Usage::default()
    };
    Ok(ModelResponse {
        text,
        tool_calls,
        stop,
        usage,
        content: blocks,
        note: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Message;

    #[test]
    fn tool_results_map_to_tool_use_id() {
        let req = ModelRequest {
            system: "sys".into(),
            messages: vec![Message {
                role: Role::User,
                content: vec![Block::ToolResult {
                    id: "tu_1".into(),
                    name: "read_file".into(),
                    content: "ok".into(),
                    is_error: false,
                }],
            }],
            tools: vec![],
            max_output_tokens: 100,
        };
        let body = build_body("here", "claude-x", &req, true).body;
        assert_eq!(body["messages"][0]["content"][0]["tool_use_id"], "tu_1");
        assert!(body.get("tools").is_none());
    }

    #[test]
    fn parses_text_tool_use_and_usage() {
        let v = json!({
            "content": [
                {"type": "text", "text": "Reading."},
                {"type": "tool_use", "id": "tu_9", "name": "read_file", "input": {"path": "a.rs"}}
            ],
            "stop_reason": "tool_use",
            "usage": {"input_tokens": 10, "output_tokens": 5, "cache_read_input_tokens": 90,
                      "cache_creation_input_tokens": 20}
        });
        let r = parse_response(&v, &Seal(Sha256::new())).expect("parse");
        assert_eq!(r.text, "Reading.");
        assert_eq!(r.tool_calls[0].args["path"], "a.rs");
        assert_eq!(r.stop, StopReason::ToolUse);
        let u = r.usage;
        assert_eq!(
            (u.tokens_in, u.tokens_cached, u.tokens_written),
            (120, 90, 20)
        );
        assert!(r.content.is_empty(), "nothing that must go back as it came");
    }
}
