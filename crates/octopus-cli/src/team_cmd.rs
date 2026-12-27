//! `octopus tmux …`: what an agent with a team calls instead of tmux
//! (ADR-067). It passes the words to the API that opened the agent's
//! terminal, and prints and returns what comes back.

use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use octopus_core::notes;

#[derive(serde::Deserialize)]
struct Said {
    out: String,
    err: String,
    code: u8,
}

/// Posts to the API of the Octopus that runs on this computer, and returns
/// its answer. An error is what it refused.
pub(crate) async fn tell(path: &str, body: &serde_json::Value) -> Result<String> {
    tell_for(path, body, Duration::from_secs(30)).await
}

/// The same for what may take longer, such as an answer of the user's.
pub(crate) async fn tell_for(
    path: &str,
    body: &serde_json::Value,
    patience: Duration,
) -> Result<String> {
    call(path, Some(body), patience).await
}

/// Asks it for something, and changes nothing.
pub(crate) async fn ask(path: &str, patience: Duration) -> Result<String> {
    call(path, None, patience).await
}

async fn call(path: &str, body: Option<&serde_json::Value>, patience: Duration) -> Result<String> {
    let home = octopus_core::home::octopus_home().context("no home folder")?;
    let dir = octopus_server::server_dir(&home);
    let info: serde_json::Value = serde_json::from_slice(
        &std::fs::read(dir.join("server.json")).context("Octopus is not running")?,
    )?;
    let port = info["port"].as_u64().context("Octopus is not running")?;
    let token = std::fs::read_to_string(dir.join("token"))?;
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(patience)
        .build()?;
    let url = format!("http://127.0.0.1:{port}/api/v1{path}");
    let r = match body {
        Some(b) => http
            .post(url)
            .header("content-type", "application/json")
            .body(b.to_string()),
        None => http.get(url),
    };
    let r = r
        .bearer_auth(token.trim())
        .send()
        .await
        .context("Octopus is not running")?;
    let ok = r.status().is_success();
    let text = r.text().await?;
    if !ok {
        bail!("{text}");
    }
    Ok(text)
}

pub async fn run(args: Vec<String>) -> Result<ExitCode> {
    let id = std::env::var(notes::TERMINAL)
        .context("this runs in a terminal of Octopus's, for an agent with a team")?;
    let body = serde_json::json!({ "args": args });
    let said: Said = serde_json::from_str(&tell(&format!("/terminals/{id}/tmux"), &body).await?)?;
    print!("{}", said.out);
    eprint!("{}", said.err);
    Ok(ExitCode::from(said.code))
}
