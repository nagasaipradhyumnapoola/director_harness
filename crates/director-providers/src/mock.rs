//! Scripted provider for tests: returns queued responses in order and records
//! every request it saw.

use std::{collections::VecDeque, sync::Mutex};

use async_trait::async_trait;

use crate::{ModelProvider, ModelRequest, ModelResponse, ProviderError};

#[derive(Debug, Default)]
pub struct ScriptedProvider {
    responses: Mutex<VecDeque<ModelResponse>>,
    requests: Mutex<Vec<ModelRequest>>,
}

impl ScriptedProvider {
    pub fn new(responses: impl IntoIterator<Item = ModelResponse>) -> Self {
        Self {
            responses: Mutex::new(responses.into_iter().collect()),
            requests: Mutex::default(),
        }
    }

    pub fn requests(&self) -> Vec<ModelRequest> {
        self.requests.lock().map(|r| r.clone()).unwrap_or_default()
    }
}

#[async_trait]
impl ModelProvider for ScriptedProvider {
    fn model_ref(&self) -> &str {
        "mock/scripted"
    }

    async fn complete(&self, req: &ModelRequest) -> Result<ModelResponse, ProviderError> {
        if let Ok(mut r) = self.requests.lock() {
            r.push(req.clone());
        }
        self.responses
            .lock()
            .ok()
            .and_then(|mut q| q.pop_front())
            .ok_or_else(|| ProviderError::Decode("scripted provider ran out of responses".into()))
    }
}
