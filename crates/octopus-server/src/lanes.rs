//! Agents side by side, each in its own workspace, and their work landing in
//! the project (ADR-054). What collides is put to the agent whose work it
//! is, in its own terminal, and landed once it settled it; the user sees no
//! conflict to solve.

use std::time::Duration;

use octopus_connect::Programs;
use octopus_connect::landing::{Landing, Lane, Lanes};
use octopus_core::inbox::{Entry, Kind, Source};
use octopus_core::workspace_machines::{self, Phase, Rented};
use octopus_core::{notes, together, worktrees};

use super::*;

/// How often an agent is asked in vain before the user is.
const ASKS: u32 = 3;
const ANSWER: Duration = Duration::from_secs(45 * 60);
const LOOK: Duration = Duration::from_secs(3);
/// The same, on a machine.
const LOOK_AWAY: Duration = Duration::from_secs(15);

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/workspace-file", get(workspace_file))
        .route("/projects/{id}/workspace-file/trust", post(trust))
        .route("/projects/{id}/lanes", get(show).post(create))
        .route("/projects/{id}/branches", get(branches))
        .route("/projects/{id}/lanes/{name}/land", post(land))
        .route("/projects/{id}/lanes/{name}/remove", post(remove))
        .route(
            "/projects/{id}/lanes/{name}/machine/{action}",
            post(machine_action),
        )
}

/// How the landing of one workspace goes.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Step {
    /// `landing`, `asked` (its agent), `landed`, `nothing`, `clash`,
    /// `failed` or `stopped`.
    pub phase: &'static str,
    pub detail: String,
    /// What to tell its agent, when no agent is there to be told.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    pub at: chrono::DateTime<chrono::Utc>,
}

impl Step {
    fn under_way(&self) -> bool {
        matches!(self.phase, "landing" | "asked")
    }
}

fn set(s: &AppState, p: &Project, name: &str, phase: &'static str, detail: String) {
    put(s, p, name, phase, detail, None);
}

fn put(
    s: &AppState,
    p: &Project,
    name: &str,
    phase: &'static str,
    detail: String,
    prompt: Option<String>,
) {
    let step = Step {
        phase,
        detail,
        prompt,
        at: chrono::Utc::now(),
    };
    if let Ok(mut all) = s.0.landings.lock() {
        all.insert((p.id(), name.to_owned()), step);
    }
}

/// The landings that ended, for the inbox.
pub(super) fn ended(s: &AppState, projects: &[Project]) -> Vec<Entry> {
    let all = s.0.landings.lock().map(|l| l.clone()).unwrap_or_default();
    all.into_iter()
        .filter_map(|((id, name), step)| {
            let p = projects.iter().find(|p| p.id() == id)?;
            let kind = match step.phase {
                "landed" => Kind::Done,
                "clash" | "failed" | "stopped" => Kind::NeedsYou,
                _ => return None,
            };
            Some(Entry {
                id: format!("workspace:{id}:{name}:{}", step.at.timestamp_millis()),
                project: id,
                project_name: p.name.clone(),
                kind,
                source: Source::Workspace,
                of: name.clone(),
                bot: None,
                title: match kind {
                    Kind::Done => format!("{name} landed"),
                    _ => format!("{name} has not landed"),
                },
                detail: step.detail,
                at: step.at,
                read: false,
                muted: false,
            })
        })
        .collect()
}

/// The project the user has of `repo`.
pub(super) fn of_repo(s: &AppState, repo: &Path) -> Result<Project, ApiError> {
    let dir = octopus_core::home::project_state_dir(&s.0.home, repo);
    let id = dir.file_name().map(|n| n.to_string_lossy().into_owned());
    project(s, &id.unwrap_or_default())
}

/// The projects work in `name` is in, the one that leads first. Work over
/// several is landed, removed and spoken of as one (ADR-059).
pub(super) fn all_of(s: &AppState, p: &Project, name: &str) -> Result<Vec<Project>, ApiError> {
    match together::find(&s.0.home, &p.repo, name).map_err(ApiError::bad)? {
        Some(t) => t.members.iter().map(|m| of_repo(s, &m.repo)).collect(),
        None => Ok(vec![p.clone()]),
    }
}

