//! Cloud, hosts and machines over the local API (spec Part X).
//!
//! Each route runs one fixed `director` subcommand and returns its JSON, so
//! the rules for uploading, secrets and spending live in one place. Values
//! from a request are always `--name=value` or come after `--`, so none can
//! become an option. Credentials go to the child's environment, never to
//! its arguments, and from there to the OS keychain.
//!
//! Nothing here uploads on its own unless the user chose an interval for
//! that project (§72); see [`auto_sync`].

use std::time::Duration;

use chrono::{DateTime, Utc};

use super::*;

/// How often the interval is checked, and the shortest one allowed.
const TICK: Duration = Duration::from_secs(30);
const MIN_MINUTES: i64 = 5;
/// A machine that was kept after its time is looked at again after this.
const AGAIN_MINUTES: i64 = 10;

/// What the last automatic push of a project did.
#[derive(Debug, Clone, Serialize)]
pub(super) struct AutoPush {
    at: DateTime<Utc>,
    ok: bool,
    message: String,
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/cloud", get(show))
        .route("/projects/{id}/deployments", get(deployments))
        .route(
            "/projects/{id}/orchestrator/machines",
            post(worker_machines),
        )
        .route("/projects/{id}/cloud/connect", post(connect))
        .route("/projects/{id}/cloud/disconnect", post(disconnect))
        .route("/projects/{id}/cloud/plan", get(plan))
        .route("/projects/{id}/cloud/push", post(push))
        .route("/projects/{id}/cloud/catch-up", post(catch_up))
        .route("/projects/{id}/cloud/sync", post(sync))
        .route("/projects/{id}/cloud/handoff", post(handoff))
        .route("/projects/{id}/cloud/invite", post(invite))
        .route("/projects/{id}/cloud/pair", post(pair))
        .route("/projects/{id}/cloud/unpair", post(unpair))
        .route("/projects/{id}/cloud/jobs", get(jobs).post(queue))
        .route("/projects/{id}/hosts/{host}", get(runtime))
        .route("/projects/{id}/hosts/{host}/deploy", post(deploy))
        .route("/projects/{id}/hosts/{host}/{action}", post(on_host))
        .route("/cloud/catalog", get(catalog))
        .route("/cloud/catalog/{entry}/open", post(open_page))
        .route("/open-link", post(open_link))
        .route("/hosts", get(hosts).post(add_host))
        .route("/hosts/{host}/{action}", post(host_action))
        .route("/costs", get(costs))
        .route("/prices", post(price))
        .route("/machines", get(machines).post(create_machine))
        .route("/machines/connect", post(connect_provider_account))
        .route("/machines/sizes", get(sizes))
        .route("/machines/{name}/delete", post(delete_machine))
        .route("/machines/{name}/schedule", post(schedule_machine))
}

