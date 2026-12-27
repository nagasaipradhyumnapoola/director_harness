//! Persistent mode (ADR-104): RSI keeps at one goal by itself for up to 24
//! hours. It runs cycle after cycle, each on the best candidate so far,
//! looks at what came of them in between, rests without a model call when
//! there is something to wait for, and ends with its answer when it sees no
//! more room for improvement.
//!
//! The end of the 24 hours is fixed when the goal gets its turn. What the
//! user says meanwhile steers it and moves nothing; only a word after its
//! answer starts a new turn. A restart keeps the goal and its deadline: the
//! goal is in the archive, and whoever works on it holds it for as long as
//! it is heard of.
//!
//! It may do nothing more than a single cycle may: experiments run in
//! copies, and the project changes only when the user applies a candidate.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use octopus_orchestrator::board::Board;
use octopus_orchestrator::worker::Executor;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use tokio_util::sync::CancellationToken;

use crate::archive::{Archive, id, ts};
use crate::budget::Stop;
use crate::cycle::{self, Mode, Plan};
use crate::evolve::HeldOutRunner;
use crate::strategist::{Next, So, Strategist};
use crate::{RsiError, config};

type Result<T> = std::result::Result<T, RsiError>;

/// How long a turn may work.
pub const WINDOW: chrono::Duration = chrono::Duration::hours(24);
/// The longest goal, in characters.
pub const LONGEST: usize = 4000;
/// Who has not been heard of for this long works on it no more.
const GONE: chrono::Duration = chrono::Duration::seconds(30);
/// It ended without a word this often without finishing a cycle: something
/// is wrong that trying again does not mend.
const LOST: i64 = 5;
/// Cycles in a row with nothing to try, though it wanted to go on.
const DRY: u32 = 3;
/// How long it rests after a failure, one after the other; then it asks.
const AGAIN: [i64; 5] = [2, 5, 15, 30, 60];
/// The longest rest it may choose, in minutes.
const REST: i64 = 240;

