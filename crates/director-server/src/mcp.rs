//! MCP servers for every agent, over the API (row O-A13, ADR-070). Values
//! and sign-ins go in; none comes out.

use director_agents::mcp::{self, Handed, To};
use director_agents::mcp_from;
use director_agents::registry::AGENTS;
use director_agents::settings;
use director_connect::mcp::list::{Servers, Who};
use director_connect::mcp::{bridge, note, sign_in, vault};
use tokio::sync::mpsc;

use super::terminal::{interface, plain};
use super::*;

/// A sign-in that waits for the user.
pub(super) struct Signing {
    pub url: String,
    /// Takes the address a browser on another device ended at.
    pub answer: mpsc::Sender<String>,
    pub task: tokio::task::AbortHandle,
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/mcp", get(all).post(add))
        .route("/mcp/read", post(read))
        .route("/mcp/found", get(found))
        .route("/mcp/found/copy", post(copy))
        .route("/mcp/agents/{agent}", post(keep))
        .route("/mcp/servers/{name}/remove", post(remove))
        .route("/mcp/servers/{name}/who", post(who))
        .route("/mcp/servers/{name}/value", post(value))
        .route("/mcp/servers/{name}/check", post(check))
        .route("/mcp/servers/{name}/sign-in", post(begin))
        .route("/mcp/servers/{name}/sign-in/answer", post(answer))
        .route("/mcp/servers/{name}/sign-in/stop", post(stop))
        .route("/mcp/servers/{name}/sign-out", post(sign_out))
}

/// What an agent is started with to have its servers.
pub(super) fn given(
    s: &AppState,
    project: &str,
    agent: &str,
    also: &Value,
    batch: bool,
) -> Result<Handed, ApiError> {
    given_by(s, &plain(&s.0.exe), project, agent, also, batch)
}

/// The same, where `exe` is what the agent has to call Director.
pub(super) fn given_by(
    s: &AppState,
    exe: &Path,
    project: &str,
    agent: &str,
    also: &Value,
    batch: bool,
) -> Result<Handed, ApiError> {
    let all = mcp::load(&s.0.home).map_err(ApiError::bad)?;
    let to = To {
        agent,
        project: Some(project),
    };
    let g = all.given(exe, &s.0.home, to);
    let dir = plain(&s.0.home.join("mcp").join("given"));
    let h = mcp::hand(agent, &g.servers, also, &dir, batch).map_err(ApiError::internal)?;
    Ok(h.unwrap_or_default())
}

fn servers(s: &AppState) -> Servers<'_> {
    Servers {
        home: &s.0.home,
        user: settings::user_folder(),
        exe: plain(&s.0.exe),
        keys: s.0.keys.as_ref(),
    }
}

