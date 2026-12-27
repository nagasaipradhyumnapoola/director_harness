//! Limits of a cycle (spec §49): budgets, stop conditions and diminishing
//! returns. Checked before every experiment, so a cycle never starts work
//! it may not finish within them.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::Budget;

/// What a cycle has used so far.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spent {
    pub started_at: DateTime<Utc>,
    pub iterations: u32,
    /// Generations finished.
    pub generations: u32,
    pub tokens: u64,
    pub cost_usd: f64,
    /// The best gain of each finished generation over its own base.
    pub gains: Vec<f64>,
}

impl Spent {
    pub fn new(now: DateTime<Utc>) -> Self {
        Self {
            started_at: now,
            iterations: 0,
            generations: 0,
            tokens: 0,
            cost_usd: 0.0,
            gains: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
    /// The primary metric reached its target.
    Target,
    Iterations,
    Generations,
    Tokens,
    Time,
    /// The goal's turn is over (persistent mode, ADR-104).
    Deadline,
    /// `patience` generations in a row gained less than `min_gain`.
    DiminishingReturns,
    /// The user stopped it, or turned RSI off.
    Stopped,
}

impl Stop {
    pub fn says(self) -> &'static str {
        match self {
            Self::Target => "the objective's target was reached",
            Self::Iterations => "the experiment budget is used",
            Self::Generations => "the generation budget is used",
            Self::Tokens => "the token budget is used",
            Self::Time => "the time budget is used",
            Self::Deadline => "the goal's 24 hours are over",
            Self::DiminishingReturns => "returns diminished: recent generations gained too little",
            Self::Stopped => "it was stopped",
        }
    }
}

/// Why the cycle must stop now, if it must.
pub fn stop(b: &Budget, s: &Spent, now: DateTime<Utc>, target_reached: bool) -> Option<Stop> {
    if target_reached {
        return Some(Stop::Target);
    }
    if s.iterations >= b.max_iterations {
        return Some(Stop::Iterations);
    }
    if s.generations >= b.max_generations {
        return Some(Stop::Generations);
    }
    if b.max_tokens.is_some_and(|t| s.tokens >= t) {
        return Some(Stop::Tokens);
    }
    let minutes = (now - s.started_at).num_minutes();
    if minutes >= i64::try_from(b.max_minutes).unwrap_or(i64::MAX) {
        return Some(Stop::Time);
    }
    let p = b.patience as usize;
    if p > 0
        && s.gains.len() >= p
        && s.gains[s.gains.len() - p..]
            .iter()
            .all(|g| *g <= b.min_gain)
    {
        return Some(Stop::DiminishingReturns);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cycle_stops_at_its_limits_and_when_returns_diminish() {
        let now = Utc::now();
        let b = Budget {
            max_iterations: 5,
            max_generations: 4,
            max_tokens: Some(1000),
            max_minutes: 60,
            patience: 2,
            min_gain: 0.5,
            ..Budget::default()
        };
        let mut s = Spent::new(now);
        assert_eq!(stop(&b, &s, now, false), None);
        assert_eq!(stop(&b, &s, now, true), Some(Stop::Target));
        s.gains = vec![3.0, 0.2];
        assert_eq!(
            stop(&b, &s, now, false),
            None,
            "one poor generation is not a trend"
        );
        s.gains.push(0.0);
        assert_eq!(stop(&b, &s, now, false), Some(Stop::DiminishingReturns));
        s.gains.clear();
        s.tokens = 1000;
        assert_eq!(stop(&b, &s, now, false), Some(Stop::Tokens));
        s.tokens = 0;
        assert_eq!(
            stop(&b, &s, now + chrono::Duration::minutes(61), false),
            Some(Stop::Time)
        );
        s.iterations = 5;
        assert_eq!(stop(&b, &s, now, false), Some(Stop::Iterations));
    }
}
