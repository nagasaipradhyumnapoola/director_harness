//! Chats with agents in the app, over ACP (row O-A14, ADR-071).
//!
//! They belong to the server as terminals do. What was said is written to
//! `<home>/server/chats`, and a chat is there again, asleep, when Octopus
//! is back. The chats of one folder take turns, so that no two change its
//! files at the same time.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::time::Duration;

use axum::extract::DefaultBodyLimit;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use octopus_agents::chat::{
    About, Chat, Head, Image, Launch, Launcher, Message, Reply, Status, Talk, Way, seconds, speaks,
    talks, way,
};
use octopus_agents::limited;
use octopus_agents::mcp::To;
use octopus_agents::settings::{self, Mode};
use octopus_agents::{AgentSpec, find};
use octopus_contracts::managed;
use octopus_core::inbox::{Entry, Kind, Source};
use octopus_core::secrets::{self, For, Place};
use octopus_terminal::Size;

use super::terminal::{self, Where, plain};
use super::*;

/// The most of one picture in base64, and the most of them in a message.
const PICTURE: usize = 8 * 1024 * 1024;
const PICTURES: usize = 6;
const FILES: usize = 50;
/// Changes that come faster are told as one.
const PACE: Duration = Duration::from_millis(60);
/// How long after a change it is written down.
const WRITE: Duration = Duration::from_secs(1);

pub(super) fn routes() -> Router<AppState> {
    let limit = DefaultBodyLimit::max(PICTURE * PICTURES + 1024 * 1024);
    Router::new()
        .route("/chats", get(everywhere))
        .route("/projects/{id}/chats", get(list).post(open))
        .route("/projects/{id}/chats/install", post(install))
        .route("/projects/{id}/chats/past", get(past).post(go_on))
        .route(
            "/projects/{id}/chats/{chat}",
            get(read).post(act).layer(limit),
        )
        .route("/projects/{id}/chats/{chat}/wait", get(wait))
        .route("/projects/{id}/chats/{chat}/accounts", get(accounts))
        .route("/projects/{id}/chats/{chat}/files", get(files))
        .route("/projects/{id}/chats/{chat}/attach", get(attach))
        .route("/projects/{id}/chats/{chat}/terminal", post(to_terminal))
        .route(
            "/projects/{id}/terminals/{terminal}/chat",
            post(from_terminal),
        )
}

#[derive(Default)]
pub(super) struct Chats {
    open: std::sync::Mutex<BTreeMap<String, Arc<Chat>>>,
    /// Of each folder: held by the chat that works in it.
    turns: std::sync::Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
    /// Held while the file of one is written or removed.
    files: std::sync::Mutex<()>,
}

fn held<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn all(s: &AppState) -> Vec<Arc<Chat>> {
    held(&s.0.chats.open).values().cloned().collect()
}

pub(super) fn heads(s: &AppState) -> Vec<Head> {
    all(s).iter().map(|c| c.head()).collect()
}

pub(super) fn one(s: &AppState, project: &str, id: &str) -> Result<Arc<Chat>, ApiError> {
    held(&s.0.chats.open)
        .get(id)
        .filter(|c| c.head().about.owner == project)
        .cloned()
        .ok_or_else(|| ApiError::missing(format!("no chat `{id}`")))
}

fn folder(s: &AppState) -> PathBuf {
    server_dir(&s.0.home).join("chats")
}

/// Where the chat waits that a terminal goes on with.
fn waiting(s: &AppState, terminal: &str) -> PathBuf {
    folder(s)
        .join("in-terminals")
        .join(format!("{terminal}.json"))
}

/// Has a chat wait until its terminal gives the conversation back.
fn wait_for(s: &AppState, terminal: &str, t: &Talk) -> std::io::Result<()> {
    let file = waiting(s, terminal);
    let _one = held(&s.0.chats.files);
    std::fs::create_dir_all(file.parent().unwrap_or(&file))?;
    std::fs::write(file, serde_json::to_vec(t)?)
}

/// The chat that waits for this terminal, if it is still about `session`:
/// the user may have begun another conversation there.
fn waited(s: &AppState, terminal: &str, session: &str) -> Option<Talk> {
    let b = std::fs::read(waiting(s, terminal)).ok()?;
    let t: Talk = serde_json::from_slice(&b).ok()?;
    (t.head.session.as_deref() == Some(session)).then_some(t)
}

/// Removes those that wait for a terminal that is closed.
pub(super) fn let_go(s: &AppState) {
    let open = s.0.terminals.list();
    let _one = held(&s.0.chats.files);
    let files = std::fs::read_dir(folder(s).join("in-terminals"));
    for f in files.into_iter().flatten().flatten().map(|f| f.path()) {
        let id = f.file_stem().and_then(|n| n.to_str());
        if !open.iter().any(|t| Some(t.id.as_str()) == id) {
            let _ = std::fs::remove_file(&f);
        }
    }
}

fn write(s: &AppState, c: &Chat) -> std::io::Result<()> {
    let t = c.talk();
    let id = t.head.about.id.clone();
    let _one = held(&s.0.chats.files);
    // One that was closed meanwhile leaves nothing.
    if !held(&s.0.chats.open).contains_key(&id) {
        return Ok(());
    }
    let dir = folder(s);
    std::fs::create_dir_all(&dir)?;
    let (tmp, file) = (
        dir.join(format!("{id}.tmp")),
        dir.join(format!("{id}.json")),
    );
    std::fs::write(&tmp, serde_json::to_vec(&t)?)?;
    std::fs::rename(&tmp, file)
}

