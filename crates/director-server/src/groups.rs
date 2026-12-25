//! Projects that go together (parity row O-B04): groups saved by name, and
//! the comments on the work of an agent given to that agent, whatever
//! repositories it is over.

use director_core::{annotations, groups, home, together};

use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/groups", get(list).post(put))
        .route("/groups/remove", post(remove))
        .route("/projects/{id}/lanes/{name}/comments", post(send_comments))
}

fn told(s: &AppState, g: &groups::Group) -> Value {
    let its = g.repos.iter().map(|r| lanes::of_repo(s, r));
    let (known, gone): (Vec<_>, Vec<_>) = its.partition(Result::is_ok);
    let known: Vec<Value> = known
        .into_iter()
        .flatten()
        .map(|p| json!({ "id": p.id(), "name": p.name }))
        .collect();
    // Of a project that was taken off the list there is nothing to choose.
    json!({ "name": g.name, "projects": known, "gone": gone.len() })
}

async fn list(State(s): State<AppState>) -> ApiResult {
    let all = groups::load(&s.0.home).map_err(ApiError::internal)?;
    Ok(Json(json!(
        all.iter().map(|g| told(&s, g)).collect::<Vec<_>>()
    )))
}

#[derive(Deserialize)]
struct Put {
    name: String,
    projects: Vec<String>,
}

async fn put(State(s): State<AppState>, Json(b): Json<Put>) -> ApiResult {
    let mut repos = Vec::new();
    for id in &b.projects {
        repos.push(project(&s, id)?.repo);
    }
    let g = groups::put(&s.0.home, &b.name, &repos).map_err(ApiError::bad)?;
    Ok(Json(told(&s, &g)))
}

#[derive(Deserialize)]
struct Remove {
    name: String,
}

async fn remove(State(s): State<AppState>, Json(b): Json<Remove>) -> ApiResult {
    if !groups::remove(&s.0.home, &b.name).map_err(ApiError::internal)? {
        return Err(ApiError::missing(format!("no group `{}`", b.name)));
    }
    Ok(Json(json!({ "removed": b.name })))
}

/// The projects work in `name` is over, as the app is told of them.
pub(super) fn members(s: &AppState, p: &Project, name: &str) -> Result<Vec<Value>, ApiError> {
    let Some(t) = together::find(&s.0.home, &p.repo, name).map_err(ApiError::bad)? else {
        return Ok(Vec::new());
    };
    let its = t.members.iter();
    its.map(|m| {
        let p = lanes::of_repo(s, &m.repo)?;
        Ok(json!({ "project": p.id(), "name": p.name, "folder": m.folder }))
    })
    .collect()
}

pub(super) enum Agent {
    Terminal(Box<director_terminal::Info>),
    Chat(String, Arc<director_agents::chat::Chat>),
}

/// Who works in `name` now, or slept there.
fn agent_in(s: &AppState, p: &Project, name: &str) -> Option<Agent> {
    let id = p.id();
    let its = s.0.terminals.list().into_iter().find(|t| {
        (t.running || t.asleep)
            && t.kind == "agent"
            && t.owner == id
            && t.place.as_deref() == Some(name)
    });
    its.map(|t| Agent::Terminal(Box::new(t))).or_else(|| {
        chats::last_in(s, &id, name).map(|c| Agent::Chat(c.head().about.name.clone(), c))
    })
}

/// The agent a tile of the grid shows: `terminal:<id>` or `chat:<id>`.
pub(super) fn agent_at(s: &AppState, project: &str, tile: &str) -> Result<Agent, ApiError> {
    if let Some(id) = tile.strip_prefix("chat:") {
        let c = chats::one(s, project, id)?;
        return Ok(Agent::Chat(c.head().about.name.clone(), c));
    }
    let id = tile.strip_prefix("terminal:").unwrap_or(tile);
    terminal::owned(s, project, id)?;
    let t = s.0.terminals.info(id)?;
    if t.kind != "agent" || !(t.running || t.asleep) {
        return Err(ApiError::bad(format!("no agent works in {}", t.title)));
    }
    Ok(Agent::Terminal(Box::new(t)))
}

/// Gives it something to do, waking it for that. Its name.
pub(super) async fn hand(s: &AppState, to: Agent, text: String) -> Result<String, ApiError> {
    match to {
        Agent::Terminal(t) => {
            let first = t.attention.as_ref();
            if first.is_some_and(|a| a.text == director_terminal::UNSENT) {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    format!("{} still waits for you to send its first task", t.title),
                ));
            }
            if t.asleep {
                let size = director_terminal::Size::default();
                asleep::wake(s, &t.id, size, Some(&text)).await?;
            } else {
                let said = s.0.terminals.say(&t.id, &text).await;
                said.map_err(|e| ApiError::bad(e.to_string()))?;
            }
            Ok(t.title)
        }
        Agent::Chat(n, c) => {
            // One at work takes it next.
            let m = director_agents::chat::Message {
                text,
                ..Default::default()
            };
            c.say(m, false).map_err(ApiError::bad)?;
            Ok(n)
        }
    }
}

/// What it is called, for the button that sends it something.
pub(super) fn agent_name(s: &AppState, p: &Project, name: &str) -> Option<String> {
    let p = lanes::lead(s, p, name).ok()?;
    Some(match agent_in(s, &p, name)? {
        Agent::Terminal(t) => t.title,
        Agent::Chat(n, _) => n,
    })
}

/// Every comment on the work in `name`, in each of its repositories, given
/// to its agent as one task. They are cleared once it has them.
async fn send_comments(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = lanes::lead(&s, &project(&s, &id)?, &name)?;
    let task = together::find(&s.0.home, &p.repo, &name).map_err(ApiError::bad)?;
    let mut all = Vec::new();
    match &task {
        Some(t) => {
            for m in &t.members {
                all.push((m.folder.clone(), t.path(&s.0.home, m)));
            }
        }
        None => all.push((String::new(), review::folder(&s, &p, Some(&name)).await?)),
    }
    let mut its = Vec::new();
    for (folder, repo) in all {
        let state = home::project_state_dir(&s.0.home, &repo);
        let c = annotations::load(&state).map_err(ApiError::internal)?;
        its.push((folder, repo, state, c));
    }
    let over: Vec<_> = its
        .iter()
        .map(|(f, r, _, c)| (f.as_str(), r.as_path(), c.as_slice()))
        .collect();
    let text = annotations::task_over(&over).map_err(ApiError::bad)?;
    let to = match agent_in(&s, &p, &name) {
        Some(a) => hand(&s, a, text).await?,
        None => {
            return Err(ApiError::bad(format!(
                "no agent works in {name}; start one there, then send them"
            )));
        }
    };
    let mut n = 0;
    for (_, _, state, c) in &its {
        let ids: Vec<u64> = c.iter().map(|c| c.id).collect();
        if !ids.is_empty() {
            n += annotations::remove(state, &ids).map_err(ApiError::internal)?;
        }
    }
    Ok(Json(json!({ "to": to, "comments": n })))
}
