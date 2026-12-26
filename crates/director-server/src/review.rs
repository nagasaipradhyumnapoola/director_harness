//! The project's Git, pull requests, issues, line comments and blame in the
//! app (ADR-051). Pushing, opening, merging and commenting each have their
//! own request, sent when the user presses exactly that.

use director_connect::accounts::{self, JiraAt, Trackers};
use director_connect::draft::{self, Writer};
use director_connect::forge::{Forge, Host, Method, stack};
use director_connect::git::{Git, Side};
use director_connect::issues::{Issues, Tracker};
use director_connect::links::{self, Link};
use director_connect::look::{OnLine, Verdict};
use director_connect::{Programs, Trouble, TroubleKind};
use director_core::{annotations, home, worktrees};
use director_tools::Workspace;

use super::*;

/// The largest file compared as a picture or a page.
const MAX_COMPARED: u64 = 16 * 1024 * 1024;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/git", get(git_status))
        .route("/projects/{id}/git/diff", get(git_diff))
        .route("/projects/{id}/git/blob", get(git_blob))
        .route("/projects/{id}/git/graph", get(git_graph))
        .route("/projects/{id}/git/do", post(git_do))
        .route("/projects/{id}/git/draft", post(git_draft))
        .route("/projects/{id}/pulls", get(pulls).post(open_pull))
        .route("/projects/{id}/pulls/current", get(current_pull))
        .route("/projects/{id}/pulls/places", get(pulls_by_place))
        .route("/projects/{id}/pulls/draft", post(draft_pull))
        .route("/projects/{id}/pulls/{number}/look", get(pull_look))
        .route("/projects/{id}/pulls/{number}/{action}", post(pull_do))
        .route("/projects/{id}/boards", get(boards))
        .route("/projects/{id}/boards/{number}", get(board).post(move_card))
        .route("/projects/{id}/issues", get(list_issues))
        .route("/projects/{id}/issues/columns", get(issue_columns))
        .route("/projects/{id}/issues/{tracker}/{key}", get(show_issue))
        .route(
            "/projects/{id}/issues/{tracker}/{key}/{action}",
            post(issue_do),
        )
        .route("/projects/{id}/comments", get(comments).post(add_comment))
        .route("/projects/{id}/comments/remove", post(remove_comments))
        .route("/projects/{id}/comments/send", post(send_comments))
        .route("/projects/{id}/blame", get(blame))
        .route("/connections", get(connections).post(connect_tracker))
        .route("/connections/{name}/remove", post(disconnect_tracker))
}

impl From<Trouble> for ApiError {
    fn from(t: Trouble) -> Self {
        let code = match t.kind {
            TroubleKind::NotFound | TroubleKind::NoPullRequest => StatusCode::NOT_FOUND,
            TroubleKind::Conflict | TroubleKind::Behind | TroubleKind::Protected => {
                StatusCode::CONFLICT
            }
            TroubleKind::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            TroubleKind::Network | TroubleKind::TimedOut => StatusCode::BAD_GATEWAY,
            _ => StatusCode::BAD_REQUEST,
        };
        Self(code, t.to_string())
    }
}

/// The folder a request is about: the project, or one of its workspaces.
pub(super) async fn folder(
    s: &AppState,
    p: &Project,
    workspace: Option<&str>,
) -> Result<PathBuf, ApiError> {
    let Some(name) = workspace.filter(|w| !w.is_empty()) else {
        return Ok(p.repo.clone());
    };
    worktrees::list(&s.0.home, &p.repo)
        .await
        .map_err(ApiError::bad)?
        .into_iter()
        .find(|w| w.name == name)
        .map(|w| w.path)
        .ok_or_else(|| ApiError::missing(format!("no workspace `{name}`")))
}

#[derive(Deserialize)]
struct At {
    workspace: Option<String>,
    path: Option<String>,
    /// `head`, `index` or `work`: which copy of a file.
    side: Option<String>,
    #[serde(default)]
    staged: bool,
    #[serde(default)]
    ignore_space: bool,
    limit: Option<u32>,
}

