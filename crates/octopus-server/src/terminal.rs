//! Terminals over the local API (spec §86): shells and agents on this
//! computer, and, through `octopus host shell`, on the user's machines.
//!
//! They belong to the server, so one goes on when the view that showed it
//! is closed, and ends with the server.

use octopus_contracts::managed::{self, Managed};
use std::ffi::OsString;

use axum::extract::ws::{CloseFrame, Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use octopus_agents::registry::{AGENTS, AgentSpec, find};
use octopus_agents::{detect, settings, shim};
use octopus_core::home::Project;
use octopus_core::quick_commands::{self, QuickCommand};
use octopus_core::secrets::{self, For, Place, Who};
use octopus_core::{together, worktrees};
use octopus_terminal::{Attached, Event, Info, Size, Spec, TerminalError};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

use super::{
    ApiError, ApiResult, AppState, PROTOCOL, asleep, choices, find_session, lanes, load, project,
    project_id, runs, said, wsl,
};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/terminals", get(all))
        .route("/terminals/launchers", get(launchers))
        .route("/terminals/load", get(load::load))
        .route("/projects/{id}/terminals", get(list).post(open))
        .route("/sessions/{reference}/open", post(open_session))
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

pub(super) struct Shell {
    id: String,
    name: String,
    pub(super) program: PathBuf,
    pub(super) args: Vec<String>,
    /// One of a WSL distribution, which has paths and variables of its own.
    wsl: bool,
}

/// The kind of a terminal whose shell is in a WSL distribution.
pub(super) const WSL: &str = "wsl";
/// What the ids of those shells start with.
const IN_WSL: &str = "wsl:";

/// Whether a terminal can be opened as administrator: with the `sudo` of
/// Windows, set to keep the program in the terminal it is started from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Admin {
    Ready,
    /// Windows has it, and its settings do not allow that.
    #[cfg_attr(not(windows), expect(dead_code))]
    Off,
    /// Another system, where the user types `sudo` in any shell.
    None,
}

