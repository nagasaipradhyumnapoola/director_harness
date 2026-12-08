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
