//! JSON POST with retries for rate limits and server errors.

use std::time::Duration;

use bytes::Bytes;
use reqwest::{
    Client, StatusCode,
    header::{CONTENT_TYPE, HeaderMap},
};
use serde_json::Value;

use crate::ProviderError;

const MAX_RETRIES: u32 = 4;
const MAX_BACKOFF: Duration = Duration::from_secs(30);
const MAX_ERROR_BODY: usize = 2000;

fn retryable(status: StatusCode) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() || status.as_u16() == 529
}

fn backoff(attempt: u32, headers: &HeaderMap) -> Duration {
    let from_header = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(Duration::from_secs);
    from_header
        .unwrap_or_else(|| Duration::from_secs(1 << attempt))
        .min(MAX_BACKOFF)
}

pub(crate) async fn post_json(
    client: &Client,
    url: &str,
    headers: HeaderMap,
    body: Value,
) -> Result<Value, ProviderError> {
    // An answer can take minutes, and many agents wait at once. What is sent
    // is written once, and what it was written from is let go before.
    let sent = serde_json::to_vec(&body).map_err(|e| ProviderError::Http(e.to_string()))?;
    drop(body);
    let sent = Bytes::from(sent);
    let mut attempt = 0;
    loop {
        let answer = client
            .post(url)
            .header(CONTENT_TYPE, "application/json")
            .headers(headers.clone())
            .body(sent.clone())
            .send()
            .await;
        match answer {
            Ok(resp) if resp.status().is_success() => {
                return resp
                    .json::<Value>()
                    .await
                    .map_err(|e| ProviderError::Decode(e.to_string()));
            }
            Ok(resp) if retryable(resp.status()) && attempt < MAX_RETRIES => {
                tokio::time::sleep(backoff(attempt, resp.headers())).await;
            }
            Ok(resp) => {
                let status = resp.status().as_u16();
                let mut text = resp.text().await.unwrap_or_default();
                if text.len() > MAX_ERROR_BODY {
                    let cut = (0..=MAX_ERROR_BODY)
                        .rev()
                        .find(|i| text.is_char_boundary(*i))
                        .unwrap_or(0);
                    text.truncate(cut);
                }
                return Err(ProviderError::Status { status, body: text });
            }
            Err(e) if (e.is_connect() || e.is_timeout()) && attempt < MAX_RETRIES => {
                tokio::time::sleep(backoff(attempt, &HeaderMap::new())).await;
            }
            Err(e) => return Err(ProviderError::Http(e.without_url().to_string())),
        }
        attempt += 1;
    }
}
