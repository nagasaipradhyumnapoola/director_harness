//! Scheduled automations (ADR-046): kept by project, run by the server once
//! their time comes.

use std::time::Duration;

use chrono::Utc;
use director_core::automations::{self, Automation, Due, Outcome};

use super::*;

/// How often schedules are looked at. Cron's smallest step is a minute.
const TICK: Duration = Duration::from_secs(30);
/// How long a precheck may take.
const PRECHECK_LIMIT: Duration = Duration::from_secs(300);

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/automations", get(list).post(save))
        .route(
            "/projects/{id}/automations/{name}",
            axum::routing::delete(remove),
        )
        .route("/projects/{id}/automations/{name}/run", post(run_now))
}

fn listed(a: &Automation) -> Value {
    let mut v = json!(a);
    v["next"] = json!(a.enabled.then(|| a.next(Utc::now())).flatten());
    v
}

async fn list(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let all = automations::load(&p.state_dir).map_err(ApiError::internal)?;
    Ok(Json(Value::Array(all.iter().map(listed).collect())))
}

#[derive(Debug, Deserialize)]
struct NewAutomation {
    name: String,
    schedule: String,
    #[serde(default)]
    task: String,
    #[serde(default)]
    rsi: bool,
    #[serde(default)]
    checks: Vec<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    precheck: Option<String>,
    #[serde(default)]
    grace_minutes: Option<u32>,
    #[serde(default)]
    enabled: Option<bool>,
}

/// Adds an automation, or changes the one of that name. A changed one keeps
/// what it has handled, so it does not run for a window it already had.
async fn save(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<NewAutomation>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let mut all = automations::load(&p.state_dir).map_err(ApiError::internal)?;
    let old = all.iter().position(|a| a.name == b.name);
    let now = Utc::now();
    let a = Automation {
        name: b.name,
        schedule: b.schedule,
        task: if b.rsi {
            super::rsi::RUN_LABEL.into()
        } else {
            b.task
        },
        rsi: b.rsi,
        checks: b.checks,
        model: b.model,
        agent: b.agent,
        precheck: b.precheck.filter(|c| !c.trim().is_empty()),
        grace_minutes: b.grace_minutes.unwrap_or(60),
        enabled: b.enabled.unwrap_or(true),
        created_at: old.map_or(now, |i| all[i].created_at),
        handled: old.map_or(Some(now), |i| all[i].handled.or(Some(now))),
        last: old.and_then(|i| all[i].last.clone()),
    };
    a.check().map_err(ApiError::bad)?;
    for t in [&a.model, &a.agent].into_iter().flatten() {
        if !advisor::valid_target(t) {
            return Err(ApiError::bad(
                "`model` or `agent` must be an agent id or preset/model",
            ));
        }
    }
    let v = listed(&a);
    match old {
        Some(i) => all[i] = a,
        None => all.push(a),
    }
    automations::save(&p.state_dir, &all).map_err(ApiError::internal)?;
    Ok(Json(v))
}

async fn remove(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let mut all = automations::load(&p.state_dir).map_err(ApiError::internal)?;
    let before = all.len();
    all.retain(|a| a.name != name);
    if all.len() == before {
        return Err(ApiError::missing(format!("no automation `{name}`")));
    }
    automations::save(&p.state_dir, &all).map_err(ApiError::internal)?;
    Ok(Json(json!({ "removed": name })))
}

/// Runs it now, precheck and all, whatever its schedule says.
async fn run_now(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let a = automations::load(&p.state_dir)
        .map_err(ApiError::internal)?
        .into_iter()
        .find(|a| a.name == name)
        .ok_or_else(|| ApiError::missing(format!("no automation `{name}`")))?;
    let o = fire(&s, &p, &a).await;
    if let Some(last) = automations::load(&p.state_dir)
        .ok()
        .and_then(|all| all.into_iter().find(|x| x.name == name))
    {
        // Outside its schedule: what it handled stays as it was.
        let _ = automations::record(
            &p.state_dir,
            &name,
            last.handled.unwrap_or(last.created_at),
            o.clone(),
        );
    }
    Ok(Json(json!(o)))
}

/// The precheck, then the run.
async fn fire(s: &AppState, p: &Project, a: &Automation) -> Outcome {
    let at = Utc::now();
    let out = |what: &str, run_id: Option<String>, detail: String| Outcome {
        at,
        what: what.into(),
        run_id,
        detail: detail.chars().take(2000).collect(),
    };
    if let Some(c) = &a.precheck {
        match director_tools::run_shell(c, &p.repo, PRECHECK_LIMIT).await {
            Ok(r) if r.exit_code == Some(0) => {}
            Ok(r) if r.timed_out => {
                return out("failed", None, "the precheck took too long".into());
            }
            Ok(r) => {
                let tail: String = r
                    .output
                    .trim()
                    .lines()
                    .rev()
                    .take(5)
                    .collect::<Vec<_>>()
                    .join("\n");
                return out("nothing to do", None, tail);
            }
            Err(e) => return out("failed", None, format!("the precheck did not start: {e}")),
        }
    }
    if a.rsi {
        return match super::rsi::start_cycle(s, p).await {
            Ok(r) => out("started", Some(r.id), String::new()),
            Err(e) => out("failed", None, e.1),
        };
    }
    match spawn_run(
        s,
        &p.repo,
        &p.state_dir,
        &a.task,
        a.model.as_deref(),
        a.agent.as_deref(),
        &a.checks,
    )
    .await
    {
        Ok(r) => out("started", Some(r.id), String::new()),
        Err(e) => out("failed", None, e.1),
    }
}

/// Every project's automations, as their time comes. A window is marked
/// handled before anything runs, so a server stopped half-way does not run
/// it twice.
pub(super) async fn run_due(s: AppState) {
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        for p in projects(&s.0.home) {
            let Ok(all) = automations::load(&p.state_dir) else {
                continue;
            };
            for a in all {
                let now = Utc::now();
                match a.due(now) {
                    Due::Not => {}
                    Due::Missed(w) => {
                        let o = Outcome {
                            at: now,
                            what: "missed".into(),
                            run_id: None,
                            detail: format!(
                                "its {} window passed more than {} minutes ago",
                                w.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M"),
                                a.grace_minutes
                            ),
                        };
                        let _ = automations::record(&p.state_dir, &a.name, w, o);
                    }
                    Due::Run(w) => {
                        let starting = Outcome {
                            at: now,
                            what: "starting".into(),
                            run_id: None,
                            detail: String::new(),
                        };
                        if automations::record(&p.state_dir, &a.name, w, starting).is_err() {
                            continue;
                        }
                        let o = fire(&s, &p, &a).await;
                        let _ = automations::record(&p.state_dir, &a.name, w, o);
                    }
                }
            }
        }
    }
}
