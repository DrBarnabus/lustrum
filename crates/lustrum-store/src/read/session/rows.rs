//! IDs hold only within one database.

use lustrum_model::{
    CompactionDetail, Outcome, Project, SessionKey, StartedBy, ThreadId, Timestamp, Tokens, Tool, ToolCallDetail,
    ToolKind,
};
use rusqlite::{Error, Row};

use crate::read::rows::FromRow;

pub const FIND: &str = "
    SELECT id FROM session WHERE external_id = ?1 AND (?2 IS NULL OR agent_type = ?2)
    ORDER BY last_event_at DESC, id LIMIT 1";

pub const SOURCES: &str = "
    SELECT source.name, max(NOT source_item.expired)
    FROM session_part JOIN source_item ON source_item.id = session_part.source_item_id
                      JOIN source ON source.id = source_item.source_id
    WHERE session_part.session_id = ?1 GROUP BY source.name";

macro_rules! sessions {
    ($rest:literal) => {
        concat!(
            "SELECT session.id, agent_type, external_id, title, client_version, first_event_at, last_event_at, root_path, host,
                    display_name
             FROM session LEFT JOIN project ON project.id = session.project_id ",
            $rest
        )
    };
}

pub const SESSION: &str = sessions!("WHERE session.id = ?1");

pub const LATEST_FIRST: &str = sessions!("ORDER BY last_event_at DESC, first_event_at DESC, external_id, agent_type");

/// Client requests are messages here, as in the session list.
pub const HAS_MESSAGES: &str = "
    SELECT EXISTS (SELECT 1 FROM thread JOIN message ON message.thread_id = thread.id WHERE thread.session_id = ?1)";

pub const SESSION_NAME: &str = "SELECT agent_type, external_id FROM session WHERE id = ?1";

pub const SUBAGENT_TYPE: &str = "SELECT subagent_type FROM thread WHERE session_id = ?1 AND external_id = ?2";

pub const THREAD_NAMES: &str = "SELECT id, external_id FROM thread WHERE session_id = ?1";

pub const TRANSCRIPT: &str = "
    SELECT source.name AS source, source.path, source_item.name AS item, source_item.expired
    FROM session_part JOIN source_item ON source_item.id = session_part.source_item_id
                      JOIN source ON source.id = source_item.source_id
    WHERE session_part.session_id = ?1 AND session_part.holds_main_thread
    ORDER BY source_item.expired, session_part.last_event_at DESC, source_item.id LIMIT 1";

/// A thread whose parent isn't known still has one if the call that started it is known.
pub const THREADS: &str = "
    SELECT thread.id, thread.external_id, thread.subagent_type, model.name AS model, thread.effort, thread.depth,
           coalesce(thread.parent_thread_id, message.thread_id) AS parent_id,
           tool_call.external_id AS spawning_tool_call
    FROM thread LEFT JOIN model ON model.id = thread.model_id
                LEFT JOIN tool_call ON tool_call.id = thread.spawning_tool_call_id
                LEFT JOIN message ON message.id = tool_call.message_id
    WHERE thread.session_id = ?1";

pub const TURNS: &str = "
    SELECT turn.id, turn.thread_id, turn.external_id, turn.started_at, turn.started_by
    FROM thread JOIN turn ON turn.thread_id = thread.id WHERE thread.session_id = ?1";

pub const TURN_SPANS: &str = "
    SELECT turn.thread_id, turn_span.turn_id, turn_span.ended_at, turn_span.duration_ms
    FROM thread JOIN turn ON turn.thread_id = thread.id JOIN turn_span ON turn_span.turn_id = turn.id
    WHERE thread.session_id = ?1";

pub const MESSAGES: &str = "
    SELECT message.thread_id, message.turn_id, message.occurred_at, message.ended_at,
           message.effort, message.context_tokens, message.purpose IS NOT NULL AS is_client_request,
           nullif(location.branch, '') AS branch
    FROM thread JOIN message ON message.thread_id = thread.id
                LEFT JOIN location ON location.id = message.location_id
    WHERE thread.session_id = ?1 ORDER BY message.occurred_at, message.id";

pub const MODEL_CALLS: &str = "
    SELECT message.thread_id, message.turn_id, message.id AS message_id, message.occurred_at, model.name AS model,
           message.purpose IS NULL AND model_call.kind = 'message' AS is_step_of_message,
           model_call.input_tokens, model_call.output_tokens, model_call.thinking_tokens, model_call.cache_read_tokens,
           model_call.cache_write_5m_tokens, model_call.cache_write_1h_tokens, model_call.cost_nanodollars
    FROM thread JOIN message ON message.thread_id = thread.id JOIN model_call ON model_call.message_id = message.id
                LEFT JOIN model ON model.id = model_call.model_id
    WHERE thread.session_id = ?1 AND NOT model_call.withdrawn
    ORDER BY message.occurred_at, message.id, model_call.position";

