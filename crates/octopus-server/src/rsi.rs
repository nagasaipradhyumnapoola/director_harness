//! RSI in the app (ADR-048): what it is working towards, its cycles,
//! candidates and lessons, and the user's controls. A cycle runs as
//! `octopus rsi run`, like any run the server starts; promoting a
//! candidate, the one step that changes the project, is the user's.

use octopus_rsi::archive::{Archive, Kind};
use octopus_rsi::{config, cycle, strategy};

use super::*;

/// What a run started for RSI is called in the list of runs.
pub(super) const RUN_LABEL: &str = "RSI cycle";

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/rsi", get(show))
        .route("/projects/{id}/rsi/control", post(control))
        .route("/projects/{id}/rsi/setup", post(setup))
        .route("/projects/{id}/rsi/run", post(run))
        .route("/projects/{id}/rsi/candidates/{candidate}", get(look))
        .route(
            "/projects/{id}/rsi/candidates/{candidate}/promote",
            post(promote),
        )
        .route("/projects/{id}/rsi/strategy", post(strategy_control))
}

pub(super) fn rsi_error(e: octopus_rsi::RsiError) -> ApiError {
    match e {
        octopus_rsi::RsiError::Config(m) | octopus_rsi::RsiError::Other(m) => ApiError::bad(m),
        e => ApiError::internal(e),
    }
}

/// Whether a cycle started from here is still running for this project.
pub(super) fn running(s: &AppState, project: &str) -> bool {
    s.0.runs.lock().is_ok_and(|runs| {
        runs.values().any(|r| {
            r.info.project == project
                && r.info.what == runs::What::Rsi
                && r.info.status == "running"
        })
    })
}

async fn show(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let Some(cfg) = config::load(&p.state_dir).map_err(rsi_error)? else {
        return Ok(Json(json!({"config": null, "running": false})));
    };
    let a = Archive::open(&p.state_dir).await.map_err(rsi_error)?;
    let baseline = a.latest_baseline().await.map_err(rsi_error)?;
    let cycles = a.cycles().await.map_err(rsi_error)?;
    let mut candidates = a.candidates(None).await.map_err(rsi_error)?;
    candidates.reverse();
    candidates.truncate(100);
    let lessons = a.knowledge(40).await.map_err(rsi_error)?;
    let goal = goals::show(&a).await.map_err(rsi_error)?;
    a.close().await;
    let orchestrator = match board_of(&p, false).await? {
        Some(b) => b.settings().await.is_ok_and(|st| st.enabled),
        None => false,
    };
    Ok(Json(json!({
        "config": cfg,
        "valid": cfg.check().err().map(|e| e.to_string()),
        "baseline": baseline,
        "fresh": baseline.as_ref().is_some_and(|b| b.fingerprint == cfg.fingerprint()),
        "cycles": cycles.into_iter().take(20).collect::<Vec<_>>(),
        "candidates": candidates,
        "lessons": lessons,
        "strategy": strategy::load(&p.state_dir).map_err(rsi_error)?,
        "default_profile": octopus_core::profile::saved_default(&p.state_dir)
            .map(|(p, by)| json!({"profile": p.as_str(), "set_by": by})),
        "mode": if orchestrator { "orchestrated" } else { "independent" },
        "running": running(&s, &id),
        "goal": goal,
    })))
}

/// What RSI works towards. What is not asked for here stays as it was set
/// with `octopus rsi`.
#[derive(Deserialize)]
struct Setup {
    objective: String,
    model: String,
    /// The command that measures the objective.
    measure: String,
    /// It prints a number; it passes or fails otherwise.
    #[serde(default)]
    number: bool,
    /// Less of it is better.
    #[serde(default)]
    lower: bool,
    /// Commands that must keep passing.
    #[serde(default)]
    must_pass: Vec<String>,
    /// Paths it may not change.
    #[serde(default)]
    protect: Vec<String>,
    max_iterations: Option<u32>,
    max_minutes: Option<u64>,
}

