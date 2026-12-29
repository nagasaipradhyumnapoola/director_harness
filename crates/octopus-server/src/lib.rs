//! Octopus's local API (spec §81-84, ADR-001): what the desktop app and
//! the status island talk to.
//!
//! - Loopback only. `bind` refuses any other address.
//! - Every route but `/api/v1/health` needs the per-install token from
//!   `<home>/server/token`: `Authorization: Bearer <token>`, or, for the
//!   WebSocket (browsers cannot set headers on one), the subprotocol
//!   `octopus-token.<token>` next to `octopus.v1`.
//! - The `Host` header must name the loopback address and port, so a web
//!   page that rebinds its own domain to 127.0.0.1 is refused.
//! - Events carry a cursor (their insertion order in the append-only
//!   journal); a client resumes a stream by passing its last cursor back.
//! - Nothing proposed by the Advisor runs unless the request confirms it
//!   and echoes the SHA-256 of the exact task text it showed.

mod asleep;
mod automations;
mod bots;
mod browser;
mod channels;
mod chats;
mod choices;
mod closed;
mod cloud;
mod computer;
mod dashboard;
mod dictation;
mod dropped;
mod editor;
mod environment;
mod files;
mod goals;
mod google;
mod groups;
mod handoff;
mod inbox;
mod lanes;
mod live;
mod load;
mod mcp;
mod panes;
mod plugins;
mod preferences;
mod races;
mod review;
mod rsi;
mod runs;
mod said;
mod settle;
mod ssh;
mod terminal;
mod together;
pub mod usage;
mod views;
mod wsl;

pub use cloud::show_page;

use octopus_contracts::managed::Managed;
use octopus_core::support;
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
use octopus_core::Journal;
use octopus_core::advisor::{self, AdvisorBudget, Applied, HandoffKind, Thread};
use octopus_core::home::{Project, projects, record_repo};
use octopus_core::versions;
use octopus_providers::accounts::{Account, Accounts};
use octopus_providers::keys::{self, KeyStore};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower_http::cors::{AllowOrigin, CorsLayer};

/// The WebSocket subprotocol a client must offer.
pub const PROTOCOL: &str = "octopus.v1";
/// Prefix of the subprotocol that carries the token.
pub const TOKEN_PROTOCOL: &str = "octopus-token.";

/// Origins the desktop app runs under (Tauri, and its dev server).
const ORIGINS: &[&str] = &[
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
    "http://localhost:1420",
    "http://127.0.0.1:1420",
];

#[derive(Clone)]
pub struct Config {
    /// Octopus's home (`~/.octopus`).
    pub home: PathBuf,
    /// The `octopus` executable, for starting runs.
    pub exe: PathBuf,
    pub addr: SocketAddr,
    /// Where API keys go; the OS keychain when `None`. Tests pass memory.
    pub keys: Option<Arc<dyn KeyStore>>,
}

#[derive(Clone)]
pub struct AppState(Arc<Inner>);

struct Inner {
    home: PathBuf,
    exe: PathBuf,
    token: String,
    hosts: Vec<String>,
    keys: Arc<dyn KeyStore>,
    journals: tokio::sync::Mutex<HashMap<PathBuf, Journal>>,
    /// Held across a read-modify-write of accounts.toml.
    accounts: tokio::sync::Mutex<()>,
    /// Runs this server started, by id, for listing and cancelling.
    runs: std::sync::Mutex<HashMap<String, RunEntry>>,
    /// The id of each run as it ends.
    ended: tokio::sync::broadcast::Sender<String>,
    together: together::Together,
    /// What the app is to tell the user, as messages of its stream.
    notices: tokio::sync::broadcast::Sender<Value>,
    /// What `octopus notify` said, the newest last.
    said: std::sync::Mutex<Vec<octopus_core::inbox::Entry>>,
    goals: goals::Goals,
    /// How the landing of each workspace goes, by project and name.
    landings: std::sync::Mutex<std::collections::BTreeMap<(String, String), lanes::Step>>,
    /// Names of workspaces that are being made, by project.
    names: std::sync::Mutex<std::collections::HashSet<(String, String)>>,
    /// When the work of a workspace's machine was last brought here.
    brought: std::sync::Mutex<std::collections::HashMap<(String, String), std::time::Instant>>,
    /// Held while a project's `races.json` is changed.
    races: std::sync::Mutex<()>,
    /// How much the inbox holds.
    inbox: tokio::sync::watch::Sender<Value>,
    /// How each bot's services go.
    lines: std::sync::Mutex<
        HashMap<(String, String, octopus_core::bots::Service), channels::Listening>,
    >,
    /// Held while what they read, or which calls came in, is written.
    lines_file: std::sync::Mutex<()>,
    /// Held while a command changes the hosts or machines files.
    machines: Arc<tokio::sync::Mutex<()>>,
    /// The last automatic push of each project, by project id.
    auto: std::sync::Mutex<HashMap<String, cloud::AutoPush>>,
    terminals: octopus_terminal::Terminals,
    /// What was last seen of the machines terminals are on.
    loads: std::sync::Mutex<load::Loads>,
    /// How its agents were started, to wake them.
    asleep: std::sync::Mutex<asleep::Asleep>,
    /// Held while the file of [`settle`] is changed.
    settling: std::sync::Mutex<()>,
    chats: chats::Chats,
    /// Sign-ins to MCP servers that wait for the user, by server.
    signing: std::sync::Mutex<HashMap<String, mcp::Signing>>,
    /// Why the last sign-in at Google did not work.
    google: std::sync::Mutex<Option<String>>,
    /// An automation was saved, which may wait for Google.
    watching: tokio::sync::Notify,
    /// Why what dictation needs could not be fetched.
    dictation: std::sync::Mutex<Option<String>>,
    /// The key in the address of each plugin's pages.
    plugins: std::sync::Mutex<HashMap<String, String>>,
    browsers: octopus_browser::desk::Desk,
    computer: computer::Computer,
    /// Held while the list of MCP servers is changed.
    servers: std::sync::Mutex<()>,
    live: live::Standing,
    ssh: Arc<ssh::Ssh>,
}

/// Finished runs a server keeps listing: one that runs for weeks as a
/// service would otherwise keep them all.
const KEPT_RUNS: usize = 200;

fn forget_old_runs(runs: &mut HashMap<String, RunEntry>) {
    let mut done: Vec<(chrono::DateTime<chrono::Utc>, String)> = runs
        .iter()
        .filter(|(_, e)| e.info.status != "running")
        .map(|(id, e)| (e.info.started_at, id.clone()))
        .collect();
    if done.len() <= KEPT_RUNS {
        return;
    }
    done.sort();
    for (_, id) in &done[..done.len() - KEPT_RUNS] {
        runs.remove(id);
    }
}

