//! Agents side by side, each in its own workspace, and their work landing in
//! the project (ADR-054). What collides is put to the agent whose work it
//! is, in its own terminal, and landed once it settled it; the user sees no
//! conflict to solve.

use std::time::Duration;

use director_connect::Programs;
use director_connect::landing::{Landing, Lanes};
use director_core::inbox::{Entry, Kind, Source};
use director_core::worktrees;

use super::*;

/// How often an agent is asked in vain before the user is.
const ASKS: u32 = 3;
const ANSWER: Duration = Duration::from_secs(45 * 60);
const LOOK: Duration = Duration::from_secs(3);

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/lanes", get(show).post(create))
        .route("/projects/{id}/lanes/{name}/land", post(land))
        .route("/projects/{id}/lanes/{name}/remove", post(remove))
}

/// How the landing of one workspace goes.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Step {
    /// `landing`, `asked` (its agent), `landed`, `nothing`, `clash`,
    /// `failed` or `stopped`.
    pub phase: &'static str,
    pub detail: String,
    /// What to tell its agent, when no agent is there to be told.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    pub at: chrono::DateTime<chrono::Utc>,
}

impl Step {
    fn under_way(&self) -> bool {
        matches!(self.phase, "landing" | "asked")
    }
}

fn set(s: &AppState, p: &Project, name: &str, phase: &'static str, detail: String) {
    put(s, p, name, phase, detail, None);
}

fn put(
    s: &AppState,
    p: &Project,
    name: &str,
    phase: &'static str,
    detail: String,
    prompt: Option<String>,
) {
    let step = Step {
        phase,
        detail,
        prompt,
        at: chrono::Utc::now(),
    };
    if let Ok(mut all) = s.0.landings.lock() {
        all.insert((p.id(), name.to_owned()), step);
    }
}

/// The landings that ended, for the inbox.
pub(super) fn ended(s: &AppState, projects: &[Project]) -> Vec<Entry> {
    let all = s.0.landings.lock().map(|l| l.clone()).unwrap_or_default();
    all.into_iter()
        .filter_map(|((id, name), step)| {
            let p = projects.iter().find(|p| p.id() == id)?;
            let kind = match step.phase {
                "landed" => Kind::Done,
                "clash" | "failed" | "stopped" => Kind::NeedsYou,
                _ => return None,
            };
            Some(Entry {
                id: format!("workspace:{id}:{name}:{}", step.at.timestamp_millis()),
                project: id,
                project_name: p.name.clone(),
                kind,
                source: Source::Workspace,
                of: name.clone(),
                bot: None,
                title: match kind {
                    Kind::Done => format!("{name} landed"),
                    _ => format!("{name} has not landed"),
                },
                detail: step.detail,
                at: step.at,
                read: false,
                muted: false,
            })
        })
        .collect()
}

async fn show(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let programs = Programs::on_path();
    let lanes = Lanes {
        programs: &programs,
        home: &s.0.home,
        repo: &p.repo,
    };
    let landings: serde_json::Map<String, Value> =
        s.0.landings
            .lock()
            .map_err(ApiError::internal)?
            .iter()
            .filter(|((of, _), _)| *of == id)
            .map(|((_, n), step)| (n.clone(), json!(step)))
            .collect();
    // A folder without git has no workspaces, which is no fault.
    match lanes.look().await {
        Ok(all) => Ok(Json(json!({ "lanes": all, "landings": landings }))),
        Err(t) => Ok(Json(
            json!({ "lanes": [], "landings": landings, "unavailable": t.to_string() }),
        )),
    }
}

/// A name that is taken until this is dropped, so that agents started at the
/// same moment do not all get the same one.
pub(super) struct Name {
    s: AppState,
    key: (String, String),
}

impl Name {
    pub fn as_str(&self) -> &str {
        &self.key.1
    }
}

impl Drop for Name {
    fn drop(&mut self) {
        if let Ok(mut taken) = self.s.0.names.lock() {
            taken.remove(&self.key);
        }
    }
}

