//! The project's environment recipe in the app (spec §70, R-064): read,
//! compared with this computer or one of the user's machines, and exported.
//! Its setup runs in a terminal (`terminal.rs`), where the user sees it.
//!
//! The recipe comes with the repository. Nothing here runs what it names:
//! checking asks known tools for their version, as `director environment
//! check` does.

use axum::extract::{Path as UrlPath, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use director_core::recipe;
use serde::Deserialize;
use serde_json::json;

use super::{ApiError, ApiResult, AppState, cloud, project};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/environment", get(show))
        .route("/projects/{id}/environment/init", post(init))
        .route("/projects/{id}/environment/check", post(check))
        .route("/projects/{id}/environment/export/{format}", get(export))
}

/// The recipe as written, what it says, and its digest: setup is refused if
/// the file changed after the user saw it. A recipe that does not parse is
/// shown with the reason.
async fn show(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let text = recipe::text(&p.repo).map_err(ApiError::bad)?;
    let Some(text) = text else {
        return Ok(Json(json!({ "file": recipe::FILE, "exists": false })));
    };
    let (parsed, error) = match recipe::parse(&text) {
        Ok(r) => (Some(r), None),
        Err(e) => (None, Some(e)),
    };
    Ok(Json(json!({
        "file": recipe::FILE,
        "exists": true,
        "text": text,
        "digest": recipe::digest(&text),
        "recipe": parsed,
        "error": error,
    })))
}

/// A first recipe from the project's files and the tools on this computer.
async fn init(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let args = vec![
        "environment".to_owned(),
        "init".to_owned(),
        "--json".to_owned(),
        format!("--repo={}", p.repo.display()),
    ];
    cloud::director(&s, args, Vec::new()).await
}

#[derive(Deserialize)]
struct Check {
    /// One of the user's machines; this computer when absent.
    host: Option<String>,
}

/// What a machine lacks for the project.
async fn check(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Check>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let mut args = vec![
        "environment".to_owned(),
        "check".to_owned(),
        "--json".to_owned(),
        format!("--repo={}", p.repo.display()),
    ];
    if let Some(h) = &b.host {
        args.push(format!("--host={}", super::terminal::machine(h)?));
    }
    // It ends with an error when something is missing, and still answers.
    cloud::director_answering(&s, args).await
}

/// The recipe in another format. Shown, not written: the user decides
/// where it goes.
async fn export(
    State(s): State<AppState>,
    UrlPath((id, format)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let r = recipe::load(&p.repo)
        .map_err(ApiError::bad)?
        .ok_or_else(|| ApiError::bad(format!("this project has no {}", recipe::FILE)))?;
    let (text, file) = match format.as_str() {
        "dockerfile" => (r.dockerfile(), "Dockerfile"),
        "devcontainer" => (r.devcontainer(), ".devcontainer/devcontainer.json"),
        "cloud-init" => (Ok(r.cloud_init()), "cloud-init.yaml"),
        _ => return Err(ApiError::bad("dockerfile, devcontainer or cloud-init")),
    };
    let note = (format == "dockerfile" && !p.repo.join(".dockerignore").exists()).then_some(
        "There is no .dockerignore, so everything in the folder goes into the image, files such \
         as .env too.",
    );
    Ok(Json(json!({
        "text": text.map_err(ApiError::bad)?,
        "file": file,
        "note": note,
    })))
}
