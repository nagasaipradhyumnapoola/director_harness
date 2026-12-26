//! The built-in browser (rows O-E01 to O-E05, ADR-081): its tabs for the app,
//! which gets the picture and sends what the user does, and for agents, which
//! say what to do with `director browser …`. Both work in the same tabs.

use std::pin::Pin;
use std::time::Duration;

use axum::extract::DefaultBodyLimit;
use base64::Engine as _;
use director_browser::desk::{Desk, Led, Shown, Way};
use director_browser::{Click, Pass, Size, Until, find, input};
use director_contracts::managed::{self, Ability};
use director_core::worktrees;
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

use super::*;

/// What a page may answer an agent with, in characters.
const LONGEST: usize = 200_000;
const PICTURES: usize = 64 * 1024;
/// A picture of a page that the user drew on, as text.
const DRAWN: usize = 24 * 1024 * 1024;
/// Notes on one page that are kept.
const NOTES: usize = 20;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/browser", get(all))
        .route("/browser/settings", post(settings))
        .route("/browser/profiles", post(add_profile))
        .route("/browser/profiles/{name}/remove", post(remove_profile))
        .route("/browser/profiles/{name}/sites", get(sites))
        .route("/browser/profiles/{name}/forget", post(forget_site))
        .route("/browser/profiles/{name}/cookies", post(cookies))
        .route("/browser/downloads/{file}/drop", post(drop_file))
        .route("/browser/agent", post(agent))
        .route("/projects/{id}/browser/tabs", get(tabs).post(open))
        .route("/projects/{id}/browser/again", post(again))
        .route(
            "/projects/{id}/browser/downloads/{file}/keep",
            post(keep_file),
        )
        .route("/projects/{id}/browser/tabs/{tab}", post(one))
        .route(
            "/projects/{id}/browser/tabs/{tab}/send",
            post(send).layer(DefaultBodyLimit::max(DRAWN)),
        )
        .route(
            "/projects/{id}/browser/tabs/{tab}/notes",
            get(notes).post(keep_notes),
        )
        .route("/projects/{id}/browser/tabs/{tab}/watch", get(watch))
        .route("/projects/{id}/browser/tabs/{tab}/window", post(window))
        .route("/projects/{id}/browser/tabs/{tab}/back", post(back))
}

pub(super) fn desk(home: &Path, exe: &Path, ssh: Arc<super::ssh::Ssh>) -> Desk {
    Desk::new(
        &home.join("browser"),
        Box::new(OverSsh {
            home: home.to_owned(),
            exe: exe.to_owned(),
            ssh,
        }),
    )
}

