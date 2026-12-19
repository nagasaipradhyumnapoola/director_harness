//! A project's files over the local API (O-D01): on this computer, or in the
//! project's folder on one of the user's machines, through `director host`.
//! Nothing outside that folder is listed, read or written, also when a link
//! in the project leads there.

use std::process::Stdio;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use director_core::home::Project;
use director_tools::project_files::{self as files, FileError};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use super::{ApiError, ApiResult, AppState, cloud, hide_window, project};

/// One file is held in memory on its way.
const MAX: u64 = 64 * 1024 * 1024;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/files", get(list))
        .route("/projects/{id}/files/search", get(search))
        .route("/projects/{id}/files/rename", post(rename))
        .route("/projects/{id}/files/remove", post(remove))
        .route(
            "/projects/{id}/files/content",
            get(read)
                .post(write)
                .layer(DefaultBodyLimit::max(MAX as usize)),
        )
}

#[derive(Deserialize)]
struct At {
    /// In the project's folder, with `/` between names. Empty is the folder.
    #[serde(default)]
    path: String,
    /// One of the user's machines, instead of this computer.
    host: Option<String>,
    /// For writing: replace a file that is there.
    #[serde(default)]
    replace: bool,
}

/// What `director host` is told to keep inside, on that machine.
fn there(p: &Project, host: &str) -> Result<String, ApiError> {
    cloud::folder_on(p, host)
        .ok_or_else(|| ApiError::missing(format!("this project is not on {host}")))
}

impl From<FileError> for ApiError {
    fn from(e: FileError) -> Self {
        match e {
            FileError::Refused(m) => ApiError::bad(m),
            FileError::Missing(m) => ApiError::missing(m),
        }
    }
}

/// Runs a file operation of the project off the async threads.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, FileError> + Send + 'static,
) -> Result<T, ApiError> {
    Ok(tokio::task::spawn_blocking(f)
        .await
        .map_err(ApiError::internal)??)
}

async fn list(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<At>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let mut entries = match &q.host {
        Some(h) => {
            let inside = format!("--inside={}", there(&p, h)?);
            let path = if q.path.is_empty() { "." } else { &q.path };
            let args = ["host", "--json", "ls", "--git", &inside, "--", h, path];
            let out = director(&s, &args, &[]).await?;
            serde_json::from_slice::<Vec<Value>>(&out).map_err(ApiError::internal)?
        }
        None => {
            let (root, at) = (p.repo.clone(), q.path.clone());
            let (found, git) = tokio::join!(
                blocking(move || files::list(&root, &at)),
                director_tools::git_status(&p.repo),
            );
            let mut found = found?;
            if let Some(g) = git {
                files::mark(&mut found, &q.path, &g);
            }
            found.iter().map(|e| json!(e)).collect()
        }
    };
    // Folders first, then by name as people read it.
    entries.sort_by_cached_key(|e| {
        let name = e["name"].as_str().unwrap_or_default();
        (e["kind"] != "dir", name.to_lowercase(), name.to_owned())
    });
    Ok(Json(Value::Array(entries)))
}

async fn read(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<At>,
) -> Result<Response, ApiError> {
    let p = project(&s, &id)?;
    let bytes = match &q.host {
        Some(h) => {
            let inside = format!("--inside={}", there(&p, h)?);
            let max = format!("--max-bytes={MAX}");
            let args = ["host", "get", &inside, &max, "--", h, &q.path, "-"];
            director(&s, &args, &[]).await?
        }
        None => {
            let (root, path) = (p.repo.clone(), q.path.clone());
            blocking(move || files::read(&root, &path, MAX)).await?
        }
    };
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CONTENT_DISPOSITION, "attachment"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}

/// Writes the request's body to a file in a folder that is there.
async fn write(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<At>,
    body: Bytes,
) -> ApiResult {
    let p = project(&s, &id)?;
    match &q.host {
        Some(h) => {
            let inside = format!("--inside={}", there(&p, h)?);
            let mut args = vec!["host", "--json", "put", &inside];
            if !q.replace {
                args.push("--new");
            }
            args.extend(["--", h, "-", &q.path]);
            director(&s, &args, &body).await?;
        }
        None => {
            let (root, path, replace) = (p.repo.clone(), q.path.clone(), q.replace);
            let bytes = body.clone();
            blocking(move || files::write(&root, &path, &bytes, replace)).await?;
        }
    }
    Ok(Json(json!({"path": q.path, "bytes": body.len()})))
}

