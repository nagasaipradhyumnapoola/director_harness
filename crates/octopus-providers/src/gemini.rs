//! Google Gemini `generateContent`.

use octopus_contracts::Usage;
use serde_json::{Value, json};

use crate::{
    ProviderError,
    types::{Block, ModelRequest, ModelResponse, ProviderToolCall, Role, StopReason},
};

pub(crate) fn build_body(req: &ModelRequest) -> Value {
    let contents: Vec<Value> = req
        .messages
        .iter()
        .filter_map(|m| {
            let role = match m.role {
                Role::User => "user",
                Role::Assistant => "model",
            };
            let parts: Vec<Value> = m.content.iter().filter_map(part).collect();
            (!parts.is_empty()).then(|| json!({"role": role, "parts": parts}))
        })
        .collect();
    let mut body = json!({
        "systemInstruction": {"parts": [{"text": req.system}]},
        "contents": contents,
        "generationConfig": {"maxOutputTokens": req.max_output_tokens},
    });
    if !req.tools.is_empty() {
        let decls: Vec<Value> = req
            .tools
            .iter()
            .map(|t| json!({"name": t.name, "description": t.description, "parameters": t.input_schema}))
            .collect();
        body["tools"] = json!([{"functionDeclarations": decls}]);
    }
    body
}

fn part(b: &Block) -> Option<Value> {
    Some(match b {
        // Another provider's, and sealed.
        Block::Thinking { .. } => return None,
        Block::Text { text } => json!({"text": text}),
        Block::ToolUse {
            id,
            name,
            input,
            meta,
        } => {
            let mut p = json!({"functionCall": {"id": id, "name": name, "args": input}});
            // Gemini rejects later turns unless thought signatures are echoed back.
            if let Some(sig) = meta.as_ref().and_then(|m| m.get("thoughtSignature")) {
                p["thoughtSignature"] = sig.clone();
            }
            p
        }
        Block::ToolResult {
            id,
            name,
            content,
            is_error,
        } => json!({
            "functionResponse": {"id": id, "name": name, "response": {"content": content, "is_error": is_error}}
        }),
    })
}

pub(crate) fn parse_response(v: &Value) -> Result<ModelResponse, ProviderError> {
    let cand = &v["candidates"][0];
    if cand.is_null() {
        let reason = v["promptFeedback"]["blockReason"]
            .as_str()
            .unwrap_or("no candidates");
        return Err(ProviderError::Decode(format!(
            "Gemini returned no candidate: {reason}"
        )));
    }
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    for (i, p) in cand["content"]["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        if p["thought"].as_bool() == Some(true) {
            continue;
        }
        if let Some(t) = p["text"].as_str() {
            text.push_str(t);
        }
        if let Some(fc) = p.get("functionCall") {
            let id = fc["id"]
                .as_str()
                .map_or_else(|| format!("call_{i}"), str::to_owned);
            let meta = p
                .get("thoughtSignature")
                .map(|s| json!({"thoughtSignature": s}));
            tool_calls.push(ProviderToolCall {
                id,
                name: fc["name"].as_str().unwrap_or_default().to_owned(),
                args: fc["args"].clone(),
                meta,
            });
        }
    }
    let stop = if tool_calls.is_empty() {
        match cand["finishReason"].as_str() {
            Some("STOP") => StopReason::EndTurn,
            Some("MAX_TOKENS") => StopReason::MaxTokens,
            other => StopReason::Other(other.unwrap_or("unknown").to_owned()),
        }
    } else {
        StopReason::ToolUse
    };
    let u = &v["usageMetadata"];
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let usage = Usage {
        model_calls: 1,
        tokens_in: n("promptTokenCount"),
        tokens_out: n("candidatesTokenCount") + n("thoughtsTokenCount"),
        tokens_cached: n("cachedContentTokenCount"),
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
    fn echoes_thought_signature() {
        let v = json!({
            "candidates": [{"content": {"parts": [
                {"functionCall": {"name": "read_file", "args": {"path": "a"}}, "thoughtSignature": "sig=="}
            ]}, "finishReason": "STOP"}],
            "usageMetadata": {"promptTokenCount": 3, "candidatesTokenCount": 2}
        });
        let r = parse_response(&v).expect("parse");
        assert_eq!(r.stop, StopReason::ToolUse);
        let req = ModelRequest {
            system: "s".into(),
            messages: vec![Message::user_text("hi"), r.to_message()],
            tools: vec![],
            max_output_tokens: 10,
        };
        let body = build_body(&req);
        assert_eq!(body["contents"][1]["parts"][0]["thoughtSignature"], "sig==");
        assert_eq!(body["contents"][1]["role"], "model");
    }
}
