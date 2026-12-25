//! Other apps of the computer and phones, for agents (rows O-G04 and O-G05,
//! ADR-082 and ADR-083). An agent says what it wants with `director computer`
//! and `director phone`; the user allows each app, for each project, the
//! first time. This keeps an honest agent within what it was allowed. It is
//! no wall: whoever can read the token of this server can answer for the user.

use std::time::Duration;

use base64::Engine as _;
use director_computer::phone::{self, Phone, Phones};
use director_computer::{App, Desktop, Do, Way, Window, pick};
use director_contracts::managed::{self, Ability};
use director_core::inbox::{Entry, Kind, Source};

use super::browser::{cut, whose};
use super::*;

/// How long a command waits for the user before it says that it did.
const PATIENCE: Duration = Duration::from_secs(50);
/// A question nobody waits for any more is taken back after this.
const STALE_MINUTES: i64 = 15;
/// The most lines that tell what an action changed.
const CHANGES: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum What {
    App,
    /// Starting an app, by the name it was asked for.
    Launch,
    /// Somebody's own phone. Emulators need no permission.
    Phone,
}

/// What the user said about one app in one project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Grant {
    project: String,
    what: What,
    id: String,
    name: String,
    /// With the real pointer and keyboard, and its window in front.
    #[serde(default)]
    front: bool,
    may: bool,
    /// Also after Director was closed.
    #[serde(default)]
    always: bool,
}

#[derive(Debug, Clone, Serialize)]
struct Ask {
    id: String,
    project: String,
    /// The workspace the agent works in.
    place: Option<String>,
    what: What,
    of: String,
    name: String,
    front: bool,
    risk: Option<&'static str>,
    at: chrono::DateTime<chrono::Utc>,
    /// When a command last waited for it.
    #[serde(skip)]
    last: chrono::DateTime<chrono::Utc>,
}

#[derive(Default)]
struct Now {
    grants: Vec<Grant>,
    asks: Vec<Ask>,
    number: u64,
    /// The phones each project shows, as they were last seen.
    phones: Vec<(String, Phone)>,
}

pub(super) struct Computer {
    desktop: Desktop,
    phones: Phones,
    file: PathBuf,
    now: std::sync::Mutex<Now>,
    changed: tokio::sync::watch::Sender<()>,
}

/// What was said about this. Of a no and a yes, the no counts.
fn said(all: &[Grant], project: &str, what: What, id: &str, front: bool) -> Option<bool> {
    let its = || {
        all.iter()
            .filter(|g| g.project == project && g.what == what && g.id == id)
    };
    if its().any(|g| !g.may && (front || !g.front)) {
        return Some(false);
    }
    its().any(|g| g.may && (g.front || !front)).then_some(true)
}

/// The new word takes the place of the old ones that it goes against. A no to
/// the pointer leaves the app allowed; a no to the app is one to both.
fn put(all: &mut Vec<Grant>, new: Grant) {
    all.retain(|g| {
        let its = g.project == new.project && g.what == new.what && g.id == new.id;
        let against = match (g.front, new.front) {
            (false, true) => new.may && !g.may,
            (true, false) => !new.may,
            _ => true,
        };
        !(its && against)
    });
    all.push(new);
}

impl Computer {
    pub(super) fn new(home: &Path) -> Self {
        let file = home.join("computer.json");
        // One that cannot be read allows nothing.
        let grants = std::fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            desktop: Desktop::new(&home.join("server").join("computer")),
            phones: Phones::default(),
            file,
            now: std::sync::Mutex::new(Now {
                grants,
                ..Now::default()
            }),
            changed: tokio::sync::watch::channel(()).0,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, now: &Now) -> Result<(), ApiError> {
        let kept: Vec<&Grant> = now.grants.iter().filter(|g| g.always).collect();
        let text = serde_json::to_vec_pretty(&kept).map_err(ApiError::internal)?;
        let part = self.file.with_extension("json.part");
        std::fs::write(&part, text)
            .and_then(|()| std::fs::rename(&part, &self.file))
            .map_err(ApiError::internal)
    }
}

fn news(s: &AppState) {
    s.0.computer.changed.send_replace(());
    let _ = s.0.notices.send(json!({"type": "computer"}));
}

