//! Director's local API (spec §81-84, ADR-001): what the desktop app and
//! the status island talk to.
//!
//! - Loopback only. `bind` refuses any other address.
//! - Every route but `/api/v1/health` needs the per-install token from
//!   `<home>/server/token`: `Authorization: Bearer <token>`, or, for the
//!   WebSocket (browsers cannot set headers on one), the subprotocol
//!   `director-token.<token>` next to `director.v1`.
//! - The `Host` header must name the loopback address and port, so a web
//!   page that rebinds its own domain to 127.0.0.1 is refused.
//! - Events carry a cursor (their insertion order in the append-only
//!   journal); a client resumes a stream by passing its last cursor back.
//! - Nothing proposed by the Advisor runs unless the request confirms it
//!   and echoes the SHA-256 of the exact task text it showed.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as UrlPath, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use director_core::Journal;
use director_core::advisor::{self, AdvisorBudget, Applied, HandoffKind, Thread};
use director_core::home::{Project, projects, record_repo};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower_http::cors::{AllowOrigin, CorsLayer};

/// The WebSocket subprotocol a client must offer.
pub const PROTOCOL: &str = "director.v1";
/// Prefix of the subprotocol that carries the token.
pub const TOKEN_PROTOCOL: &str = "director-token.";

/// Origins the desktop app runs under (Tauri, and its dev server).
const ORIGINS: &[&str] = &[
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
    "http://localhost:1420",
    "http://127.0.0.1:1420",
];

#[derive(Debug, Clone)]
pub struct Config {
    /// Director's home (`~/.director`).
    pub home: PathBuf,
    /// The `director` executable, for starting runs.
    pub exe: PathBuf,
    pub addr: SocketAddr,
}

#[derive(Clone)]
pub struct AppState(Arc<Inner>);

struct Inner {
    home: PathBuf,
    exe: PathBuf,
    token: String,
    hosts: Vec<String>,
    journals: tokio::sync::Mutex<HashMap<PathBuf, Journal>>,
}

impl AppState {
    async fn journal(&self, state_dir: &Path) -> Result<Journal, ApiError> {
        let mut map = self.0.journals.lock().await;
        if let Some(j) = map.get(state_dir) {
            return Ok(j.clone());
        }
        let j = Journal::open(&state_dir.join("director.db"))
            .await
            .map_err(ApiError::internal)?;
        map.insert(state_dir.to_owned(), j.clone());
        Ok(j)
    }
}