/// Writes a chat down whenever it changed, until it is closed.
async fn keeper(s: std::sync::Weak<Inner>, c: std::sync::Weak<Chat>) {
    let Some(mut seen) = c.upgrade().map(|c| c.watch()) else {
        return;
    };
    let limit_of = |c: &Chat| c.head().limited.map(|l| l.at);
    let mut limit = c.upgrade().and_then(|c| limit_of(&c));
    loop {
        // What a server shows is written down by its bridge, which tells
        // nobody.
        let changed = tokio::select! {
            r = seen.changed() => match r {
                Ok(()) => true,
                Err(_) => return,
            },
            () = tokio::time::sleep(views::LOOK), if views::is_live(&c) => false,
        };
        if changed {
            tokio::time::sleep(WRITE).await;
            seen.borrow_and_update();
        }
        let (Some(s), Some(c)) = (s.upgrade().map(AppState), c.upgrade()) else {
            return;
        };
        views::look(&s, &c).await;
        if !changed {
            continue;
        }
        // What comes after this is a change that is heard of again.
        let now = limit_of(&c);
        if now.is_some() && now != limit {
            at_limit(&s, &c).await;
        }
        limit = now;
        let written = tokio::task::spawn_blocking(move || {
            if let Err(e) = write(&s, &c) {
                support::log(&s.0.home, &format!("a chat was not written: {e}"));
            }
        });
        let _ = written.await;
    }
}

/// The name of the account a chat runs as; nothing for the usual sign-in.
fn runs_as(s: &AppState, a: &About) -> Option<String> {
    let (_, dir) = a.account.as_ref()?;
    let own = s.0.home.join("accounts").join(&a.agent);
    let name = dir.strip_prefix(own).ok()?.to_str()?;
    Some(name.to_owned())
}

/// The accounts a chat could go on as.
async fn others(s: &AppState, a: &About) -> (Vec<Option<String>>, Option<u64>) {
    let (home, agent, than) = (s.0.home.clone(), a.agent.clone(), runs_as(s, a));
    let look = move || {
        let known = choices::limits(&home);
        let (than, now) = (than.as_deref(), seconds());
        (
            limited::others(&home, &known, &agent, than, now),
            limited::ends(&known, &agent, than, now),
        )
    };
    tokio::task::spawn_blocking(look).await.unwrap_or_default()
}

/// A chat stopped because its account has nothing left: notes that, and has
/// it go on as the next account when the user wants that.
async fn at_limit(s: &AppState, c: &Chat) {
    let a = c.head().about;
    let (free, ends) = others(s, &a).await;
    c.limit_ends(ends);
    note_limit(s, &c.head());
    let switch = settings::load(&s.0.home)
        .is_ok_and(|all| all.get(&a.agent).is_some_and(|x| x.switch_at_limit));
    if let (true, Some(next)) = (switch, free.into_iter().next())
        && let Err(e) = go_as(s, c, next).await
    {
        support::log(
            &s.0.home,
            &format!("a chat did not switch accounts: {}", e.1),
        );
    }
}

/// Notes that the account of a chat has nothing left, when it stopped at that.
fn note_limit(s: &AppState, h: &Head) {
    let Some(l) = &h.limited else { return };
    let (a, account) = (&h.about, runs_as(s, &h.about));
    let noted = limited::note(&s.0.home, &a.agent, account.as_deref(), l.until, seconds());
    if let Err(e) = noted {
        support::log(&s.0.home, &format!("a limit was not noted: {e}"));
    }
}

/// Has a chat go on as this account, and what starts from now on as well.
async fn go_as(s: &AppState, c: &Chat, account: Option<String>) -> Result<(), ApiError> {
    let h = c.head();
    let id = h.about.agent.clone();
    choices::there(s, agent(&id, false)?, account.as_deref())?;
    let env = settings::env_as(&s.0.home, &id, account.as_deref()).map_err(ApiError::bad)?;
    let env = env.into_iter().next().map(|(k, d)| (k, d.into()));
    let name = account.as_deref().unwrap_or("its usual account");
    // Whoever is quick was here before `at_limit`.
    note_limit(s, &h);
    c.go_as(env, name).await.map_err(ApiError::bad)?;
    choices::change(s, &id, |x| x.account = account)
}

/// Has those go on whose account began anew, if the user wanted that.
pub(super) fn anew(s: &AppState) {
    for c in all(s) {
        let over = |l: &limited::Limited| l.goes_on && l.until.is_some_and(|t| t <= seconds());
        if c.head().limited.as_ref().is_some_and(over) {
            c.go_on();
        }
    }
}

fn begin(s: &AppState, talk: Talk, now: bool) -> Arc<Chat> {
    let a = &talk.head.about;
    let (id, at) = (a.id.clone(), a.folder.clone());
    let at = at.canonicalize().unwrap_or(at);
    let turn = Arc::clone(held(&s.0.chats.turns).entry(at).or_default());
    let c = Chat::open(talk, launcher(s), turn, now);
    held(&s.0.chats.open).insert(id, Arc::clone(&c));
    tokio::spawn(keeper(Arc::downgrade(&s.0), Arc::downgrade(&c)));
    c
}

/// Brings back the chats of the last time, asleep.
pub(super) fn restore(s: &AppState) {
    let_go(s);
    let files = std::fs::read_dir(folder(s)).into_iter().flatten().flatten();
    for f in files.map(|f| f.path()) {
        if f.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let read = std::fs::read(&f).map_err(|e| e.to_string());
        match read.and_then(|b| serde_json::from_slice::<Talk>(&b).map_err(|e| e.to_string())) {
            Ok(t) => {
                let a = &t.head.about;
                if project(s, &a.owner).is_ok() && a.folder.is_dir() {
                    begin(s, t, false);
                }
            }
            Err(e) => support::log(&s.0.home, &format!("a chat cannot be read: {e}")),
        }
    }
    let open: Vec<String> = heads(s).into_iter().map(|h| h.about.id).collect();
    views::tidy(&s.0.home, &open);
}

/// Writes them all down and ends their programs, before Octopus ends.
pub(super) async fn end_all(s: &AppState) {
    for c in all(s) {
        let _ = write(s, &c);
        c.close().await;
    }
}