/// An `octopus run` started through the API.
#[derive(Debug, Clone, Serialize)]
struct RunInfo {
    id: String,
    project: String,
    task: String,
    pid: u32,
    log: PathBuf,
    what: runs::What,
    /// The workspace it works in; without one, the project itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    place: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<String>,
    started_at: chrono::DateTime<chrono::Utc>,
    /// `running`, `exited` or `cancelled`.
    status: &'static str,
    exit_code: Option<i32>,
    /// How the task ended, such as `VERIFIED`: an exit code only tells
    /// whether everything was proven.
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ended_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// What a program is started for, and who does it.
#[derive(Debug, Clone)]
struct Doing {
    what: runs::What,
    model: Option<String>,
    agent: Option<String>,
}

struct RunEntry {
    info: RunInfo,
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
}

impl AppState {
    async fn journal(&self, state_dir: &Path) -> Result<Journal, ApiError> {
        let mut map = self.0.journals.lock().await;
        if let Some(j) = map.get(state_dir) {
            return Ok(j.clone());
        }
        let j = Journal::open(&octopus_contracts::before::journal(state_dir))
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
    let ssh = Arc::new(ssh::Ssh::new()?);
    let browsers = browser::desk(&cfg.home, &cfg.exe, ssh.clone());
    let computer = computer::Computer::new(&cfg.home);
    let state = AppState(Arc::new(Inner {
        home: cfg.home,
        exe: cfg.exe,
        token,
        hosts,
        keys: cfg.keys.unwrap_or_else(|| Arc::from(keys::default_store())),
        journals: tokio::sync::Mutex::default(),
        accounts: tokio::sync::Mutex::default(),
        runs: std::sync::Mutex::default(),
        ended: tokio::sync::broadcast::channel(64).0,
        together: together::Together::default(),
        notices: tokio::sync::broadcast::channel(64).0,
        said: std::sync::Mutex::default(),
        goals: std::sync::Mutex::default(),
        landings: std::sync::Mutex::default(),
        names: std::sync::Mutex::default(),
        brought: std::sync::Mutex::default(),
        races: std::sync::Mutex::default(),
        inbox: tokio::sync::watch::channel(Value::Null).0,
        lines: std::sync::Mutex::default(),
        lines_file: std::sync::Mutex::default(),
        machines: Arc::default(),
        auto: std::sync::Mutex::default(),
        terminals: octopus_terminal::Terminals::default(),
        loads: std::sync::Mutex::default(),
        asleep: std::sync::Mutex::default(),
        settling: std::sync::Mutex::default(),
        chats: chats::Chats::default(),
        signing: std::sync::Mutex::default(),
        google: std::sync::Mutex::default(),
        watching: tokio::sync::Notify::new(),
        dictation: std::sync::Mutex::default(),
        plugins: std::sync::Mutex::default(),
        browsers,
        computer,
        servers: std::sync::Mutex::default(),
        live: live::Standing::default(),
        ssh,
    }));
    asleep::restore(&state);
    chats::restore(&state);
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
    let home = state.0.home.clone();
    support::log(&home, concat!("started ", env!("CARGO_PKG_VERSION")));
    let info = server_dir(&state.0.home).join("server.json");
    std::fs::write(
        &info,
        serde_json::to_vec_pretty(&json!({
            "port": addr.port(),
            "pid": std::process::id(),
            "exe": std::env::current_exe().ok(),
            "started_at": chrono::Utc::now(),
        }))?,
    )?;
    let auto = tokio::spawn(cloud::auto_sync(state.clone()));
    let scheduled = tokio::spawn(automations::run_due(state.clone()));
    let kept = tokio::spawn(goals::work(state.clone()));
    let watched = tokio::spawn(google::work(state.clone()));
    let ends = tokio::spawn(cloud::end_machines(state.clone()));
    let bots = tokio::spawn(bots::work(state.clone()));
    let lines = tokio::spawn(channels::listen(state.clone()));
    let calls = tokio::spawn(channels::fetch_calls(state.clone()));
    let news = tokio::spawn(inbox::tell(state.clone()));
    let rest = tokio::spawn(asleep::work(state.clone()));
    let settles = tokio::spawn(settle::work(state.clone()));
    let pages = tokio::spawn(browser::tell(state.clone()));
    let apps = tokio::spawn(computer::rest(state.clone()));
    let phones = tokio::spawn(live::keep(state.clone()));
    let added = tokio::spawn(plugins::work_on(state.clone()));
    let terminals = state.0.terminals.clone();
    let ending = state.clone();
    let shutdown = async move {
        shutdown.await;
        // They are asleep when Octopus is back.
        let _ = asleep::keep(&ending);
        chats::end_all(&ending).await;
        ending.0.browsers.end().await;
        ssh::end(&ending).await;
        // An open terminal is an open connection, which is waited for.
        ending.0.terminals.close_all();
    };
    let r = axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown)
        .await;
    auto.abort();
    apps.abort();
    phones.abort();
    added.abort();
    kept.abort();
    settles.abort();
    scheduled.abort();
    watched.abort();
    ends.abort();
    bots.abort();
    lines.abort();
    calls.abort();
    news.abort();
    rest.abort();
    pages.abort();
    terminals.close_all();
    support::log(
        &home,
        &r.as_ref()
            .map_or_else(|e| format!("stopped: {e}"), |()| "stopped".to_owned()),
    );
    // Another server for this home may have written it since.
    let mine = std::fs::read(&info)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_some_and(|v| v["pid"] == std::process::id());
    if mine {
        let _ = std::fs::remove_file(info);
    }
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
    /// The administrator's policy says no.
    fn refused(m: impl Into<String>) -> Self {
        Self(StatusCode::FORBIDDEN, m.into())
    }
}

/// What an answer refused, for the log.
#[derive(Clone)]
struct Said(String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut r = (self.0, Json(json!({"error": self.1}))).into_response();
        r.extensions_mut().insert(Said(self.1));
        r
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
        .route("/projects/{id}/runs/{run}/cancel", post(cancel_run))
        .route(
            "/projects/{id}/versions",
            get(list_versions).post(checkpoint_version),
        )
        .route("/projects/{id}/versions/{version}", get(show_version))
        .route(
            "/projects/{id}/versions/{version}/restore",
            post(restore_version),
        )
        .route("/projects/{id}/advisor/threads", get(threads))
        .route("/projects/{id}/advisor/threads/{thread}", get(thread))
        .route("/projects/{id}/advisor/ask", post(ask))
        .route(
            "/projects/{id}/advisor/threads/{thread}/handoffs/{n}/apply",
            post(apply_handoff),
        )
        .route("/projects/{id}/orchestrator", get(orchestrator))
        .route(
            "/projects/{id}/orchestrator/control",
            post(orchestrator_control),
        )
        .route("/projects/{id}/orchestrator/say", post(orchestrator_say))
        .route("/projects/{id}/orchestrator/checks", get(found_checks))
        .route(
            "/projects/{id}/orchestrator/items/{item}",
            get(orchestrator_look),
        )
        .route(
            "/projects/{id}/orchestrator/items/{item}/retry",
            post(orchestrator_retry),
        )
        .route(
            "/projects/{id}/orchestrator/items/{item}/{action}",
            post(orchestrator_item),
        )
        .route("/providers", get(providers))
        .route("/providers/connect", post(connect_provider))
        .route("/agents", get(agents))
        .route("/sessions", get(sessions))
        .route("/sessions/{reference}", get(session))
        .route("/sessions/{reference}/import", post(import_session))
        .route("/stream", get(stream))
        .merge(automations::routes())
        .merge(bots::routes())
        .merge(browser::routes())
        .merge(computer::routes())
        .merge(channels::routes())
        .merge(choices::routes())
        .merge(inbox::routes())
        .merge(lanes::routes())
        .merge(live::routes())
        .merge(ssh::routes())
        .merge(mcp::routes())
        .merge(google::routes())
        .merge(panes::routes())
        .merge(plugins::routes())
        .merge(preferences::routes())
        .merge(races::routes())
        .merge(handoff::routes())
        .merge(cloud::routes())
        .merge(dashboard::routes())
        .merge(dictation::routes())
        .merge(dropped::routes())
        .merge(editor::routes())
        .merge(environment::routes())
        .merge(files::routes())
        .merge(groups::routes())
        .merge(review::routes())
        .merge(rsi::routes())
        .merge(goals::routes())
        .merge(runs::routes())
        .merge(said::routes())
        .merge(wsl::routes())
        .merge(asleep::routes())
        .merge(settle::routes())
        .merge(chats::routes())
        .merge(views::routes())
        .merge(closed::routes())
        .merge(terminal::routes())
        .merge(usage::routes())
        .layer(middleware::from_fn_with_state(state.clone(), log_refusals))
        .route("/managed", get(managed_policy))
        .route("/support", get(support_report))
        .layer(middleware::from_fn_with_state(state.clone(), require_token));
    Router::new()
        .route("/api/v1/health", get(health))
        .nest(
            "/api/v1",
            api.merge(channels::open_routes())
                .merge(plugins::open_routes())
                .merge(views::open_routes()),
        )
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
            "the Host header must be the loopback address Octopus listens on".into(),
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
            "missing or wrong token (see <octopus home>/server/token)".into(),
        )
        .into_response()
    }
}

