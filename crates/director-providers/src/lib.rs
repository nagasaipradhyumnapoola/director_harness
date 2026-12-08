//! Model providers. One adapter per wire protocol (Anthropic Messages,
//! OpenAI-compatible Chat Completions, Gemini); vendors are presets (ADR-008).
//!
//! Models are addressed as `preset/model`, e.g. `anthropic/claude-sonnet-4-5`,
//! `openrouter/qwen/qwen3-coder`, `ollama/qwen2.5-coder:32b`.

mod anthropic;
mod gemini;
mod http;
pub mod mock;
mod openai;
pub mod presets;
pub mod types;

use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

pub use presets::{PRESETS, Preset, Protocol};
pub use types::{Block, Message, ModelRequest, ModelResponse, ProviderToolCall, Role, StopReason};

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("model must be `preset/model`, e.g. `anthropic/claude-sonnet-4-5`; got `{0}`")]
    BadModelRef(String),
    #[error("unknown provider preset `{0}` (run `director providers` to list them)")]
    UnknownPreset(String),
    #[error("no API key for {preset}: set {vars}")]
    MissingKey { preset: String, vars: String },
    #[error("HTTP error: {0}")]
    Http(String),
    #[error("provider returned HTTP {status}: {body}")]
    Status { status: u16, body: String },
    #[error("could not read provider response: {0}")]
    Decode(String),
}

/// Something that turns a conversation into the next assistant message.
#[async_trait]
pub trait ModelProvider: Send + Sync {
    /// `preset/model`, for logs and the journal.
    fn model_ref(&self) -> &str;
    async fn complete(&self, req: &ModelRequest) -> Result<ModelResponse, ProviderError>;
}

/// An HTTP provider resolved from a preset.
pub struct HttpProvider {
    preset: &'static Preset,
    model: String,
    model_ref: String,
    base_url: String,
    api_key: Option<String>,
    client: reqwest::Client,
}

impl std::fmt::Debug for HttpProvider {
    // Hand-written so the API key can never end up in a log line.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpProvider")
            .field("model_ref", &self.model_ref)
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl HttpProvider {
    /// Resolves `preset/model`. `base_url` overrides the preset's URL.
    pub fn from_ref(model_ref: &str, base_url: Option<&str>) -> Result<Self, ProviderError> {
        let (preset_id, model) = model_ref
            .split_once('/')
            .filter(|(p, m)| !p.is_empty() && !m.is_empty())
            .ok_or_else(|| ProviderError::BadModelRef(model_ref.to_owned()))?;
        let preset = presets::find(preset_id)
            .ok_or_else(|| ProviderError::UnknownPreset(preset_id.to_owned()))?;
        let api_key = preset.api_key().map(|(k, _)| k);
        if preset.key_required && api_key.is_none() {
            return Err(ProviderError::MissingKey {
                preset: preset.label.to_owned(),
                vars: preset.key_env.join(" or "),
            });
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(600))
            .connect_timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| ProviderError::Http(e.to_string()))?;
        Ok(Self {
            preset,
            model: model.to_owned(),
            model_ref: format!("{}/{model}", preset.id),
            base_url: base_url
                .map_or_else(|| preset.effective_base_url(), str::to_owned)
                .trim_end_matches('/')
                .to_owned(),
            api_key,
            client,
        })
    }

    fn headers(&self, pairs: &[(&'static str, &str)]) -> Result<HeaderMap, ProviderError> {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            let mut value = HeaderValue::from_str(v)
                .map_err(|_| ProviderError::Http(format!("invalid header value for {k}")))?;
            value.set_sensitive(true);
            h.insert(HeaderName::from_static(k), value);
        }
        Ok(h)
    }
}

#[async_trait]
impl ModelProvider for HttpProvider {
    fn model_ref(&self) -> &str {
        &self.model_ref
    }

    async fn complete(&self, req: &ModelRequest) -> Result<ModelResponse, ProviderError> {
        let key = self.api_key.as_deref().unwrap_or_default();
        match self.preset.protocol {
            Protocol::Anthropic => {
                let body = anthropic::build_body(&self.model, req);
                let h = self.headers(&[
                    ("x-api-key", key),
                    ("anthropic-version", anthropic::API_VERSION),
                ])?;
                let v = http::post_json(
                    &self.client,
                    &format!("{}/v1/messages", self.base_url),
                    h,
                    &body,
                )
                .await?;
                anthropic::parse_response(&v)
            }
            Protocol::OpenAiChat => {
                let body = openai::build_body(&self.model, req, self.preset.max_tokens_field);
                let bearer = format!("Bearer {key}");
                let h = if self.api_key.is_some() {
                    self.headers(&[("authorization", &bearer)])?
                } else {
                    HeaderMap::new()
                };
                let v = http::post_json(
                    &self.client,
                    &format!("{}/chat/completions", self.base_url),
                    h,
                    &body,
                )
                .await?;
                openai::parse_response(&v)
            }
            Protocol::Gemini => {
                let body = gemini::build_body(req);
                // Key in a header, never in the URL, so it cannot leak into logs.
                let h = self.headers(&[("x-goog-api-key", key)])?;
                let url = format!(
                    "{}/v1beta/models/{}:generateContent",
                    self.base_url, self.model
                );
                let v = http::post_json(&self.client, &url, h, &body).await?;
                gemini::parse_response(&v)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_refs() {
        assert!(matches!(
            HttpProvider::from_ref("claude", None),
            Err(ProviderError::BadModelRef(_))
        ));
        assert!(matches!(
            HttpProvider::from_ref("nope/x", None),
            Err(ProviderError::UnknownPreset(_))
        ));
    }

    #[test]
    fn local_preset_needs_no_key_and_keeps_nested_model_names() {
        let p = HttpProvider::from_ref("ollama/qwen2.5-coder:32b", None).expect("ollama");
        assert_eq!(p.model, "qwen2.5-coder:32b");
        let p = HttpProvider::from_ref("lmstudio/org/model-name", Some("http://127.0.0.1:9/v1/"))
            .expect("lmstudio");
        assert_eq!(
            (p.model.as_str(), p.base_url.as_str()),
            ("org/model-name", "http://127.0.0.1:9/v1")
        );
    }
}
