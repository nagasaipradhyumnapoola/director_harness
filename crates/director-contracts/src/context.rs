//! What went into a compiled context (spec §29), for measuring its cost.

use serde::{Deserialize, Serialize};

/// One section of a compiled context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextSection {
    pub name: String,
    /// Estimated tokens (bytes / 4).
    pub tokens: u32,
    /// Items included (memory records, skills, files).
    pub items: u32,
    /// Items that matched but did not fit; the model can recall them.
    pub omitted: u32,
    /// Never trimmed, whatever the budget.
    pub pinned: bool,
}
