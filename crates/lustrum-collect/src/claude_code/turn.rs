use lustrum_model::{StartedBy, ThreadId, Timestamp};
use serde::{Deserialize, Serialize};

use super::{json::Object, record::Record, report::RecordError};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentTurn {
    pub id: String,
    pub started_at: Option<Timestamp>,
    pub started_by: Option<StartedBy>,
    /// Until there is one, the turn may turn out to be a prompt that never gets a reply, which isn't a turn.
    pub has_reply: bool,
}

impl CurrentTurn {
    fn new(id: &str, started_at: Option<Timestamp>) -> Self {
        Self {
            id: id.to_owned(),
            started_at,
            started_by: None,
            has_reply: false,
        }
    }

    pub fn read_user_record(
        current: &mut Option<Self>,
        thread: &ThreadId,
        record: &Record<'_>,
        has_tool_result: bool,
        time: Option<Timestamp>,
    ) -> Result<(), RecordError> {
        let prompt_id = record.prompt_id.as_deref();
        let new_id = match (thread, &current) {
            (ThreadId::Main, Some(turn)) if prompt_id == Some(&turn.id) => None,
            (ThreadId::Main, _) if prompt_id.is_none() => return Ok(()),
            (ThreadId::Main, _) => prompt_id,
            (ThreadId::Subagent(_), Some(turn)) if !turn.has_reply || !is_new_work(record, has_tool_result) => None,
            (ThreadId::Subagent(_), _) => Some(record.uuid.as_deref().ok_or(RecordError::MissingValue)?),
        };
        if let Some(id) = new_id {
            *current = Some(Self::new(id, time));
        }
        if let Some(turn) = current
            && !turn.has_reply
        {
            turn.started_by = turn.started_by.or_else(|| started_by(record));
        }
        Ok(())
    }

    /// Returns the turn that the reply belongs to, and whether it is the first in it.
    pub fn read_reply<'t>(
        current: &'t mut Option<Self>,
        thread: &ThreadId,
        record: &Record<'_>,
        time: Timestamp,
    ) -> Result<Option<(&'t Self, bool)>, RecordError> {
        let is_subagent = matches!(thread, ThreadId::Subagent(_));
        if is_subagent && current.is_none() {
            let id = record.uuid.as_deref().ok_or(RecordError::MissingValue)?;
            *current = Some(Self::new(id, Some(time)));
        }
        let Some(turn) = current else {
            return Ok(None);
        };
        let is_first = !turn.has_reply;
        turn.has_reply = true;
        if is_subagent {
            turn.started_by = turn.started_by.or(Some(StartedBy::Agent));
        }
        Ok(Some((turn, is_first)))
    }
}

pub fn is_new_work(record: &Record<'_>, has_tool_result: bool) -> bool {
    !has_tool_result
        && record.is_compact_summary != Some(true)
        && record.turn_companion != Some(true)
        && record.row_source.as_deref() != Some("harness")
}

fn started_by(record: &Record<'_>) -> Option<StartedBy> {
    let origin = record.origin.as_ref().and_then(|Object(origin)| origin.kind.as_deref());
    [record.turn_origin.as_deref(), origin, record.prompt_source.as_deref()]
        .into_iter()
        .flatten()
        .find_map(|name| match name {
            "human" | "typed" | "queued" => Some(StartedBy::Person),
            "sdk" => Some(StartedBy::Sdk),
            "task_notification" | "task-notification" => Some(StartedBy::Task),
            "peer" | "coordinator" => Some(StartedBy::Agent),
            "scheduled" => Some(StartedBy::Schedule),
            "system" => Some(StartedBy::Client),
            _ => None,
        })
}