/// Puts those to sleep that waited long enough.
pub(super) async fn rest(s: &AppState, after: Duration) {
    for c in all(s) {
        let h = c.head();
        let quiet = seconds().saturating_sub(h.at);
        if h.status == Status::Idle && h.asks.is_empty() && quiet >= after.as_secs() {
            let _ = c.sleep().await;
        }
    }
}

/// Opens one again that was closed.
pub(super) fn reopen(s: &AppState, mut talk: Talk) -> Head {
    // It is of interest again from now on, however old it is.
    talk.head.at = seconds();
    settle::stays(s, &talk.head.about.id);
    begin(s, talk, false).head()
}

/// How those stand of which `rests` holds, told what waits in them too.
pub(super) fn resting(s: &AppState, rests: fn(&Head, usize) -> bool) -> Vec<Head> {
    let its = all(s).into_iter().map(|c| (c.head(), c.waiting()));
    its.filter(|(h, waiting)| rests(h, *waiting))
        .map(|(h, _)| h)
        .collect()
}

/// Closes a chat as the user would, if nothing happened in it since `was`.
pub(super) async fn settle(s: &AppState, was: &Head, rests: fn(&Head, usize) -> bool) {
    let Ok(c) = one(s, &was.about.owner, &was.about.id) else {
        return;
    };
    let h = c.head();
    if h.at != was.at || !rests(&h, c.waiting()) {
        return;
    }
    // Written down before it goes: nobody is there to say it again.
    if closed::settled(s, c.talk()) {
        close(s, &c).await;
    }
}

async fn close(s: &AppState, c: &Chat) {
    let id = c.head().about.id;
    held(&s.0.chats.open).remove(&id);
    c.close().await;
    let _one = held(&s.0.chats.files);
    let _ = std::fs::remove_file(folder(s).join(format!("{id}.json")));
}

fn is_in(h: &Head, project: &str, place: &str) -> bool {
    h.about.owner == project && h.about.place.as_deref() == Some(place)
}

/// The workspaces of a project that chats work in now.
pub(super) fn places(s: &AppState, project: &str) -> Vec<String> {
    let busy = heads(s).into_iter().filter(|h| h.status.is_busy());
    let its = busy.filter(|h| h.about.owner == project);
    its.filter_map(|h| h.about.place).collect()
}

/// Ends the programs in a workspace, which start again when needed.
pub(super) async fn rest_in(s: &AppState, project: &str, place: &str) {
    for c in all(s) {
        if is_in(&c.head(), project, place) {
            c.pause().await;
        }
    }
}

/// Closes those in a workspace that is gone.
pub(super) async fn close_in(s: &AppState, project: &str, place: &str) {
    for c in all(s) {
        if is_in(&c.head(), project, place) {
            close(s, &c).await;
        }
    }
}

/// The chat of a workspace that spoke last.
pub(super) fn last_in(s: &AppState, project: &str, place: &str) -> Option<Arc<Chat>> {
    let its = all(s).into_iter().map(|c| (c.head(), c));
    its.filter(|(h, _)| is_in(h, project, place))
        .max_by_key(|(h, _)| h.at)
        .map(|(_, c)| c)
}

/// How a chat does, in a word: it `needs_you`, is `working`, or is `idle`.
fn state(c: &Chat) -> &'static str {
    // In this order: what no longer waits is worked at.
    let waits = c.waiting() > 0;
    let h = c.head();
    let wrong = matches!(h.status, Status::NeedsSignIn | Status::Failed);
    if !h.asks.is_empty() || h.paused || wrong {
        "needs_you"
    } else if h.status.is_busy() || waits {
        "working"
    } else {
        "idle"
    }
}

/// How it stands, for `octopus chat` and scripts.
fn brief(c: &Chat) -> Value {
    let h = c.head();
    json!({
        "id": h.about.id,
        "project": h.about.owner,
        "agent": h.about.agent,
        "name": h.about.name,
        "title": h.title,
        "place": h.about.place,
        "state": state(c),
        "status": h.status,
        "problem": h.problem,
        "asks": h.asks,
        "at": h.at,
    })
}

#[derive(Deserialize)]
struct From {
    /// Where who asks works.
    folder: Option<PathBuf>,
}

/// The chats of every project, and which project and workspace `folder` is
/// of.
async fn everywhere(State(s): State<AppState>, Query(q): Query<From>) -> ApiResult {
    let here = q.folder.and_then(|f| browser::whose(&s, &f).ok());
    let named: HashMap<String, String> = octopus_core::home::projects(&s.0.home)
        .into_iter()
        .map(|p| (p.id(), p.name))
        .collect();
    let mut open = all(&s);
    open.sort_by_key(|c| c.head().about.started_at);
    let chats: Vec<Value> = open
        .iter()
        .map(|c| {
            let mut v = brief(c);
            v["project_name"] = json!(named.get(v["project"].as_str().unwrap_or_default()));
            v
        })
        .collect();
    let here = here.map(|(p, place)| json!({"project": p.id(), "name": p.name, "place": place}));
    Ok(Json(json!({"here": here, "chats": chats})))
}

#[derive(Deserialize)]
struct Newest {
    last: Option<usize>,
}

/// What was said in a chat; with `last`, only the newest of it.
async fn read(
    State(s): State<AppState>,
    UrlPath((id, chat)): UrlPath<(String, String)>,
    Query(q): Query<Newest>,
) -> ApiResult {
    let c = one(&s, &id, &chat)?;
    let mut v = c.view(0);
    v["state"] = json!(state(&c));
    if let (Some(n), Some(e)) = (q.last, v["entries"].as_array_mut()) {
        e.drain(..e.len().saturating_sub(n));
    }
    Ok(Json(v))
}

#[derive(Deserialize)]
struct Patience {
    /// In seconds.
    timeout: Option<u64>,
}

