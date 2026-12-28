//! What was closed last, so that it can be opened once more with its
//! conversation (ADR-093). Of each project a few are kept.

use std::path::{Path, PathBuf};

use axum::extract::{Path as UrlPath, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use octopus_agents::chat::{Talk, seconds};
use octopus_core::worktrees;
use octopus_terminal::Size;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{ApiError, ApiResult, AppState, asleep, chats, project, server_dir, support, terminal};

/// How many of a project are kept.
const KEPT: usize = 100;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/closed", get(list))
        .route("/projects/{id}/closed/{key}", post(reopen))
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum What {
    Chat {
        talk: Box<Talk>,
    },
    Agent {
        how: Box<asleep::How>,
        session: String,
    },
    Shell {
        shell: String,
    },
}

#[derive(Serialize, Deserialize)]
struct Closed {
    owner: String,
    title: String,
    /// The workspace it was in, with its folder.
    place: Option<(String, PathBuf)>,
    /// Seconds since 1970.
    at: u64,
    what: What,
}

/// What is to be kept of a terminal that is about to be closed.
pub(super) struct Before(Closed);

fn folder(s: &AppState) -> PathBuf {
    server_dir(&s.0.home).join("closed")
}

fn read(file: &Path) -> Option<Closed> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// Those of a project with their keys, the newest first.
fn all(s: &AppState, project: &str) -> Vec<(String, Closed)> {
    let files = std::fs::read_dir(folder(s)).into_iter().flatten().flatten();
    let mut found: Vec<_> = files
        .filter_map(|f| {
            let key = f.path().file_stem()?.to_str()?.to_owned();
            let c = read(&f.path()).filter(|c| c.owner == project)?;
            Some((key, c))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found
}

fn write(s: &AppState, c: &Closed) -> std::io::Result<()> {
    let dir = folder(s);
    std::fs::create_dir_all(&dir)?;
    // Their names are in the order they were closed in.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let key = format!("{:020}", now.unwrap_or_default().as_nanos());
    std::fs::write(dir.join(format!("{key}.json")), serde_json::to_vec(c)?)?;
    for (old, _) in all(s, &c.owner).into_iter().skip(KEPT) {
        let _ = std::fs::remove_file(dir.join(format!("{old}.json")));
    }
    Ok(())
}

fn keep(s: &AppState, c: &Closed) {
    if let Err(e) = write(s, c) {
        let why = format!("what was closed was not kept: {}", e.kind());
        support::log(&s.0.home, &why);
    }
}

/// Keeps a chat the user closes. One in which nothing was said is no loss.
pub(super) fn chat(s: &AppState, talk: Talk) {
    if talk.messages() > 0 {
        keep(s, &of_chat(talk));
    }
}

/// Keeps a chat that closes by itself, and says whether it is safe: it does
/// not push out what the user closed.
pub(super) fn settled(s: &AppState, talk: Talk) -> bool {
    if talk.messages() == 0 {
        return true;
    }
    if all(s, &talk.head.about.owner).len() >= KEPT {
        return false;
    }
    match write(s, &of_chat(talk)) {
        Ok(()) => true,
        Err(e) => {
            let why = format!("a chat was not settled: {}", e.kind());
            support::log(&s.0.home, &why);
            false
        }
    }
}

fn of_chat(talk: Talk) -> Closed {
    let a = &talk.head.about;
    Closed {
        owner: a.owner.clone(),
        title: talk.head.title.clone().unwrap_or_else(|| a.name.clone()),
        place: a.place.clone().map(|p| (p, a.folder.clone())),
        at: seconds(),
        what: What::Chat {
            talk: Box::new(talk),
        },
    }
}

/// Looks at a terminal before it is closed; `None` when there is nothing in
/// it that could be opened again.
pub(super) fn terminal(s: &AppState, id: &str) -> Option<Before> {
    let t = s.0.terminals.info(id).ok()?;
    if t.lead.is_some() {
        return None;
    }
    let (what, folder) = match t.kind.as_str() {
        "agent" => {
            let how = Box::new(asleep::how(s, id)?);
            let folder = how.folder.clone();
            let session = t.session.clone()?;
            (What::Agent { how, session }, Some(folder))
        }
        "shell" | terminal::WSL => {
            let shell = terminal::shell_named(&t.title)?;
            let repo = project(s, &t.owner).ok()?.repo;
            let root = worktrees::root(&s.0.home, &repo).ok();
            let folder = root.zip(t.place.as_ref()).map(|(r, p)| r.join(p));
            (What::Shell { shell }, folder)
        }
        _ => return None,
    };
    let place = t.place.and_then(|p| Some((p, folder?)));
    Some(Before(Closed {
        owner: t.owner,
        title: t.title,
        place,
        at: seconds(),
        what,
    }))
}

pub(super) fn done(s: &AppState, b: &Before) {
    keep(s, &b.0);
}

async fn list(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    project(&s, &id)?;
    let all: Vec<_> = all(&s, &id)
        .into_iter()
        .map(|(key, c)| {
            let kind = match c.what {
                What::Chat { .. } => "chat",
                What::Agent { .. } => "agent",
                What::Shell { .. } => "shell",
            };
            json!({"key": key, "title": c.title, "kind": kind, "at": c.at,
                "place": c.place.map(|(name, _)| name)})
        })
        .collect();
    Ok(Json(json!(all)))
}

/// Its workspace may have gone with it, when nothing was in there. A
/// conversation is bound to its folder, so that one is made anew.
async fn have_folder(s: &AppState, project: &str, c: &Closed) -> Result<(), ApiError> {
    let Some((name, folder)) = c.place.as_ref().filter(|(_, f)| !f.is_dir()) else {
        return Ok(());
    };
    let p = super::project(s, project)?;
    // The home may be reached by another way than the folder was noted by:
    // through a link, or by a short name on Windows.
    let home = s.0.home.canonicalize().unwrap_or_else(|_| s.0.home.clone());
    let is_at = |home: &Path| {
        let there = worktrees::root(home, &p.repo).map(|r| r.join(name));
        there.is_ok_and(|t| terminal::plain(&t) == terminal::plain(folder))
    };
    if !is_at(&s.0.home) && !is_at(&home) {
        return Err(ApiError::bad(format!(
            "{} is gone, so it cannot go on there",
            folder.display()
        )));
    }
    let made = worktrees::create(&s.0.home, &p.repo, name, None)
        .await
        .map_err(ApiError::bad)?;
    terminal::beside(s, &p, &made);
    Ok(())
}

/// Opens one again, as it was.
async fn reopen(
    State(s): State<AppState>,
    UrlPath((id, key)): UrlPath<(String, String)>,
    Json(size): Json<Size>,
) -> ApiResult {
    let p = project(&s, &id)?;
    // The key is part of a file's name.
    let file = folder(&s).join(format!("{key}.json"));
    let digits = key.bytes().all(|b| b.is_ascii_digit());
    let c = digits
        .then(|| read(&file))
        .flatten()
        .filter(|c| c.owner == id)
        .ok_or_else(|| ApiError::missing("it is not kept any more"))?;
    have_folder(&s, &id, &c).await?;
    let (place, folder) = c.place.unzip();
    let opened = match c.what {
        What::Chat { talk } => json!({"chat": chats::reopen(&s, *talk)}),
        What::Agent { how, session } => {
            let mut spec = asleep::go_on(&s, &p, &how, Some(session), size)?;
            spec.place = place;
            let t = s.0.terminals.open(spec)?;
            let _ = s.0.terminals.rename(&t.id, &c.title);
            asleep::remember(&s, &t.id, *how);
            let _ = asleep::keep(&s);
            json!({"terminal": s.0.terminals.info(&t.id).unwrap_or(t)})
        }
        What::Shell { shell } => {
            let b = terminal::Open::in_shell(shell);
            let spec = terminal::with_env(&s, &p, &b, octopus_core::secrets::For::User)?;
            let spec = octopus_terminal::Spec {
                size,
                cwd: folder.or(spec.cwd),
                place,
                ..spec
            };
            json!({"terminal": s.0.terminals.open(spec)?})
        }
    };
    let _ = std::fs::remove_file(file);
    Ok(Json(opened))
}