fn allowed() -> Result<(), ApiError> {
    managed::check(Ability::Computer).map_err(ApiError::refused)
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/computer", get(show))
        .route("/computer/answer", post(answer))
        .route("/computer/forget", post(forget))
        .route("/computer/check", post(check))
        .route("/computer/agent", post(agent))
        .route("/phones", get(phones))
        .route("/phones/agent", post(phone_agent))
        .route("/phones/{phone}/picture", get(phone_picture))
        .route("/phones/{phone}/act", post(phone_act))
        .route("/projects/{id}/phones", get(shown).post(show_phone))
        .route("/projects/{id}/phones/hide", post(hide_phone))
}

/// Ends the helper while nobody uses an app.
pub(super) async fn rest(s: AppState) {
    let mut tick = tokio::time::interval(Duration::from_secs(60));
    loop {
        tick.tick().await;
        s.0.computer.desktop.rest().await;
        let old = chrono::Utc::now() - chrono::Duration::minutes(STALE_MINUTES);
        let gone = {
            let mut now = s.0.computer.lock();
            let before = now.asks.len();
            now.asks.retain(|a| a.last > old);
            before != now.asks.len()
        };
        if gone {
            news(&s);
        }
    }
}

/// The questions, for the inbox.
pub(super) fn asking(s: &AppState, projects: &[Project]) -> Vec<Entry> {
    let now = s.0.computer.lock();
    now.asks
        .iter()
        .filter_map(|a| {
            let p = projects.iter().find(|p| p.id() == a.project)?;
            let who = a.place.as_deref().unwrap_or("the project's folder");
            Some(Entry {
                id: format!("computer:{}", a.id),
                project: a.project.clone(),
                project_name: p.name.clone(),
                kind: Kind::NeedsYou,
                source: Source::Computer,
                of: a.id.clone(),
                bot: None,
                title: match (a.what, a.front) {
                    (What::Launch, _) => format!("An agent wants to start {}", a.name),
                    (_, true) => format!("An agent wants your pointer and keyboard for {}", a.name),
                    _ => format!("An agent wants to use {}", a.name),
                },
                detail: format!("It works in {who} and waits for you."),
                at: a.at,
                read: false,
                muted: false,
            })
        })
        .collect()
}

async fn show(State(s): State<AppState>) -> ApiResult {
    let now = s.0.computer.lock();
    Ok(Json(json!({
        "why": allowed().err().map(|e| e.1),
        "grants": now.grants,
        "asks": now.asks,
    })))
}

async fn check(State(s): State<AppState>) -> ApiResult {
    allowed()?;
    let v = s.0.computer.desktop.check().await.map_err(ApiError::bad)?;
    Ok(Json(v))
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Said {
    /// Until Director is closed.
    Once,
    Always,
    /// Until Director is closed.
    No,
}

#[derive(Deserialize)]
struct Answer {
    id: String,
    answer: Said,
}

async fn answer(State(s): State<AppState>, Json(b): Json<Answer>) -> ApiResult {
    {
        let c = &s.0.computer;
        let mut now = c.lock();
        let at = now
            .asks
            .iter()
            .position(|a| a.id == b.id)
            .ok_or_else(|| ApiError::missing("this was answered already"))?;
        let a = now.asks.remove(at);
        let new = Grant {
            project: a.project,
            what: a.what,
            id: a.of,
            name: a.name,
            front: a.front,
            may: b.answer != Said::No,
            always: b.answer == Said::Always,
        };
        put(&mut now.grants, new);
        c.save(&now)?;
    }
    news(&s);
    Ok(Json(json!({})))
}

/// Takes back what was said, so that the next agent asks again.
#[derive(Deserialize)]
struct Forget {
    project: String,
    what: What,
    id: String,
    front: bool,
}

async fn forget(State(s): State<AppState>, Json(b): Json<Forget>) -> ApiResult {
    {
        let c = &s.0.computer;
        let mut now = c.lock();
        now.grants.retain(|g| {
            g.project != b.project || g.what != b.what || g.id != b.id || g.front != b.front
        });
        c.save(&now)?;
    }
    news(&s);
    Ok(Json(json!({})))
}

/// Who wants something, and where.
struct Who {
    project: String,
    place: Option<String>,
}

/// What it wants to use.
struct Of<'a> {
    what: What,
    id: &'a str,
    name: &'a str,
    front: bool,
    risk: Option<&'static str>,
}