/// The project that leads work in `name`.
pub(super) fn lead(s: &AppState, p: &Project, name: &str) -> Result<Project, ApiError> {
    let all = all_of(s, p, name)?;
    Ok(all.into_iter().next().unwrap_or_else(|| p.clone()))
}

/// Where an agent in workspace `name` works: with several repositories, the
/// folder they are all in.
pub(super) async fn work_folder(
    s: &AppState,
    p: &Project,
    name: &str,
) -> Result<PathBuf, ApiError> {
    match together::find(&s.0.home, &p.repo, name).map_err(ApiError::bad)? {
        Some(t) => Ok(t.folder(&s.0.home)),
        None => review::folder(s, p, Some(name)).await,
    }
}

/// The machine workspace `name` has for itself.
pub(super) fn machine_of(p: &Project, name: &str) -> Result<Option<Rented>, ApiError> {
    let all = workspace_machines::load(&p.state_dir).map_err(ApiError::bad)?;
    Ok(all.into_iter().find(|r| r.workspace == name))
}

/// `octopus workspace machine …`, which does all that is done with one.
pub(super) async fn on_machine(
    s: &AppState,
    p: &Project,
    action: &str,
    name: &str,
    more: &[&str],
) -> ApiResult {
    let mut args = vec![
        "workspace".to_owned(),
        "machine".into(),
        action.into(),
        "--json".into(),
        format!("--repo={}", p.repo.display()),
    ];
    args.extend(more.iter().map(|a| (*a).to_owned()));
    args.extend(["--".to_owned(), name.to_owned()]);
    if let Ok(mut all) = s.0.brought.lock() {
        all.insert((p.id(), name.to_owned()), std::time::Instant::now());
    }
    cloud::octopus(s, args, Vec::new()).await
}

/// Starts making the machine `recipe` for workspace `name`, which takes
/// minutes. It is on the list once this returns.
pub(super) async fn begin_machine(
    s: &AppState,
    p: &Project,
    name: &str,
    recipe: &str,
) -> Result<tokio::task::JoinHandle<Result<(), ApiError>>, ApiError> {
    let args = [
        "workspace",
        "machine",
        "create",
        "--json",
        &format!("--repo={}", p.repo.display()),
        "--",
        name,
        recipe,
    ];
    let args = args.map(str::to_owned).to_vec();
    let to = s.clone();
    let made = tokio::spawn(async move { cloud::octopus(&to, args, Vec::new()).await.map(drop) });
    for _ in 0..100 {
        if made.is_finished() || machine_of(p, name)?.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(made)
}

/// Brings the work of machines here now and then, so that what is shown of
/// their workspaces is not old. What fails is said when it matters.
fn bring_near(s: &AppState, p: &Project, all: &[Rented]) {
    const NOW_AND_THEN: Duration = Duration::from_secs(30);
    for r in all.iter().filter(|r| r.phase == Phase::Ready) {
        let key = (p.id(), r.workspace.clone());
        let old =
            s.0.brought
                .lock()
                .is_ok_and(|b| b.get(&key).is_none_or(|at| at.elapsed() > NOW_AND_THEN));
        let landing =
            s.0.landings
                .lock()
                .is_ok_and(|l| l.get(&key).is_some_and(Step::under_way));
        if old && !landing {
            let (s, p, name) = (s.clone(), p.clone(), r.workspace.clone());
            if let Ok(mut b) = s.0.brought.lock() {
                b.insert(key, std::time::Instant::now());
            }
            tokio::spawn(async move { on_machine(&s, &p, "get", &name, &[]).await });
        }
    }
}

#[derive(Deserialize)]
struct MachineAction {
    #[serde(default)]
    force: bool,
}

async fn machine_action(
    State(s): State<AppState>,
    UrlPath((id, name, action)): UrlPath<(String, String, String)>,
    Json(b): Json<MachineAction>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let r = machine_of(&p, &name)?
        .ok_or_else(|| ApiError::missing(format!("{name} has no machine of its own")))?;
    let stops = matches!(action.as_str(), "suspend" | "destroy");
    if !stops && !matches!(action.as_str(), "resume" | "get" | "forget") {
        return Err(ApiError::missing("suspend, resume, destroy, forget or get"));
    }
    if stops {
        let there = |t: &octopus_terminal::Info| {
            t.running && t.kind != terminal::BESIDE && t.host.as_ref() == Some(&r.host)
        };
        if let Some(t) = s.0.terminals.list().iter().find(|t| there(t)) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!("{} still runs there; close it first", t.title),
            ));
        }
        terminal::end_beside(&s, &p, &name).await;
    }
    let force: &[&str] = if b.force && action == "destroy" {
        &["--force"]
    } else {
        &[]
    };
    on_machine(&s, &p, &action, &name, force).await
}

