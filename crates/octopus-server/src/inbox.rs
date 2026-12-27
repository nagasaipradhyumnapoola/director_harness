//! The inbox and notifications over the API (ADR-053), and the loop that
//! notices what is new.

use std::collections::HashSet;
use std::time::Duration;

use octopus_core::inbox::{self, Entry, Kind, Settings, Source};

use super::*;

const TICK: Duration = Duration::from_secs(2);
/// Older than this is not news, such as the past of a project just added.
const NEWS_MINUTES: i64 = 10;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/inbox", get(show))
        .route("/inbox/read", post(read))
        .route("/inbox/settings", post(settings))
        .route("/notify", post(notify))
}

/// How many of these are kept, and how many may come within a minute.
const KEPT: usize = 50;
const A_MINUTE: usize = 10;

/// What a script or an agent tells the user.
#[derive(Deserialize)]
struct Say {
    /// Where who says it works.
    folder: PathBuf,
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    needs_you: bool,
    /// The chat or terminal it says it from.
    chat: Option<String>,
    terminal: Option<String>,
}

/// The start of `s` in one line, without what a terminal would act on.
fn line(s: &str, most: usize) -> String {
    let s: String = s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    match s.char_indices().nth(most) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s,
    }
}

async fn notify(State(s): State<AppState>, Json(b): Json<Say>) -> ApiResult {
    let (p, place) = browser::whose(&s, &b.folder)?;
    let title = line(&b.title, 80);
    if title.is_empty() {
        return Err(ApiError::bad("there is nothing to say"));
    }
    let id = p.id();
    let chat = b.chat.filter(|c| chats::one(&s, &id, c).is_ok());
    let terminal = b.terminal.filter(|t| {
        let mut all = s.0.terminals.list().into_iter();
        all.any(|x| x.id == *t && x.owner == id)
    });
    let (source, of) = match (chat, terminal, place) {
        (Some(c), ..) => (Source::Chat, c),
        (_, Some(t), _) => (Source::Terminal, t),
        (.., Some(w)) => (Source::Workspace, w),
        _ => (Source::Said, String::new()),
    };
    let at = chrono::Utc::now();
    let mut said = s.0.said.lock().map_err(ApiError::internal)?;
    let lately = said
        .iter()
        .filter(|e| at - e.at < chrono::Duration::minutes(1));
    if lately.count() >= A_MINUTE {
        return Err(ApiError::bad(
            "that is enough for now: the user was told ten things within a minute",
        ));
    }
    let mut raw = [0u8; 6];
    getrandom::fill(&mut raw).map_err(ApiError::internal)?;
    let raw: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let e = Entry {
        id: format!("said:{raw}"),
        project: id,
        project_name: p.name,
        kind: if b.needs_you {
            Kind::NeedsYou
        } else {
            Kind::Done
        },
        source,
        of,
        bot: None,
        title,
        detail: line(&b.body, 300),
        at,
        read: false,
        muted: false,
    };
    let v = json!(e);
    said.push(e);
    let over = said.len().saturating_sub(KEPT);
    said.drain(..over);
    Ok(Json(v))
}

/// Agents in terminals, which no journal knows of.
fn terminals(s: &AppState, projects: &[Project]) -> Vec<Entry> {
    let mut out = Vec::new();
    for t in s.0.terminals.list() {
        let Some(p) = projects.iter().find(|p| p.id() == t.owner) else {
            continue;
        };
        if t.kind != "agent" || t.asleep {
            continue;
        }
        let (kind, detail, at) = if let (true, Some(a)) = (t.running, &t.attention) {
            let said = if a.text.is_empty() {
                "It asks for you"
            } else {
                &a.text
            };
            (Kind::NeedsYou, said.to_owned(), a.at)
        } else if let Some(at) = t.ended_at {
            match (&t.ended_because, t.exit_code) {
                (Some(why), _) => (Kind::Problem, format!("Octopus ended it: {why}"), at),
                (None, Some(0)) => (Kind::Done, "It ended".to_owned(), at),
                (None, c) => {
                    let c = c.map_or_else(|| "unknown".to_owned(), |c| c.to_string());
                    (Kind::Problem, format!("It ended with exit code {c}"), at)
                }
            }
        } else {
            continue;
        };
        out.push(Entry {
            id: format!("terminal:{}:{}", t.id, at.timestamp_millis()),
            project: p.id(),
            project_name: p.name.clone(),
            kind,
            source: Source::Terminal,
            of: t.id.clone(),
            bot: None,
            title: t.title.clone(),
            detail,
            at,
            read: false,
            muted: false,
        });
    }
    out
}

