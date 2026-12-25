//! How an agent starts from now on: its model, how much it may do without
//! asking, and the user's account it runs as (ADR-044, ADR-066).

use director_agents::{choices, settings};
use director_contracts::managed;

use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/agents/{id}/settings", post(set))
        .route("/agents/{id}/models", get(models))
        .route("/agents/{id}/account", get(account).post(set_account))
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
    there(&s, a, b.account.as_deref())?;
    let mut all = settings::load(&s.0.home).map_err(ApiError::bad)?;
    if b == settings::AgentSettings::default() {
        all.remove(a.id);
    } else {
        all.insert(a.id.to_owned(), b);
    }
    settings::save(&s.0.home, &all).map_err(ApiError::internal)?;
    Ok(Json(json!(choices::offer(&s.0.home, &all, a))))
}

fn there(s: &AppState, a: &director_agents::AgentSpec, n: Option<&str>) -> Result<(), ApiError> {
    match n {
        Some(n) if !settings::accounts(&s.0.home, a.id).iter().any(|x| x == n) => {
            Err(ApiError::bad(format!("no {} account {n}", a.name)))
        }
        _ => Ok(()),
    }
}

/// Limits last a week at most: what was said before says nothing now.
const LIMITS: Duration = Duration::from_secs(7 * 24 * 3600);

/// The accounts of an agent, the one it starts as, and how much of the
/// limits of each is gone.
async fn account(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let a = agent(&id)?;
    let home = s.0.home.clone();
    let read = move || {
        let now = settings::load(&home)?.remove(a.id).and_then(|x| x.account);
        let since = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let from = std::time::SystemTime::now()
            .checked_sub(LIMITS)
            .unwrap_or(std::time::UNIX_EPOCH);
        let mut limits = director_agents::usage::report(&home, &since, from).limits;
        limits.retain(|l| l.agent == a.id);
        Ok(json!({
            "accounts": settings::accounts(&home, a.id), "now": now, "limits": limits,
        }))
    };
    tokio::task::spawn_blocking(read)
        .await
        .map_err(ApiError::internal)?
        .map(Json)
        .map_err(|e: String| ApiError::bad(e))
}

#[derive(Deserialize)]
struct As {
    /// Nothing is the agent's usual sign-in.
    account: Option<String>,
}

/// Chooses the account alone, and leaves how the agent starts otherwise.
async fn set_account(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<As>,
) -> ApiResult {
    let a = agent(&id)?;
    there(&s, a, b.account.as_deref())?;
    let mut all = settings::load(&s.0.home).map_err(ApiError::bad)?;
    all.entry(a.id.to_owned()).or_default().account = b.account.clone();
    all.retain(|_, x| *x != settings::AgentSettings::default());
    settings::save(&s.0.home, &all).map_err(ApiError::internal)?;
    Ok(Json(json!({ "now": b.account })))
}

async fn models(UrlPath(id): UrlPath<String>) -> ApiResult {
    Ok(Json(json!(choices::models(agent(&id)?).await)))
}