/// Answers nothing while the administrator's policy is broken, and keeps a
/// line of whatever was refused. The route is logged as it is declared, so
/// that no name or path in an address gets there.
async fn log_refusals(State(s): State<AppState>, req: Request, next: Next) -> Response {
    let what = format!(
        "{} {}",
        req.method(),
        req.extensions()
            .get::<axum::extract::MatchedPath>()
            .map_or("?", |p| p.as_str())
    );
    let r = match Managed::now() {
        Ok(_) => next.run(req).await,
        Err(e) => ApiError::refused(e).into_response(),
    };
    if r.status().is_client_error() || r.status().is_server_error() {
        let why = r.extensions().get::<Said>().map_or("", |s| s.0.as_str());
        let line = format!("{what} {}: {why}", r.status().as_u16());
        let home = s.0.home.clone();
        // Not waited for: the answer does not depend on it.
        tokio::task::spawn_blocking(move || support::log(&home, &line));
    }
    r
}

async fn managed_policy() -> Json<Value> {
    Json(match Managed::now() {
        Ok(m) => json!({"active": !m.is_empty(), "policy": m}),
        Err(e) => json!({"active": true, "policy": Managed::default(), "broken": e}),
    })
}

/// A report about this install, for the user to read and send.
async fn support_report(State(s): State<AppState>) -> ApiResult {
    let running = s.0.terminals.list().iter().filter(|t| t.running).count();
    let home = s.0.home.clone();
    let text = tokio::task::spawn_blocking(move || {
        let mut facts = support_facts();
        facts.push(("Terminals running".into(), running.to_string()));
        support::report(&home, env!("CARGO_PKG_VERSION"), &facts)
    })
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(json!({"text": text})))
}

/// Which of the programs Octopus works with are here.
pub fn support_facts() -> Vec<(String, String)> {
    let agents: Vec<&str> = octopus_agents::detect_all()
        .iter()
        .filter(|d| d.path.is_some())
        .map(|d| d.id)
        .collect();
    let list = |l: Vec<&str>| {
        if l.is_empty() {
            "none".to_owned()
        } else {
            l.join(", ")
        }
    };
    let tools = ["git", "gh", "glab", "docker", "node", "ssh"]
        .into_iter()
        .filter(|t| octopus_agents::which(t).is_some())
        .collect();
    vec![
        ("Agents here".into(), list(agents)),
        ("Programs here".into(), list(tools)),
    ]
}

#[derive(Deserialize)]
struct Challenge {
    /// 64 hex digits a client chose at random.
    nonce: Option<String>,
}

/// With a nonce, proves that this server holds the install's token: only a
/// holder can answer, and an answer is good for that nonce only.
async fn health(State(s): State<AppState>, Query(c): Query<Challenge>) -> Json<Value> {
    let mut v = json!({"ok": true, "version": env!("CARGO_PKG_VERSION")});
    if let Some(n) = c.nonce.filter(|n| is_nonce(n)) {
        v["proof"] = json!(proof(&s.0.token, &n));
    }
    Json(v)
}

fn is_nonce(n: &str) -> bool {
    n.len() == 64 && n.bytes().all(|b| b.is_ascii_hexdigit())
}

fn proof(token: &str, nonce: &str) -> String {
    octopus_tools::hmac_sha256_hex(
        token.trim().as_bytes(),
        format!("octopus-server:{nonce}").as_bytes(),
    )
}