/// The lanes as the app is told of them: which project each repository of a
/// task is.
fn told(s: &AppState, all: &[Lane]) -> Value {
    let mut v = json!(all);
    for l in v.as_array_mut().into_iter().flatten() {
        let members = l["together"]["members"].as_array_mut();
        for m in members.into_iter().flatten() {
            let repo = PathBuf::from(m["repo"].as_str().unwrap_or_default());
            if let Ok(p) = of_repo(s, &repo) {
                m["project"] = json!(p.id());
                m["name"] = json!(p.name);
            }
        }
    }
    v
}

async fn show(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let programs = Programs::on_path();
    let lanes = Lanes {
        programs: &programs,
        home: &s.0.home,
        repo: &p.repo,
    };
    let mut landings: serde_json::Map<String, Value> =
        s.0.landings
            .lock()
            .map_err(ApiError::internal)?
            .iter()
            .filter(|((of, _), _)| *of == id)
            .map(|((_, n), step)| (n.clone(), json!(step)))
            .collect();
    let machines = workspace_machines::seen(&p.state_dir).unwrap_or_default();
    bring_near(&s, &p, &machines);
    let mut notes = serde_json::Map::new();
    let terminals = s.0.terminals.list().into_iter().map(|t| (t.owner, t.id));
    let chats = chats::heads(&s)
        .into_iter()
        .map(|h| (h.about.owner, h.about.id));
    for (_, on) in terminals.chain(chats).filter(|(owner, _)| *owner == id) {
        if let Some(n) = notes::read(&s.0.home, &notes::On::Terminal(on.clone())) {
            notes.insert(on, json!(n));
        }
    }
    // A folder without git has no workspaces, which is no fault.
    match lanes.look().await {
        Ok(all) => {
            let there: Vec<&str> = all.iter().map(|l| l.name.as_str()).collect();
            // Work that another project leads lands from there.
            for l in all.iter().filter(|l| l.together.is_some()) {
                let from = lead(&s, &p, &l.name)?.id();
                let step = s.0.landings.lock().map_err(ApiError::internal)?;
                if let Some(step) = step.get(&(from, l.name.clone())) {
                    landings.insert(l.name.clone(), json!(step));
                }
            }
            let races = races::current(&s, &p, &there)?;
            if let Ok(root) = worktrees::root(&s.0.home, &p.repo) {
                for n in &there {
                    let on = notes::On::workspace(&root, n);
                    if let Some(note) = on.and_then(|on| notes::read(&s.0.home, &on)) {
                        notes.insert((*n).to_owned(), json!(note));
                    }
                }
            }
            Ok(Json(
                json!({ "lanes": told(&s, &all), "landings": landings, "races": races,
                    "notes": notes, "machines": machines }),
            ))
        }
        Err(t) => Ok(Json(
            json!({ "lanes": [], "landings": landings, "notes": notes, "unavailable": t.to_string() }),
        )),
    }
}

/// A name that is taken until this is dropped, so that agents started at the
/// same moment do not all get the same one.
pub(super) struct Name {
    s: AppState,
    name: String,
    keys: Vec<(String, String)>,
}

impl Name {
    pub fn as_str(&self) -> &str {
        &self.name
    }
}

impl Drop for Name {
    fn drop(&mut self) {
        if let Ok(mut taken) = self.s.0.names.lock() {
            for k in &self.keys {
                taken.remove(k);
            }
        }
    }
}

