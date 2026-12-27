//! Bots over the API, and the loop that does their work (ADR-052). Requests
//! are files in the project's state (see `director_core::bots`), so the
//! command line can add one while this server is the only one that runs
//! them: one at a time for each bot, the oldest first.

use std::time::Duration;

use director_core::automations::{self, RunEnd};
use director_core::bots::{
    self, Asker, Bot, Ended, Item, Paper, Post, Request, Room, State as Stage,
};
use director_core::{bot_kit, home, worktrees};

use super::*;

const TICK: Duration = Duration::from_secs(2);
/// How long one command a bot is shown the output of may take, and how much
/// of it is shown.
const GATHER_LIMIT: Duration = Duration::from_secs(120);
const GATHER_BYTES: usize = 24_000;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/bots/templates", get(templates))
        .route("/rooms", get(rooms).post(save_room))
        .route("/projects/{id}/bots", get(list).post(save))
        .route("/projects/{id}/bots/import", post(import))
        .route("/projects/{id}/bots/{name}", get(show))
        .route("/projects/{id}/bots/{name}/remove", post(remove))
        .route("/projects/{id}/bots/{name}/papers", post(papers))
        .route("/projects/{id}/bots/{name}/people", post(people))
        .route("/projects/{id}/bots/{name}/ask", post(ask))
        .route("/projects/{id}/bots/{name}/chats", post(chat))
        .route(
            "/projects/{id}/bots/{name}/items/{item}/files/{n}",
            get(file),
        )
        .route(
            "/projects/{id}/bots/{name}/items/{item}/{action}",
            post(item_do),
        )
}

async fn templates() -> Json<Value> {
    Json(json!(bot_kit::TEMPLATES))
}

fn load(p: &Project, name: &str) -> Result<Bot, ApiError> {
    bots::load(&p.state_dir, name).map_err(ApiError::missing)
}

fn summary(p: &Project, b: &Bot) -> Value {
    let items = bots::items(&p.state_dir, &b.name);
    let count = |s: Stage| items.iter().filter(|i| i.state == s).count();
    let mut v = json!(b);
    v["waiting"] = json!(count(Stage::Pending));
    v["active"] = json!(items.iter().rev().find(|i| i.state == Stage::Active));
    v["needs_you"] = json!(count(Stage::NeedsYou));
    v["last"] = json!(items.iter().rev().find(|i| i.state.over()));
    v
}

async fn list(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let all: Vec<Value> = bots::list(&p.state_dir)
        .iter()
        .map(|b| summary(&p, b))
        .collect();
    Ok(Json(json!(all)))
}

async fn show(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let b = load(&p, &name)?;
    let mut items = bots::items(&p.state_dir, &name);
    items.reverse();
    items.truncate(100);
    let mut v = summary(&p, &b);
    v["items"] = json!(items);
    v["lines"] = channels::lines(&s, &p, &b);
    v["chats"] = json!(bots::chats(&p.state_dir, &name).map_err(ApiError::internal)?);
    v["soul"] = json!(bots::read(&p.state_dir, &name, Paper::Soul).map_err(ApiError::internal)?);
    v["memory"] =
        json!(bots::read(&p.state_dir, &name, Paper::Memory).map_err(ApiError::internal)?);
    v["neighbours"] = json!(bots::neighbours(&s.0.home, &p.id(), &name, None));
    Ok(Json(v))
}

#[derive(Deserialize)]
struct SaveBot {
    #[serde(flatten)]
    bot: Value,
    #[serde(default)]
    soul: Option<String>,
    /// Refuse when a bot of this name exists.
    #[serde(default)]
    new: bool,
    /// The schedule of its template comes with it.
    #[serde(default)]
    schedule: bool,
}

/// Makes a bot or changes one. What it is not told stays as it was.
async fn save(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<SaveBot>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let bot = bot_kit::save(&p.state_dir, &b.bot, b.soul.as_deref(), b.new, b.schedule)
        .map_err(ApiError::bad)?;
    Ok(Json(summary(&p, &bot)))
}

async fn remove(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    for i in bots::items(&p.state_dir, &name) {
        if let (Stage::Active, Some(run)) = (i.state, &i.run_id) {
            stop_run(&s, run);
        }
    }
    if let Ok(b) = bots::load(&p.state_dir, &name) {
        channels::forget_keys(&s, &p, &b)?;
    }
    // Its schedules go with it, so their webhooks do too: the secret here
    // and the address at the relay.
    let mut all = automations::load(&p.state_dir).map_err(ApiError::internal)?;
    for a in all.iter_mut().filter(|a| a.bot.as_deref() == Some(&name)) {
        channels::forget_hook(&s, &p, a).await?;
    }
    bot_kit::retire(&s.0.home, &p.state_dir, &p.id(), &name).map_err(ApiError::bad)?;
    Ok(Json(json!({ "removed": name })))
}

