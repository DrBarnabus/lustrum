//! Sessions by their titles.

use icu_casemap::CaseMapper;
use lustrum_model::{FindSessionsRequest, FoundSession};

use super::{rows, rows::Session};
use crate::{
    ReadError,
    read::{Snapshot, rows::FromRow},
};

impl Snapshot<'_> {
    /// Those with a message whose title contains the text, the latest to do something first. Those without any event
    /// come last.
    pub fn find_sessions(&self, request: &FindSessionsRequest) -> Result<Vec<FoundSession>, ReadError> {
        // SQLite's own comparisons only know the case of ASCII letters.
        let folding = CaseMapper::new();
        let sought = folding.fold_string(&request.text);
        let limit = usize::try_from(request.limit).unwrap_or(usize::MAX);
        let mut statement = self.transaction.prepare_cached(rows::LATEST_FIRST)?;
        let mut rows = statement.query([])?;
        let mut found = Vec::new();
        while found.len() < limit
            && let Some(row) = rows.next()?
        {
            let session = Session::read(row)?;
            let title = session.title.as_deref();
            let matches =
                sought.is_empty() || title.is_some_and(|title| folding.fold_string(title).contains(sought.as_ref()));
            if matches && self.has_messages(session.id)? {
                found.push(FoundSession {
                    session: session.key,
                    title: session.title,
                    project: session.project,
                    started_at: session.first_event_at,
                    ended_at: session.last_event_at,
                });
            }
        }
        Ok(found)
    }

    fn has_messages(&self, session_id: i64) -> Result<bool, ReadError> {
        let mut statement = self.transaction.prepare_cached(rows::HAS_MESSAGES)?;
        Ok(statement.query_row([session_id], |row| row.get(0))?)
    }
}
