//! The owner's Gmail and calendar for bots, over the API (row O-H02,
//! ADR-085): signing in, what a bot is shown, its drafts, and the
//! automations that wait for a mail or an event. The page is told whether
//! Google is connected, and nothing that is in it.

use std::time::Duration;

use chrono::{DateTime, Utc};
use director_connect::accounts::{self, GoogleAt};
use director_connect::google::{self, Event, Google, Mail, PATIENCE};
use director_connect::trouble::Trouble;
use director_core::automations::{self, Automation, Outcome};
use director_core::bots::{Draft, GoogleUse};
use director_core::schedule::Watch;
use tokio::sync::mpsc;

use super::*;

const TICK: Duration = Duration::from_secs(60);
/// Where the sign-in waits beside those to MCP servers, whose names hold no
/// colon.
const SIGNING: &str = "google:";
/// How many mails one run is told of. The next are for the next run.
const TOGETHER: usize = 5;
/// Mail can be found a little after the time it says it came.
const LATE: chrono::Duration = chrono::Duration::minutes(2);

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/google/sign-in", post(begin))
        .route("/google/sign-in/answer", post(answer))
        .route("/google/sign-in/stop", post(stop))
}

/// The page of a sign-in that goes on. Ask before the connections are
/// loaded: one that ends in between would look over with nothing saved.
pub(super) fn going_on(s: &AppState) -> Option<String> {
    let all = s.0.signing.lock().ok()?;
    all.get(SIGNING).map(|x| x.url.clone())
}

/// What the page may know, with what [`going_on`] said before.
pub(super) fn state(s: &AppState, saved: Option<&GoogleAt>, going_on: Option<String>) -> Value {
    json!({
        "connected": google::connected(&s.0.home),
        "client": saved.map(|a| &a.client),
        "drafts": saved.map_or_else(|| google::connected(&s.0.home), |a| a.drafts),
        "url": going_on,
        "why": s.0.google.lock().ok().and_then(|w| w.clone()),
    })
}

#[derive(Deserialize)]
struct SignIn {
    /// The id of the owner's own app at Google.
    client: String,
    #[serde(default)]
    secret: Option<String>,
    #[serde(default)]
    drafts: bool,
}

async fn begin(State(s): State<AppState>, Json(b): Json<SignIn>) -> ApiResult {
    let client = b.client.trim().to_owned();
    if client.is_empty() {
        return Err(ApiError::bad("give the client id of your app at Google"));
    }
    let saved = accounts::load(&s.0.home).map_err(ApiError::internal)?;
    let at = GoogleAt {
        client,
        drafts: b.drafts,
        url: saved.google.and_then(|g| g.url),
    };
    let secret = b.secret.map(|x| x.trim().to_owned());
    let begun = google::begin(&at, secret).await.map_err(ApiError::bad)?;
    mcp::end(&s, SIGNING)?;
    say(&s, None);
    let url = begun.url.clone();
    let (answer, answers) = mpsc::channel(1);
    let to = s.clone();
    // Held until it is in the list, which the task takes it out of.
    let mut all = s.0.signing.lock().map_err(ApiError::internal)?;
    let task = tokio::spawn(async move {
        let done = begun
            .wait(answers)
            .await
            .and_then(|x| google::keep(&to.0.home, to.0.keys.as_ref(), at, &x));
        say(&to, done.err());
        if let Ok(mut l) = to.0.signing.lock() {
            l.remove(SIGNING);
        }
    });
    let one = mcp::Signing {
        url: url.clone(),
        answer,
        task: task.abort_handle(),
    };
    all.insert(SIGNING.into(), one);
    Ok(Json(json!({ "url": url })))
}

fn say(s: &AppState, why: Option<String>) {
    if let Ok(mut w) = s.0.google.lock() {
        *w = why;
    }
}

async fn answer(State(s): State<AppState>, Json(b): Json<mcp::Answer>) -> ApiResult {
    mcp::take_answer(&s, SIGNING, b)
}

async fn stop(State(s): State<AppState>) -> ApiResult {
    mcp::end(&s, SIGNING)?;
    Ok(Json(json!({})))
}