pub(crate) const SCHEMA: &str = r"
CREATE TABLE IF NOT EXISTS goals (
    id TEXT PRIMARY KEY,
    objective TEXT NOT NULL,
    started_at TEXT NOT NULL,
    until TEXT NOT NULL,
    state TEXT NOT NULL,
    why TEXT,
    rest_until TEXT,
    ended_at TEXT,
    worked REAL NOT NULL DEFAULT 0,
    rounds INTEGER NOT NULL DEFAULT 0,
    tokens INTEGER NOT NULL DEFAULT 0,
    best TEXT,
    cycle TEXT,
    lost INTEGER NOT NULL DEFAULT 0,
    runner TEXT,
    seen_at TEXT,
    changed_at TEXT
);
CREATE TABLE IF NOT EXISTS said (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    goal TEXT NOT NULL,
    at TEXT NOT NULL,
    who TEXT NOT NULL,
    text TEXT NOT NULL,
    taken INTEGER NOT NULL DEFAULT 0
);
";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Working,
    /// It waits for something, without a model call, and goes on by itself.
    Resting,
    Paused,
    /// It needs a decision of the user.
    Asks,
    /// It gave its answer.
    Finished,
    /// Its time was over first.
    Incomplete,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Resting => "resting",
            Self::Paused => "paused",
            Self::Asks => "asks",
            Self::Finished => "finished",
            Self::Incomplete => "incomplete",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "working" => Self::Working,
            "resting" => Self::Resting,
            "asks" => Self::Asks,
            "finished" => Self::Finished,
            "incomplete" => Self::Incomplete,
            _ => Self::Paused,
        }
    }

    /// Whether somebody has to be at work on it.
    pub fn runs(self) -> bool {
        matches!(self, Self::Working | Self::Resting)
    }

    /// Whether its turn is over.
    pub fn ended(self) -> bool {
        matches!(self, Self::Finished | Self::Incomplete)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Goal {
    pub id: String,
    pub objective: String,
    /// When its turn began.
    pub started_at: DateTime<Utc>,
    /// When its turn ends, whatever happens.
    pub until: DateTime<Utc>,
    pub state: State,
    /// What it waits for, asks or answers.
    pub why: Option<String>,
    pub rest_until: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    /// When it last became what it is.
    pub changed_at: Option<DateTime<Utc>>,
    /// Seconds it was at it in this turn, its rests included.
    pub worked: f64,
    /// Cycles it finished.
    pub rounds: u32,
    pub tokens: u64,
    /// The candidate it builds on.
    pub best: Option<String>,
    #[serde(skip)]
    cycle: Option<String>,
    #[serde(skip)]
    runner: Option<String>,
    #[serde(skip)]
    seen_at: Option<DateTime<Utc>>,
}

impl Goal {
    /// Whether somebody works on it, as far as was heard.
    pub fn held(&self, now: DateTime<Utc>) -> bool {
        self.runner.is_some() && self.seen_at.is_some_and(|t| now - t < GONE)
    }
}

/// A line of what was said while it worked.
#[derive(Debug, Clone, Serialize)]
pub struct Said {
    pub at: DateTime<Utc>,
    /// `user` or `rsi`.
    pub who: String,
    pub text: String,
    /// It has read what the user said.
    pub taken: bool,
}

/// An objective that can be a goal.
fn goal_text(text: &str) -> Result<&str> {
    let t = text.trim();
    if t.is_empty() {
        return Err(RsiError::Config("the objective is empty".into()));
    }
    if t.chars().count() > LONGEST {
        return Err(RsiError::Config(format!(
            "a goal has at most {LONGEST} characters"
        )));
    }
    Ok(t)
}

impl Archive {
    /// The goal of this project, unless it was cleared.
    pub async fn goal(&self) -> Result<Option<Goal>> {
        let r =
            sqlx::query("SELECT * FROM goals WHERE state <> 'cleared' ORDER BY rowid DESC LIMIT 1")
                .fetch_optional(&self.pool)
                .await?;
        let time =
            |r: &sqlx::sqlite::SqliteRow, c: &str| r.get::<Option<String>, _>(c).as_deref().map(ts);
        Ok(r.map(|r| Goal {
            id: r.get("id"),
            objective: r.get("objective"),
            started_at: ts(&r.get::<String, _>("started_at")),
            until: ts(&r.get::<String, _>("until")),
            state: State::parse(&r.get::<String, _>("state")),
            why: r.get("why"),
            rest_until: time(&r, "rest_until"),
            ended_at: time(&r, "ended_at"),
            changed_at: time(&r, "changed_at"),
            worked: r.get("worked"),
            rounds: u32::try_from(r.get::<i64, _>("rounds")).unwrap_or(0),
            tokens: u64::try_from(r.get::<i64, _>("tokens")).unwrap_or(0),
            best: r.get("best"),
            cycle: r.get("cycle"),
            runner: r.get("runner"),
            seen_at: time(&r, "seen_at"),
        }))
    }

    async fn the_goal(&self) -> Result<Goal> {
        self.goal()
            .await?
            .ok_or_else(|| RsiError::Other("there is no goal".into()))
    }

    /// Sets a goal; it is worked on from now for up to [`WINDOW`]. One that
    /// is still open is not replaced; one that ended is.
    pub async fn set_goal(&self, objective: &str) -> Result<Goal> {
        let text = goal_text(objective)?;
        if let Some(g) = self.goal().await?.filter(|g| !g.state.ended()) {
            return Err(RsiError::Other(format!(
                "it already has a goal: {}. Clear it first",
                g.objective
            )));
        }
        let now = Utc::now();
        sqlx::query(
            "INSERT INTO goals (id, objective, started_at, until, state) VALUES (?, ?, ?, ?, 'working')",
        )
        .bind(id("g")?)
        .bind(text)
        .bind(now.to_rfc3339())
        .bind((now + WINDOW).to_rfc3339())
        .execute(&self.pool)
        .await?;
        self.the_goal().await
    }

    /// Changes what it works towards, from its next step on. Its time stays.
    pub async fn edit_goal(&self, objective: &str) -> Result<Goal> {
        let text = goal_text(objective)?;
        let g = self.the_goal().await?;
        sqlx::query("UPDATE goals SET objective = ? WHERE id = ?")
            .bind(text)
            .bind(&g.id)
            .execute(&self.pool)
            .await?;
        self.the_goal().await
    }

    pub async fn pause_goal(&self) -> Result<Goal> {
        let g = self.the_goal().await?;
        if g.state.ended() {
            return Err(RsiError::Other("it has ended already".into()));
        }
        self.goal_is(&g.id, State::Paused, None, None).await?;
        self.the_goal().await
    }

    /// Goes on. Within its time that is the same turn; after its end, or
    /// when its time ran out meanwhile, a new one.
    pub async fn resume_goal(&self) -> Result<Goal> {
        let g = self.the_goal().await?;
        let now = Utc::now();
        if g.state.ended() || now >= g.until {
            sqlx::query("UPDATE goals SET started_at = ?, until = ?, worked = 0 WHERE id = ?")
                .bind(now.to_rfc3339())
                .bind((now + WINDOW).to_rfc3339())
                .bind(&g.id)
                .execute(&self.pool)
                .await?;
        }
        sqlx::query("UPDATE goals SET lost = 0 WHERE id = ?")
            .bind(&g.id)
            .execute(&self.pool)
            .await?;
        self.goal_is(&g.id, State::Working, None, None).await?;
        self.the_goal().await
    }

    /// Forgets the goal. What it found stays in the archive.
    pub async fn clear_goal(&self) -> Result<()> {
        let g = self.the_goal().await?;
        sqlx::query("UPDATE goals SET state = 'cleared' WHERE id = ?")
            .bind(&g.id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Tells it something. It reads that at its next step, also when it
    /// rests, asks or was paused.
    pub async fn tell_goal(&self, text: &str) -> Result<Goal> {
        let text = goal_text(text)?;
        let g = self.the_goal().await?;
        self.say(&g.id, "user", text).await?;
        if g.state == State::Working {
            return Ok(g);
        }
        self.resume_goal().await
    }

    async fn say(&self, goal: &str, who: &str, text: &str) -> Result<()> {
        sqlx::query("INSERT INTO said (goal, at, who, text) VALUES (?, ?, ?, ?)")
            .bind(goal)
            .bind(Utc::now().to_rfc3339())
            .bind(who)
            .bind(text)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// What was said over a goal, the oldest first, the last `limit`.
    pub async fn said(&self, goal: &str, limit: u32) -> Result<Vec<Said>> {
        let rows = sqlx::query("SELECT * FROM said WHERE goal = ? ORDER BY id DESC LIMIT ?")
            .bind(goal)
            .bind(i64::from(limit))
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .iter()
            .rev()
            .map(|r| Said {
                at: ts(&r.get::<String, _>("at")),
                who: r.get("who"),
                text: r.get("text"),
                taken: r.get::<i64, _>("taken") != 0,
            })
            .collect())
    }

    /// What to keep in mind for the next step: what the user said, and what
    /// it made up its own mind to do. The user's lines count as read.
    pub(crate) async fn hear(&self, goal: &str) -> Result<String> {
        let all = self.said(goal, 30).await?;
        sqlx::query("UPDATE said SET taken = 1 WHERE goal = ? AND who = 'user'")
            .bind(goal)
            .execute(&self.pool)
            .await?;
        let line = |s: &Said| match s.who.as_str() {
            "user" => format!("- The user said: {}", s.text),
            _ => format!("- You noted: {}", s.text),
        };
        Ok(all.iter().map(line).collect::<Vec<_>>().join("\n"))
    }

    /// The user said something that was not read yet.
    async fn unheard(&self, goal: &str) -> Result<bool> {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM said WHERE goal = ? AND who = 'user' AND taken = 0",
        )
        .bind(goal)
        .fetch_one(&self.pool)
        .await?;
        Ok(n > 0)
    }

    async fn goal_is(
        &self,
        goal: &str,
        state: State,
        why: Option<&str>,
        rest: Option<DateTime<Utc>>,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE goals SET state = ?, why = ?, rest_until = ?, ended_at = ?, changed_at = ? \
             WHERE id = ? AND state <> 'cleared'",
        )
        .bind(state.as_str())
        .bind(why)
        .bind(rest.map(|t| t.to_rfc3339()))
        .bind(state.ended().then(|| Utc::now().to_rfc3339()))
        .bind(Utc::now().to_rfc3339())
        .bind(goal)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The same, but only while it works or rests: what the user did
    /// meanwhile stands.
    async fn it_is(
        &self,
        goal: &str,
        state: State,
        why: Option<&str>,
        rest: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let now = self.goal().await?;
        if now.is_some_and(|g| g.id == goal && g.state.runs()) {
            self.goal_is(goal, state, why, rest).await?;
        }
        Ok(())
    }

    /// The cycle that works for a goal, to close it if it is cut off.
    pub(crate) async fn works_for(&self, goal: &str, cycle: &str) -> Result<()> {
        sqlx::query("UPDATE goals SET cycle = ? WHERE id = ?")
            .bind(cycle)
            .bind(goal)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Takes a goal to work on it, unless somebody has it. `false` then.
    async fn hold(&self, goal: &Goal, me: &str) -> Result<bool> {
        let now = Utc::now();
        // Whoever had it and did not let go was cut off.
        let r = sqlx::query(
            "UPDATE goals SET lost = lost + (runner IS NOT NULL), runner = ?, seen_at = ? \
             WHERE id = ? AND (runner IS NULL OR seen_at IS NULL OR seen_at < ?)",
        )
        .bind(me)
        .bind(now.to_rfc3339())
        .bind(&goal.id)
        .bind((now - GONE).to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected() == 1)
    }

    /// Says that it is still at work. `false` when the goal is no longer
    /// one to work on, or somebody else has it.
    async fn beat(&self, goal: &str, me: &str, since: Duration) -> Result<bool> {
        let r = sqlx::query(
            "UPDATE goals SET seen_at = ?, worked = worked + ? \
             WHERE id = ? AND runner = ? AND state IN ('working', 'resting')",
        )
        .bind(Utc::now().to_rfc3339())
        .bind(since.as_secs_f64())
        .bind(goal)
        .bind(me)
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected() == 1)
    }

    async fn let_go(&self, goal: &str, me: &str) -> Result<()> {
        sqlx::query("UPDATE goals SET runner = NULL, seen_at = NULL WHERE id = ? AND runner = ?")
            .bind(goal)
            .bind(me)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn spend(&self, goal: &str, tokens: u64) -> Result<()> {
        sqlx::query("UPDATE goals SET tokens = tokens + ? WHERE id = ?")
            .bind(i64::try_from(tokens).unwrap_or(i64::MAX))
            .bind(goal)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn round_done(&self, goal: &str, tokens: u64, best: Option<&str>) -> Result<()> {
        sqlx::query(
            "UPDATE goals SET rounds = rounds + 1, tokens = tokens + ?, best = ?, lost = 0, \
             cycle = NULL WHERE id = ?",
        )
        .bind(i64::try_from(tokens).unwrap_or(i64::MAX))
        .bind(best)
        .bind(goal)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// The goal of the project in `state_dir`, and whether it waits: nobody
/// works on it though somebody should, after a restart or once the user
/// went on with it. One whose time ran out while nobody could work on it
/// ends here.
pub async fn look(state_dir: &Path) -> Result<Option<(Goal, bool)>> {
    if !config::dir(state_dir).join("archive.db").is_file() {
        return Ok(None);
    }
    let a = Archive::open(state_dir).await?;
    let found = async {
        let Some(g) = a.goal().await? else {
            return Ok(None);
        };
        let now = Utc::now();
        if g.state.ended() || g.held(now) {
            return Ok(Some((g, false)));
        }
        if now >= g.until {
            over(&a, &g).await?;
            return Ok(a.goal().await?.map(|g| (g, false)));
        }
        let waits = g.state.runs();
        Ok(Some((g, waits)))
    }
    .await;
    a.close().await;
    found
}

async fn over(a: &Archive, g: &Goal) -> Result<()> {
    let why = "Its 24 hours are over. What it found is kept; tell it to go on for another turn.";
    a.goal_is(&g.id, State::Incomplete, Some(why), None).await
}

/// How often it looks whether something changed.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    pub look: Duration,
    /// What counts as a minute of rest.
    pub minute: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            look: Duration::from_secs(1),
            minute: Duration::from_secs(60),
        }
    }
}

/// Whether a failure says that the plan's limit is reached, and when that
/// ends, in seconds since 1970.
pub type LimitSaid = fn(&str) -> Option<Option<u64>>;

/// All that is needed to work on a goal.
pub struct Keep<'a> {
    pub repo: &'a Path,
    pub state_dir: &'a Path,
    pub strategist: &'a dyn Strategist,
    pub executor: Arc<dyn Executor>,
    pub held_out: Option<Arc<dyn HeldOutRunner>>,
    pub policy_protected: Vec<String>,
    pub deny_commands: Vec<String>,
    pub limited: LimitSaid,
    pub pace: Pace,
    /// The user stopped the program: the goal is paused.
    pub stop: CancellationToken,
}

/// Works on the project's goal until it ends, asks or is paused, and gives
/// it as it is then.
pub async fn keep(k: &Keep<'_>) -> Result<Goal> {
    let a = Archive::open(k.state_dir).await?;
    let done = held(k, &a).await;
    a.close().await;
    done
}

async fn held(k: &Keep<'_>, a: &Archive) -> Result<Goal> {
    let g = a.the_goal().await?;
    let me = id("r")?;
    if !a.hold(&g, &me).await? {
        return Err(RsiError::Other("it is already worked on".into()));
    }
    // Cut off in the middle of a cycle: that one does not go on.
    if let Some(c) = &g.cycle {
        a.interrupted(c).await?;
    }
    let done = work(k, a, &g.id, &me).await;
    a.let_go(&g.id, &me).await?;
    done?;
    a.the_goal().await
}

async fn work(k: &Keep<'_>, a: &Archive, goal: &str, me: &str) -> Result<()> {
    // Ends what is under way when the user pauses, clears or stops it.
    let now = CancellationToken::new();
    let _end = now.clone().drop_guard();
    let (watch, this, who) = (a.clone(), goal.to_owned(), me.to_owned());
    let (stop, look, on) = (k.stop.clone(), k.pace.look, now.clone());
    tokio::spawn(async move {
        let mut last = tokio::time::Instant::now();
        loop {
            tokio::select! {
                () = on.cancelled() => return,
                () = stop.cancelled() => {
                    let _ = watch.it_is(&this, State::Paused, None, None).await;
                    on.cancel();
                    return;
                }
                () = tokio::time::sleep(look) => {}
            }
            // A computer that slept did not work meanwhile.
            let since = last.elapsed().min(look * 5);
            last = tokio::time::Instant::now();
            // An error of the file is no word of the user's.
            if matches!(watch.beat(&this, &who, since).await, Ok(false)) {
                on.cancel();
                return;
            }
        }
    });

    let (mut dry, mut failed) = (0u32, 0usize);
    loop {
        if now.is_cancelled() {
            return Ok(());
        }
        let g = a.the_goal().await?;
        if g.id != goal || !g.state.runs() {
            return Ok(());
        }
        let time = Utc::now();
        if time >= g.until {
            return over(a, &g).await;
        }
        if g.state == State::Resting {
            if g.rest_until.is_some_and(|t| time < t) && !a.unheard(goal).await? {
                tokio::select! {
                    () = now.cancelled() => {}
                    () = tokio::time::sleep(k.pace.look) => {}
                }
                continue;
            }
            a.it_is(goal, State::Working, None, None).await?;
        }
        if g.lost_too_often(a).await? {
            let why =
                "It ended unexpectedly several times. Look at its log, then tell it to go on.";
            return a.it_is(goal, State::Asks, Some(why), None).await;
        }

        let r = round(k, &g, &now).await;
        if now.is_cancelled() && r.is_err() {
            return Ok(());
        }
        let r = match r {
            // What the user set up does not work: trying again does not help.
            Err(RsiError::Config(e)) => return a.it_is(goal, State::Asks, Some(&e), None).await,
            Err(e) => Err(e.to_string()),
            Ok(r) => {
                a.round_done(goal, r.spent.tokens, r.last.as_deref())
                    .await?;
                if now.is_cancelled() {
                    return Ok(());
                }
                match r.trouble.clone() {
                    Some(t) => Err(t),
                    None => Ok(r),
                }
            }
        };
        let r = match r {
            Ok(r) => r,
            Err(why) => {
                if let Some(end) = (k.limited)(&why) {
                    // The plan has a limit: it goes on when that ends.
                    let end = end
                        .and_then(|t| i64::try_from(t).ok())
                        .and_then(|t| DateTime::from_timestamp(t, 0))
                        .unwrap_or(time + chrono::Duration::hours(1));
                    let why = "The usage limit of its plan is reached.";
                    a.it_is(goal, State::Resting, Some(why), Some(end)).await?;
                    continue;
                }
                let Some(minutes) = AGAIN.get(failed) else {
                    return a.it_is(goal, State::Asks, Some(&why), None).await;
                };
                failed += 1;
                let until = time + rest(k.pace, *minutes);
                a.it_is(goal, State::Resting, Some(&why), Some(until))
                    .await?;
                continue;
            }
        };
        failed = 0;
        let g = a.the_goal().await?;
        if r.stop == Stop::Target {
            let what = r.last.as_deref().map_or_else(
                || "The target is reached; the project itself is there.".to_owned(),
                |c| format!("The target is reached with {c}. Apply it when you want it."),
            );
            a.say(goal, "rsi", &what).await?;
            return a.it_is(goal, State::Finished, Some(&what), None).await;
        }
        let used = config::load(k.state_dir)?.and_then(|c| c.budget.max_tokens);
        if used.is_some_and(|most| g.tokens >= most) {
            let why = "The token budget is used. Raise it, or tell it to stop here.";
            return a.it_is(goal, State::Asks, Some(why), None).await;
        }
        if r.stop == Stop::Deadline {
            continue;
        }
        dry = if r.candidates.is_empty() { dry + 1 } else { 0 };
        if dry >= DRY {
            let what = "It finds nothing more to try.";
            a.say(goal, "rsi", what).await?;
            return a.it_is(goal, State::Finished, Some(what), None).await;
        }

        // It looks at what came of it, and makes up its mind.
        let so = So {
            objective: g.objective.clone(),
            rounds: g.rounds,
            tried: a.tried(30).await?,
            lessons: a.lessons(20).await?,
            said: a.hear(goal).await?,
            hours_left: (g.until - Utc::now()).num_minutes() as f64 / 60.0,
            dry,
        };
        let next = tokio::select! {
            () = now.cancelled() => return Ok(()),
            n = k.strategist.next(&so) => n,
        };
        match next {
            // The next cycle meets the same trouble, and says so.
            Err(_) => {}
            Ok((n, u)) => {
                a.spend(goal, u.tokens_in + u.tokens_out).await?;
                match n {
                    Next::GoOn { say } => {
                        if !say.trim().is_empty() {
                            a.say(goal, "rsi", say.trim()).await?;
                        }
                    }
                    Next::Rest { minutes, say } => {
                        a.say(goal, "rsi", say.trim()).await?;
                        let until = Utc::now() + rest(k.pace, i64::from(minutes).clamp(1, REST));
                        a.it_is(goal, State::Resting, Some(say.trim()), Some(until))
                            .await?;
                    }
                    // What the user said while it thought comes first.
                    Next::Ask { say } | Next::Finished { say } if a.unheard(goal).await? => {
                        a.say(goal, "rsi", say.trim()).await?;
                    }
                    Next::Ask { say } => {
                        a.say(goal, "rsi", say.trim()).await?;
                        return a.it_is(goal, State::Asks, Some(say.trim()), None).await;
                    }
                    Next::Finished { say } => {
                        a.say(goal, "rsi", say.trim()).await?;
                        return a.it_is(goal, State::Finished, Some(say.trim()), None).await;
                    }
                }
            }
        }
    }
}

fn rest(pace: Pace, minutes: i64) -> chrono::Duration {
    let long = pace.minute * u32::try_from(minutes).unwrap_or(1);
    chrono::Duration::from_std(long).unwrap_or(chrono::Duration::hours(1))
}

impl Goal {
    async fn lost_too_often(&self, a: &Archive) -> Result<bool> {
        let n: i64 = sqlx::query_scalar("SELECT lost FROM goals WHERE id = ?")
            .bind(&self.id)
            .fetch_one(&a.pool)
            .await?;
        Ok(n >= LOST)
    }
}

/// One cycle for the goal, on what the goal has reached.
async fn round(k: &Keep<'_>, g: &Goal, now: &CancellationToken) -> Result<cycle::Report> {
    let mut cfg = config::load(k.state_dir)?
        .ok_or_else(|| RsiError::Config("RSI is not set up here".into()))?;
    cfg.objective.clone_from(&g.objective);
    let board = Board::open(k.state_dir)
        .await
        .map_err(|e| RsiError::Other(e.to_string()))?;
    let on = board
        .settings()
        .await
        .map_err(|e| RsiError::Other(e.to_string()))?
        .enabled;
    cycle::run(Plan {
        repo: k.repo,
        state_dir: k.state_dir,
        cfg: &cfg,
        strategist: k.strategist,
        executor: k.executor.clone(),
        mode: if on {
            Mode::WithOrchestrator(board)
        } else {
            Mode::Independent
        },
        cancel: now.clone(),
        policy_protected: k.policy_protected.clone(),
        deny_commands: k.deny_commands.clone(),
        held_out: k.held_out.clone(),
        goal: Some(g),
    })
    .await
}
