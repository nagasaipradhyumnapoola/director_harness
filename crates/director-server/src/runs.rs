//! Runs over the API: where they work, what they say, and the ones that are
//! the Orchestrator's (ADR-054, ADR-055).

use std::io::{Read, Seek, SeekFrom};

use director_core::worktrees;

use super::*;

/// How much of a log one answer holds, and how much of what was said before
/// anybody looked.
const PIECE: u64 = 512 * 1024;
/// A longer goal does not fit a command line.
const MAX_GOAL: usize = 8_000;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/runs", get(list_runs).post(start))
        .route("/projects/{id}/runs/{run}/output", get(output))
        .route("/projects/{id}/orchestrator/start", post(orchestrate))
        .route("/projects/{id}/orchestrator/settings", post(settings))
}

/// What a run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum What {
    Task,
    /// A bot's, for one request.
    Bot,
    Rsi,
    Orchestrator,
}

pub(super) use director_core::worktrees::owner;

/// The user's projects, each with its workspaces that have a state of their
/// own. A workspace is no project of the user's.
pub(super) fn families(home: &Path) -> Vec<(Project, Vec<Project>)> {
    let base = home.join("worktrees").canonicalize().ok();
    let inside = |p: &Project| {
        let repo = p.repo.canonicalize().unwrap_or_else(|_| p.repo.clone());
        base.as_ref()
            .and_then(|b| repo.strip_prefix(b).ok()?.components().next())
            .map(|k| k.as_os_str().to_owned())
    };
    let (mut kids, mut all) = (Vec::new(), Vec::new());
    for p in projects(home) {
        match inside(&p) {
            Some(key) => kids.push((key, p)),
            None => all.push((p, Vec::new())),
        }
    }
    for (key, kid) in kids {
        if let Some((_, own)) = all.iter_mut().find(|(p, _)| {
            worktrees::root(home, &p.repo).is_ok_and(|r| r.file_name() == Some(key.as_os_str()))
        }) {
            own.push(kid);
        }
    }
    all
}

/// Whether a run is under way in workspace `name`.
pub(super) fn busy_in(s: &AppState, project: &str, name: &str) -> bool {
    places(s, project).iter().any(|p| p == name)
}

