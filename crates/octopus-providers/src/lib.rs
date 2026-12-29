//! Model providers. One adapter per wire protocol (Anthropic Messages,
//! OpenAI-compatible Chat Completions, Gemini); vendors are presets (ADR-008).
//!
//! Models are addressed as `preset/model`, e.g. `anthropic/claude-sonnet-4-5`,
//! `openrouter/qwen/qwen3-coder`, `ollama/qwen2.5-coder:32b`.

pub mod accounts;
mod anthropic;
pub mod balance;
pub mod discover;
mod gemini;
pub mod hardware;
mod http;
pub mod keys;
pub mod mock;
mod openai;
pub mod presets;
pub mod types;

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

pub use async_trait::async_trait;
pub use presets::{PRESETS, Preset, Protocol};
pub use types::{
    Block, CUT, Message, ModelRequest, ModelResponse, ProviderToolCall, Role, StopReason,
};

#[derive(Debug, thiserror::Error, serde::Serialize, serde::Deserialize)]
pub enum ProviderError {
    #[error("model must be `preset/model`, e.g. `anthropic/claude-sonnet-4-5`; got `{0}`")]
    BadModelRef(String),
    #[error("unknown provider preset `{0}` (run `octopus providers` to list them)")]
    UnknownPreset(String),
    #[error("no API key for {preset}: set {vars}")]
    MissingKey { preset: String, vars: String },
    #[error("no account `{account}` for {preset} (octopus providers accounts)")]
    UnknownAccount { preset: String, account: String },
    #[error("account {0} is paused (octopus providers resume)")]
    AccountPaused(String),
    #[error("keychain: {0}")]
    Keychain(String),
    #[error("{0}")]
    Managed(String),
    /// An agent that stands in for a model did not answer.
    #[error("{0}")]
    Agent(String),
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
    /// The API refused thinking that was sent back: none is sent any more.
    unthinking: AtomicBool,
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
    /// Resolves `[account@]preset/model` against the user's accounts and
    /// the keychain. `base_url` overrides the account's and preset's URL.
    pub fn from_ref(model_ref: &str, base_url: Option<&str>) -> Result<Self, ProviderError> {
        // Malformed refs are refused before any file or keychain is read.
        accounts::parse_ref(model_ref)?;
        let accounts = octopus_contracts::octopus_home()
            .map(|h| accounts::Accounts::load(&h))
            .transpose()
            .map_err(ProviderError::Keychain)?
            .unwrap_or_default();
        let store = keys::default_store();
        Self::from_resolved(accounts::resolve(
            model_ref,
            base_url,
            &accounts,
            store.as_ref(),
        )?)
    }

    pub fn from_resolved(r: accounts::Resolved) -> Result<Self, ProviderError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(600))
            .connect_timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| ProviderError::Http(e.to_string()))?;
        Ok(Self {
            preset: r.preset,
            model_ref: format!("{}/{}", r.preset.id, r.model),
            model: r.model,
            base_url: r.base_url,
            api_key: r.key.map(|(k, _)| k),
            client,
            unthinking: AtomicBool::new(false),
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
                let build =
                    |thinking| anthropic::build_body(&self.base_url, &self.model, req, thinking);
                let mut sent = build(!self.unthinking.load(Ordering::Relaxed));
                let h = self.headers(&[
                    ("x-api-key", key),
                    ("anthropic-version", anthropic::API_VERSION),
                ])?;
                let url = format!("{}/v1/messages", self.base_url);
                let body = std::mem::take(&mut sent.body);
                let mut v = http::post_json(&self.client, &url, h.clone(), body).await;
                let mut note = None;
                // Better to go on without the thinking than not at all. A
                // refused request costs nothing.
                if let Err(e) = &v
                    && sent.thinking
                    && anthropic::thinking_refused(e)
                {
                    note = Some(format!(
                        "{} refused its own earlier thinking, so it goes on without it: {e}",
                        self.model_ref
                    ));
                    self.unthinking.store(true, Ordering::Relaxed);
                    sent = build(false);
                    let body = std::mem::take(&mut sent.body);
                    v = http::post_json(&self.client, &url, h, body).await;
                }
                let mut r = anthropic::parse_response(&v?, &sent.seal)?;
                r.note = note;
                Ok(r)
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
                    body,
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
                let v = http::post_json(&self.client, &url, h, body).await?;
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
