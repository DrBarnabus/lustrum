use jiff::civil::Date;
use serde::{Deserialize, Serialize};

/// Which facts to count. All of the conditions must hold, and an empty list is no condition.
///
/// `None` in a list stands for the facts for which that value isn't known, or that have none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    #[serde(default)]
    pub dates: DateRange,
    /// An IANA name, such as `Europe/London`. Every date, hour and weekday is local to it.
    pub time_zone: String,
    #[serde(default)]
    pub projects: Vec<Option<ProjectKey>>,
    #[serde(default)]
    pub models: Vec<Option<String>>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub branches: Vec<Option<String>>,
    #[serde(default)]
    pub worktrees: Vec<Option<String>>,
}

impl Filter {
    pub fn new(time_zone: impl Into<String>, dates: DateRange) -> Self {
        Self {
            dates,
            time_zone: time_zone.into(),
            projects: Vec::new(),
            models: Vec::new(),
            sources: Vec::new(),
            branches: Vec::new(),
            worktrees: Vec::new(),
        }
    }
}

/// Local dates, both included. A missing one means the first or last day that has any data, whatever the rest of the
/// filter says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DateRange {
    pub first: Option<Date>,
    pub last: Option<Date>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProjectKey {
    pub root_path: String,
    /// `None` for this machine.
    pub host: Option<String>,
}

/// The local dates that a result covers, both included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Period {
    pub first: Date,
    pub last: Date,
}
