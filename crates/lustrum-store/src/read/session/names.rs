use std::collections::HashMap;

use lustrum_model::{NamedSession, NamedSubagent, SessionKey, ThreadId};
use rusqlite::params;

use super::{Snapshot, rows};
use crate::ReadError;

/// What the agent calls a session and its threads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionNames {
    pub session: SessionKey,
    /// By their IDs in the database.
    pub threads: HashMap<i64, ThreadId>,
}

impl Snapshot<'_> {
    pub fn names_of_session(&self, session_id: i64) -> Result<SessionNames, ReadError> {
        let mut statement = self.transaction.prepare_cached(rows::SESSION_NAME)?;
        let session = statement.query_row([session_id], |row| {
            Ok(SessionKey {
                agent_type: row.get("agent_type")?,
                id: row.get("external_id")?,
            })
        })?;
        let mut threads = HashMap::new();
        self.visit(rows::THREAD_NAMES, [session_id], |row: rows::ThreadName| {
            threads.insert(row.id, row.thread);
            Ok::<_, ReadError>(())
        })?;
        Ok(SessionNames { session, threads })
    }

    /// What a person knows the session and these of its subagents by. It is an error if one of them isn't stored.
    pub fn named_session<'a>(
        &self,
        session: &SessionKey,
        subagents: impl IntoIterator<Item = &'a str>,
    ) -> Result<NamedSession, ReadError> {
        let session_id = self.find_session(&session.id, Some(&session.agent_type))?;
        let session_id = session_id.ok_or(ReadError::UnexpectedValue)?;
        let session = self.session_row(session_id)?;
        let mut statement = self.transaction.prepare_cached(rows::SUBAGENT_TYPE)?;
        let subagents = subagents.into_iter().map(|id| {
            Ok(NamedSubagent {
                id: id.to_owned(),
                subagent_type: statement.query_row(params![session_id, id], |row| row.get(0))?,
            })
        });
        Ok(NamedSession {
            subagents: subagents.collect::<Result<_, ReadError>>()?,
            session: session.key,
            title: session.title,
            project: session.project,
        })
    }
}
