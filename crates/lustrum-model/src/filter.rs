use std::{error::Error, fmt};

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
    /// Something passes by when it started, but work counts as far as it is within the chosen weekdays and hours.
    #[serde(default)]
    pub weekdays: Vec<Weekday>,
    /// Independent of the weekdays. If the clocks repeat an hour, both count.
    #[serde(default)]
    pub hours: Vec<Hour>,
    #[serde(default)]
    pub threads: Vec<ThreadKind>,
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
            weekdays: Vec::new(),
            hours: Vec::new(),
            threads: Vec::new(),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, strum::VariantArray)]
#[serde(rename_all = "snake_case")]
pub enum Weekday {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl Weekday {
    pub const ALL: &[Self] = <Self as strum::VariantArray>::VARIANTS;
}

/// An hour of the day, from 0 to 23.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct Hour(u8);

impl TryFrom<u8> for Hour {
    type Error = NotAnHour;

    fn try_from(hour: u8) -> Result<Self, NotAnHour> {
        if hour < 24 {
            Ok(Self(hour))
        } else {
            Err(NotAnHour(hour))
        }
    }
}

impl From<Hour> for u8 {
    fn from(hour: Hour) -> Self {
        hour.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotAnHour(pub u8);

impl fmt::Display for NotAnHour {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} is not an hour from 0 to 23", self.0)
    }
}

impl Error for NotAnHour {}

/// What a thread is by itself, whatever started it. The names are those of [`Group`](crate::Group), and not those of
/// [`ThreadId`](crate::ThreadId), where a subagent has an ID.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadKind {
    MainThread,
    /// Every subagent of one type, or `None` for those whose type isn't known.
    SubagentType(Option<String>),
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_the_hours_of_a_day_are_hours() {
        for hour in [0, 23] {
            let known = Hour::try_from(hour).unwrap();
            assert_eq!(serde_json::from_value::<Hour>(json!(hour)).unwrap(), known);
            assert_eq!(serde_json::to_value(known).unwrap(), json!(hour));
        }
        for other in [json!(24), json!(-1), json!(9.5), json!("9")] {
            assert!(serde_json::from_value::<Hour>(other.clone()).is_err(), "{other}");
        }
        let refused = serde_json::from_value::<Hour>(json!(24)).unwrap_err();
        assert_eq!(refused.to_string(), "24 is not an hour from 0 to 23");
    }
}