/// Runs `director <args>` and returns the JSON it printed.
///
/// It runs to its end even when the client goes away: half a deployment, or
/// a machine that is paid for but not recorded, is worse than a late answer.
pub(super) async fn director(
    s: &AppState,
    args: Vec<String>,
    env: Vec<(&'static str, String)>,
) -> ApiResult {
    let out = output(s, args, env).await?;
    if !out.status.success() {
        return Err(refused(&out.stderr));
    }
    answer(&out.stdout)
}

/// As [`director`], for a command whose error says something in JSON as
/// well, such as `environment check` when a machine lacks something.
pub(super) async fn director_answering(s: &AppState, args: Vec<String>) -> ApiResult {
    let out = output(s, args, Vec::new()).await?;
    match answer(&out.stdout) {
        Ok(v) if out.status.code() == Some(1) || out.status.success() => Ok(v),
        _ if !out.status.success() => Err(refused(&out.stderr)),
        r => r,
    }
}

fn answer(stdout: &[u8]) -> ApiResult {
    serde_json::from_slice(stdout)
        .map(Json)
        .map_err(|e| ApiError::internal(format!("director answered something unexpected: {e}")))
}

async fn output(
    s: &AppState,
    args: Vec<String>,
    env: Vec<(&'static str, String)>,
) -> Result<std::process::Output, ApiError> {
    let mut cmd = tokio::process::Command::new(&s.0.exe);
    if args
        .first()
        .is_some_and(|a| a == "host" || a == "workspace")
    {
        cmd.envs(s.0.ssh.env());
    }
    cmd.args(&args)
        .envs(env)
        .env("DIRECTOR_HOME", &s.0.home)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    hide_window(&mut cmd);
    let exe = s.0.exe.clone();
    tokio::spawn(async move { cmd.output().await })
        .await
        .map_err(ApiError::internal)?
        .map_err(|e| ApiError::internal(format!("starting {}: {e}", exe.display())))
}

/// What `director` said when it ended with an error.
pub(super) fn refused(stderr: &[u8]) -> ApiError {
    let why = String::from_utf8_lossy(stderr);
    let why = why.trim();
    ApiError(
        StatusCode::UNPROCESSABLE_ENTITY,
        why.strip_prefix("error: ").unwrap_or(why).to_owned(),
    )
}

/// `director cloud` for one project.
pub(super) async fn cloud(
    s: &AppState,
    p: &Project,
    rest: impl IntoIterator<Item = String>,
    env: Vec<(&'static str, String)>,
) -> ApiResult {
    let mut args = vec![
        "cloud".to_owned(),
        "--json".to_owned(),
        format!("--repo={}", p.repo.display()),
        format!("--state-dir={}", p.state_dir.display()),
    ];
    args.extend(rest);
    director(s, args, env).await
}

#[derive(Deserialize)]
struct WorkerMachines {
    machines: Vec<String>,
    work_here: bool,
}

/// Where the Orchestrator's workers run.
async fn worker_machines(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<WorkerMachines>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let mut args = vec![
        "orchestrate".to_owned(),
        "set".to_owned(),
        "--json".to_owned(),
        format!("--repo={}", p.repo.display()),
        format!("--state-dir={}", p.state_dir.display()),
    ];
    if b.machines.is_empty() {
        if !b.work_here {
            return Err(ApiError::bad("workers need a machine, or this computer"));
        }
        args.push("--only-here".to_owned());
    } else {
        args.extend(b.machines.iter().map(|m| format!("--machine={m}")));
        args.push(format!("--work-here={}", b.work_here));
    }
    let Json(settings) = director(&s, args, Vec::new()).await?;
    Ok(Json(json!({ "settings": settings })))
}

fn words<const N: usize>(w: [&str; N]) -> Vec<String> {
    w.map(str::to_owned).to_vec()
}

/// A text the user typed, or nothing when it is blank.
fn given(v: &Option<String>) -> Option<&str> {
    v.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

fn config(p: &Project) -> Option<Value> {
    let b = std::fs::read(p.state_dir.join("cloud").join("config.json")).ok()?;
    serde_json::from_slice(&b).ok()
}

/// The last version that verified, and how pushing it went.
fn verified(p: &Project) -> Option<Value> {
    let b = std::fs::read(p.state_dir.join("cloud").join("verified.json")).ok()?;
    serde_json::from_slice(&b).ok()
}

/// Whether a verified version is still to be pushed: it verified while the
/// project synced after verified work, and the push failed, or was cut
/// short, a while ago.
fn unsent(v: &Value, now: DateTime<Utc>) -> bool {
    let since = match &v["tried"] {
        Value::Null => &v["at"],
        t if t["ok"] == false => &t["at"],
        _ => return false,
    };
    v["automatic"] == true
        && since
            .as_str()
            .and_then(|t| t.parse::<DateTime<Utc>>().ok())
            .is_some_and(|t| now - t >= chrono::Duration::minutes(AGAIN_MINUTES))
}

/// The machines this project is on, each with its folder there.
pub(super) fn deployed(p: &Project) -> Value {
    std::fs::read(p.state_dir.join("cloud").join("hosts.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| json!([]))
}

/// The project's folder on one machine, when it is there.
pub(super) fn folder_on(p: &Project, host: &str) -> Option<String> {
    let its = || director_core::workspace_machines::folder_on(&p.state_dir, host);
    let deployed = deployed(p);
    let dir = deployed
        .as_array()
        .and_then(|all| all.iter().find(|d| d["host"] == host));
    dir.and_then(|d| d["dir"].as_str().map(str::to_owned))
        .or_else(its)
}

async fn deployments(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    Ok(Json(deployed(&project(&s, &id)?)))
}

async fn show(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    let Some(cfg) = config(&p) else {
        return Ok(Json(json!({ "connected": false })));
    };
    let deployed = deployed(&p);
    // Read before the status: a push that is said to be done is then also
    // in the status, never one step behind it.
    let auto = if cfg["sync"] == "verified" {
        verified(&p).map_or(Value::Null, |v| v["tried"].clone())
    } else {
        json!(s.0.auto.lock().ok().and_then(|m| m.get(&id).cloned()))
    };
    // Storage that is away is something to show, not a failed request.
    let (status, error) = match cloud(&s, &p, words(["status"]), vec![]).await {
        Ok(Json(v)) => (v, None),
        Err(e) => (Value::Null, Some(e.1)),
    };
    Ok(Json(json!({
        "connected": true, "config": cfg, "status": status, "error": error,
        "deployments": deployed, "last_auto_push": auto,
        "live": live::shown(&s, &p),
    })))
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Storage {
    Folder {
        path: String,
    },
    Relay {
        url: String,
        token: Option<String>,
    },
    S3 {
        endpoint: String,
        bucket: String,
        region: Option<String>,
        #[serde(default)]
        path_style: bool,
        access_key: Option<String>,
        secret_key: Option<String>,
    },
}

async fn connect(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Storage>,
) -> ApiResult {
    let p = project(&s, &id)?;
    if versions::open(&p.state_dir)
        .map_err(ApiError::internal)?
        .is_none()
    {
        director_vcs::Vcs::init(&versions::vcs_dir(&p.state_dir)).map_err(ApiError::internal)?;
    }
    let mut args = words(["connect"]);
    let mut env = Vec::new();
    match &b {
        Storage::Folder { path } => {
            if !Path::new(path.trim()).is_absolute() {
                return Err(ApiError::bad("give the folder's full path"));
            }
            args.extend(words(["folder", "--", path.trim()]));
        }
        Storage::Relay { url, token } => {
            if let Some(t) = given(token) {
                env.push(("DIRECTOR_RELAY_TOKEN", t.to_owned()));
                args.push("--save".into());
            }
            args.extend(words(["relay", "--", url.trim()]));
        }
        Storage::S3 {
            endpoint,
            bucket,
            region,
            path_style,
            access_key,
            secret_key,
        } => {
            match (given(access_key), given(secret_key)) {
                (Some(a), Some(k)) => {
                    env.push(("DIRECTOR_S3_ACCESS_KEY_ID", a.to_owned()));
                    env.push(("DIRECTOR_S3_SECRET_ACCESS_KEY", k.to_owned()));
                    args.push("--save".into());
                }
                (None, None) => {}
                _ => return Err(ApiError::bad("give both the access key and the secret key")),
            }
            args.push("s3".into());
            args.push(format!("--endpoint={}", endpoint.trim()));
            args.push(format!("--bucket={}", bucket.trim()));
            if let Some(r) = given(region) {
                args.push(format!("--region={r}"));
            }
            if *path_style {
                args.push("--path-style".into());
            }
        }
    }
    cloud(&s, &p, args, env).await
}

async fn disconnect(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    cloud(&s, &p, words(["disconnect"]), vec![]).await
}

/// What a push would upload (§72: inspect before uploading).
async fn plan(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    cloud(&s, &p, words(["push", "--dry-run"]), vec![]).await
}

#[derive(Deserialize, Default)]
struct Push {
    message: Option<String>,
    /// Secret-looking files the user chose to upload, by name.
    #[serde(default)]
    allow_secrets: Vec<String>,
    /// Leave the versions since the cloud's on this device.
    #[serde(default)]
    without_history: bool,
}

async fn push(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Push>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let mut args = words(["push"]);
    if let Some(m) = given(&b.message) {
        args.push(format!("--message={m}"));
    }
    args.extend(
        b.allow_secrets
            .iter()
            .map(|f| format!("--allow-secret={f}")),
    );
    if b.without_history {
        args.push("--without-history".into());
    }
    cloud(&s, &p, args, vec![]).await
}

async fn catch_up(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    cloud(&s, &p, words(["catch-up"]), vec![]).await
}

#[derive(Deserialize)]
struct Sync {
    /// Minutes between automatic pushes.
    every_minutes: Option<u32>,
    /// Push each version that verifies. With neither, sync is manual.
    #[serde(default)]
    after_verified: bool,
    /// `done` (when an agent finishes) or `changes` (after significant
    /// changes), instead of the two above.
    mode: Option<String>,
    /// For `changes`: how many files, and how long without a change.
    files: Option<u32>,
    quiet_minutes: Option<u32>,
}

async fn sync(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Sync>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let args = match (b.mode.as_deref(), b.every_minutes, b.after_verified) {
        (Some("done"), None, false) => words(["sync", "done"]),
        (Some("changes"), None, false) => {
            let mut a = words(["sync", "changes"]);
            a.extend(b.files.map(|n| format!("--files={n}")));
            a.extend(b.quiet_minutes.map(|m| format!("--quiet-minutes={m}")));
            a
        }
        (Some(_), _, _) => {
            return Err(ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "sync is manual, an interval, after verified work, done or changes".into(),
            ));
        }
        (None, None, false) => words(["sync", "manual"]),
        (None, None, true) => words(["sync", "verified"]),
        (None, Some(m), false) => words(["sync", "every", &m.to_string()]),
        (None, Some(_), true) => {
            return Err(ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "choose an interval or after verified work, not both".into(),
            ));
        }
    };
    if let Ok(mut m) = s.0.auto.lock() {
        m.remove(&id);
    }
    cloud(&s, &p, args, vec![]).await
}

#[derive(Deserialize)]
struct Handoff {
    /// Push this copy's work before work is queued for remote compute.
    push: bool,
}

async fn handoff(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Handoff>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let when = if b.push { "push" } else { "ask" };
    cloud(&s, &p, words(["handoff", when]), vec![]).await
}

/// A join code. It holds the project key, so it is made only on request.
async fn invite(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    cloud(&s, &p, words(["invite"]), vec![]).await
}

#[derive(Deserialize)]
struct Device {
    device: String,
    relay_admin: Option<String>,
    /// The phone may reach this computer now, not only the cloud version.
    #[serde(default)]
    live: bool,
}

/// The relay's admin token for one command. It is never saved: it can add
/// and remove every device.
fn admin(v: &Option<String>) -> Vec<(&'static str, String)> {
    given(v)
        .map(|t| ("DIRECTOR_RELAY_ADMIN", t.to_owned()))
        .into_iter()
        .collect()
}

/// A pairing link for a phone. It holds the project key and a token.
async fn pair(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Device>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let args = words(["pair"])
        .into_iter()
        .chain(b.live.then(|| "--live".to_owned()))
        .chain(words(["--", b.device.trim()]));
    cloud(&s, &p, args, admin(&b.relay_admin)).await
}

async fn unpair(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Device>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let args = words(["unpair", "--", b.device.trim()]);
    cloud(&s, &p, args, admin(&b.relay_admin)).await
}

async fn jobs(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = project(&s, &id)?;
    cloud(&s, &p, words(["jobs"]), vec![]).await
}

#[derive(Deserialize)]
struct Queue {
    task: String,
    #[serde(default)]
    checks: Vec<String>,
}

async fn queue(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Queue>,
) -> ApiResult {
    let p = project(&s, &id)?;
    if b.task.trim().is_empty() {
        return Err(ApiError::bad("the task is empty"));
    }
    let mut args = words(["queue"]);
    args.push(format!("--task={}", b.task.trim()));
    args.extend(b.checks.iter().map(|c| format!("--check={c}")));
    cloud(&s, &p, args, vec![]).await
}

pub(super) fn on(p: &Project) -> [String; 2] {
    [
        format!("--repo={}", p.repo.display()),
        format!("--state-dir={}", p.state_dir.display()),
    ]
}

async fn runtime(
    State(s): State<AppState>,
    UrlPath((id, host)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let mut args = words(["host", "--json", "status"]);
    args.extend(on(&p));
    args.extend(words(["--", &host]));
    director(&s, args, vec![]).await
}

#[derive(Deserialize)]
struct OnHost {
    /// Lets `undeploy` revoke the machine's relay token.
    relay_admin: Option<String>,
}

async fn on_host(
    State(s): State<AppState>,
    UrlPath((id, host, action)): UrlPath<(String, String, String)>,
    Json(b): Json<OnHost>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let action = match action.as_str() {
        "stop" => "stop",
        "undeploy" => "undeploy",
        _ => return Err(ApiError::missing("no such action")),
    };
    let _one = changing(&s)?;
    let mut args = words(["host", "--json", action]);
    args.extend(on(&p));
    args.extend(words(["--", &host]));
    director(&s, args, admin(&b.relay_admin)).await
}

#[derive(Deserialize)]
struct Deploy {
    relay_admin: Option<String>,
    model: Option<String>,
    base_url: Option<String>,
    binary: Option<String>,
    storage_path: Option<String>,
    /// Names of variables of this device's environment to send there.
    #[serde(default)]
    env: Vec<String>,
    #[serde(default)]
    allowed_checks: Vec<String>,
    max_usd_per_day: Option<f64>,
    max_jobs_per_day: Option<u32>,
    idle_exit_minutes: Option<u64>,
}

async fn deploy(
    State(s): State<AppState>,
    UrlPath((id, host)): UrlPath<(String, String)>,
    Json(b): Json<Deploy>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let _one = changing(&s)?;
    let mut args = words(["host", "--json", "deploy"]);
    args.extend(on(&p));
    for (name, v) in [
        ("model", &b.model),
        ("base-url", &b.base_url),
        ("binary", &b.binary),
        ("storage-path", &b.storage_path),
    ] {
        if let Some(v) = given(v) {
            args.push(format!("--{name}={v}"));
        }
    }
    args.extend(b.env.iter().map(|e| format!("--env={e}")));
    args.extend(
        b.allowed_checks
            .iter()
            .map(|c| format!("--allow-check={c}")),
    );
    if let Some(v) = b.max_usd_per_day {
        args.push(format!("--max-usd-per-day={v}"));
    }
    if let Some(v) = b.max_jobs_per_day {
        args.push(format!("--max-jobs-per-day={v}"));
    }
    if let Some(v) = b.idle_exit_minutes {
        args.push(format!("--idle-exit-minutes={v}"));
    }
    args.extend(words(["--", &host]));
    director(&s, args, admin(&b.relay_admin)).await
}

async fn catalog(State(s): State<AppState>) -> ApiResult {
    director(&s, words(["machine", "--json", "catalog"]), vec![]).await
}

/// Opens a provider's official page in the user's browser. Only pages of
/// the catalogue can be opened, by name: the address never comes from the
/// request.
async fn open_page(State(s): State<AppState>, UrlPath(entry): UrlPath<String>) -> ApiResult {
    let Json(list) = catalog(State(s)).await?;
    let url = list
        .as_array()
        .and_then(|l| l.iter().find(|e| e["id"] == entry.as_str()))
        .and_then(|e| e["url"].as_str())
        .filter(|u| u.starts_with("https://"))
        .ok_or_else(|| ApiError::missing("no such provider"))?
        .to_owned();
    browse(&url)
}

/// Hands a page to the user's browser. `url` is one the parser wrote.
/// Opens a page in the user's browser.
pub fn show_page(url: &str) -> Result<(), String> {
    browse(web_page(url).map_err(|e| e.1)?.as_str())
        .map(drop)
        .map_err(|e| e.1)
}

fn browse(url: &str) -> ApiResult {
    let (program, first): (&str, &[&str]) = if cfg!(windows) {
        // Not `explorer`, which reads options in what it is given.
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else if cfg!(target_os = "macos") {
        ("open", &[])
    } else {
        ("xdg-open", &[])
    };
    tokio::process::Command::new(program)
        .args(first)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| ApiError::internal(format!("opening {url}: {e}")))?;
    Ok(Json(json!({ "opened": url })))
}

#[derive(Deserialize)]
struct Link {
    url: String,
}

/// A link the user pressed in a terminal. It came from whatever program ran
/// there, so only web pages are opened: never a file or another program.
async fn open_link(Json(b): Json<Link>) -> ApiResult {
    browse(web_page(&b.url)?.as_str())
}

fn web_page(url: &str) -> Result<url::Url, ApiError> {
    if url.len() > 4096 {
        return Err(ApiError::bad("that address is too long"));
    }
    url::Url::parse(url)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
        // `https://bank.example@evil.example` reads as another site.
        .filter(|u| u.username().is_empty() && u.password().is_none())
        .ok_or_else(|| ApiError::bad("only web pages can be opened"))
}

async fn hosts(State(s): State<AppState>) -> ApiResult {
    director(&s, words(["host", "--json", "list"]), vec![]).await
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum NewHost {
    Ssh {
        name: String,
        target: String,
        port: Option<u16>,
        #[serde(default)]
        windows: bool,
    },
    Wsl {
        name: String,
        distro: String,
    },
}

async fn add_host(State(s): State<AppState>, Json(b): Json<NewHost>) -> ApiResult {
    let _one = changing(&s)?;
    let mut args = words(["host", "--json", "add"]);
    // A name that could be an option is refused by its own rule: names
    // start with a letter or digit.
    let plain = |n: &str| -> Result<String, ApiError> {
        if n.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            Ok(n.to_owned())
        } else {
            Err(ApiError::bad("names start with a letter or a digit"))
        }
    };
    match &b {
        NewHost::Ssh {
            name,
            target,
            port,
            windows,
        } => {
            args.extend([plain(name.trim())?, "ssh".into()]);
            if let Some(p) = port {
                args.push(format!("--port={p}"));
            }
            if *windows {
                args.push("--windows".into());
            }
            args.extend(words(["--", target.trim()]));
        }
        NewHost::Wsl { name, distro } => {
            args.extend([plain(name.trim())?, "wsl".into()]);
            args.extend(words(["--", distro.trim()]));
        }
    }
    director(&s, args, vec![]).await
}

async fn host_action(
    State(s): State<AppState>,
    UrlPath((host, action)): UrlPath<(String, String)>,
) -> ApiResult {
    let (action, _one) = match action.as_str() {
        "sign-in" => return super::ssh::sign_in(&s, &host).await,
        "sign-out" => return super::ssh::sign_out(&s, &host).await,
        "probe" => ("probe", None),
        "remove" => ("remove", Some(changing(&s)?)),
        _ => return Err(ApiError::missing("no such action")),
    };
    director(&s, words(["host", "--json", action, "--", &host]), vec![]).await
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum ProviderId {
    Hetzner,
    Digitalocean,
}

impl ProviderId {
    /// Its name on the command line and its token's variable.
    fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::Hetzner => ("hetzner", "HCLOUD_TOKEN"),
            Self::Digitalocean => ("digitalocean", "DIGITALOCEAN_TOKEN"),
        }
    }
}

/// This month's costs and where they are heading, over all projects.
async fn costs(State(s): State<AppState>) -> ApiResult {
    director(&s, words(["costs", "--json"]), vec![]).await
}

#[derive(Deserialize)]
struct Price {
    model: String,
    /// In USD per million tokens; without it, the price is forgotten.
    price: Option<PerMillion>,
}

#[derive(Deserialize)]
struct PerMillion {
    input: f64,
    output: f64,
    cached: Option<f64>,
}

/// What a model costs, as the user says.
async fn price(State(s): State<AppState>, Json(b): Json<Price>) -> ApiResult {
    let mut args = words(["providers", "--json", "price"]);
    match b.price {
        None => args.push("--remove".into()),
        Some(p) => {
            args.push(format!("--in={}", p.input));
            args.push(format!("--out={}", p.output));
            args.extend(p.cached.map(|c| format!("--cached={c}")));
        }
    }
    args.extend(words(["--", &b.model]));
    director(&s, args, vec![]).await
}

async fn machines(State(s): State<AppState>) -> ApiResult {
    director(&s, words(["machine", "--json", "list", "--all"]), vec![]).await
}

#[derive(Deserialize)]
struct ProviderToken {
    provider: ProviderId,
    token: String,
}

async fn connect_provider_account(
    State(s): State<AppState>,
    Json(b): Json<ProviderToken>,
) -> ApiResult {
    let token = b.token.trim();
    if token.is_empty() || token.len() > 4096 || token.chars().any(char::is_control) {
        return Err(ApiError::bad("that does not look like an API token"));
    }
    let (name, env) = b.provider.names();
    director(
        &s,
        words(["machine", "--json", "connect", name]),
        vec![(env, token.to_owned())],
    )
    .await
}

#[derive(Deserialize)]
struct SizesQuery {
    provider: ProviderId,
    min_memory_gb: Option<u64>,
    region: Option<String>,
}

async fn sizes(State(s): State<AppState>, Query(q): Query<SizesQuery>) -> ApiResult {
    let mut args = words(["machine", "--json", "sizes", q.provider.names().0]);
    if let Some(m) = q.min_memory_gb {
        args.push(format!("--min-memory-gb={m}"));
    }
    if let Some(r) = given(&q.region) {
        args.push(format!("--region={r}"));
    }
    director(&s, args, vec![]).await
}

#[derive(Deserialize)]
struct NewMachine {
    name: String,
    provider: ProviderId,
    size: String,
    region: String,
    /// The monthly price the user was shown and accepted. The provider is
    /// asked again, and a higher price creates nothing.
    accept_monthly: f64,
    /// Delete it again after this long.
    delete_in_hours: Option<u32>,
}

async fn create_machine(State(s): State<AppState>, Json(b): Json<NewMachine>) -> ApiResult {
    if !b.accept_monthly.is_finite() || b.accept_monthly <= 0.0 {
        return Err(ApiError::bad("accept the monthly price you were shown"));
    }
    let _one = changing(&s)?;
    let mut args = vec![
        "machine".into(),
        "--json".into(),
        "create".into(),
        format!("--provider={}", b.provider.names().0),
        format!("--size={}", b.size),
        format!("--region={}", b.region),
        format!("--accept-monthly={}", b.accept_monthly),
    ];
    if let Some(h) = b.delete_in_hours {
        args.push(format!("--delete-in={h}h"));
    }
    args.extend(["--".into(), b.name.trim().to_owned()]);
    director(&s, args, vec![]).await
}

#[derive(Deserialize)]
struct DeleteMachine {
    /// The machine's name, typed again.
    confirm: String,
}

async fn delete_machine(
    State(s): State<AppState>,
    UrlPath(name): UrlPath<String>,
    Json(b): Json<DeleteMachine>,
) -> ApiResult {
    if b.confirm != name {
        return Err(ApiError::bad(
            "type the machine's name to delete it and its disk",
        ));
    }
    let _one = changing(&s)?;
    director(
        &s,
        words(["machine", "--json", "delete", "--yes", "--", &name]),
        vec![],
    )
    .await
}

#[derive(Deserialize)]
struct Schedule {
    /// Null keeps the machine until the user deletes it.
    delete_at: Option<DateTime<Utc>>,
    /// Also when work there is unfinished or it cannot be checked.
    #[serde(default)]
    anyway: bool,
}

async fn schedule_machine(
    State(s): State<AppState>,
    UrlPath(name): UrlPath<String>,
    Json(b): Json<Schedule>,
) -> ApiResult {
    let _one = changing(&s)?;
    let mut args = words(["machine", "--json", "schedule", "--yes"]);
    match b.delete_at {
        Some(t) => {
            args.push(format!("--at={}", t.to_rfc3339()));
            if b.anyway {
                args.push("--even-with-work".into());
            }
        }
        None => args.push("--off".into()),
    }
    args.extend(["--".into(), name]);
    director(&s, args, vec![]).await
}

/// Deletes machines at the time the user chose, for as long as the server
/// runs; first those whose time came while it did not. What may be deleted
/// is decided by `director machine due`, and why one was kept is on its
/// record, which the app shows.
pub(super) async fn end_machines(s: AppState) {
    let mut tick = tokio::time::interval(TICK);
    loop {
        tick.tick().await;
        let due = std::fs::read(s.0.home.join("machines.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .is_some_and(|v| machine_due(&v, Utc::now()));
        // A machine that is being created or deleted goes first.
        let Some(_one) = due.then(|| changing(&s).ok()).flatten() else {
            continue;
        };
        if let Err(e) = director(&s, words(["machine", "--json", "due"]), vec![]).await {
            eprintln!("{} machines that are due: {}", Utc::now(), e.1);
        }
    }
}

/// Whether the records hold a machine to delete now.
fn machine_due(records: &Value, now: DateTime<Utc>) -> bool {
    let time = |v: &Value| v.as_str().and_then(|t| t.parse::<DateTime<Utc>>().ok());
    records["machines"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|m| {
            m["deleted_at"].is_null()
                && time(&m["ends"]["at"]).is_some_and(|t| t <= now)
                && time(&m["ends"]["note"]["at"])
                    .is_none_or(|t| now - t >= chrono::Duration::minutes(AGAIN_MINUTES))
        })
}

/// Hosts and machines are kept in files one command rewrites at a time.
fn changing(s: &AppState) -> Result<tokio::sync::OwnedMutexGuard<()>, ApiError> {
    s.0.machines.clone().try_lock_owned().map_err(|_| {
        ApiError(
            StatusCode::CONFLICT,
            "another change to your machines is still running".into(),
        )
    })
}

/// Pushes the projects whose owner chose an interval, and the verified
/// versions a run could not send itself, for as long as the server runs. A project with a run in progress waits for it, so half an
/// edit is not published. A push that is refused (secret-looking files, a
/// cloud that moved on) is reported, never forced, and Catch Up, which
/// changes local files, is never automatic.
pub(super) async fn auto_sync(s: AppState) {
    let mut tick = tokio::time::interval(TICK);
    tick.tick().await;
    let started = Utc::now();
    // Agents' terminals that had ended before: they are not pushed again.
    let mut seen: std::collections::HashSet<String> = ended_agents(&s).collect();
    loop {
        tick.tick().await;
        let now = s.0.terminals.list();
        // A server that runs for weeks forgets terminals that are closed.
        seen.retain(|id| now.iter().any(|t| &t.id == id));
        let ended: Vec<(String, String)> = now
            .into_iter()
            .filter(|t| t.kind == "agent" && !t.running && !t.asleep)
            .filter(|t| seen.insert(t.id.clone()))
            .map(|t| (t.owner, t.title))
            .collect();
        for p in projects(&s.0.home) {
            let Some(cfg) = config(&p) else {
                continue;
            };
            if (cfg["sync"] == "verified" || cfg["sync"] == "done")
                && verified(&p).is_some_and(|v| unsent(&v, Utc::now()))
            {
                // The command notes how it went, for `show`.
                let _ = cloud(&s, &p, words(["push", "--verified"]), vec![]).await;
            }
            let id = project_id(&p);
            if cfg["sync"] == "done" {
                // The project as an agent in a terminal left it.
                for (_, title) in ended.iter().filter(|(owner, _)| *owner == id) {
                    let message = format!("--message=After {title}");
                    let r = cloud(&s, &p, words(["push", &message]), vec![]).await;
                    remember(&s, &id, r, "after an agent");
                }
                continue;
            }
            if cfg["sync"] == "changes" {
                if !running(&s, &p) {
                    let r = cloud(&s, &p, words(["push", "--significant"]), vec![]).await;
                    // Not yet is no news.
                    if !matches!(&r, Ok(Json(v)) if v["pushed"] == false) {
                        remember(&s, &id, r, "after significant changes");
                    }
                }
                continue;
            }
            if cfg["sync"] == "verified" {
                continue;
            }
            let Some(every) = cfg["every_minutes"].as_i64() else {
                continue;
            };
            let last = s.0.auto.lock().ok().and_then(|m| m.get(&id).map(|a| a.at));
            let due = due(last.unwrap_or(started), every, Utc::now());
            if !due || running(&s, &p) {
                continue;
            }
            let r = cloud(&s, &p, words(["push", "--message=Automatic push"]), vec![]).await;
            let (ok, message) = match r {
                Ok(Json(v)) if v["up_to_date"] == true => (true, "nothing new".to_owned()),
                Ok(Json(v)) => (true, format!("pushed #{}", v["head_seq"])),
                Err(e) => (false, e.1),
            };
            if let Ok(mut m) = s.0.auto.lock() {
                m.insert(
                    id,
                    AutoPush {
                        at: Utc::now(),
                        ok,
                        message,
                    },
                );
            }
        }
    }
}

fn ended_agents(s: &AppState) -> impl Iterator<Item = String> {
    s.0.terminals
        .list()
        .into_iter()
        .filter(|t| t.kind == "agent" && !t.running && !t.asleep)
        .map(|t| t.id)
}

/// How an automatic push went, for the app to show.
fn remember(s: &AppState, id: &str, r: ApiResult, why: &str) {
    let (ok, message) = match r {
        Ok(Json(v)) if v["up_to_date"] == true => (true, format!("nothing new {why}")),
        Ok(Json(v)) => (true, format!("pushed #{} {why}", v["head_seq"])),
        Err(e) => (false, e.1),
    };
    if let Ok(mut m) = s.0.auto.lock() {
        m.insert(
            id.to_owned(),
            AutoPush {
                at: Utc::now(),
                ok,
                message,
            },
        );
    }
}

fn due(last: DateTime<Utc>, every: i64, now: DateTime<Utc>) -> bool {
    now - last >= chrono::Duration::minutes(every.clamp(MIN_MINUTES, 60 * 24 * 30))
}

fn running(s: &AppState, p: &Project) -> bool {
    let name = p.state_dir.file_name().map(|n| n.to_string_lossy());
    s.0.runs.lock().is_ok_and(|r| {
        r.values()
            .any(|r| r.info.status == "running" && name.as_deref() == Some(r.info.project.as_str()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_pages_are_opened() {
        let ok = web_page("https://example.com/a b?q=\"x\"&y=1,/select").ok();
        let ok = ok.expect("a page").to_string();
        assert!(!ok.contains([' ', '"']), "{ok}");
        for bad in [
            "file:///C:/Windows/System32/calc.exe",
            "C:\\Windows\\System32\\calc.exe",
            "javascript:alert(1)",
            "ms-settings:",
            "--help",
            "https://bank.example@evil.example/",
            "",
        ] {
            assert!(web_page(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_machine_is_due_once_and_then_now_and_again() {
        let t: DateTime<Utc> = "2026-12-16T12:00:00Z".parse().expect("time");
        let due = |m: Value| machine_due(&json!({ "machines": [m] }), t);
        let at = |s: &str| json!({"deleted_at": null, "ends": {"at": s}});
        assert!(!due(json!({"deleted_at": null})));
        assert!(!due(at("2026-12-16T12:00:01Z")) && due(at("2026-12-16T12:00:00Z")));
        let mut m = at("2026-12-16T11:00:00Z");
        m["ends"]["note"] = json!({"at": "2026-12-16T11:51:00Z", "why": "busy"});
        assert!(!due(m.clone()), "it was looked at nine minutes ago");
        m["ends"]["note"]["at"] = json!("2026-12-16T11:50:00Z");
        assert!(due(m.clone()));
        m["deleted_at"] = json!("2026-12-16T11:55:00Z");
        assert!(!due(m));
    }

    #[test]
    fn a_verified_version_is_sent_again_until_it_arrives() {
        let t: DateTime<Utc> = "2026-12-16T12:00:00Z".parse().expect("time");
        let (now, before) = ("2026-12-16T11:55:00Z", "2026-12-16T11:50:00Z");
        let v = |at: &str, tried: Value| json!({"automatic": true, "at": at, "tried": tried});
        assert!(!unsent(&v(now, Value::Null), t), "its run may still push");
        assert!(unsent(&v(before, Value::Null), t));
        assert!(unsent(&v(before, json!({"at": before, "ok": false})), t));
        assert!(!unsent(&v(before, json!({"at": now, "ok": false})), t));
        assert!(!unsent(&v(before, json!({"at": before, "ok": true})), t));
        // It verified while nothing was to be sent unasked.
        let mut m = v(before, Value::Null);
        m["automatic"] = json!(false);
        assert!(!unsent(&m, t));
    }

    #[test]
    fn an_interval_is_never_shorter_than_allowed() {
        let t = Utc::now();
        let after = |m| t + chrono::Duration::minutes(m);
        assert!(!due(t, 15, after(14)) && due(t, 15, after(15)));
        // A hand-edited file cannot make it push all the time.
        assert!(!due(t, 0, after(4)) && due(t, -3, after(5)));
        assert!(!due(t, i64::MAX, after(60)));
    }
}
