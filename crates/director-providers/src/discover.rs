//! Key validation, model discovery and health checks (§56), through each
//! protocol's own model list. A key that lists models is a key that works.

use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderValue};
use serde::Serialize;
use serde_json::Value;

use crate::{Preset, Protocol, ProviderError};

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ModelInfo {
    pub id: String,
    /// Download size, when the server reports it (Ollama does).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    /// "32.8B", when reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parameters: Option<String>,
    /// "Q4_K_M", when reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantization: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Health {
    pub ok: bool,
    pub latency_ms: u64,
    pub models: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub(crate) fn client(timeout: Duration) -> Result<reqwest::Client, ProviderError> {
    reqwest::Client::builder()
        .timeout(timeout)
        .connect_timeout(Duration::from_secs(5).min(timeout))
        .build()
        .map_err(|e| ProviderError::Http(e.to_string()))
}

pub(crate) fn sensitive(v: &str) -> Result<HeaderValue, ProviderError> {
    let mut h = HeaderValue::from_str(v).map_err(|_| ProviderError::Http("invalid key".into()))?;
    h.set_sensitive(true);
    Ok(h)
}

pub(crate) async fn get_json(
    client: &reqwest::Client,
    url: &str,
    headers: HeaderMap,
) -> Result<Value, ProviderError> {
    let resp = client
        .get(url)
        .headers(headers)
        .send()
        .await
        .map_err(|e| ProviderError::Http(e.without_url().to_string()))?;
    let status = resp.status();
    if !status.is_success() {
        let mut body = resp.text().await.unwrap_or_default();
        if body.len() > 500 {
            let cut = (0..=500)
                .rev()
                .find(|i| body.is_char_boundary(*i))
                .unwrap_or(0);
            body.truncate(cut);
        }
        return Err(ProviderError::Status {
            status: status.as_u16(),
            body,
        });
    }
    resp.json()
        .await
        .map_err(|e| ProviderError::Decode(e.to_string()))
}

/// Parses an OpenAI-style `{"data":[{"id":...}]}` list.
pub fn parse_openai_models(v: &Value) -> Vec<ModelInfo> {
    v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str())
        .map(|id| ModelInfo {
            id: id.to_owned(),
            ..ModelInfo::default()
        })
        .collect()
}

/// Parses Ollama's `/api/tags`, which carries sizes and quantization.
pub fn parse_ollama_tags(v: &Value) -> Vec<ModelInfo> {
    v["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m["name"].as_str().or_else(|| m["model"].as_str())?;
            let d = &m["details"];
            Some(ModelInfo {
                id: id.to_owned(),
                size_bytes: m["size"].as_u64(),
                parameters: d["parameter_size"].as_str().map(str::to_owned),
                quantization: d["quantization_level"].as_str().map(str::to_owned),
            })
        })
        .collect()
}

/// Parses Gemini's list, keeping models that can generate content.
pub fn parse_gemini_models(v: &Value) -> Vec<ModelInfo> {
    v["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| {
            m["supportedGenerationMethods"]
                .as_array()
                .is_none_or(|ms| ms.iter().any(|x| x == "generateContent"))
        })
        .filter_map(|m| m["name"].as_str())
        .map(|n| ModelInfo {
            id: n.trim_start_matches("models/").to_owned(),
            ..ModelInfo::default()
        })
        .collect()
}

/// The models a provider offers this key. An error with status 401 or 403
/// means the key was refused.
pub async fn list_models(
    preset: &Preset,
    base_url: &str,
    key: Option<&str>,
    timeout: Duration,
) -> Result<Vec<ModelInfo>, ProviderError> {
    director_contracts::managed::check_provider(preset.id, preset.base_url, base_url)
        .map_err(ProviderError::Managed)?;
    let c = client(timeout)?;
    let base = base_url.trim_end_matches('/');
    let mut h = HeaderMap::new();
    let mut models = match preset.protocol {
        Protocol::Anthropic => {
            h.insert("x-api-key", sensitive(key.unwrap_or_default())?);
            h.insert(
                "anthropic-version",
                HeaderValue::from_static(crate::anthropic::API_VERSION),
            );
            parse_openai_models(&get_json(&c, &format!("{base}/v1/models?limit=1000"), h).await?)
        }
        Protocol::Gemini => {
            h.insert("x-goog-api-key", sensitive(key.unwrap_or_default())?);
            parse_gemini_models(
                &get_json(&c, &format!("{base}/v1beta/models?pageSize=1000"), h).await?,
            )
        }
        Protocol::OpenAiChat => {
            if let Some(k) = key {
                h.insert("authorization", sensitive(&format!("Bearer {k}"))?);
            }
            // Ollama's own list says how big each model is; the
            // OpenAI-compatible list does not.
            let native = if preset.id == "ollama" {
                let root = base.trim_end_matches("/v1");
                get_json(&c, &format!("{root}/api/tags"), h.clone())
                    .await
                    .ok()
                    .map(|v| parse_ollama_tags(&v))
            } else {
                None
            };
            match native {
                Some(m) => m,
                None => parse_openai_models(&get_json(&c, &format!("{base}/models"), h).await?),
            }
        }
    };
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|a, b| a.id == b.id);
    Ok(models)
}

/// One model-list call, timed.
pub async fn health(
    preset: &Preset,
    base_url: &str,
    key: Option<&str>,
    timeout: Duration,
) -> Health {
    let start = Instant::now();
    let r = list_models(preset, base_url, key, timeout).await;
    let latency_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    match r {
        Ok(m) => Health {
            ok: true,
            latency_ms,
            models: m.len(),
            error: None,
        },
        Err(e) => Health {
            ok: false,
            latency_ms,
            models: 0,
            error: Some(match &e {
                ProviderError::Status {
                    status: 401 | 403, ..
                } => "the key was refused".into(),
                other => other.to_string(),
            }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_protocol_list_parses() {
        let o = parse_openai_models(&json!({"data":[{"id":"gpt-5"},{"id":"o3"}]}));
        assert_eq!(
            o.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["gpt-5", "o3"]
        );
        let g = parse_gemini_models(&json!({"models":[
            {"name":"models/gemini-2.5-pro","supportedGenerationMethods":["generateContent"]},
            {"name":"models/embedding-001","supportedGenerationMethods":["embedContent"]}]}));
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].id, "gemini-2.5-pro");
        let l = parse_ollama_tags(
            &json!({"models":[{"name":"qwen2.5-coder:32b","size":19_851_349_856_u64,
            "details":{"parameter_size":"32.8B","quantization_level":"Q4_K_M"}}]}),
        );
        assert_eq!(l[0].size_bytes, Some(19_851_349_856));
        assert_eq!(l[0].quantization.as_deref(), Some("Q4_K_M"));
    }

    #[tokio::test]
    async fn an_unreachable_server_is_unhealthy_not_an_error() {
        let p = crate::presets::find("llamacpp").expect("preset");
        let h = health(p, "http://127.0.0.1:9/v1", None, Duration::from_millis(500)).await;
        assert!(!h.ok);
        assert!(h.error.is_some());
    }
}