async fn look(s: &AppState) -> Result<(Vec<Entry>, Settings), ApiError> {
    let families = runs::families(&s.0.home);
    let all: Vec<Project> = families.iter().map(|(p, _)| p.clone()).collect();
    let mut more = terminals(s, &all);
    more.extend(lanes::ended(s, &all));
    more.extend(chats::news(s, &all));
    more.extend(computer::asking(s, &all));
    more.extend(goals::news(s, &all));
    more.extend(s.0.said.lock().map_err(ApiError::internal)?.clone());
    let mut rows = Vec::new();
    for (p, own) in families {
        let mut tasks = Vec::new();
        // What is done in a workspace is the project's news.
        for at in std::iter::once(&p).chain(&own) {
            if let Ok(j) = s.journal(&at.state_dir).await {
                tasks.extend(j.recent_tasks(100).await.unwrap_or_default());
            }
        }
        rows.push((p, tasks));
    }
    inbox::collect(&s.0.home, &rows, more, chrono::Utc::now()).map_err(ApiError::internal)
}

fn counts(all: &[Entry]) -> Value {
    json!({
        "unread": all.iter().filter(|e| !e.read).count(),
        "needs_you": all.iter().filter(|e| e.kind == Kind::NeedsYou).count(),
    })
}

async fn show(State(s): State<AppState>) -> ApiResult {
    let (all, settings) = look(&s).await?;
    let mut v = counts(&all);
    v["entries"] = json!(all);
    v["settings"] = json!(settings);
    Ok(Json(v))
}

#[derive(Deserialize)]
struct Read {
    #[serde(default)]
    ids: Vec<String>,
    #[serde(default)]
    all: bool,
}

async fn read(State(s): State<AppState>, Json(b): Json<Read>) -> ApiResult {
    let (all, _) = look(&s).await?;
    let ids = if b.all {
        all.iter().map(|e| e.id.clone()).collect()
    } else {
        b.ids
    };
    inbox::mark_read(&s.0.home, &ids, &all).map_err(ApiError::internal)?;
    // Nothing else says that it no longer waits for the user.
    s.0.said
        .lock()
        .map_err(ApiError::internal)?
        .retain(|e| e.kind != Kind::NeedsYou || !ids.contains(&e.id));
    let r = show(State(s.clone())).await?;
    s.0.inbox
        .send_replace(json!({ "unread": r.0["unread"], "needs_you": r.0["needs_you"] }));
    Ok(r)
}

/// Changes what is told. What it is not given stays as it was.
#[derive(Deserialize)]
struct Change {
    /// A project to silence, or not to.
    project: Option<String>,
    muted: Option<bool>,
    sound: Option<bool>,
    needs_you: Option<bool>,
    problems: Option<bool>,
    done: Option<bool>,
}

async fn settings(State(s): State<AppState>, Json(c): Json<Change>) -> ApiResult {
    let mut now = inbox::settings(&s.0.home).map_err(ApiError::internal)?;
    if let (Some(id), Some(muted)) = (&c.project, c.muted) {
        let id = project(&s, id)?.id();
        now.muted.retain(|m| *m != id);
        if muted {
            now.muted.push(id);
        }
    }
    now.sound = c.sound.unwrap_or(now.sound);
    now.needs_you = c.needs_you.unwrap_or(now.needs_you);
    now.problems = c.problems.unwrap_or(now.problems);
    now.done = c.done.unwrap_or(now.done);
    inbox::save_settings(&s.0.home, &now).map_err(ApiError::internal)?;
    Ok(Json(json!(now)))
}

/// Tells of what is new until the server stops: the app through its stream,
/// and the phones paired with the project.
pub(super) async fn tell(s: AppState) {
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut known: Option<HashSet<String>> = None;
    loop {
        tick.tick().await;
        let Ok((all, settings)) = look(&s).await else {
            continue;
        };
        let c = counts(&all);
        s.0.inbox.send_if_modified(|v| {
            let new = *v != c;
            if new {
                v.clone_from(&c);
            }
            new
        });
        let now = chrono::Utc::now();
        let ids: HashSet<String> = all.iter().map(|e| e.id.clone()).collect();
        // What was there when the server started is no news.
        if let Some(known) = &known {
            for e in all.iter().filter(|e| {
                !known.contains(&e.id)
                    && !e.read
                    && settings.tells(e)
                    && now - e.at < chrono::Duration::minutes(NEWS_MINUTES)
            }) {
                let _ =
                    s.0.notices
                        .send(json!({ "type": "notify", "entry": e, "sound": settings.sound }));
                tokio::spawn(to_phones(s.clone(), e.clone()));
            }
        }
        known = Some(ids);
    }
}

/// Phones are reached through the project's cloud, where there is one.
async fn to_phones(s: AppState, e: Entry) {
    let Ok(p) = project(&s, &e.project) else {
        return;
    };
    if !p.state_dir.join("cloud").join("config.json").is_file() {
        return;
    }
    let args = vec![
        "cloud".to_owned(),
        "notify".to_owned(),
        "--json".to_owned(),
        format!("--repo={}", p.repo.display()),
        format!("--title={}: {}", e.project_name, e.title),
        format!("--tag={}", e.id),
        "--".to_owned(),
        e.detail,
    ];
    let _ = cloud::octopus(&s, args, Vec::new()).await;
}