pub(super) async fn forget(s: &AppState) -> Result<(), Trouble> {
    let _ = mcp::end(s, SIGNING);
    say(s, None);
    google::forget(&s.0.home, s.0.keys.as_ref()).await
}

/// `f`, but not for longer than a bot is kept waiting.
async fn soon<T>(f: impl Future<Output = Result<T, Trouble>>) -> Result<T, String> {
    match tokio::time::timeout(PATIENCE, f).await {
        Ok(r) => r.map_err(|t| t.to_string()),
        Err(_) => Err("Google took too long".into()),
    }
}

/// What a bot is shown of it: a title and the text of each.
pub(super) async fn gather(s: &AppState, g: &GoogleUse) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let shown = |r: Result<String, String>| r.unwrap_or_else(|e| format!("(it failed: {e})"));
    if let Some(search) = &g.mail {
        let r = soon(async {
            let mail = open(s)?.mail(search, None, 10).await?;
            Ok(google::mail_text(&mail))
        });
        let what = match search.trim() {
            "" => "gmail inbox".to_owned(),
            q => format!("gmail {q}"),
        };
        out.push((what, shown(r.await)));
    }
    if let Some(days) = g.days {
        let now = Utc::now();
        let r = soon(async {
            let to = now + chrono::Duration::days(i64::from(days));
            Ok(google::events_text(&open(s)?.events(now, to).await?))
        });
        out.push((format!("calendar, next {days} days"), shown(r.await)));
    }
    out
}

fn open(s: &AppState) -> Result<Google<'_>, Trouble> {
    Google::open(&s.0.home, s.0.keys.as_ref())
}

/// Puts what a bot wrote into Gmail, and notes on each where it went.
pub(super) async fn write(s: &AppState, mut all: Vec<Draft>) -> Vec<Draft> {
    for d in &mut all {
        match soon(async { open(s)?.draft(d).await }).await {
            Ok(to) => d.to = to,
            Err(e) => d.why = Some(e),
        }
    }
    all
}

/// What came for an automation: its ids, the words, and the time up to which
/// everything is dealt with.
struct Came {
    ids: Vec<String>,
    text: String,
    until: DateTime<Utc>,
}

/// The oldest of the mails nobody was told of.
fn new_mail(mut all: Vec<Mail>, seen: &[String]) -> Option<Came> {
    all.retain(|m| !seen.contains(&m.id));
    all.sort_by_key(|m| m.at);
    all.truncate(TOGETHER);
    Some(Came {
        until: all.last()?.at,
        ids: all.iter().map(|m| m.id.clone()).collect(),
        text: google::mail_text(&all),
    })
}

/// The events that start until `to` and nobody was told of. One that is
/// moved is told of again.
fn new_events(
    mut all: Vec<Event>,
    seen: &[String],
    now: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Option<Came> {
    let id = |e: &Event| {
        let at = e.start.map(|t| t.timestamp()).unwrap_or_default();
        format!("{}@{at}", e.id)
    };
    all.retain(|e| e.start.is_some_and(|t| t > now - LATE && t <= to) && !seen.contains(&id(e)));
    (!all.is_empty()).then(|| Came {
        until: now,
        ids: all.iter().map(id).collect(),
        text: google::events_text(&all),
    })
}

async fn look(s: &AppState, a: &Automation, w: Watch<'_>) -> Result<Option<Came>, String> {
    let now = Utc::now();
    match w {
        Watch::Mail(search) => {
            let grace = chrono::Duration::minutes(i64::from(a.grace_minutes));
            let from = a.handled.unwrap_or(a.created_at) - LATE;
            let since = from.max(now - grace).max(a.created_at);
            let all = soon(async { open(s)?.mail(search, Some(since), 50).await }).await?;
            Ok(new_mail(all, &a.seen))
        }
        Watch::Event(minutes) => {
            let to = now + chrono::Duration::minutes(i64::from(minutes));
            let all = soon(async { open(s)?.events(now, to).await }).await?;
            Ok(new_events(all, &a.seen, now, to))
        }
    }
}

/// What an automation that waits for Google is shown when its owner runs it
/// at another time: the newest mails, or what comes next.
pub(super) async fn sample(s: &AppState, a: &Automation) -> Result<Option<String>, String> {
    let when = a.when()?;
    let Some(w) = when.watches() else {
        return Ok(None);
    };
    let text = soon(async {
        let g = open(s)?;
        Ok(match w {
            Watch::Mail(search) => google::mail_text(&g.mail(search, None, TOGETHER).await?),
            Watch::Event(_) => {
                let now = Utc::now();
                let day = now + chrono::Duration::days(1);
                google::events_text(&g.events(now, day).await?)
            }
        })
    });
    text.await.map(Some)
}

/// Runs the automations that wait for a mail or an event.
pub(super) async fn work(s: AppState) {
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            () = s.0.watching.notified() => {}
        }
        for p in projects(&s.0.home) {
            let all = automations::load(&p.state_dir).unwrap_or_default();
            for a in all.iter().filter(|a| a.enabled) {
                one(&s, &p, a).await;
            }
        }
    }
}

