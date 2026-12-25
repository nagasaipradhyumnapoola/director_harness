//! Keeps `director cloud live` running for every project whose phones may
//! reach this computer, and knows how each of them stands (ADR-086).

use std::{collections::HashMap, process::Stdio, time::Duration};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

use super::*;

const LOOK: Duration = Duration::from_secs(5);
/// One that ended because of an error is started again after this.
const AGAIN: Duration = Duration::from_secs(60);

/// How each project's connection stands, by project id.
pub(super) type Standing = std::sync::Mutex<HashMap<String, Value>>;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/projects/{id}/cloud/live/{device}/remove", post(remove))
}

/// The phones of a project that may connect, and how that stands.
pub(super) fn shown(s: &AppState, p: &Project) -> Value {
    let now =
        s.0.live
            .lock()
            .ok()
            .and_then(|m| m.get(&project_id(p)).cloned());
    json!({ "phones": phones(p), "now": now })
}

fn phones(p: &Project) -> Vec<Value> {
    let read = std::fs::read(p.state_dir.join("cloud").join("live.json")).ok();
    let read = read.and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    read.and_then(|v| v["phones"].as_array().cloned())
        .unwrap_or_default()
}

/// Ends a phone's live connection for good; the rest of its pairing stays.
async fn remove(
    State(s): State<AppState>,
    UrlPath((id, device)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let args = [format!("--remove={device}")];
    cloud::cloud(
        &s,
        &p,
        std::iter::once("live".to_owned()).chain(args),
        vec![],
    )
    .await
}

fn set(s: &AppState, id: &str, v: Option<Value>) {
    if let Ok(mut m) = s.0.live.lock() {
        match v {
            Some(v) => m.insert(id.to_owned(), v),
            None => m.remove(id),
        };
    }
}

pub(super) async fn keep(s: AppState) {
    // Dropping it at the end of the server ends all of them.
    let mut tasks = tokio::task::JoinSet::new();
    let mut tick = tokio::time::interval(LOOK);
    let mut there = std::collections::HashSet::new();
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            Some(ended) = tasks.join_next() => {
                if let Ok(id) = ended {
                    there.remove(&id);
                }
                continue;
            }
        }
        for p in projects(&s.0.home) {
            let id = project_id(&p);
            if there.contains(&id) || phones(&p).is_empty() {
                continue;
            }
            there.insert(id.clone());
            let s = s.clone();
            tasks.spawn(async move {
                if let Err(why) = one(&s, &p, &id).await {
                    set(
                        &s,
                        &id,
                        Some(json!({ "state": "failed", "phones": [], "problem": why })),
                    );
                    tokio::time::sleep(AGAIN).await;
                }
                set(&s, &id, None);
                id
            });
        }
    }
}

/// One project's connection, until it has no phones any more.
async fn one(s: &AppState, p: &Project, id: &str) -> Result<(), String> {
    let mut cmd = tokio::process::Command::new(&s.0.exe);
    cmd.args(["cloud", "live", "--attached"])
        .arg(format!("--repo={}", p.repo.display()))
        .arg(format!("--state-dir={}", p.state_dir.display()))
        .env("DIRECTOR_HOME", &s.0.home)
        // Kept open: when this server ends in any way, it is closed.
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    hide_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let mut said = String::new();
    if let (Some(out), Some(err)) = (child.stdout.take(), child.stderr.take()) {
        let told = async {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                if let Ok(v) = serde_json::from_str(&l) {
                    set(s, id, Some(v));
                }
            }
        };
        let mut err = err.take(8 * 1024);
        let _ = tokio::join!(told, err.read_to_string(&mut said));
    }
    let end = child.wait().await.map_err(|e| e.to_string())?;
    if end.success() {
        return Ok(());
    }
    Err(cloud::refused(said.as_bytes()).1)
}
