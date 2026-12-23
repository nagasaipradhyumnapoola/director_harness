//! Terminals over the local API (spec §86): shells and agents on this
//! computer, and, through `director host shell`, on the user's machines.
//!
//! They belong to the server, so one goes on when the view that showed it
//! is closed, and ends with the server.

use director_contracts::managed::{self, Managed};
use std::ffi::OsString;

use axum::extract::ws::{CloseFrame, Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as UrlPath, Query, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use director_agents::registry::{AGENTS, AgentSpec, find};
use director_agents::{detect, shim};
use director_core::home::Project;
use director_core::quick_commands::{self, QuickCommand};
use director_core::secrets::{self, For, Place, Who};
use director_core::{together, worktrees};
use director_terminal::{Attached, Event, Info, Size, Spec, TerminalError};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

use super::{ApiError, ApiResult, AppState, PROTOCOL, lanes, project, project_id};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/terminals", get(all))
        .route("/terminals/launchers", get(launchers))
        .route("/terminals/load", get(load))
        .route("/projects/{id}/terminals", get(list).post(open))
        .route("/projects/{id}/terminals/{terminal}/close", post(close))
        .route("/projects/{id}/terminals/{terminal}/attach", get(attach))
        .route(
            "/projects/{id}/commands",
            get(list_commands).post(put_command),
        )
        .route(
            "/projects/{id}/commands/{name}/remove",
            post(remove_command),
        )
        .route("/projects/{id}/secrets", get(list_secrets).post(set_secret))
        .route("/projects/{id}/secrets/{name}/remove", post(remove_secret))
}

impl From<TerminalError> for ApiError {
    fn from(e: TerminalError) -> Self {
        match e {
            TerminalError::Missing(_) => Self::missing(e.to_string()),
            TerminalError::Other(_) => Self::internal(e),
            _ => Self::bad(e.to_string()),
        }
    }
}

struct Shell {
    id: &'static str,
    name: &'static str,
    program: PathBuf,
    args: &'static [&'static str],
}

/// The shells this computer has, the usual one first.
fn shells() -> Vec<Shell> {
    let mut out: Vec<Shell> = Vec::new();
    let mut add = |id, name, program: Option<PathBuf>, args| {
        if let Some(program) = program {
            out.push(Shell {
                id,
                name,
                program,
                args,
            });
        }
    };
    if cfg!(windows) {
        add("pwsh", "PowerShell", detect::which("pwsh"), &["-NoLogo"]);
        add(
            "powershell",
            "Windows PowerShell",
            detect::which("powershell"),
            &["-NoLogo"],
        );
        add("cmd", "Command Prompt", detect::which("cmd"), &[]);
        // `bash` on PATH is usually the WSL one, which is a machine here.
        let git = ["ProgramFiles", "LOCALAPPDATA"]
            .iter()
            .filter_map(std::env::var_os)
            .flat_map(|d| {
                let d = PathBuf::from(d);
                [d.join("Git"), d.join("Programs").join("Git")]
            })
            .map(|d| d.join("bin").join("bash.exe"))
            .find(|p| p.is_file());
        add("git-bash", "Git Bash", git, &["--login", "-i"]);
    } else {
        add("zsh", "Zsh", detect::which("zsh"), &["-l"]);
        add("bash", "Bash", detect::which("bash"), &["-l"]);
        add("fish", "Fish", detect::which("fish"), &["-l"]);
        add("sh", "sh", detect::which("sh"), &[]);
        // The user's own first.
        if let Some(own) = std::env::var_os("SHELL") {
            let own = Path::new(&own).file_name().map(OsString::from);
            out.sort_by_key(|s| own.as_deref() != Some(s.id.as_ref()));
        }
    }
    out
}

async fn launchers() -> ApiResult {
    let allowed = Managed::now().map_err(ApiError::refused)?;
    let v = tokio::task::spawn_blocking(move || {
        let shells: Vec<Value> = shells()
            .iter()
            .map(|s| json!({"id": s.id, "name": s.name}))
            .collect();
        let agents: Vec<Value> = AGENTS
            .iter()
            .filter(|a| a.tui.is_some() && allowed.allows_agent(a.id))
            .map(|a| json!({"id": a.id, "name": a.name, "installed": interface(a).is_some()}))
            .collect();
        json!({"shells": shells, "agents": agents})
    })
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(v))
}

/// The executable of an agent's interactive interface.
fn interface(a: &AgentSpec) -> Option<PathBuf> {
    match a.tui?.binary {
        Some(b) => detect::which(b),
        None => detect::locate(a),
    }
}

