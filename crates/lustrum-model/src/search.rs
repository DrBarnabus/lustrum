use serde::{Deserialize, Serialize};

use crate::{Project, SessionKey, Timestamp};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindSessionsRequest {
    /// What the title has to contain, whatever the case. If empty, every session does, also one without a title. A
    /// session without any message is never found.
    pub text: String,
    /// The most sessions to return.
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundSession {
    pub session: SessionKey,
    pub title: Option<String>,
    pub project: Option<Project>,
    /// The session's first event.
    pub started_at: Option<Timestamp>,
    /// The session's last event.
    pub ended_at: Option<Timestamp>,
}