#[cfg(windows)]
fn admin() -> Admin {
    const INLINE: u32 = 3;
    if detect::which("sudo").is_none() {
        return Admin::None;
    }
    let mode = windows_registry::LOCAL_MACHINE
        .open(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Sudo")
        .and_then(|k| k.get_u32("Enabled"));
    if mode == Ok(INLINE) {
        Admin::Ready
    } else {
        Admin::Off
    }
}
#[cfg(not(windows))]
fn admin() -> Admin {
    Admin::None
}

/// The WSL distributions, as their installer noted them. Asking `wsl.exe`
/// would start it each time the list is shown.
#[cfg(windows)]
fn distributions() -> Vec<String> {
    let Ok(all) =
        windows_registry::CURRENT_USER.open(r"Software\Microsoft\Windows\CurrentVersion\Lxss")
    else {
        return Vec::new();
    };
    let mut names: Vec<String> = all
        .keys()
        .into_iter()
        .flatten()
        .filter_map(|k| all.open(k).ok()?.get_string("DistributionName").ok())
        // Docker's own has no shell worth using.
        .filter(|n| !n.is_empty() && !n.starts_with('-') && !n.starts_with("docker-desktop"))
        .collect();
    names.sort();
    names
}
#[cfg(not(windows))]
fn distributions() -> Vec<String> {
    Vec::new()
}

/// A Windows path as WSL has it, when it is on a drive.
pub(super) fn in_wsl(path: &str) -> Option<String> {
    let (drive, rest) = path.split_once(":\\")?;
    let d = drive.chars().next().filter(char::is_ascii_alphabetic)?;
    (drive.len() == 1).then(|| {
        format!(
            "/mnt/{}/{}",
            d.to_ascii_lowercase(),
            rest.replace('\\', "/")
        )
    })
}

/// Runs a shell as administrator, in the same terminal.
fn as_admin(spec: &mut Spec, sudo: PathBuf) {
    let shell = std::mem::replace(&mut spec.program, sudo);
    spec.args.splice(0..0, ["--inline".into(), shell.into()]);
    spec.title.push_str(" (administrator)");
}

/// The shells this computer has, the usual one first.
/// The id of the shell of this computer that is called `name`.
pub(super) fn shell_named(name: &str) -> Option<String> {
    let s = shells().into_iter().find(|s| s.name == name)?;
    Some(s.id)
}

fn shells() -> Vec<Shell> {
    let mut out: Vec<Shell> = Vec::new();
    let mut add = |id: &str, name: &str, program: Option<PathBuf>, args: &[&str]| {
        if let Some(program) = program {
            out.push(Shell {
                id: id.into(),
                name: name.into(),
                program,
                args: args.iter().map(|a| (*a).to_owned()).collect(),
                wsl: id.starts_with(IN_WSL),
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
        // `bash` on PATH is usually the one of WSL, which is below by name.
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
        // It starts in the folder it is started in, as WSL has it.
        let wsl = detect::which("wsl");
        for d in distributions() {
            let (id, name) = (format!("{IN_WSL}{d}"), format!("{d} (WSL)"));
            add(&id, &name, wsl.clone(), &["--distribution", &d]);
        }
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

async fn launchers(State(s): State<AppState>) -> ApiResult {
    let allowed = Managed::now().map_err(ApiError::refused)?;
    let set = settings::load(&s.0.home).map_err(ApiError::bad)?;
    let v = tokio::task::spawn_blocking(move || {
        let shells: Vec<Value> = shells()
            .iter()
            .map(|s| json!({"id": s.id, "name": s.name}))
            .collect();
        let agents: Vec<Value> = AGENTS
            .iter()
            .filter(|a| a.tui.is_some() && allowed.allows_agent(a.id))
            .map(|a| {
                // Whether it talks in the app, and what it needs for that.
                use octopus_agents::chat::{Way, speaks, talks, way};
                let chat = talks(a).then(|| {
                    let way = way(a);
                    let own = matches!(way, Some(Way::Speaks(_)));
                    let install = speaks(a.id).and_then(|s| s.install).filter(|_| !own);
                    json!({"ready": way.is_some(), "install": install})
                });
                json!({"id": a.id, "name": a.name, "installed": interface(a).is_some(),
                       // It works without somebody at its terminal.
                       "runs": a.default_transport().is_some(),
                       // It can be kept from writing, so it can plan.
                       "plans": octopus_core::agent_model::can_think(a),
                       "can": octopus_agents::choices::offer(&s.0.home, &set, a),
                       "chat": chat})
            })
            .collect();
        let admin = match admin() {
            Admin::Ready => "ready",
            Admin::Off => "off",
            Admin::None => "none",
        };
        // Asked now, so that the first start does not wait for the answer.
        std::thread::spawn(|| {
            for a in AGENTS {
                let flag = octopus_agents::choices::choices(a.id).alone;
                if let (Some(f), Some(exe)) = (flag, interface(a)) {
                    octopus_agents::choices::knows(&exe, f);
                }
            }
        });
        json!({"shells": shells, "agents": agents, "admin": admin})
    })
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(v))
}

/// What starts programs in a Linux of WSL.
pub(super) fn distribution(name: &str) -> Result<Shell, ApiError> {
    let id = format!("{IN_WSL}{name}");
    let sh = shells().into_iter().find(|x| x.id == id);
    sh.ok_or_else(|| ApiError::missing(format!("there is no {name} in WSL here")))
}

/// The executable of an agent's interactive interface.
pub(super) fn interface(a: &AgentSpec) -> Option<PathBuf> {
    match a.tui?.binary {
        Some(b) => detect::which(b),
        None => detect::locate(a),
    }
}

async fn all(State(s): State<AppState>) -> Json<Vec<Info>> {
    Json(s.0.terminals.list())
}

async fn list(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    project(&s, &id)?;
    let mut v = s.0.terminals.list();
    v.retain(|t| t.owner == id);
    let news = asleep::with_news(&s, &v);
    let mut all = Vec::new();
    for t in v {
        let mut j = json!(t);
        if news.contains(&t.id) {
            j["news"] = json!(true);
        }
        all.push(j);
    }
    Ok(Json(all.into()))
}

#[derive(Deserialize, Default)]
pub(super) struct Open {
    /// A shell's id; the usual one when neither this nor `agent` is given.
    shell: Option<String>,
    agent: Option<String>,
    /// The agent's first prompt.
    prompt: Option<String>,
    /// The agent's model and what it may do without asking; what the user
    /// chose for the agent, without them. An empty model is its usual one.
    model: Option<String>,
    /// How long it thinks; an empty one is its usual effort.
    effort: Option<String>,
    permissions: Option<settings::Mode>,
    /// The agent may start others, each with a terminal of its own.
    #[serde(default)]
    team: bool,
    /// A quick command of the project's, by name (ADR-047).
    command: Option<String>,
    /// One of the user's machines, instead of this computer.
    host: Option<String>,
    /// One of the project's workspaces, instead of the project's folder.
    workspace: Option<String>,
    /// Make that workspace first; without a name, it gets one.
    #[serde(default)]
    new_workspace: bool,
    /// On this branch, which is there already, instead of a new one.
    branch: Option<String>,
    /// And a machine for it, one of those the workspace file describes.
    machine: Option<String>,
    /// Other projects the task is over as well, by id (ADR-059).
    #[serde(default)]
    together: Vec<String>,
    /// The recipe's setup instead of a shell.
    setup: Option<Setup>,
    /// The most memory its programs may use together, in MB.
    memory_mb: Option<u64>,
    /// A shell of this computer with the rights of an administrator.
    /// Windows asks the user each time.
    #[serde(default)]
    admin: bool,
    /// A conversation the agent goes on with, as it calls it.
    #[serde(skip)]
    resume: Option<String>,
    #[serde(flatten)]
    size: Size,
}

impl Open {
    fn told(&self) -> octopus_agents::choices::Told<'_> {
        octopus_agents::choices::Told {
            model: self.model.as_deref(),
            effort: self.effort.as_deref(),
            mode: self.permissions,
        }
    }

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
    pub(super) fn in_shell(id: String) -> Self {
        Self {
            shell: Some(id),
            ..Self::default()
        }
    }

    /// The Linux inside this computer that an agent is to run in.
    fn inside(&self) -> Option<&str> {
        self.agent.as_ref()?;
        self.shell.as_deref()?.strip_prefix(IN_WSL)
    }

    /// An agent as it was started before, with its conversation.
    pub(super) fn again(how: &asleep::How, session: Option<String>, size: Size) -> Self {
        Self {
            agent: Some(how.agent.clone()),
            shell: how.inside.as_ref().map(|d| format!("{IN_WSL}{d}")),
            // Empty is its usual one, which may be another one by now.
            model: Some(how.model.clone().unwrap_or_default()),
            effort: Some(how.effort.clone().unwrap_or_default()),
            permissions: how.permissions,
            team: how.team,
            memory_mb: how.memory_mb,
            resume: session,
            size,
            ..Self::default()
        }
    }

    const fn gets(&self) -> For {
        if self.agent.is_some() {
            For::Agent
        } else {
            For::User
        }
    }
}

/// A shell in the project's folder with `line` written in it. Enter is the
/// user's to press.
pub(super) fn with_line(
    s: &AppState,
    p: &Project,
    line: &str,
    size: Size,
) -> Result<Spec, ApiError> {
    let b = Open {
        size,
        ..Open::default()
    };
    let mut spec = here(s, p, &b)?;
    spec.prefill = Some(line.to_owned());
    spec.submit = false;
    Ok(spec)
}

/// Where an agent or a shell is to work.
pub(super) struct Where {
    /// One of the project's workspaces; without it, the project's folder.
    pub named: Option<String>,
    /// Make that workspace first; without a name, it gets one like `like`.
    pub new: bool,
    /// On this branch, which is there already, instead of a new one.
    pub branch: Option<String>,
    /// Other projects the task is over as well, by id.
    pub together: Vec<String>,
    pub like: String,
    pub prompt: Option<String>,
    /// It can also start on the machine a workspace has for itself.
    pub anywhere: bool,
}

pub(super) struct Placed {
    pub all: Vec<Project>,
    /// The workspaces that were made, in the order of `all`.
    pub made: Vec<worktrees::Created>,
    /// The workspace and its folder.
    pub place: Option<(String, PathBuf)>,
    /// With what an agent there is to know.
    pub prompt: Option<String>,
}

/// Finds or makes the place `w` names. `ready` fails for what could not
/// start there, before a folder is made for it.
pub(super) async fn place(
    s: &AppState,
    p: &Project,
    w: Where,
    ready: impl FnOnce() -> Result<(), ApiError>,
) -> Result<Placed, ApiError> {
    let mut all = vec![p.clone()];
    for id in &w.together {
        all.push(project(s, id)?);
    }
    if all.len() > 1 && !w.new {
        return Err(ApiError::bad(
            "a task over several projects is in a new workspace",
        ));
    }
    let branch = w.branch.filter(|b| !b.is_empty());
    if branch.is_some() && (!w.new || all.len() > 1) {
        return Err(ApiError::bad(
            "a branch is gone on with in a new workspace of one project",
        ));
    }
    let named = w.named.filter(|n| !n.is_empty());
    let mut placed = Placed {
        all,
        made: Vec::new(),
        place: None,
        prompt: w.prompt,
    };
    let (name, _taken) = match named {
        Some(n) => (n, None),
        None if w.new => {
            let n = lanes::free_in(s, &placed.all, &w.like).await?;
            (n.as_str().to_owned(), Some(n))
        }
        None => return Ok(placed),
    };
    if w.new {
        ready()?;
        placed.made = if placed.all.len() > 1 {
            let repos: Vec<PathBuf> = placed.all.iter().map(|p| p.repo.clone()).collect();
            together::create(&s.0.home, &name, &repos)
                .await
                .map_err(ApiError::bad)?
                .1
        } else {
            vec![
                worktrees::begin(
                    &s.0.home,
                    &p.repo,
                    &name,
                    branch
                        .as_deref()
                        .map_or(worktrees::Begin::New(None), worktrees::Begin::On),
                )
                .await
                .map_err(ApiError::bad)?,
            ]
        };
    }
    if !w.anywhere {
        works_here(p, &name)?;
    }
    let path = lanes::work_folder(s, p, &name).await?;
    if let Some(asked) = placed.prompt.as_mut().filter(|t| !t.trim().is_empty()) {
        if let Some(t) = together::find(&s.0.home, &p.repo, &name).map_err(ApiError::bad)? {
            *asked = format!("{}\n\n{asked}", t.brief());
        }
        if let Some(note) = lanes::neighbours(s, p, &name).await {
            asked.push_str("\n\n");
            asked.push_str(&note);
        }
    }
    placed.place = Some((name, path));
    Ok(placed)
}

/// Fails when `name` has a machine of its own: two would work on the same
/// thing in two places.
pub(super) fn works_here(p: &Project, name: &str) -> Result<(), ApiError> {
    match lanes::machine_of(p, name)? {
        Some(m) => Err(ApiError::bad(format!(
            "{name} is worked on at {}. Start a terminal agent for it, which works there",
            m.host
        ))),
        None => Ok(()),
    }
}

async fn open(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(mut b): Json<Open>,
) -> ApiResult {
    let p = project(&s, &id)?;
    // Nothing gets those rights that the user does not type.
    if b.admin
        && (b.agent.is_some() || b.command.is_some() || b.setup.is_some() || b.host.is_some())
    {
        return Err(ApiError::bad(
            "only a shell of this computer is opened as administrator",
        ));
    }
    if b.team && (b.agent.as_deref() != Some(TEAMS) || b.host.is_some()) {
        return Err(ApiError::bad(
            "only Claude Code on this computer starts a team",
        ));
    }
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
    let w = Where {
        named: b.workspace.take(),
        new: b.new_workspace,
        branch: b.branch.take(),
        together: std::mem::take(&mut b.together),
        like: b.agent.clone().unwrap_or_else(|| "work".into()),
        prompt: b.prompt.take(),
        anywhere: true,
    };
    let recipe = b.machine.take().filter(|m| !m.is_empty());
    if recipe.is_some() && (!w.new || !w.together.is_empty() || b.team || b.admin) {
        return Err(ApiError::bad(
            "a machine is made for one agent or shell in a new workspace",
        ));
    }
    if (w.new || w.named.as_ref().is_some_and(|n| !n.is_empty()))
        && (b.host.is_some() || b.setup.is_some())
    {
        return Err(ApiError::bad("a workspace is on this computer"));
    }
    let placed = place(&s, &p, w, || match &recipe {
        Some(m) => octopus_core::workspace_machines::recipe(&s.0.home, &p.repo, m)
            .map(drop)
            .map_err(ApiError::bad),
        None => here(&s, &p, &b).map(|_| ()),
    })
    .await?;
    if let (Some(m), Some((name, _))) = (recipe, &placed.place) {
        let name = name.clone();
        let made = lanes::begin_machine(&s, &p, &name, &m).await?;
        let v = json!({ "place": name, "created": placed.made.first() });
        tokio::spawn(async move {
            let done = async {
                made.await.map_err(ApiError::internal)??;
                if let Some(why) = lanes::machine_of(&p, &name)?.and_then(|m| m.detail) {
                    lanes::say(&s, &p, &name, why);
                }
                open_in(&s, &p, b, placed, saved).await
            };
            if let Err(ApiError(_, why)) = done.await {
                lanes::say(&s, &p, &name, why);
            }
        });
        return Ok(Json(v));
    }
    open_in(&s, &p, b, placed, saved).await
}

/// Opens what `b` says in the place that was found for it, on the machine
/// that has for itself.
async fn open_in(
    s: &AppState,
    p: &Project,
    mut b: Open,
    placed: Placed,
    saved: Option<(String, String)>,
) -> ApiResult {
    b.prompt = placed.prompt;
    if let Some((name, _)) = &placed.place
        && let Some(m) = lanes::machine_of(p, name)?
    {
        if m.phase != octopus_core::workspace_machines::Phase::Ready {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!("the machine of {name} is not ready"),
            ));
        }
        b.shell = None;
        b.host = Some(m.host);
    }
    let mut spec = match (&b.setup, &b.host) {
        (Some(set), _) => setup(s, p, set, b.size)?,
        (None, Some(h)) => on_host(s, p, h, &b)?,
        (None, None) => with_env(s, p, &b, b.gets())?,
    };
    if let Some((name, path)) = placed.place {
        spec.cwd = Some(plain(&path));
        spec.place = Some(name);
    }
    if let Some((name, c)) = saved {
        spec.title = name;
        spec.prefill = Some(c);
        spec.submit = true;
    }
    let how = again(s, &b, &spec)?;
    let t = s.0.terminals.open(spec)?;
    if let Some(how) = how {
        asleep::remember(s, &t.id, how);
    }
    let mut v = json!(t);
    for (p, c) in placed.all.iter().zip(&placed.made) {
        beside(s, p, c);
    }
    if let Some(c) = placed.made.first() {
        v["created"] = json!(c);
    }
    Ok(Json(v))
}

/// The project a folder belongs to, and the workspace of it.
pub(super) fn whose(s: &AppState, folder: &Path) -> Option<(Project, Option<String>)> {
    let f = folder.canonicalize().ok()?;
    let all = runs::families(&s.0.home).into_iter().map(|(p, _)| p);
    all.filter_map(|p| {
        let root = worktrees::root(&s.0.home, &p.repo).ok();
        if let Some(r) = root.and_then(|r| r.canonicalize().ok())
            && let Ok(rest) = f.strip_prefix(&r)
            && let Some(name) = rest.components().next()
        {
            let name = name.as_os_str().to_string_lossy().into_owned();
            return Some((usize::MAX, p, Some(name)));
        }
        let r = p.repo.canonicalize().ok()?;
        f.starts_with(&r).then(|| (r.components().count(), p, None))
    })
    .max_by_key(|(deep, ..)| *deep)
    .map(|(_, p, place)| (p, place))
}

/// The projects that folders are of, as `{id, name}`, or null.
pub(super) fn projects_of<'a>(
    s: &AppState,
    folders: impl Iterator<Item = Option<&'a Path>>,
) -> Vec<Value> {
    let mut known = std::collections::HashMap::<PathBuf, Value>::new();
    let mut of = |f: &Path| {
        if let Some(v) = known.get(f) {
            return v.clone();
        }
        let p = whose(s, f).map(|(p, _)| json!({"id": project_id(&p), "name": p.name}));
        let v = p.unwrap_or_default();
        known.insert(f.to_owned(), v.clone());
        v
    };
    folders
        .map(|f| f.map(&mut of).unwrap_or_default())
        .collect()
}

/// Goes on with a past conversation in a terminal, with its own agent and
/// model, in the folder it was in.
async fn open_session(
    State(s): State<AppState>,
    UrlPath(reference): UrlPath<String>,
    Json(size): Json<Size>,
) -> ApiResult {
    use octopus_agents::sessions::{Continuation, plan_installed};
    let m = find_session(&s, reference).await?.summary;
    if let Continuation::Reconstructed { reason } = plan_installed(&m, None) {
        return Err(ApiError::bad(reason));
    }
    let (Some(h), Some(folder)) = (m.harness, m.cwd) else {
        return Err(ApiError::bad("the session does not say where it was"));
    };
    let (p, place) = whose(&s, &folder).ok_or_else(|| {
        ApiError::bad(format!(
            "{} is in none of your projects: add it as one first",
            folder.display()
        ))
    })?;
    let b = Open {
        agent: Some(h.agent_id().to_owned()),
        model: m
            .model
            .filter(|m| octopus_agents::choices::check_model(m).is_ok()),
        resume: Some(m.native_id),
        size,
        ..Open::default()
    };
    let mut spec = with_env(&s, &p, &b, b.gets())?;
    spec.cwd = Some(plain(&folder));
    spec.place = place;
    let how = again(&s, &b, &spec)?;
    let t = s.0.terminals.open(spec)?;
    if let Some(how) = how {
        asleep::remember(&s, &t.id, how);
    }
    Ok(Json(json!(t)))
}

/// How to start an agent of this computer again after it slept. Its choices
/// are kept as they are now, not as they will be then.
fn again(s: &AppState, b: &Open, spec: &Spec) -> Result<Option<asleep::How>, ApiError> {
    let (Some(agent), true, Some(folder)) = (&b.agent, spec.here, &spec.cwd) else {
        return Ok(None);
    };
    let now = settings::load(&s.0.home).map_err(ApiError::bad)?;
    let now = now.get(agent).cloned().unwrap_or_default();
    let usual = now.clone();
    let account = settings::account_var(agent).and_then(|v| {
        let own = spec.env.iter().rev().find(|(k, _)| k == v);
        own.map(|(k, d)| (k.clone(), PathBuf::from(d)))
    });
    Ok(Some(asleep::How {
        agent: agent.clone(),
        model: b.model.clone().or(now.model),
        effort: b.effort.clone().or(now.effort),
        permissions: b.permissions.or(now.permissions),
        team: b.team,
        memory_mb: b.memory_mb,
        folder: folder.clone(),
        account,
        inside: spec.inside.clone(),
        usual,
    }))
}

/// A program on this computer with what the user gives it.
pub(super) fn with_env(s: &AppState, p: &Project, b: &Open, gets: For) -> Result<Spec, ApiError> {
    let mut spec = here(s, p, b)?;
    let given =
        secrets::env(&p.state_dir, s.0.keys.as_ref(), gets, Place::Here).map_err(ApiError::bad)?;
    spec.env
        .extend(given.into_iter().map(|(k, v)| (k, v.into())));
    spec.also_on_path = with_octopus(&s.0.exe);
    // An agent runs as the account the user chose for it (ADR-044).
    if let Some(a) = &b.agent {
        // Inside WSL it is whoever signed in there.
        if spec.inside.is_none() {
            spec.env
                .extend(settings::launch_env(&s.0.home, a).map_err(ApiError::bad)?);
        }
        // What it calls to say how it does finds its way back with this.
        spec.env
            .push(("OCTOPUS_HOME".into(), s.0.home.clone().into()));
    }
    if b.team {
        as_team(s, &mut spec)?;
        spec.team = true;
    }
    if spec.kind == WSL || spec.inside.is_some() {
        // Only the variables this names go from Windows into WSL, and back
        // to what is called there.
        let mut names = vec!["OCTOPUS_TERMINAL".to_owned()];
        names.extend(spec.env.iter().map(|(k, _)| k.clone()));
        names.extend(std::env::var("WSLENV").ok().filter(|v| !v.is_empty()));
        spec.env.push(("WSLENV".into(), names.join(":").into()));
    }
    Ok(spec)
}

/// The one agent that starts others as panes.
const TEAMS: &str = "claude";

/// A shell that reads the commands an agent writes for one.
pub(super) fn for_commands() -> Option<String> {
    let ids = ["bash", "git-bash", "zsh", "sh"];
    let there = shells();
    ids.iter()
        .find(|id| there.iter().any(|s| s.id == **id))
        .map(|id| (*id).to_owned())
}

/// What the lead of a team and each of it have: a `tmux` that is Octopus.
pub(super) fn as_team(s: &AppState, spec: &mut Spec) -> Result<(), ApiError> {
    let dir = plain(&s.0.home.join("team-bin"));
    let exe = plain(&s.0.exe).display().to_string();
    // Shells of Windows read these too, and take only this kind of slash.
    let quoted = if cfg!(windows) {
        exe.replace('\\', "/")
    } else {
        exe.replace('\'', r"'\''")
    };
    put(
        &dir.join("tmux"),
        &format!("#!/bin/sh\nexec '{quoted}' tmux \"$@\"\n"),
    )?;
    if cfg!(windows) {
        put(&dir.join("tmux.cmd"), &format!("@\"{exe}\" tmux %*\r\n"))?;
    }
    let mut set = |k: &str, v: OsString| spec.env.push((k.to_owned(), v));
    set("CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS", "1".into());
    set("TMUX", format!("octopus,{},0", std::process::id()).into());
    if !spec.env.iter().any(|(k, _)| k == "OCTOPUS_HOME") {
        spec.env
            .push(("OCTOPUS_HOME".into(), s.0.home.clone().into()));
    }
    said::put_program(s, &dir)?;
    spec.first_on_path = Some(dir);
    Ok(())
}

/// Writes a program the user can run, unless it is there: it may be running.
pub(super) fn put(file: &Path, text: &str) -> Result<(), ApiError> {
    if std::fs::read_to_string(file).is_ok_and(|t| t == text) {
        return Ok(());
    }
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d).map_err(ApiError::internal)?;
    }
    std::fs::write(file, text).map_err(ApiError::internal)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o700))
            .map_err(ApiError::internal)?;
    }
    Ok(())
}