/// The port of a server already serving `home`, as its `server.json` says,
/// when it proves it holds this home's token for a nonce chosen now. A
/// record left by one that ended, or a port something else took since,
/// does not count, also when that one saw an earlier answer. The token is
/// never sent to find out.
pub async fn running(home: &Path) -> Option<u16> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let info: Value =
        serde_json::from_slice(&std::fs::read(server_dir(home).join("server.json")).ok()?).ok()?;
    let port = u16::try_from(info["port"].as_u64()?).ok()?;
    let token = std::fs::read_to_string(server_dir(home).join("token")).ok()?;
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).ok()?;
    let nonce: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let want = proof(&token, &nonce);
    let ask = async {
        let mut c = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .ok()?;
        let get = format!(
            "GET /api/v1/health?nonce={nonce} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        );
        c.write_all(get.as_bytes()).await.ok()?;
        let mut got = Vec::new();
        c.take(64 * 1024).read_to_end(&mut got).await.ok()?;
        let text = String::from_utf8_lossy(&got);
        let body: Value = serde_json::from_str(text.split_once("\r\n\r\n")?.1).ok()?;
        Some(
            body["proof"]
                .as_str()
                .is_some_and(|p| octopus_tools::same_secret(p, &want)),
        )
    };
    match tokio::time::timeout(std::time::Duration::from_secs(2), ask).await {
        Ok(Some(true)) => Some(port),
        _ => None,
    }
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
        runs::families(&s.0.home)
            .iter()
            .map(|(p, _)| project_json(p))
            .collect(),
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
    let dir = octopus_core::home::project_state_dir(&s.0.home, &repo);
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

fn task_rows(rows: Vec<octopus_core::status::TaskRow>) -> Value {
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
    let n = q.limit.unwrap_or(50).min(500);
    let j = s.journal(&p.state_dir).await?;
    let mut rows = j.recent_tasks(n).await.map_err(ApiError::internal)?;
    // With those of its workspaces.
    let own = runs::families(&s.0.home)
        .into_iter()
        .find(|(of, _)| of.id() == id)
        .map(|(_, own)| own)
        .unwrap_or_default();
    for w in own {
        if let Ok(j) = s.journal(&w.state_dir).await {
            rows.extend(j.recent_tasks(n).await.unwrap_or_default());
        }
    }
    rows.sort_by(|a, b| b.3.cmp(&a.3));
    rows.truncate(n as usize);
    Ok(Json(task_rows(rows)))
}

#[derive(Deserialize)]
struct VersionsQuery {
    limit: Option<usize>,
    #[serde(default)]
    all: bool,
}

/// The Time Machine of a project (spec §64), newest first.
async fn list_versions(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<VersionsQuery>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let Some(vcs) = versions::open(&p.state_dir).map_err(ApiError::internal)? else {
        return Ok(Json(json!({"initialized": false, "versions": []})));
    };
    let j = s.journal(&p.state_dir).await?;
    let rows = versions::timeline(&vcs, Some(&j), q.limit.unwrap_or(50).min(500), q.all)
        .await
        .map_err(ApiError::internal)?;
    let refs = vcs.refs().map_err(ApiError::internal)?;
    let changes = tokio::task::spawn_blocking({
        let vcs = vcs.clone();
        let repo = p.repo.clone();
        move || {
            octopus_tools::Workspace::new(&repo)
                .map_err(|e| e.to_string())
                .and_then(|ws| vcs.status(&ws).map_err(|e| e.to_string()))
        }
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::internal)?;
    Ok(Json(json!({
        "initialized": true,
        "branch": refs.branch(),
        "unsaved": changes,
        "merging": vcs.merge_state().map_err(ApiError::internal)?,
        "versions": rows,
    })))
}

#[derive(Deserialize)]
struct NewCheckpoint {
    #[serde(default)]
    message: String,
}

/// Records the project now (starting its history if it has none).
async fn checkpoint_version(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<NewCheckpoint>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let existing = versions::open(&p.state_dir).map_err(ApiError::internal)?;
    let vcs = match existing {
        Some(v) => v,
        None => {
            octopus_vcs::Vcs::init(&versions::vcs_dir(&p.state_dir)).map_err(ApiError::internal)?
        }
    };
    let first = vcs.head().map_err(ApiError::internal)?.is_none();
    let message = if b.message.trim().is_empty() {
        "Checkpoint".to_owned()
    } else {
        b.message.trim().chars().take(200).collect()
    };
    let mut o = versions::Options::new(octopus_vcs::CheckpointKind::User, message);
    o.allow_empty = first;
    let r = versions::checkpoint(&vcs, &p.repo, &p.state_dir, o)
        .await
        .map_err(|e| match e {
            versions::VersionsError::Vcs(octopus_vcs::VcsError::MergeInProgress) => {
                ApiError(StatusCode::CONFLICT, e.to_string())
            }
            e => ApiError::internal(e),
        })?;
    Ok(Json(
        json!({"version": r.id, "created": r.created, "changes": r.changes}),
    ))
}

async fn show_version(
    State(s): State<AppState>,
    UrlPath((id, version)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let vcs = versions::open(&p.state_dir)
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::missing("no version history"))?;
    let vid = vcs
        .resolve(&version)
        .map_err(|e| ApiError::missing(e.to_string()))?;
    let v = vcs.version(&vid).map_err(ApiError::internal)?;
    let j = s.journal(&p.state_dir).await?;
    let b = versions::binding(&j, &vcs, &vid, &v)
        .await
        .map_err(ApiError::internal)?;
    let files: Vec<String> = vcs
        .files(&vid)
        .map_err(ApiError::internal)?
        .into_keys()
        .collect();
    Ok(Json(
        json!({"id": vid, "version": v, "verification": b, "files": files}),
    ))
}

#[derive(Deserialize)]
struct RestoreBody {
    #[serde(default)]
    paths: Vec<String>,
}

/// Restores a version's files (all, or some). Refused while a run is
/// working on the project, which would race the restore.
async fn restore_version(
    State(s): State<AppState>,
    UrlPath((id, version)): UrlPath<(String, String)>,
    Json(b): Json<RestoreBody>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let busy =
        s.0.runs
            .lock()
            .map_err(ApiError::internal)?
            .values()
            .any(|r| r.info.project == id && r.info.place.is_none() && r.info.status == "running");
    if busy {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "a run is working on this project; wait for it or stop it first".into(),
        ));
    }
    let vcs = versions::open(&p.state_dir)
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::missing("no version history"))?;
    let (tree, _) = versions::state_tree(&vcs, &p.state_dir)
        .await
        .map_err(ApiError::internal)?;
    let repo = p.repo.clone();
    let out = tokio::task::spawn_blocking(move || {
        let ws = octopus_tools::Workspace::new(&repo).map_err(ApiError::internal)?;
        vcs.restore(&ws, &version, &b.paths, Some(tree))
            .map_err(|e| match e {
                octopus_vcs::VcsError::Unknown(_) | octopus_vcs::VcsError::Ambiguous(_) => {
                    ApiError::missing(e.to_string())
                }
                octopus_vcs::VcsError::MergeInProgress => {
                    ApiError(StatusCode::CONFLICT, e.to_string())
                }
                e => ApiError::internal(e),
            })
    })
    .await
    .map_err(ApiError::internal)??;
    let (recovery, published) = out;
    Ok(Json(json!({
        "recovery": recovery,
        "version": published.id,
        "changes": published.changes,
    })))
}

