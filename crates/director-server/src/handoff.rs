//! What one agent said, for another to go on with (row O-A18). The user asks
//! for it, sees it, and chooses who gets it: nothing is sent from here.

use std::time::SystemTime;

use director_agents::sessions::{self, Harness, Session};
use director_agents::settings;

use super::*;

/// How much of a conversation goes along. It may have to fit on a command
/// line, which Windows ends at 32,767 characters.
const BUDGET: usize = 12_000;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/projects/{id}/handoff", get(show))
}

#[derive(Deserialize)]
struct Of {
    terminal: Option<String>,
    run: Option<String>,
    chat: Option<String>,
}

/// Who worked, where and since when.
struct From {
    name: String,
    harness: Option<Harness>,
    folder: PathBuf,
    since: chrono::DateTime<chrono::Utc>,
    /// Of a run: what it was to do and how that ended.
    did: Option<(String, String)>,
}

async fn show(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<Of>,
) -> ApiResult {
    let p = project(&s, &id)?;
    if let Some(c) = &q.chat {
        let t = chats::one(&s, &id, c)?.talk();
        let name = &t.head.about.name;
        return Ok(Json(json!({
            "from": name,
            "messages": t.messages(),
            "text": format!(
                "{name} worked in this folder before you. What was said, the newest last; `git log` \
                 and `git diff` show what it changed.\n\n{}\n--- Next request\n",
                t.told(BUDGET)
            ),
        })));
    }
    let folder = async |place: Option<&str>| match place {
        Some(n) => review::folder(&s, &p, Some(n)).await,
        None => Ok(p.repo.clone()),
    };
    let from = match (q.terminal, q.run) {
        (Some(t), None) => {
            let i = s.0.terminals.info(&t)?;
            if i.owner != id {
                return Err(ApiError::missing(format!("no terminal `{t}`")));
            }
            if i.kind != "agent" || !i.here {
                return Err(ApiError::bad(
                    "only what an agent on this computer said can be handed over",
                ));
            }
            From {
                harness: Harness::ALL.into_iter().find(|h| h.label() == i.title),
                name: i.title,
                folder: match i.place.as_deref() {
                    Some(n) => lanes::work_folder(&s, &p, n).await?,
                    None => p.repo.clone(),
                },
                since: i.started_at,
                did: None,
            }
        }
        (None, Some(r)) => {
            let i =
                s.0.runs
                    .lock()
                    .map_err(ApiError::internal)?
                    .get(&r)
                    .map(|e| e.info.clone())
                    .filter(|i| i.project == id)
                    .ok_or_else(|| ApiError::missing(format!("no run `{r}`")))?;
            let end = run_end(&i.log, Some(&i));
            From {
                harness: i.agent.as_deref().and_then(Harness::parse),
                name: i.agent.or(i.model).unwrap_or_else(|| "Director".into()),
                folder: folder(i.place.as_deref()).await?,
                since: i.started_at,
                did: Some((i.task, format!("{} {}", end.state, end.text))),
            }
        }
        _ => return Err(ApiError::bad("a terminal or a run is handed over")),
    };
    let home = s.0.home.clone();
    let v = tokio::task::spawn_blocking(move || tell(&home, &from))
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(v))
}

fn tell(home: &Path, from: &From) -> Value {
    let said = from.harness.and_then(|h| session(home, h, from));
    let text = match (&said, &from.did) {
        (Some(s), _) => sessions::reconstruct(s, "", BUDGET),
        (None, Some((task, end))) => format!(
            "{} worked in this folder before you. Its task:\n{}\n\nHow that ended: {}\n\n\
             `git log` and `git diff` show what it changed.\n\n--- Next request\n",
            from.name,
            cut(task),
            cut(end)
        ),
        (None, None) => format!(
            "{} worked in this folder before you. What it said could not be read; `git log` and \
             `git diff` show what it changed.\n\n--- Next request\n",
            from.name
        ),
    };
    json!({
        "from": from.name,
        "messages": said.map_or(0, |s| s.summary.messages),
        "text": text,
    })
}

fn cut(s: &str) -> String {
    s.trim().chars().take(BUDGET / 3).collect()
}

/// The conversation `from` had, in the account it runs as.
fn session(home: &Path, h: Harness, from: &From) -> Option<Session> {
    let own = settings::launch_env(home, h.agent_id()).ok()?;
    let root = match own.into_iter().next() {
        Some((_, dir)) => h.root_in(Path::new(&dir)),
        None => h.root()?,
    };
    sessions::latest_in(h, &root, &from.folder, SystemTime::from(from.since))
}
