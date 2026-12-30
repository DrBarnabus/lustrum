//! Made-up events of running sessions.

use lustrum_model::{
    CompactionDetail, LiveEvent, LiveEventKind, Outcome, StartedBy, ThreadId, Timestamp, ToolCallDetail, TurnDetail,
};

use crate::timeline::made_up;

fn of_main(event: LiveEventKind) -> LiveEvent {
    LiveEvent {
        thread: ThreadId::Main,
        subagent_type: None,
        event,
    }
}

pub fn of_subagent(id: &str, event: LiveEvent) -> LiveEvent {
    LiveEvent {
        thread: ThreadId::Subagent(id.to_owned()),
        subagent_type: Some("general-purpose".to_owned()),
        event: event.event,
    }
}

pub fn detail(id: &str, started_at: Timestamp, ended_at: Option<Timestamp>) -> ToolCallDetail {
    ToolCallDetail {
        id: id.to_owned(),
        tool: "Bash".to_owned(),
        descriptor: Some(format!("cargo {id}")),
        started_at,
        has_exact_start: true,
        ended_at,
        outcome: ended_at.map(|_| Outcome::Succeeded),
        input_bytes: None,
        result_bytes: None,
    }
}

pub fn call(id: &str, started_at: Timestamp, ended_at: Option<Timestamp>) -> LiveEvent {
    of_main(LiveEventKind::ToolCall(detail(id, started_at, ended_at)))
}

pub fn turn(id: &str, started_at: Timestamp, ended_at: Timestamp) -> LiveEvent {
    of_main(LiveEventKind::Turn(TurnDetail {
        id: id.to_owned(),
        started_by: Some(StartedBy::Person),
        started_at: Some(started_at),
        ended_at: Some(ended_at),
        usage: made_up::usage(None),
    }))
}

pub fn compaction(id: &str, occurred_at: Timestamp) -> LiveEvent {
    of_main(LiveEventKind::Compaction(CompactionDetail {
        id: id.to_owned(),
        occurred_at,
        triggered_by: Some("auto".to_owned()),
        tokens_before: Some(163_000),
        tokens_after: Some(27_000),
        duration_ms: Some(36_000),
    }))
}

pub fn started(id: &str, started_at: Timestamp) -> LiveEvent {
    of_subagent(id, of_main(LiveEventKind::SubagentStarted { started_at }))
}

pub fn ended(id: &str, ended_at: Timestamp) -> LiveEvent {
    let started_at = Some(ended_at - 97_000);
    of_subagent(id, of_main(LiveEventKind::SubagentEnded { started_at, ended_at }))
}