async fn task(
    State(s): State<AppState>,
    UrlPath((id, task)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let tid: octopus_contracts::TaskId = task.parse().map_err(|_| ApiError::bad("bad task id"))?;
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

/// Starts `octopus run` in `repo` as a child process, its output in
/// `<state>/runs/<id>.log`, and tracks it until it exits.
/// Keeps a console program from opening a window when the desktop app, which
/// has no console, starts it.
fn hide_window(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    #[cfg(not(windows))]
    let _ = cmd;
}

/// A longer task goes to the run in a file: a whole command line on Windows
/// is at most 32,767 characters.
const MAX_TASK_ARG: usize = 8_000;

async fn spawn_run(
    s: &AppState,
    repo: &Path,
    state_dir: &Path,
    task: &str,
    model: Option<&str>,
    agent: Option<&str>,
    checks: &[String],
) -> Result<RunInfo, ApiError> {
    let opts = RunOpts::default();
    spawn_run_with(s, repo, state_dir, task, model, agent, checks, &opts).await
}

/// What a run may be told beyond its task.
#[derive(Debug, Clone, Default)]
struct RunOpts {
    /// It looks and answers; nothing is changed.
    read_only: bool,
    /// The agent's session to go on with.
    session: Option<String>,
    max_minutes: Option<u32>,
    max_cost_usd: Option<f64>,
    /// How it is listed, when not by its task.
    label: Option<String>,
    /// It does a bot's request.
    bot: bool,
    /// For an agent: the model it is told to use, and what it may do. What
    /// the user chose for the agent, without them.
    agent_model: Option<String>,
    effort: Option<String>,
    mode: Option<octopus_agents::settings::Mode>,
}

#[allow(clippy::too_many_arguments)]
async fn spawn_run_with(
    s: &AppState,
    repo: &Path,
    state_dir: &Path,
    task: &str,
    model: Option<&str>,
    agent: Option<&str>,
    checks: &[String],
    opts: &RunOpts,
) -> Result<RunInfo, ApiError> {
    if task.trim().is_empty() {
        return Err(ApiError::bad("the task is empty"));
    }
    let mut args = vec![
        "run".to_owned(),
        "--repo".to_owned(),
        repo.display().to_string(),
        "--json".to_owned(),
    ];
    if task.len() <= MAX_TASK_ARG {
        args.push(format!("--task={task}"));
    } else {
        // Kept with the run's log: it is what the run was asked to do.
        let dir = state_dir.join("runs");
        std::fs::create_dir_all(&dir).map_err(ApiError::internal)?;
        let file = dir.join(format!(
            "{}.task.md",
            &octopus_tools::sha256_hex(task)[..16]
        ));
        std::fs::write(&file, task).map_err(ApiError::internal)?;
        args.push(format!("--task-file={}", file.display()));
    }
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
    if opts.read_only {
        args.push("--read-only".into());
    }
    if let Some(id) = &opts.session {
        args.push(format!("--agent-session={id}"));
    }
    if let Some(e) = &opts.effort {
        args.push(format!("--agent-effort={e}"));
    }
    if let Some(m) = &opts.agent_model {
        octopus_agents::choices::check_model(m).map_err(ApiError::bad)?;
        args.push(format!("--agent-model={m}"));
    }
    if let Some(m) = opts.mode.filter(|_| !opts.read_only) {
        let full = m == octopus_agents::settings::Mode::Full;
        let word = if full { "full" } else { "edits" };
        args.push(format!("--agent-permissions={word}"));
    }
    if let Some(m) = opts.max_minutes {
        args.push(format!("--max-minutes={m}"));
    }
    if let Some(c) = opts.max_cost_usd {
        args.push(format!("--max-cost-usd={c}"));
    }
    spawn_octopus(
        s,
        repo,
        state_dir,
        args,
        &opts
            .label
            .clone()
            .unwrap_or_else(|| task.chars().take(200).collect()),
        Doing {
            what: if opts.bot {
                runs::What::Bot
            } else {
                runs::What::Task
            },
            model: model.map(str::to_owned),
            agent: agent.map(str::to_owned),
        },
    )
    .await
}

/// Starts `octopus` with these arguments for a project, logged and listed
/// with the runs under `label`.
async fn spawn_octopus(
    s: &AppState,
    repo: &Path,
    state_dir: &Path,
    args: Vec<String>,
    label: &str,
    by: Doing,
) -> Result<RunInfo, ApiError> {
    let logs = state_dir.join("runs");
    std::fs::create_dir_all(&logs).map_err(ApiError::internal)?;
    let started_at = chrono::Utc::now();
    let mut nonce = [0u8; 3];
    getrandom::fill(&mut nonce).map_err(|e| ApiError::internal(e.to_string()))?;
    let id = format!("{}-{}", started_at.format("%Y%m%d-%H%M%S-%3f"), hex(&nonce));
    let log = logs.join(format!("{id}.log"));
    let out = std::fs::File::create(&log).map_err(ApiError::internal)?;
    let is_task = matches!(by.what, runs::What::Task | runs::What::Bot);
    let (cancel, cancelled) = tokio::sync::oneshot::channel::<()>();
    // Tasks share a process. What leads others has one of its own.
    let (pid, over) = if is_task {
        together(s, &id, &args, &log, cancelled)
    } else {
        apart(s, repo, &args, out, cancelled)
    }
    .map_err(|e| ApiError::internal(format!("starting {}: {e}", s.0.exe.display())))?;
    let (project, place) = match runs::owner(&s.0.home, repo) {
        Some((p, name)) => (p.id(), Some(name)),
        None => {
            let own = state_dir.file_name();
            let own = own.map(|n| n.to_string_lossy().into_owned());
            (own.unwrap_or_default(), None)
        }
    };
    let info = RunInfo {
        id: id.clone(),
        project,
        place,
        what: by.what,
        model: by.model,
        agent: by.agent,
        task: label.to_owned(),
        pid,
        log,
        started_at,
        status: "running",
        exit_code: None,
        end: None,
        ended_at: None,
    };
    if let Ok(mut runs) = s.0.runs.lock() {
        runs.insert(
            id.clone(),
            RunEntry {
                info: info.clone(),
                cancel: Some(cancel),
            },
        );
    }
    let state = s.clone();
    let log = info.log.clone();
    tokio::spawn(async move {
        let (status, code) = over.await;
        let end = (is_task && status == "exited")
            .then(|| run_end(&log, None).state)
            .filter(|s| !s.is_empty());
        if let Ok(mut runs) = state.0.runs.lock()
            && let Some(e) = runs.get_mut(&id)
        {
            e.info.status = status;
            e.info.exit_code = code;
            e.info.end = end;
            e.info.ended_at = Some(chrono::Utc::now());
            e.cancel = None;
            forget_old_runs(&mut runs);
        }
        // Nobody waiting is fine.
        let _ = state.0.ended.send(id);
    });
    Ok(info)
}

/// How a run ended: its status, and its exit code if it has one.
type Over = std::pin::Pin<Box<dyn Future<Output = (&'static str, Option<i32>)> + Send>>;
type Cancelled = tokio::sync::oneshot::Receiver<()>;

/// A run in a process of its own, which is killed when it is cancelled.
fn apart(
    s: &AppState,
    repo: &Path,
    args: &[String],
    log: std::fs::File,
    cancelled: Cancelled,
) -> std::io::Result<(u32, Over)> {
    let mut cmd = tokio::process::Command::new(&s.0.exe);
    hide_window(&mut cmd);
    let mut child = cmd
        .args(args)
        .envs(octopus_tools::SPARING)
        .env("OCTOPUS_HOME", &s.0.home)
        .current_dir(repo)
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()?;
    let pid = child.id().unwrap_or(0);
    let over = async move {
        tokio::select! {
            r = child.wait() => ("exited", r.ok().and_then(|e| e.code())),
            Ok(()) = cancelled => {
                let _ = child.kill().await;
                ("cancelled", None)
            }
        }
    };
    Ok((pid, Box::pin(over)))
}

/// A run beside the others.
fn together(
    s: &AppState,
    id: &str,
    args: &[String],
    log: &Path,
    cancelled: Cancelled,
) -> std::io::Result<(u32, Over)> {
    let together::Started { pid, mut ended } = together::start(s, id, args, log)?;
    let (s, id, log) = (s.clone(), id.to_owned(), log.to_owned());
    let over = async move {
        tokio::select! {
            r = &mut ended => {
                if r.is_err() {
                    // Its process is gone, and took it along.
                    octopus_core::say::Log::to(&log).line(format_args!(
                        "error: the program that did this run ended before it was done"
                    ));
                }
                ("exited", r.ok().flatten())
            }
            Ok(()) = cancelled => {
                s.0.together.stop(&id);
                // It stops where it waits next, which is soon.
                let _ = tokio::time::timeout(Duration::from_secs(10), ended).await;
                ("cancelled", None)
            }
        }
    };
    Ok((pid, Box::pin(over)))
}

/// Stops a run this server started, if it still runs.
fn stop_run(s: &AppState, id: &str) {
    if let Ok(mut runs) = s.0.runs.lock()
        && let Some(tx) = runs.get_mut(id).and_then(|e| e.cancel.take())
    {
        let _ = tx.send(());
    }
}

fn run_live(s: &AppState, id: &str) -> bool {
    s.0.runs
        .lock()
        .is_ok_and(|r| r.get(id).is_some_and(|e| e.info.status == "running"))
}

/// Waits until a run is over; `None` when it is not known any more.
async fn wait_run(s: &AppState, id: &str) -> Option<RunInfo> {
    // Listening before looking, so an end in between is not missed.
    let mut ended = s.0.ended.subscribe();
    while run_live(s, id) {
        // Whichever run it was, or messages were lost: look again.
        let _ = tokio::time::timeout(Duration::from_secs(30), ended.recv()).await;
    }
    s.0.runs.lock().ok()?.get(id).map(|e| e.info.clone())
}

/// What a run came to, from the last line of its log.
#[derive(Debug, Default)]
struct EndOfRun {
    ok: bool,
    verified: bool,
    state: String,
    task_id: Option<String>,
    session: Option<String>,
    /// The agent's last words, or why it failed.
    text: String,
}

fn run_end(log: &Path, info: Option<&RunInfo>) -> EndOfRun {
    let text = std::fs::read(log)
        .map(|b| String::from_utf8_lossy(&b[b.len().saturating_sub(2 << 20)..]).into_owned())
        .unwrap_or_default();
    let result = text.lines().rev().find_map(|l| {
        serde_json::from_str::<Value>(l)
            .ok()
            .filter(|v| v["type"] == "result")
    });
    let cancelled = info.is_some_and(|i| i.status == "cancelled");
    let Some(v) = result.filter(|_| !cancelled) else {
        let last: Vec<&str> = text
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.starts_with('{'))
            .collect();
        return EndOfRun {
            state: if cancelled { "CANCELLED" } else { "FAILED" }.into(),
            text: if cancelled {
                "It was stopped.".into()
            } else if last.is_empty() {
                "It ended without a result.".into()
            } else {
                last[last.len().saturating_sub(8)..].join("\n")
            },
            ..EndOfRun::default()
        };
    };
    let r = &v["result"];
    let state = r["state"].as_str().unwrap_or_default().to_owned();
    let words = |k: &str| r[k].as_str().map(str::to_owned);
    EndOfRun {
        ok: matches!(state.as_str(), "VERIFIED" | "COMPLETED_WITH_LIMITATIONS"),
        verified: state == "VERIFIED",
        task_id: words("task_id"),
        session: words("agent_session"),
        text: words("blocker")
            .or_else(|| words("summary"))
            .unwrap_or_default(),
        state,
    }
}

async fn list_runs(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    project(&s, &id)?;
    let mut list: Vec<RunInfo> =
        s.0.runs
            .lock()
            .map_err(ApiError::internal)?
            .values()
            .filter(|e| e.info.project == id)
            .map(|e| e.info.clone())
            .collect();
    list.sort_by_key(|r| std::cmp::Reverse(r.started_at));
    Ok(Json(
        serde_json::to_value(list).map_err(ApiError::internal)?,
    ))
}

/// The project's orchestration board, if it has one; opening creates it,
/// so reads of a project that never used the Orchestrator create nothing.
async fn board_of(
    p: &Project,
    create: bool,
) -> Result<Option<octopus_orchestrator::Board>, ApiError> {
    let exists = octopus_orchestrator::dir(&p.state_dir)
        .join("board.db")
        .exists();
    if !exists && !create {
        return Ok(None);
    }
    octopus_orchestrator::Board::open(&p.state_dir)
        .await
        .map(Some)
        .map_err(ApiError::internal)
}

/// The Orchestrator's board: settings, work items, workers, recent events
/// and messages (spec §50, the Orchestrator panel).
async fn orchestrator(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let Some(b) = board_of(&p, false).await? else {
        return Ok(Json(json!({
            "settings": octopus_orchestrator::Settings::default(),
            "goal": null, "goal_at": null, "finished": null, "run": null,
                "items": [], "workers": [], "events": [], "messages": [], "now": {}
        })));
    };
    let e = ApiError::internal;
    let workers = b.workers().await.map_err(e)?;
    Ok(Json(json!({
        "settings": b.settings().await.map_err(e)?,
        "goal": b.goal().await.map_err(e)?,
        "goal_at": b.goal_at().await.map_err(e)?,
        "finished": b.finished().await.map_err(e)?,
        "run": runs::orchestrating(&s, &id),
        "items": b.items().await.map_err(e)?,
        "now": octopus_orchestrator::look::now(&workers, &p.state_dir).await,
        "workers": workers,
        "events": b.recent_events(100).await.map_err(e)?,
        "messages": b.messages(100).await.map_err(e)?,
    })))
}

#[derive(Deserialize)]
struct OrchestratorControl {
    action: String,
}

/// Turn the Orchestrator on or off, or pause and resume it. Its models,
/// limits and the commands it may run are set with `octopus orchestrate`.
async fn orchestrator_control(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<OrchestratorControl>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let b = board_of(&p, true)
        .await?
        .ok_or_else(|| ApiError::internal("no board"))?;
    let mut st = b.settings().await.map_err(ApiError::internal)?;
    match body.action.as_str() {
        "enable" => st.enabled = true,
        "disable" => st.enabled = false,
        "pause" => st.paused = true,
        "resume" => st.paused = false,
        other => return Err(ApiError::bad(format!("unknown action `{other}`"))),
    }
    b.save_settings(&st).await.map_err(ApiError::internal)?;
    b.event(
        "user_intervention",
        None,
        json!({"action": body.action, "via": "app"}),
    )
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(json!({"settings": st})))
}

#[derive(Deserialize)]
struct OrchestratorSay {
    message: String,
}

async fn orchestrator_say(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<OrchestratorSay>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let m = body.message.trim();
    if m.is_empty() || m.len() > 8000 {
        return Err(ApiError::bad("a message is 1 to 8000 characters"));
    }
    let b = board_of(&p, true)
        .await?
        .ok_or_else(|| ApiError::internal("no board"))?;
    b.send("user", "orchestrator", "direction", m, None)
        .await
        .map_err(ApiError::internal)?;
    b.event("user_message", None, json!({"body": m}))
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({"sent": true})))
}