/// The workspaces runs are under way in.
pub(super) fn places(s: &AppState, project: &str) -> Vec<String> {
    s.0.runs
        .lock()
        .map(|r| {
            r.values()
                .map(|e| &e.info)
                .filter(|i| i.status == "running" && i.project == project)
                .filter_map(|i| i.place.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The last task run in workspace `name`: who can be asked again.
pub(super) fn last_in(s: &AppState, project: &str, name: &str) -> Option<RunInfo> {
    s.0.runs
        .lock()
        .ok()?
        .values()
        .map(|e| &e.info)
        .filter(|i| {
            i.project == project
                && i.place.as_deref() == Some(name)
                && matches!(i.what, What::Task | What::Bot)
        })
        .filter(|i| i.model.is_some() || i.agent.is_some())
        .max_by_key(|i| i.started_at)
        .cloned()
}

#[derive(Deserialize)]
struct Start {
    task: String,
    model: Option<String>,
    agent: Option<String>,
    #[serde(default)]
    checks: Vec<String>,
    /// The workspace it works in; the project itself without one.
    workspace: Option<String>,
    /// Make that workspace first; without a name, it gets one.
    #[serde(default)]
    new_workspace: bool,
    /// For an agent; what the user chose for it, without them.
    agent_model: Option<String>,
    effort: Option<String>,
    permissions: Option<director_agents::settings::Mode>,
}

async fn start(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(mut b): Json<Start>,
) -> ApiResult {
    let p = project(&s, &id)?;
    // All of it before a folder is made for the run.
    if b.task.trim().is_empty() {
        return Err(ApiError::bad("the task is empty"));
    }
    if b.model.is_some() == b.agent.is_some() {
        return Err(ApiError::bad("give exactly one of `model` or `agent`"));
    }
    if let Some(a) = &b.agent {
        let told = director_agents::choices::Told {
            model: b.agent_model.as_deref(),
            effort: b.effort.as_deref(),
            mode: b.permissions,
        };
        choices::allowed(&s, a, told)?;
    } else if b.agent_model.is_some() || b.effort.is_some() || b.permissions.is_some() {
        return Err(ApiError::bad("only an agent is told that"));
    }
    for t in [&b.model, &b.agent].into_iter().flatten() {
        if !advisor::valid_target(t) {
            return Err(ApiError::bad(
                "`model` or `agent` must be an agent id or preset/model",
            ));
        }
    }
    let named = b.workspace.take().filter(|w| !w.is_empty());
    let (repo, state) = if b.new_workspace || named.is_some() {
        let (name, _taken) = match named {
            Some(n) => (n, None),
            None => {
                let like = b.agent.as_deref().unwrap_or("task");
                let n = lanes::free_name(&s, &p, like).await?;
                (n.as_str().to_owned(), Some(n))
            }
        };
        let repo = if b.new_workspace {
            let c = worktrees::create(&s.0.home, &p.repo, &name, None)
                .await
                .map_err(ApiError::bad)?;
            terminal::beside(&s, &p, &c);
            c.workspace.path
        } else {
            if lanes::all_of(&s, &p, &name)?.len() > 1 {
                return Err(ApiError::bad(format!(
                    "{name} is over several repositories, which takes an agent in a terminal"
                )));
            }
            terminal::works_here(&p, &name)?;
            review::folder(&s, &p, Some(&name)).await?
        };
        if let Some(note) = lanes::neighbours(&s, &p, &name).await {
            b.task = format!("{}\n\n{note}", b.task.trim_end());
        }
        let state = director_core::home::project_state_dir(&s.0.home, &repo);
        (repo, state)
    } else {
        (p.repo.clone(), p.state_dir.clone())
    };
    let (model, agent) = (b.model.as_deref(), b.agent.as_deref());
    let opts = RunOpts {
        agent_model: b.agent_model.clone().filter(|m| !m.is_empty()),
        effort: b.effort.clone().filter(|e| !e.is_empty()),
        mode: b.permissions,
        ..RunOpts::default()
    };
    let run = spawn_run_with(&s, &repo, &state, &b.task, model, agent, &b.checks, &opts).await?;
    Ok(Json(json!({
        "started": true, "run": run.id, "pid": run.pid, "log": run.log, "place": run.place,
    })))
}

#[derive(Deserialize)]
struct From {
    /// Where the last answer ended.
    after: Option<u64>,
}

/// What a run said since `after`: its events, its result, and what is
/// neither, such as an error it stopped with.
async fn output(
    State(s): State<AppState>,
    UrlPath((id, run)): UrlPath<(String, String)>,
    Query(q): Query<From>,
) -> ApiResult {
    project(&s, &id)?;
    let info =
        s.0.runs
            .lock()
            .map_err(ApiError::internal)?
            .get(&run)
            .map(|e| e.info.clone())
            .filter(|i| i.project == id)
            .ok_or_else(|| ApiError::missing(format!("no run `{run}`")))?;
    let ended = info.status != "running";
    let (text, cursor) = piece(&info.log, q.after, ended).map_err(ApiError::internal)?;
    let (mut events, mut said, mut result) = (Vec::new(), Vec::new(), Value::Null);
    for l in text.lines().filter(|l| !l.trim().is_empty()) {
        match serde_json::from_str::<Value>(l) {
            Ok(mut v) if v["type"] == "event" => events.push(v["event"].take()),
            Ok(mut v) if v["type"] == "result" => result = v["result"].take(),
            _ => said.push(l),
        }
    }
    Ok(Json(json!({
        "run": info, "events": events, "text": said, "result": result, "cursor": cursor,
    })))
}

/// Whole lines of a log from `after` on, and where they end. Without
/// `after`, the last of it.
fn piece(log: &Path, after: Option<u64>, ended: bool) -> std::io::Result<(String, u64)> {
    let mut f = std::fs::File::open(log)?;
    let len = f.metadata()?.len();
    let from = after.map_or_else(|| len.saturating_sub(PIECE), |a| a.min(len));
    f.seek(SeekFrom::Start(from))?;
    let mut b = Vec::new();
    f.take(PIECE).read_to_end(&mut b)?;
    let read = from + b.len() as u64;
    // A line that is still being written waits, unless nobody writes it any
    // more or it fills the whole answer.
    let end = match b.iter().rposition(|c| *c == b'\n') {
        _ if ended && read == len => b.len(),
        Some(i) => i + 1,
        None if (b.len() as u64) < PIECE => 0,
        None => b.len(),
    };
    b.truncate(end);
    let cursor = from + end as u64;
    // The first line of a cut log is a part of one.
    let skip = if after.is_none() && from > 0 {
        b.iter().position(|c| *c == b'\n').map_or(0, |i| i + 1)
    } else {
        0
    };
    Ok((String::from_utf8_lossy(&b[skip..]).into_owned(), cursor))
}

/// The orchestration under way for this project, when this server runs it.
pub(super) fn orchestrating(s: &AppState, project: &str) -> Option<String> {
    s.0.runs
        .lock()
        .ok()?
        .values()
        .map(|e| &e.info)
        .find(|i| i.project == project && i.what == What::Orchestrator && i.status == "running")
        .map(|i| i.id.clone())
}

#[derive(Deserialize)]
struct Goal {
    /// Without one, the work already on the board goes on.
    goal: Option<String>,
}

/// Gives the Orchestrator a goal, which turns it on.
async fn orchestrate(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Goal>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let goal = b.goal.as_deref().map(str::trim).filter(|g| !g.is_empty());
    if goal.is_some_and(|g| g.len() > MAX_GOAL) {
        return Err(ApiError::bad("a goal is at most 8000 characters"));
    }
    let board = board_of(&p, true)
        .await?
        .ok_or_else(|| ApiError::internal("no board"))?;
    let mut st = board.settings().await.map_err(ApiError::internal)?;
    if goal.is_some() && st.model.is_none() {
        return Err(ApiError::bad("choose the Orchestrator's model first"));
    }
    if st.worker_model().is_none() {
        return Err(ApiError::bad("choose who does the work first"));
    }
    if orchestrating(&s, &id).is_some() {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the Orchestrator is at work already".into(),
        ));
    }
    if !st.enabled || st.paused {
        (st.enabled, st.paused) = (true, false);
        board.save_settings(&st).await.map_err(ApiError::internal)?;
    }
    let mut args = vec![
        "orchestrate".to_owned(),
        "run".to_owned(),
        "--json".to_owned(),
        format!("--repo={}", p.repo.display()),
    ];
    args.extend(goal.map(|g| format!("--goal={g}")));
    let label: String = goal
        .unwrap_or("The work on the board")
        .chars()
        .take(200)
        .collect();
    let by = Doing {
        what: What::Orchestrator,
        model: st.model.clone(),
        agent: None,
    };
    let run = spawn_director(&s, &p.repo, &p.state_dir, args, &label, by).await?;
    Ok(Json(json!(run)))
}

/// Changes what it is given.
#[derive(Deserialize)]
struct Change {
    model: Option<String>,
    /// Who works, a model or `agent/<agent>:<model>@<effort>`. Empty: the
    /// Orchestrator's own model.
    worker_model: Option<String>,
    /// Who else the Orchestrator may choose.
    other_workers: Option<Vec<String>>,
    max_workers: Option<u32>,
    require_approval: Option<bool>,
    /// Commands that must pass on the merged result before work arrives.
    checks: Option<Vec<String>>,
    /// Commands the Orchestrator may choose from for a piece of work.
    allowed_checks: Option<Vec<String>>,
}

async fn settings(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(c): Json<Change>,
) -> ApiResult {
    let p = project(&s, &id)?;
    if let Some(m) = c.model.as_deref().filter(|m| !m.is_empty()) {
        thinks(m)?;
    }
    let board = board_of(&p, true)
        .await?
        .ok_or_else(|| ApiError::internal("no board"))?;
    let mut st = board.settings().await.map_err(ApiError::internal)?;
    let some = |m: String| Some(m).filter(|m| !m.is_empty());
    if let Some(m) = c.model {
        st.model = some(m);
    }
    if let Some(m) = c.worker_model {
        st.worker_model = some(m);
    }
    if let Some(v) = c.other_workers {
        st.other_workers = commands(v);
    }
    st.max_workers = c.max_workers.unwrap_or(st.max_workers);
    st.require_approval = c.require_approval.unwrap_or(st.require_approval);
    if let Some(v) = c.checks {
        st.integration_checks = commands(v);
    }
    if let Some(v) = c.allowed_checks {
        st.allowed_checks = commands(v);
    }
    st.validate().map_err(ApiError::bad)?;
    board.save_settings(&st).await.map_err(ApiError::internal)?;
    board
        .event(
            "user_intervention",
            None,
            json!({"action": "settings", "via": "app"}),
        )
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({ "settings": st })))
}