/// Terminals that belong to their workspace and end with it.
pub(super) const BESIDE: &str = "beside";

/// Opens the terminals the workspace file names for a new workspace. Its
/// agent starts whether they do or not: one that fails says so in the inbox.
pub(super) fn beside(s: &AppState, p: &Project, made: &worktrees::Created) {
    let name = &made.workspace.name;
    let machine = lanes::machine_of(p, name).ok().flatten();
    for t in &made.terminals {
        let title = t.title.clone().unwrap_or_else(|| t.command.clone());
        let spec = match &machine {
            Some(m) => on_host(s, p, &m.host, &Open::default()),
            None => with_env(s, p, &Open::default(), For::User),
        };
        let opened = spec.and_then(|mut spec| {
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

/// Where `octopus` is, for terminals: it can be run in each, also where
/// only the app is installed.
pub(super) fn with_octopus(exe: &Path) -> Option<PathBuf> {
    let named = exe.file_stem().is_some_and(|n| n == "octopus");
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
pub(super) fn start(
    a: &AgentSpec,
    prompt: Option<&str>,
    on_line: bool,
) -> (Vec<String>, Option<String>) {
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

fn here(s: &AppState, p: &Project, b: &Open) -> Result<Spec, ApiError> {
    let mut spec = Spec {
        owner: project_id(p),
        title: String::new(),
        kind: String::new(),
        program: PathBuf::new(),
        args: Vec::new(),
        cwd: Some(plain(&p.repo)),
        env: Vec::new(),
        without: octopus_tools::given_names(),
        size: b.size,
        prefill: None,
        submit: false,
        also_on_path: None,
        memory_limit: b.memory()?,
        here: true,
        host: None,
        inside: None,
        place: None,
        team: false,
        lead: None,
        first_on_path: None,
        agent: None,
        session: None,
    };
    if let (Some(id), Some(d)) = (&b.agent, b.inside()) {
        let sh = distribution(d)?;
        if b.team || spec.memory_limit.is_some() {
            return Err(ApiError::bad(
                "an agent in WSL can neither be limited nor start a team",
            ));
        }
        let how = choices::allowed(s, id, b.told())?;
        let given = wsl::Given {
            how: how.args,
            resume: b.resume.as_deref(),
            prompt: b.prompt.as_deref(),
        };
        wsl::agent(s, p, agent(id)?, &sh, given, &mut spec)?;
        spec.title = format!("{} in {d}", spec.title);
        spec.inside = Some(d.to_owned());
        return Ok(spec);
    }
    if let Some(id) = &b.agent {
        let a = agent(id)?;
        let exe = interface(a)
            .ok_or_else(|| ApiError::bad(format!("{} is not installed here", a.name)))?;
        let l = shim::launch(&exe);
        let how = choices::allowed(s, id, b.told())?;
        // cmd.exe would read a prompt on its command line as more commands.
        let (args, prefill) = start(a, b.prompt.as_deref(), !l.batch);
        let tells = said::tells(s, p, a.id, l.batch);
        let servers = super::mcp::given(s, &project_id(p), a.id, &tells.settings, l.batch)?;
        if tells != said::Tells::default() {
            spec.first_on_path = Some(said::folder(s));
        }
        let goes_on = match &b.resume {
            Some(id) => octopus_agents::sessions::resume_args(a.id, id)
                .ok_or_else(|| ApiError::bad(format!("{} cannot go on with it", a.name)))?,
            None => Vec::new(),
        };
        // Else it keeps its teammates to itself. On Windows it always does.
        let split = (b.team && !cfg!(windows)).then_some(["--teammate-mode", "auto"]);
        let alone = octopus_agents::choices::alone(&s.0.home, a)
            .filter(|f| octopus_agents::choices::knows(&exe, f));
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
        spec.args.extend(
            l.prefix
                .into_iter()
                .chain(servers.args)
                .chain(tells.args)
                .chain(split.into_iter().flatten().map(str::to_owned))
                .chain(how.args)
                .chain(goes_on)
                .chain(alone.map(str::to_owned))
                .chain(args)
                .map(OsString::from),
        );
        spec.env = servers
            .env
            .into_iter()
            .map(|(k, v)| (k, v.into()))
            .collect();
        spec.prefill = prefill;
        spec.title = a.name.to_owned();
        spec.kind = "agent".into();
        spec.agent = Some(a.id.to_owned());
        spec.session = b.resume.clone();
        return Ok(spec);
    }
    let sh = shells()
        .into_iter()
        .find(|x| b.shell.as_deref().is_none_or(|id| id == x.id))
        .ok_or_else(|| ApiError::bad("that shell is not on this computer"))?;
    if sh.wsl && (b.admin || spec.memory_limit.is_some()) {
        return Err(ApiError::bad(
            "what runs in WSL can be neither limited nor made administrator from here",
        ));
    }
    spec.program = sh.program;
    spec.args = sh.args.into_iter().map(OsString::from).collect();
    spec.title = sh.name;
    spec.inside = sh.id.strip_prefix(IN_WSL).map(str::to_owned);
    spec.kind = if sh.wsl { WSL } else { "shell" }.into();
    if b.admin {
        if spec.memory_limit.is_some() {
            return Err(ApiError::bad(
                "an administrator's programs cannot be limited",
            ));
        }
        let sudo = detect::which("sudo")
            .filter(|_| admin() == Admin::Ready)
            .ok_or_else(|| {
                ApiError::bad("turn on `sudo` in the developer settings of Windows, set to inline")
            })?;
        as_admin(&mut spec, sudo);
    }
    Ok(spec)
}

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

/// `octopus environment setup` in a terminal: the user sees each command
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
        env: vec![("OCTOPUS_HOME".into(), s.0.home.clone().into())],
        without: Vec::new(),
        size,
        prefill: None,
        submit: false,
        also_on_path: None,
        memory_limit: None,
        // The setup itself runs on the machine.
        here: b.host.is_none(),
        host: b.host.clone(),
        inside: None,
        place: None,
        team: false,
        lead: None,
        first_on_path: None,
        agent: None,
        session: None,
    })
}

/// A shell or agent on a machine: in the project's folder there, when the
/// project is on it.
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
        let how = choices::allowed(s, id, b.told())?;
        let (rest, text) = start(a, b.prompt.as_deref(), true);
        // A login shell, since that is where most are put on the PATH.
        args.extend(["--", "sh", "-lc", "exec \"$@\"", "sh", name].map(str::to_owned));
        args.extend(how.args);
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
        env: s
            .0
            .ssh
            .env()
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .chain([("OCTOPUS_HOME".into(), s.0.home.clone().into())])
            .collect(),
        without: Vec::new(),
        size: b.size,
        prefill,
        submit: false,
        also_on_path: None,
        memory_limit: limit,
        here: false,
        host: Some(host.to_owned()),
        inside: None,
        place: None,
        team: false,
        lead: None,
        first_on_path: None,
        agent: b.agent.clone(),
        session: None,
    })
}

