//! Several agents at the same task, each in its own workspace (row O-J12).
//! Their work is compared, the one that is picked lands, and the others are
//! put away once it did. Nothing of theirs is lost: it stays on a branch.

use director_connect::Programs;
use director_connect::landing::Lanes;
use director_core::worktrees;

use super::*;

const FEWEST: usize = 2;
const MOST: usize = 6;
/// A program that was told to end keeps its folder in use a little longer.
const ENDING: Duration = Duration::from_secs(20);

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/races", post(start))
        .route("/projects/{id}/races/{race}/pick", post(pick))
        .route("/projects/{id}/races/{race}/remove", post(remove))
        .route("/projects/{id}/lanes/{name}/diff", get(diff))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Race {
    id: String,
    task: String,
    /// The workspaces of those who take part.
    places: Vec<String>,
    started_at: chrono::DateTime<chrono::Utc>,
}

fn file(p: &Project) -> PathBuf {
    p.state_dir.join("races.json")
}

fn read(p: &Project) -> Vec<Race> {
    std::fs::read(file(p))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Changes the project's races, one change at a time.
fn change<T>(
    s: &AppState,
    p: &Project,
    f: impl FnOnce(&mut Vec<Race>) -> T,
) -> Result<T, ApiError> {
    let _one = s.0.races.lock().map_err(ApiError::internal)?;
    let mut all = read(p);
    let before = all.clone();
    let out = f(&mut all);
    if all != before {
        let at = file(p);
        let new = at.with_extension("json.new");
        std::fs::create_dir_all(&p.state_dir).map_err(ApiError::internal)?;
        std::fs::write(
            &new,
            serde_json::to_vec_pretty(&all).map_err(ApiError::internal)?,
        )
        .map_err(ApiError::internal)?;
        std::fs::rename(&new, &at).map_err(ApiError::internal)?;
    }
    Ok(out)
}

async fn names(s: &AppState, p: &Project) -> Result<Vec<String>, ApiError> {
    let all = worktrees::list(&s.0.home, &p.repo)
        .await
        .map_err(ApiError::bad)?;
    Ok(all.into_iter().map(|w| w.name).collect())
}

/// Who races whom, of the workspaces that are `there`.
pub(super) fn current(s: &AppState, p: &Project, there: &[&str]) -> Result<Value, ApiError> {
    if read(p).is_empty() {
        return Ok(json!([]));
    }
    // Who is left alone races nobody.
    change(s, p, |all| {
        for r in all.iter_mut() {
            r.places.retain(|n| there.contains(&n.as_str()));
        }
        all.retain(|r| r.places.len() >= FEWEST);
        json!(all)
    })
}

#[derive(Deserialize)]
struct Start {
    task: String,
    places: Vec<String>,
}

async fn start(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(mut b): Json<Start>,
) -> ApiResult {
    let p = project(&s, &id)?;
    b.places.sort_unstable();
    b.places.dedup();
    if !(FEWEST..=MOST).contains(&b.places.len()) {
        return Err(ApiError::bad(format!(
            "{FEWEST} to {MOST} workspaces can be compared"
        )));
    }
    let there = names(&s, &p).await?;
    if let Some(n) = b.places.iter().find(|n| !there.contains(n)) {
        return Err(ApiError::missing(format!("no workspace `{n}`")));
    }
    let race = Race {
        id: new_id(),
        task: b.task.trim().chars().take(2_000).collect(),
        places: b.places,
        started_at: chrono::Utc::now(),
    };
    change(&s, &p, |all| {
        if let Some(n) = race
            .places
            .iter()
            .find(|n| all.iter().any(|r| r.places.contains(n)))
        {
            return Err(ApiError::bad(format!("{n} is being compared already")));
        }
        all.push(race.clone());
        Ok(Json(json!(race)))
    })?
}

fn new_id() -> String {
    format!("{:x}", chrono::Utc::now().timestamp_micros())
}

fn find(p: &Project, race: &str) -> Result<Race, ApiError> {
    read(p)
        .into_iter()
        .find(|r| r.id == race)
        .ok_or_else(|| ApiError::missing(format!("no comparison `{race}`")))
}

/// Everybody stays, and each lands or goes by itself.
async fn remove(
    State(s): State<AppState>,
    UrlPath((id, race)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    find(&p, &race)?;
    change(&s, &p, |all| all.retain(|r| r.id != race))?;
    Ok(Json(json!({ "removed": true })))
}

#[derive(Deserialize)]
struct Pick {
    name: String,
}

async fn pick(
    State(s): State<AppState>,
    UrlPath((id, race)): UrlPath<(String, String)>,
    Json(b): Json<Pick>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let r = find(&p, &race)?;
    if !r.places.contains(&b.name) {
        return Err(ApiError::missing(format!("{} takes no part in it", b.name)));
    }
    lanes::begin(&s, &p, &b.name)?;
    tokio::spawn(async move {
        lanes::bring_in(s.clone(), p.clone(), b.name.clone(), None).await;
        // Until it is in, the others may still be needed.
        if !lanes::landed(&s, &p, &b.name) {
            return;
        }
        let _ = change(&s, &p, |all| all.retain(|x| x.id != race));
        for name in r.places.iter().filter(|n| **n != b.name) {
            put_away(&s, &p, name).await;
        }
    });
    Ok(Json(json!({ "phase": "landing" })))
}

/// Ends who works in `name`, commits what it left, and removes the
/// workspace. Its branch stays.
async fn put_away(s: &AppState, p: &Project, name: &str) {
    let id = p.id();
    let running: Vec<String> =
        s.0.runs
            .lock()
            .map(|r| {
                r.values()
                    .map(|e| &e.info)
                    .filter(|i| i.status == "running" && i.project == id)
                    .filter(|i| i.place.as_deref() == Some(name))
                    .map(|i| i.id.clone())
                    .collect()
            })
            .unwrap_or_default();
    for run in &running {
        stop_run(s, run);
        let _ = tokio::time::timeout(ENDING, wait_run(s, run)).await;
    }
    for t in s.0.terminals.list() {
        if t.owner == id && t.place.as_deref() == Some(name) {
            let _ = s.0.terminals.close(&t.id);
        }
    }
    chats::close_in(s, &id, name).await;
    let programs = Programs::on_path();
    let lanes = Lanes {
        programs: &programs,
        home: &s.0.home,
        repo: &p.repo,
    };
    let until = tokio::time::Instant::now() + ENDING;
    let r = loop {
        match lanes.put_away(name).await {
            Err(_) if tokio::time::Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            done => break done,
        }
    };
    match r {
        Ok(()) => lanes::forget(s, p, name),
        Err(t) => lanes::say(
            s,
            p,
            name,
            format!("Another one landed, but this was kept: {t}"),
        ),
    }
}

/// All that a workspace changed, committed or not.
async fn diff(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let programs = Programs::on_path();
    let lanes = Lanes {
        programs: &programs,
        home: &s.0.home,
        repo: &p.repo,
    };
    let text = lanes
        .diff(&name)
        .await
        .map_err(|t| ApiError::bad(t.to_string()))?;
    Ok(Json(json!({ "diff": text })))
}