/// What each terminal here uses, and this computer's memory.
async fn load(State(s): State<AppState>) -> ApiResult {
    let t = s.0.terminals.clone();
    let l = tokio::task::spawn_blocking(move || t.load())
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(serde_json::to_value(l).map_err(ApiError::internal)?))
}

async fn all(State(s): State<AppState>) -> Json<Vec<Info>> {
    Json(s.0.terminals.list())
}

async fn list(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Vec<Info>>, ApiError> {
    project(&s, &id)?;
    let mut v = s.0.terminals.list();
    v.retain(|t| t.owner == id);
    Ok(Json(v))
}

#[derive(Deserialize, Default)]
struct Open {
    /// A shell's id; the usual one when neither this nor `agent` is given.
    shell: Option<String>,
    agent: Option<String>,
    /// The agent's first prompt.
    prompt: Option<String>,
    /// A quick command of the project's, by name (ADR-047).
    command: Option<String>,
    /// One of the user's machines, instead of this computer.
    host: Option<String>,
    /// One of the project's workspaces, instead of the project's folder.
    workspace: Option<String>,
    /// Make that workspace first; without a name, it gets one.
    #[serde(default)]
    new_workspace: bool,
    /// Other projects the task is over as well, by id (ADR-059).
    #[serde(default)]
    together: Vec<String>,
    /// The recipe's setup instead of a shell.
    setup: Option<Setup>,
    /// The most memory its programs may use together, in MB.
    memory_mb: Option<u64>,
    #[serde(flatten)]
    size: Size,
}

impl Open {
    fn memory(&self) -> Result<Option<u64>, ApiError> {
        const MB: u64 = 1024 * 1024;
        match self.memory_mb {
            Some(mb) if !(32..=1_048_576).contains(&mb) => {
                Err(ApiError::bad("a memory limit is from 32 MB to 1 TB"))
            }
            m => Ok(m.map(|mb| mb * MB)),
        }
    }
}

#[derive(Deserialize)]
struct Setup {
    /// One of the user's machines; this computer when absent.
    host: Option<String>,
    /// The project's secrets the user hands to the commands.
    #[serde(default)]
    secrets: Vec<String>,
    /// Of the recipe the user was shown: a changed one is not run.
    digest: String,
}

impl Open {
    const fn gets(&self) -> For {
        if self.agent.is_some() {
            For::Agent
        } else {
            For::User
        }
    }
}

async fn open(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(mut b): Json<Open>,
) -> ApiResult {
    let p = project(&s, &id)?;
    // A saved command is a shell that runs it; a saved launch, its agent.
    let mut saved: Option<(String, String)> = None;
    if let Some(name) = b.command.take() {
        if b.agent.is_some() || b.shell.is_some() || b.setup.is_some() || b.prompt.is_some() {
            return Err(ApiError::bad("a quick command comes alone"));
        }
        let q = quick_commands::load(&p.state_dir)
            .map_err(ApiError::internal)?
            .into_iter()
            .find(|q| q.name == name)
            .ok_or_else(|| ApiError::missing(format!("no quick command `{name}`")))?;
        match q.command {
            Some(c) => saved = Some((q.name, c)),
            None => {
                b.agent = q.agent;
                b.prompt = q.prompt;
            }
        }
    }
    let named = b.workspace.take().filter(|w| !w.is_empty());
    let mut all = vec![p.clone()];
    for id in &b.together {
        all.push(project(&s, id)?);
    }
    if all.len() > 1 && !b.new_workspace {
        return Err(ApiError::bad(
            "a task over several projects is in a new workspace",
        ));
    }
    let mut made = Vec::new();
    let place = if b.new_workspace || named.is_some() {
        if b.host.is_some() || b.setup.is_some() {
            return Err(ApiError::bad("a workspace is on this computer"));
        }
        let (name, _taken) = match named {
            Some(n) => (n, None),
            None => {
                let like = b.agent.as_deref().unwrap_or("work");
                let n = lanes::free_in(&s, &all, like).await?;
                (n.as_str().to_owned(), Some(n))
            }
        };
        if b.new_workspace {
            // Before the folder is there: an agent that is not installed
            // would leave it behind.
            here(&p, &b)?;
            if all.len() > 1 {
                let repos: Vec<PathBuf> = all.iter().map(|p| p.repo.clone()).collect();
                made = together::create(&s.0.home, &name, &repos)
                    .await
                    .map_err(ApiError::bad)?
                    .1;
            } else {
                made = vec![
                    worktrees::create(&s.0.home, &p.repo, &name, None)
                        .await
                        .map_err(ApiError::bad)?,
                ];
            }
        }
        let path = lanes::work_folder(&s, &p, &name).await?;
        if let Some(asked) = b.prompt.as_mut().filter(|t| !t.trim().is_empty())
            && let Some(t) = together::find(&s.0.home, &p.repo, &name).map_err(ApiError::bad)?
        {
            *asked = format!("{}\n\n{asked}", t.brief());
        }
        if let Some(asked) = b.prompt.as_mut().filter(|t| !t.trim().is_empty())
            && let Some(note) = lanes::neighbours(&s, &p, &name).await
        {
            asked.push_str("\n\n");
            asked.push_str(&note);
        }
        Some((name, path))
    } else {
        None
    };
    let mut spec = match (&b.setup, &b.host) {
        (Some(set), _) => setup(&s, &p, set, b.size)?,
        (None, Some(h)) => on_host(&s, &p, h, &b)?,
        (None, None) => with_env(&s, &p, &b)?,
    };
    if let Some((name, path)) = place {
        spec.cwd = Some(plain(&path));
        spec.place = Some(name);
    }
    if let Some((name, c)) = saved {
        spec.title = name;
        spec.prefill = Some(c);
        spec.submit = true;
    }
    let mut v = json!(s.0.terminals.open(spec)?);
    for (p, c) in all.iter().zip(&made) {
        beside(&s, p, c);
    }
    if let Some(c) = made.first() {
        v["created"] = json!(c);
    }
    Ok(Json(v))
}

/// A program on this computer with what the user gives it.
fn with_env(s: &AppState, p: &Project, b: &Open) -> Result<Spec, ApiError> {
    let mut spec = here(p, b)?;
    spec.env = secrets::env(&p.state_dir, s.0.keys.as_ref(), b.gets(), Place::Here)
        .map_err(ApiError::bad)?
        .into_iter()
        .map(|(k, v)| (k, v.into()))
        .collect();
    spec.also_on_path = with_director(&s.0.exe);
    // An agent runs as the account the user chose for it (ADR-044).
    if let Some(a) = &b.agent {
        spec.env
            .extend(director_agents::settings::launch_env(&s.0.home, a).map_err(ApiError::bad)?);
    }
    Ok(spec)
}

/// Terminals that belong to their workspace and end with it.
pub(super) const BESIDE: &str = "beside";

/// Opens the terminals the workspace file names for a new workspace. Its
/// agent starts whether they do or not: one that fails says so in the inbox.
pub(super) fn beside(s: &AppState, p: &Project, made: &worktrees::Created) {
    let name = &made.workspace.name;
    for t in &made.terminals {
        let title = t.title.clone().unwrap_or_else(|| t.command.clone());
        let opened = with_env(s, p, &Open::default()).and_then(|mut spec| {
            spec.kind = BESIDE.into();
            spec.title = title.clone();
            spec.prefill = Some(t.command.clone());
            spec.submit = true;
            spec.cwd = Some(plain(&made.workspace.path));
            spec.place = Some(name.clone());
            Ok(s.0.terminals.open(spec)?)
        });
        if let Err(e) = opened {
            lanes::say(s, p, name, format!("{title} was not opened: {}", e.1));
        }
    }
}

/// Ends the terminals that came with a workspace, and waits for them: while
/// one is in the folder, Windows does not let it go.
pub(super) async fn end_beside(s: &AppState, p: &Project, name: &str) {
    let its: Vec<Info> =
        s.0.terminals
            .list()
            .into_iter()
            .filter(|t| t.kind == BESIDE && t.running && t.owner == p.id())
            .filter(|t| t.place.as_deref() == Some(name))
            .collect();
    let ended = || {
        its.iter()
            .all(|t| s.0.terminals.info(&t.id).is_ok_and(|i| !i.running))
    };
    for t in &its {
        let _ = s.0.terminals.close(&t.id);
    }
    for _ in 0..50 {
        if its.is_empty() || ended() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

async fn list_commands(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let all = quick_commands::load(&p.state_dir).map_err(ApiError::internal)?;
    Ok(Json(serde_json::to_value(all).map_err(ApiError::internal)?))
}

async fn put_command(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(q): Json<QuickCommand>,
) -> ApiResult {
    let p = project(&s, &id)?;
    if let Some(a) = &q.agent {
        agent(a)?;
    }
    quick_commands::put(&p.state_dir, q.clone()).map_err(ApiError::bad)?;
    Ok(Json(json!(q)))
}

async fn remove_command(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    if !quick_commands::remove(&p.state_dir, &name).map_err(ApiError::internal)? {
        return Err(ApiError::missing(format!("no quick command `{name}`")));
    }
    Ok(Json(json!({ "removed": name })))
}

/// Names only. There is no way to read a value back.
async fn list_secrets(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let all = secrets::list(&p.state_dir).map_err(ApiError::internal)?;
    Ok(Json(
        json!({"secrets": all, "keychain": s.0.keys.describe()}),
    ))
}

#[derive(Deserialize)]
struct SetSecret {
    name: String,
    /// Without it, one that exists keeps its value.
    value: Option<String>,
    /// All of them are given each time: what is left out is off.
    #[serde(flatten)]
    who: Who,
}

async fn set_secret(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<SetSecret>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let (keys, value) = (s.0.keys.as_ref(), b.value.as_deref());
    secrets::set(&p.state_dir, keys, &b.name, value, Some(b.who)).map_err(ApiError::bad)?;
    Ok(Json(json!({"saved": true})))
}

async fn remove_secret(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    if secrets::remove(&p.state_dir, s.0.keys.as_ref(), &name).map_err(ApiError::internal)? {
        Ok(Json(json!({"removed": true})))
    } else {
        Err(ApiError::missing(format!("no secret called {name}")))
    }
}

/// Where `director` is, for terminals: it can be run in each, also where
/// only the app is installed.
fn with_director(exe: &Path) -> Option<PathBuf> {
    let named = exe.file_stem().is_some_and(|n| n == "director");
    named.then(|| exe.parent().map(plain)).flatten()
}

fn agent(id: &str) -> Result<&'static AgentSpec, ApiError> {
    managed::check_agent(id, false).map_err(ApiError::refused)?;
    find(id)
        .filter(|a| a.tui.is_some())
        .ok_or_else(|| ApiError::bad(format!("no agent `{id}` with an interface of its own")))
}

/// The arguments that start an agent's interface, and the text to put on
/// its input line.
fn start(a: &AgentSpec, prompt: Option<&str>, on_line: bool) -> (Vec<String>, Option<String>) {
    let Some(tui) = a.tui else {
        return (Vec::new(), None);
    };
    match prompt.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) if on_line => tui.start(p),
        p => (
            tui.args.iter().map(|a| (*a).to_owned()).collect(),
            p.map(str::to_owned),
        ),
    }
}