/// `<home>/server`.
pub fn server_dir(home: &Path) -> PathBuf {
    home.join("server")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The per-install token, created on first use (256 random bits). Only the
/// user can read the file on Unix; on Windows it sits in the user's
/// profile.
pub fn token(home: &Path) -> std::io::Result<String> {
    let p = server_dir(home).join("token");
    if let Ok(t) = std::fs::read_to_string(&p) {
        let t = t.trim();
        if t.len() == 64 && t.chars().all(|c| c.is_ascii_hexdigit()) {
            return Ok(t.to_owned());
        }
    }
    let mut buf = [0u8; 32];
    getrandom::fill(&mut buf).map_err(|e| std::io::Error::other(e.to_string()))?;
    let t = hex(&buf);
    std::fs::create_dir_all(server_dir(home))?;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    std::io::Write::write_all(&mut opts.open(&p)?, t.as_bytes())?;
    Ok(t)
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Binds the loopback listener and builds the state. Port 0 picks one.
pub async fn bind(cfg: Config) -> std::io::Result<(TcpListener, AppState)> {
    if !cfg.addr.ip().is_loopback() {
        return Err(std::io::Error::other(
            "the local API only listens on a loopback address (127.0.0.1 or ::1)",
        ));
    }
    let listener = TcpListener::bind(cfg.addr).await?;
    let port = listener.local_addr()?.port();
    let hosts = vec![
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ];
    let token = token(&cfg.home)?;
    let state = AppState(Arc::new(Inner {
        home: cfg.home,
        exe: cfg.exe,
        token,
        hosts,
        journals: tokio::sync::Mutex::default(),
    }));
    Ok((listener, state))
}

/// Serves until `shutdown` resolves. Writes `<home>/server/server.json`
/// (port and pid, no token) for clients to find it, and removes it after.
pub async fn serve(
    listener: TcpListener,
    state: AppState,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let addr = listener.local_addr()?;
    let info = server_dir(&state.0.home).join("server.json");
    std::fs::write(
        &info,
        serde_json::to_vec_pretty(&json!({
            "port": addr.port(),
            "pid": std::process::id(),
            "started_at": chrono::Utc::now(),
        }))?,
    )?;
    let r = axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown)
        .await;
    let _ = std::fs::remove_file(info);
    r
}

#[derive(Debug)]
pub struct ApiError(StatusCode, String);

impl ApiError {
    fn bad(m: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, m.into())
    }
    fn missing(m: impl Into<String>) -> Self {
        Self(StatusCode::NOT_FOUND, m.into())
    }
    fn internal(e: impl std::fmt::Display) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

type ApiResult = Result<Json<Value>, ApiError>;

pub fn router(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(
            ORIGINS.iter().filter_map(|o| HeaderValue::from_str(o).ok()),
        ))
        .allow_methods([Method::GET, Method::POST])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]);
    let api = Router::new()
        .route("/status", get(status))
        .route("/projects", get(list_projects).post(add_project))
        .route("/projects/{id}/tasks", get(tasks))
        .route("/projects/{id}/tasks/{task}", get(task))
        .route("/projects/{id}/events", get(events))
        .route("/projects/{id}/runs", post(start_run))
        .route("/projects/{id}/advisor/threads", get(threads))
        .route("/projects/{id}/advisor/threads/{thread}", get(thread))
        .route("/projects/{id}/advisor/ask", post(ask))
        .route(
            "/projects/{id}/advisor/threads/{thread}/handoffs/{n}/apply",
            post(apply_handoff),
        )
        .route("/providers", get(providers))
        .route("/agents", get(agents))
        .route("/sessions", get(sessions))
        .route("/sessions/{reference}", get(session))
        .route("/sessions/{reference}/import", post(import_session))
        .route("/stream", get(stream))
        .layer(middleware::from_fn_with_state(state.clone(), require_token));
    Router::new()
        .route("/api/v1/health", get(health))
        .nest("/api/v1", api)
        .layer(middleware::from_fn_with_state(state.clone(), require_host))
        .layer(cors)
        .with_state(state)
}

async fn require_host(State(s): State<AppState>, req: Request, next: Next) -> Response {
    let ok = req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|h| s.0.hosts.iter().any(|a| a.eq_ignore_ascii_case(h)));
    if ok {
        next.run(req).await
    } else {
        ApiError(
            StatusCode::MISDIRECTED_REQUEST,
            "the Host header must be the loopback address Director listens on".into(),
        )
        .into_response()
    }
}

fn presented_token(h: &HeaderMap) -> Option<String> {
    if let Some(t) = h
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    {
        return Some(t.trim().to_owned());
    }
    h.get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .find_map(|p| p.trim().strip_prefix(TOKEN_PROTOCOL).map(str::to_owned))
}

async fn require_token(State(s): State<AppState>, req: Request, next: Next) -> Response {
    let ok =
        presented_token(req.headers()).is_some_and(|t| same(t.as_bytes(), s.0.token.as_bytes()));
    if ok {
        next.run(req).await
    } else {
        ApiError(
            StatusCode::UNAUTHORIZED,
            "missing or wrong token (see <director home>/server/token)".into(),
        )
        .into_response()
    }
}

async fn health() -> Json<Value> {
    Json(json!({"ok": true, "version": env!("CARGO_PKG_VERSION")}))
}

