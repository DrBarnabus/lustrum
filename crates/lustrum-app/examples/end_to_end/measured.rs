//! What this program prints as JSON, for the benchmark that starts it and includes this file.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// How long after the process was started each step was reached. Connecting goes on while the window opens.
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
    DatesOnOverview,
    DatesOnSessions,
    OpeningOverview,
    OpeningSessions,
}

/// How long after the click each step was reached.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Change {
    pub kind: Kind,
    /// As the menu names them.
    pub dates: String,
    pub answered: Duration,
    pub drawn: Duration,
}
