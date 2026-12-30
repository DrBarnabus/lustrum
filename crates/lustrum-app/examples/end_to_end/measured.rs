//! What this program prints as JSON, for the benchmark that starts it and includes this file.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// How long after the process was started each step was reached. Connecting goes on while GPUI starts.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Launch {
    pub main: Duration,
    /// GPUI has started, and the app's own code begins.
    pub begun: Duration,
    pub window: Duration,
    /// Without numbers, unless the answer came sooner.
    pub first_frame: Duration,
    pub connected: Duration,
    pub asked: Duration,
    pub answered: Duration,
    pub drawn: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    OtherDates,
    Opening,
}

/// What a page that follows running sessions has on it that is new. There is one for each such frame, on a line of its
/// own.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Seen {
    /// When the frame was there, since 1970.
    pub at: Duration,
    /// Calls that began or ended, of the one session whose calls the page lists.
    pub calls: Vec<SeenCall>,
    /// All tokens that the page counts, if it does.
    pub tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenCall {
    pub session: String,
    pub id: String,
    pub is_over: bool,
}

/// How long after the click each step was reached.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Change {
    /// As the navigation names it.
    pub page: String,
    pub kind: Kind,
    /// As the menu names them.
    pub dates: String,
    pub answered: Duration,
    pub drawn: Duration,
}