/// Waits until it has nothing more to do or needs the user, and says how it
/// stands then, with what it answered.
async fn wait(
    State(s): State<AppState>,
    UrlPath((id, chat)): UrlPath<(String, String)>,
    Query(q): Query<Patience>,
) -> ApiResult {
    let c = one(&s, &id, &chat)?;
    let most = Duration::from_secs(q.timeout.unwrap_or(60).min(60 * 60));
    let mut seen = c.watch();
    let over = seen.wait_for(|_| state(&c) != "working");
    let _ = tokio::time::timeout(most, over).await;
    let mut v = brief(&c);
    v["answer"] = json!(c.talk().answer());
    Ok(Json(v))
}

/// Has it do `text`, and waits until it is done or asks for the user.
/// Whether it got to the end.
pub(super) async fn ask(c: &Chat, text: String, most: Duration) -> bool {
    let m = Message {
        text,
        ..Message::default()
    };
    let mut seen = c.watch();
    if c.say(m, false).is_err() {
        return false;
    }
    let done = seen.wait_for(|_| state(c) != "working");
    matches!(tokio::time::timeout(most, done).await, Ok(Ok(_))) && c.head().status == Status::Idle
}

/// What a chat's program is started with, made anew each time. It holds no
/// server: that holds the chat.
fn launcher(s: &AppState) -> Launcher {
    let s = Arc::downgrade(&s.0);
    Box::new(move |a| {
        let s = s.upgrade().map(AppState).ok_or("Octopus ends")?;
        launch(&s, a).map_err(|e| e.1)
    })
}

fn agent(id: &str, full: bool) -> Result<&'static AgentSpec, ApiError> {
    managed::check_agent(id, full).map_err(ApiError::refused)?;
    find(id)
        .filter(|a| talks(a))
        .ok_or_else(|| ApiError::bad(format!("no agent `{id}` that talks in the app")))
}

fn way_to(a: &AgentSpec) -> Result<Way, ApiError> {
    way(a).ok_or_else(|| {
        let here = octopus_agents::locate(a).is_some();
        let more = speaks(a.id).and_then(|s| s.install).filter(|_| here);
        ApiError::bad(match more {
            Some(i) => format!("{} talks in the app through a program: {i}", a.name),
            None => format!("{} is not installed here", a.name),
        })
    })
}

fn launch(s: &AppState, a: &About) -> Result<Launch, ApiError> {
    let spec = agent(&a.agent, a.permissions == Mode::Full)?;
    let p = project(s, &a.owner)?;
    let given = secrets::env(&p.state_dir, s.0.keys.as_ref(), For::Agent, Place::Here);
    let mut env: Vec<(String, OsString)> = given
        .map_err(ApiError::bad)?
        .into_iter()
        .map(|(k, v)| (k, v.into()))
        .collect();
    env.extend(a.account.iter().map(|(k, d)| (k.clone(), d.into())));
    env.push(("OCTOPUS_HOME".into(), s.0.home.clone().into()));
    env.push((octopus_core::notes::CHAT.into(), a.id.clone().into()));
    if let Some(dir) = terminal::with_octopus(&s.0.exe) {
        let old = std::env::var_os("PATH").unwrap_or_default();
        if let Ok(all) = std::env::join_paths(std::env::split_paths(&old).chain([dir])) {
            env.push(("PATH".into(), all));
        }
    }
    let to = To {
        agent: spec.id,
        project: Some(&a.owner),
    };
    let servers = octopus_agents::mcp::load(&s.0.home).map_err(ApiError::bad)?;
    let shown = plain(&views::dir(&s.0.home, &a.id));
    let reached =
        |n: &str| octopus_connect::mcp::seen(&s.0.home, n).is_some_and(|x| x.problem.is_none());
    let exe = plain(&s.0.exe);
    let servers = servers.given_in_chat(&exe, &s.0.home, to, &shown, &reached);
    let servers = servers.servers;
    Ok(match way_to(spec)? {
        Way::Speaks(exe) => Launch {
            exe,
            args: speaks(spec.id)
                .map(|x| x.args.iter().map(|a| (*a).to_owned()).collect())
                .unwrap_or_default(),
            env,
            servers,
            bridged: false,
        },
        // It takes the servers itself, in the way this agent reads them.
        Way::Bridged(_) => Launch {
            exe: plain(&s.0.exe),
            args: [
                "chat-for",
                spec.id,
                "--project",
                &a.owner,
                "--views",
                &shown.display().to_string(),
            ]
            .map(str::to_owned)
            .to_vec(),
            env,
            servers: BTreeMap::new(),
            bridged: true,
        },
    })
}

/// The account `agent` runs as from now on.
fn account(s: &AppState, agent: &str) -> Result<Option<(String, PathBuf)>, ApiError> {
    let v = settings::launch_env(&s.0.home, agent).map_err(ApiError::bad)?;
    Ok(v.into_iter().next().map(|(k, d)| (k, d.into())))
}

