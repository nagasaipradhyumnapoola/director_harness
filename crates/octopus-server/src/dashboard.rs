//! Every agent there is, in all projects, on this computer and on the user's
//! machines, by who needs the user (ADR-060).

use std::time::Duration;

use chrono::{DateTime, Utc};
use octopus_core::{notes, worktrees};

use super::{runs::What, *};

/// An agent that printed something this recently is at work.
const FRESH: Duration = Duration::from_secs(10);
/// After this long without a word, nothing is expected of it any more.
const LONG: Duration = Duration::from_secs(30 * 60);
/// How long one that went wrong is shown.
const WRONG: Duration = Duration::from_secs(2 * 60 * 60);

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/agents/now", get(now))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum How {
    NeedsYou,
    Working,
    /// It finished its turn, or its task.
    Done,
    Idle,
}

#[derive(Debug, Serialize)]
struct Card {
    /// `terminal`, `chat`, or what the run is for.
    kind: Value,
    /// The terminal's or the run's.
    id: String,
    project: String,
    project_name: String,
    /// The agent or model.
    name: String,
    /// What it is at, as far as it is known.
    detail: String,
    state: How,
    /// The user's machine it is on; this computer without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    place: Option<String>,
    /// Since when it is so.
    at: DateTime<Utc>,
}

/// How an agent in a terminal does; `None` when it ended long ago.
fn of_terminal(asks: bool, running: bool, wrong: bool, quiet: Duration) -> Option<How> {
    if !running {
        let (state, keep) = if wrong {
            (How::NeedsYou, WRONG)
        } else {
            (How::Done, LONG)
        };
        return (quiet < keep).then_some(state);
    }
    Some(if asks {
        How::NeedsYou
    } else if quiet < FRESH {
        How::Working
    } else if quiet < LONG {
        How::Done
    } else {
        How::Idle
    })
}

fn of_run(i: &RunInfo, since: Duration) -> Option<How> {
    if i.status == "running" {
        return Some(How::Working);
    }
    if i.status == "cancelled" {
        return None;
    }
    let fine = i.exit_code == Some(0)
        || matches!(
            i.end.as_deref(),
            Some("PARTIALLY_VERIFIED" | "COMPLETED_WITH_LIMITATIONS")
        );
    let (state, keep) = if fine {
        (How::Done, LONG)
    } else {
        (How::NeedsYou, WRONG)
    };
    (since < keep).then_some(state)
}

fn ended_with(code: Option<u32>) -> Option<String> {
    code.filter(|c| *c != 0)
        .map(|c| format!("It ended with exit code {c}"))
}

/// What a run is called: a model by its own name, without the account and
/// provider in front.
fn name(i: &RunInfo) -> String {
    match i.what {
        What::Orchestrator => return "Orchestrator".into(),
        What::Rsi => return "RSI".into(),
        _ => {}
    }
    let model = i.model.as_deref().and_then(|m| m.rsplit('/').next());
    let of = i.agent.as_deref().or(model);
    of.unwrap_or("Octopus").to_owned()
}