/// The commands that test this project, as its own files say. The user
/// allows them, or others.
async fn found_checks(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let found = tokio::task::spawn_blocking(move || {
        let ws = octopus_tools::Workspace::new(&p.repo).map_err(|e| e.to_string())?;
        let twin = octopus_core::twin::build(&ws, &octopus_tools::digest(&ws), None);
        Ok::<_, String>(twin.test_commands)
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::internal)?;
    Ok(Json(json!({ "checks": found })))
}

/// One work item: its attempts, changes and what its worker did last.
async fn orchestrator_look(
    State(s): State<AppState>,
    UrlPath((id, item)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let b = board_of(&p, false)
        .await?
        .ok_or_else(|| ApiError::missing("this project has no orchestration"))?;
    let l = octopus_orchestrator::look::look(&b, &p.state_dir, &item)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::missing(format!("no work item `{item}`")))?;
    Ok(Json(serde_json::to_value(l).map_err(ApiError::internal)?))
}

#[derive(Deserialize, Default)]
struct SentBack {
    #[serde(default)]
    guidance: String,
}

/// Has one work item done again, with what the user says about it.
async fn orchestrator_retry(
    State(s): State<AppState>,
    UrlPath((id, item)): UrlPath<(String, String)>,
    Json(b): Json<SentBack>,
) -> ApiResult {
    let p = project(&s, &id)?;
    if b.guidance.len() > 8000 {
        return Err(ApiError::bad("at most 8000 characters"));
    }
    let board = board_of(&p, false)
        .await?
        .ok_or_else(|| ApiError::missing("this project has no orchestration"))?;
    octopus_orchestrator::look::send_back(&board, &p.state_dir, &item, &b.guidance)
        .await
        .map_err(|e| match e {
            octopus_orchestrator::OrchestratorError::Invalid(why) => {
                ApiError(StatusCode::CONFLICT, why)
            }
            e => ApiError::internal(e),
        })?;
    Ok(Json(json!({"item": item, "status": "pending"})))
}

/// Approve or cancel one work item.
async fn orchestrator_item(
    State(s): State<AppState>,
    UrlPath((id, item, action)): UrlPath<(String, String, String)>,
) -> ApiResult {
    use octopus_orchestrator::Status;
    let p = project(&s, &id)?;
    let b = board_of(&p, false)
        .await?
        .ok_or_else(|| ApiError::missing("this project has no orchestration"))?;
    let (from, to, note): (&[Status], Status, &str) = match action.as_str() {
        "approve" => (
            &[Status::AwaitingApproval],
            Status::Approved,
            "approved by the user",
        ),
        "cancel" => (
            &[Status::Pending, Status::Running, Status::AwaitingApproval],
            Status::Cancelled,
            "cancelled by the user",
        ),
        other => return Err(ApiError::bad(format!("unknown action `{other}`"))),
    };
    let changed = b
        .transition(&item, from, to, Some(note))
        .await
        .map_err(ApiError::internal)?;
    if !changed {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("`{item}` cannot be {action}d now"),
        ));
    }
    b.event(
        "user_intervention",
        Some(&item),
        json!({"action": action, "via": "app"}),
    )
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(json!({"item": item, "status": to})))
}