pub const STEPS_OF_MESSAGE: &str = "
    SELECT message.external_id, price_id, speed, inference_region, web_searches, input_tokens, output_tokens,
           cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens
    FROM message JOIN model_call ON model_call.message_id = message.id
    WHERE message.id = ?1 AND model_call.kind = 'message' AND NOT model_call.withdrawn";

/// Calls that were only mentioned, such as by a result, belong to no message yet.
pub const TOOL_CALLS: &str = "
    SELECT message.thread_id, message.turn_id, tool.name AS tool, tool.kind, tool.mcp_server, tool_call.external_id,
           descriptor.value AS descriptor, tool_call.started_at, tool_call.timing_source = 'exact' AS has_exact_start,
           tool_call.ended_at, tool_call.outcome, tool_call.input_bytes, tool_call.result_bytes
    FROM thread JOIN message ON message.thread_id = thread.id JOIN tool_call ON tool_call.message_id = message.id
                JOIN tool ON tool.id = tool_call.tool_id
                LEFT JOIN descriptor ON descriptor.id = tool_call.descriptor_id
    WHERE thread.session_id = ?1 ORDER BY tool_call.started_at, tool_call.id";

pub const COMPACTIONS: &str = "
    SELECT compaction.thread_id, compaction.external_id, compaction.occurred_at, compaction.triggered_by,
           compaction.tokens_before, compaction.tokens_after, compaction.duration_ms
    FROM thread JOIN compaction ON compaction.thread_id = thread.id
    WHERE thread.session_id = ?1 ORDER BY compaction.occurred_at, compaction.external_id, thread.id";

fn unsigned(row: &Row<'_>, column: &str) -> rusqlite::Result<u64> {
    optional_unsigned(row, column)?.ok_or(Error::InvalidQuery)
}

fn optional_unsigned(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<u64>> {
    let value: Option<i64> = row.get(column)?;
    let unsigned = value.map(|value| u64::try_from(value).map_err(|_| Error::IntegralValueOutOfRange(0, value)));
    unsigned.transpose()
}

/// `None` for a missing value, but an error for an unknown one.
fn optional_named<T>(
    row: &Row<'_>,
    column: &str,
    from_name: impl Fn(&str) -> Option<T>,
) -> rusqlite::Result<Option<T>> {
    let name: Option<String> = row.get(column)?;
    name.map(|name| from_name(&name).ok_or(Error::InvalidQuery)).transpose()
}

fn thread_id(row: &Row<'_>) -> rusqlite::Result<ThreadId> {
    let external_id: String = row.get("external_id")?;
    Ok(if external_id.is_empty() {
        ThreadId::Main
    } else {
        ThreadId::Subagent(external_id)
    })
}

pub struct ThreadName {
    pub id: i64,
    pub thread: ThreadId,
}

impl FromRow for ThreadName {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            thread: thread_id(row)?,
        })
    }
}

pub struct Session {
    pub id: i64,
    pub key: SessionKey,
    pub title: Option<String>,
    pub project: Option<Project>,
    pub client_version: Option<String>,
    pub first_event_at: Option<Timestamp>,
    pub last_event_at: Option<Timestamp>,
}

impl FromRow for Session {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            key: SessionKey {
                agent_type: row.get("agent_type")?,
                id: row.get("external_id")?,
            },
            title: row.get("title")?,
            project: project(row)?,
            client_version: row.get("client_version")?,
            first_event_at: row.get("first_event_at")?,
            last_event_at: row.get("last_event_at")?,
        })
    }
}

fn project(row: &Row<'_>) -> rusqlite::Result<Option<Project>> {
    let Some(root_path) = row.get("root_path")? else {
        return Ok(None);
    };
    let host: String = row.get("host")?;
    Ok(Some(Project {
        root_path,
        host: Some(host).filter(|host| !host.is_empty()),
        display_name: row.get("display_name")?,
    }))
}

pub struct Thread {
    pub id: i64,
    pub thread: ThreadId,
    pub subagent_type: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub depth: Option<u32>,
    pub parent_id: Option<i64>,
    pub spawning_tool_call: Option<String>,
}

impl FromRow for Thread {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            thread: thread_id(row)?,
            subagent_type: row.get("subagent_type")?,
            model: row.get("model")?,
            effort: row.get("effort")?,
            depth: row.get("depth")?,
            parent_id: row.get("parent_id")?,
            spawning_tool_call: row.get("spawning_tool_call")?,
        })
    }
}

