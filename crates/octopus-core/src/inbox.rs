//! The inbox (parity rows O-J01, O-J02, ADR-053): what wants the user, what
//! went wrong and what is done, across projects, with what was read.
//!
//! Nothing is written when something happens. The entries are made from the
//! journals, the bots' items and the automations, which already say it all;
//! only what was read, and what stays silent, is kept.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use chrono::{DateTime, Duration, Utc};
use octopus_contracts::TaskState;
use serde::{Deserialize, Serialize};

use crate::home::Project;
use crate::status::TaskRow;
use crate::{automations, bots, prompt};

const READ: &str = "inbox.json";
const SETTINGS: &str = "notifications.json";
/// How far back it goes. What still wants the user stays longer.
const DAYS: i64 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    NeedsYou,
    Problem,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Task,
    Bot,
    Automation,
    Terminal,
    Chat,
    Workspace,
    /// An agent wants to use an app or a phone.
    Computer,
    /// RSI's goal.
    Rsi,
    /// A script or an agent that is in no tile: `octopus notify`.
    Said,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The same for the same event, another one when its state changes.
    pub id: String,
    pub project: String,
    pub project_name: String,
    pub kind: Kind,
    pub source: Source,
    /// The task, the bot's item, the automation or the terminal.
    pub of: String,
    /// The bot it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    pub title: String,
    pub detail: String,
    pub at: DateTime<Utc>,
    pub read: bool,
    /// Its project makes no sound and no notification.
    pub muted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Projects that stay silent, by id.
    #[serde(default)]
    pub muted: Vec<String>,
    #[serde(default = "yes")]
    pub sound: bool,
    #[serde(default = "yes")]
    pub needs_you: bool,
    #[serde(default = "yes")]
    pub problems: bool,
    #[serde(default = "yes")]
    pub done: bool,
}

const fn yes() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            muted: Vec::new(),
            sound: true,
            needs_you: true,
            problems: true,
            done: true,
        }
    }
}

impl Settings {
    /// Whether `e` is to be told, and not only listed.
    pub fn tells(&self, e: &Entry) -> bool {
        !e.muted
            && match e.kind {
                Kind::NeedsYou => self.needs_you,
                Kind::Problem => self.problems,
                Kind::Done => self.done,
            }
    }
}

fn load<T: Default + serde::de::DeserializeOwned>(home: &Path, file: &str) -> Result<T, String> {
    match std::fs::read(home.join(file)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{file}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(format!("{file}: {e}")),
    }
}

fn save(home: &Path, file: &str, v: &impl Serialize) -> Result<(), String> {
    let at = home.join(file);
    let tmp = at.with_extension("json.new");
    let b = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(home)
        .and_then(|()| std::fs::write(&tmp, b))
        .and_then(|()| std::fs::rename(&tmp, &at))
        .map_err(|e| format!("{file}: {e}"))
}

pub fn settings(home: &Path) -> Result<Settings, String> {
    load(home, SETTINGS)
}

pub fn save_settings(home: &Path, s: &Settings) -> Result<(), String> {
    save(home, SETTINGS, s)
}

/// When each entry was read.
type Marks = BTreeMap<String, DateTime<Utc>>;

/// Marks entries as read. `now_there` are those the inbox shows, so that a
/// mark is forgotten only once its entry is gone.
pub fn mark_read(home: &Path, ids: &[String], now_there: &[Entry]) -> Result<(), String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().map_err(|e| e.to_string())?;
    let mut marks: Marks = load(home, READ)?;
    let now = Utc::now();
    let there: HashSet<&str> = now_there.iter().map(|e| e.id.as_str()).collect();
    for id in ids.iter().filter(|i| there.contains(i.as_str())) {
        marks.entry(id.clone()).or_insert(now);
    }
    marks.retain(|id, at| there.contains(id.as_str()) || now - *at < Duration::days(2 * DAYS));
    save(home, READ, &marks)
}

fn of_task(state: &str) -> Option<(Kind, &'static str)> {
    use TaskState as S;
    Some(match serde_json::from_value(state.into()).ok()? {
        S::AwaitingApproval => (Kind::NeedsYou, "Waits for your approval"),
        S::AwaitingAcceptance => (Kind::NeedsYou, "Waits for you to accept it"),
        S::Blocked => (Kind::NeedsYou, "Blocked: it cannot go on without you"),
        S::Failed => (Kind::Problem, "Failed"),
        S::CompletedWithLimitations => (Kind::Problem, "Done, with limitations"),
        S::PartiallyVerified => (Kind::Problem, "Done, but not all of it is proven"),
        S::Verified => (Kind::Done, "Done and verified"),
        _ => return None,
    })
}

