//! Chats that settle by themselves (ADR-106): one nobody touched for days,
//! or whose pull request was merged, is closed as the user would close it,
//! and opened again from the same list. Off until the user wants it.
//!
//! Only the conversation is put away. Its workspace stays, with whatever is
//! in it, since that is work.

use std::time::Duration;

use octopus_agents::chat::{Head, Status, seconds};
use octopus_connect::Programs;
use octopus_connect::forge::{Forge, Pull};
use octopus_core::worktrees;

use super::*;

const FILE: &str = "settle.json";
const TICK: Duration = Duration::from_secs(5 * 60);
const DAY: u64 = 24 * 60 * 60;
/// The least and the most days a chat is given.
const DAYS: std::ops::RangeInclusive<u32> = 1..=365;
/// After the last word, whatever else says that it is over.
const PAUSE: u64 = 10 * 60;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/agents/settle", get(when).post(set_when))
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct When {
    /// Days in which nothing happened; never without.
    #[serde(default)]
    after_days: Option<u32>,
    /// Once the pull request of its workspace's branch is merged.
    #[serde(default)]
    merged: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(flatten)]
    when: When,
    /// Chats the user opened again, which a merge no longer closes.
    #[serde(default)]
    stay: Vec<String>,
}

fn file(s: &AppState) -> PathBuf {
    server_dir(&s.0.home).join(FILE)
}

fn read(s: &AppState) -> Kept {
    let b = std::fs::read(file(s)).unwrap_or_default();
    serde_json::from_slice(&b).unwrap_or_default()
}

fn change(s: &AppState, f: impl FnOnce(&mut Kept)) -> std::io::Result<Kept> {
    let _one = s.0.settling.lock().unwrap_or_else(|e| e.into_inner());
    let mut k = read(s);
    f(&mut k);
    let tmp = file(s).with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&k)?)?;
    std::fs::rename(&tmp, file(s))?;
    Ok(k)
}

/// The user opened this one again.
pub(super) fn stays(s: &AppState, chat: &str) {
    if read(s).when == When::default() {
        return;
    }
    let done = change(s, |k| {
        if !k.stay.iter().any(|c| c == chat) {
            k.stay.push(chat.to_owned());
        }
    });
    if let Err(e) = done {
        support::log(&s.0.home, &format!("{FILE}: {e}"));
    }
}

/// Whether nothing is open in it: no question, no message that waits, no
/// trouble the user has not dealt with.
fn at_rest(h: &Head, waiting: usize) -> bool {
    matches!(h.status, Status::Idle | Status::Asleep)
        && h.asks.is_empty()
        && !h.paused
        && h.limited.is_none()
        && waiting == 0
}

fn quiet(h: &Head, days: Option<u32>, now: u64) -> bool {
    days.is_some_and(|d| now.saturating_sub(h.at) >= u64::from(d) * DAY)
}

/// Whether what it did last was before its work was merged.
fn merged(h: &Head, branch: &str, pulls: &[Pull], now: u64) -> bool {
    let Some(done) = h.done_at.filter(|t| now.saturating_sub(*t) >= PAUSE) else {
        return false;
    };
    // The newest of a branch counts: one after it is not over.
    let its = pulls.iter().find(|p| p.head == branch);
    its.filter(|p| p.state == "merged")
        .and_then(|p| p.merged_at)
        .is_some_and(|t| u64::try_from(t.timestamp()).is_ok_and(|t| done <= t))
}

/// Of a project, the workspaces with a pull request that is merged and
/// nothing in them that no commit has.
async fn over(s: &AppState, project: &str, heads: &[Head], now: u64) -> Vec<String> {
    let look = async {
        let p = super::project(s, project).ok()?;
        let programs = Programs::on_path();
        let forge = Forge::of(&programs, &p.repo, None).await.ok()?;
        let pulls = forge.latest().await.ok()?;
        let trees = worktrees::list(&s.0.home, &p.repo).await.ok()?;
        let mut out = Vec::new();
        for h in heads {
            let place = h.about.place.as_deref();
            let its = trees.iter().find(|w| Some(w.name.as_str()) == place);
            let Some(branch) = its.and_then(|w| w.branch.as_deref()) else {
                continue;
            };
            if merged(h, branch, &pulls, now)
                && matches!(
                    worktrees::unsaved(&s.0.home, &p.repo, place.unwrap_or_default()).await,
                    Ok(false)
                )
            {
                out.push(h.about.id.clone());
            }
        }
        Some(out)
    };
    // Offline, or a project no service has: then only time tells.
    look.await.unwrap_or_default()
}

