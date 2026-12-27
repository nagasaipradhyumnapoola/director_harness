//! Agents that sleep while nobody needs them (row O-A11, ADR-069).
//!
//! An agent CLI keeps hundreds of megabytes while it waits. One that
//! finished its turn is ended, its terminal stays, and with the first key
//! it goes on with the same conversation. The same holds when Director
//! itself ends: its agents are there again, asleep, when it is back.
//!
//! Only one that says itself how it does (ADR-068) can sleep: of others it
//! is not known whether they are done, nor what their conversation is.

use std::time::Duration;

use chrono::{DateTime, Utc};
use director_agents::settings::{self, AgentSettings, Mode};
use director_terminal::{Info, Size, Stage};

use super::terminal::{self, Open};
use super::*;

const FILE: &str = "asleep.json";
const TICK: Duration = Duration::from_secs(15);
/// The least and the most minutes an agent is given.
const MINUTES: std::ops::RangeInclusive<u32> = 5..=7 * 24 * 60;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/agents/sleep", get(when).post(set_when))
        .route(
            "/projects/{id}/terminals/{terminal}/sleep",
            post(put_to_sleep),
        )
        .route("/projects/{id}/terminals/{terminal}/wake", post(wake_it))
        .route("/projects/{id}/terminals/{terminal}/restart", post(restart))
}

/// How an agent was started, to start it again. No secret is in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct How {
    pub(super) agent: String,
    pub(super) model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) effort: Option<String>,
    pub(super) permissions: Option<Mode>,
    pub(super) team: bool,
    pub(super) memory_mb: Option<u64>,
    pub(super) folder: PathBuf,
    /// The folder of the account it ran as, with its variable: another one
    /// does not have the conversation.
    pub(super) account: Option<(String, PathBuf)>,
    /// The Linux inside this computer it runs in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) inside: Option<String>,
    /// What the user had chosen for the agent then.
    #[serde(default)]
    pub(super) usual: AgentSettings,
}

impl How {
    /// Whether the user chose something else for the agent since that a new
    /// start would follow. Not its account: the conversation is in the one
    /// it has.
    fn has_news(&self, now: &AgentSettings) -> bool {
        let of = |s: &AgentSettings| {
            let (model, effort) = (s.model.clone(), s.effort.clone());
            (model, effort, s.permissions, s.shared_server)
        };
        of(&self.usual) != of(now)
    }

    /// Takes on what was changed; what was said for this one alone stays.
    fn renew(&mut self, now: &AgentSettings) {
        if self.usual.model != now.model {
            self.model.clone_from(&now.model);
        }
        if self.usual.effort != now.effort {
            self.effort.clone_from(&now.effort);
        }
        if self.usual.permissions != now.permissions {
            self.permissions = now.permissions;
        }
        self.usual = now.clone();
    }
}

/// Those of `all` that would start another way now.
pub(super) fn with_news(s: &AppState, all: &[Info]) -> Vec<String> {
    let Ok(now) = settings::load(&s.0.home) else {
        return Vec::new();
    };
    let l = lock(s);
    let its = all.iter().filter(|t| t.session.is_some());
    its.filter(|t| {
        let how = l.how.get(&t.id);
        how.is_some_and(|h| h.has_news(&now.get(&h.agent).cloned().unwrap_or_default()))
    })
    .map(|t| t.id.clone())
    .collect()
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    /// Minutes an agent may wait before it is put to sleep; never without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after_minutes: Option<u32>,
    #[serde(default)]
    agents: Vec<(Info, How)>,
}

/// The agents that were started here, and what was last written of them.
#[derive(Default)]
pub(super) struct Asleep {
    how: HashMap<String, How>,
    after: Option<u32>,
    written: String,
}

fn lock(s: &AppState) -> std::sync::MutexGuard<'_, Asleep> {
    s.0.asleep
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) fn remember(s: &AppState, id: &str, how: How) {
    lock(s).how.insert(id.to_owned(), how);
}