#[derive(Deserialize)]
struct Papers {
    soul: Option<String>,
    memory: Option<String>,
}

async fn papers(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
    Json(b): Json<Papers>,
) -> ApiResult {
    let p = project(&s, &id)?;
    load(&p, &name)?;
    for (what, text) in [(Paper::Soul, b.soul), (Paper::Memory, b.memory)] {
        if let Some(t) = text {
            bots::write_paper(&p.state_dir, &name, what, &t).map_err(ApiError::bad)?;
        }
    }
    show(State(s), UrlPath((id, name))).await
}

#[derive(Deserialize)]
struct People {
    allow: Option<String>,
    deny: Option<String>,
}

async fn people(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
    Json(b): Json<People>,
) -> ApiResult {
    let p = project(&s, &id)?;
    if let Some(who) = b.allow {
        let mut bot = load(&p, &name)?;
        if !bot.who_can_ask.contains(&who) {
            bot.who_can_ask.push(who);
        }
        bots::save(&p.state_dir, &bot).map_err(ApiError::bad)?;
    }
    if let Some(who) = b.deny {
        for i in bots::deny(&p.state_dir, &name, &who).map_err(ApiError::bad)? {
            if let Some(run) = &i.run_id {
                stop_run(&s, run);
            }
        }
    }
    show(State(s), UrlPath((id, name))).await
}

#[derive(Deserialize)]
struct Ask {
    text: String,
    /// The first chat, without one.
    chat: Option<String>,
}

async fn ask(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
    Json(b): Json<Ask>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let bot = load(&p, &name)?;
    let mut r = Request::new(Asker::Owner, b.text);
    r.chat = b.chat;
    let i = bots::ask(&p.state_dir, &bot, r).map_err(|e| ApiError::bad(e.to_string()))?;
    Ok(Json(json!(i)))
}

#[derive(Deserialize)]
struct ChatDo {
    /// A new one is made without it.
    id: Option<String>,
    title: Option<String>,
    closed: Option<bool>,
}

async fn chat(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
    Json(b): Json<ChatDo>,
) -> ApiResult {
    let p = project(&s, &id)?;
    load(&p, &name)?;
    let title = b.title.as_deref();
    let c = match &b.id {
        None => bots::new_chat(&p.state_dir, &name, title.unwrap_or_default()),
        Some(c) => bots::change_chat(&p.state_dir, &name, c, title, b.closed),
    };
    Ok(Json(json!(c.map_err(ApiError::bad)?)))
}

/// A file that goes with an answer, for the owner to look at.
async fn file(
    State(s): State<AppState>,
    UrlPath((id, name, item, n)): UrlPath<(String, String, String, usize)>,
) -> Result<impl axum::response::IntoResponse, ApiError> {
    let p = project(&s, &id)?;
    let i = bots::item(&p.state_dir, &name, &item).map_err(ApiError::missing)?;
    let path = bots::attached(&p.state_dir, &i, n).map_err(ApiError::missing)?;
    let bytes = tokio::fs::read(path).await.map_err(ApiError::internal)?;
    // It is saved, never shown as a page of this server.
    Ok((
        [
            ("content-type", "application/octet-stream"),
            ("content-disposition", "attachment"),
            ("x-content-type-options", "nosniff"),
        ],
        bytes,
    ))
}

#[derive(Deserialize)]
struct ItemDo {
    #[serde(default)]
    text: String,
}

async fn item_do(
    State(s): State<AppState>,
    UrlPath((id, name, item, action)): UrlPath<(String, String, String, String)>,
    Json(b): Json<ItemDo>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let st = &p.state_dir;
    let i = match action.as_str() {
        "reply" => bots::reply(st, &name, &item, &b.text, false),
        "approve" => bots::reply(st, &name, &item, &b.text, true),
        "send" => bots::release(st, &name, &item),
        "cancel" => bots::cancel(st, &name, &item).inspect(|i| {
            if let Some(run) = &i.run_id {
                stop_run(&s, run);
            }
        }),
        "remember" | "forget" => bots::decide(st, &name, &item, action == "remember"),
        _ => return Err(ApiError::missing("no such action")),
    }
    .map_err(ApiError::bad)?;
    Ok(Json(json!(i)))
}

async fn rooms(State(s): State<AppState>) -> ApiResult {
    Ok(Json(json!(
        bots::rooms(&s.0.home).map_err(ApiError::internal)?
    )))
}