async fn git_status(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<At>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let repo = folder(&s, &p, q.workspace.as_deref()).await?;
    let programs = Programs::on_path();
    let git = Git {
        programs: &programs,
        repo: &repo,
    };
    let st = git.status().await?;
    let link = match &st.branch {
        Some(b) => links::load(&p.state_dir)
            .map_err(ApiError::internal)?
            .remove(b),
        None => None,
    };
    let name = q.workspace.as_deref().unwrap_or_default();
    Ok(Json(json!({
        "status": st,
        "issue": link,
        "host": Host::of_repo(&git).await.ok(),
        "owner": git.remote_url().await.ok().and_then(|u| Host::owner_of(&u)),
        "workspaces": worktrees::list(&s.0.home, &p.repo).await.unwrap_or_default(),
        "together": groups::members(&s, &p, name)?,
        "agent": groups::agent_name(&s, &p, name),
    })))
}

async fn git_diff(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<At>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let repo = folder(&s, &p, q.workspace.as_deref()).await?;
    let programs = Programs::on_path();
    let git = Git {
        programs: &programs,
        repo: &repo,
    };
    let d = git
        .diff(q.path.as_deref(), q.staged, q.ignore_space)
        .await?;
    Ok(Json(json!({ "diff": d })))
}

/// A file as committed, or as staged, to compare a picture or a page with.
/// Bytes to look at, never a page of this origin.
async fn git_blob(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<At>,
) -> Result<Response, ApiError> {
    let p = project(&s, &id)?;
    let repo = folder(&s, &p, q.workspace.as_deref()).await?;
    let path = q.path.ok_or_else(|| ApiError::bad("give `path`"))?;
    let programs = Programs::on_path();
    let git = Git {
        programs: &programs,
        repo: &repo,
    };
    let bytes = match q.side.as_deref() {
        Some("work") => {
            let root = repo.clone();
            tokio::task::spawn_blocking(move || {
                director_tools::project_files::read(&root, &path, MAX_COMPARED)
            })
            .await
            .map_err(ApiError::internal)??
        }
        side => git
            .blob(&path, side == Some("index"))
            .await?
            .ok_or_else(|| ApiError::missing("the file was not there"))?,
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

async fn git_graph(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<At>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let repo = folder(&s, &p, q.workspace.as_deref()).await?;
    let programs = Programs::on_path();
    let git = Git {
        programs: &programs,
        repo: &repo,
    };
    Ok(Json(json!(git.graph(q.limit.unwrap_or(100)).await?)))
}

#[derive(Deserialize)]
struct GitDo {
    workspace: Option<String>,
    action: String,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    message: String,
    #[serde(default)]
    keep: String,
}

/// One action on the repository; answers with what it is like after.
async fn git_do(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<GitDo>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let repo = folder(&s, &p, b.workspace.as_deref()).await?;
    let programs = Programs::on_path();
    let git = Git {
        programs: &programs,
        repo: &repo,
    };
    let done = match b.action.as_str() {
        "stage" => git.stage(&b.paths).await.map(|()| None)?,
        "unstage" => git.unstage(&b.paths).await.map(|()| None)?,
        "commit" => Some(git.commit(&b.message).await?),
        "fetch" => git.fetch().await.map(|()| None)?,
        "pull" => git.pull().await.map(|()| None)?,
        "push" => Some(git.push(false).await?),
        "force-push" => Some(git.push(true).await?),
        "continue" => git.operation(true).await.map(|()| None)?,
        "abort" => git.operation(false).await.map(|()| None)?,
        "resolve" => {
            let side = Side::parse(&b.keep)
                .ok_or_else(|| ApiError::bad("`keep` is ours, theirs or edited"))?;
            let [path] = b.paths.as_slice() else {
                return Err(ApiError::bad("one file at a time"));
            };
            git.resolve(path, side).await.map(|()| None)?
        }
        _ => return Err(ApiError::bad("no such action")),
    };
    Ok(Json(json!({ "done": done, "status": git.status().await? })))
}

#[derive(Deserialize)]
struct Draft {
    workspace: Option<String>,
    model: Option<String>,
    agent: Option<String>,
    base: Option<String>,
}

enum Chosen {
    Model(director_providers::HttpProvider),
    Agent(&'static director_agents::AgentSpec, PathBuf),
}

impl Chosen {
    fn of(s: &AppState, b: &Draft) -> Result<Self, ApiError> {
        match (&b.model, &b.agent) {
            (Some(m), None) => {
                let accounts = Accounts::load(&s.0.home).map_err(ApiError::internal)?;
                director_providers::accounts::resolve(m, None, &accounts, s.0.keys.as_ref())
                    .and_then(director_providers::HttpProvider::from_resolved)
                    .map(Self::Model)
                    .map_err(|e| ApiError::bad(e.to_string()))
            }
            (None, Some(a)) => {
                let spec = director_agents::find(a)
                    .ok_or_else(|| ApiError::bad(format!("no agent `{a}`")))?;
                let exe = director_agents::locate(spec)
                    .ok_or_else(|| ApiError::bad(format!("{} is not installed", spec.name)))?;
                Ok(Self::Agent(spec, exe))
            }
            _ => Err(ApiError::bad("give exactly one of `model` or `agent`")),
        }
    }
    fn writer(&self) -> Writer<'_> {
        match self {
            Self::Model(p) => Writer::Model(p),
            Self::Agent(spec, exe) => Writer::Agent {
                spec,
                exe,
                model: None,
            },
        }
    }
}

async fn git_draft(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Draft>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let repo = folder(&s, &p, b.workspace.as_deref()).await?;
    let programs = Programs::on_path();
    let git = Git {
        programs: &programs,
        repo: &repo,
    };
    let w = Chosen::of(&s, &b)?;
    let m = draft::commit_message(&w.writer(), &git).await?;
    Ok(Json(json!({ "message": m })))
}

async fn draft_pull(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Draft>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let repo = folder(&s, &p, b.workspace.as_deref()).await?;
    let programs = Programs::on_path();
    let git = Git {
        programs: &programs,
        repo: &repo,
    };
    let base = b
        .base
        .as_deref()
        .ok_or_else(|| ApiError::bad("give `base`"))?;
    let w = Chosen::of(&s, &b)?;
    let (title, body) = draft::pull_text(&w.writer(), &git, base).await?;
    Ok(Json(json!({ "title": title, "body": body })))
}

#[derive(Deserialize)]
struct Pulls {
    workspace: Option<String>,
    /// Then those the service finds, open or not.
    search: Option<String>,
}

async fn pulls(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<Pulls>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let repo = folder(&s, &p, q.workspace.as_deref()).await?;
    let programs = Programs::on_path();
    let forge = Forge::of(&programs, &repo, None).await?;
    if let Some(q) = q.search.filter(|q| !q.trim().is_empty()) {
        let found = forge.search(&q).await?;
        return Ok(Json(json!({ "stack": [], "pulls": found })));
    }
    let all = forge.pulls().await?;
    let branch = Git {
        programs: &programs,
        repo: &repo,
    }
    .status()
    .await?
    .branch
    .unwrap_or_default();
    Ok(Json(json!({ "stack": stack(&all, &branch), "pulls": all })))
}

/// The newest pull request of each workspace's branch, by the workspace;
/// that of the project's own folder under an empty name.
async fn pulls_by_place(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let programs = Programs::on_path();
    let forge = Forge::of(&programs, &p.repo, None).await?;
    let all = forge.latest().await?;
    let own = Git {
        programs: &programs,
        repo: &p.repo,
    }
    .status()
    .await?
    .branch;
    let trees = worktrees::list(&s.0.home, &p.repo)
        .await
        .map_err(ApiError::bad)?;
    let mut places: Vec<(String, String)> = trees
        .into_iter()
        .filter_map(|w| Some((w.name, w.branch?)))
        .collect();
    places.extend(own.map(|b| (String::new(), b)));
    let found = places.into_iter().filter_map(|(place, branch)| {
        let p = all.iter().find(|p| p.head == branch)?;
        let v = json!({"number": p.number, "title": p.title, "url": p.url,
                       "state": if p.draft && p.state == "open" { "draft" } else { &p.state }});
        Some((place, v))
    });
    Ok(Json(Value::Object(found.collect())))
}

async fn current_pull(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<At>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let repo = folder(&s, &p, q.workspace.as_deref()).await?;
    let programs = Programs::on_path();
    match Forge::of(&programs, &repo, None).await?.pull(None).await {
        Ok(p) => Ok(Json(json!(p))),
        Err(t) if t.kind == TroubleKind::NoPullRequest => Ok(Json(Value::Null)),
        Err(t) => Err(t.into()),
    }
}

#[derive(Deserialize)]
struct NewPull {
    workspace: Option<String>,
    title: String,
    #[serde(default)]
    body: String,
    base: Option<String>,
    #[serde(default)]
    draft: bool,
}

async fn open_pull(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<NewPull>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let repo = folder(&s, &p, b.workspace.as_deref()).await?;
    let programs = Programs::on_path();
    let made = Forge::of(&programs, &repo, None)
        .await?
        .open(&b.title, &b.body, b.base.as_deref(), b.draft)
        .await?;
    Ok(Json(json!(made)))
}

/// One with its files and their changes, to look through.
async fn pull_look(
    State(s): State<AppState>,
    UrlPath((id, number)): UrlPath<(String, u64)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let programs = Programs::on_path();
    let f = Forge::of(&programs, &p.repo, None).await?;
    Ok(Json(json!(f.look(number).await?)))
}

#[derive(Deserialize, Default)]
struct PullDo {
    base: Option<String>,
    /// Of a review: what it says, of which commit, and of which lines.
    verdict: Option<Verdict>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    commit: String,
    #[serde(default)]
    lines: Vec<OnLine>,
    /// A file the user has viewed, or not.
    path: Option<String>,
    #[serde(default)]
    on: bool,
    method: Option<String>,
    #[serde(default)]
    when_ready: bool,
}

async fn pull_do(
    State(s): State<AppState>,
    UrlPath((id, number, action)): UrlPath<(String, u64, String)>,
    Json(b): Json<PullDo>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let programs = Programs::on_path();
    let f = Forge::of(&programs, &p.repo, None).await?;
    match action.as_str() {
        "merge" => {
            let m = Method::parse(b.method.as_deref().unwrap_or("merge"))
                .ok_or_else(|| ApiError::bad("`method` is merge, squash or rebase"))?;
            f.merge(number, m, b.when_ready).await?;
        }
        "hold" => f.hold(number).await?,
        "review" => {
            let v = b.verdict.ok_or_else(|| ApiError::bad("give `verdict`"))?;
            f.review(number, &b.commit, v, &b.body, &b.lines).await?;
            return Ok(Json(json!({})));
        }
        "viewed" => {
            let path = b.path.ok_or_else(|| ApiError::bad("give `path`"))?;
            f.viewed(number, &path, b.on).await?;
            return Ok(Json(json!({})));
        }
        "retarget" => {
            let base = b.base.ok_or_else(|| ApiError::bad("give `base`"))?;
            f.retarget(number, &base).await?;
        }
        _ => return Err(ApiError::missing("no such action")),
    }
    Ok(Json(json!(f.pull(Some(&number.to_string())).await?)))
}

#[derive(Deserialize)]
struct IssueQuery {
    tracker: String,
    search: Option<String>,
}

fn tracker(name: &str) -> Result<Tracker, ApiError> {
    Tracker::parse(name).ok_or_else(|| ApiError::bad(format!("no tracker `{name}`")))
}

async fn list_issues(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<IssueQuery>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let programs = Programs::on_path();
    let trackers = Trackers::load(&s.0.home, s.0.keys.as_ref())?;
    let i = Issues {
        programs: &programs,
        repo: &p.repo,
        trackers: &trackers,
    };
    Ok(Json(json!(
        i.list(tracker(&q.tracker)?, q.search.as_deref()).await?
    )))
}

/// What a board of the issues has for columns.
async fn issue_columns(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<IssueQuery>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let programs = Programs::on_path();
    let trackers = Trackers::load(&s.0.home, s.0.keys.as_ref())?;
    let i = Issues {
        programs: &programs,
        repo: &p.repo,
        trackers: &trackers,
    };
    Ok(Json(json!(i.columns(tracker(&q.tracker)?).await?)))
}

#[derive(Deserialize)]
struct Owner {
    owner: String,
}

async fn boards(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<Owner>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let programs = Programs::on_path();
    let f = Forge::of(&programs, &p.repo, None).await?;
    Ok(Json(json!(f.boards(&q.owner).await?)))
}

async fn board(
    State(s): State<AppState>,
    UrlPath((id, number)): UrlPath<(String, u64)>,
    Query(q): Query<Owner>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let programs = Programs::on_path();
    let f = Forge::of(&programs, &p.repo, None).await?;
    let (columns, cards) =
        tokio::try_join!(f.columns(&q.owner, number), f.cards(&q.owner, number))?;
    let names: Vec<_> = columns.1.into_iter().map(|c| c.name).collect();
    Ok(Json(json!({"columns": names, "cards": cards})))
}

#[derive(Deserialize)]
struct MoveCard {
    owner: String,
    card: String,
    to: String,
}

async fn move_card(
    State(s): State<AppState>,
    UrlPath((id, number)): UrlPath<(String, u64)>,
    Json(b): Json<MoveCard>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let programs = Programs::on_path();
    let f = Forge::of(&programs, &p.repo, None).await?;
    f.move_card(&b.owner, number, &b.card, &b.to).await?;
    Ok(Json(json!({})))
}

async fn show_issue(
    State(s): State<AppState>,
    UrlPath((id, on, key)): UrlPath<(String, String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let on = tracker(&on)?;
    let programs = Programs::on_path();
    let trackers = Trackers::load(&s.0.home, s.0.keys.as_ref())?;
    let i = Issues {
        programs: &programs,
        repo: &p.repo,
        trackers: &trackers,
    };
    let issue = i.get(on, &key).await?;
    let states = i.states(on, &key).await?;
    Ok(Json(
        json!({ "task": issue.as_task(), "issue": issue, "states": states }),
    ))
}

#[derive(Deserialize, Default)]
struct IssueDo {
    #[serde(default)]
    message: String,
    #[serde(default)]
    state: String,
    /// For `start`: who works on it at once; nobody without either.
    model: Option<String>,
    agent: Option<String>,
}

async fn issue_do(
    State(s): State<AppState>,
    UrlPath((id, on, key, action)): UrlPath<(String, String, String, String)>,
    Json(b): Json<IssueDo>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let on = tracker(&on)?;
    let programs = Programs::on_path();
    let trackers = Trackers::load(&s.0.home, s.0.keys.as_ref())?;
    let i = Issues {
        programs: &programs,
        repo: &p.repo,
        trackers: &trackers,
    };
    match action.as_str() {
        "comment" => i.comment(on, &key, &b.message).await?,
        "move" => i.move_to(on, &key, &b.state).await?,
        "start" => {
            let issue = i.get(on, &key).await?;
            let w = worktrees::create(&s.0.home, &p.repo, &issue.slug(), None)
                .await
                .map_err(ApiError::bad)?;
            if let Some(branch) = &w.workspace.branch {
                links::set(&p.state_dir, branch, Some(Link::from(&issue)))
                    .map_err(ApiError::internal)?;
            }
            terminal::beside(&s, &p, &w);
            let said = worktrees::issue_task(&s.0.home, &p.repo, &issue.key, &issue.url)
                .map_err(ApiError::bad)?;
            let task = said + &issue.as_task();
            let run = if b.model.is_some() || b.agent.is_some() {
                let repo = &w.workspace.path;
                let state = home::project_state_dir(&s.0.home, repo);
                let (model, agent) = (b.model.as_deref(), b.agent.as_deref());
                Some(spawn_run(&s, repo, &state, &task, model, agent, &[]).await?)
            } else {
                None
            };
            return Ok(Json(json!({ "workspace": w, "task": task, "run": run })));
        }
        _ => return Err(ApiError::missing("no such action")),
    }
    Ok(Json(json!(i.get(on, &key).await?)))
}

/// A folder and where its state is: a workspace has its own.
async fn place(
    s: &AppState,
    p: Project,
    workspace: Option<&str>,
) -> Result<(PathBuf, PathBuf), ApiError> {
    let repo = folder(s, &p, workspace).await?;
    let state = if repo == p.repo {
        p.state_dir
    } else {
        home::project_state_dir(&s.0.home, &repo)
    };
    Ok((repo, state))
}

async fn comments(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<At>,
) -> ApiResult {
    let (_, state) = place(&s, project(&s, &id)?, q.workspace.as_deref()).await?;
    Ok(Json(json!(
        annotations::load(&state).map_err(ApiError::internal)?
    )))
}

#[derive(Deserialize)]
struct NewComment {
    workspace: Option<String>,
    path: String,
    line: usize,
    end: Option<usize>,
    body: String,
}

async fn add_comment(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<NewComment>,
) -> ApiResult {
    let (repo, state) = place(&s, project(&s, &id)?, b.workspace.as_deref()).await?;
    let c =
        annotations::add(&state, &repo, &b.path, b.line, b.end, &b.body).map_err(ApiError::bad)?;
    Ok(Json(json!(c)))
}

#[derive(Deserialize)]
struct Ids {
    workspace: Option<String>,
    ids: Vec<u64>,
}

async fn remove_comments(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Ids>,
) -> ApiResult {
    let (_, state) = place(&s, project(&s, &id)?, b.workspace.as_deref()).await?;
    if b.ids.is_empty() {
        return Err(ApiError::bad("name the comments to remove"));
    }
    let n = annotations::remove(&state, &b.ids).map_err(ApiError::internal)?;
    Ok(Json(json!({ "removed": n })))
}

#[derive(Deserialize)]
struct Send {
    workspace: Option<String>,
    model: Option<String>,
    agent: Option<String>,
    #[serde(default)]
    checks: Vec<String>,
}

/// Every comment as one run. They are cleared once it has started.
async fn send_comments(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Send>,
) -> ApiResult {
    let (repo, state) = place(&s, project(&s, &id)?, b.workspace.as_deref()).await?;
    let all = annotations::load(&state).map_err(ApiError::internal)?;
    let task = annotations::task(&repo, &all).map_err(ApiError::bad)?;
    let run = spawn_run(
        &s,
        &repo,
        &state,
        &task,
        b.model.as_deref(),
        b.agent.as_deref(),
        &b.checks,
    )
    .await?;
    let ids: Vec<u64> = all.iter().map(|c| c.id).collect();
    annotations::remove(&state, &ids).map_err(ApiError::internal)?;
    Ok(Json(json!({ "run": run, "comments": ids.len() })))
}

/// Which trackers are connected and where their keys are. Never a key.
async fn connections(State(s): State<AppState>) -> ApiResult {
    let signing_in = google::going_on(&s);
    let saved = accounts::load(&s.0.home).map_err(ApiError::internal)?;
    let env = |v: &str| std::env::var_os(v).is_some();
    Ok(Json(json!({
        "linear": saved.linear.is_some() || env("LINEAR_API_KEY"),
        "jira": saved.jira,
        "google": google::state(&s, saved.google.as_ref(), signing_in),
        "keychain": s.0.keys.describe(),
    })))
}

#[derive(Deserialize)]
struct NewConnection {
    tracker: String,
    url: Option<String>,
    email: Option<String>,
    key: String,
}

async fn connect_tracker(State(s): State<AppState>, Json(b): Json<NewConnection>) -> ApiResult {
    let key = b.key.trim();
    if key.is_empty() {
        return Err(ApiError::bad("the key is empty"));
    }
    let mut saved = accounts::load(&s.0.home).map_err(ApiError::internal)?;
    match b.tracker.as_str() {
        "linear" => {
            saved.linear.get_or_insert_default();
        }
        "jira" => {
            let url = b.url.ok_or_else(|| ApiError::bad("give `url`"))?;
            saved.jira = Some(JiraAt {
                url: accounts::check_url(&url).map_err(ApiError::bad)?,
                email: b
                    .email
                    .map(|e| e.trim().to_owned())
                    .filter(|e| !e.is_empty()),
            });
        }
        _ => return Err(ApiError::bad("`tracker` is linear or jira")),
    }
    s.0.keys
        .set(&accounts::entry(&b.tracker), key)
        .map_err(ApiError::internal)?;
    accounts::save(&s.0.home, &saved).map_err(ApiError::internal)?;
    Ok(Json(json!({ "connected": b.tracker })))
}

async fn disconnect_tracker(
    State(s): State<AppState>,
    UrlPath(name): UrlPath<String>,
) -> ApiResult {
    if name == "google" {
        google::forget(&s).await?;
        return Ok(Json(json!({ "removed": name })));
    }
    let mut saved = accounts::load(&s.0.home).map_err(ApiError::internal)?;
    match name.as_str() {
        "linear" => saved.linear = None,
        "jira" => saved.jira = None,
        _ => return Err(ApiError::missing("no such connection")),
    }
    s.0.keys
        .delete(&accounts::entry(&name))
        .map_err(ApiError::internal)?;
    accounts::save(&s.0.home, &saved).map_err(ApiError::internal)?;
    Ok(Json(json!({ "removed": name })))
}

async fn blame(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<At>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let path = q.path.ok_or_else(|| ApiError::bad("give `path`"))?;
    let vcs = versions::open(&p.state_dir)
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::missing("no version history"))?;
    let lines = tokio::task::spawn_blocking(move || {
        let ws = Workspace::new(&p.repo).map_err(|e| e.to_string())?;
        vcs.blame(&ws, &path).map_err(|e| e.to_string())
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::bad)?;
    Ok(Json(json!(lines)))
}
