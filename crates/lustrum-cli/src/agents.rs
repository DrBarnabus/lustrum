//! What differs from one agent to another. Nothing else names an agent.

use std::{
    env,
    path::{Path, PathBuf},
};

struct Agent {
    agent_type: &'static str,
    /// Holds the ID of the session that a command runs in.
    session_variable: &'static str,
    /// Holds a folder for each skill, inside the agent's own folder.
    skills_folder: &'static str,
}

static AGENTS: [Agent; 1] = [Agent {
    agent_type: lustrum_model::CLAUDE_CODE,
    session_variable: "CLAUDE_CODE_SESSION_ID",
    skills_folder: "skills",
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

/// The agent that every source belongs to. With a second one, this has to be told which.
fn agent_of_sources() -> &'static Agent {
    let [agent] = &AGENTS;
    agent
}

/// Where the agent of a source looks for skills.
pub fn skills_folder(source: &Path) -> PathBuf {
    source.join(agent_of_sources().skills_folder)
}

/// The variable that holds the ID of the session, for the agent of a source.
pub fn session_variable_of_sources() -> &'static str {
    agent_of_sources().session_variable
}
