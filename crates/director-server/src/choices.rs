//! How an agent starts from now on: its model, how much it may do without
//! asking, and the user's account it runs as (ADR-044, ADR-066).

use director_agents::{choices, settings};
use director_contracts::managed;

use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/agents/{id}/settings", post(set))
        .route("/agents/{id}/models", get(models))
}

fn agent(id: &str) -> Result<&'static director_agents::AgentSpec, ApiError> {
    managed::check_agent(id, false).map_err(ApiError::refused)?;
    director_agents::find(id).ok_or_else(|| ApiError::missing(format!("no agent `{id}`")))
}

/// How `id` starts with this, and an error if it cannot or may not.
pub(super) fn allowed(
    s: &AppState,
    id: &str,
    model: Option<&str>,
    mode: Option<settings::Mode>,
) -> Result<choices::Start, ApiError> {
    let how = choices::start(&s.0.home, agent(id)?, model, mode).map_err(ApiError::bad)?;
    managed::check_agent(id, how.full).map_err(ApiError::refused)?;
    Ok(how)
}

/// All of it at once: what is left out is the agent's usual.
async fn set(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<settings::AgentSettings>,
) -> ApiResult {
    let a = agent(&id)?;
    let can = choices::choices(a.id);
    let can_do = match b.permissions {
        Some(settings::Mode::Edits) => !can.edits.is_empty(),
        Some(settings::Mode::Full) => {
            managed::check_agent(&id, true).map_err(ApiError::refused)?;
            !can.full.is_empty()
        }
        _ => true,
    };
    if !can_do
        || (b.model.is_some() && can.model.is_empty())
        || (b.shared_server && can.alone.is_none())
    {
        return Err(ApiError::bad(format!(
            "{} cannot be started that way",
            a.name
        )));
    }
    if let Some(m) = &b.model {
        choices::check_model(m).map_err(ApiError::bad)?;
    }
    if let Some(n) = &b.account
        && !settings::accounts(&s.0.home, a.id).contains(n)
    {
        return Err(ApiError::bad(format!("no {} account {n}", a.name)));
    }
    let mut all = settings::load(&s.0.home).map_err(ApiError::bad)?;
    if b == settings::AgentSettings::default() {
        all.remove(a.id);
    } else {
        all.insert(a.id.to_owned(), b);
    }
    settings::save(&s.0.home, &all).map_err(ApiError::internal)?;
    Ok(Json(json!(choices::offer(&s.0.home, &all, a))))
}

async fn models(UrlPath(id): UrlPath<String>) -> ApiResult {
    Ok(Json(json!(choices::models(agent(&id)?).await)))
}
