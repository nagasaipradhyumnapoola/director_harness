//! What the agent CLIs used and how much of their limits is gone (rows
//! O-A04 and O-A16, ADR-068). Tokens are counted from the CLIs' own files;
//! money is an estimate at the prices the user gave, never a price Octopus
//! knows by itself.

use chrono::{Days, SecondsFormat, Utc};
use octopus_agents::usage;
use octopus_contracts::Usage;
use octopus_core::spending::{self, Prices};

use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/usage", get(show))
        .route("/balances", get(balances))
}

#[derive(Deserialize)]
struct Asked {
    days: Option<u64>,
}

/// The provider whose price list has the models of an agent.
fn provider(agent: &str) -> Option<&'static str> {
    match agent {
        "claude" => Some("anthropic"),
        "codex" => Some("openai"),
        "gemini" => Some("gemini"),
        _ => None,
    }
}

/// The last `days` days, today included.
pub fn report(home: &Path, days: u64) -> Result<Value, String> {
    let now = Utc::now();
    let from = now
        .checked_sub_days(Days::new(days.clamp(1, 366) - 1))
        .ok_or("too long ago")?;
    let since = from.format("%Y-%m-%d").to_string();
    let start = from
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .ok_or("no such day")?
        .and_utc();
    let prices = Prices::load(home)?;
    let r = usage::report(home, &since, start.into());
    let used: Vec<Value> = r
        .used
        .iter()
        .map(|u| {
            let model = provider(&u.agent).map(|p| format!("{p}/{}", u.model));
            let t = u.tokens;
            let all = Usage {
                model_calls: 1,
                // What went into the cache was read anew as well.
                tokens_in: t.input + t.kept + t.cached,
                tokens_out: t.output,
                tokens_cached: t.cached,
                tokens_written: t.kept,
                ..Usage::default()
            };
            let cost = model
                .as_deref()
                .and_then(|m| spending::cost(prices.get(m), &all));
            let mut v = json!(u);
            v["price_of"] = json!(model);
            v["cost_usd"] = json!(cost);
            v["price"] = json!(model.as_deref().and_then(|m| prices.get(m)));
            v
        })
        .collect();
    Ok(json!({
        "since": since,
        "now": now.to_rfc3339_opts(SecondsFormat::Secs, true),
        "used": used,
        "limits": r.limits,
    }))
}

/// What is left on the user's prepaid accounts. Each provider is asked with
/// its own key, and only when somebody looks.
async fn balances(State(s): State<AppState>) -> ApiResult {
    let accounts = Accounts::load(&s.0.home).map_err(ApiError::internal)?;
    let all = octopus_providers::balance::all(&accounts, s.0.keys.as_ref()).await;
    Ok(Json(json!(all)))
}

async fn show(State(s): State<AppState>, Query(q): Query<Asked>) -> ApiResult {
    let home = s.0.home.clone();
    let days = q.days.unwrap_or(30);
    tokio::task::spawn_blocking(move || report(&home, days))
        .await
        .map_err(ApiError::internal)?
        .map(Json)
        .map_err(ApiError::internal)
}