fn here(p: &Project, b: &Open) -> Result<Spec, ApiError> {
    let mut spec = Spec {
        owner: project_id(p),
        title: String::new(),
        kind: String::new(),
        program: PathBuf::new(),
        args: Vec::new(),
        cwd: Some(plain(&p.repo)),
        env: Vec::new(),
        without: director_tools::given_names(),
        size: b.size,
        prefill: None,
        submit: false,
        also_on_path: None,
        memory_limit: b.memory()?,
        here: true,
        host: None,
        place: None,
    };
    if let Some(id) = &b.agent {
        let a = agent(id)?;
        let exe = interface(a)
            .ok_or_else(|| ApiError::bad(format!("{} is not installed here", a.name)))?;
        let l = shim::launch(&exe);
        // cmd.exe would read a prompt on its command line as more commands.
        let (args, prefill) = start(a, b.prompt.as_deref(), !l.batch);
        if l.batch {
            spec.program = "cmd.exe".into();
            spec.args = vec!["/d".into(), "/c".into(), l.program.into()];
        } else {
            // `node` is looked up here, as the terminal does not.
            spec.program = match l.program.to_str().filter(|n| !n.contains(['/', '\\'])) {
                Some(n) => detect::which(n).unwrap_or(l.program),
                None => l.program,
            };
        }
        spec.args
            .extend(l.prefix.into_iter().chain(args).map(OsString::from));
        spec.prefill = prefill;
        spec.title = a.name.to_owned();
        spec.kind = "agent".into();
        return Ok(spec);
    }
    let sh = shells()
        .into_iter()
        .find(|x| b.shell.as_deref().is_none_or(|id| id == x.id))
        .ok_or_else(|| ApiError::bad("that shell is not on this computer"))?;
    spec.program = sh.program;
    spec.args = sh.args.iter().map(OsString::from).collect();
    spec.title = sh.name.to_owned();
    spec.kind = "shell".into();
    Ok(spec)
}

