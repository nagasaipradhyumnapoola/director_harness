//! How an agent starts from now on: its model, how much it may do without
//! asking, and the user's account it runs as (ADR-044, ADR-066).

use director_agents::{choices, settings};
use director_contracts::managed;
use director_terminal::Size;

use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/agents/{id}/settings", post(set))
        .route("/agents/{id}/models", get(models))
        .route("/agents/{id}/account", get(account).post(set_account))
        .route("/agents/{id}/switching", post(set_switching))
        .route("/projects/{id}/sign-in", post(sign_in))
}

fn agent(id: &str) -> Result<&'static director_agents::AgentSpec, ApiError> {
    managed::check_agent(id, false).map_err(ApiError::refused)?;
    director_agents::find(id).ok_or_else(|| ApiError::missing(format!("no agent `{id}`")))
}

/// How `id` starts with this, and an error if it cannot or may not.
pub(super) fn allowed(
    s: &AppState,
    id: &str,
    told: choices::Told<'_>,
) -> Result<choices::Start, ApiError> {
    let how = choices::start(&s.0.home, agent(id)?, told).map_err(ApiError::bad)?;
    managed::check_agent(id, how.full).map_err(ApiError::refused)?;
    Ok(how)
}

/// All of it at once: what is left out is the agent's usual.
async fn set(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(mut b): Json<settings::AgentSettings>,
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
    if let Some(e) = &b.effort {
        choices::effort_args(a, e).map_err(ApiError::bad)?;
    }
    there(&s, a, b.account.as_deref())?;
    let mut all = settings::load(&s.0.home).map_err(ApiError::bad)?;
    // How it starts says nothing about this.
    b.switch_at_limit = all.get(a.id).is_some_and(|x| x.switch_at_limit);
    if b == settings::AgentSettings::default() {
        all.remove(a.id);
    } else {
        all.insert(a.id.to_owned(), b);
    }
    settings::save(&s.0.home, &all).map_err(ApiError::internal)?;
    Ok(Json(json!(choices::offer(&s.0.home, &all, a))))
}

pub(super) fn there(
    s: &AppState,
    a: &director_agents::AgentSpec,
    n: Option<&str>,
) -> Result<(), ApiError> {
    match n {
        Some(n) if !settings::accounts(&s.0.home, a.id).iter().any(|x| x == n) => {
            Err(ApiError::bad(format!("no {} account {n}", a.name)))
        }
        _ => Ok(()),
    }
}

/// Limits last a week at most: what was said before says nothing now.
const LIMITS: Duration = Duration::from_secs(7 * 24 * 3600);

/// What is known of the limits of all accounts.
pub(super) fn limits(home: &Path) -> Vec<director_agents::usage::Account> {
    let since = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let from = std::time::SystemTime::now()
        .checked_sub(LIMITS)
        .unwrap_or(std::time::UNIX_EPOCH);
    director_agents::usage::report(home, &since, from).limits
}

/// The accounts of an agent, the one it starts as, and how much of the
/// limits of each is gone.
async fn account(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let a = agent(&id)?;
    let home = s.0.home.clone();
    let read = move || {
        let its = settings::load(&home)?.remove(a.id).unwrap_or_default();
        let mut limits = limits(&home);
        limits.retain(|l| l.agent == a.id);
        Ok(json!({
            "accounts": settings::accounts(&home, a.id), "now": its.account, "limits": limits,
            "can": settings::account_var(a.id).is_some(), "switch": its.switch_at_limit,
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
    change(&s, a.id, |x| x.account.clone_from(&b.account))?;
    Ok(Json(json!({ "now": b.account })))
}

/// Changes one thing about how an agent starts.
pub(super) fn change(
    s: &AppState,
    agent: &str,
    f: impl FnOnce(&mut settings::AgentSettings),
) -> Result<(), ApiError> {
    let mut all = settings::load(&s.0.home).map_err(ApiError::bad)?;
    f(all.entry(agent.to_owned()).or_default());
    all.retain(|_, x| *x != settings::AgentSettings::default());
    settings::save(&s.0.home, &all).map_err(ApiError::internal)
}

#[derive(Deserialize)]
struct SignIn {
    agent: String,
    /// Made when it is not there yet.
    account: String,
    #[serde(flatten)]
    size: Size,
}

/// A terminal in which the user signs in to an account, with the agent
/// itself. Enter is theirs to press.
async fn sign_in(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<SignIn>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let a = agent(&b.agent)?;
    // It goes into a command line, so its name is checked first.
    settings::account_dir(&s.0.home, a.id, &b.account).map_err(ApiError::bad)?;
    if director_agents::locate(a).is_none() {
        return Err(ApiError::bad(format!("{} is not installed here", a.name)));
    }
    let line = format!("director agents login {} --account {}", a.id, b.account);
    let spec = terminal::with_line(&s, &p, &line, b.size)?;
    Ok(Json(json!(s.0.terminals.open(spec)?)))
}

#[derive(Deserialize)]
struct Switching {
    on: bool,
}

/// Whether chats go on as the next account at a limit.
async fn set_switching(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Switching>,
) -> ApiResult {
    let a = agent(&id)?;
    if settings::account_var(a.id).is_none() {
        return Err(ApiError::bad(format!("{} has no accounts", a.name)));
    }
    change(&s, a.id, |x| x.switch_at_limit = b.on)?;
    Ok(Json(json!({ "switch": b.on })))
}

async fn models(UrlPath(id): UrlPath<String>) -> ApiResult {
    Ok(Json(json!(choices::models(agent(&id)?).await)))
}
