//! Bots on Telegram, Slack, Discord, Lark, Messages, GitHub and Linear, and
//! webhooks that start automations (ADR-052, ADR-098).
//!
//! Director asks the services; none of them can reach this computer. A
//! webhook comes in through this server's own address, or through the
//! project's relay, which this server asks as well.

use std::collections::BTreeMap;
use std::time::Duration;

use axum::body::Bytes;
use axum::http::HeaderMap;
use chrono::{DateTime, Utc};
use director_connect::channels::{self, Cursor, Line, Message, Sent};
use director_connect::{Programs, Trouble};
use director_core::automations::{self, Outcome};
use director_core::bots::{self, Asker, Bot, Channel, Item, Request, Service, State as Stage};
use director_core::hooks::{self, Call, Hook};
use director_core::{bot_kit, prompt};

use super::*;

const TICK: Duration = Duration::from_secs(1);
/// How often the relay is asked for calls.
const HOOK_TICK: Duration = Duration::from_secs(15);
/// A bot that did not listen for this long starts from now: nobody waits
/// for an answer to last week's question.
const STALE_HOURS: i64 = 24;
/// People who asked without being on the list, kept to show the owner.
const KEPT_WANTS: usize = 20;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/bots/{name}/channels", post(connect))
        .route(
            "/projects/{id}/bots/{name}/channels/{service}/remove",
            post(disconnect),
        )
        .route("/projects/{id}/automations/{name}/hook", post(make_hook))
        .route(
            "/projects/{id}/automations/{name}/hook/remove",
            post(remove_hook),
        )
}

/// What needs no token of this server, because every call is signed.
pub(super) fn open_routes() -> Router<AppState> {
    Router::new()
        .route("/hooks/{project}/{name}", post(called))
        .layer(axum::extract::DefaultBodyLimit::max(hooks::MAX_BODY))
}

/// What is kept of a bot's service between runs of the server.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    cursor: Cursor,
    #[serde(default)]
    read_at: Option<DateTime<Utc>>,
    /// Who asked without being allowed to.
    #[serde(default)]
    wants: Vec<Want>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Want {
    who: String,
    name: String,
    at: DateTime<Utc>,
}

#[derive(Debug, Default)]
pub(super) struct Listening {
    busy: bool,
    next: Option<DateTime<Utc>>,
    error: Option<String>,
}

type Place = (String, String, Service);

fn kept_file(p: &Project, bot: &str) -> Result<PathBuf, String> {
    Ok(bots::dir(&p.state_dir, bot)?.join("lines.json"))
}