/// The same, on a machine: in the project's folder there, when the project
/// is on it.
/// `host` when it is a machine's name, and not something else on a
/// command line.
pub(super) fn machine(host: &str) -> Result<&str, ApiError> {
    let named = !host.starts_with('-')
        && !host.is_empty()
        && host.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-');
    if named {
        Ok(host)
    } else {
        Err(ApiError::bad("that is not a machine's name"))
    }
}

/// `director environment setup` in a terminal: the user sees each command
/// and what it prints. The app showed the commands first, and the digest
/// makes sure they are the ones that run.
fn setup(s: &AppState, p: &Project, b: &Setup, size: Size) -> Result<Spec, ApiError> {
    if b.digest.len() != 64 || !b.digest.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiError::bad("that is not a recipe's digest"));
    }
    let mut args = ["environment", "setup", "--yes"]
        .map(str::to_owned)
        .to_vec();
    args.extend(super::cloud::on(p));
    args.push(format!("--expect={}", b.digest));
    let mut title = "Setup".to_owned();
    if let Some(h) = &b.host {
        args.push(format!("--host={}", machine(h)?));
        title = format!("Setup on {h}");
    }
    for n in &b.secrets {
        if secrets::list(&p.state_dir)
            .map_err(ApiError::bad)?
            .iter()
            .all(|x| &x.name != n)
        {
            return Err(ApiError::bad(format!("no secret called {n}")));
        }
        args.push(format!("--secret={n}"));
    }
    Ok(Spec {
        owner: project_id(p),
        title,
        kind: "setup".into(),
        program: s.0.exe.clone(),
        args: args.into_iter().map(OsString::from).collect(),
        cwd: Some(plain(&p.repo)),
        env: vec![("DIRECTOR_HOME".into(), s.0.home.clone().into())],
        without: Vec::new(),
        size,
        prefill: None,
        submit: false,
        also_on_path: None,
        memory_limit: None,
        // The setup itself runs on the machine.
        here: b.host.is_none(),
        host: b.host.clone(),
        place: None,
    })
}