/// Stops a run this server started, wherever it is: the task's record stays
/// at the state it had reached.
async fn cancel_run(
    State(s): State<AppState>,
    UrlPath((id, run)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let its = s.0.runs.lock().is_ok_and(|r| {
        r.get(&run)
            .is_some_and(|e| e.info.project == id && e.info.what == runs::What::Rsi)
    });
    if its {
        goals::stopped(&s, &p).await;
    }
    let tx = {
        let mut runs = s.0.runs.lock().map_err(ApiError::internal)?;
        let e = runs
            .get_mut(&run)
            .filter(|e| e.info.project == id)
            .ok_or_else(|| ApiError::missing(format!("no run `{run}`")))?;
        e.cancel
            .take()
            .ok_or_else(|| ApiError(StatusCode::CONFLICT, "the run has already ended".into()))?
    };
    let _ = tx.send(());
    Ok(Json(json!({"cancelled": run})))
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
                   "content_sha256": octopus_tools::sha256_bytes(h.content.as_bytes()),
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
    let accounts = Accounts::load(&s.0.home).map_err(ApiError::internal)?;
    let provider = octopus_providers::accounts::resolve(
        &t.model,
        b.base_url.as_deref(),
        &accounts,
        s.0.keys.as_ref(),
    )
    .and_then(octopus_providers::HttpProvider::from_resolved)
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
        let shown = octopus_tools::sha256_bytes(h.content.as_bytes());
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
                let _mine = octopus_core::worktrees::turn(&s.0.home, &p.repo)
                    .await
                    .map_err(ApiError::bad)?;
                let (wt, branch) =
                    advisor::side_worktree(&p.repo, &p.state_dir, &format!("{}-{n}", t.id))
                        .map_err(ApiError::bad)?;
                let place = format!("worktree {} on {branch}", wt.display());
                (wt, place)
            } else {
                (p.repo.clone(), p.repo.display().to_string())
            };
            let run = spawn_run(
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
            advisor::mark_sent(&mut t, index, format!("{to}, {place}, run {}", run.id));
            json!({"applied": "sent", "run": run.id, "pid": run.pid, "log": run.log, "folder": dir})
        }
    };
    advisor::save(&p.state_dir, &t).map_err(ApiError::internal)?;
    Ok(Json(out))
}