fn new_id() -> Result<String, ApiError> {
    let mut raw = [0u8; 8];
    getrandom::fill(&mut raw).map_err(ApiError::internal)?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

async fn list(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    project(&s, &id)?;
    let mut v = heads(&s);
    v.retain(|h| h.about.owner == id);
    v.sort_by_key(|h| (h.about.started_at, h.about.id.clone()));
    // What each can be set to is told to whoever looks at it.
    for h in &mut v {
        h.settings.clear();
        h.commands.clear();
    }
    Ok(Json(json!(v)))
}

/// What the user set in the newest chat with `agent`, such as its model. A
/// mode, such as planning, was for that one alone.
fn set_last(s: &AppState, agent: &str) -> BTreeMap<String, Value> {
    let its = all(s).into_iter().map(|c| c.talk());
    let its = its.filter(|t| t.head.about.agent == agent && !t.head.settings.is_empty());
    let Some(t) = its.max_by_key(|t| t.head.about.started_at) else {
        return BTreeMap::new();
    };
    let mode = |id: &str| {
        let mut all = t.head.settings.iter();
        all.any(|s| s.id == id && (s.by_mode || s.category.as_deref() == Some("mode")))
    };
    let mut set = t.chosen.clone();
    set.retain(|id, _| !mode(id));
    set
}

#[derive(Deserialize)]
struct OfAgent {
    agent: String,
}

/// The conversations an agent had, in any folder, as it lists them itself:
/// it is started for that, as in this project.
async fn past(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<OfAgent>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let a = agent(&q.agent, false)?;
    let about = About {
        id: String::new(),
        agent: a.id.to_owned(),
        name: a.name.to_owned(),
        owner: id,
        place: None,
        folder: plain(&p.repo),
        permissions: Mode::Ask,
        account: account(&s, a.id)?,
        started_at: seconds(),
    };
    let l = launch(&s, &about)?;
    let all = octopus_agents::chat::past(&l, &about.folder)
        .await
        .map_err(|e| ApiError::bad(format!("{}: {e}", a.name)))?;
    let rows = tokio::task::spawn_blocking(move || {
        let of = terminal::projects_of(&s, all.iter().map(|x| Some(x.folder.as_path())));
        let rows = all.iter().zip(of).map(|(x, p)| {
            let mut v = json!(x);
            v["project"] = p;
            v
        });
        rows.collect::<Vec<_>>()
    });
    Ok(Json(json!(rows.await.map_err(ApiError::internal)?)))
}

#[derive(Deserialize)]
struct GoOn {
    agent: String,
    session: String,
    folder: PathBuf,
    title: Option<String>,
}

/// Goes on in the app with a conversation the agent had, where it was.
async fn go_on(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<GoOn>,
) -> ApiResult {
    project(&s, &id)?;
    if !octopus_agents::sessions::valid_id(&b.session) {
        return Err(ApiError::bad("that is not a conversation"));
    }
    let has = |h: &Head| h.about.agent == b.agent && h.session.as_ref() == Some(&b.session);
    if let Some(h) = heads(&s).into_iter().find(has) {
        return Ok(Json(json!(h)));
    }
    let (p, place) = terminal::whose(&s, &b.folder).ok_or_else(|| {
        ApiError::bad(format!(
            "{} is in none of your projects: add it as one first",
            b.folder.display()
        ))
    })?;
    let usual = settings::load(&s.0.home).map_err(ApiError::bad)?;
    let usual = usual.get(&b.agent).and_then(|a| a.permissions);
    let permissions = usual.unwrap_or(Mode::Ask);
    let a = agent(&b.agent, permissions == Mode::Full)?;
    way_to(a)?;
    let mut talk = Talk::new(About {
        id: new_id()?,
        agent: a.id.to_owned(),
        name: a.name.to_owned(),
        owner: project_id(&p),
        place,
        folder: plain(&b.folder),
        permissions,
        account: account(&s, a.id)?,
        started_at: seconds(),
    });
    talk.head.session = Some(b.session);
    talk.head.title = b
        .title
        .map(|t| octopus_core::prompt::first_line(&t, 80))
        .filter(|t| !t.is_empty());
    Ok(Json(json!(begin(&s, talk, true).head())))
}

#[derive(Deserialize)]
struct Install {
    agent: String,
    #[serde(flatten)]
    size: Size,
}

/// A terminal with what installs the program an agent talks through. The
/// user reads it and presses Enter.
async fn install(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Install>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let a = agent(&b.agent, false)?;
    let line = speaks(a.id)
        .and_then(|x| x.install)
        .ok_or_else(|| ApiError::bad(format!("{} needs nothing more", a.name)))?;
    let spec = terminal::with_line(&s, &p, line, b.size)?;
    Ok(Json(json!(s.0.terminals.open(spec)?)))
}

#[derive(Deserialize)]
struct Named {
    q: String,
}

/// Files of its folder whose path holds the text, to be named in a message.
async fn files(
    State(s): State<AppState>,
    UrlPath((id, chat)): UrlPath<(String, String)>,
    Query(q): Query<Named>,
) -> ApiResult {
    const MOST: usize = 20;
    let at = one(&s, &id, &chat)?.head().about.folder;
    let Ok(wanted) = octopus_tools::Wanted::new(&q.q, false) else {
        return Ok(Json(json!([])));
    };
    let find = move || octopus_tools::find_files(&at, &wanted, false);
    let found = tokio::task::spawn_blocking(find)
        .await
        .map_err(ApiError::internal)?;
    let found: Vec<_> = found.into_iter().take(MOST).map(|f| f.path).collect();
    Ok(Json(json!(found)))
}

#[derive(Deserialize)]
struct Open {
    agent: String,
    /// The first message.
    prompt: Option<String>,
    /// What it may do without asking; without it, what the user chose for
    /// the agent, and else nothing.
    permissions: Option<Mode>,
    /// One of the project's workspaces, instead of the project's folder.
    workspace: Option<String>,
    #[serde(default)]
    new_workspace: bool,
    /// On this branch, which is there already, instead of a new one.
    branch: Option<String>,
    /// Other projects the task is over as well, by id (ADR-059).
    #[serde(default)]
    together: Vec<String>,
}

async fn open(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Open>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let usual = settings::load(&s.0.home).map_err(ApiError::bad)?;
    let usual = usual.get(&b.agent).and_then(|a| a.permissions);
    let permissions = b.permissions.or(usual).unwrap_or(Mode::Ask);
    let a = agent(&b.agent, permissions == Mode::Full)?;
    let w = Where {
        named: b.workspace,
        new: b.new_workspace,
        branch: b.branch,
        together: b.together,
        like: a.id.to_owned(),
        prompt: b.prompt,
        anywhere: false,
    };
    let placed = terminal::place(&s, &p, w, || way_to(a).map(|_| ())).await?;
    let (place, folder) = match placed.place {
        Some((name, path)) => (Some(name), path),
        None => (None, p.repo.clone()),
    };
    let about = About {
        id: new_id()?,
        agent: a.id.to_owned(),
        name: a.name.to_owned(),
        owner: id,
        place,
        folder: plain(&folder),
        permissions,
        account: account(&s, a.id)?,
        started_at: seconds(),
    };
    let mut talk = Talk::new(about);
    talk.chosen = set_last(&s, a.id);
    let c = begin(&s, talk, true);
    if let Some(text) = placed.prompt.filter(|t| !t.trim().is_empty()) {
        let m = Message {
            text,
            ..Message::default()
        };
        c.say(m, false).map_err(ApiError::bad)?;
    }
    for (p, made) in placed.all.iter().zip(&placed.made) {
        terminal::beside(&s, p, made);
    }
    let mut v = json!(c.head());
    if let Some(made) = placed.made.first() {
        v["created"] = json!(made);
    }
    Ok(Json(v))
}

/// What the user does in a chat.
#[derive(Deserialize)]
#[serde(tag = "act", rename_all = "snake_case")]
enum Act {
    Say {
        #[serde(flatten)]
        message: Message,
        /// Before what waits, and instead of what it does.
        #[serde(default)]
        now: bool,
    },
    /// Changes a message that waits.
    Edit {
        message: u64,
        text: String,
    },
    Remove {
        message: u64,
    },
    Move {
        message: u64,
        to: usize,
    },
    SendNow {
        message: u64,
    },
    /// All that wait, as one message.
    SendAll,
    Stop,
    GoOn,
    Sleep,
    Set {
        setting: String,
        value: Value,
    },
    Permissions {
        mode: Mode,
    },
    SignIn {
        method: String,
    },
    Reply {
        ask: u64,
        reply: Reply,
    },
    Rename {
        title: String,
    },
    /// Go on as another account; nothing is the agent's usual sign-in.
    Account {
        account: Option<String>,
        /// And from now on without being asked.
        #[serde(default)]
        always: bool,
    },
    /// Go on by itself once its limit begins anew, or not.
    AtNewLimit {
        on: bool,
    },
    Fork,
    /// Back to before one of the user's messages, by its number.
    Rewind {
        entry: u64,
    },
    Close,
}

/// The accounts it could go on as, those with something left; the one it runs
/// as; and whether it would switch by itself.
async fn accounts(
    State(s): State<AppState>,
    UrlPath((id, chat)): UrlPath<(String, String)>,
) -> ApiResult {
    let a = one(&s, &id, &chat)?.head().about;
    let (free, _) = others(&s, &a).await;
    let all = settings::load(&s.0.home).map_err(ApiError::bad)?;
    Ok(Json(json!({
        "now": runs_as(&s, &a),
        "others": free,
        "switch": all.get(&a.agent).is_some_and(|x| x.switch_at_limit),
    })))
}

/// Whether the message can go to the agent as it is.
fn check(s: &AppState, h: &Head, m: &Message) -> Result<(), ApiError> {
    if m.files.len() > FILES || m.images.len() > PICTURES {
        return Err(ApiError::bad(format!(
            "at most {FILES} files and {PICTURES} pictures go with a message"
        )));
    }
    let ws =
        octopus_tools::Workspace::new(&h.about.folder).map_err(|e| ApiError::bad(e.to_string()))?;
    for f in &m.files {
        let here = ws.resolve(f).is_ok_and(|p| p.exists());
        if !here && !dropped::is_of(s, &h.about.id, f) {
            return Err(ApiError::bad(format!("{f} is not in its folder")));
        }
    }
    if !m.images.is_empty() && !h.can.images {
        return Err(ApiError::bad(format!("{} takes no pictures", h.about.name)));
    }
    let base64 = |c: u8| c.is_ascii_alphanumeric() || b"+/=".contains(&c);
    let fine = |i: &Image| {
        matches!(
            i.mime.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        ) && !i.data.is_empty()
            && i.data.len() <= PICTURE
            && i.data.bytes().all(base64)
    };
    if !m.images.iter().all(fine) {
        return Err(ApiError::bad(
            "a picture is a PNG, JPEG, GIF or WebP of up to 6 MB",
        ));
    }
    Ok(())
}

async fn act(
    State(s): State<AppState>,
    UrlPath((id, chat)): UrlPath<(String, String)>,
    Json(b): Json<Act>,
) -> ApiResult {
    let c = one(&s, &id, &chat)?;
    let done = match b {
        Act::Say { message, now } => {
            check(&s, &c.head(), &message)?;
            c.say(message, now)
        }
        Act::Edit { message, text } => {
            if text.trim().is_empty() {
                return Err(ApiError::bad("there is nothing to say"));
            }
            c.edit(message, Some(text))
        }
        Act::Remove { message } => c.edit(message, None),
        Act::Move { message, to } => c.move_to(message, to),
        Act::SendNow { message } => c.send_now(message),
        Act::SendAll => {
            let waits = c.talk().queue;
            if waits.iter().map(|m| m.images.len()).sum::<usize>() > PICTURES {
                return Err(ApiError::bad(format!(
                    "at most {PICTURES} pictures go with a message"
                )));
            }
            c.send_all()
        }
        Act::Stop => {
            c.stop().await;
            Ok(())
        }
        Act::GoOn => {
            c.go_on();
            Ok(())
        }
        Act::Sleep => c.sleep().await,
        Act::Set { setting, value } => c.set(&setting, value).await,
        Act::Permissions { mode } => {
            agent(&c.head().about.agent, mode == Mode::Full)?;
            c.set_permissions(mode);
            Ok(())
        }
        Act::SignIn { method } => c.sign_in(&method),
        Act::Reply { ask, reply } => c.reply(ask, reply),
        Act::Rename { title } => {
            c.rename(&title);
            Ok(())
        }
        Act::Account { account, always } => {
            go_as(&s, &c, account).await?;
            if always {
                choices::change(&s, &c.head().about.agent, |x| x.switch_at_limit = true)?;
            }
            Ok(())
        }
        Act::AtNewLimit { on } => c.at_new_limit(on),
        Act::Fork => {
            let about = About {
                id: new_id()?,
                started_at: seconds(),
                ..c.head().about
            };
            let t = c.branch(about).map_err(ApiError::bad)?;
            let new = begin(&s, t, true);
            if let Some(title) = new.head().title {
                let owner = new.head().about.owner;
                let taken: Vec<_> = heads(&s)
                    .into_iter()
                    .filter(|h| h.about.owner == owner)
                    .filter_map(|h| h.title)
                    .collect();
                new.rename(&another(&title, &taken));
            }
            return Ok(Json(json!(new.head())));
        }
        Act::Rewind { entry } => {
            let mut was = c.back_to(entry).await.map_err(ApiError::bad)?;
            was.head.about.id = new_id()?;
            was.queue.clear();
            closed::chat(&s, was);
            Ok(())
        }
        Act::Close => {
            close(&s, &c).await;
            closed::chat(&s, c.talk());
            return Ok(Json(json!({"closed": true})));
        }
    };
    done.map_err(ApiError::bad)?;
    Ok(Json(json!({"done": true})))
}

/// The name of a second chat like one that is there: `Tax`, `Tax (2)`.
fn another(title: &str, taken: &[String]) -> String {
    let numbered = title.strip_suffix(')').and_then(|t| t.rsplit_once(" ("));
    let first = match numbered {
        Some((t, n)) if n.parse::<u32>().is_ok() => t,
        _ => title,
    };
    (2..)
        .map(|n| format!("{first} ({n})"))
        .find(|t| !taken.contains(t))
        .unwrap_or_else(|| title.to_owned())
}

#[derive(Deserialize)]
struct Since {
    /// The revision the client has.
    since: Option<u64>,
}

/// A WebSocket that tells how the chat stands, first at once and then each
/// time it changed. `entries` holds only what is new or changed, `first` the
/// oldest that is still kept.
async fn attach(
    State(s): State<AppState>,
    UrlPath((id, chat)): UrlPath<(String, String)>,
    Query(q): Query<Since>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let c = one(&s, &id, &chat)?;
    let since = q.since.unwrap_or(0);
    let c = Arc::downgrade(&c);
    Ok(ws
        .protocols([PROTOCOL])
        .max_message_size(1024)
        .on_upgrade(move |socket| show(socket, c, since)))
}

async fn show(mut socket: WebSocket, c: std::sync::Weak<Chat>, mut since: u64) {
    let Some(mut seen) = c.upgrade().map(|c| c.watch()) else {
        return;
    };
    // After a restart the numbers begin lower.
    if *seen.borrow() < since {
        since = 0;
    }
    loop {
        seen.borrow_and_update();
        let Some(v) = c.upgrade().map(|c| c.view(since)) else {
            break;
        };
        since = v["rev"].as_u64().unwrap_or(since);
        let sent = socket.send(WsMessage::Text(v.to_string().into())).await;
        if sent.is_err() {
            return;
        }
        tokio::time::sleep(PACE).await;
        loop {
            tokio::select! {
                r = seen.changed() => match r {
                    Ok(()) => break,
                    Err(_) => {
                        let _ = socket.send(WsMessage::Close(None)).await;
                        return;
                    }
                },
                m = socket.recv() => if !matches!(m, Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_) | WsMessage::Text(_)))) {
                    return;
                },
            }
        }
    }
    let _ = socket.send(WsMessage::Close(None)).await;
}