/// The entries of `projects`, each with the tasks its journal lists, and
/// `more` that only the caller knows of: what wants the user first, then
/// the newest first.
pub fn collect(
    home: &Path,
    projects: &[(Project, Vec<TaskRow>)],
    more: Vec<Entry>,
    now: DateTime<Utc>,
) -> Result<(Vec<Entry>, Settings), String> {
    let marks: Marks = load(home, READ)?;
    let settings = settings(home)?;
    let mut all = more;
    // A bot's work is a task as well, sometimes of its own workspace: the
    // bot's item says more.
    let mut of_bots: HashSet<String> = HashSet::new();
    for (p, _) in projects {
        let id = p.id();
        for b in bots::list(&p.state_dir) {
            for i in bots::items(&p.state_dir, &b.name) {
                of_bots.extend(i.task_id.clone());
                let (kind, detail) = match i.state {
                    bots::State::NeedsYou => (Kind::NeedsYou, i.answer.as_deref()),
                    bots::State::Failed => (Kind::Problem, i.answer.as_deref()),
                    bots::State::Completed if i.undelivered.is_some() => {
                        (Kind::Problem, i.undelivered.as_deref())
                    }
                    bots::State::Completed => (Kind::Done, i.answer.as_deref()),
                    _ => continue,
                };
                all.push(Entry {
                    id: format!("bot:{id}:{}:{}:{:?}", b.name, i.id, i.state)
                        + if i.undelivered.is_some() { ":lost" } else { "" },
                    project: id.clone(),
                    project_name: p.name.clone(),
                    kind,
                    source: Source::Bot,
                    of: i.id.clone(),
                    bot: Some(b.name.clone()),
                    title: format!("@{}: {}", b.name, prompt::first_line(&i.text, 120)),
                    detail: prompt::first_line(detail.unwrap_or_default(), 200),
                    at: i.updated_at,
                    read: false,
                    muted: false,
                });
            }
        }
        // One whose run started is a task or a bot's item.
        for a in automations::load(&p.state_dir).unwrap_or_default() {
            let went_wrong =
                |o: &&automations::Outcome| matches!(&*o.what, "failed" | "missed" | "refused");
            for o in a
                .history
                .iter()
                .filter(|o| o.run_id.is_none())
                .filter(went_wrong)
            {
                all.push(Entry {
                    id: format!("automation:{id}:{}:{}", a.name, o.at.timestamp_millis()),
                    project: id.clone(),
                    project_name: p.name.clone(),
                    kind: Kind::Problem,
                    source: Source::Automation,
                    of: a.name.clone(),
                    bot: None,
                    title: format!("{}: {}", a.name, o.what),
                    detail: prompt::first_line(&o.detail, 200),
                    at: o.at,
                    read: false,
                    muted: false,
                });
            }
        }
    }
    for (p, tasks) in projects {
        let id = p.id();
        for (task, objective, state, at) in tasks {
            let (Some((kind, detail)), Ok(at)) = (of_task(state), DateTime::parse_from_rfc3339(at))
            else {
                continue;
            };
            if of_bots.contains(task) {
                continue;
            }
            all.push(Entry {
                id: format!("task:{id}:{task}:{state}"),
                project: id.clone(),
                project_name: p.name.clone(),
                kind,
                source: Source::Task,
                of: task.clone(),
                bot: None,
                title: prompt::first_line(objective, 160),
                detail: detail.into(),
                at: at.with_timezone(&Utc),
                read: false,
                muted: false,
            });
        }
    }
    all.retain(|e| e.kind == Kind::NeedsYou || now - e.at < Duration::days(DAYS));
    for e in &mut all {
        e.read = marks.contains_key(&e.id);
        e.muted = settings.muted.contains(&e.project);
    }
    all.sort_by(|a, b| {
        (a.kind != Kind::NeedsYou, b.at, &a.id).cmp(&(b.kind != Kind::NeedsYou, a.at, &b.id))
    });
    Ok((all, settings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::{Asker, Bot, Ended, Request};

    #[test]
    fn it_lists_what_wants_the_user_first_and_remembers_what_was_read() {
        let t = tempfile::tempdir().expect("tmp");
        let now = Utc::now();
        let p = Project {
            name: "app".into(),
            repo: t.path().into(),
            state_dir: t.path().join("projects").join("app-1"),
        };
        std::fs::create_dir_all(&p.state_dir).expect("state");
        let row = |id: &str, state: &str, mins: i64| -> TaskRow {
            let at = (now - Duration::minutes(mins)).to_rfc3339();
            (id.into(), format!("task {id}"), state.into(), at)
        };
        let bot: Bot = serde_json::from_value(
            serde_json::json!({ "name": "scout", "created_at": now, "model": "a@mock/m" }),
        )
        .expect("bot");
        bots::save(&p.state_dir, &bot).expect("save");
        let i = bots::ask(&p.state_dir, &bot, Request::new(Asker::Owner, "look")).expect("ask");
        let mut i2 = i.clone();
        i2.state = bots::State::Active;
        bots::put(&p.state_dir, &i2).expect("put");
        let end = Ended {
            ok: true,
            task_id: Some("of-bot".into()),
            text: "All well.".into(),
            ..Ended::default()
        };
        bots::settle(&p.state_dir, &bot, &i.id, &end, |_, _, _| Ok(())).expect("settle");

        let rows = vec![
            row("done", "VERIFIED", 1),
            row("of-bot", "VERIFIED", 1),
            row("stuck", "BLOCKED", 60 * 24 * 30),
            row("old", "FAILED", 60 * 24 * 30),
            row("busy", "EXECUTING", 1),
        ];
        let look =
            || collect(t.path(), &[(p.clone(), rows.clone())], Vec::new(), now).expect("collect");
        let (all, s) = look();
        let of: Vec<&str> = all.iter().map(|e| e.of.as_str()).collect();
        assert_eq!(of[0], "stuck", "{of:?}");
        assert_eq!(all.len(), 3, "{of:?}");
        assert!(all.iter().all(|e| !e.read && s.tells(e)));
        assert!(all.iter().any(|e| e.detail == "All well."));

        let ids = [all[0].id.clone(), "made up".into()];
        mark_read(t.path(), &ids, &all).expect("read");
        assert!(
            !std::fs::read_to_string(t.path().join(READ))
                .expect("file")
                .contains("made up")
        );
        let mut s = s;
        s.muted.push(p.id());
        save_settings(t.path(), &s).expect("settings");
        let (all, s) = look();
        assert_eq!(all.iter().filter(|e| e.read).count(), 1);
        assert_eq!(all.len(), 3, "a muted project stays in the inbox");
        assert!(all.iter().all(|e| !s.tells(e)));
    }
}