fn project_id(p: &Project) -> String {
    p.state_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn project_json(p: &Project) -> Value {
    json!({"id": project_id(p), "name": p.name, "repo": p.repo})
}

fn project(s: &AppState, id: &str) -> Result<Project, ApiError> {
    projects(&s.0.home)
        .into_iter()
        .find(|p| project_id(p) == id)
        .ok_or_else(|| ApiError::missing(format!("no project `{id}`")))
}

async fn list_projects(State(s): State<AppState>) -> ApiResult {
    Ok(Json(Value::Array(
        projects(&s.0.home).iter().map(project_json).collect(),
    )))
}

#[derive(Deserialize)]
struct AddProject {
    repo: PathBuf,
}

async fn add_project(State(s): State<AppState>, Json(b): Json<AddProject>) -> ApiResult {
    let repo = b
        .repo
        .canonicalize()
        .map_err(|e| ApiError::bad(format!("{}: {e}", b.repo.display())))?;
    if !repo.is_dir() {
        return Err(ApiError::bad("not a folder"));
    }
    let dir = director_core::home::project_state_dir(&s.0.home, &repo);
    record_repo(&dir, &repo).map_err(ApiError::internal)?;
    let p = project(
        &s,
        &dir.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    )?;
    Ok(Json(project_json(&p)))
}

#[derive(Deserialize)]
struct Limit {
    limit: Option<u32>,
}

fn task_rows(rows: Vec<director_core::status::TaskRow>) -> Value {
    Value::Array(
        rows.into_iter()
            .map(|(id, objective, state, updated_at)| {
                json!({"id": id, "objective": objective, "state": state, "updated_at": updated_at})
            })
            .collect(),
    )
}

async fn tasks(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<Limit>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let j = s.journal(&p.state_dir).await?;
    let rows = j
        .recent_tasks(q.limit.unwrap_or(50).min(500))
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(task_rows(rows)))
}

async fn task(
    State(s): State<AppState>,
    UrlPath((id, task)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let tid: director_contracts::TaskId = task.parse().map_err(|_| ApiError::bad("bad task id"))?;
    let j = s.journal(&p.state_dir).await?;
    let goal = j
        .task_goal(tid)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::missing("no such task"))?;
    let state = j.task_state(tid).await.map_err(ApiError::internal)?;
    let evidence = j.task_evidence(tid).await.map_err(ApiError::internal)?;
    Ok(Json(
        json!({"id": task, "state": state, "goal": goal, "evidence": evidence}),
    ))
}

#[derive(Deserialize)]
struct After {
    after: Option<i64>,
    limit: Option<u32>,
}

async fn events(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<After>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let j = s.journal(&p.state_dir).await?;
    let after = q.after.unwrap_or(0);
    let rows = j
        .events_since(after, q.limit.unwrap_or(500).min(5000))
        .await
        .map_err(ApiError::internal)?;
    let cursor = rows.last().map_or(after, |(c, _)| *c);
    let list: Vec<Value> = rows
        .into_iter()
        .map(|(c, e)| json!({"cursor": c, "event": e}))
        .collect();
    Ok(Json(json!({"events": list, "cursor": cursor})))
}

/// A `--flag=value` argument, refused when the value could be mistaken for
/// something else.
fn target_arg(flag: &str, v: &str) -> Result<String, ApiError> {
    if advisor::valid_target(v) {
        Ok(format!("--{flag}={v}"))
    } else {
        Err(ApiError::bad(format!(
            "`{flag}` must be an agent id or preset/model"
        )))
    }
}