async fn providers(State(s): State<AppState>) -> ApiResult {
    use octopus_providers::PRESETS;
    let accounts = Accounts::load(&s.0.home).map_err(ApiError::internal)?;
    let store = &s.0.keys;
    let allowed = Managed::now().map_err(ApiError::refused)?;
    let presets: Vec<Value> = PRESETS
        .iter()
        .filter(|p| allowed.allows_provider(p.id))
        .map(|p| {
            json!({"id": p.id, "label": p.label, "protocol": p.protocol,
                   "base_url": p.effective_base_url(), "local": !p.key_required,
                   "key": octopus_providers::accounts::key_source(p, &accounts, store.as_ref())})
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

/// An `http(s)://` URL with nothing that could break out of it.
fn valid_base_url(u: &str) -> bool {
    (u.starts_with("http://") || u.starts_with("https://"))
        && u.len() <= 300
        && !u.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[derive(Deserialize)]
struct Connect {
    preset: String,
    #[serde(default = "default_account")]
    account: String,
    base_url: Option<String>,
    default_model: Option<String>,
    /// Stored in the keychain, never written to a file or returned.
    key: Option<String>,
}

fn default_account() -> String {
    "default".to_owned()
}

/// `POST /api/v1/providers/connect`: what a new user does to "connect a
/// model" in the app. Creates or updates the account and, when given,
/// stores its key in the keychain. The response names where the key now
/// comes from, never the key.
async fn connect_provider(State(s): State<AppState>, Json(b): Json<Connect>) -> ApiResult {
    let preset = octopus_providers::presets::find(&b.preset)
        .ok_or_else(|| ApiError::bad(format!("unknown preset `{}`", b.preset)))?;
    if !octopus_providers::accounts::valid_name(&b.account) {
        return Err(ApiError::bad(
            "account names are letters, digits, `-` and `_`",
        ));
    }
    let base_url = b
        .base_url
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty());
    if base_url.as_deref().is_some_and(|u| !valid_base_url(u)) {
        return Err(ApiError::bad("`base_url` must be an http(s) URL"));
    }
    let model = b
        .default_model
        .map(|m| m.trim().to_owned())
        .filter(|m| !m.is_empty());
    if model
        .as_deref()
        .is_some_and(|m| !advisor::valid_target(&format!("{}/{m}", preset.id)))
    {
        return Err(ApiError::bad(
            "that model name has characters a model id does not",
        ));
    }
    let key = b.key.map(|k| k.trim().to_owned()).filter(|k| !k.is_empty());
    if key
        .as_deref()
        .is_some_and(|k| k.chars().any(char::is_control) || k.len() > 4096)
    {
        return Err(ApiError::bad("that does not look like an API key"));
    }
    let _held = s.0.accounts.lock().await;
    let mut accounts = Accounts::load(&s.0.home).map_err(ApiError::internal)?;
    let paused = accounts
        .get(preset.id, &b.account)
        .is_some_and(|a| a.paused);
    accounts
        .upsert(Account {
            name: b.account.clone(),
            preset: preset.id.to_owned(),
            base_url,
            default_model: model.clone(),
            paused,
        })
        .map_err(ApiError::bad)?;
    if let Some(k) = &key {
        s.0.keys
            .set(&keys::entry_name(preset.id, &b.account), k)
            .map_err(ApiError::internal)?;
    }
    accounts.save(&s.0.home).map_err(ApiError::internal)?;
    let model_ref = model.map(|m| format!("{}@{}/{m}", b.account, preset.id));
    Ok(Json(json!({
        "account": b.account,
        "preset": preset.id,
        "model_ref": model_ref,
        "key": octopus_providers::accounts::key_source(preset, &accounts, s.0.keys.as_ref()),
        "keychain": s.0.keys.describe(),
    })))
}

async fn agents() -> ApiResult {
    let allowed = Managed::now().map_err(ApiError::refused)?;
    let mut out = Vec::new();
    for d in octopus_agents::detect::detect_all()
        .into_iter()
        .filter(|d| allowed.allows_agent(d.id))
    {
        let login = match (d.path.is_some(), octopus_agents::registry::find(d.id)) {
            (true, Some(spec)) => Some(octopus_agents::login::status(spec).await),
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
    /// One of the user's machines, instead of this computer.
    host: Option<String>,
}

/// Asks the Octopus on one of the user's machines about its sessions.
async fn sessions_on(s: &AppState, host: &str, args: &[&str]) -> ApiResult {
    let host = format!("--host={}", terminal::machine(host)?);
    let mut all = vec!["sessions".to_owned(), "--json".into(), host];
    all.extend(args.iter().map(|a| (*a).to_owned()));
    cloud::octopus(s, all, Vec::new()).await
}

async fn sessions(State(s): State<AppState>, Query(q): Query<SessionQuery>) -> ApiResult {
    use octopus_agents::sessions::{Harness, all_sessions, matches};
    if let Some(h) = &q.host {
        return match q.q.as_deref() {
            Some(text) => sessions_on(&s, h, &["search", "--", text]).await,
            None => sessions_on(&s, h, &["list", "--limit=50"]).await,
        };
    }
    let hs: Vec<Harness> = match q.harness.as_deref() {
        None | Some("all") => Harness::ALL.to_vec(),
        Some(h) => vec![Harness::parse(h).ok_or_else(|| ApiError::bad("unknown harness"))?],
    };
    let limit = q.limit.unwrap_or(50).min(500);
    let home = s.0.home.clone();
    let query = q.q.clone();
    let rows = tokio::task::spawn_blocking(move || {
        let scan = if query.is_some() { 400 } else { limit * 2 };
        let found: Vec<_> = all_sessions(&hs, scan, Some(&home))
            .into_iter()
            .filter(|(s, _)| query.as_deref().is_none_or(|q| matches(s, q)))
            .take(limit)
            .collect();
        let of = terminal::projects_of(&s, found.iter().map(|(x, _)| x.summary.cwd.as_deref()));
        let rows = found.iter().zip(of).map(|((x, imported), project)| {
            json!({"reference": x.summary.reference(), "summary": x.summary,
                   "imported": imported, "project": project})
        });
        rows.collect::<Vec<_>>()
    })
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(Value::Array(rows)))
}

async fn find_session(
    s: &AppState,
    reference: String,
) -> Result<octopus_agents::sessions::Session, ApiError> {
    let home = s.0.home.clone();
    tokio::task::spawn_blocking(move || octopus_agents::sessions::find(&reference, Some(&home)))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::missing)
}

#[derive(Deserialize)]
struct Where {
    host: Option<String>,
}

async fn session(
    State(s): State<AppState>,
    UrlPath(reference): UrlPath<String>,
    Query(q): Query<Where>,
) -> ApiResult {
    use octopus_agents::sessions;
    if let Some(h) = &q.host {
        let Json(mut v) = sessions_on(&s, h, &["show", "--", &reference]).await?;
        let below = v["subagents"].take();
        let m: Option<sessions::Summary> = serde_json::from_value(v["summary"].clone()).ok();
        let command = m.filter(|m| m.parent.is_none()).and_then(|m| {
            let agent = m.harness?.agent_id();
            let args = sessions::resume_args(agent, &m.native_id)?;
            Some(format!("{agent} {}", args.join(" ")))
        });
        return Ok(Json(json!({
            "session": v,
            "subagents": if below.is_null() { json!([]) } else { below },
            "continuation": {"kind": "there", "command": command},
        })));
    }
    let found = find_session(&s, reference).await?;
    let (found, below) = tokio::task::spawn_blocking(move || {
        let below: Vec<Value> = sessions::subagents(&found)
            .iter()
            .map(|b| json!({"reference": b.summary.reference(), "summary": b.summary}))
            .collect();
        (found, below)
    })
    .await
    .map_err(ApiError::internal)?;
    let continuation = sessions::plan_installed(&found.summary, None);
    Ok(Json(
        json!({"session": found, "subagents": below, "continuation": continuation}),
    ))
}

async fn import_session(
    State(s): State<AppState>,
    UrlPath(reference): UrlPath<String>,
) -> ApiResult {
    let found = find_session(&s, reference).await?;
    let path = octopus_agents::sessions::import(&s.0.home, &found).map_err(ApiError::internal)?;
    Ok(Json(
        json!({"imported": found.summary.reference(), "path": path}),
    ))
}

async fn island(s: &AppState) -> Result<octopus_core::status::Island, ApiError> {
    let mut rows = Vec::new();
    for (p, own) in runs::families(&s.0.home) {
        let mut tasks = Vec::new();
        for at in std::iter::once(&p).chain(&own) {
            let j = s.journal(&at.state_dir).await?;
            tasks.extend(j.recent_tasks(30).await.unwrap_or_default());
        }
        rows.push((p.name, tasks));
    }
    Ok(octopus_core::status::island(&rows, chrono::Utc::now()))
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
    let mut notices = s.0.notices.subscribe();
    let mut inbox = s.0.inbox.subscribe();
    inbox.mark_changed();
    loop {
        tokio::select! {
            msg = socket.recv() => match msg {
                Some(Ok(WsMessage::Close(_)) | Err(_)) | None => return,
                Some(Ok(_)) => {}
            },
            // One that was missed is in the inbox all the same.
            Ok(m) = notices.recv() => {
                if socket.send(WsMessage::Text(m.to_string().into())).await.is_err() {
                    return;
                }
            }
            Ok(()) = inbox.changed() => {
                let v = inbox.borrow_and_update().clone();
                let m = json!({"type": "inbox", "inbox": v});
                if !v.is_null() && socket.send(WsMessage::Text(m.to_string().into())).await.is_err() {
                    return;
                }
            }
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
                if n.is_multiple_of(5)
                    && let Ok(i) = island(&s).await {
                        let v = serde_json::to_value(&i).unwrap_or(Value::Null);
                        if last_status.as_ref() != Some(&v) {
                            let m = json!({"type": "status", "status": v});
                            if socket.send(WsMessage::Text(m.to_string().into())).await.is_err() {
                                return;
                            }
                            last_status = Some(v);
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
            exe: "octopus".into(),
            addr: "0.0.0.0:0".parse().expect("addr"),
            keys: None,
        };
        assert!(bind(cfg).await.is_err());
    }
}
