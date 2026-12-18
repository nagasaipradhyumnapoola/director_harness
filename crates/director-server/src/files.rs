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
use axum::routing::{get, post};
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

/// A path in the project that something is done to, not the folder itself
/// and not git's own. Each name is a real one: no `.`, `..` or empty one.
fn entry_path(path: &str) -> Result<&str, ApiError> {
    let path = path.trim_matches('/');
    let mut names = path.split('/');
    let bad = path.is_empty()
        || path.contains('\\')
        || path.contains('\0')
        || names.clone().any(|n| matches!(n, "" | "." | ".."))
        || names.next() == Some(".git");
    if bad {
        return Err(ApiError::bad(format!(
            "{path:?} is not something in the project that can be changed"
        )));
    }
    Ok(path)
}

/// The entry itself: a link at the end is not followed, since it is what is
/// moved or removed. Its folder must be in the project.
fn local_entry(p: &Project, path: &str) -> Result<PathBuf, ApiError> {
    let path = entry_path(path)?;
    // On Windows a colon names a hidden stream of a file.
    if cfg!(windows) && path.contains(':') {
        return Err(ApiError::bad("a path in the project has no colon"));
    }
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    Ok(local(p, dir)?.join(name))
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
            let args = ["host", "--json", "ls", "--git", &inside, "--", h, path];
            let out = director(&s, &args, &[]).await?;
            serde_json::from_slice::<Vec<Value>>(&out).map_err(ApiError::internal)?
        }
        None => {
            let dir = local(&p, &q.path)?;
            let (found, git) = tokio::join!(
                tokio::task::spawn_blocking(move || entries(&dir).map_err(|e| failed(&dir, &e))),
                director_tools::git_status(&p.repo),
            );
            let mut found = found.map_err(ApiError::internal)??;
            if let Some(g) = git {
                let at = q.path.trim_matches('/');
                for e in &mut found {
                    let name = e["name"].as_str().unwrap_or_default();
                    let path = if at.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{at}/{name}")
                    };
                    if let Some(s) = g.of(&path, e["kind"] == "dir") {
                        e["git"] = json!(s);
                    }
                }
            }
            found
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
    let (from, to) = (entry_path(&b.from)?, entry_path(&b.to)?);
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
            let (a, z) = (local_entry(&p, from)?, local_entry(&p, to)?);
            let names = (from.to_owned(), to.to_owned());
            tokio::task::spawn_blocking(move || move_entry((&a, &names.0), (&z, &names.1)))
                .await
                .map_err(ApiError::internal)??;
        }
    }
    Ok(Json(json!({ "from": from, "to": to })))
}

/// Each with its path in the project, which errors name.
fn move_entry((from, a): (&Path, &str), (to, z): (&Path, &str)) -> Result<(), ApiError> {
    std::fs::symlink_metadata(from).map_err(|e| failed(Path::new(a), &e))?;
    // Where names ignore case, `a` to `A` is the same entry, and allowed.
    let same = cfg!(any(windows, target_os = "macos"))
        && from.to_string_lossy().to_lowercase() == to.to_string_lossy().to_lowercase();
    if std::fs::symlink_metadata(to).is_ok() && !same {
        return Err(ApiError::bad(format!("{z} already exists")));
    }
    std::fs::rename(from, to).map_err(|e| failed(Path::new(z), &e))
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
    let path = entry_path(&b.path)?;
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
            let e = local_entry(&p, path)?;
            let (folder, name) = (b.folder, path.to_owned());
            tokio::task::spawn_blocking(move || remove_entry(&e, &name, folder))
                .await
                .map_err(ApiError::internal)??;
        }
    }
    Ok(Json(json!({ "removed": path })))
}

fn remove_entry(e: &Path, name: &str, folder: bool) -> Result<(), ApiError> {
    let shown = Path::new(name);
    let m = std::fs::symlink_metadata(e).map_err(|err| failed(shown, &err))?;
    let done = if m.is_symlink() {
        // On Windows a link to a folder is removed as a folder.
        std::fs::remove_file(e).or_else(|_| std::fs::remove_dir(e))
    } else if m.is_dir() {
        if !folder {
            return Err(ApiError::bad(format!("{name} is a folder")));
        }
        // It does not follow links inside: only what is in the folder goes.
        std::fs::remove_dir_all(e)
    } else {
        std::fs::remove_file(e)
    };
    done.map_err(|err| failed(shown, &err))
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