pub struct Turn {
    pub id: i64,
    pub thread_id: i64,
    pub external_id: String,
    pub started_at: Option<Timestamp>,
    pub started_by: Option<StartedBy>,
}

impl FromRow for Turn {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            thread_id: row.get("thread_id")?,
            external_id: row.get("external_id")?,
            started_at: row.get("started_at")?,
            started_by: optional_named(row, "started_by", StartedBy::from_name)?,
        })
    }
}

pub struct TurnSpan {
    pub thread_id: i64,
    pub turn_id: i64,
    pub ended_at: Timestamp,
    pub duration_ms: i64,
}

impl FromRow for TurnSpan {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            thread_id: row.get("thread_id")?,
            turn_id: row.get("turn_id")?,
            ended_at: row.get("ended_at")?,
            duration_ms: row.get("duration_ms")?,
        })
    }
}

pub struct Message {
    pub thread_id: i64,
    pub turn_id: Option<i64>,
    pub occurred_at: Timestamp,
    pub ended_at: Timestamp,
    pub effort: Option<String>,
    pub context_tokens: Option<u64>,
    pub is_client_request: bool,
    pub branch: Option<String>,
}

impl FromRow for Message {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            thread_id: row.get("thread_id")?,
            turn_id: row.get("turn_id")?,
            occurred_at: row.get("occurred_at")?,
            ended_at: row.get("ended_at")?,
            effort: row.get("effort")?,
            context_tokens: optional_unsigned(row, "context_tokens")?,
            is_client_request: row.get("is_client_request")?,
            branch: row.get("branch")?,
        })
    }
}

pub struct ModelCall {
    pub thread_id: i64,
    pub turn_id: Option<i64>,
    pub message_id: i64,
    /// When its message began.
    pub occurred_at: Timestamp,
    pub model: Option<String>,
    /// Neither an advisor nor a client request made it.
    pub is_step_of_message: bool,
    pub tokens: Tokens,
    pub cost_nanodollars: Option<u64>,
}

impl FromRow for ModelCall {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            thread_id: row.get("thread_id")?,
            turn_id: row.get("turn_id")?,
            message_id: row.get("message_id")?,
            occurred_at: row.get("occurred_at")?,
            model: row.get("model")?,
            is_step_of_message: row.get("is_step_of_message")?,
            tokens: Tokens {
                input: unsigned(row, "input_tokens")?,
                output: unsigned(row, "output_tokens")?,
                thinking: optional_unsigned(row, "thinking_tokens")?,
                cache_read: unsigned(row, "cache_read_tokens")?,
                cache_write_5m: unsigned(row, "cache_write_5m_tokens")?,
                cache_write_1h: unsigned(row, "cache_write_1h_tokens")?,
            },
            cost_nanodollars: optional_unsigned(row, "cost_nanodollars")?,
        })
    }
}

pub struct ToolCall {
    pub thread_id: i64,
    pub turn_id: Option<i64>,
    pub tool: Tool,
    pub call: ToolCallDetail,
}

impl FromRow for ToolCall {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        let name: String = row.get("tool")?;
        Ok(Self {
            thread_id: row.get("thread_id")?,
            turn_id: row.get("turn_id")?,
            call: ToolCallDetail {
                id: row.get("external_id")?,
                tool: name.clone(),
                descriptor: row.get("descriptor")?,
                started_at: row.get("started_at")?,
                has_exact_start: row.get("has_exact_start")?,
                ended_at: row.get("ended_at")?,
                outcome: optional_named(row, "outcome", Outcome::from_name)?,
                input_bytes: optional_unsigned(row, "input_bytes")?,
                result_bytes: optional_unsigned(row, "result_bytes")?,
            },
            tool: Tool {
                name,
                kind: optional_named(row, "kind", ToolKind::from_name)?.ok_or(Error::InvalidQuery)?,
                mcp_server: row.get("mcp_server")?,
            },
        })
    }
}

pub struct Compaction {
    pub thread_id: i64,
    pub compaction: CompactionDetail,
}

impl FromRow for Compaction {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            thread_id: row.get("thread_id")?,
            compaction: CompactionDetail {
                id: row.get("external_id")?,
                occurred_at: row.get("occurred_at")?,
                triggered_by: row.get("triggered_by")?,
                tokens_before: optional_unsigned(row, "tokens_before")?,
                tokens_after: optional_unsigned(row, "tokens_after")?,
                duration_ms: optional_unsigned(row, "duration_ms")?,
            },
        })
    }
}