/// A name nobody has yet: `claude-2`. Keep it until the workspace is there.
pub(super) async fn free_name(s: &AppState, p: &Project, like: &str) -> Result<Name, ApiError> {
    let all = worktrees::list(&s.0.home, &p.repo)
        .await
        .map_err(ApiError::bad)?;
    let root = worktrees::root(&s.0.home, &p.repo).map_err(ApiError::bad)?;
    let branches = director_tools::diff::git_output(
        &p.repo,
        None,
        &["branch", "--list", "--format=%(refname:short)"],
        Duration::from_secs(30),
    )
    .await
    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    .unwrap_or_default();
    let mut taken = s.0.names.lock().map_err(ApiError::internal)?;
    let name = (1..1000)
        .map(|n| format!("{like}-{n}"))
        .find(|n| {
            // A branch kept from an earlier one holds work. The folder is
            // looked for last: one made since the list was read is there.
            all.iter().all(|w| w.name != *n)
                && !taken.contains(&(p.id(), n.clone()))
                && !branches
                    .lines()
                    .any(|b| b == n || b.ends_with(&format!("/{n}")))
                && !root.join(n).exists()
        })
        .ok_or_else(|| ApiError::bad("there are too many workspaces"))?;
    let key = (p.id(), name);
    taken.insert(key.clone());
    Ok(Name { s: s.clone(), key })
}

#[derive(Deserialize)]
struct New {
    name: String,
    from: Option<String>,
}

async fn create(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<New>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let c = worktrees::create(&s.0.home, &p.repo, &b.name, b.from.as_deref())
        .await
        .map_err(ApiError::bad)?;
    Ok(Json(json!(c)))
}

#[derive(Deserialize)]
struct Remove {
    /// Also with work in it that is nowhere else.
    #[serde(default)]
    force: bool,
}

async fn remove(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
    Json(b): Json<Remove>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let inside = s.0.terminals.list();
    if inside
        .iter()
        .any(|t| t.running && t.owner == id && t.place.as_deref() == Some(&name))
        || runs::busy_in(&s, &id, &name)
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("something still runs in {name}; close it first"),
        ));
    }
    let r = worktrees::remove(&s.0.home, &p.repo, &name, false, b.force)
        .await
        .map_err(ApiError::bad)?;
    if let Ok(mut all) = s.0.landings.lock() {
        all.remove(&(id, name));
    }
    Ok(Json(json!(r)))
}

#[derive(Deserialize)]
struct Land {
    message: Option<String>,
}

async fn land(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
    Json(b): Json<Land>,
) -> ApiResult {
    let p = project(&s, &id)?;
    if !worktrees::list(&s.0.home, &p.repo)
        .await
        .map_err(ApiError::bad)?
        .iter()
        .any(|w| w.name == name)
    {
        return Err(ApiError::missing(format!("no workspace `{name}`")));
    }
    if runs::busy_in(&s, &id, &name) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("the run in {name} is still at work"),
        ));
    }
    {
        let mut all = s.0.landings.lock().map_err(ApiError::internal)?;
        let key = (id, name.clone());
        if all.get(&key).is_some_and(Step::under_way) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!("{name} is already landing"),
            ));
        }
        let step = Step {
            phase: "landing",
            detail: "Merging it with the newest project and running the checks".into(),
            prompt: None,
            at: chrono::Utc::now(),
        };
        all.insert(key, step);
    }
    tokio::spawn(bring_in(s.clone(), p, name, b.message));
    Ok(Json(json!({ "phase": "landing" })))
}