/// The app hears of changes on the stream it has open anyway.
pub(super) async fn tell(s: AppState) {
    s.0.browsers.watch_over();
    let mut changes = s.0.browsers.changes();
    loop {
        match changes.recv().await {
            Ok(()) | Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return,
        }
        // Many at once are told as one. What changes in the pause is not in
        // this one, so it stays for the next.
        while !matches!(
            changes.try_recv(),
            Err(TryRecvError::Empty | TryRecvError::Closed)
        ) {}
        let _ = s.0.notices.send(json!({"type": "browser"}));
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

fn allowed() -> Result<(), ApiError> {
    managed::check(Ability::Browser).map_err(ApiError::refused)
}

/// A machine of the user's, over the ssh that `director host proxy` runs.
/// It ends when nothing holds its input any more, also when this program is
/// stopped the hard way.
struct OverSsh {
    home: PathBuf,
    exe: PathBuf,
    ssh: Arc<super::ssh::Ssh>,
}

impl Way for OverSsh {
    fn to<'a>(
        &'a self,
        machine: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Led, String>> + Send + 'a>> {
        Box::pin(async move {
            let mut cmd = tokio::process::Command::new(&self.exe);
            cmd.args(["host", "proxy", "--", machine])
                .env("DIRECTOR_HOME", &self.home)
                .envs(self.ssh.env())
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            hide_window(&mut cmd);
            let mut child = cmd.spawn().map_err(|e| e.to_string())?;
            let hold = child.stdin.take();
            let out = child.stdout.take().ok_or("no output")?;
            let mut line = String::new();
            let mut out = BufReader::new(out);
            let read = out.read_line(&mut line);
            let read = tokio::time::timeout(Duration::from_secs(40), read).await;
            let port = matches!(read, Ok(Ok(n)) if n > 0)
                .then(|| serde_json::from_str::<Value>(&line).ok())
                .flatten();
            let Some(v) = port else {
                drop(hold);
                let out = tokio::time::timeout(Duration::from_secs(5), child.wait_with_output())
                    .await
                    .ok()
                    .and_then(Result::ok);
                let why = out.map(|o| refusal(&o.stderr)).unwrap_or_default();
                return Err(if why.is_empty() {
                    format!("{machine} did not answer")
                } else {
                    why
                });
            };
            tokio::spawn(async move { child.wait().await });
            Ok(Led {
                port: v["port"].as_u64().and_then(|p| u16::try_from(p).ok()),
                hold: hold.map(|h| Box::new(h) as Box<dyn std::any::Any + Send + Sync>),
            })
        })
    }
}

/// The last thing a command said, without the word before it.
fn refusal(stderr: &[u8]) -> String {
    String::from_utf8_lossy(stderr)
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or_default()
        .trim_start_matches("Error: ")
        .trim_start_matches("error: ")
        .to_owned()
}

async fn all(State(s): State<AppState>) -> ApiResult {
    let d = &s.0.browsers;
    let (name, why) = match (allowed(), find::browser()) {
        (Err(e), _) => (None, Some(e.1)),
        (_, Ok(p)) => (Some(find::name(&p)), None),
        (_, Err(e)) => (None, Some(e)),
    };
    let profiles = d.profiles();
    Ok(Json(json!({
        "name": name, "why": why, "profiles": profiles, "usual": d.usual(""),
        "idle": d.idle(), "downloads": d.downloads(),
    })))
}

#[derive(Deserialize)]
struct Set {
    idle: Option<u64>,
    /// The profile of new tabs: of `project`, or of all that have none.
    profile: Option<String>,
    #[serde(default)]
    project: String,
}

async fn settings(State(s): State<AppState>, Json(b): Json<Set>) -> ApiResult {
    if let Some(m) = b.idle {
        s.0.browsers.set_idle(m.min(7 * 24 * 60));
    }
    if let Some(p) = &b.profile {
        if !b.project.is_empty() {
            project(&s, &b.project)?;
        }
        s.0.browsers
            .set_usual(&b.project, Some(p.as_str()).filter(|p| !p.is_empty()))
            .map_err(ApiError::bad)?;
    }
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

async fn add_profile(State(s): State<AppState>, Json(b): Json<Named>) -> ApiResult {
    let name = s.0.browsers.add_profile(&b.name).map_err(ApiError::bad)?;
    Ok(Json(json!({ "name": name })))
}

async fn remove_profile(State(s): State<AppState>, UrlPath(name): UrlPath<String>) -> ApiResult {
    s.0.browsers
        .remove_profile(&name)
        .await
        .map_err(ApiError::bad)?;
    Ok(Json(json!({})))
}

async fn sites(State(s): State<AppState>, UrlPath(name): UrlPath<String>) -> ApiResult {
    allowed()?;
    let all = s.0.browsers.sites(&name).await.map_err(ApiError::bad)?;
    Ok(Json(json!(all)))
}

#[derive(Deserialize)]
struct Site {
    site: String,
}

async fn forget_site(
    State(s): State<AppState>,
    UrlPath(name): UrlPath<String>,
    Json(b): Json<Site>,
) -> ApiResult {
    allowed()?;
    let n =
        s.0.browsers
            .forget_site(&name, &b.site)
            .await
            .map_err(ApiError::bad)?;
    Ok(Json(json!({ "cookies": n })))
}

#[derive(Deserialize)]
struct Text {
    text: String,
}

async fn cookies(
    State(s): State<AppState>,
    UrlPath(name): UrlPath<String>,
    Json(b): Json<Text>,
) -> ApiResult {
    allowed()?;
    let (n, sites) =
        s.0.browsers
            .import_cookies(&name, &b.text)
            .await
            .map_err(ApiError::bad)?;
    Ok(Json(json!({ "cookies": n, "sites": sites })))
}

async fn drop_file(State(s): State<AppState>, UrlPath(file): UrlPath<String>) -> ApiResult {
    s.0.browsers
        .drop_download(&file)
        .await
        .map_err(ApiError::bad)?;
    Ok(Json(json!({})))
}

/// The folder of a workspace, or of the project itself.
fn folder(s: &AppState, p: &Project, place: Option<&str>) -> Result<PathBuf, ApiError> {
    match place {
        None => Ok(p.repo.clone()),
        Some(n) => {
            let root = worktrees::root(&s.0.home, &p.repo).map_err(ApiError::bad)?;
            let known = director_agents::mcp::plain_word(n) && root.join(n).is_dir();
            known
                .then(|| root.join(n))
                .ok_or_else(|| ApiError::missing(format!("no workspace `{n}`")))
        }
    }
}

#[derive(Deserialize)]
struct Keep {
    place: Option<String>,
}

/// Puts a file a page gave into the project, under a name that is free.
async fn keep_file(
    State(s): State<AppState>,
    UrlPath((id, file)): UrlPath<(String, String)>,
    Json(b): Json<Keep>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let to = folder(&s, &p, b.place.as_deref())?;
    let d =
        s.0.browsers
            .downloads()
            .into_iter()
            .find(|d| d.id == file && d.state == "done")
            .ok_or_else(|| ApiError::missing("there is no such file"))?;
    let name = tokio::task::spawn_blocking(move || copy_free(&d.file, &to, &d.name))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
    Ok(Json(json!({ "path": name })))
}

fn copy_free(from: &Path, folder: &Path, name: &str) -> std::io::Result<String> {
    let p = Path::new(name);
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    let ext = p
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for n in 1..1000 {
        let name = if n == 1 {
            format!("{stem}{ext}")
        } else {
            format!("{stem} ({n}){ext}")
        };
        // Never over a file that is there, even one made this moment.
        match std::fs::File::create_new(folder.join(&name)) {
            Ok(mut out) => {
                std::io::copy(&mut std::fs::File::open(from)?, &mut out)?;
                return Ok(name);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("there are too many of that name"))
}

async fn tabs(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    project(&s, &id)?;
    Ok(Json(json!({
        "tabs": s.0.browsers.tabs(&id, None), "usual": s.0.browsers.usual(&id),
    })))
}

#[derive(Deserialize)]
struct Open {
    /// What was typed: an address, or words to look for.
    url: String,
    place: Option<String>,
    profile: Option<String>,
    machine: Option<String>,
}

async fn open(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Open>,
) -> ApiResult {
    let p = project(&s, &id)?;
    folder(&s, &p, b.place.as_deref())?;
    Ok(Json(json!(open_in(&s, &id, &b).await?)))
}

async fn open_in(s: &AppState, id: &str, b: &Open) -> Result<Shown, ApiError> {
    allowed()?;
    let url = input::address(&b.url).map_err(ApiError::bad)?;
    let machine = b.machine.as_deref().filter(|m| !m.is_empty());
    if let Some(m) = machine {
        terminal::machine(m)?;
        managed::check(Ability::Hosts).map_err(ApiError::refused)?;
    }
    s.0.browsers
        .open(
            id,
            b.place.as_deref(),
            &url,
            b.profile.as_deref().filter(|p| !p.is_empty()),
            machine,
        )
        .await
        .map_err(ApiError::bad)
}

async fn again(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    project(&s, &id)?;
    allowed()?;
    let t = s.0.browsers.again(&id).await.map_err(ApiError::bad)?;
    Ok(Json(json!(t)))
}

/// Opens the profile of a tab in a window on this computer, and closes that
/// window again. Only the app asks for it: agents have no way to.
async fn window(
    State(s): State<AppState>,
    UrlPath((id, tab)): UrlPath<(String, String)>,
) -> ApiResult {
    allowed()?;
    project(&s, &id)?;
    its(&s, &id, &tab)?;
    s.0.browsers.window(&tab).await.map_err(ApiError::bad)?;
    Ok(Json(json!({})))
}

async fn back(
    State(s): State<AppState>,
    UrlPath((id, tab)): UrlPath<(String, String)>,
) -> ApiResult {
    project(&s, &id)?;
    its(&s, &id, &tab)?;
    s.0.browsers.back(&tab).await.map_err(ApiError::bad)?;
    Ok(Json(json!({})))
}

/// What can be done with a tab.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", tag = "do")]
enum Do {
    Info,
    Go {
        url: String,
    },
    Back,
    Forward,
    Reload {
        #[serde(default)]
        hard: bool,
    },
    Stop,
    Close,
    Sleep,
    Size {
        #[serde(flatten)]
        size: Size,
        #[serde(default)]
        fixed: bool,
    },
    Snapshot {
        /// Only what can be used: links, buttons and fields.
        #[serde(default)]
        usable: bool,
        /// Only what is new since the last one.
        #[serde(default)]
        delta: bool,
        /// Only what is in this part of the page.
        #[serde(default)]
        of: Option<String>,
        /// Only so many levels deep.
        #[serde(default)]
        depth: Option<usize>,
    },
    /// What the user noted on the page and has not sent yet.
    Notes,
    /// How wide the page is and how wide it would like to be.
    Widths,
    Click {
        what: String,
        #[serde(default)]
        how: Click,
    },
    Hover {
        what: String,
    },
    Fill {
        what: String,
        text: String,
    },
    Type {
        text: String,
    },
    Press {
        key: String,
    },
    Scroll {
        what: Option<String>,
        #[serde(default)]
        dx: f64,
        #[serde(default)]
        dy: f64,
    },
    Wait {
        until: Until,
        seconds: Option<f64>,
    },
    Picture {
        #[serde(default)]
        whole: bool,
        what: Option<String>,
    },
    Pdf,
    Console,
    Network,
    Answer {
        yes: bool,
        text: Option<String>,
    },
    Run {
        code: String,
    },
    At {
        x: f64,
        y: f64,
    },
    Find {
        text: String,
        #[serde(default)]
        back: bool,
    },
    Selected,
}

fn its(s: &AppState, id: &str, tab: &str) -> Result<Shown, ApiError> {
    let t = s.0.browsers.tab(tab).map_err(ApiError::missing)?;
    if t.tab.project == id {
        Ok(t)
    } else {
        Err(ApiError::missing(format!("There is no tab {tab}")))
    }
}

async fn one(
    State(s): State<AppState>,
    UrlPath((id, tab)): UrlPath<(String, String)>,
    Json(b): Json<Do>,
) -> ApiResult {
    project(&s, &id)?;
    its(&s, &id, &tab)?;
    act(&s, &tab, b).await.map(Json)
}

async fn act(s: &AppState, tab: &str, what: Do) -> Result<Value, ApiError> {
    allowed()?;
    let d = &s.0.browsers;
    match what {
        Do::Info => return Ok(json!(d.tab(tab).map_err(ApiError::missing)?)),
        Do::Close => return done(d.close(tab).await),
        Do::Notes => return Ok(json!({ "notes": d.notes(tab) })),
        Do::Sleep => return done(d.sleep(tab, true).await),
        _ => {}
    }
    let (b, id) = d.live(tab).await.map_err(ApiError::bad)?;
    let r = match what {
        Do::Info | Do::Close | Do::Sleep | Do::Notes => Ok(()),
        Do::Widths => return b.widths(&id).await.map_err(ApiError::bad),
        Do::Go { url } => {
            let url = input::address(&url).map_err(ApiError::bad)?;
            b.go(&id, &url).await
        }
        Do::Back => b.step(&id, -1).await,
        Do::Forward => b.step(&id, 1).await,
        Do::Reload { hard } => b.reload(&id, hard).await,
        Do::Stop => b.stop(&id).await,
        Do::Size { size, fixed } => b.resize(&id, size, fixed).await,
        Do::Snapshot {
            usable,
            delta,
            of,
            depth,
        } => {
            let lines = if of.is_some() || depth.is_some() {
                b.part(&id, of.as_deref(), depth, usable).await
            } else {
                b.snapshot(&id, usable, delta).await
            };
            let lines = lines.map_err(ApiError::bad)?;
            let i = b.info(&id).map_err(ApiError::bad)?;
            return Ok(json!({
                "url": i.url, "title": i.title, "question": i.question, "failed": i.failed,
                "lines": cut(lines),
            }));
        }
        Do::Click { what, how } => b.click(&id, &what, how).await,
        Do::Hover { what } => b.hover(&id, &what).await,
        Do::Fill { what, text } => b.fill(&id, &what, &text).await,
        Do::Type { text } => b.write(&id, &text).await,
        Do::Press { key } => b.press(&id, &key).await,
        Do::Scroll { what, dx, dy } => b.scroll(&id, what.as_deref(), dx, dy).await,
        Do::Wait { until, seconds } => {
            let limit = seconds.unwrap_or(20.0).clamp(0.1, 25.0);
            b.wait(&id, &until, Duration::from_secs_f64(limit)).await
        }
        Do::Picture { whole, what } => {
            let png = b.picture(&id, whole, what.as_deref()).await;
            return Ok(json!({ "png": png.map_err(ApiError::bad)? }));
        }
        Do::Pdf => {
            let pdf = b.pdf(&id).await.map_err(ApiError::bad)?;
            return Ok(json!({ "pdf": pdf }));
        }
        Do::Console => return Ok(json!(b.console(&id).map_err(ApiError::bad)?)),
        Do::Network => return Ok(json!(b.network(&id).map_err(ApiError::bad)?)),
        Do::Answer { yes, text } => b.answer(&id, yes, text.as_deref()).await,
        Do::Run { code } => {
            let v = b.run(&id, &code).await.map_err(ApiError::bad)?;
            let text = v.to_string();
            return Ok(if text.len() > LONGEST {
                json!({ "value": text.chars().take(LONGEST).collect::<String>(), "cut": true })
            } else {
                json!({ "value": v })
            });
        }
        Do::At { x, y } => return b.at(&id, x, y).await.map_err(ApiError::bad),
        Do::Find { text, back } => {
            let found = b.find(&id, &text, back).await.map_err(ApiError::bad)?;
            return Ok(json!({ "found": found }));
        }
        Do::Selected => {
            let v = b.run(&id, SELECTED).await.map_err(ApiError::bad)?;
            return Ok(json!({ "text": v }));
        }
    };
    r.map_err(ApiError::bad)?;
    let i = b.info(&id);
    Ok(json!({
        "url": i.as_ref().ok().map(|i| &i.url), "title": i.as_ref().ok().map(|i| &i.title),
        "question": i.as_ref().ok().map(|i| &i.question), "failed": i.as_ref().ok().map(|i| &i.failed),
    }))
}

/// What is marked, in a field too, but never in one for a password.
const SELECTED: &str = r#"(() => {
  const e = document.activeElement;
  if (e && typeof e.selectionStart === "number") return e.type === "password" ? "" : e.value.slice(e.selectionStart, e.selectionEnd);
  return String(getSelection());
})()"#;

fn done(r: Result<(), String>) -> Result<Value, ApiError> {
    r.map(|()| json!({})).map_err(ApiError::bad)
}

pub(super) fn cut(lines: Vec<String>) -> Vec<String> {
    let mut left = LONGEST;
    let all = lines.len();
    let mut out: Vec<String> = lines
        .into_iter()
        .take_while(|l| {
            let fits = l.len() <= left;
            left = left.saturating_sub(l.len());
            fits
        })
        .collect();
    if out.len() < all {
        out.push(format!("({} more lines)", all - out.len()));
    }
    out
}

#[derive(Deserialize)]
struct Hand {
    /// The agent's tile.
    to: String,
    text: String,
    /// Whether it gets a picture of what is shown too.
    #[serde(default)]
    picture: bool,
    /// That picture as the user drew on it, a PNG in base64.
    #[serde(default)]
    drawn: Option<String>,
}

#[derive(Deserialize)]
struct Noted {
    notes: Vec<Value>,
}

async fn notes(
    State(s): State<AppState>,
    UrlPath((id, tab)): UrlPath<(String, String)>,
) -> ApiResult {
    project(&s, &id)?;
    its(&s, &id, &tab)?;
    Ok(Json(json!({ "notes": s.0.browsers.notes(&tab) })))
}

/// Keeps what the user noted, so that it is there after a restart and an
/// agent can read it.
async fn keep_notes(
    State(s): State<AppState>,
    UrlPath((id, tab)): UrlPath<(String, String)>,
    Json(b): Json<Noted>,
) -> ApiResult {
    project(&s, &id)?;
    its(&s, &id, &tab)?;
    if b.notes.len() > NOTES || json!(b.notes).to_string().len() > LONGEST {
        return Err(ApiError::bad("these are more notes than are kept"));
    }
    done(s.0.browsers.set_notes(&tab, b.notes)).map(Json)
}

/// Hands what the user noted on a page to an agent (row O-E04).
async fn send(
    State(s): State<AppState>,
    UrlPath((id, tab)): UrlPath<(String, String)>,
    Json(b): Json<Hand>,
) -> ApiResult {
    project(&s, &id)?;
    its(&s, &id, &tab)?;
    if b.text.trim().is_empty() || b.text.len() > LONGEST {
        return Err(ApiError::bad("there is nothing to send, or too much"));
    }
    let to = groups::agent_at(&s, &id, &b.to)?;
    let mut text = b.text;
    if b.picture || b.drawn.is_some() {
        allowed()?;
        let png = if let Some(d) = &b.drawn {
            let png = base64::engine::general_purpose::STANDARD
                .decode(d)
                .map_err(|_| ApiError::bad("that is no picture"))?;
            if !png.starts_with(b"\x89PNG") {
                return Err(ApiError::bad("that is no picture"));
            }
            png
        } else {
            let (page, at) = s.0.browsers.live(&tab).await.map_err(ApiError::bad)?;
            let png = page.picture(&at, false, None).await;
            director_browser::bytes(&png.map_err(ApiError::bad)?).map_err(ApiError::bad)?
        };
        let path = match &to {
            // Asleep it has the same files as awake.
            groups::Agent::Terminal(t) => dropped::keep(&s, t, "page.png", png.into()).await?.0,
            groups::Agent::Chat(_, c) => {
                let head = c.head();
                dropped::keep_for(&s, &head.about.id, "page.png", png.into()).await?
            }
        };
        let what = if b.drawn.is_some() {
            "A picture of the page with what I drew on it"
        } else {
            "A picture of the page as I see it"
        };
        text.push_str(&format!("\n\n{what}: {path}"));
    }
    let name = groups::hand(&s, to, text).await?;
    Ok(Json(json!({ "to": name })))
}

#[derive(Deserialize)]
struct FromAgent {
    /// Where the command was run, which says whose tabs it means.
    folder: PathBuf,
    /// The tab; without it, the one of that place that was used last.
    tab: Option<String>,
    /// Only while the page has this address.
    expect: Option<String>,
    /// `list` or `open`, or else what to do in `act`.
    #[serde(default)]
    ask: Ask,
    #[serde(default)]
    act: Option<Do>,
    #[serde(default)]
    open: Option<Open>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Ask {
    #[default]
    Act,
    List,
    Open,
}

/// The project and workspace a folder is in.
pub(super) fn whose(s: &AppState, folder: &Path) -> Result<(Project, Option<String>), ApiError> {
    let at = folder
        .canonicalize()
        .map_err(|e| ApiError::bad(format!("{}: {e}", folder.display())))?;
    let mut best: Option<(usize, Project, Option<String>)> = None;
    for p in projects(&s.0.home) {
        let within = worktrees::root(&s.0.home, &p.repo)
            .ok()
            .and_then(|r| r.canonicalize().ok())
            .and_then(|r| {
                let first = at.strip_prefix(r).ok()?.components().next()?;
                Some(first.as_os_str().to_str()?.to_owned())
            });
        if within.is_some() {
            return Ok((p, within));
        }
        // The innermost of projects that lie in each other.
        if let Ok(r) = p.repo.canonicalize()
            && at.starts_with(&r)
        {
            let depth = r.components().count();
            if best.as_ref().is_none_or(|b| b.0 < depth) {
                best = Some((depth, p, None));
            }
        }
    }
    best.map(|(_, p, n)| (p, n))
        .ok_or_else(|| ApiError::bad("this folder is in no project of Director"))
}

async fn agent(State(s): State<AppState>, Json(b): Json<FromAgent>) -> ApiResult {
    let (p, place) = whose(&s, &b.folder)?;
    let id = p.id();
    let d = &s.0.browsers;
    match b.ask {
        Ask::List => {
            return Ok(Json(json!(d.tabs(&id, Some(place.as_deref())))));
        }
        Ask::Open => {
            let o = b.open.ok_or_else(|| ApiError::bad("open what?"))?;
            let o = Open { place, ..o };
            return Ok(Json(json!(open_in(&s, &id, &o).await?)));
        }
        Ask::Act => {}
    }
    let act_on = b.act.ok_or_else(|| ApiError::bad("do what?"))?;
    // An agent reaches the tabs of its project, not those of others, which
    // may be signed in where it has no business.
    let tab = match &b.tab {
        Some(t) => its(&s, &id, t)?,
        None => d
            .tabs(&id, Some(place.as_deref()))
            .into_iter()
            .max_by_key(|t| (t.tab.used, number(&t.tab.id)))
            .ok_or_else(|| {
                ApiError::bad("no tab is open here; begin with `director browser open <address>`")
            })?,
    };
    if let Some(e) = &b.expect
        && *e != tab.tab.url
    {
        return Err(ApiError::bad(format!(
            "the page is {} now, not {e}; nothing was done",
            tab.tab.url
        )));
    }
    let mut r = act(&s, &tab.tab.id, act_on).await?;
    if let Some(o) = r.as_object_mut() {
        o.insert("tab".into(), json!(tab.tab.id));
    }
    Ok(Json(r))
}

fn number(id: &str) -> u64 {
    id.trim_start_matches('t').parse().unwrap_or(0)
}

/// What the app says while it shows a tab.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Said {
    Pass(Pass),
    Size(Size),
}

/// A WebSocket with the live picture of a tab: each text message out is a
/// JPEG in base64, or an object with what is under the pointer. In come
/// [`Said`]s.
async fn watch(
    State(s): State<AppState>,
    UrlPath((id, tab)): UrlPath<(String, String)>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    allowed()?;
    project(&s, &id)?;
    its(&s, &id, &tab)?;
    Ok(ws
        .protocols([PROTOCOL])
        .max_message_size(PICTURES)
        .on_upgrade(move |socket| show(socket, s, tab)))
}

async fn show(mut socket: WebSocket, s: AppState, tab: String) {
    let opened = async {
        let live = s.0.browsers.live(&tab).await?;
        let w = live.0.watch(&live.1).await?;
        Ok::<_, String>((live, w))
    };
    let ((b, id), mut w) = match opened.await {
        Ok(x) => x,
        Err(e) => {
            let v = json!({ "error": e }).to_string();
            let _ = socket.send(WsMessage::Text(v.into())).await;
            return;
        }
    };
    // What the user does is done in order, beside the pictures: a page that
    // is slow to answer must not hold them up.
    let (todo, mut doing) = tokio::sync::mpsc::channel::<Said>(256);
    let (under, mut seen) = tokio::sync::mpsc::channel::<Value>(4);
    let work = tokio::spawn({
        let (b, id) = (b.clone(), id.clone());
        async move {
            let mut last = Value::Null;
            while let Some(mut said) = doing.recv().await {
                // Of many moves only the last counts.
                while is_move(&said) {
                    match doing.try_recv() {
                        Ok(next) if is_move(&next) => said = next,
                        Ok(next) => {
                            let _ = carry_out(&b, &id, &said).await;
                            said = next;
                        }
                        Err(_) => break,
                    }
                }
                let _ = carry_out(&b, &id, &said).await;
                if let Said::Pass(Pass::Mouse(m)) = &said
                    && is_move(&said)
                    && m.buttons == 0
                    && let Ok(v) = b.under(&id, m.x, m.y).await
                    && v != last
                {
                    last = v.clone();
                    let _ = under.try_send(v);
                }
            }
        }
    });
    loop {
        tokio::select! {
            p = w.next() => match p {
                Some(p) => {
                    if socket.send(WsMessage::Text(p.as_ref().into())).await.is_err() {
                        break;
                    }
                }
                None => break,
            },
            Some(v) = seen.recv() => {
                if socket.send(WsMessage::Text(v.to_string().into())).await.is_err() {
                    break;
                }
            }
            m = socket.recv() => match m {
                Some(Ok(WsMessage::Text(t))) => {
                    if let Ok(x) = serde_json::from_str::<Said>(&t) {
                        // One who types faster than the page takes it waits.
                        let _ = todo.send(x).await;
                    }
                }
                Some(Ok(WsMessage::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
        }
    }
    work.abort();
    let _ = socket.send(WsMessage::Close(None)).await;
}

fn is_move(s: &Said) -> bool {
    matches!(s, Said::Pass(Pass::Mouse(m)) if m.kind == director_browser::MouseKind::Move)
}

async fn carry_out(b: &director_browser::Browser, id: &str, s: &Said) -> Result<(), String> {
    match s {
        Said::Pass(p) => b.pass(id, p).await,
        // One with a size of its own keeps it.
        Said::Size(_) if b.info(id)?.fixed => Ok(()),
        Said::Size(z) => b.resize(id, *z, false).await,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn what_the_app_and_agents_say_is_understood() {
        let d = |t: &str| serde_json::from_str::<Do>(t);
        assert!(matches!(d(r#"{"do":"back"}"#), Ok(Do::Back)));
        assert!(matches!(
            d(r#"{"do":"click","what":"e3"}"#),
            Ok(Do::Click {
                how: Click::Left,
                ..
            })
        ));
        assert!(matches!(
            d(r#"{"do":"wait","until":{"text":"Paid"}}"#),
            Ok(Do::Wait {
                until: Until::Text(_),
                seconds: None
            })
        ));
        let Ok(Do::Size { size, fixed }) =
            d(r#"{"do":"size","width":390,"height":844,"mobile":true,"fixed":true}"#)
        else {
            panic!("a size");
        };
        assert!(fixed && size.mobile && size.scale == 1.0);
        assert!(d(r#"{"do":"format the disk"}"#).is_err());
        let s: Said =
            serde_json::from_str(r#"{"pass":{"mouse":{"kind":"move","x":1,"y":2}}}"#).unwrap();
        assert!(is_move(&s));
        assert!(serde_json::from_str::<Said>(r#"{"pass":{"key":"Enter"}}"#).is_ok());
    }

    #[test]
    fn a_long_page_is_cut_and_says_so() {
        let l = cut(vec!["x".repeat(LONGEST), "y".into(), "z".into()]);
        assert_eq!((l.len(), l[1].as_str()), (2, "(2 more lines)"));
        assert_eq!(cut(vec!["a".into()]), ["a"]);
    }

    #[test]
    fn a_file_never_takes_the_place_of_another() {
        let d = tempfile::tempdir().unwrap();
        let from = d.path().join("from");
        std::fs::write(&from, "new").unwrap();
        let to = d.path().join("to");
        std::fs::create_dir(&to).unwrap();
        std::fs::write(to.join("a.txt"), "old").unwrap();
        assert_eq!(copy_free(&from, &to, "a.txt").unwrap(), "a (2).txt");
        assert_eq!(copy_free(&from, &to, "b").unwrap(), "b");
        assert_eq!(std::fs::read_to_string(to.join("a.txt")).unwrap(), "old");
    }
}