async fn one(s: &AppState, p: &Project, a: &Automation) {
    let Ok(when) = a.when() else { return };
    let Some(w) = when.watches() else { return };
    // What comes meanwhile waits for the run before it.
    let before = a.last.as_ref().and_then(|o| o.run_id.as_deref());
    if before.is_some_and(|id| run_live(s, id)) {
        return;
    }
    let state = &p.state_dir;
    match look(s, a, w).await {
        Ok(None) => {}
        Ok(Some(c)) => {
            // Before anything runs, so that a server which is stopped half
            // way does not do it twice.
            if automations::notice(state, &a.name, c.ids).is_err() {
                return;
            }
            let o = super::automations::fire_for(s, p, a, Some(c.text), Utc::now()).await;
            let _ = automations::record(state, &a.name, c.until, o.clone());
            super::automations::watch(s, p, a, &o);
        }
        Err(e) => {
            // Said once, and not every minute until it works again.
            let told = |o: &Outcome| o.what == "failed" && o.detail == e;
            if !a.last.as_ref().is_some_and(told) {
                let o = Outcome {
                    at: Utc::now(),
                    what: "failed".into(),
                    detail: e,
                    ..Outcome::default()
                };
                let up_to = a.handled.unwrap_or(a.created_at);
                let _ = automations::record(state, &a.name, up_to, o);
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn at(s: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + s, 0).expect("time")
    }

    #[test]
    fn every_mail_is_told_of_once_and_the_oldest_first() {
        let mail = |n: i64| Mail {
            id: format!("m{n}"),
            at: at(n),
            from: String::new(),
            to: String::new(),
            subject: String::new(),
            text: String::new(),
        };
        // Newest first, as Google lists them.
        let all: Vec<Mail> = (0..8).rev().map(mail).collect();
        let mut seen = vec!["m0".to_owned()];
        let c = new_mail(all.clone(), &seen).expect("some");
        assert_eq!(c.ids, ["m1", "m2", "m3", "m4", "m5"]);
        assert_eq!(c.until, at(5));
        seen.extend(c.ids);
        let c = new_mail(all.clone(), &seen).expect("the rest");
        assert_eq!(c.ids, ["m6", "m7"]);
        seen.extend(c.ids);
        assert!(new_mail(all, &seen).is_none());
    }

    #[test]
    fn an_event_is_told_of_before_it_starts_and_again_when_it_is_moved() {
        let event = |id: &str, start: Option<i64>| Event {
            id: id.into(),
            start: start.map(at),
            from: String::new(),
            to: String::new(),
            title: String::new(),
            place: String::new(),
            about: String::new(),
            with: vec![],
        };
        let look =
            |all: Vec<Event>, seen: &[String]| new_events(all, seen, at(0), at(600)).map(|c| c.ids);
        let all = vec![
            event("day", None),
            event("began", Some(-3600)),
            event("soon", Some(300)),
            event("later", Some(900)),
        ];
        let told = look(all, &[]).expect("one");
        assert_eq!(told, ["soon@1800000300"]);
        assert!(look(vec![event("soon", Some(300))], &told).is_none());
        assert!(look(vec![event("soon", Some(500))], &told).is_some());
    }
}
