//! Budget limits and usage accounting (spec §14 Budget).

use serde::{Deserialize, Serialize};

/// Hard limits for one run. `None` means unlimited for that dimension.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct BudgetLimits {
    pub max_model_calls: Option<u32>,
    pub max_tokens: Option<u64>,
    pub max_cost_usd: Option<f64>,
    pub max_wall_ms: Option<u64>,
}

/// Resources consumed so far.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Usage {
    pub model_calls: u32,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub tokens_cached: u64,
    /// Estimated from list prices; never billed-exact.
    pub cost_usd_estimate: f64,
    pub wall_ms: u64,
}

impl Usage {
    pub const fn total_tokens(&self) -> u64 {
        self.tokens_in + self.tokens_out
    }

    pub fn add(&mut self, other: &Self) {
        self.model_calls += other.model_calls;
        self.tokens_in += other.tokens_in;
        self.tokens_out += other.tokens_out;
        self.tokens_cached += other.tokens_cached;
        self.cost_usd_estimate += other.cost_usd_estimate;
        self.wall_ms = self.wall_ms.max(other.wall_ms);
    }
}

/// Per-model prices in USD per million tokens, supplied by the user.
///
/// Director ships no price table: prices change often and differ by vendor,
/// region and contract, and a stale table would make `max_cost_usd` lie.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pricing {
    pub input_per_mtok: f64,
    pub output_per_mtok: f64,
    /// Price for cache-read input tokens. Defaults to the input price.
    pub cached_input_per_mtok: Option<f64>,
}

impl Pricing {
    /// Whether every price is an amount.
    pub fn valid(&self) -> bool {
        [
            Some(self.input_per_mtok),
            Some(self.output_per_mtok),
            self.cached_input_per_mtok,
        ]
        .into_iter()
        .flatten()
        .all(|v| v.is_finite() && v >= 0.0)
    }

    /// Estimated cost of `u`. Every adapter counts cached tokens inside
    /// `tokens_in`, so they are split out and priced separately.
    pub fn cost(&self, u: &Usage) -> f64 {
        let cached = u.tokens_cached.min(u.tokens_in);
        let fresh = u.tokens_in - cached;
        let mtok = |n: u64| n as f64 / 1_000_000.0;
        mtok(fresh) * self.input_per_mtok
            + mtok(cached) * self.cached_input_per_mtok.unwrap_or(self.input_per_mtok)
            + mtok(u.tokens_out) * self.output_per_mtok
    }
}

#[cfg(test)]
mod pricing_tests {
    use super::*;

    #[test]
    fn cached_tokens_are_priced_separately() {
        let p = Pricing {
            input_per_mtok: 3.0,
            output_per_mtok: 15.0,
            cached_input_per_mtok: Some(0.3),
        };
        let u = Usage {
            tokens_in: 1_000_000,
            tokens_cached: 500_000,
            tokens_out: 100_000,
            ..Usage::default()
        };
        // 0.5M fresh * 3 + 0.5M cached * 0.3 + 0.1M out * 15
        assert!((p.cost(&u) - (1.5 + 0.15 + 1.5)).abs() < 1e-9);
    }
}