#[derive(Deserialize)]
struct InTerminal {
    #[serde(flatten)]
    size: Size,
    /// The chat stays, and the terminal has a copy of what was said.
    #[serde(default)]
    copy: bool,
}

/// Goes on with the conversation in the agent's own interface.
async fn to_terminal(
    State(s): State<AppState>,
    UrlPath((id, chat)): UrlPath<(String, String)>,
    Json(InTerminal { size, copy }): Json<InTerminal>,
) -> ApiResult {
    let c = one(&s, &id, &chat)?;
    let h = c.head();
    if h.status.is_busy() && !copy {
        return Err(ApiError::bad("it is at work; stop it first"));
    }
    let p = project(&s, &id)?;
    let a = h.about;
    let said = c.talk();
    let session = match h.session {
        // Where nothing was said yet, nothing is lost with a new one.
        _ if said.entries.is_empty() => None,
        None if said.messages() == 0 => None,
        None => {
            return Err(ApiError::bad(format!(
                "{} keeps no conversation that its terminal could go on with",
                a.name
            )));
        }
        known => known,
    };
    let set = octopus_agents::settings::load(&s.0.home).map_err(ApiError::bad)?;
    let how = asleep::How {
        usual: set.get(&a.agent).cloned().unwrap_or_default(),
        inside: None,
        agent: a.agent,
        model: None,
        effort: None,
        permissions: Some(a.permissions),
        team: false,
        memory_mb: None,
        folder: a.folder,
        account: a.account,
    };
    if copy {
        let session = session.ok_or_else(|| ApiError::bad("nothing was said yet"))?;
        let mut spec = asleep::go_on(&s, &p, &how, Some(session.clone()), size)?;
        copied(&how.agent, &session, &mut spec)?;
        spec.place = a.place;
        let t = s.0.terminals.open(spec)?;
        asleep::remember(&s, &t.id, how);
        return Ok(Json(json!(t)));
    }
    let mut spec = asleep::go_on(&s, &p, &how, session.clone(), size)?;
    spec.place = a.place;
    // Only one of them has the conversation at a time.
    let _ = c.sleep().await;
    let t = s.0.terminals.open(spec)?;
    asleep::remember(&s, &t.id, how);
    let mut talk = c.talk();
    if !talk.entries.is_empty() {
        talk.head.session = session;
        if let Err(e) = wait_for(&s, &t.id, &talk) {
            support::log(&s.0.home, &format!("a chat was not kept: {e}"));
        }
    }
    if let Some(title) = &talk.head.title {
        let _ = s.0.terminals.rename(&t.id, title);
    }
    close(&s, &c).await;
    Ok(Json(json!(s.0.terminals.info(&t.id).unwrap_or(t))))
}