/// Lands `name`, asking its agent to settle what collides.
async fn bring_in(s: AppState, p: Project, name: String, message: Option<String>) {
    let programs = Programs::on_path();
    let lanes = Lanes {
        programs: &programs,
        home: &s.0.home,
        repo: &p.repo,
    };
    let mut asked = 0;
    loop {
        let (phase, detail, prompt) = match lanes.land(&name, message.as_deref()).await {
            Err(t) => return set(&s, &p, &name, "stopped", t.to_string()),
            Ok(Landing::Nothing) => {
                let d = "It holds nothing the project does not have".into();
                return set(&s, &p, &name, "nothing", d);
            }
            Ok(Landing::Landed {
                branch,
                files,
                checks_skipped,
                ..
            }) => {
                let mut d = match files.len() {
                    1 => format!("1 file is now on {branch}"),
                    n => format!("{n} files are now on {branch}"),
                };
                if checks_skipped {
                    d.push_str(". Its checks did not run: the workspace file is not trusted");
                }
                return set(&s, &p, &name, "landed", d);
            }
            Ok(Landing::Clash { files, prompt }) => (
                "clash",
                format!("Other work changed the same places in {}", files.join(", ")),
                prompt,
            ),
            Ok(Landing::Failed { check, prompt, .. }) => (
                "failed",
                format!("With the newest project in it, `{check}` fails"),
                prompt,
            ),
        };
        let its = s.0.terminals.list().into_iter().find(|t| {
            t.running && t.kind == "agent" && t.owner == p.id() && t.place.as_ref() == Some(&name)
        });
        let before = lanes.head(&name).await.ok();
        // What it is asked to merge.
        let newest = match lanes.newest().await {
            Ok(n) => n,
            Err(t) => return set(&s, &p, &name, "stopped", t.to_string()),
        };
        // One that works without a terminal is asked in a run of its own.
        if its.is_none()
            && asked < ASKS
            && let Some(run) = ask_again(&s, &p, &name, &prompt).await
        {
            asked += 1;
            let d = format!("{detail}. Its agent is bringing it up to date");
            set(&s, &p, &name, "asked", d);
            wait_run(&s, &run).await;
            let settled = matches!(lanes.ready(&name, &newest).await, Ok(Some(_)));
            if phase == "failed" || settled {
                // Whoever lands next can collide with it anew. That is not
                // one more time in vain.
                if phase == "clash" {
                    asked = 0;
                }
                set(&s, &p, &name, "landing", "Trying again".into());
                continue;
            }
            let d = format!("{detail}. Its agent did not settle it");
            return put(&s, &p, &name, phase, d, Some(prompt));
        }
        let told = match &its {
            Some(t) if asked < ASKS => s.0.terminals.say(&t.id, &prompt).await.is_ok(),
            _ => false,
        };
        if !told {
            return put(&s, &p, &name, phase, detail, Some(prompt));
        }
        asked += 1;
        set(
            &s,
            &p,
            &name,
            "asked",
            format!("{detail}. Its agent is bringing it up to date"),
        );
        let until = tokio::time::Instant::now() + ANSWER;
        loop {
            tokio::time::sleep(LOOK).await;
            if let Ok(Some(now)) = lanes.ready(&name, &newest).await
                && Some(&now) != before.as_ref()
            {
                break;
            }
            let there = its
                .as_ref()
                .and_then(|t| s.0.terminals.info(&t.id).ok())
                .is_some_and(|t| t.running);
            if !there || tokio::time::Instant::now() > until {
                let why = if there {
                    "Its agent did not settle it in time"
                } else {
                    "Its agent ended before it was settled"
                };
                let d = format!("{detail}. {why}");
                return put(&s, &p, &name, phase, d, Some(prompt));
            }
        }
        if phase == "clash" {
            asked = 0;
        }
        set(&s, &p, &name, "landing", "Trying again".into());
    }
}

/// Has whoever last worked in `name` settle what collides there.
async fn ask_again(s: &AppState, p: &Project, name: &str, prompt: &str) -> Option<String> {
    let last = runs::last_in(s, &p.id(), name)?;
    let repo = review::folder(s, p, Some(name)).await.ok()?;
    let state = director_core::home::project_state_dir(&s.0.home, &repo);
    let opts = RunOpts {
        label: Some(format!("Bring {name} up to date")),
        ..RunOpts::default()
    };
    let (model, agent) = (last.model.as_deref(), last.agent.as_deref());
    spawn_run_with(s, &repo, &state, prompt, model, agent, &[], &opts)
        .await
        .ok()
        .map(|r| r.id)
}

/// For an agent that starts: what the others are changing now, so that it
/// keeps out of their way.
pub(super) async fn neighbours(s: &AppState, p: &Project, but: &str) -> Option<String> {
    let programs = Programs::on_path();
    let lanes = Lanes {
        programs: &programs,
        home: &s.0.home,
        repo: &p.repo,
    };
    let mut busy = runs::places(s, &p.id());
    busy.extend(
        s.0.terminals
            .list()
            .into_iter()
            .filter(|t| t.running && t.kind == "agent" && t.owner == p.id())
            .filter_map(|t| t.place),
    );
    let others: Vec<String> = lanes
        .look()
        .await
        .ok()?
        .into_iter()
        .filter(|l| l.name != but && busy.contains(&l.name) && !l.files.is_empty())
        .map(|l| {
            let more = l.files.len().saturating_sub(15);
            let mut f = l.files;
            f.truncate(15);
            let rest = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            format!("{}: {}{rest}", l.name, f.join(", "))
        })
        .collect();
    (!others.is_empty()).then(|| {
        format!(
            "Other agents work on this project at the same time, each in its own copy. They are \
             changing these files now, so leave them alone unless your task needs them: {}.",
            others.join("; ")
        )
    })
}