async fn save_room(State(s): State<AppState>, Json(r): Json<Room>) -> ApiResult {
    for m in &r.members {
        load(&project(&s, &m.project)?, &m.bot)?;
    }
    bots::save_room(&s.0.home, r).map_err(ApiError::bad)?;
    rooms(State(s)).await
}

#[derive(Deserialize)]
struct Bring {
    /// The folder, such as a Hermes or OpenClaw home.
    from: String,
    name: String,
    model: Option<String>,
    agent: Option<String>,
    /// Only say what there is.
    #[serde(default)]
    look: bool,
}

async fn import(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Bring>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let from = Path::new(b.from.trim());
    if b.look {
        let i = bot_kit::import(from).map_err(ApiError::bad)?;
        return Ok(Json(json!({ "found": i })));
    }
    let fields = json!({ "name": b.name, "model": b.model, "agent": b.agent });
    let (bot, found) = bot_kit::bring(&p.state_dir, from, &fields).map_err(ApiError::bad)?;
    Ok(Json(json!({ "bot": summary(&p, &bot), "found": found })))
}

/// Works through every bot's requests until the server stops.
pub(super) async fn work(s: AppState) {
    // An item a server before this one was at: its run is not ours to watch.
    for p in projects(&s.0.home) {
        for b in bots::list(&p.state_dir) {
            let end = Ended {
                text: "Director stopped while it was at this. Ask again to start over.".into(),
                ..Ended::default()
            };
            for i in bots::items(&p.state_dir, &b.name) {
                if i.state == Stage::Active {
                    let _ = bots::settle(&p.state_dir, &b, &i.id, &end, |_, _, _| Ok(()));
                }
            }
        }
    }
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        for p in projects(&s.0.home) {
            for b in bots::list(&p.state_dir) {
                let items = bots::items(&p.state_dir, &b.name);
                for i in items.iter().filter(|i| i.post == Some(Post::Due)) {
                    let sent = bots::change(&p.state_dir, &b.name, &i.id, |i| {
                        i.post = None;
                        Ok(())
                    });
                    if let Ok(i) = sent {
                        let (s, p, b) = (s.clone(), p.clone(), b.clone());
                        tokio::spawn(async move { channels::answer(&s, &p, &b, &i).await });
                    }
                }
                if !b.enabled || items.iter().any(|i| i.state == Stage::Active) {
                    continue;
                }
                let Some(i) = items.into_iter().find(|i| i.state == Stage::Pending) else {
                    continue;
                };
                // Marked before anything else, so the next tick leaves it.
                // Unless it was stopped since it was read.
                let taken = bots::change(&p.state_dir, &b.name, &i.id, |i| {
                    if i.state != Stage::Pending {
                        return Err("it does not wait any more".into());
                    }
                    i.state = Stage::Active;
                    i.updated_at = chrono::Utc::now();
                    i.run_id = None;
                    Ok(())
                });
                if let Ok(i) = taken {
                    tokio::spawn(one(s.clone(), p.clone(), b, i));
                }
            }
        }
    }
}

fn cancelled(p: &Project, i: &Item) -> bool {
    bots::item(&p.state_dir, &i.bot, &i.id).map_or(true, |i| i.state != Stage::Active)
}

/// Does one item, from what it needs to know to who hears of it.
async fn one(s: AppState, p: Project, b: Bot, i: Item) {
    let end = match begin(&s, &p, &b, &i).await {
        Ok(Some((run, folder))) => {
            let mut look = tokio::time::interval(TICK);
            let over = wait_run(&s, &run.id);
            tokio::pin!(over);
            let info = loop {
                tokio::select! {
                    info = &mut over => break info,
                    _ = look.tick() => if cancelled(&p, &i) {
                        stop_run(&s, &run.id);
                    },
                }
            };
            let e = run_end(&run.log, info.as_ref());
            let mut end = Ended {
                ok: e.ok,
                verified: e.verified,
                task_id: e.task_id,
                text: e.text,
                drafts: Vec::new(),
                folder: Some(folder),
            };
            if !cancelled(&p, &i) {
                end.drafts = google::write(&s, bots::drafts(&b, &i, &end)).await;
            }
            end
        }
        Ok(None) => return,
        Err(e) => Ended {
            text: e.1,
            ..Ended::default()
        },
    };
    let Ok(done) = bots::settle(&p.state_dir, &b, &i.id, &end, |from, to, what| {
        hand_on(&s, &p, &b, from, to, what)
    }) else {
        return;
    };
    if let Asker::Schedule(n) | Asker::Webhook(n) = &done.from
        && done.state.over()
    {
        let end = RunEnd {
            ok: done.state == Stage::Completed,
            detail: done.answer.clone().unwrap_or_default(),
            session: None,
        };
        let _ = automations::finish(&p.state_dir, n, &done.id, end);
    }
    channels::answer(&s, &p, &b, &done).await;
}