/// Has a terminal that would go on with `session` begin one of its own with
/// all that was said in it.
fn copied(agent: &str, session: &str, spec: &mut octopus_terminal::Spec) -> Result<(), ApiError> {
    let words = |v: Vec<String>| v.into_iter().map(OsString::from).collect::<Vec<_>>();
    let on = octopus_agents::sessions::resume_args(agent, session).map(words);
    let anew = octopus_agents::sessions::fork_args(agent, session).map(words);
    let (Some(on), Some(anew)) = (on, anew) else {
        return Err(ApiError::bad(format!("{agent} cannot copy a conversation")));
    };
    let at = spec.args.windows(on.len()).position(|w| w == on);
    let at = at.ok_or_else(|| ApiError::bad("it cannot be copied there"))?;
    spec.args.splice(at..at + on.len(), anew);
    // Its own is told when it has one.
    spec.session = None;
    Ok(())
}

/// Goes on in the app with what an agent in a terminal does.
async fn from_terminal(
    State(s): State<AppState>,
    UrlPath((id, terminal)): UrlPath<(String, String)>,
) -> ApiResult {
    terminal::owned(&s, &id, &terminal)?;
    let t = s.0.terminals.info(&terminal)?;
    let how = asleep::how(&s, &terminal)
        .filter(|h| h.inside.is_none())
        .ok_or_else(|| ApiError::bad("only an agent on this computer goes on in the app"))?;
    let a = agent(&how.agent, how.permissions == Some(Mode::Full))?;
    let way = way_to(a)?;
    let session = t
        .session
        .clone()
        .ok_or_else(|| ApiError::bad("its conversation is not known"))?;
    let before = waited(&s, &terminal, &session);
    asleep::end(&s, &terminal).await?;
    let about = About {
        id: new_id()?,
        agent: a.id.to_owned(),
        name: a.name.to_owned(),
        owner: id,
        place: t.place,
        folder: how.folder,
        permissions: how.permissions.unwrap_or(Mode::Ask),
        account: how.account,
        started_at: seconds(),
    };
    let mut talk = match before {
        Some(b) => b.back(about, matches!(way, Way::Speaks(_))),
        None => Talk::new(about),
    };
    talk.head.session = Some(session);
    // It may have got a name of its own in there.
    if t.title != a.name {
        talk.head.title = Some(t.title);
    }
    let c = begin(&s, talk, true);
    let_go(&s);
    Ok(Json(json!(c.head())))
}

