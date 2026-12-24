//! Speech to text for the app (row O-J04). The work is done by
//! `director dictation`; what was recorded is kept only while it is heard.

use std::io::Write;

use axum::body::Bytes;
use axum::extract::DefaultBodyLimit;

use super::*;

/// What `director dictation hear` takes at most.
const MAX_SOUND: usize = 25 * 1024 * 1024;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/dictation", get(status))
        .route("/dictation/settings", post(set))
        .route("/dictation/get", post(fetch))
        .route("/dictation/remove", post(remove))
        .route(
            "/dictation/hear",
            post(hear).layer(DefaultBodyLimit::max(MAX_SOUND)),
        )
}

async fn run(s: &AppState, args: Vec<String>) -> ApiResult {
    let all = ["dictation", "--json"].map(str::to_owned);
    cloud::director(s, all.into_iter().chain(args).collect(), Vec::new()).await
}

fn failed(s: &AppState) -> std::sync::MutexGuard<'_, Option<String>> {
    s.0.dictation
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// How it is set up, and why the last fetch failed.
async fn status(State(s): State<AppState>) -> ApiResult {
    let Json(mut v) = run(&s, Vec::new()).await?;
    v["failed"] = json!(*failed(&s));
    Ok(Json(v))
}

#[derive(Deserialize)]
struct Choice {
    model: Option<String>,
    language: Option<String>,
    words: Option<String>,
}

async fn set(State(s): State<AppState>, Json(c): Json<Choice>) -> ApiResult {
    let mut args = vec!["set".to_owned()];
    for (flag, v) in [
        ("--model", c.model),
        ("--language", c.language),
        ("--words", c.words),
    ] {
        if let Some(v) = v {
            args.push(format!("{flag}={v}"));
        }
    }
    run(&s, args).await
}

#[derive(Deserialize)]
struct Which {
    model: Option<String>,
}

/// Begins to fetch, which takes minutes; the status says how far it is.
async fn fetch(State(s): State<AppState>, Json(w): Json<Which>) -> ApiResult {
    let model = w.model.unwrap_or_else(|| "base".into());
    if !model.chars().all(|c| c.is_ascii_lowercase()) {
        return Err(ApiError::bad("no model is called that"));
    }
    *failed(&s) = None;
    let all = s.clone();
    tokio::spawn(async move {
        if let Err(e) = run(&all, vec!["get".into(), model]).await {
            *failed(&all) = Some(e.1);
        }
    });
    Ok(Json(json!({"began": true})))
}

async fn remove(State(s): State<AppState>, Json(w): Json<Which>) -> ApiResult {
    let mut args = vec!["remove".to_owned()];
    args.extend(w.model.map(|m| m.trim_start_matches('-').to_owned()));
    run(&s, args).await
}

async fn hear(State(s): State<AppState>, sound: Bytes) -> ApiResult {
    // It goes with this value, whatever happens.
    let mut f = tempfile::Builder::new()
        .prefix("director-heard-")
        .suffix(".wav")
        .tempfile()
        .map_err(ApiError::internal)?;
    f.write_all(&sound).map_err(ApiError::internal)?;
    let path = f.into_temp_path();
    run(&s, vec!["hear".into(), path.to_string_lossy().into_owned()]).await
}
