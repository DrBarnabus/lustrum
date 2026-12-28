use std::collections::HashMap;

use lustrum_model::{SessionKey, ThreadId};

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
}
