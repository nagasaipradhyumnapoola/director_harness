//! OpenAI-compatible Chat Completions. Covers OpenAI and every vendor or local
//! server that speaks the same protocol (see `presets`).

use octopus_contracts::Usage;
use serde_json::{Value, json};

use crate::{
    ProviderError,
    types::{Block, ModelRequest, ModelResponse, ProviderToolCall, Role, StopReason},
};

pub(crate) fn build_body(model: &str, req: &ModelRequest, max_tokens_field: &str) -> Value {
    let mut messages = vec![json!({"role": "system", "content": req.system})];
    for m in &req.messages {
        match m.role {
            Role::User => {
                // Tool results must directly follow the assistant message that
                // asked for them, so emit them before any user text.
                let mut text = String::new();
                for b in &m.content {
                    match b {
                        Block::ToolResult { id, content, .. } => {
                            messages.push(
                                json!({"role": "tool", "tool_call_id": id, "content": content}),
                            );
                        }
                        Block::Text { text: t } => text.push_str(t),
                        Block::ToolUse { .. } | Block::Thinking { .. } => {}
                    }
                }
                if !text.is_empty() {
                    messages.push(json!({"role": "user", "content": text}));
                }
            }
            Role::Assistant => {
                let mut text = String::new();
                let mut calls = Vec::new();
                for b in &m.content {
                    match b {
                        Block::Text { text: t } => text.push_str(t),
                        Block::ToolUse {
                            id, name, input, ..
                        } => calls.push(json!({
                            "id": id, "type": "function",
                            "function": {"name": name, "arguments": input.to_string()}
                        })),
                        Block::ToolResult { .. } | Block::Thinking { .. } => {}
                    }
                }
                // Another model's thinking alone says nothing to this one.
                if text.is_empty() && calls.is_empty() {
                    continue;
                }
                let mut msg = json!({"role": "assistant", "content": if text.is_empty() { Value::Null } else { Value::String(text) }});
                if !calls.is_empty() {
                    msg["tool_calls"] = Value::Array(calls);
                }
                messages.push(msg);
            }
        }
    }
    let mut body = json!({"model": model, "messages": messages});
    body[max_tokens_field] = json!(req.max_output_tokens);
    if !req.tools.is_empty() {
        let tools: Vec<Value> = req
            .tools
            .iter()
            .map(|t| json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.input_schema}}))
            .collect();
        body["tools"] = Value::Array(tools);
    }
    body
}

pub(crate) fn parse_response(v: &Value) -> Result<ModelResponse, ProviderError> {
    let choice = &v["choices"][0];
    if choice.is_null() {
        return Err(ProviderError::Decode("missing `choices[0]`".into()));
    }
    let msg = &choice["message"];
    let text = msg["content"].as_str().unwrap_or_default().to_owned();
    let tool_calls = msg["tool_calls"]
        .as_array()
        .map(|calls| {
            calls
                .iter()
                .map(|c| {
                    let raw = c["function"]["arguments"].as_str().unwrap_or("{}");
                    // Keep malformed arguments visible so the tool can report them.
                    let args = serde_json::from_str(raw)
                        .unwrap_or_else(|_| json!({"_unparsed_arguments": raw}));
                    ProviderToolCall {
                        id: c["id"].as_str().unwrap_or_default().to_owned(),
                        name: c["function"]["name"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        args,
                        meta: None,
                    }
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let stop = match choice["finish_reason"].as_str() {
        Some("stop") => StopReason::EndTurn,
        Some("tool_calls" | "function_call") => StopReason::ToolUse,
        Some("length") => StopReason::MaxTokens,
        other => StopReason::Other(other.unwrap_or("unknown").to_owned()),
    };
    let u = &v["usage"];
    let usage = Usage {
        model_calls: 1,
        tokens_in: u["prompt_tokens"].as_u64().unwrap_or(0),
        tokens_out: u["completion_tokens"].as_u64().unwrap_or(0),
        tokens_cached: u["prompt_tokens_details"]["cached_tokens"]
            .as_u64()
            .unwrap_or(0),
        ..Usage::default()
    };
    Ok(ModelResponse {
        text,
        tool_calls,
        stop,
        usage,
        content: Vec::new(),
        note: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Message;

    #[test]
    fn assistant_tool_calls_and_tool_results_round_trip() {
        let req = ModelRequest {
            system: "sys".into(),
            messages: vec![
                Message::user_text("fix it"),
                Message {
                    role: Role::Assistant,
                    content: vec![Block::ToolUse {
                        id: "c1".into(),
                        name: "search".into(),
                        input: json!({"pattern": "x"}),
                        meta: None,
                    }],
                },
                Message {
                    role: Role::User,
                    content: vec![Block::ToolResult {
                        id: "c1".into(),
                        name: "search".into(),
                        content: "a.rs:1: x".into(),
                        is_error: false,
                    }],
                },
            ],
            tools: vec![],
            max_output_tokens: 50,
        };
        let body = build_body("gpt-x", &req, "max_completion_tokens");
        let msgs = body["messages"].as_array().expect("messages");
        assert_eq!(msgs.len(), 4);
        assert_eq!(
            msgs[2]["tool_calls"][0]["function"]["arguments"],
            "{\"pattern\":\"x\"}"
        );
        assert_eq!(msgs[3]["role"], "tool");
        assert_eq!(body["max_completion_tokens"], 50);
    }

    #[test]
    fn parses_tool_calls_and_keeps_bad_arguments() {
        let v = json!({
            "choices": [{"message": {"content": null, "tool_calls": [
                {"id": "c1", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":\"a\"}"}},
                {"id": "c2", "type": "function", "function": {"name": "search", "arguments": "{oops"}}
            ]}, "finish_reason": "tool_calls"}],
            "usage": {"prompt_tokens": 7, "completion_tokens": 3, "prompt_tokens_details": {"cached_tokens": 4}}
        });
        let r = parse_response(&v).expect("parse");
        assert_eq!(r.tool_calls[0].args["path"], "a");
        assert_eq!(r.tool_calls[1].args["_unparsed_arguments"], "{oops");
        assert_eq!(r.stop, StopReason::ToolUse);
        assert_eq!(r.usage.tokens_cached, 4);
    }
}
