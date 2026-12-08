//! Anthropic Messages API.

use director_contracts::Usage;
use serde_json::{Value, json};

use crate::{
    ProviderError,
    types::{Block, ModelRequest, ModelResponse, ProviderToolCall, Role, StopReason},
};

pub(crate) const API_VERSION: &str = "2023-06-01";

pub(crate) fn build_body(model: &str, req: &ModelRequest) -> Value {
    let messages: Vec<Value> = req
        .messages
        .iter()
        .map(|m| {
            let role = match m.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            let content: Vec<Value> = m.content.iter().map(block).collect();
            json!({"role": role, "content": content})
        })
        .collect();
    let mut body = json!({
        "model": model,
        "max_tokens": req.max_output_tokens,
        // Cache the system prompt; it is identical on every turn.
        "system": [{"type": "text", "text": req.system, "cache_control": {"type": "ephemeral"}}],
        "messages": messages,
    });
    if !req.tools.is_empty() {
        let tools: Vec<Value> = req
            .tools
            .iter()
            .map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.input_schema}))
            .collect();
        body["tools"] = Value::Array(tools);
    }
    body
}

fn block(b: &Block) -> Value {
    match b {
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

pub(crate) fn parse_response(v: &Value) -> Result<ModelResponse, ProviderError> {
    let content = v["content"]
        .as_array()
        .ok_or_else(|| ProviderError::Decode("missing `content`".into()))?;
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    for b in content {
        match b["type"].as_str() {
            Some("text") => text.push_str(b["text"].as_str().unwrap_or_default()),
            Some("tool_use") => tool_calls.push(ProviderToolCall {
                id: b["id"].as_str().unwrap_or_default().to_owned(),
                name: b["name"].as_str().unwrap_or_default().to_owned(),
                args: b["input"].clone(),
                meta: None,
            }),
            _ => {}
        }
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
        ..Usage::default()
    };
    Ok(ModelResponse {
        text,
        tool_calls,
        stop,
        usage,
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
        let body = build_body("claude-x", &req);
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
            "usage": {"input_tokens": 10, "output_tokens": 5, "cache_read_input_tokens": 90}
        });
        let r = parse_response(&v).expect("parse");
        assert_eq!(r.text, "Reading.");
        assert_eq!(r.tool_calls[0].args["path"], "a.rs");
        assert_eq!(r.stop, StopReason::ToolUse);
        assert_eq!((r.usage.tokens_in, r.usage.tokens_cached), (100, 90));
    }
}