async fn now(State(s): State<AppState>) -> ApiResult {
    let now = Utc::now();
    let ago = |at: DateTime<Utc>| (now - at).to_std().unwrap_or_default();
    let all: Vec<Project> = runs::families(&s.0.home)
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    let of = |id: &str| all.iter().find(|p| p.id() == id);
    let mut cards = Vec::new();
    for t in s.0.terminals.list() {
        let Some(p) = of(&t.owner).filter(|_| t.kind == "agent") else {
            continue;
        };
        let heard = s.0.terminals.heard(&t.id).unwrap_or(t.started_at);
        let at = t.ended_at.unwrap_or(heard);
        let wrong = t.ended_because.is_some() || t.exit_code != Some(0);
        let state = if t.asleep {
            How::Idle
        } else {
            match of_terminal(t.attention.is_some(), t.running, wrong, ago(at)) {
                Some(state) => state,
                None => continue,
            }
        };
        // Its screen may still move when it is done.
        let state = match (state, t.stage) {
            (How::Working, Some(octopus_terminal::Stage::Done)) => How::Done,
            (s, _) => s,
        };
        let asks = t.attention.as_ref().map(|a| a.text.clone());
        // What it last said of itself.
        let note = || {
            let on = match &t.place {
                Some(n) => notes::On::workspace(&worktrees::root(&s.0.home, &p.repo).ok()?, n)?,
                None => notes::On::Terminal(t.id.clone()),
            };
            let there = notes::read(&s.0.home, &on);
            let there =
                there.or_else(|| notes::read(&s.0.home, &notes::On::Terminal(t.id.clone())));
            there.map(|n| n.brief())
        };
        let detail = asks
            .filter(|a| !a.is_empty())
            .or_else(|| t.ended_because.clone())
            .or_else(|| ended_with(t.exit_code.filter(|_| !t.running && !t.asleep)))
            .or_else(note)
            .or_else(|| t.asleep.then(|| "Asleep".to_owned()))
            .unwrap_or_default();
        let on = t.host.as_ref().map(|h| format!(" on {h}"));
        cards.push(Card {
            kind: json!("terminal"),
            name: match on.as_ref().and_then(|on| t.title.strip_suffix(on)) {
                Some(n) => n.to_owned(),
                None => t.title,
            },
            id: t.id,
            project: t.owner,
            project_name: p.name.clone(),
            detail,
            state,
            host: t.host,
            place: t.place,
            at: t.attention.map_or(at, |a| a.at),
        });
    }
    for (h, detail, needs, busy, at) in chats::cards(&s) {
        let Some(p) = of(&h.about.owner) else {
            continue;
        };
        let state = if needs {
            How::NeedsYou
        } else if busy {
            How::Working
        } else if h.done_at.is_some() && ago(at) < LONG {
            How::Done
        } else {
            How::Idle
        };
        cards.push(Card {
            kind: json!("chat"),
            id: h.about.id,
            project: h.about.owner,
            project_name: p.name.clone(),
            name: h.about.name,
            detail,
            state,
            host: None,
            place: h.about.place,
            at,
        });
    }
    let every: Vec<RunInfo> =
        s.0.runs
            .lock()
            .map_err(ApiError::internal)?
            .values()
            .map(|e| e.info.clone())
            .collect();
    let mut last_rsi: HashMap<String, String> = HashMap::new();
    let mut ones: Vec<_> = every.iter().filter(|i| i.what == What::Rsi).collect();
    ones.sort_by_key(|i| i.started_at);
    for i in ones {
        last_rsi.insert(i.project.clone(), i.id.clone());
    }
    for i in every {
        let Some(p) = of(&i.project) else { continue };
        let at = i.ended_at.unwrap_or(i.started_at);
        let Some(mut state) = of_run(&i, ago(at)) else {
            continue;
        };
        let mut detail = octopus_core::prompt::first_line(&i.task, 200);
        // Its last run stands for the goal; the ones before are over.
        if i.what == What::Rsi
            && let Some(g) = goals::of(&s, &i.project)
        {
            if last_rsi.get(&i.project) != Some(&i.id) {
                continue;
            }
            use octopus_rsi::persist::State as Is;
            state = match g.state {
                Is::Working | Is::Resting => How::Working,
                Is::Asks => How::NeedsYou,
                Is::Paused => How::Idle,
                Is::Finished | Is::Incomplete => state,
            };
            detail = octopus_core::prompt::first_line(&g.why.unwrap_or(g.objective), 200);
        }
        cards.push(Card {
            kind: json!(i.what),
            name: name(&i),
            detail,
            id: i.id,
            project_name: p.name.clone(),
            project: i.project,
            state,
            host: None,
            place: i.place,
            at,
        });
    }
    cards.sort_by(|a, b| a.state.cmp(&b.state).then_with(|| b.at.cmp(&a.at)));
    Ok(Json(json!(cards)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_is_where_it_needs_somebody_to_look() {
        let s = Duration::from_secs;
        let at = |asks, quiet| of_terminal(asks, true, false, s(quiet));
        assert_eq!(at(true, 1), Some(How::NeedsYou));
        assert_eq!(at(false, 1), Some(How::Working));
        assert_eq!(at(false, 60), Some(How::Done));
        assert_eq!(at(false, 3600), Some(How::Idle));
        let ended = |wrong, ago| of_terminal(false, false, wrong, s(ago));
        assert_eq!(ended(false, 60), Some(How::Done));
        assert_eq!(ended(false, 3600), None);
        assert_eq!(ended(true, 3600), Some(How::NeedsYou));
        assert_eq!(ended(true, 9000), None);
    }
}