/// Starts `director run` in `repo` as a child process, its output in
/// `<state>/runs/<time>.log`. Returns its pid and the log path.
async fn spawn_run(
    s: &AppState,
    repo: &Path,
    state_dir: &Path,
    task: &str,
    model: Option<&str>,
    agent: Option<&str>,
    checks: &[String],
) -> Result<(u32, PathBuf), ApiError> {
    if task.trim().is_empty() {
        return Err(ApiError::bad("the task is empty"));
    }
    let mut args = vec![
        "run".to_owned(),
        "--repo".to_owned(),
        repo.display().to_string(),
        format!("--task={task}"),
        "--json".to_owned(),
    ];
    match (model, agent) {
        (Some(m), None) => args.push(target_arg("model", m)?),
        (None, Some(a)) => args.push(target_arg("agent", a)?),
        _ => return Err(ApiError::bad("give exactly one of `model` or `agent`")),
    }
    for c in checks {
        if c.trim().is_empty() {
            return Err(ApiError::bad("an empty check"));
        }
        args.push(format!("--check={c}"));
    }
    let logs = state_dir.join("runs");
    std::fs::create_dir_all(&logs).map_err(ApiError::internal)?;
    let log = logs.join(format!(
        "{}.log",
        chrono::Utc::now().format("%Y%m%d-%H%M%S-%3f")
    ));
    let out = std::fs::File::create(&log).map_err(ApiError::internal)?;
    let err = out.try_clone().map_err(ApiError::internal)?;
    let mut child = tokio::process::Command::new(&s.0.exe)
        .args(&args)
        .current_dir(repo)
        .stdin(std::process::Stdio::null())
        .stdout(out)
        .stderr(err)
        .spawn()
        .map_err(|e| ApiError::internal(format!("starting {}: {e}", s.0.exe.display())))?;
    let pid = child.id().unwrap_or(0);
    // Reap it when it exits.
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    Ok((pid, log))
}

#[derive(Deserialize)]
struct StartRun {
    task: String,
    model: Option<String>,
    agent: Option<String>,
    #[serde(default)]
    checks: Vec<String>,
}

async fn start_run(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<StartRun>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let (pid, log) = spawn_run(
        &s,
        &p.repo,
        &p.state_dir,
        &b.task,
        b.model.as_deref(),
        b.agent.as_deref(),
        &b.checks,
    )
    .await?;
    Ok(Json(json!({"started": true, "pid": pid, "log": log})))
}

async fn threads(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let list: Vec<Value> = advisor::list(&p.state_dir)
        .iter()
        .map(|t| {
            json!({"id": t.id, "title": t.title, "model": t.model, "attached": t.attached,
                   "updated_at": t.updated_at, "handoffs": t.handoffs.len()})
        })
        .collect();
    Ok(Json(Value::Array(list)))
}

fn load_thread(p: &Project, id: &str) -> Result<Thread, ApiError> {
    advisor::load(&p.state_dir, id).map_err(|_| ApiError::missing(format!("no thread `{id}`")))
}

/// A thread for a client: the conversation's text and the handoffs, each
/// with the SHA-256 of its content (what an apply must echo).
fn thread_json(t: &Thread) -> Value {
    let handoffs: Vec<Value> = t
        .handoffs
        .iter()
        .enumerate()
        .map(|(i, h)| {
            json!({"n": i + 1, "kind": h.kind, "title": h.title, "content": h.content,
                   "content_sha256": director_tools::sha256_bytes(h.content.as_bytes()),
                   "target": h.target, "proposed_at": h.proposed_at,
                   "applied_at": h.applied_at, "applied_to": h.applied_to})
        })
        .collect();
    json!({"id": t.id, "title": t.title, "model": t.model, "attached": t.attached,
           "created_at": t.created_at, "updated_at": t.updated_at,
           "transcript": advisor::transcript(t), "handoffs": handoffs,
           "refused": t.refused, "usage": t.usage})
}