/// Waits until the user allowed it. True if that took an answer, after which
/// the app may look different.
async fn may(s: &AppState, who: &Who, of: Of<'_>) -> Result<bool, ApiError> {
    let c = &s.0.computer;
    let mut changed = c.changed.subscribe();
    let until = tokio::time::Instant::now() + PATIENCE;
    let mut waited = false;
    loop {
        changed.mark_unchanged();
        let new = {
            let mut now = c.lock();
            match said(&now.grants, &who.project, of.what, of.id, of.front) {
                Some(true) => return Ok(waited),
                Some(false) => {
                    return Err(ApiError::refused(format!(
                        "The user does not allow this for {}. Do without it.",
                        of.name
                    )));
                }
                None => {}
            }
            let at = chrono::Utc::now();
            let there = now.asks.iter_mut().find(|a| {
                a.project == who.project
                    && a.what == of.what
                    && a.of == of.id
                    && a.front == of.front
            });
            match there {
                Some(a) => {
                    a.last = at;
                    false
                }
                None => {
                    now.number += 1;
                    let id = now.number.to_string();
                    now.asks.push(Ask {
                        id,
                        project: who.project.clone(),
                        place: who.place.clone(),
                        what: of.what,
                        of: of.id.to_owned(),
                        name: of.name.to_owned(),
                        front: of.front,
                        risk: of.risk,
                        at,
                        last: at,
                    });
                    true
                }
            }
        };
        if new {
            let _ = s.0.notices.send(json!({"type": "computer"}));
        }
        waited = true;
        if tokio::time::timeout_at(until, changed.changed())
            .await
            .is_err()
        {
            return Err(ApiError::refused(format!(
                "The user was asked in Director whether you may use {} and has not answered yet. \
                 Run the same command again to go on waiting, or do something else meanwhile.",
                of.name
            )));
        }
    }
}

