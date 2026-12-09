//! Budget governor (contract rule 5: a child budget is carved from its parent).

use std::time::Instant;

use director_contracts::{BudgetLimits, Usage};
use serde::Serialize;

/// The first limit that was hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Exhausted {
    ModelCalls,
    Tokens,
    Cost,
    WallTime,
}

#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error("child budget exceeds what the parent has left")]
pub struct CarveError;

#[derive(Debug)]
pub struct BudgetGovernor {
    limits: BudgetLimits,
    used: Usage,
    /// Amounts already handed to child budgets.
    reserved: BudgetLimits,
    /// Kept back for verification while the agent works (spec §18): the
    /// agent runs out first, and the checks and evaluator still have room.
    hold: BudgetLimits,
    started: Instant,
}

impl BudgetGovernor {
    pub fn new(limits: BudgetLimits) -> Self {
        Self {
            limits,
            used: Usage::default(),
            reserved: BudgetLimits::default(),
            hold: BudgetLimits::default(),
            started: Instant::now(),
        }
    }

    pub const fn limits(&self) -> BudgetLimits {
        self.limits
    }

    pub fn record(&mut self, delta: &Usage) {
        self.used.add(delta);
    }

    /// Usage so far, with wall time filled in.
    pub fn used(&self) -> Usage {
        let mut u = self.used;
        u.wall_ms = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        u
    }

    pub fn exhausted(&self) -> Option<Exhausted> {
        let r = self.remaining();
        if r.max_model_calls == Some(0) {
            return Some(Exhausted::ModelCalls);
        }
        if r.max_tokens == Some(0) {
            return Some(Exhausted::Tokens);
        }
        if matches!(r.max_cost_usd, Some(c) if c <= 0.0) {
            return Some(Exhausted::Cost);
        }
        if r.max_wall_ms == Some(0) {
            return Some(Exhausted::WallTime);
        }
        None
    }

    /// Keeps `hold` back from [`Self::remaining`] until released. Each limit
    /// is capped at a quarter of the run's limit, so the hold can shorten
    /// the work but never starve it.
    pub fn hold_for_verification(&mut self, hold: BudgetLimits) {
        let quarter = |l: Option<u64>, h: Option<u64>| match (l, h) {
            (Some(l), Some(h)) => Some(h.min(l / 4)),
            _ => None,
        };
        self.hold = BudgetLimits {
            max_model_calls: quarter(
                self.limits.max_model_calls.map(u64::from),
                hold.max_model_calls.map(u64::from),
            )
            .map(|v| u32::try_from(v).unwrap_or(u32::MAX)),
            max_tokens: quarter(self.limits.max_tokens, hold.max_tokens),
            max_cost_usd: match (self.limits.max_cost_usd, hold.max_cost_usd) {
                (Some(l), Some(h)) => Some(h.min(l / 4.0)),
                _ => None,
            },
            max_wall_ms: quarter(self.limits.max_wall_ms, hold.max_wall_ms),
        };
    }

    /// Makes the held budget available, e.g. to the checks.
    pub fn release_hold(&mut self) {
        self.hold = BudgetLimits::default();
    }

    /// What is held back for verification right now.
    pub const fn hold(&self) -> BudgetLimits {
        self.hold
    }

    /// What is left after usage, child reservations and the verification hold.
    pub fn remaining(&self) -> BudgetLimits {
        let u = &self.used;
        let res = &self.reserved;
        let hold = &self.hold;
        BudgetLimits {
            max_model_calls: self.limits.max_model_calls.map(|l| {
                l.saturating_sub(u.model_calls)
                    .saturating_sub(res.max_model_calls.unwrap_or(0))
                    .saturating_sub(hold.max_model_calls.unwrap_or(0))
            }),
            max_tokens: self.limits.max_tokens.map(|l| {
                l.saturating_sub(u.total_tokens())
                    .saturating_sub(res.max_tokens.unwrap_or(0))
                    .saturating_sub(hold.max_tokens.unwrap_or(0))
            }),
            max_cost_usd: self.limits.max_cost_usd.map(|l| {
                (l - u.cost_usd_estimate
                    - res.max_cost_usd.unwrap_or(0.0)
                    - hold.max_cost_usd.unwrap_or(0.0))
                .max(0.0)
            }),
            max_wall_ms: self.limits.max_wall_ms.map(|l| {
                l.saturating_sub(self.used().wall_ms)
                    .saturating_sub(hold.max_wall_ms.unwrap_or(0))
            }),
        }
    }

