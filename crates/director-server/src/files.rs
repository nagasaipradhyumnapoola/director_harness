//! A project's files over the local API (O-D01): on this computer, or in the
//! project's folder on one of the user's machines, through `director host`.
//! Nothing outside that folder is listed, read or written, also when a link
//! in the project leads there.

use std::process::Stdio;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use director_core::home::Project;
use director_tools::project_files::{self as files, FileError};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use super::{ApiError, ApiResult, AppState, cloud, hide_window, project};

/// The largest file read or written on this computer. It is streamed, never
/// held whole.
const MAX: u64 = 16 * 1024 * 1024 * 1024;
/// The largest on another machine, which `director host` copies whole.
pub(super) const MAX_THERE: u64 = 512 * 1024 * 1024;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/files", get(list))
        .route("/projects/{id}/files/search", get(search))
        .route("/schemas", get(schemas))
        .route("/projects/{id}/files/rename", post(rename))
        .route("/projects/{id}/files/remove", post(remove))
        .route(
            "/projects/{id}/files/content",
            // Counted as it arrives instead.
            get(read).post(write).layer(DefaultBodyLimit::disable()),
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
    /// For writing: only over the content with this SHA-256.
    over: Option<String>,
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
            e @ FileError::Changed(_) => ApiError(StatusCode::CONFLICT, e.to_string()),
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
    let (body, size) = match &q.host {
        Some(h) => {
            let inside = format!("--inside={}", there(&p, h)?);
            let max = format!("--max-bytes={MAX_THERE}");
            let args = ["host", "get", &inside, &max, "--", h, &q.path, "-"];
            (director_out(&s, &args).await?, None)
        }
        None => {
            let (root, path) = (p.repo.clone(), q.path.clone());
            let (f, size) = blocking(move || files::open(&root, &path, MAX)).await?;
            let stream = tokio_util::io::ReaderStream::new(tokio::fs::File::from_std(f));
            (Body::from_stream(stream), Some(size))
        }
    };
    let mut r = (
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CONTENT_DISPOSITION, "attachment"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response();
    if let Some(n) = size {
        r.headers_mut()
            .insert(header::CONTENT_LENGTH, header::HeaderValue::from(n));
    }
    Ok(r)
}

/// What `director` prints, as it prints it. A failure before the first
/// bytes is an error; one after them cuts the response short, which the
/// client sees as a broken download.
async fn director_out(s: &AppState, args: &[&str]) -> Result<Body, ApiError> {
    use futures_util::StreamExt;
    let mut cmd = tokio::process::Command::new(&s.0.exe);
    cmd.args(args)
        .env("DIRECTOR_HOME", &s.0.home)
        .envs(s.0.ssh.env())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    hide_window(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| ApiError::internal(format!("starting {}: {e}", s.0.exe.display())))?;
    let out = child
        .stdout
        .take()
        .ok_or_else(|| ApiError::internal("no output"))?;
    let mut err = child
        .stderr
        .take()
        .ok_or_else(|| ApiError::internal("no errors"))?;
    let mut stream = tokio_util::io::ReaderStream::new(out);
    let first = stream
        .next()
        .await
        .transpose()
        .map_err(ApiError::internal)?;
    let ended = async move {
        let mut said = Vec::new();
        let _ = tokio::io::AsyncReadExt::read_to_end(&mut err, &mut said).await;
        match child.wait().await {
            Ok(st) if st.success() => Ok(()),
            _ => Err(String::from_utf8_lossy(&said).trim().to_owned()),
        }
    };
    let Some(first) = first else {
        return match ended.await {
            Ok(()) => Ok(Body::empty()),
            Err(said) => Err(cloud::refused(said.as_bytes())),
        };
    };
    let rest = stream.chain(futures_util::stream::once(async move {
        ended
            .await
            .map(|()| axum::body::Bytes::new())
            .map_err(std::io::Error::other)
    }));
    Ok(Body::from_stream(
        futures_util::stream::once(async move { Ok(first) }).chain(rest),
    ))
}

/// Writes the request's body to a file in a folder that is there.
async fn write(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<At>,
    body: Body,
) -> ApiResult {
    let p = project(&s, &id)?;
    let n = match &q.host {
        Some(h) => {
            let inside = there(&p, h)?;
            if let Some(over) = &q.over {
                let within = format!("--inside={inside}");
                let max = format!("--max-bytes={MAX_THERE}");
                let args = ["host", "get", &within, &max, "--", h, &q.path, "-"];
                let now = match director(&s, &args, &[]).await {
                    Ok(b) => Some(director_tools::sha256_bytes(&b)),
                    Err(e) if e.0 == StatusCode::NOT_FOUND => None,
                    Err(e) => return Err(e),
                };
                if now.as_ref() != Some(over) {
                    return Err(FileError::Changed(q.path).into());
                }
            }
            store_there(&s, h, Some(&inside), &q.path, q.replace, body)
                .await?
                .1
        }
        None => store_here(&p.repo, &q.path, q.replace, q.over, body, MAX).await?,
    };
    Ok(Json(json!({"path": q.path, "bytes": n})))
}

/// Puts a body in a file on a machine, in its folder `inside` or from the
/// user's home. Returns the whole path there, and the size.
pub(super) async fn store_there(
    s: &AppState,
    host: &str,
    inside: Option<&str>,
    path: &str,
    replace: bool,
    body: Body,
) -> Result<(String, u64), ApiError> {
    use futures_util::StreamExt;
    // `director host put` sends it whole, so it is gathered first.
    let mut chunks = body.into_data_stream();
    let mut all = Vec::new();
    while let Some(c) = chunks.next().await {
        let c = c.map_err(|e| ApiError::bad(format!("the upload broke off: {e}")))?;
        if (all.len() + c.len()) as u64 > MAX_THERE {
            return Err(too_large(path, MAX_THERE));
        }
        all.extend_from_slice(&c);
    }
    let inside = inside.map(|i| format!("--inside={i}"));
    let mut args = vec!["host", "--json", "put"];
    args.extend(inside.as_deref());
    if !replace {
        args.push("--new");
    }
    args.extend(["--", host, "-", path]);
    let out = director(s, &args, &all).await?;
    let said: Value = serde_json::from_slice(&out).map_err(ApiError::internal)?;
    let at = said["path"].as_str().unwrap_or(path).to_owned();
    Ok((at, all.len() as u64))
}

/// Puts a body in a file on this computer, inside the folder `root`, as it
/// arrives. Returns its size.
pub(super) async fn store_here(
    root: &std::path::Path,
    path: &str,
    replace: bool,
    over: Option<String>,
    body: Body,
    max: u64,
) -> Result<u64, ApiError> {
    use futures_util::StreamExt;
    let (root, name) = (root.to_owned(), path.to_owned());
    let mut chunks = body.into_data_stream();
    let mut n: u64 = 0;
    let mut up = blocking(move || files::Upload::begin(&root, &name, replace)).await?;
    let mut file = tokio::fs::File::from_std(up.file().try_clone().map_err(ApiError::internal)?);
    while let Some(c) = chunks.next().await {
        // Dropping `up` removes what was written so far.
        let c = c.map_err(|e| ApiError::bad(format!("the upload broke off: {e}")))?;
        n += c.len() as u64;
        if n > max {
            return Err(too_large(path, max));
        }
        file.write_all(&c)
            .await
            .map_err(|e| ApiError::bad(format!("{}: {e}", up.shown())))?;
    }
    file.flush().await.map_err(ApiError::internal)?;
    drop(file);
    blocking(move || match over {
        Some(sha256) => up.finish_over(&sha256),
        None => up.finish(),
    })
    .await?;
    Ok(n)
}

fn too_large(path: &str, max: u64) -> ApiError {
    ApiError(
        axum::http::StatusCode::PAYLOAD_TOO_LARGE,
        format!("{path} is larger than {} MB", max / 1024 / 1024),
    )
}

#[derive(Deserialize)]
struct Json5 {
    path: String,
    /// What the file says in its `$schema`.
    said: Option<String>,
}

/// What a JSON file may hold, from SchemaStore: its own schema first.
async fn schemas(State(s): State<AppState>, Query(q): Query<Json5>) -> ApiResult {
    let all = director_connect::schemas::find(&s.0.home, &q.path, q.said.as_deref())
        .await
        .map_err(ApiError::bad)?;
    let all: Vec<_> = all
        .into_iter()
        .map(|(url, schema)| json!({ "url": url, "schema": schema }))
        .collect();
    Ok(Json(json!(all)))
}

#[derive(Deserialize)]
struct Search {
    q: String,
    /// Lines that hold it, instead of paths.
    #[serde(default)]
    text: bool,
    /// `q` is a pattern, not the text itself.
    #[serde(default)]
    pattern: bool,
    host: Option<String>,
}

/// Files whose path holds the text, or lines that do, ignoring case.
async fn search(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<Search>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let wanted = director_tools::Wanted::new(&q.q, q.pattern).map_err(ApiError::bad)?;
    let mut found: Vec<director_tools::Found> = match &q.host {
        Some(h) => {
            let inside = format!("--inside={}", there(&p, h)?);
            let mut args = vec!["host", "--json", "find", &inside];
            if q.text {
                args.push("--text");
            }
            if q.pattern {
                args.push("--pattern");
            }
            args.extend(["--", h, &q.q]);
            let out = director(&s, &args, &[]).await?;
            serde_json::from_slice(&out).map_err(ApiError::internal)?
        }
        None => {
            let (root, text) = (p.repo.clone(), q.text);
            tokio::task::spawn_blocking(move || director_tools::find_files(&root, &wanted, text))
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
        .envs(s.0.ssh.env())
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