async fn thread(
    State(s): State<AppState>,
    UrlPath((id, tid)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    Ok(Json(thread_json(&load_thread(&p, &tid)?)))
}

#[derive(Deserialize)]
struct Ask {
    message: String,
    model: Option<String>,
    thread: Option<String>,
    attach: Option<String>,
    base_url: Option<String>,
}

async fn ask(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Ask>,
) -> ApiResult {
    let p = project(&s, &id)?;
    if b.message.trim().is_empty() {
        return Err(ApiError::bad("the message is empty"));
    }
    let mut t = match &b.thread {
        Some(tid) => load_thread(&p, tid)?,
        None => Thread::new(
            b.model
                .clone()
                .ok_or_else(|| ApiError::bad("a new thread needs `model`"))?,
            b.attach.clone(),
        ),
    };
    if let Some(m) = &b.model {
        t.model.clone_from(m);
    }
    let attach = b.attach.clone().or_else(|| t.attached.clone());
    let env = advisor::gather(&p.repo, &p.state_dir, attach.as_deref(), Some(&s.0.home))
        .await
        .map_err(ApiError::bad)?;
    if t.attached.is_none() {
        t.attached = env.attached.as_ref().map(|a| a.reference.clone());
    }
    let provider = director_providers::HttpProvider::from_ref(&t.model, b.base_url.as_deref())
        .map_err(|e| ApiError::bad(e.to_string()))?;
    let reply = advisor::converse(
        &provider,
        &mut t,
        &b.message,
        &env,
        AdvisorBudget::default(),
    )
    .await;
    advisor::save(&p.state_dir, &t).map_err(ApiError::internal)?;
    Ok(Json(json!({
        "reply": reply.text,
        "new_handoffs": reply.new_handoffs.iter().map(|i| i + 1).collect::<Vec<_>>(),
        "refused": reply.refused,
        "stopped": reply.stopped,
        "thread": thread_json(&t),
    })))
}

#[derive(Deserialize, Default)]
struct ApplyBody {
    /// Required to send: the user confirmed in the app.
    #[serde(default)]
    confirm: bool,
    /// Required to send: SHA-256 of the task text the app showed.
    content_sha256: Option<String>,
    agent: Option<String>,
    model: Option<String>,
    #[serde(default)]
    worktree: bool,
    #[serde(default)]
    checks: Vec<String>,
}

async fn apply_handoff(
    State(s): State<AppState>,
    UrlPath((id, tid, n)): UrlPath<(String, String, usize)>,
    body: Option<Json<ApplyBody>>,
) -> ApiResult {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    let p = project(&s, &id)?;
    let mut t = load_thread(&p, &tid)?;
    let index = n
        .checked_sub(1)
        .filter(|i| *i < t.handoffs.len())
        .ok_or_else(|| ApiError::missing(format!("no handoff {n}")))?;
    let h = t.handoffs[index].clone();
    if h.kind == HandoffKind::SendToAgent {
        // Checked before apply() so nothing is recorded on a refusal.
        let shown = director_tools::sha256_bytes(h.content.as_bytes());
        if !b.confirm {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "sending starts a task: set `confirm` once the user has approved it".into(),
            ));
        }
        if b.content_sha256.as_deref() != Some(shown.as_str()) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "`content_sha256` does not match the handoff: show the user its current text first"
                    .into(),
            ));
        }
    }
    let applied =
        advisor::apply(&p.state_dir, &mut t, index).map_err(|e| ApiError::bad(e.to_string()))?;
    let out = match applied {
        Applied::Prompt(text) => json!({"applied": "prompt", "text": text}),
        Applied::Saved(path) => json!({"applied": "saved", "path": path}),
        Applied::Send { target, prompt } => {
            let (agent, model) = match (b.agent, b.model, target) {
                (Some(a), None, _) => (Some(a), None),
                (None, Some(m), _) => (None, Some(m)),
                (None, None, Some(t)) if t.contains('/') => (None, Some(t)),
                (None, None, Some(t)) => (Some(t), None),
                (Some(_), Some(_), _) => {
                    return Err(ApiError::bad("give `agent` or `model`, not both"));
                }
                (None, None, None) => {
                    return Err(ApiError::bad(
                        "this handoff names no agent or model; give one",
                    ));
                }
            };
            let (dir, place) = if b.worktree {
                let (wt, branch) =
                    advisor::side_worktree(&p.repo, &p.state_dir, &format!("{}-{n}", t.id))
                        .map_err(ApiError::bad)?;
                let place = format!("worktree {} on {branch}", wt.display());
                (wt, place)
            } else {
                (p.repo.clone(), p.repo.display().to_string())
            };
            let (pid, log) = spawn_run(
                &s,
                &dir,
                &p.state_dir,
                &prompt,
                model.as_deref(),
                agent.as_deref(),
                &b.checks,
            )
            .await?;
            let to = agent.or(model).unwrap_or_default();
            advisor::mark_sent(&mut t, index, format!("{to}, {place}, pid {pid}"));
            json!({"applied": "sent", "pid": pid, "log": log, "folder": dir})
        }
    };
    advisor::save(&p.state_dir, &t).map_err(ApiError::internal)?;
    Ok(Json(out))
}