    /// Reserves a child budget. An unlimited child dimension under a limited
    /// parent gets everything the parent has left; a larger child is refused.
    pub fn carve(&mut self, child: BudgetLimits) -> Result<BudgetLimits, CarveError> {
        let rem = self.remaining();
        let calls = fit(rem.max_model_calls, child.max_model_calls)?;
        let tokens = fit(rem.max_tokens, child.max_tokens)?;
        let cost = fit_f64(rem.max_cost_usd, child.max_cost_usd)?;
        let wall = fit(rem.max_wall_ms, child.max_wall_ms)?;
        let add = |a: Option<u64>, b: Option<u64>| match (a, b) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0) + b.unwrap_or(0)),
        };
        self.reserved.max_model_calls = add(
            self.reserved.max_model_calls.map(u64::from),
            calls.map(u64::from),
        )
        .map(|v| u32::try_from(v).unwrap_or(u32::MAX));
        self.reserved.max_tokens = add(self.reserved.max_tokens, tokens);
        self.reserved.max_cost_usd = match (self.reserved.max_cost_usd, cost) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
        };
        Ok(BudgetLimits {
            max_model_calls: calls,
            max_tokens: tokens,
            max_cost_usd: cost,
            max_wall_ms: wall,
        })
    }
}

fn fit<T: PartialOrd + Copy>(
    parent_left: Option<T>,
    child: Option<T>,
) -> Result<Option<T>, CarveError> {
    match (parent_left, child) {
        (None, c) => Ok(c),
        (Some(p), None) => Ok(Some(p)),
        (Some(p), Some(c)) if c <= p => Ok(Some(c)),
        _ => Err(CarveError),
    }
}

fn fit_f64(parent_left: Option<f64>, child: Option<f64>) -> Result<Option<f64>, CarveError> {
    fit(parent_left, child)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(calls: u32) -> BudgetLimits {
        BudgetLimits {
            max_model_calls: Some(calls),
            ..BudgetLimits::default()
        }
    }

    #[test]
    fn exhausts_on_model_calls() {
        let mut g = BudgetGovernor::new(limits(2));
        assert_eq!(g.exhausted(), None);
        g.record(&Usage {
            model_calls: 2,
            ..Usage::default()
        });
        assert_eq!(g.exhausted(), Some(Exhausted::ModelCalls));
    }

    #[test]
    fn the_verification_hold_runs_the_work_out_first() {
        let mut g = BudgetGovernor::new(limits(12));
        // Asking for more than a quarter gets a quarter.
        g.hold_for_verification(limits(5));
        assert_eq!(g.hold().max_model_calls, Some(3));
        g.record(&Usage {
            model_calls: 9,
            ..Usage::default()
        });
        assert_eq!(g.exhausted(), Some(Exhausted::ModelCalls));
        g.release_hold();
        assert_eq!(g.exhausted(), None);
        assert_eq!(g.remaining().max_model_calls, Some(3));
        // No limit, nothing to hold.
        let mut free = BudgetGovernor::new(BudgetLimits::default());
        free.hold_for_verification(limits(5));
        assert_eq!(free.hold(), BudgetLimits::default());
    }

    #[test]
    fn children_can_never_sum_past_parent() {
        let mut g = BudgetGovernor::new(limits(10));
        assert!(g.carve(limits(6)).is_ok());
        assert_eq!(g.carve(limits(5)), Err(CarveError));
        assert_eq!(g.carve(limits(4)), Ok(limits(4)));
        assert_eq!(g.remaining().max_model_calls, Some(0));
    }

    #[test]
    fn unlimited_child_gets_what_is_left() {
        let mut g = BudgetGovernor::new(limits(10));
        g.record(&Usage {
            model_calls: 3,
            ..Usage::default()
        });
        assert_eq!(
            g.carve(BudgetLimits::default()).map(|b| b.max_model_calls),
            Ok(Some(7))
        );
    }
}