fn file(s: &AppState) -> PathBuf {
    server_dir(&s.0.home).join(FILE)
}

/// Brings back the agents of the last time, asleep.
pub(super) fn restore(s: &AppState) {
    let Ok(b) = std::fs::read(file(s)) else {
        return;
    };
    let Ok(k) = serde_json::from_slice::<Kept>(&b) else {
        support::log(&s.0.home, "asleep.json cannot be read and is left out");
        return;
    };
    lock(s).after = k.after_minutes;
    for (info, how) in k.agents {
        let there = project(s, &info.owner).is_ok() && how.folder.is_dir();
        if there && info.session.is_some() {
            let id = info.id.clone();
            s.0.terminals.restore(info, how.folder.clone());
            remember(s, &id, how);
        }
    }
}

/// Writes down who could go on, when that changed. Also while they work:
/// a computer can stop without a word.
pub(super) fn keep(s: &AppState) -> std::io::Result<()> {
    let all = s.0.terminals.list();
    let mut l = lock(s);
    l.how.retain(|id, _| all.iter().any(|t| &t.id == id));
    let agents = all
        .into_iter()
        .filter(|t| (t.running || t.asleep) && t.session.is_some() && t.lead.is_none())
        .filter_map(|mut t| {
            let how = l.how.get(&t.id)?.clone();
            // What changes all the time is not worth writing.
            t.stage = None;
            t.attention = None;
            t.holds = false;
            Some((t, how))
        })
        .collect();
    let k = Kept {
        after_minutes: l.after,
        agents,
    };
    let text = serde_json::to_string_pretty(&k)?;
    if text == l.written
        || (l.written.is_empty()
            && k.agents.is_empty()
            && k.after_minutes.is_none()
            && !file(s).exists())
    {
        return Ok(());
    }
    let tmp = file(s).with_extension("tmp");
    std::fs::write(&tmp, &text)?;
    std::fs::rename(&tmp, file(s))?;
    l.written = text;
    Ok(())
}

/// Whether nobody would miss it.
fn may_sleep(t: &Info, team: bool, typed: bool, quiet: Duration, after: Duration) -> bool {
    t.kind == "agent"
        && t.here
        && t.running
        && t.session.is_some()
        && t.stage == Some(Stage::Done)
        && t.attention.is_none()
        && !t.holds
        && !team
        && !typed
        && quiet >= after
}

/// Whether it leads others that are open, or is one of a team.
fn in_team(t: &Info, all: &[Info]) -> bool {
    t.lead.is_some()
        || all
            .iter()
            .any(|x| x.running && x.lead.as_ref() == Some(&t.id))
}

/// Puts agents to sleep that waited long enough, and keeps the list.
pub(super) async fn work(s: AppState) {
    let mut tick = tokio::time::interval(TICK);
    loop {
        tick.tick().await;
        let after = lock(&s).after;
        if let Some(m) = after {
            let after = Duration::from_secs(u64::from(m) * 60);
            let all = s.0.terminals.list();
            let now = Utc::now();
            for t in &all {
                let heard: DateTime<Utc> = s.0.terminals.heard(&t.id).unwrap_or(now);
                let quiet = (now - heard).to_std().unwrap_or_default();
                let typed = s.0.terminals.typed_since(&t.id);
                if may_sleep(t, in_team(t, &all), typed, quiet, after)
                    && lock(&s).how.contains_key(&t.id)
                {
                    let _ = s.0.terminals.sleep(&t.id);
                }
            }
            chats::rest(&s, after).await;
        }
        chats::anew(&s);
        if let Err(e) = keep(&s) {
            support::log(&s.0.home, &format!("asleep.json: {e}"));
        }
    }
}

async fn when(State(s): State<AppState>) -> Json<Value> {
    Json(json!({"after_minutes": lock(&s).after}))
}

#[derive(Deserialize)]
struct When {
    after_minutes: Option<u32>,
}

