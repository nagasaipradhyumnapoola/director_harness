//! The file with the user's choices for the app (ADR-096). The server only
//! keeps the text in order; the app knows what the names mean.

use std::collections::BTreeMap;

use director_core::preferences::{self, Preferences};

use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/preferences", get(read).post(set))
}

async fn read(State(s): State<AppState>) -> Result<Json<Preferences>, ApiError> {
    let home = s.0.home.clone();
    tokio::task::spawn_blocking(move || preferences::read(&home))
        .await
        .map(Json)
        .map_err(ApiError::internal)
}

#[derive(Deserialize)]
struct Changes {
    changes: BTreeMap<String, Value>,
}

async fn set(
    State(s): State<AppState>,
    Json(c): Json<Changes>,
) -> Result<Json<Preferences>, ApiError> {
    let home = s.0.home.clone();
    tokio::task::spawn_blocking(move || preferences::set(&home, &c.changes))
        .await
        .map_err(ApiError::internal)?
        .map(Json)
        .map_err(ApiError::bad)
}
