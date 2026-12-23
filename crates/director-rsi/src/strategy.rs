//! RSI's strategy: notes on how to look for improvements, given to its
//! model with every brief (spec §49, controlled meta-level improvement).
//!
//! The strategist may propose a new strategy; it is only recorded. The user
//! starts a trial (`director rsi strategy trial`), the next cycles use it,
//! and once `strategy_trial_cycles` of them have ended [`settle`] keeps it
//! if its candidates were kept as often and gained as much as the
//! incumbent's over as many cycles, and rolls it back otherwise. A strategy
//! is text for the model: it cannot change an evaluator, a budget or a
//! permission.

use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::RsiError;
use crate::archive::{Archive, Kind};
use crate::config::Config;
use crate::evolve;

const FILE: &str = "strategy.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Strategy {
    /// The candidate that proposed it.
    pub id: String,
    pub text: String,
    pub since: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trial {
    pub strategy: Strategy,
    /// Cycles it runs before it is judged.
    pub cycles: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// The strategy kept; none is the model's own judgement.
    #[serde(default)]
    pub current: Option<Strategy>,
    #[serde(default)]
    pub trial: Option<Trial>,
}

impl State {
    /// The strategy cycles use now: the one on trial, else the kept one.
    pub fn active(&self) -> Option<&Strategy> {
        self.trial
            .as_ref()
            .map(|t| &t.strategy)
            .or(self.current.as_ref())
    }
}

pub fn load(state_dir: &Path) -> Result<State, RsiError> {
    match std::fs::read(crate::config::dir(state_dir).join(FILE)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| RsiError::Config(format!("{FILE}: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(e.into()),
    }
}

pub fn save(state_dir: &Path, s: &State) -> Result<(), RsiError> {
    let d = crate::config::dir(state_dir);
    std::fs::create_dir_all(&d)?;
    let tmp = d.join(format!("{FILE}.tmp"));
    let bytes = serde_json::to_vec_pretty(s).map_err(|e| RsiError::Other(e.to_string()))?;
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, d.join(FILE))?;
    Ok(())
}

/// Starts a trial of a strategy a cycle proposed.
pub async fn start_trial(
    state_dir: &Path,
    cfg: &Config,
    candidate: &str,
) -> Result<Trial, RsiError> {
    let mut s = load(state_dir)?;
    if s.trial.is_some() {
        return Err(RsiError::Other(
            "a strategy is on trial already; `director rsi strategy stop` ends it".into(),
        ));
    }
    let a = Archive::open(state_dir).await?;
    let c = a.candidate(candidate).await?;
    let Some(c) = c.filter(|c| c.kind == Kind::Strategy && c.status == "proposed") else {
        a.close().await;
        return Err(RsiError::Other(format!(
            "{candidate} is not a proposed strategy"
        )));
    };
    let t = Trial {
        strategy: Strategy {
            id: c.id.clone(),
            text: c
                .hypothesis
                .split_once("\n\n")
                .map_or_else(|| c.hypothesis.clone(), |(_, b)| b.to_owned()),
            since: Utc::now(),
        },
        cycles: cfg.strategy_trial_cycles.max(1),
    };
    a.mark(&c.id, "on trial").await?;
    a.close().await;
    s.trial = Some(t.clone());
    save(state_dir, &s)?;
    Ok(t)
}

/// Ends a trial without judging it: the kept strategy stays.
pub async fn stop_trial(state_dir: &Path) -> Result<bool, RsiError> {
    let mut s = load(state_dir)?;
    let Some(t) = s.trial.take() else {
        return Ok(false);
    };
    let a = Archive::open(state_dir).await?;
    a.mark(&t.strategy.id, "proposed").await?;
    a.close().await;
    save(state_dir, &s)?;
    Ok(true)
}

/// After a cycle: judges a trial that has run its cycles against the kept
/// strategy's latest cycles. Returns what was decided, if anything.
pub async fn settle(state_dir: &Path, archive: &Archive) -> Result<Option<String>, RsiError> {
    let mut s = load(state_dir)?;
    let Some(t) = s.trial.clone() else {
        return Ok(None);
    };
    let trial = archive.record(Some(&t.strategy.id), u32::MAX).await?;
    if trial.cycles < t.cycles {
        return Ok(None);
    }
    let kept = s.current.as_ref().map(|c| c.id.clone());
    let incumbent = archive.record(kept.as_deref(), t.cycles).await?;
    let (holds, why) = evolve::strategy_holds(&trial, &incumbent);
    let said = if holds {
        archive.mark(&t.strategy.id, "accepted").await?;
        if let Some(old) = &kept {
            archive.mark(old, "replaced").await?;
        }
        s.current = Some(t.strategy.clone());
        format!("the strategy on trial was kept: {why}")
    } else {
        archive.mark(&t.strategy.id, "rolled back").await?;
        format!("the strategy on trial was rolled back: {why}")
    };
    archive
        .learn(
            Some(&t.strategy.id),
            holds,
            &format!("Strategy trial: {said}"),
        )
        .await?;
    s.trial = None;
    save(state_dir, &s)?;
    Ok(Some(said))
}