async fn providers(State(s): State<AppState>) -> ApiResult {
    use director_providers::{PRESETS, accounts::Accounts, keys};
    let accounts = Accounts::load(&s.0.home).map_err(ApiError::internal)?;
    let store = keys::default_store();
    let presets: Vec<Value> = PRESETS
        .iter()
        .map(|p| {
            json!({"id": p.id, "label": p.label, "protocol": p.protocol,
                   "base_url": p.effective_base_url(), "local": !p.key_required,
                   "key": director_providers::accounts::key_source(p, &accounts, store.as_ref())})
        })
        .collect();
    // Names and settings only: keys never leave the keychain.
    let accounts: Vec<Value> = accounts
        .list
        .iter()
        .map(|a| {
            json!({"name": a.name, "preset": a.preset, "base_url": a.base_url,
                   "default_model": a.default_model, "paused": a.paused})
        })
        .collect();
    Ok(Json(
        json!({"presets": presets, "accounts": accounts, "keychain": store.describe()}),
    ))
}

async fn agents() -> ApiResult {
    let mut out = Vec::new();
    for d in director_agents::detect::detect_all() {
        let login = match (d.path.is_some(), director_agents::registry::find(d.id)) {
            (true, Some(spec)) => Some(director_agents::login::status(spec).await),
            _ => None,
        };
        out.push(
            json!({"id": d.id, "name": d.name, "tier": d.tier, "verified": d.verified,
                        "installed": d.path.is_some(), "path": d.path,
                        "login": login.map(|l| format!("{l:?}"))}),
        );
    }
    Ok(Json(Value::Array(out)))
}

#[derive(Deserialize)]
struct SessionQuery {
    harness: Option<String>,
    q: Option<String>,
    limit: Option<usize>,
}