/// Sets RSI up and turns it on.
async fn setup(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Setup>,
) -> ApiResult {
    let p = project(&s, &id)?;
    runs::thinks(&b.model)?;
    // How it works stays fixed while it keeps at a goal; the goal itself can
    // be edited.
    if goals::of(&s, &id).is_some_and(|g| g.state.runs()) {
        return Err(ApiError::bad("it works on a goal: pause it first"));
    }
    if b.max_iterations == Some(0) || b.max_minutes == Some(0) {
        return Err(ApiError::bad("a limit must be more than 0"));
    }
    let mut c = config::load(&p.state_dir)
        .map_err(rsi_error)?
        .unwrap_or_else(|| config::Config::new(""));
    b.objective.trim().clone_into(&mut c.objective);
    c.model = Some(b.model);
    let measure = b.measure.trim();
    let old = std::mem::take(&mut c.metrics);
    let mut goal = old
        .iter()
        .find(|m| m.primary)
        .cloned()
        .unwrap_or_else(|| passes("objective", measure));
    measure.clone_into(&mut goal.command);
    (goal.primary, goal.mandatory) = (true, false);
    goal.kind = match (b.number, goal.kind) {
        (false, _) => config::MetricKind::Pass,
        (true, k @ config::MetricKind::Number { .. }) => k,
        (true, config::MetricKind::Pass) => config::MetricKind::Number { pattern: None },
    };
    goal.direction = if b.lower {
        config::Direction::Lower
    } else {
        config::Direction::Higher
    };
    c.metrics.push(goal);
    for cmd in runs::commands(b.must_pass) {
        let m = old
            .iter()
            .find(|m| m.mandatory && m.command == cmd)
            .cloned()
            .unwrap_or_else(|| passes(&cmd, &cmd));
        if c.metrics.iter().all(|x| x.name != m.name) {
            c.metrics.push(m);
        }
    }
    c.protected = runs::commands(b.protect);
    if let Some(n) = b.max_iterations {
        c.budget.max_iterations = n;
    }
    if let Some(n) = b.max_minutes {
        c.budget.max_minutes = n;
    }
    c.enabled = true;
    c.check().map_err(rsi_error)?;
    config::save(&p.state_dir, &c).map_err(rsi_error)?;
    Ok(Json(json!({ "config": c })))
}

/// A command that must keep passing.
fn passes(name: &str, command: &str) -> config::Metric {
    config::Metric {
        name: name.to_owned(),
        command: command.to_owned(),
        kind: config::MetricKind::Pass,
        direction: config::Direction::Higher,
        primary: false,
        mandatory: true,
        min_effect: 0.0,
        tolerance: 0.0,
        target: None,
        timeout_secs: 600,
    }
}

#[derive(Deserialize)]
struct Control {
    action: String,
}

/// Turns RSI on or off. Off stops new cycles; one running ends after the
/// experiments under way. Its objective, metrics and budget are set with
/// `octopus rsi`.
async fn control(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Control>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let mut cfg = config::load(&p.state_dir)
        .map_err(rsi_error)?
        .ok_or_else(|| {
            ApiError::bad("RSI is not set up here: `octopus rsi set --objective ...`")
        })?;
    match b.action.as_str() {
        "enable" => {
            cfg.check().map_err(rsi_error)?;
            cfg.enabled = true;
        }
        "disable" => {
            cfg.enabled = false;
            goals::stopped(&s, &p).await;
        }
        other => return Err(ApiError::bad(format!("unknown action `{other}`"))),
    }
    config::save(&p.state_dir, &cfg).map_err(rsi_error)?;
    Ok(Json(json!({"enabled": cfg.enabled})))
}

async fn run(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let info = start_cycle(&s, &p).await?;
    Ok(Json(json!(info)))
}

