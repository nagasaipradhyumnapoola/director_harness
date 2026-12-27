//! RSI's goals over the API (persistent mode, ADR-104). The goal is in the
//! project's archive and `octopus rsi goal work` works on it. Here it is
//! seen to that somebody does, also after a restart, and that the user
//! hears of it when it asks or has its answer.

use std::time::{Duration, SystemTime};

use octopus_core::inbox::{Entry, Kind, Source};
use octopus_rsi::archive::Archive;
use octopus_rsi::persist::{self, Goal, State as Is};
use octopus_rsi::{RsiError, config};

use super::rsi::{RUN_LABEL, rsi_error, running};
use super::*;

const TICK: Duration = Duration::from_secs(3);

/// The goals of all projects as they were last seen, by project id.
pub(super) type Goals = std::sync::Mutex<HashMap<String, Seen>>;

pub(super) struct Seen {
    /// When its archive was last written.
    at: Option<SystemTime>,
    goal: Option<Goal>,
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/projects/{id}/rsi/goal", post(act))
}

/// The goal a project had when it was last looked at.
pub(super) fn of(s: &AppState, project: &str) -> Option<Goal> {
    s.0.goals.lock().ok()?.get(project)?.goal.clone()
}

/// When anything was last written to a project's archive.
fn written(p: &Project) -> Option<SystemTime> {
    let dir = config::dir(&p.state_dir);
    ["archive.db", "archive.db-wal"]
        .iter()
        .filter_map(|f| std::fs::metadata(dir.join(f)).ok()?.modified().ok())
        .max()
}

/// Looks at the goal of one project, and has it worked on when nobody does.
async fn see(s: &AppState, p: &Project) -> Result<(), RsiError> {
    let at = written(p);
    if at.is_none() {
        return Ok(());
    }
    let id = project_id(p);
    let still = |seen: &Seen| {
        // One that runs is looked at all the same: silence says something.
        seen.at == at && seen.goal.as_ref().is_none_or(|g| g.state.ended())
    };
    if s.0
        .goals
        .lock()
        .is_ok_and(|g| g.get(&id).is_some_and(still))
    {
        return Ok(());
    }
    let found = persist::look(&p.state_dir).await?;
    let waits = found.as_ref().is_some_and(|(_, w)| *w);
    if let Ok(mut all) = s.0.goals.lock() {
        let goal = found.map(|(g, _)| g);
        all.insert(id.clone(), Seen { at, goal });
    }
    let on = config::load(&p.state_dir)?.is_some_and(|c| c.enabled);
    if waits && on && !running(s, &id) {
        let _ = start(s, p).await;
    }
    Ok(())
}

/// Has the goal of a project worked on.
async fn start(s: &AppState, p: &Project) -> Result<RunInfo, ApiError> {
    let model = config::load(&p.state_dir)
        .map_err(rsi_error)?
        .and_then(|c| c.model);
    let args = ["rsi", "goal", "work", "--repo"].map(str::to_owned);
    let mut args = Vec::from(args);
    args.push(p.repo.display().to_string());
    let by = Doing {
        what: runs::What::Rsi,
        model,
        agent: None,
    };
    spawn_octopus(s, &p.repo, &p.state_dir, args, RUN_LABEL, by).await
}

/// Sees to every project's goal for as long as the server runs.
pub(super) async fn work(s: AppState) {
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        for p in projects(&s.0.home) {
            let _ = see(&s, &p).await;
        }
    }
}

/// Goals that want the user, for the inbox and its notifications.
pub(super) fn news(s: &AppState, all: &[Project]) -> Vec<Entry> {
    let mut out = Vec::new();
    for p in all {
        let Some(g) = of(s, &p.id()) else { continue };
        let kind = match g.state {
            Is::Asks => Kind::NeedsYou,
            Is::Finished => Kind::Done,
            Is::Incomplete => Kind::Problem,
            _ => continue,
        };
        // The second it changed tells one question from the next.
        let at = g.ended_at.or(g.changed_at).unwrap_or(g.started_at);
        out.push(Entry {
            id: format!("rsi:{}:{}:{}", g.id, g.state.as_str(), at.timestamp()),
            project: p.id(),
            project_name: p.name.clone(),
            kind,
            source: Source::Rsi,
            of: g.id,
            bot: None,
            title: octopus_core::prompt::first_line(&g.objective, 120),
            detail: g.why.unwrap_or_default(),
            at,
            read: false,
            muted: false,
        });
    }
    out
}

/// What the tile shows of it.
pub(super) async fn show(a: &Archive) -> Result<Value, RsiError> {
    let Some(g) = a.goal().await? else {
        return Ok(Value::Null);
    };
    let said = a.said(&g.id, 60).await?;
    let mut v = json!(g);
    v["said"] = json!(said);
    // This computer's clock may differ from the one of who looks.
    v["left"] = json!((g.until - chrono::Utc::now()).num_seconds().max(0));
    Ok(v)
}

#[derive(Deserialize)]
#[serde(tag = "act", rename_all = "snake_case")]
enum Act {
    /// Persistent mode on or off, for what starting does.
    Mode {
        on: bool,
    },
    /// Without a text it is the objective that was set up.
    Start {
        #[serde(default)]
        text: String,
    },
    Pause,
    Resume,
    Edit {
        text: String,
    },
    Say {
        text: String,
    },
    Clear,
}

async fn act(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Act>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let mut cfg = config::load(&p.state_dir)
        .map_err(rsi_error)?
        .ok_or_else(|| ApiError::bad("RSI is not set up here"))?;
    if let Act::Mode { on } = b {
        cfg.persistent = on;
        config::save(&p.state_dir, &cfg).map_err(rsi_error)?;
        return Ok(Json(json!({ "persistent": on })));
    }
    let needs = matches!(b, Act::Start { .. } | Act::Resume | Act::Say { .. });
    if needs && !cfg.enabled {
        return Err(ApiError::bad("RSI is off"));
    }
    if let Act::Start { .. } = b {
        cfg.check().map_err(rsi_error)?;
        if cfg.model.is_none() {
            return Err(ApiError::bad("RSI needs a model"));
        }
        if running(&s, &id) {
            return Err(ApiError::bad("a cycle is running already"));
        }
    }
    let a = Archive::open(&p.state_dir).await.map_err(rsi_error)?;
    let done = async {
        match b {
            Act::Start { text } if text.trim().is_empty() => {
                a.set_goal(&cfg.objective).await?;
            }
            Act::Start { text } => {
                a.set_goal(&text).await?;
            }
            Act::Pause => {
                a.pause_goal().await?;
            }
            Act::Resume => {
                a.resume_goal().await?;
            }
            Act::Edit { text } => {
                a.edit_goal(&text).await?;
            }
            Act::Say { text } => {
                a.tell_goal(&text).await?;
            }
            Act::Clear => a.clear_goal().await?,
            Act::Mode { .. } => {}
        }
        show(&a).await
    }
    .await;
    a.close().await;
    let v = done.map_err(rsi_error)?;
    // At once, not at the next look.
    see(&s, &p).await.map_err(rsi_error)?;
    Ok(Json(json!({ "goal": v })))
}

/// The run of a goal that is stopped by hand pauses the goal: it would be
/// started again otherwise.
pub(super) async fn stopped(s: &AppState, p: &Project) {
    if of(s, &project_id(p)).is_none_or(|g| !g.state.runs()) {
        return;
    }
    if let Ok(a) = Archive::open(&p.state_dir).await {
        let _ = a.pause_goal().await;
        a.close().await;
    }
}