#[derive(Deserialize)]
struct Search {
    q: String,
    /// Lines that hold it, instead of paths.
    #[serde(default)]
    text: bool,
    host: Option<String>,
}

/// Files whose path holds the text, or lines that do, ignoring case.
async fn search(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<Search>,
) -> ApiResult {
    let p = project(&s, &id)?;
    if q.q.trim().is_empty() {
        return Err(ApiError::bad("search for some text"));
    }
    let mut found: Vec<director_tools::Found> = match &q.host {
        Some(h) => {
            let inside = format!("--inside={}", there(&p, h)?);
            let mut args = vec!["host", "--json", "find", &inside];
            if q.text {
                args.push("--text");
            }
            args.extend(["--", h, &q.q]);
            let out = director(&s, &args, &[]).await?;
            serde_json::from_slice(&out).map_err(ApiError::internal)?
        }
        None => {
            let (root, text) = (p.repo.clone(), q.text);
            let query = q.q.clone();
            tokio::task::spawn_blocking(move || director_tools::find_files(&root, &query, text))
                .await
                .map_err(ApiError::internal)?
        }
    };
    let more = found.len() > director_tools::MAX_FOUND;
    found.truncate(director_tools::MAX_FOUND);
    Ok(Json(json!({ "found": found, "more": more })))
}

#[derive(Deserialize)]
struct Rename {
    from: String,
    to: String,
    host: Option<String>,
}

/// Moves a file or folder to a path in the project that is not taken.
async fn rename(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Rename>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let (from, to) = (files::entry_path(&b.from)?, files::entry_path(&b.to)?);
    match &b.host {
        Some(h) => {
            let inside = format!("--inside={}", there(&p, h)?);
            director(
                &s,
                &["host", "--json", "mv", &inside, "--", h, from, to],
                &[],
            )
            .await?;
        }
        None => {
            let (root, a, z) = (p.repo.clone(), from.to_owned(), to.to_owned());
            blocking(move || files::rename(&root, &a, &z)).await?;
        }
    }
    Ok(Json(json!({ "from": from, "to": to })))
}

#[derive(Deserialize)]
struct Remove {
    path: String,
    /// A folder, with everything in it. Without it a folder is refused.
    #[serde(default)]
    folder: bool,
    host: Option<String>,
}

/// Deletes a file, a link, or a folder with all it holds.
async fn remove(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Remove>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let path = files::entry_path(&b.path)?;
    match &b.host {
        Some(h) => {
            let inside = format!("--inside={}", there(&p, h)?);
            let mut args = vec!["host", "--json", "rm", &inside];
            if b.folder {
                args.push("--recursive");
            }
            args.extend(["--", h, path]);
            director(&s, &args, &[]).await?;
        }
        None => {
            let (root, name, folder) = (p.repo.clone(), path.to_owned(), b.folder);
            blocking(move || files::remove(&root, &name, folder)).await?;
        }
    }
    Ok(Json(json!({ "removed": path })))
}

/// Runs `director` with `input` and returns what it printed.
async fn director(s: &AppState, args: &[&str], input: &[u8]) -> Result<Vec<u8>, ApiError> {
    let mut cmd = tokio::process::Command::new(&s.0.exe);
    cmd.args(args)
        .env("DIRECTOR_HOME", &s.0.home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    hide_window(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| ApiError::internal(format!("starting {}: {e}", s.0.exe.display())))?;
    let stdin = child.stdin.take();
    let feed = async move {
        if let Some(mut i) = stdin {
            // It may end before it has read everything, and says why.
            let _ = i.write_all(input).await;
        }
    };
    let ((), out) = tokio::join!(feed, child.wait_with_output());
    let out = out.map_err(ApiError::internal)?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    Err(cloud::refused(&out.stderr))
}