/// A folder as programs expect it: several, cmd.exe among them, cannot
/// start in one written with Windows' long-path prefix.
pub(super) fn plain(p: &Path) -> PathBuf {
    match p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if !rest.starts_with("UNC\\") => rest.into(),
        _ => p.to_owned(),
    }
}

pub(super) fn owned(s: &AppState, id: &str, terminal: &str) -> Result<(), ApiError> {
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
    tokio::task::spawn_blocking(move || {
        let before = super::closed::terminal(&s, &terminal);
        s.0.terminals.close(&terminal)?;
        if let Some(b) = before {
            super::closed::done(&s, &b);
        }
        super::chats::let_go(&s);
        Ok::<_, octopus_terminal::TerminalError>(())
    })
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
    fn a_windows_path_is_found_in_wsl() {
        assert_eq!(
            in_wsl(r"C:\Users\m e\a.png").as_deref(),
            Some("/mnt/c/Users/m e/a.png")
        );
        for other in [r"\\server\share\a", "/home/a", "ab:\\x", ""] {
            assert_eq!(in_wsl(other), None, "{other}");
        }
    }

    #[test]
    fn each_shell_has_an_id_of_its_own_and_a_program() {
        let all = shells();
        assert!(!all.is_empty());
        for (i, s) in all.iter().enumerate() {
            assert!(s.program.is_file(), "{}", s.id);
            assert!(all[..i].iter().all(|o| o.id != s.id), "{}", s.id);
            assert_eq!(s.wsl, s.id.starts_with("wsl:"));
        }
        assert!(cfg!(windows) || admin() == Admin::None);
    }

    #[test]
    fn an_administrator_shell_goes_through_sudo() {
        let mut spec = Spec {
            owner: "p".into(),
            title: "Command Prompt".into(),
            kind: "shell".into(),
            program: "cmd.exe".into(),
            args: vec!["/k".into()],
            cwd: None,
            env: Vec::new(),
            without: Vec::new(),
            size: Size { cols: 80, rows: 24 },
            prefill: None,
            submit: false,
            also_on_path: None,
            memory_limit: None,
            here: true,
            host: None,
            inside: None,
            place: None,
            team: false,
            lead: None,
            first_on_path: None,
            agent: None,
            session: None,
        };
        as_admin(&mut spec, "sudo.exe".into());
        assert_eq!(spec.program, Path::new("sudo.exe"));
        assert_eq!(spec.args, ["--inline", "cmd.exe", "/k"]);
        assert_eq!(spec.title, "Command Prompt (administrator)");
    }
}