/// A name nobody has yet: `claude-2`. Keep it until the workspace is there.
pub(super) async fn free_name(s: &AppState, p: &Project, like: &str) -> Result<Name, ApiError> {
    free_in(s, std::slice::from_ref(p), like).await
}

/// One that is free in each of `projects`.
pub(super) async fn free_in(
    s: &AppState,
    projects: &[Project],
    like: &str,
) -> Result<Name, ApiError> {
    let (mut all, mut roots, mut branches) = (Vec::new(), Vec::new(), String::new());
    for p in projects {
        all.extend(
            worktrees::list(&s.0.home, &p.repo)
                .await
                .map_err(ApiError::bad)?,
        );
        roots.push(worktrees::root(&s.0.home, &p.repo).map_err(ApiError::bad)?);
        let its = octopus_tools::diff::git_output(
            &p.repo,
            None,
            &["branch", "--list", "--format=%(refname:short)"],
            Duration::from_secs(30),
        )
        .await;
        if let Ok(o) = its {
            branches.push_str(&String::from_utf8_lossy(&o.stdout));
            branches.push('\n');
        }
    }
    let mut taken = s.0.names.lock().map_err(ApiError::internal)?;
    let name = (1..1000)
        .map(|n| format!("{like}-{n}"))
        .find(|n| {
            // A branch kept from an earlier one holds work. The folder is
            // looked for last: one made since the list was read is there.
            all.iter().all(|w| w.name != *n)
                && projects
                    .iter()
                    .all(|p| !taken.contains(&(p.id(), n.clone())))
                && !branches
                    .lines()
                    .any(|b| b == n || b.ends_with(&format!("/{n}")))
                && roots.iter().all(|r| !r.join(n).exists())
                && !together::taken(&s.0.home, n)
        })
        .ok_or_else(|| ApiError::bad("there are too many workspaces"))?;
    let keys: Vec<_> = projects.iter().map(|p| (p.id(), name.clone())).collect();
    taken.extend(keys.iter().cloned());
    drop(taken);
    Ok(Name {
        s: s.clone(),
        name,
        keys,
    })
}

#[derive(Deserialize)]
struct New {
    name: String,
    from: Option<String>,
    /// A branch that is there, to go on with instead.
    branch: Option<String>,
}

async fn create(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<New>,
) -> ApiResult {
    let p = project(&s, &id)?;
    if b.from.is_some() && b.branch.is_some() {
        return Err(ApiError::bad(
            "a workspace goes on with a branch or starts from one, not both",
        ));
    }
    let how = match b.branch.as_deref() {
        Some(on) => worktrees::Begin::On(on),
        None => worktrees::Begin::New(b.from.as_deref()),
    };
    let c = worktrees::begin(&s.0.home, &p.repo, &b.name, how)
        .await
        .map_err(ApiError::bad)?;
    terminal::beside(&s, &p, &c);
    Ok(Json(json!(c)))
}

/// The branches a new workspace can go on with.
async fn branches(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let all = worktrees::free_branches(&p.repo).await;
    Ok(Json(json!(all.map_err(ApiError::bad)?)))
}

/// What the project's workspace file would run, and whether it may.
async fn workspace_file(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let (c, text) = worktrees::load(&p.repo).map_err(ApiError::bad)?;
    Ok(Json(json!({
        "file": worktrees::FILE, "acts": c.acts(), "setup": c.setup, "archive": c.archive,
        "checks": c.checks, "terminals": c.terminals, "issue_task": c.issue_task,
        "machines": c.machines,
        "trusted": worktrees::trusted(&s.0.home, &p.repo, &text),
        "digest": octopus_tools::sha256_hex(&text),
    })))
}

#[derive(Deserialize)]
struct Trust {
    /// Of the file the user was shown: a changed one is not trusted.
    digest: String,
}

async fn trust(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Trust>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let (_, text) = worktrees::load(&p.repo).map_err(ApiError::bad)?;
    if octopus_tools::sha256_hex(&text) != b.digest {
        return Err(ApiError::bad(format!(
            "{} has changed since you read it; look at it again",
            worktrees::FILE
        )));
    }
    worktrees::trust(&s.0.home, &p.repo, &text).map_err(ApiError::internal)?;
    Ok(Json(json!({ "trusted": true })))
}