fn on_host(s: &AppState, p: &Project, host: &str, b: &Open) -> Result<Spec, ApiError> {
    machine(host)?;
    let mut args = vec!["host".to_owned(), "shell".into(), host.to_owned()];
    if let Some(d) = super::cloud::folder_on(p, host) {
        args.push(format!("--dir={d}"));
    }
    let limit = b.memory()?;
    if let Some(m) = limit {
        args.push(format!("--memory={}", m / (1024 * 1024)));
    }
    // It looks the values up itself, so they pass through no arguments and
    // no environment on the way.
    let names = secrets::names(&p.state_dir, b.gets(), Place::Machine).map_err(ApiError::bad)?;
    if !names.is_empty() {
        args.extend(super::cloud::on(p));
        let whose = if b.agent.is_some() { "agents" } else { "all" };
        args.push(format!("--secrets={whose}"));
    }
    let (mut title, mut kind, mut prefill) = (host.to_owned(), "shell", None);
    if let Some(id) = &b.agent {
        let a = agent(id)?;
        let name = a.tui.and_then(|t| t.binary).or(a.binaries.first().copied());
        let name = name.ok_or_else(|| ApiError::bad("that agent has no program"))?;
        let (rest, text) = start(a, b.prompt.as_deref(), true);
        // A login shell, since that is where most are put on the PATH.
        args.extend(["--", "sh", "-lc", "exec \"$@\"", "sh", name].map(str::to_owned));
        args.extend(rest);
        prefill = text;
        title = format!("{} on {host}", a.name);
        kind = "agent";
    }
    Ok(Spec {
        owner: project_id(p),
        title,
        kind: kind.into(),
        program: s.0.exe.clone(),
        args: args.into_iter().map(OsString::from).collect(),
        cwd: None,
        env: vec![("DIRECTOR_HOME".into(), s.0.home.clone().into())],
        without: Vec::new(),
        size: b.size,
        prefill,
        submit: false,
        also_on_path: None,
        memory_limit: limit,
        here: false,
        host: Some(host.to_owned()),
        place: None,
    })
}

/// A folder as programs expect it: several, cmd.exe among them, cannot
/// start in one written with Windows' long-path prefix.
fn plain(p: &Path) -> PathBuf {
    match p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if !rest.starts_with("UNC\\") => rest.into(),
        _ => p.to_owned(),
    }
}