async fn sessions(State(s): State<AppState>, Query(q): Query<SessionQuery>) -> ApiResult {
    use director_agents::sessions::{Harness, all_sessions, matches};
    let hs: Vec<Harness> = match q.harness.as_deref() {
        None | Some("all") => Harness::ALL.to_vec(),
        Some(h) => vec![Harness::parse(h).ok_or_else(|| ApiError::bad("unknown harness"))?],
    };
    let limit = q.limit.unwrap_or(50).min(500);
    let home = s.0.home.clone();
    let query = q.q.clone();
    let rows = tokio::task::spawn_blocking(move || {
        let scan = if query.is_some() { 400 } else { limit * 2 };
        all_sessions(&hs, scan, Some(&home))
            .into_iter()
            .filter(|(s, _)| query.as_deref().is_none_or(|q| matches(s, q)))
            .take(limit)
            .map(|(s, imported)| {
                json!({"reference": s.summary.reference(), "summary": s.summary, "imported": imported})
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(Value::Array(rows)))
}

async fn find_session(
    s: &AppState,
    reference: String,
) -> Result<director_agents::sessions::Session, ApiError> {
    let home = s.0.home.clone();
    tokio::task::spawn_blocking(move || director_agents::sessions::find(&reference, Some(&home)))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::missing)
}

async fn session(State(s): State<AppState>, UrlPath(reference): UrlPath<String>) -> ApiResult {
    let found = find_session(&s, reference).await?;
    let continuation = director_agents::sessions::plan_installed(&found.summary, None);
    Ok(Json(
        json!({"session": found, "continuation": continuation}),
    ))
}

async fn import_session(
    State(s): State<AppState>,
    UrlPath(reference): UrlPath<String>,
) -> ApiResult {
    let found = find_session(&s, reference).await?;
    let path = director_agents::sessions::import(&s.0.home, &found).map_err(ApiError::internal)?;
    Ok(Json(
        json!({"imported": found.summary.reference(), "path": path}),
    ))
}

async fn island(s: &AppState) -> Result<director_core::status::Island, ApiError> {
    let mut rows = Vec::new();
    for p in projects(&s.0.home) {
        let j = s.journal(&p.state_dir).await?;
        rows.push((p.name.clone(), j.recent_tasks(30).await.unwrap_or_default()));
    }
    Ok(director_core::status::island(&rows, chrono::Utc::now()))
}

async fn status(State(s): State<AppState>) -> ApiResult {
    Ok(Json(
        serde_json::to_value(island(&s).await?).map_err(ApiError::internal)?,
    ))
}

#[derive(Deserialize)]
struct StreamQuery {
    project: Option<String>,
    after: Option<i64>,
}

/// `GET /api/v1/stream`: a WebSocket of `{"type":"status",...}` whenever
/// the island changes and, with `project`, `{"type":"event","cursor":N,
/// "event":...}` for every journal event after `after`.
async fn stream(
    State(s): State<AppState>,
    Query(q): Query<StreamQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let journal = match &q.project {
        Some(id) => Some(s.journal(&project(&s, id)?.state_dir).await?),
        None => None,
    };
    let after = q.after.unwrap_or(0);
    Ok(ws
        .protocols([PROTOCOL])
        .on_upgrade(move |socket| pump(socket, s, journal, after)))
}

async fn pump(mut socket: WebSocket, s: AppState, journal: Option<Journal>, mut cursor: i64) {
    let mut tick = tokio::time::interval(Duration::from_millis(400));
    let mut last_status = None;
    let mut n: u64 = 0;
    loop {
        tokio::select! {
            msg = socket.recv() => match msg {
                Some(Ok(WsMessage::Close(_)) | Err(_)) | None => return,
                Some(Ok(_)) => {}
            },
            _ = tick.tick() => {
                if let Some(j) = &journal {
                    let Ok(rows) = j.events_since(cursor, 500).await else { return };
                    for (c, e) in rows {
                        cursor = c;
                        let m = json!({"type": "event", "cursor": c, "event": e});
                        if socket.send(WsMessage::Text(m.to_string().into())).await.is_err() {
                            return;
                        }
                    }
                }
                // The island is cheaper to recompute less often.
                if n % 5 == 0 {
                    if let Ok(i) = island(&s).await {
                        let v = serde_json::to_value(&i).unwrap_or(Value::Null);
                        if last_status.as_ref() != Some(&v) {
                            let m = json!({"type": "status", "status": v});
                            if socket.send(WsMessage::Text(m.to_string().into())).await.is_err() {
                                return;
                            }
                            last_status = Some(v);
                        }
                    }
                }
                n += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_persist_and_compare_in_full() {
        let tmp = tempfile::tempdir().expect("tmp");
        let a = token(tmp.path()).expect("token");
        assert_eq!(a.len(), 64);
        assert_eq!(token(tmp.path()).expect("again"), a);
        assert!(same(a.as_bytes(), a.as_bytes()));
        assert!(!same(a.as_bytes(), &a.as_bytes()[..63]));
        let mut h = HeaderMap::new();
        h.insert(
            header::SEC_WEBSOCKET_PROTOCOL,
            HeaderValue::from_str(&format!("{PROTOCOL}, {TOKEN_PROTOCOL}{a}")).expect("hv"),
        );
        assert_eq!(presented_token(&h).as_deref(), Some(a.as_str()));
    }

    #[tokio::test]
    async fn only_loopback_addresses_are_accepted() {
        let tmp = tempfile::tempdir().expect("tmp");
        let cfg = Config {
            home: tmp.path().into(),
            exe: "director".into(),
            addr: "0.0.0.0:0".parse().expect("addr"),
        };
        assert!(bind(cfg).await.is_err());
    }
}