#[derive(Deserialize)]
struct Remove {
    /// Also with work in it that is nowhere else.
    #[serde(default)]
    force: bool,
}

async fn remove(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
    Json(b): Json<Remove>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let inside = s.0.terminals.list();
    let all = all_of(&s, &p, &name)?;
    for p in &all {
        let id = p.id();
        if inside
            .iter()
            .filter(|t| t.running && t.kind != terminal::BESIDE)
            .any(|t| t.owner == id && t.place.as_deref() == Some(&name))
            || runs::busy_in(&s, &id, &name)
            || chats::places(&s, &id).contains(&name)
        {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!("something still runs in {name}; close it first"),
            ));
        }
    }
    let machine = machine_of(&p, &name)?;
    if machine.as_ref().is_some_and(|m| m.phase == Phase::Ready) && !b.force {
        // Whether it holds work of its own is seen here.
        on_machine(&s, &p, "get", &name, &[]).await.map(drop)?;
    }
    for p in &all {
        terminal::end_beside(&s, p, &name).await;
        // While one is in the folder, Windows does not let it go.
        chats::rest_in(&s, &p.id(), &name).await;
    }
    let r = worktrees::remove(&s.0.home, &p.repo, &name, false, b.force)
        .await
        .map_err(ApiError::bad)?;
    for p in &all {
        forget(&s, p, &name);
        asleep::forget_in(&s, &p.id(), &name);
        chats::close_in(&s, &p.id(), &name).await;
        s.0.browsers.forget(&p.id(), Some(&name)).await;
    }
    if machine.is_some() {
        on_machine(&s, &p, "destroy", &name, &["--force"])
            .await
            .map(drop)
            .map_err(|ApiError(c, why)| {
                ApiError(
                    c,
                    format!("{name} is gone here, but its machine is still there: {why}"),
                )
            })?;
    }
    Ok(Json(json!(r)))
}

#[derive(Deserialize)]
struct Land {
    message: Option<String>,
}

async fn land(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
    Json(b): Json<Land>,
) -> ApiResult {
    let p = project(&s, &id)?;
    if !worktrees::list(&s.0.home, &p.repo)
        .await
        .map_err(ApiError::bad)?
        .iter()
        .any(|w| w.name == name)
    {
        return Err(ApiError::missing(format!("no workspace `{name}`")));
    }
    let p = lead(&s, &p, &name)?;
    begin(&s, &p, &name)?;
    tokio::spawn(bring_in(s.clone(), p, name, b.message));
    Ok(Json(json!({ "phase": "landing" })))
}

/// Marks `name` as landing, if it can: nobody works there and it is not
/// landing yet.
pub(super) fn begin(s: &AppState, p: &Project, name: &str) -> Result<(), ApiError> {
    if all_of(s, p, name)?
        .iter()
        .any(|p| runs::busy_in(s, &p.id(), name))
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("the run in {name} is still at work"),
        ));
    }
    let mut all = s.0.landings.lock().map_err(ApiError::internal)?;
    let key = (p.id(), name.to_owned());
    if all.get(&key).is_some_and(Step::under_way) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("{name} is already landing"),
        ));
    }
    let step = Step {
        phase: "landing",
        detail: "Merging it with the newest project and running the checks".into(),
        prompt: None,
        at: chrono::Utc::now(),
    };
    all.insert(key, step);
    Ok(())
}

/// Whether the last landing of `name` brought it in.
pub(super) fn landed(s: &AppState, p: &Project, name: &str) -> bool {
    s.0.landings.lock().is_ok_and(|l| {
        l.get(&(p.id(), name.to_owned()))
            .is_some_and(|x| x.phase == "landed")
    })
}

/// Shows `detail` with workspace `name`, as something to look at.
pub(super) fn say(s: &AppState, p: &Project, name: &str, detail: String) {
    set(s, p, name, "stopped", detail);
}