#[derive(Deserialize)]
struct FromAgent {
    /// Where the command was run, which says for which project it is.
    folder: PathBuf,
    app: Option<String>,
    window: Option<String>,
    /// With the real pointer and keyboard where nothing else works.
    #[serde(default)]
    front: bool,
    ask: Wish,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Wish {
    Apps,
    Windows,
    Read(Way),
    Do(Do),
    Picture,
    Launch(String),
    Wait {
        text: Option<String>,
        gone: Option<String>,
        seconds: Option<f64>,
    },
}

async fn find(s: &AppState, app: &str) -> Result<App, ApiError> {
    let all = s.0.computer.desktop.apps().await.map_err(ApiError::bad)?;
    pick(&all, app).cloned().map_err(ApiError::bad)
}

async fn agent(State(s): State<AppState>, Json(b): Json<FromAgent>) -> ApiResult {
    allowed()?;
    let (p, place) = whose(&s, &b.folder)?;
    let who = Who {
        project: p.id(),
        place,
    };
    let d = &s.0.computer.desktop;
    match &b.ask {
        Wish::Apps => {
            let all = d.apps().await.map_err(ApiError::bad)?;
            let now = s.0.computer.lock();
            let row = |a: &App| {
                let may = said(&now.grants, &who.project, What::App, &a.id, false);
                // What a window is called may be somebody's letter.
                let titles = (may == Some(true)).then_some(&a.windows);
                json!({"name": a.name, "pid": a.pid, "allowed": may, "windows": titles, "count": a.windows.len()})
            };
            return Ok(Json(json!(all.iter().map(row).collect::<Vec<_>>())));
        }
        Wish::Launch(name) => {
            let name = name.trim();
            if name.is_empty() || name.chars().any(char::is_control) {
                return Err(ApiError::bad("which app?"));
            }
            let of = Of {
                what: What::Launch,
                id: name,
                name,
                front: false,
                risk: None,
            };
            may(&s, &who, of).await?;
            d.launch(name).await.map_err(ApiError::bad)?;
            return Ok(Json(json!({})));
        }
        _ => {}
    }
    let name = b.app.as_deref().ok_or_else(|| {
        ApiError::bad("which app? Say --app and its name; `director computer apps` lists them")
    })?;
    let mut app = find(&s, name).await?;
    for front in [false, true] {
        if front && !b.front {
            continue;
        }
        let of = Of {
            what: What::App,
            id: &app.id,
            name: &app.name,
            front,
            risk: app.risk(),
        };
        if may(&s, &who, of).await? {
            let pid = format!("pid:{}", app.pid);
            app = find(&s, &pid).await?;
        }
    }
    if matches!(b.ask, Wish::Windows) {
        return Ok(Json(json!(app.windows)));
    }
    let w = app
        .window(b.window.as_deref())
        .map_err(ApiError::bad)?
        .clone();
    let v = match b.ask {
        Wish::Read(how) => {
            let lines = d.read(&app, &w, &how).await.map_err(ApiError::bad)?;
            json!({"lines": cut(lines)})
        }
        Wish::Do(what) => {
            let known = d.was_read(&app, &w);
            let front = d
                .act(&app, &w, &what, b.front)
                .await
                .map_err(ApiError::bad)?;
            json!({"front": front, "changes": if known { changes(d, &app, &w).await } else { None }})
        }
        Wish::Picture => json!({"png": d.picture(&app, &w).await.map_err(ApiError::bad)?}),
        Wish::Wait {
            text,
            gone,
            seconds,
        } => {
            let (what, there) = match (text, gone) {
                (Some(t), None) => (t, true),
                (None, Some(t)) => (t, false),
                _ => return Err(ApiError::bad("wait for what?")),
            };
            wait(d, &app, &w, &what, there, seconds.unwrap_or(10.0)).await?;
            json!({})
        }
        Wish::Apps | Wish::Windows | Wish::Launch(_) => Value::Null,
    };
    Ok(Json(json!({"app": app.name, "window": w.title, "did": v})))
}

/// What is different after an action; nothing when the window went with it.
async fn changes(d: &Desktop, app: &App, w: &Window) -> Option<Vec<String>> {
    let how = Way {
        delta: true,
        ..Way::default()
    };
    let mut lines = d.read(app, w, &how).await.ok()?;
    let more = lines.len().saturating_sub(CHANGES);
    if more > 0 {
        lines.truncate(CHANGES);
        lines.push(format!("({more} more lines; read the window)"));
    }
    Some(lines)
}

async fn wait(
    d: &Desktop,
    app: &App,
    w: &Window,
    what: &str,
    there: bool,
    seconds: f64,
) -> Result<(), ApiError> {
    let until = tokio::time::Instant::now() + Duration::from_secs_f64(seconds.clamp(0.0, 30.0));
    let how = Way {
        find: Some(what.to_owned()),
        ..Way::default()
    };
    loop {
        let found = !d
            .read(app, w, &how)
            .await
            .map_err(ApiError::bad)?
            .is_empty();
        if found == there {
            return Ok(());
        }
        if tokio::time::Instant::now() >= until {
            let how = if there {
                "did not come"
            } else {
                "is still there"
            };
            return Err(ApiError::bad(format!("{what:?} {how}")));
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
}

// --- phones

async fn phones(State(s): State<AppState>) -> ApiResult {
    allowed()?;
    Ok(Json(json!(s.0.computer.phones.list().await)))
}

/// Shows a phone in a project, or how it is now where it is shown.
fn remember(s: &AppState, project: &str, p: &Phone) {
    let new = {
        let mut now = s.0.computer.lock();
        for (_, x) in now.phones.iter_mut().filter(|(_, x)| x.id == p.id) {
            x.clone_from(p);
        }
        let there = now
            .phones
            .iter()
            .any(|(id, x)| id == project && x.id == p.id);
        if !there {
            now.phones.push((project.to_owned(), p.clone()));
        }
        !there
    };
    if new {
        let _ = s.0.notices.send(json!({"type": "computer"}));
    }
}

async fn shown(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let id = project(&s, &id)?.id();
    let now = s.0.computer.lock();
    let its: Vec<&Phone> = now
        .phones
        .iter()
        .filter(|(p, _)| *p == id)
        .map(|(_, x)| x)
        .collect();
    Ok(Json(json!(its)))
}

#[derive(Deserialize)]
struct Which {
    phone: String,
}

/// Shows a phone in the project's grid, and switches it on when it is off.
async fn show_phone(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Which>,
) -> ApiResult {
    allowed()?;
    let id = project(&s, &id)?.id();
    let c = &s.0.computer.phones;
    let p = c.find(Some(&b.phone)).await.map_err(ApiError::bad)?;
    let p = c.start(&p, false).await.map_err(ApiError::bad)?;
    remember(&s, &id, &p);
    Ok(Json(json!(p)))
}

async fn hide_phone(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Which>,
) -> ApiResult {
    let id = project(&s, &id)?.id();
    s.0.computer
        .lock()
        .phones
        .retain(|(p, x)| *p != id || x.id != b.phone);
    let _ = s.0.notices.send(json!({"type": "computer"}));
    Ok(Json(json!({})))
}

async fn phone_picture(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
) -> Result<Response, ApiError> {
    allowed()?;
    let p = known(&s, &id)?;
    let png = s.0.computer.phones.picture(&p).await;
    let png = png.map_err(ApiError::bad)?;
    Ok(([(header::CONTENT_TYPE, "image/png")], png).into_response())
}

/// One that a project shows. Asking `adb` each time would take as long as
/// the picture.
fn known(s: &AppState, id: &str) -> Result<Phone, ApiError> {
    let now = s.0.computer.lock();
    now.phones
        .iter()
        .find(|(_, p)| p.id == id)
        .map(|(_, p)| p.clone())
        .ok_or_else(|| ApiError::missing("no project shows this phone"))
}

/// What the user does with a phone in its tile.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum PhoneWish {
    List,
    Start {
        #[serde(default)]
        window: bool,
    },
    Stop,
    Picture,
    Read(Way),
    Do(phone::Do),
    Log(u32),
}

async fn phone_act(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<PhoneWish>,
) -> ApiResult {
    allowed()?;
    let p = known(&s, &id)?;
    Ok(Json(with_phone(&s, &p, b).await?))
}

async fn with_phone(s: &AppState, p: &Phone, w: PhoneWish) -> Result<Value, ApiError> {
    let c = &s.0.computer.phones;
    Ok(match w {
        PhoneWish::List => json!(p),
        PhoneWish::Start { window } => {
            json!(c.start(p, window).await.map_err(ApiError::bad)?)
        }
        PhoneWish::Stop => {
            c.stop(p).await.map_err(ApiError::bad)?;
            s.0.computer.lock().phones.retain(|(_, x)| x.id != p.id);
            let _ = s.0.notices.send(json!({"type": "computer"}));
            json!({})
        }
        PhoneWish::Picture => {
            let png = c.picture(p).await.map_err(ApiError::bad)?;
            json!({"png": base64::engine::general_purpose::STANDARD.encode(png)})
        }
        PhoneWish::Read(how) => {
            json!({"lines": cut(c.read(p, &how).await.map_err(ApiError::bad)?)})
        }
        PhoneWish::Do(what) => {
            c.act(p, &what).await.map_err(ApiError::bad)?;
            json!({})
        }
        PhoneWish::Log(lines) => {
            let text = c.log(p, lines).await.map_err(ApiError::bad)?;
            json!({"lines": cut(text.lines().map(str::to_owned).collect())})
        }
    })
}

#[derive(Deserialize)]
struct PhoneAgent {
    folder: PathBuf,
    phone: Option<String>,
    ask: PhoneWish,
}

async fn phone_agent(State(s): State<AppState>, Json(b): Json<PhoneAgent>) -> ApiResult {
    allowed()?;
    let (p, place) = whose(&s, &b.folder)?;
    let c = &s.0.computer.phones;
    if matches!(b.ask, PhoneWish::List) {
        return Ok(Json(json!(c.list().await)));
    }
    let who = Who {
        project: p.id(),
        place,
    };
    let mut phone = c.find(b.phone.as_deref()).await.map_err(ApiError::bad)?;
    if phone.real {
        let of = Of {
            what: What::Phone,
            id: &phone.id,
            name: &phone.name,
            front: false,
            risk: Some("phone"),
        };
        may(&s, &who, of).await?;
    }
    if let PhoneWish::Start { window } = b.ask {
        phone = c.start(&phone, window).await.map_err(ApiError::bad)?;
    }
    if !matches!(b.ask, PhoneWish::Stop) {
        remember(&s, &who.project, &phone);
    }
    let did = with_phone(&s, &phone, b.ask).await?;
    Ok(Json(json!({"phone": phone, "did": did})))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn grant(id: &str, front: bool, may: bool) -> Grant {
        Grant {
            project: "p".into(),
            what: What::App,
            id: id.into(),
            name: id.into(),
            front,
            may,
            always: true,
        }
    }

    #[test]
    fn what_was_allowed_is_all_that_is() {
        let ask = |all: &[Grant], front| said(all, "p", What::App, "x", front);
        assert_eq!(ask(&[], false), None);
        assert_eq!(ask(&[grant("y", true, true)], false), None);
        let yes = [grant("x", false, true)];
        assert_eq!(ask(&yes, false), Some(true));
        // The pointer is one more question.
        assert_eq!(ask(&yes, true), None);
        assert_eq!(said(&yes, "another", What::App, "x", false), None);
        assert_eq!(said(&yes, "p", What::Launch, "x", false), None);
        // A no to the pointer leaves the rest allowed; a no to the app is one
        // to everything.
        let half = [grant("x", false, true), grant("x", true, false)];
        assert_eq!(
            (ask(&half, false), ask(&half, true)),
            (Some(true), Some(false))
        );
        let no = [grant("x", false, false)];
        assert_eq!(
            (ask(&no, false), ask(&no, true)),
            (Some(false), Some(false))
        );
        assert_eq!(ask(&[grant("x", true, true)], false), Some(true));
    }

    #[test]
    fn the_last_word_counts_and_no_more_than_it_says() {
        let mut all = vec![grant("x", false, true), grant("y", false, true)];
        put(&mut all, grant("x", true, false));
        assert_eq!(said(&all, "p", What::App, "x", false), Some(true));
        assert_eq!(said(&all, "p", What::App, "x", true), Some(false));
        put(&mut all, grant("x", true, true));
        assert_eq!(said(&all, "p", What::App, "x", true), Some(true));
        put(&mut all, grant("x", false, false));
        assert_eq!(all.len(), 2);
        assert_eq!(said(&all, "p", What::App, "x", true), Some(false));
        assert_eq!(said(&all, "p", What::App, "y", false), Some(true));
    }

    #[test]
    fn what_agents_say_is_understood() {
        let d = |t: &str| serde_json::from_str::<Wish>(t);
        assert!(matches!(d(r#""apps""#), Ok(Wish::Apps)));
        assert!(matches!(d(r#"{"read":{"usable":true}}"#), Ok(Wish::Read(w)) if w.usable));
        assert!(matches!(
            d(r#"{"do":{"do":"act","name":"e3","what":"click"}}"#),
            Ok(Wish::Do(Do::Act { .. }))
        ));
        assert!(matches!(
            serde_json::from_str::<PhoneWish>(r#"{"do":{"do":"tap","x":0.5,"y":0.25}}"#),
            Ok(PhoneWish::Do(phone::Do::Tap { .. }))
        ));
        assert!(d(r#"{"do":{"do":"shut down"}}"#).is_err());
    }

    #[test]
    fn a_broken_file_allows_nothing() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("computer.json"), "{oops").unwrap();
        assert!(Computer::new(d.path()).lock().grants.is_empty());
        let c = Computer::new(d.path());
        let mut kept = grant("x", false, true);
        kept.always = false;
        c.lock().grants = vec![kept, grant("y", false, true)];
        c.save(&c.lock()).ok().unwrap();
        // What was allowed for now is not there the next time.
        assert_eq!(
            Computer::new(d.path()).lock().grants,
            [grant("y", false, true)]
        );
    }
}