fn hand_on(
    s: &AppState,
    p: &Project,
    b: &Bot,
    from: &Item,
    to: &str,
    what: String,
) -> Result<(), String> {
    let m = bots::neighbours(&s.0.home, &p.id(), &b.name, from.room.as_deref())
        .into_iter()
        .find(|m| m.bot == to)
        .ok_or("they share no room")?;
    let q = project(s, &m.project).map_err(|e| e.1)?;
    let other = bots::load(&q.state_dir, &m.bot)?;
    let mut r = Request::new(Asker::Bot(b.name.clone()), what);
    r.room.clone_from(&from.room);
    r.hops = from.hops + 1;
    // What others wrote stays theirs through every bot it passes.
    r.outside = from.outside || b.reads_others();
    bots::ask(&q.state_dir, &other, r)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Gathers what the bot is shown and starts its run, in the folder it says;
/// `None` when it was cancelled meanwhile.
async fn begin(
    s: &AppState,
    p: &Project,
    b: &Bot,
    i: &Item,
) -> Result<Option<(RunInfo, PathBuf)>, ApiError> {
    let edits = bots::may_edit(b, i);
    // A yes is to what the bot made of what it saw then. Others may have
    // changed that since.
    let again = edits && i.approved;
    let mut gathered = if again {
        i.gathered.clone()
    } else {
        Vec::new()
    };
    for g in b.gather.iter().filter(|_| !again) {
        let Some(c) = bots::fill(g, &i.text) else {
            continue;
        };
        let printed = match director_tools::run_shell(&c, &p.repo, GATHER_LIMIT).await {
            Ok(r) if r.exit_code == Some(0) => r.output,
            Ok(r) if r.timed_out => "(it took too long)".into(),
            Ok(r) => format!(
                "(it failed with exit code {})\n{}",
                r.exit_code.unwrap_or(-1),
                r.output
            ),
            Err(e) => format!("(it did not start: {e})"),
        };
        gathered.push((c, director_tools::bound(&printed, GATHER_BYTES).0));
    }
    if !again && bots::has_google(b, i) {
        for (what, text) in google::gather(s, &b.google).await {
            gathered.push((what, director_tools::bound(&text, GATHER_BYTES).0));
        }
    }
    let others: Vec<String> = bots::neighbours(&s.0.home, &p.id(), &b.name, i.room.as_deref())
        .into_iter()
        .map(|m| m.bot)
        .collect();
    let task = bots::task(&p.state_dir, b, i, &gathered, &others).map_err(ApiError::internal)?;
    let (repo, state) = if b.edits {
        workspace(s, p, b).await?
    } else {
        (p.repo.clone(), p.state_dir.clone())
    };
    if cancelled(p, i) {
        return Ok(None);
    }
    let opts = RunOpts {
        read_only: !edits,
        bot: true,
        max_minutes: b.max_minutes,
        max_cost_usd: b.max_cost_usd,
        agent_model: b.agent_model.clone(),
        effort: b.effort.clone(),
        label: Some(format!(
            "@{}: {}",
            b.name,
            director_core::prompt::first_line(&i.text, 160)
        )),
        ..RunOpts::default()
    };
    let checks: &[String] = if edits { &b.checks } else { &[] };
    let (model, agent) = (b.model.as_deref(), b.agent.as_deref());
    let run = spawn_run_with(s, &repo, &state, &task, model, agent, checks, &opts).await?;
    // It may have been cancelled while the run started, and then stays so.
    let _ = bots::change(&p.state_dir, &b.name, &i.id, |now| {
        now.run_id = Some(run.id.clone());
        now.gathered = gathered;
        Ok(())
    });
    Ok(Some((run, repo)))
}

/// The bot's own copy of the project, made the first time. What it changes
/// there reaches the project when the owner takes it, not before.
async fn workspace(s: &AppState, p: &Project, b: &Bot) -> Result<(PathBuf, PathBuf), ApiError> {
    let name = b.workspace();
    let found = worktrees::list(&s.0.home, &p.repo)
        .await
        .map_err(ApiError::bad)?
        .into_iter()
        .find(|w| w.name == name)
        .map(|w| w.path);
    let path = match found {
        Some(path) => path,
        None => {
            worktrees::create(&s.0.home, &p.repo, &name, None)
                .await
                .map_err(|e| ApiError::bad(format!("making its workspace: {e}")))?
                .workspace
                .path
        }
    };
    let state = home::project_state_dir(&s.0.home, &path);
    Ok((path, state))
}