/// Closes those whose time has come.
async fn look(s: &AppState) {
    let k = read(s);
    if k.when == When::default() {
        return;
    }
    let now = seconds();
    let resting = chats::resting(s, at_rest);
    let (mut ids, rest): (Vec<Head>, Vec<Head>) = resting
        .into_iter()
        .partition(|h| quiet(h, k.when.after_days, now));
    if k.when.merged {
        let mut by: std::collections::BTreeMap<String, Vec<Head>> = Default::default();
        for h in rest {
            if h.about.place.is_some() && !k.stay.contains(&h.about.id) {
                by.entry(h.about.owner.clone()).or_default().push(h);
            }
        }
        for (project, heads) in by {
            let done = over(s, &project, &heads, now).await;
            ids.extend(heads.into_iter().filter(|h| done.contains(&h.about.id)));
        }
    }
    for h in ids {
        chats::settle(s, &h, at_rest).await;
    }
    let open: Vec<String> = chats::heads(s).into_iter().map(|h| h.about.id).collect();
    if k.stay.iter().any(|c| !open.contains(c)) {
        let _ = change(s, |k| k.stay.retain(|c| open.contains(c)));
    }
}

pub(super) async fn work(s: AppState) {
    let mut tick = tokio::time::interval(TICK);
    loop {
        tick.tick().await;
        look(&s).await;
    }
}

async fn when(State(s): State<AppState>) -> Json<Value> {
    Json(json!(read(&s).when))
}

async fn set_when(State(s): State<AppState>, Json(b): Json<When>) -> ApiResult {
    if b.after_days.is_some_and(|d| !DAYS.contains(&d)) {
        return Err(ApiError::bad("a chat is given from 1 to 365 days"));
    }
    let k = change(&s, |k| k.when = b).map_err(ApiError::internal)?;
    let to = s.clone();
    tokio::spawn(async move { look(&to).await });
    Ok(Json(json!(k.when)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use octopus_agents::chat::{About, Talk};
    use octopus_agents::settings::Mode;

    fn head(at: u64) -> Head {
        let mut h = Talk::new(About {
            id: "c".into(),
            agent: "claude".into(),
            name: "Claude Code".into(),
            owner: "p".into(),
            place: Some("claude-1".into()),
            folder: PathBuf::from("/x"),
            permissions: Mode::Ask,
            account: None,
            started_at: at,
        })
        .head;
        h.status = Status::Asleep;
        h.at = at;
        h.done_at = Some(at);
        h
    }

    #[test]
    fn only_what_nobody_waits_for_settles() {
        let h = head(0);
        assert!(at_rest(&h, 0));
        assert!(!at_rest(&h, 1), "a message waits");
        for status in [Status::Working, Status::Failed, Status::NeedsSignIn] {
            assert!(!at_rest(&Head { status, ..head(0) }, 0), "{status:?}");
        }
        assert!(!at_rest(
            &Head {
                paused: true,
                ..head(0)
            },
            0
        ));
        assert!(!quiet(&h, None, 400 * DAY));
        assert!(!quiet(&h, Some(7), 7 * DAY - 1));
        assert!(quiet(&h, Some(7), 7 * DAY));
    }

    #[test]
    fn a_merge_ends_what_was_said_before_it() {
        let pull = |state: &str, at: Option<i64>| -> Pull {
            Pull {
                number: 1,
                title: String::new(),
                body: String::new(),
                url: String::new(),
                state: state.into(),
                draft: false,
                head: "octopus/claude-1".into(),
                base: "main".into(),
                author: String::new(),
                review: None,
                mergeable: None,
                auto_merge: false,
                merged_at: at.and_then(|t| chrono::DateTime::from_timestamp(t, 0)),
                checks: Vec::new(),
            }
        };
        let its = "octopus/claude-1";
        let (h, now) = (head(1_000), 100_000);
        let done = pull("merged", Some(2_000));
        assert!(merged(&h, its, std::slice::from_ref(&done), now));
        assert!(!merged(&h, "another", std::slice::from_ref(&done), now));
        assert!(!merged(&head(3_000), its, std::slice::from_ref(&done), now));
        assert!(!merged(&h, its, std::slice::from_ref(&done), 1_100));
        assert!(!merged(&h, its, &[pull("closed", None)], now));
        // There is a newer one that is still open.
        assert!(!merged(&h, its, &[pull("open", None), done], now));
    }
}
