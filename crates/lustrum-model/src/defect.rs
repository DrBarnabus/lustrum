use serde::{Deserialize, Serialize};

use crate::SessionKey;

/// What an agent may record of a session's usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Measure {
    Input,
    Output,
    CacheRead,
    CacheWrite,
    WebSearches,
    CostNanodollars,
}

impl Measure {
    pub const ALL: [Self; 6] = [
        Self::Input,
        Self::Output,
        Self::CacheRead,
        Self::CacheWrite,
        Self::WebSearches,
        Self::CostNanodollars,
    ];
}

/// A session for which more usage was computed than its agent recorded, so that something is counted wrongly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Defect {
    pub session: SessionKey,
    /// The one whose excess is largest compared with what was recorded. Both numbers are its own. `None` if the agent
    /// recorded usage without a model, or only the cost of the whole session.
    pub model: Option<String>,
    pub measure: Measure,
    pub computed: u64,
    pub recorded: u64,
}