/// `name` is gone, and so is what was said of it.
pub(super) fn forget(s: &AppState, p: &Project, name: &str) {
    if let Ok(mut all) = s.0.landings.lock() {
        all.remove(&(p.id(), name.to_owned()));
    }
}

/// Lands `name`, asking its agent to settle what collides.
pub(super) async fn bring_in(s: AppState, p: Project, name: String, message: Option<String>) {
    let programs = Programs::on_path();
    let lanes = Lanes {
        programs: &programs,
        home: &s.0.home,
        repo: &p.repo,
    };
    let mut asked = 0;
    let away = matches!(machine_of(&p, &name), Ok(Some(_)));
    loop {
        if away && let Err(ApiError(_, why)) = on_machine(&s, &p, "get", &name, &[]).await {
            return set(&s, &p, &name, "stopped", why);
        }
        let came = lanes.land(&name, message.as_deref()).await;
        // Whatever came of it, the machine goes on from the same commits.
        if away && let Err(ApiError(_, why)) = on_machine(&s, &p, "put", &name, &[]).await {
            let landed = matches!(came, Ok(Landing::Landed { .. }));
            let why = if landed {
                format!("It landed. {why}")
            } else {
                why
            };
            return set(&s, &p, &name, "stopped", why);
        }
        let (phase, detail, prompt) = match came {
            Err(t) => return set(&s, &p, &name, "stopped", t.to_string()),
            Ok(Landing::Nothing) => {
                let d = "It holds nothing the project does not have".into();
                return set(&s, &p, &name, "nothing", d);
            }
            Ok(Landing::Landed {
                branch,
                files,
                checks_skipped,
                also,
                beside,
                ..
            }) => {
                let mut d = match files.len() {
                    1 => format!("1 file is now on {branch}"),
                    n => format!("{n} files are now on {branch}"),
                };
                if !also.is_empty() {
                    d.push_str(&format!(", also in {}", also.join(", ")));
                }
                if !beside.is_empty() {
                    let it = beside.join(", ");
                    d.push_str(&format!(". Outside the projects, so not landed: {it}"));
                }
                if checks_skipped {
                    d.push_str(". Its checks did not run: the workspace file is not trusted");
                }
                return set(&s, &p, &name, "landed", d);
            }
            Ok(Landing::Clash { files, prompt }) => (
                "clash",
                format!("Other work changed the same places in {}", files.join(", ")),
                prompt,
            ),
            Ok(Landing::Failed { check, prompt, .. }) => (
                "failed",
                format!("With the newest project in it, `{check}` fails"),
                prompt,
            ),
        };
        let its = s.0.terminals.list().into_iter().find(|t| {
            (t.running || t.asleep)
                && t.kind == "agent"
                && t.owner == p.id()
                && t.place.as_ref() == Some(&name)
        });
        let before = lanes.head(&name).await.ok();
        // What it is asked to merge.
        let newest = match lanes.newest(&name).await {
            Ok(n) => n,
            Err(t) => return set(&s, &p, &name, "stopped", t.to_string()),
        };
        // One that talks in the app is asked there, where the user sees it.
        if its.is_none()
            && asked < ASKS
            && let Some(chat) = chats::last_in(&s, &p.id(), &name)
        {
            asked += 1;
            let d = format!("{detail}. Its agent is bringing it up to date");
            set(&s, &p, &name, "asked", d);
            let done = chats::ask(&chat, prompt.clone(), ANSWER).await;
            let settled = matches!(lanes.ready(&name, &newest).await, Ok(Some(_)));
            if done && (phase == "failed" || settled) {
                if phase == "clash" {
                    asked = 0;
                }
                set(&s, &p, &name, "landing", "Trying again".into());
                continue;
            }
            let d = format!("{detail}. Its agent did not settle it");
            return put(&s, &p, &name, phase, d, Some(prompt));
        }
        // One that works without a terminal is asked in a run of its own.
        if its.is_none()
            && asked < ASKS
            && let Some(run) = ask_again(&s, &p, &name, &prompt).await
        {
            asked += 1;
            let d = format!("{detail}. Its agent is bringing it up to date");
            set(&s, &p, &name, "asked", d);
            wait_run(&s, &run).await;
            let settled = matches!(lanes.ready(&name, &newest).await, Ok(Some(_)));
            if phase == "failed" || settled {
                // Whoever lands next can collide with it anew. That is not
                // one more time in vain.
                if phase == "clash" {
                    asked = 0;
                }
                set(&s, &p, &name, "landing", "Trying again".into());
                continue;
            }
            let d = format!("{detail}. Its agent did not settle it");
            return put(&s, &p, &name, phase, d, Some(prompt));
        }
        let told = match &its {
            Some(t) if asked < ASKS && t.asleep => {
                let size = octopus_terminal::Size::default();
                asleep::wake(&s, &t.id, size, Some(&prompt)).await.is_ok()
            }
            Some(t) if asked < ASKS => s.0.terminals.say(&t.id, &prompt).await.is_ok(),
            _ => false,
        };
        if !told {
            return put(&s, &p, &name, phase, detail, Some(prompt));
        }
        asked += 1;
        set(
            &s,
            &p,
            &name,
            "asked",
            format!("{detail}. Its agent is bringing it up to date"),
        );
        let until = tokio::time::Instant::now() + ANSWER;
        loop {
            tokio::time::sleep(if away { LOOK_AWAY } else { LOOK }).await;
            // In the middle of a merge it fails, and is asked again.
            if away {
                let _ = on_machine(&s, &p, "get", &name, &[]).await;
            }
            if let Ok(Some(now)) = lanes.ready(&name, &newest).await
                && Some(&now) != before.as_ref()
            {
                break;
            }
            let there = its
                .as_ref()
                .and_then(|t| s.0.terminals.info(&t.id).ok())
                .is_some_and(|t| t.running);
            if !there || tokio::time::Instant::now() > until {
                let why = if there {
                    "Its agent did not settle it in time"
                } else {
                    "Its agent ended before it was settled"
                };
                let d = format!("{detail}. {why}");
                return put(&s, &p, &name, phase, d, Some(prompt));
            }
        }
        if phase == "clash" {
            asked = 0;
        }
        set(&s, &p, &name, "landing", "Trying again".into());
    }
}

