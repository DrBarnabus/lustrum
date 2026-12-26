use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::{Project, Tokens};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cost {
    /// The cost of everything that could be priced, or `None` if there was usage and none of it could be.
    pub nanodollars: Option<u64>,
    /// All tokens of the calls that aren't in `nanodollars`.
    pub unpriced_tokens: u64,
}

impl Cost {
    pub const ZERO: Self = Self {
        nanodollars: Some(0),
        unpriced_tokens: 0,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub cost: Cost,
    /// Priced or not.
    pub tokens: Tokens,
}

impl Usage {
    pub const ZERO: Self = Self {
        cost: Cost::ZERO,
        tokens: Tokens {
            input: 0,
            output: 0,
            thinking: None,
            cache_read: 0,
            cache_write_5m: 0,
            cache_write_1h: 0,
        },
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Totals {
    pub usage: Usage,
    /// Each session once, so those of several groups can add up to more than their total.
    pub sessions: u64,
    /// Overlapping work once, so that of several groups can add up to more than their total.
    pub active_ms: u64,
}

impl Totals {
    pub const ZERO: Self = Self {
        usage: Usage::ZERO,
        sessions: 0,
        active_ms: 0,
    };
}

/// What the numbers in a row have in common. `None` means that it isn't known, or that there is none.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Day(Date),
    Project(Option<Project>),
    Branch {
        project: Option<Project>,
        branch: Option<String>,
    },
    Model(Option<String>),
    Skill(Option<String>),
    MainThread,
    /// Every subagent of one type.
    SubagentType(Option<String>),
}