fn at(secs: u64) -> chrono::DateTime<chrono::Utc> {
    i64::try_from(secs)
        .ok()
        .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
        .unwrap_or_else(chrono::Utc::now)
}

/// What chats have for the inbox.
pub(super) fn news(s: &AppState, projects: &[Project]) -> Vec<Entry> {
    let mut out = Vec::new();
    for c in all(s) {
        let h = c.head();
        let Some(p) = projects.iter().find(|p| p.id() == h.about.owner) else {
            continue;
        };
        let mut add = |what: String, kind, detail: String, when| {
            out.push(Entry {
                id: format!("chat:{}:{what}", h.about.id),
                project: p.id(),
                project_name: p.name.clone(),
                kind,
                source: Source::Chat,
                of: h.about.id.clone(),
                bot: None,
                title: match &h.title {
                    Some(t) => format!("{}: {t}", h.about.name),
                    None => h.about.name.clone(),
                },
                detail,
                at: at(when),
                read: false,
                muted: false,
            });
        };
        for a in &h.asks {
            add(
                format!("ask:{}", a.id),
                Kind::NeedsYou,
                a.title.clone(),
                a.at,
            );
        }
        let Some(done) = h.done_at else { continue };
        match h.status {
            Status::NeedsSignIn => {
                let why = h.problem.clone().unwrap_or_default();
                let why = format!("It asks you to sign in. {why}");
                add(format!("sign-in:{done}"), Kind::NeedsYou, why, done);
            }
            Status::Failed => {
                let why = h.problem.clone().unwrap_or_default();
                add(format!("failed:{done}"), Kind::Problem, why, done);
            }
            _ if h.paused => {
                let why = "It stopped, and messages wait".to_owned();
                add(format!("paused:{done}"), Kind::Problem, why, done);
            }
            Status::Idle | Status::Asleep => {
                let said = c.last_words().unwrap_or_else(|| "It is done".into());
                add(format!("done:{done}"), Kind::Done, said, done);
            }
            _ => {}
        }
    }
    out
}

/// How each does, for the page of all agents: who it is, what it is at,
/// whether it needs the user, whether it works, and since when.
pub(super) fn cards(
    s: &AppState,
) -> Vec<(Head, String, bool, bool, chrono::DateTime<chrono::Utc>)> {
    all(s)
        .iter()
        .map(|c| {
            let h = c.head();
            let ask = h.asks.first().map(|a| a.title.clone());
            let wrong = matches!(h.status, Status::NeedsSignIn | Status::Failed);
            let needs = ask.is_some() || wrong || h.paused;
            let waits = (h.status == Status::Waiting)
                .then(|| "Waits for another chat in its folder".to_owned());
            let detail = ask
                .or_else(|| h.problem.clone())
                .or(waits)
                .or_else(|| h.title.clone())
                .unwrap_or_default();
            let when = at(h.done_at.unwrap_or(h.at));
            let busy = h.status.is_busy();
            (h, detail, needs, busy, when)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_second_chat_has_a_name_of_its_own() {
        let taken = ["Tax", "Tax (2)", "f (x)"].map(str::to_owned);
        assert_eq!(super::another("Tax", &taken), "Tax (3)");
        assert_eq!(super::another("Tax (2)", &taken), "Tax (3)");
        assert_eq!(super::another("f (x)", &taken), "f (x) (2)");
    }
}