/// Whether `t` can plan for the Orchestrator and RSI.
pub(super) fn thinks(t: &str) -> Result<(), ApiError> {
    if !t.starts_with("agent/") && !(t.contains('/') && advisor::valid_target(t)) {
        return Err(ApiError::bad("a model is given as preset/model"));
    }
    director_orchestrator::who::check_planner(t).map_err(ApiError::bad)
}

/// Without the empty lines of a text field.
pub(super) fn commands(v: Vec<String>) -> Vec<String> {
    v.into_iter()
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_is_read_in_whole_lines_and_to_its_end() {
        let tmp = tempfile::tempdir().expect("tmp");
        let log = tmp.path().join("a.log");
        std::fs::write(&log, "one\ntwo\nthr").expect("write");
        let (t, at) = piece(&log, None, false).expect("read");
        assert_eq!((t.as_str(), at), ("one\ntwo\n", 8));
        let (t, at) = piece(&log, Some(at), false).expect("read");
        assert_eq!((t.as_str(), at), ("", 8));
        std::fs::write(&log, "one\ntwo\nthree\nend").expect("write");
        let (t, at) = piece(&log, Some(at), false).expect("read");
        assert_eq!((t.as_str(), at), ("three\n", 14));
        let (t, at) = piece(&log, Some(at), true).expect("read");
        assert_eq!((t.as_str(), at), ("end", 17));
        // A long log starts at a line, not in the middle of one.
        std::fs::write(&log, "0123456789\n".repeat(100_000)).expect("write");
        let (t, at) = piece(&log, None, false).expect("read");
        assert!(t.starts_with("0123456789\n"), "{}", &t[..20]);
        assert_eq!(at, 1_100_000);
    }
}