fn kept(p: &Project, bot: &str) -> BTreeMap<String, Kept> {
    kept_file(p, bot)
        .ok()
        .and_then(|f| std::fs::read(f).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Changes what is kept of one service, with the others as they are.
fn keep(s: &AppState, p: &Project, bot: &str, service: Service, f: impl FnOnce(&mut Kept)) {
    let Ok(_one) = s.0.lines_file.lock() else {
        return;
    };
    let Ok(file) = kept_file(p, bot).map(|f| (f.with_extension("json.new"), f)) else {
        return;
    };
    // A bot that was removed meanwhile does not get its folder back.
    if !file.1.parent().is_some_and(Path::is_dir) {
        return;
    }
    let mut all = kept(p, bot);
    f(all.entry(service.as_str().to_owned()).or_default());
    if let Ok(b) = serde_json::to_vec_pretty(&all) {
        let _ = std::fs::write(&file.0, b).and_then(|()| std::fs::rename(&file.0, &file.1));
    }
}

/// Each service of a bot, how it goes there, and who would like to ask.
pub(super) fn lines(s: &AppState, p: &Project, b: &Bot) -> Value {
    let kept = kept(p, &b.name);
    let now = s.0.lines.lock().ok();
    let all: Vec<Value> = b
        .channels
        .iter()
        .map(|c| {
            let k = kept.get(c.service.as_str());
            let at = (p.id(), b.name.clone(), c.service);
            let wants: Vec<&Want> = k
                .into_iter()
                .flat_map(|k| &k.wants)
                .filter(|w| !b.who_can_ask.contains(&w.who))
                .collect();
            json!({
                "service": c.service, "chats": c.chats, "url": c.url,
                "read_at": k.and_then(|k| k.read_at),
                "error": now.as_ref().and_then(|n| n.get(&at)?.error.clone()),
                "wants": wants,
            })
        })
        .collect();
    json!(all)
}

fn trouble(t: &Trouble) -> ApiError {
    ApiError::bad(t.to_string())
}

fn bot(p: &Project, name: &str) -> Result<Bot, ApiError> {
    bots::load(&p.state_dir, name).map_err(ApiError::missing)
}

#[derive(Deserialize)]
struct Connect {
    #[serde(flatten)]
    channel: Channel,
    /// Kept in the keychain, never in a file, and never sent back.
    #[serde(default)]
    key: Option<String>,
}

/// Connects a bot to a service, once the service took its key.
async fn connect(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
    Json(c): Json<Connect>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let mut b = bot(&p, &name)?;
    let service = c.channel.service;
    b.channels.retain(|x| x.service != service);
    b.channels.push(c.channel.clone());
    b.check().map_err(ApiError::bad)?;
    let new_key = c.key.as_deref().map(str::trim).filter(|k| !k.is_empty());
    let programs = Programs::on_path();
    let keys = s.0.keys.as_ref();
    let line = Line::open(
        &s.0.home,
        keys,
        &programs,
        &p.id(),
        &p.repo,
        &name,
        &c.channel,
        new_key,
    )
    .map_err(|t| trouble(&t))?;
    let (_, called) = line.hello().await.map_err(|t| trouble(&t))?;
    if let Some(k) = new_key.filter(|_| service.own_key()) {
        keys.set(&channels::entry(&p.id(), &name, service), k)
            .map_err(ApiError::internal)?;
    }
    bots::save(&p.state_dir, &b).map_err(ApiError::bad)?;
    // Another account or another chat: start from now.
    keep(&s, &p, &name, service, |k| *k = Kept::default());
    if let Ok(mut l) = s.0.lines.lock() {
        l.remove(&(p.id(), name, service));
    }
    Ok(Json(json!({ "service": service, "called": called })))
}

async fn disconnect(
    State(s): State<AppState>,
    UrlPath((id, name, service)): UrlPath<(String, String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let mut b = bot(&p, &name)?;
    let service = Service::parse(&service).ok_or_else(|| ApiError::missing("no such service"))?;
    b.channels.retain(|c| c.service != service);
    bots::save(&p.state_dir, &b).map_err(ApiError::bad)?;
    forget_key(&s, &p, &name, service)?;
    Ok(Json(json!({ "removed": service })))
}

fn forget_key(s: &AppState, p: &Project, bot: &str, service: Service) -> Result<(), ApiError> {
    if service.own_key() {
        s.0.keys
            .delete(&channels::entry(&p.id(), bot, service))
            .map_err(ApiError::internal)?;
    }
    Ok(())
}

/// The keys of a bot that is removed go with it.
pub(super) fn forget_keys(s: &AppState, p: &Project, b: &Bot) -> Result<(), ApiError> {
    for c in &b.channels {
        forget_key(s, p, &b.name, c.service)?;
    }
    Ok(())
}

/// Listens on every service of every bot until the server stops.
pub(super) async fn listen(s: AppState) {
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let now = Utc::now();
        for p in projects(&s.0.home) {
            for b in bots::list(&p.state_dir) {
                for c in b.channels.iter().filter(|_| b.enabled) {
                    let at = (p.id(), b.name.clone(), c.service);
                    let due = s.0.lines.lock().is_ok_and(|mut l| {
                        let l = l.entry(at.clone()).or_default();
                        let due = !l.busy && l.next.is_none_or(|n| n <= now);
                        l.busy |= due;
                        due
                    });
                    if due {
                        tokio::spawn(look(s.clone(), p.clone(), b.clone(), c.clone(), at));
                    }
                }
            }
        }
    }
}

async fn look(s: AppState, p: Project, b: Bot, c: Channel, at: Place) {
    let r = heard(&s, &p, &b, &c).await;
    if let Ok(mut all) = s.0.lines.lock()
        && let Some(l) = all.get_mut(&at)
    {
        l.busy = false;
        l.next = Some(match &r {
            Ok(()) => Utc::now() + channels::pause(c.service),
            Err(t) => channels::try_again(t),
        });
        l.error = r.err().map(|t| t.to_string());
    }
}

/// Reads what is new, and asks the bot what those on its list want.
async fn heard(s: &AppState, p: &Project, b: &Bot, c: &Channel) -> Result<(), Trouble> {
    let programs = Programs::on_path();
    let keys = s.0.keys.as_ref();
    let mut line = Line::open(
        &s.0.home,
        keys,
        &programs,
        &p.id(),
        &p.repo,
        &b.name,
        c,
        None,
    )?;
    line.people = &b.who_can_ask;
    let mut k = kept(p, &b.name)
        .remove(c.service.as_str())
        .unwrap_or_default();
    let stale = k
        .read_at
        .is_none_or(|t| Utc::now() - t > chrono::Duration::hours(STALE_HOURS));
    if stale {
        k.cursor.read.clear();
    }
    let said = line.read(&mut k.cursor).await?;
    let mut wants = Vec::new();
    for m in said {
        let Message {
            who,
            name,
            text,
            reply_to,
            answers,
            roles,
        } = m;
        let mut r = Request::new(Asker::Person(who.clone()), text);
        r.reply_to = Some(reply_to);
        r.answers = answers;
        r.roles = roles;
        // The list may have changed since this look began.
        let Ok(now) = bots::load(&p.state_dir, &b.name) else {
            return Ok(());
        };
        if let Err(bots::Refused::NotAllowed(_)) = bots::ask(&p.state_dir, &now, r) {
            // Nothing is answered: a stranger does not learn who is here.
            wants.push(Want {
                who,
                name: prompt::first_line(&name, 60),
                at: Utc::now(),
            });
        }
    }
    keep(s, p, &b.name, c.service, |x| {
        x.cursor = k.cursor;
        x.read_at = Some(Utc::now());
        for w in wants {
            x.wants.retain(|o| o.who != w.who);
            x.wants.push(w);
        }
        let over = x.wants.len().saturating_sub(KEPT_WANTS);
        x.wants.drain(..over);
    });
    Ok(())
}

/// Tells who asked on a service what came of it. Why something failed is
/// for the owner alone.
pub(super) async fn answer(s: &AppState, p: &Project, b: &Bot, i: &Item) {
    let Some(to) = &i.reply_to else {
        return;
    };
    let text = match i.state {
        Stage::Completed => bot_kit::without_secrets(i.answer.as_deref().unwrap_or("Done.")),
        Stage::NeedsYou => "This needs a yes from my owner, who sees it in Director.".to_owned(),
        Stage::Failed => "This did not work out. My owner can see why.".to_owned(),
        Stage::Pending | Stage::Active | Stage::Cancelled => return,
    };
    let mut why = "it is not connected any more".to_owned();
    if let Some(c) = b.channels.iter().find(|c| c.service == to.service) {
        for pause in [2, 10, 60] {
            match say(s, p, b, c, i, &text).await {
                Ok(sent) => {
                    let _ = bots::change(&p.state_dir, &b.name, &i.id, |i| {
                        i.sent.extend(sent.ids);
                        i.undelivered = sent
                            .missing
                            .map(|t| prompt::first_line(&format!("a file of it: {t}"), 300));
                        Ok(())
                    });
                    return;
                }
                Err(t) => why = t.to_string(),
            }
            tokio::time::sleep(Duration::from_secs(pause)).await;
        }
    }
    let _ = bots::change(&p.state_dir, &b.name, &i.id, |i| {
        i.undelivered = Some(prompt::first_line(&why, 300));
        Ok(())
    });
}

async fn say(
    s: &AppState,
    p: &Project,
    b: &Bot,
    c: &Channel,
    i: &Item,
    text: &str,
) -> Result<Sent, Trouble> {
    let Some(to) = &i.reply_to else {
        return Ok(Sent::default());
    };
    let files: Vec<PathBuf> = (0..i.files.len())
        .filter(|_| i.state == Stage::Completed)
        .filter_map(|n| bots::attached(&p.state_dir, i, n).ok())
        .collect();
    let programs = Programs::on_path();
    let keys = s.0.keys.as_ref();
    Line::open(
        &s.0.home,
        keys,
        &programs,
        &p.id(),
        &p.repo,
        &b.name,
        c,
        None,
    )?
    .send(to, text, &files)
    .await
}

/// Makes the secret and the addresses of an automation's webhook. The
/// secret is shown this once.
async fn make_hook(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let gone = || ApiError::missing(format!("no automation `{name}`"));
    let a = automations::load(&p.state_dir)
        .map_err(ApiError::internal)?
        .into_iter()
        .find(|a| a.name == name)
        .ok_or_else(gone)?;
    if !a.when().is_ok_and(|w| w.is_webhook()) {
        return Err(ApiError::bad(
            "only an automation whose schedule is `webhook` is called",
        ));
    }
    let hook_id = match &a.hook {
        Some(h) => h.id.clone(),
        None => hooks::new_id().map_err(ApiError::internal)?,
    };
    let secret = hooks::new_secret().map_err(ApiError::internal)?;
    // Without a relay it can still be called on this computer.
    let (url, no_relay) = match at_relay(&s, &p, "--add", &hook_id).await {
        Ok(v) => (v["url"].as_str().map(str::to_owned), None),
        Err(e) => (None, Some(e.1)),
    };
    s.0.keys
        .set(&hooks::entry(&p.id(), &name), &secret)
        .map_err(ApiError::internal)?;
    let hook = Hook {
        id: hook_id,
        url: url.clone(),
    };
    automations::change(&p.state_dir, |all| {
        let a = all.iter_mut().find(|a| a.name == name)?;
        a.hook = Some(hook);
        Some(())
    })
    .map_err(ApiError::internal)?
    .ok_or_else(gone)?;
    let port = s.0.hosts.first().cloned().unwrap_or_default();
    Ok(Json(json!({
        "secret": secret, "url": url, "no_relay": no_relay,
        "local": format!("http://{port}/api/v1/hooks/{}/{name}", p.id()),
    })))
}

async fn remove_hook(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let mut all = automations::load(&p.state_dir).map_err(ApiError::internal)?;
    if let Some(a) = all.iter_mut().find(|a| a.name == name) {
        forget_hook(&s, &p, a).await?;
        automations::change(&p.state_dir, |all| {
            all.iter_mut()
                .filter(|a| a.name == name)
                .for_each(|a| a.hook = None);
        })
        .map_err(ApiError::internal)?;
    }
    Ok(Json(json!({ "removed": name })))
}

pub(super) async fn forget_hook(
    s: &AppState,
    p: &Project,
    a: &mut automations::Automation,
) -> Result<(), ApiError> {
    let Some(h) = a.hook.take() else {
        return Ok(());
    };
    s.0.keys
        .delete(&hooks::entry(&p.id(), &a.name))
        .map_err(ApiError::internal)?;
    if h.url.is_some() {
        // Without its secret nothing it queues is taken; that it stays
        // there when the relay is away does no harm.
        let _ = at_relay(s, p, "--remove", &h.id).await;
    }
    Ok(())
}

async fn at_relay(s: &AppState, p: &Project, what: &str, id: &str) -> Result<Value, ApiError> {
    let args = [
        "cloud".to_owned(),
        "hook".to_owned(),
        format!("{what}={id}"),
        "--json".to_owned(),
        format!("--repo={}", p.repo.display()),
    ];
    cloud::director(s, args.to_vec(), Vec::new())
        .await
        .map(|j| j.0)
}

/// A call that came in here.
async fn called(
    State(s): State<AppState>,
    UrlPath((id, name)): UrlPath<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult {
    // The same answer whatever is wrong: which projects and automations
    // there are is nobody's business.
    let no = || ApiError(StatusCode::UNAUTHORIZED, "not a call Director takes".into());
    let p = project(&s, &id).map_err(|_| no())?;
    let call = Call {
        headers: hooks::HEADERS
            .iter()
            .filter_map(|h| Some(((*h).to_owned(), headers.get(*h)?.to_str().ok()?.to_owned())))
            .collect(),
        body: String::from_utf8(body.to_vec()).map_err(|_| no())?,
    };
    match take(&s, &p, |a| a.name == name, &call).await {
        Ok(o) => Ok(Json(json!({ "ok": true, "what": o }))),
        Err(_) => Err(no()),
    }
}

/// Checks a call and runs its automation.
async fn take(
    s: &AppState,
    p: &Project,
    which: impl Fn(&automations::Automation) -> bool,
    call: &Call,
) -> Result<&'static str, String> {
    let a = automations::load(&p.state_dir)?
        .into_iter()
        .find(which)
        .filter(|a| a.hook.is_some())
        .ok_or("no such webhook")?;
    let var = hooks::variable(&a.name);
    let secret = match std::env::var(&var).ok().filter(|v| !v.trim().is_empty()) {
        Some(v) => v.trim().to_owned(),
        None => {
            s.0.keys
                .get(&hooks::entry(&p.id(), &a.name))?
                .ok_or("its secret is gone")?
        }
    };
    let now = Utc::now();
    let signed = hooks::check(&secret, call, now)?;
    if signed.ping {
        return Ok("pong");
    }
    if !a.enabled {
        return Ok("paused");
    }
    // One check at a time: the same call twice at once is still one.
    let first = {
        let _one = s.0.lines_file.lock().map_err(|e| e.to_string())?;
        hooks::first_time(&p.state_dir, &format!("{} {}", a.name, signed.key), now)?
    };
    if !first {
        return Ok("seen before");
    }
    let data = format!(
        "event: {}\n{}",
        signed.event.as_deref().unwrap_or("call"),
        call.body
    );
    let (s, p) = (s.clone(), p.clone());
    // The caller does not wait for a precheck.
    tokio::spawn(async move {
        let o = super::automations::fire_for(&s, &p, &a, Some(data), now).await;
        let _ = automations::record(&p.state_dir, &a.name, now, o.clone());
        super::automations::watch(&s, &p, &a, &o);
    });
    Ok("started")
}

#[derive(Deserialize)]
struct Queued {
    /// Where it is at the relay.
    at: String,
    hook: String,
    call: Call,
}

/// Fetches the calls that came in at each project's relay.
pub(super) async fn fetch_calls(s: AppState) {
    let mut tick = tokio::time::interval(HOOK_TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Taken, and to be removed there with the next look.
    let mut done: HashMap<String, Vec<String>> = HashMap::new();
    loop {
        tick.tick().await;
        for p in projects(&s.0.home) {
            let waits = automations::load(&p.state_dir).is_ok_and(|all| {
                all.iter()
                    .any(|a| a.hook.as_ref().is_some_and(|h| h.url.is_some()))
            });
            let before = done.remove(&p.id()).unwrap_or_default();
            if !waits && before.is_empty() {
                continue;
            }
            let mut args = vec![
                "cloud".to_owned(),
                "hook-calls".to_owned(),
                "--json".to_owned(),
                format!("--repo={}", p.repo.display()),
            ];
            args.extend(before.iter().map(|k| format!("--done={k}")));
            let Ok(Json(v)) = cloud::director(&s, args, Vec::new()).await else {
                done.insert(p.id(), before);
                continue;
            };
            let calls: Vec<Queued> = serde_json::from_value(v["calls"].clone()).unwrap_or_default();
            for q in calls {
                let here =
                    |a: &automations::Automation| a.hook.as_ref().is_some_and(|h| h.id == q.hook);
                if let Err(e) = take(&s, &p, here, &q.call).await {
                    refused_call(&p, &q.hook, &e);
                }
                done.entry(p.id()).or_default().push(q.at);
            }
        }
    }
}

/// A call that is not right shows on its automation: a secret mistyped at
/// the service would otherwise look like silence.
fn refused_call(p: &Project, hook: &str, why: &str) {
    let Ok(all) = automations::load(&p.state_dir) else {
        return;
    };
    if let Some(a) = all
        .iter()
        .find(|a| a.hook.as_ref().is_some_and(|h| h.id == hook))
    {
        let o = Outcome {
            at: Utc::now(),
            what: "refused".into(),
            detail: format!("a call was refused: {why}"),
            ..Outcome::default()
        };
        let _ = automations::record(&p.state_dir, &a.name, Utc::now(), o);
    }
}