/// Has whoever last worked in `name` settle what collides there.
async fn ask_again(s: &AppState, p: &Project, name: &str, prompt: &str) -> Option<String> {
    let last = runs::last_in(s, &p.id(), name)?;
    let repo = review::folder(s, p, Some(name)).await.ok()?;
    let state = octopus_core::home::project_state_dir(&s.0.home, &repo);
    let opts = RunOpts {
        label: Some(format!("Bring {name} up to date")),
        ..RunOpts::default()
    };
    let (model, agent) = (last.model.as_deref(), last.agent.as_deref());
    spawn_run_with(s, &repo, &state, prompt, model, agent, &[], &opts)
        .await
        .ok()
        .map(|r| r.id)
}

/// For an agent that starts: what the others are changing now, so that it
/// keeps out of their way.
pub(super) async fn neighbours(s: &AppState, p: &Project, but: &str) -> Option<String> {
    let programs = Programs::on_path();
    let lanes = Lanes {
        programs: &programs,
        home: &s.0.home,
        repo: &p.repo,
    };
    let mut busy = runs::places(s, &p.id());
    busy.extend(chats::places(s, &p.id()));
    busy.extend(
        s.0.terminals
            .list()
            .into_iter()
            .filter(|t| t.running && t.kind == "agent" && t.owner == p.id())
            .filter_map(|t| t.place),
    );
    let others: Vec<String> = lanes
        .look()
        .await
        .ok()?
        .into_iter()
        .filter(|l| l.name != but && busy.contains(&l.name) && !l.files.is_empty())
        .map(|l| {
            let more = l.files.len().saturating_sub(15);
            let mut f = l.files;
            f.truncate(15);
            let rest = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            format!("{}: {}{rest}", l.name, f.join(", "))
        })
        .collect();
    (!others.is_empty()).then(|| {
        format!(
            "Other agents work on this project at the same time, each in its own copy. They are \
             changing these files now, so leave them alone unless your task needs them: {}.",
            others.join("; ")
        )
    })
}
