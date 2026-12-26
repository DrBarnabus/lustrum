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
    /// In nano-dollars.
    Cost,
}

impl Measure {
    pub const ALL: [Self; 6] = [
        Self::Input,
        Self::Output,
        Self::CacheRead,
        Self::CacheWrite,
        Self::WebSearches,
        Self::Cost,
    ];
}

/// A session for which more usage was computed than its agent recorded, so that something is counted wrongly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Defect {
    pub session: SessionKey,
    /// Where the excess is largest compared with what was recorded. Both numbers are those of a single model, unless the
    /// agent recorded only the cost of the whole session.
    pub measure: Measure,
    pub computed: u64,
    pub recorded: u64,
}