fn owned(s: &AppState, id: &str, terminal: &str) -> Result<(), ApiError> {
    project(s, id)?;
    if s.0.terminals.info(terminal)?.owner == id {
        Ok(())
    } else {
        Err(TerminalError::Missing(terminal.to_owned()).into())
    }
}

async fn close(
    State(s): State<AppState>,
    UrlPath((id, terminal)): UrlPath<(String, String)>,
) -> ApiResult {
    owned(&s, &id, &terminal)?;
    // Windows may take a moment to end a console.
    tokio::task::spawn_blocking(move || s.0.terminals.close(&terminal))
        .await
        .map_err(ApiError::internal)??;
    Ok(Json(json!({"closed": true})))
}

#[derive(Deserialize)]
struct AttachQuery {
    /// The position after the last output the client has.
    after: Option<u64>,
}

/// A WebSocket. Output goes out as binary messages and typed input comes in
/// as binary messages. Text messages are JSON:
///
/// - out, first: `{"type":"start","at":N,"live":M}`. The next output is at
///   position N. What is before M is a repeat: questions the program asks
///   the terminal in it are old, and must not be answered.
/// - out: `{"type":"gap","at":N}`: what came before N is no longer kept.
/// - out, last: `{"type":"ended","code":N}` or `{"type":"taken_over"}`.
/// - in: `{"cols":N,"rows":N}`, the new size.
async fn attach(
    State(s): State<AppState>,
    UrlPath((id, terminal)): UrlPath<(String, String)>,
    Query(q): Query<AttachQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    owned(&s, &id, &terminal)?;
    Ok(ws
        .protocols([PROTOCOL])
        .max_message_size(1024 * 1024)
        .on_upgrade(move |socket| async move {
            // Only now: a request that never becomes a socket takes nothing
            // over.
            if let Ok(a) = s.0.terminals.attach(&terminal, q.after.unwrap_or(0)) {
                pump(socket, a).await;
            }
        }))
}

async fn say(socket: &mut WebSocket, v: Value) -> bool {
    socket
        .send(WsMessage::Text(v.to_string().into()))
        .await
        .is_ok()
}

async fn pump(mut socket: WebSocket, mut a: Attached) {
    let mut expected = a.at();
    if !say(
        &mut socket,
        json!({"type": "start", "at": expected, "live": a.end()}),
    )
    .await
    {
        return;
    }
    loop {
        tokio::select! {
            event = a.next() => match event {
                Event::Output { at, bytes } => {
                    if at != expected && !say(&mut socket, json!({"type": "gap", "at": at})).await {
                        return;
                    }
                    expected = at + bytes.len() as u64;
                    if socket.send(WsMessage::Binary(bytes.into())).await.is_err() {
                        return;
                    }
                }
                Event::Ended(code) => {
                    say(&mut socket, json!({"type": "ended", "code": code})).await;
                    break;
                }
                Event::TakenOver => {
                    say(&mut socket, json!({"type": "taken_over"})).await;
                    break;
                }
            },
            msg = socket.recv() => match msg {
                Some(Ok(WsMessage::Binary(b))) => {
                    // It ended or was taken over, which `next` tells.
                    let _ = a.input(b.to_vec()).await;
                }
                Some(Ok(WsMessage::Text(t))) => {
                    if let Ok(size) = serde_json::from_str::<Size>(&t) {
                        let _ = a.resize(size);
                    }
                }
                Some(Ok(WsMessage::Close(_)) | Err(_)) | None => return,
                Some(Ok(_)) => {}
            },
        }
    }
    let _ = socket
        .send(WsMessage::Close(Some(CloseFrame {
            code: 1000,
            reason: "".into(),
        })))
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_written_the_way_programs_take_them() {
        assert_eq!(plain(Path::new(r"\\?\C:\a b")), PathBuf::from(r"C:\a b"));
        let share = Path::new(r"\\?\UNC\nas\x");
        assert_eq!(plain(share), share);
        assert_eq!(plain(Path::new("/srv/x")), PathBuf::from("/srv/x"));
    }

    #[test]
    fn a_prompt_goes_where_it_cannot_be_a_command() {
        let claude = find("claude").expect("claude");
        let (args, prefill) = start(claude, Some("a & calc"), false);
        assert!(!args.iter().any(|a| a.contains("calc")));
        assert_eq!(prefill.as_deref(), Some("a & calc"));
        assert_eq!(start(claude, Some("  "), true).1, None);
    }

    #[test]
    fn this_computer_has_a_shell() {
        assert!(!shells().is_empty());
    }
}
