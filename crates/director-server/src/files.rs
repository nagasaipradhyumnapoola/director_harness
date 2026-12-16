//! A project's files over the local API (O-D01): on this computer, or in the
//! project's folder on one of the user's machines, through `director host`.
//! Nothing outside that folder is listed, read or written, also when a link
//! in the project leads there.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use director_core::home::Project;
use director_tools::{Workspace, WorkspaceError};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use super::{ApiError, ApiResult, AppState, cloud, hide_window, project};

/// One file is held in memory on its way.
const MAX: u64 = 64 * 1024 * 1024;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/files", get(list))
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

fn local(p: &Project, path: &str) -> Result<PathBuf, ApiError> {
    // On Windows a colon names a hidden stream of a file, or a drive.
    if cfg!(windows) && path.contains(':') {
        return Err(ApiError::bad("a path in the project has no colon"));
    }
    Workspace::new(&p.repo)
        .and_then(|w| w.resolve(path.trim_matches('/')))
        .map_err(|e| match e {
            WorkspaceError::Io(e) => failed(Path::new(path), &e),
            e => ApiError::bad(e.to_string()),
        })
}

fn failed(path: &Path, e: &std::io::Error) -> ApiError {
    let m = format!("{}: {e}", path.display());
    match e.kind() {
        std::io::ErrorKind::NotFound => ApiError::missing(m),
        _ => ApiError::bad(m),
    }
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
            let args = ["host", "--json", "ls", &inside, "--", h, path];
            let out = director(&s, &args, &[]).await?;
            serde_json::from_slice::<Vec<Value>>(&out).map_err(ApiError::internal)?
        }
        None => {
            let dir = local(&p, &q.path)?;
            tokio::task::spawn_blocking(move || entries(&dir).map_err(|e| failed(&dir, &e)))
                .await
                .map_err(ApiError::internal)??
        }
    };
    // Folders first, then by name as people read it.
    entries.sort_by_cached_key(|e| {
        let name = e["name"].as_str().unwrap_or_default();
        (e["kind"] != "dir", name.to_lowercase(), name.to_owned())
    });
    Ok(Json(Value::Array(entries)))
}

fn entries(dir: &Path) -> std::io::Result<Vec<Value>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        // One that is gone by now is not an error.
        let Ok(m) = e.metadata() else { continue };
        let kind = if m.is_symlink() {
            "link"
        } else if m.is_dir() {
            "dir"
        } else if m.is_file() {
            "file"
        } else {
            "other"
        };
        let size = if m.is_file() { m.len() } else { 0 };
        out.push(json!({"name": e.file_name().to_string_lossy(), "kind": kind, "size": size}));
    }
    Ok(out)
}

/// The bytes of a file, never as a type a browser would run.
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
            let file = local(&p, &q.path)?;
            let m = tokio::fs::metadata(&file)
                .await
                .map_err(|e| failed(&file, &e))?;
            if !m.is_file() {
                return Err(ApiError::bad(format!("{} is not a file", q.path)));
            }
            if m.len() > MAX {
                return Err(ApiError::bad(format!(
                    "{} is larger than {MAX} bytes",
                    q.path
                )));
            }
            tokio::fs::read(&file)
                .await
                .map_err(|e| failed(&file, &e))?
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
            let file = local(&p, &q.path)?;
            let replace = q.replace;
            let bytes = body.clone();
            tokio::task::spawn_blocking(move || put(&file, &bytes, replace))
                .await
                .map_err(ApiError::internal)??;
        }
    }
    Ok(Json(json!({"path": q.path, "bytes": body.len()})))
}

/// Written next to it and renamed, so a file is never half there.
fn put(file: &Path, bytes: &[u8], replace: bool) -> Result<(), ApiError> {
    let old = std::fs::metadata(file).ok();
    if old.as_ref().is_some_and(std::fs::Metadata::is_dir) {
        return Err(ApiError::bad(format!("{} is a folder", file.display())));
    }
    if old.is_some() && !replace {
        return Err(ApiError::bad(format!("{} already exists", file.display())));
    }
    let mut random = [0u8; 8];
    getrandom::fill(&mut random).map_err(ApiError::internal)?;
    let tmp = file.with_file_name(format!(
        ".director-upload.{:016x}",
        u64::from_ne_bytes(random)
    ));
    // Only a file that was not there: the repository may have a link of
    // that name, and writing would follow it out of the project.
    let mut f = std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| failed(file, &e))?;
    let written = f.write_all(bytes).and_then(|()| match &old {
        // A script stays one that can be run.
        Some(m) => f.set_permissions(m.permissions()),
        None => Ok(()),
    });
    drop(f);
    let done = written.and_then(|()| std::fs::rename(&tmp, file));
    done.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        failed(file, &e)
    })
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