/// Starts `octopus rsi run` for a project, one at a time.
pub(super) async fn start_cycle(s: &AppState, p: &Project) -> Result<RunInfo, ApiError> {
    let cfg = config::load(&p.state_dir)
        .map_err(rsi_error)?
        .ok_or_else(|| ApiError::bad("RSI is not set up here"))?;
    if !cfg.enabled {
        return Err(ApiError::bad("RSI is off"));
    }
    if cfg.model.is_none() {
        return Err(ApiError::bad(
            "RSI needs a model: `octopus rsi set --model <preset/model>`",
        ));
    }
    let id = project_id(p);
    if running(s, &id) || goals::of(s, &id).is_some_and(|g| g.state.runs()) {
        return Err(ApiError::bad("a cycle is running already"));
    }
    let args = vec![
        "rsi".to_owned(),
        "run".to_owned(),
        "--repo".to_owned(),
        p.repo.display().to_string(),
    ];
    let by = Doing {
        what: runs::What::Rsi,
        model: cfg.model,
        agent: None,
    };
    spawn_octopus(s, &p.repo, &p.state_dir, args, RUN_LABEL, by).await
}

#[derive(Deserialize, Default)]
struct Promote {
    #[serde(default)]
    accept_escalated: bool,
}

/// A candidate with its changes and measures, to decide on it.
async fn look(
    State(s): State<AppState>,
    UrlPath((id, candidate)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let seen = cycle::look(&p.repo, &p.state_dir, &candidate)
        .await
        .map_err(rsi_error)?
        .ok_or_else(|| ApiError::missing(format!("no candidate {candidate}")))?;
    Ok(Json(json!(seen)))
}

async fn promote(
    State(s): State<AppState>,
    UrlPath((id, candidate)): UrlPath<(String, String)>,
    body: Option<Json<Promote>>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let accept = body.is_some_and(|Json(b)| b.accept_escalated);
    let a = Archive::open(&p.state_dir).await.map_err(rsi_error)?;
    let kind = a
        .candidate(&candidate)
        .await
        .map_err(rsi_error)?
        .map(|k| k.kind);
    a.close().await;
    match kind {
        None => Err(ApiError::missing(format!("no candidate {candidate}"))),
        Some(Kind::Strategy) => Err(ApiError::bad("a strategy is tried, not promoted")),
        Some(Kind::Skill | Kind::Profile) => {
            let said = cycle::promote_harness(&p.repo, &p.state_dir, &candidate, accept)
                .await
                .map_err(rsi_error)?;
            Ok(Json(json!({"applied": said})))
        }
        Some(Kind::Project) => {
            let cfg = config::load(&p.state_dir)
                .map_err(rsi_error)?
                .ok_or_else(|| ApiError::bad("RSI is not set up here"))?;
            let v = cycle::promote(&p.repo, &p.state_dir, &cfg, &candidate, accept)
                .await
                .map_err(rsi_error)?;
            Ok(Json(
                json!({"applied": format!("version {}", v.short()), "version": v.to_string()}),
            ))
        }
    }
}

#[derive(Deserialize)]
struct StrategyControl {
    action: String,
    #[serde(default)]
    candidate: Option<String>,
}

async fn strategy_control(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<StrategyControl>,
) -> ApiResult {
    let p = project(&s, &id)?;
    match b.action.as_str() {
        "trial" => {
            let cfg = config::load(&p.state_dir)
                .map_err(rsi_error)?
                .ok_or_else(|| ApiError::bad("RSI is not set up here"))?;
            let c = b
                .candidate
                .ok_or_else(|| ApiError::bad("which strategy: `candidate`"))?;
            let t = strategy::start_trial(&p.state_dir, &cfg, &c)
                .await
                .map_err(rsi_error)?;
            Ok(Json(json!(t)))
        }
        "stop" => {
            let stopped = strategy::stop_trial(&p.state_dir)
                .await
                .map_err(rsi_error)?;
            Ok(Json(json!({"stopped": stopped})))
        }
        other => Err(ApiError::bad(format!("unknown action `{other}`"))),
    }
}