/// One change at a time: each reads the list and writes it again.
fn change<T>(
    s: &AppState,
    f: impl FnOnce(&Servers<'_>) -> Result<T, String>,
) -> Result<T, ApiError> {
    let _one = s.0.servers.lock().map_err(ApiError::internal)?;
    f(&servers(s)).map_err(ApiError::bad)
}

fn projects_of(s: &AppState) -> Vec<(String, PathBuf)> {
    let all = runs::families(&s.0.home).into_iter();
    all.map(|(p, _)| (project_id(&p), p.repo)).collect()
}

async fn all(State(s): State<AppState>) -> ApiResult {
    let m = servers(&s);
    let kept = m.load().map_err(ApiError::bad)?.kept;
    let agents: Vec<Value> = AGENTS
        .iter()
        .filter(|a| a.tui.is_some())
        .filter(|a| kept.contains_key(a.id) || interface(a).is_some())
        .map(|a| {
            json!({"id": a.id, "name": a.name,
                   "at_start": mcp::AT_START.contains(&a.id),
                   "own_file": mcp::own_file(a.id), "kept": kept.contains_key(a.id)})
        })
        .collect();
    let signing: HashMap<String, String> = {
        let l = s.0.signing.lock().map_err(ApiError::internal)?;
        l.iter().map(|(n, x)| (n.clone(), x.url.clone())).collect()
    };
    Ok(Json(json!({
        "servers": m.rows().map_err(ApiError::bad)?, "agents": agents, "signing": signing,
        "projects": runs::families(&s.0.home).iter()
            .map(|(p, _)| json!({"id": project_id(p), "name": p.name})).collect::<Vec<_>>(),
        "keychain": s.0.keys.describe(),
    })))
}

#[derive(Deserialize)]
struct Pasted {
    text: String,
    #[serde(default)]
    replace: bool,
}

/// What a text would add. Of its values, only the names are said.
async fn read(Json(b): Json<Pasted>) -> ApiResult {
    let all = mcp_from::pasted(&b.text).map_err(ApiError::bad)?;
    let shown: Vec<Value> = all
        .iter()
        .map(|r| {
            let mut v = json!(r);
            let missing = r.server.private.iter();
            let missing: Vec<_> = missing.filter(|p| !r.values.contains_key(*p)).collect();
            v["missing"] = json!(missing);
            v
        })
        .collect();
    Ok(Json(json!(shown)))
}

async fn add(State(s): State<AppState>, Json(b): Json<Pasted>) -> ApiResult {
    let all = mcp_from::pasted(&b.text).map_err(ApiError::bad)?;
    let names = change(&s, |m| m.add(all, b.replace))?;
    Ok(Json(json!({ "added": names })))
}

async fn found(State(s): State<AppState>) -> ApiResult {
    let f = servers(&s).found(&projects_of(&s)).map_err(ApiError::bad)?;
    Ok(Json(json!(f)))
}

#[derive(Deserialize)]
struct Copy {
    agent: String,
    name: String,
    project: Option<String>,
}

async fn copy(State(s): State<AppState>, Json(b): Json<Copy>) -> ApiResult {
    let projects = projects_of(&s);
    change(&s, |m| {
        m.copy(&b.agent, &b.name, b.project.as_deref(), &projects)
    })?;
    Ok(Json(json!({ "added": [b.name] })))
}

#[derive(Deserialize)]
struct Keep {
    keep: bool,
}

async fn keep(
    State(s): State<AppState>,
    UrlPath(agent): UrlPath<String>,
    Json(b): Json<Keep>,
) -> ApiResult {
    change(&s, |m| m.keep(&agent, b.keep))?;
    Ok(Json(json!({})))
}

async fn remove(State(s): State<AppState>, UrlPath(name): UrlPath<String>) -> ApiResult {
    end(&s, &name)?;
    change(&s, |m| m.remove(&name))?;
    Ok(Json(json!({ "removed": name })))
}

async fn who(
    State(s): State<AppState>,
    UrlPath(name): UrlPath<String>,
    Json(b): Json<Who>,
) -> ApiResult {
    change(&s, |m| m.who(&name, b))?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Given {
    name: String,
    value: String,
}

async fn value(
    State(s): State<AppState>,
    UrlPath(name): UrlPath<String>,
    Json(b): Json<Given>,
) -> ApiResult {
    change(&s, |m| m.set_value(&name, &b.name, &b.value))?;
    Ok(Json(json!({})))
}

async fn check(State(s): State<AppState>, UrlPath(name): UrlPath<String>) -> ApiResult {
    let one = servers(&s).get(&name).map_err(ApiError::missing)?;
    let tools = bridge::tools(&s.0.home, Arc::clone(&s.0.keys), &name, &one)
        .await
        .map_err(ApiError::bad)?;
    Ok(Json(json!({ "tools": tools })))
}

async fn begin(State(s): State<AppState>, UrlPath(name): UrlPath<String>) -> ApiResult {
    let one = servers(&s).get(&name).map_err(ApiError::missing)?;
    let begun = sign_in::begin(&one).await.map_err(ApiError::bad)?;
    change(&s, |m| m.signs_in(&name))?;
    end(&s, &name)?;
    let url = begun.url.clone();
    let (answer, answers) = mpsc::channel(1);
    let (at, of) = (s.clone(), name.clone());
    // Held until it is in the list, which the task takes it out of.
    let mut all = s.0.signing.lock().map_err(ApiError::internal)?;
    let task = tokio::spawn(async move {
        let done = match begun.wait(answers).await {
            Ok(session) => vault::set_session(at.0.keys.as_ref(), &of, &session),
            Err(e) => Err(e),
        };
        note(&at.0.home, &of, &done.map(|()| None));
        if let Ok(mut l) = at.0.signing.lock() {
            l.remove(&of);
        }
    });
    all.insert(
        name,
        Signing {
            url: url.clone(),
            answer,
            task: task.abort_handle(),
        },
    );
    Ok(Json(json!({ "url": url })))
}

/// Ends a sign-in that waits.
pub(super) fn end(s: &AppState, name: &str) -> Result<(), ApiError> {
    if let Some(x) = s.0.signing.lock().map_err(ApiError::internal)?.remove(name) {
        x.task.abort();
    }
    Ok(())
}

#[derive(Deserialize)]
pub(super) struct Answer {
    url: String,
}

async fn answer(
    State(s): State<AppState>,
    UrlPath(name): UrlPath<String>,
    Json(b): Json<Answer>,
) -> ApiResult {
    take_answer(&s, &name, b)
}

pub(super) fn take_answer(s: &AppState, name: &str, b: Answer) -> ApiResult {
    let to = {
        let l = s.0.signing.lock().map_err(ApiError::internal)?;
        l.get(name).map(|x| x.answer.clone())
    };
    let to = to.ok_or_else(|| ApiError::missing("no sign-in waits for an answer"))?;
    to.try_send(b.url)
        .map_err(|_| ApiError::bad("it has an answer already"))?;
    Ok(Json(json!({})))
}

async fn stop(State(s): State<AppState>, UrlPath(name): UrlPath<String>) -> ApiResult {
    end(&s, &name)?;
    Ok(Json(json!({})))
}

async fn sign_out(State(s): State<AppState>, UrlPath(name): UrlPath<String>) -> ApiResult {
    end(&s, &name)?;
    change(&s, |m| m.sign_out(&name))?;
    Ok(Json(json!({})))
}