async fn set_when(State(s): State<AppState>, Json(b): Json<When>) -> ApiResult {
    if b.after_minutes.is_some_and(|m| !MINUTES.contains(&m)) {
        return Err(ApiError::bad("an agent is given from 5 minutes to 7 days"));
    }
    lock(&s).after = b.after_minutes;
    keep(&s).map_err(ApiError::internal)?;
    Ok(Json(json!({"after_minutes": b.after_minutes})))
}

/// Until its program is over.
async fn gone(s: &AppState, id: &str) -> Result<(), ApiError> {
    for _ in 0..100 {
        if !s.0.terminals.info(id)?.running {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(ApiError::bad("its program does not end"))
}

async fn put_to_sleep(
    State(s): State<AppState>,
    UrlPath((id, terminal)): UrlPath<(String, String)>,
) -> ApiResult {
    terminal::owned(&s, &id, &terminal)?;
    let all = s.0.terminals.list();
    let t = s.0.terminals.info(&terminal)?;
    if !lock(&s).how.contains_key(&terminal) {
        return Err(ApiError::bad("only an agent on this computer can sleep"));
    }
    if in_team(&t, &all) {
        return Err(ApiError::bad("it is part of a team that is still open"));
    }
    s.0.terminals.sleep(&terminal)?;
    gone(&s, &terminal).await?;
    keep(&s).map_err(ApiError::internal)?;
    Ok(Json(json!(s.0.terminals.info(&terminal)?)))
}

async fn wake_it(
    State(s): State<AppState>,
    UrlPath((id, terminal)): UrlPath<(String, String)>,
    Json(size): Json<Size>,
) -> ApiResult {
    terminal::owned(&s, &id, &terminal)?;
    Ok(Json(json!(wake(&s, &terminal, size, None).await?)))
}

/// Ends it, unless it ended by itself, and has it go on with what the user
/// chose for the agent since.
async fn restart(
    State(s): State<AppState>,
    UrlPath((id, terminal)): UrlPath<(String, String)>,
    Json(size): Json<Size>,
) -> ApiResult {
    terminal::owned(&s, &id, &terminal)?;
    let t = s.0.terminals.info(&terminal)?;
    let Some(mut how) = how(&s, &terminal) else {
        return Err(ApiError::bad(
            "only an agent on this computer can be started again",
        ));
    };
    if in_team(&t, &s.0.terminals.list()) {
        return Err(ApiError::bad("it is part of a team that is still open"));
    }
    let now = settings::load(&s.0.home).map_err(ApiError::bad)?;
    how.renew(&now.get(&how.agent).cloned().unwrap_or_default());
    s.0.terminals.sleep(&terminal)?;
    gone(&s, &terminal).await?;
    remember(&s, &terminal, how);
    Ok(Json(json!(wake(&s, &terminal, size, None).await?)))
}

/// What an agent is started with to go on as it was, in its folder and with
/// its account.
pub(super) fn go_on(
    s: &AppState,
    p: &Project,
    how: &How,
    session: Option<String>,
    size: Size,
) -> Result<director_terminal::Spec, ApiError> {
    let b = Open::again(how, session, size);
    let mut spec = terminal::with_env(s, p, &b, director_core::secrets::For::Agent)?;
    if let Some(v) = director_agents::settings::account_var(&how.agent) {
        spec.env.retain(|(k, _)| k != v);
    }
    if let Some((k, d)) = &how.account {
        spec.env.push((k.clone(), d.into()));
    }
    spec.cwd = Some(how.folder.clone());
    Ok(spec)
}

/// How the agent in a terminal was started.
pub(super) fn how(s: &AppState, id: &str) -> Option<How> {
    lock(s).how.get(id).cloned()
}

/// Ends an agent that is not at work, and its terminal, and waits for it:
/// something else goes on with its conversation.
pub(super) async fn end(s: &AppState, id: &str) -> Result<(), ApiError> {
    let t = s.0.terminals.info(id)?;
    if in_team(&t, &s.0.terminals.list()) {
        return Err(ApiError::bad("it is part of a team that is still open"));
    }
    if t.running {
        s.0.terminals.sleep(id)?;
        gone(s, id).await?;
    }
    s.0.terminals.close(id)?;
    let _ = keep(s);
    Ok(())
}

/// Has it go on where it was, and gives it `text` to do.
pub(super) async fn wake(
    s: &AppState,
    id: &str,
    size: Size,
    text: Option<&str>,
) -> Result<Info, ApiError> {
    let t = s.0.terminals.info(id)?;
    if t.asleep {
        gone(s, id).await?;
    }
    let how = lock(s).how.get(id).cloned();
    let how = how.ok_or_else(|| ApiError::bad("it is not known how it was started"))?;
    if !how.folder.is_dir() {
        return Err(ApiError::bad(format!(
            "{} is gone, so it cannot go on there",
            how.folder.display()
        )));
    }
    let p = project(s, &t.owner)?;
    let mut spec = go_on(s, &p, &how, t.session.clone(), size)?;
    spec.place = t.place;
    if let Some(text) = text {
        spec.prefill = Some(text.to_owned());
        spec.submit = true;
    }
    let i = s.0.terminals.wake(id, spec)?;
    let _ = keep(s);
    Ok(i)
}

/// Lets go of those that slept in a workspace that is gone.
pub(super) fn forget_in(s: &AppState, project: &str, place: &str) {
    for t in s.0.terminals.list() {
        if t.asleep && t.owner == project && t.place.as_deref() == Some(place) {
            let _ = s.0.terminals.close(&t.id);
        }
    }
    let _ = keep(s);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_start_takes_on_what_was_changed_and_nothing_else() {
        let usual = AgentSettings {
            model: Some("opus".into()),
            ..Default::default()
        };
        let mut h: How = serde_json::from_value(json!({
            "agent": "claude", "model": "haiku", "permissions": null, "team": false,
            "memory_mb": null, "folder": "/x", "account": null}))
        .expect("one of before");
        h.usual = usual.clone();
        assert!(!h.has_news(&usual), "its own model is no news");
        let mut now = usual.clone();
        now.account = Some("work".into());
        assert!(!h.has_news(&now), "its conversation is in the other one");
        now.permissions = Some(Mode::Full);
        now.effort = Some("high".into());
        assert!(h.has_news(&now));
        h.renew(&now);
        assert_eq!(h.model.as_deref(), Some("haiku"));
        assert_eq!(h.permissions, Some(Mode::Full));
        assert_eq!(h.effort.as_deref(), Some("high"));
        assert!(!h.has_news(&now));
    }

    #[test]
    fn only_one_nobody_would_miss_goes_to_sleep() {
        let t: Info = serde_json::from_value(json!({
            "id": "a", "owner": "p", "title": "Claude Code", "kind": "agent",
            "started_at": "2026-01-01T00:00:00Z", "running": true, "exit_code": null,
            "memory_limit": null, "here": true, "session": "s-1", "stage": "done"}))
        .expect("info");
        let (long, after) = (Duration::from_secs(3600), Duration::from_secs(1800));
        assert!(may_sleep(&t, false, false, long, after));
        assert!(!may_sleep(&t, true, false, long, after), "its team works");
        assert!(!may_sleep(&t, false, true, long, after), "a line not sent");
        assert!(!may_sleep(&t, false, false, after / 2, after));
        let no = |change: fn(&mut Info)| {
            let mut t = t.clone();
            change(&mut t);
            assert!(!may_sleep(&t, false, false, long, after), "{t:?}");
        };
        no(|t| t.stage = Some(Stage::Working));
        no(|t| t.stage = None);
        no(|t| t.session = None);
        no(|t| t.holds = true);
        no(|t| t.here = false);
        no(|t| t.running = false);
        no(|t| {
            t.attention = Some(director_terminal::Attention {
                at: Utc::now(),
                text: String::new(),
            });
        });
        let mut mate = t.clone();
        mate.lead = Some("a".into());
        assert!(in_team(&mate, &[]) && in_team(&t, &[mate]) && !in_team(&t, &[]));
    }
}
