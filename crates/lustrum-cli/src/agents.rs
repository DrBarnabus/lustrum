//! What differs from one agent to another. Nothing else names an agent.

use std::env;

struct Agent {
    agent_type: &'static str,
    /// Holds the ID of the session that a command runs in.
    session_variable: &'static str,
}

const AGENTS: &[Agent] = &[Agent {
    agent_type: lustrum_model::CLAUDE_CODE,
    session_variable: "CLAUDE_CODE_SESSION_ID",
}];

#[derive(Debug, PartialEq, Eq)]
pub struct CurrentSession {
    pub agent_type: &'static str,
    pub id: String,
}

/// The session that this runs in, if an agent says which. An empty variable says nothing.
pub fn current_session() -> Option<CurrentSession> {
    AGENTS.iter().find_map(|agent| {
        let id = env::var(agent.session_variable).ok().filter(|id| !id.is_empty())?;
        Some(CurrentSession {
            agent_type: agent.agent_type,
            id,
        })
    })
}

pub fn session_variables() -> impl Iterator<Item = &'static str> {
    AGENTS.iter().map(|agent| agent.session_variable)
}
