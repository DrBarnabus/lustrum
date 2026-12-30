//! IDs hold only within one database.

use lustrum_model::Timestamp;
use rusqlite::Row;

pub trait StoredRow: Query {}

mod private {
    use rusqlite::Row;

    pub trait FromRow: Sized {
        fn read(row: &Row<'_>) -> rusqlite::Result<Self>;
    }

    pub trait Query: FromRow {
        const TABLE: &'static str;
        /// A joined table whose values in the row can change. Those from any other joined table never do.
        const INCLUDES: Option<&'static str>;
        const SELECT: &'static str;
        /// Which of the table's rows are of this kind, unless all are. It must never change for a row.
        const ONLY: Option<&'static str>;
        const COUNT: Option<&'static str>;
    }
}
pub(super) use private::FromRow;
use private::Query;

macro_rules! rows {
    ($(
        $(#[$about:meta])*
        $name:ident from $table:literal $(only $only:literal)? $(joined with $joins:literal)? $(including changes of $includes:literal)?
        $(counted by $count:literal)? {
            $($(#[$about_field:meta])* $field:ident: $type:ty = $column:literal,)*
        }
    )*) => {$(
        $(#[$about])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $name {
            $($(#[$about_field])* pub $field: $type,)*
        }

        impl StoredRow for $name {}

        impl Query for $name {
            const TABLE: &'static str = $table;
            const INCLUDES: Option<&'static str> = [$(Some($includes),)? None][0];
            const COUNT: Option<&'static str> = [$(Some($count),)? None][0];
            const ONLY: Option<&'static str> = [$(Some($only),)? None][0];
            const SELECT: &'static str =
                concat!("SELECT 0", $(", ", $column,)* " FROM ", $table, $(" ", $joins)?);
        }

        impl FromRow for $name {
            fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
                let mut columns = 1..;
                let mut next = || columns.next().unwrap_or_default();
                Ok(Self { $($field: row.get(next())?,)* })
            }
        }
    )*};
}

// Rows are never deleted and SQLite gives out IDs in turn, so the highest ID is also the number of rows.
rows! {
    Source from "source" counted by "SELECT max(id) FROM source" {
        id: i64 = "id",
        name: String = "name",
    }

    Project from "project" counted by "SELECT max(id) FROM project" {
        id: i64 = "id",
        root_path: String = "root_path",
        /// Empty for this machine.
        host: String = "host",
        display_name: String = "display_name",
    }

    Model from "model" counted by "SELECT max(id) FROM model" {
        id: i64 = "id",
        /// `None` for recorded totals that name no model.
        name: Option<String> = "nullif(name, '')",
    }

    Tool from "tool" counted by "SELECT max(id) FROM tool" {
        id: i64 = "id",
        name: String = "name",
        kind: String = "kind",
        mcp_server: Option<String> = "mcp_server",
    }

    /// What a tool call was about, or the name of a skill.
    Descriptor from "descriptor" counted by "SELECT max(id) FROM descriptor" {
        id: i64 = "id",
        value: String = "value",
    }

    Location from "location" counted by "SELECT max(id) FROM location" {
        id: i64 = "id",
        /// Empty for this machine.
        host: String = "host",
        /// Empty when there is none.
        branch: String = "branch",
        worktree: Option<String> = "worktree",
    }

    Session from "session" counted by "SELECT max(id) FROM session" {
        id: i64 = "id",
        agent_type: String = "agent_type",
        external_id: String = "external_id",
        project_id: Option<i64> = "project_id",
        title: Option<String> = "title",
        first_event_at: Option<Timestamp> = "first_event_at",
        last_event_at: Option<Timestamp> = "last_event_at",
    }

    Thread from "thread" counted by "SELECT max(id) FROM thread" {
        id: i64 = "id",
        session_id: i64 = "session_id",
        /// Empty for the main thread.
        external_id: String = "external_id",
        is_main: bool = "external_id = ''",
        subagent_type: Option<String> = "subagent_type",
        parent_thread_id: Option<i64> = "parent_thread_id",
    }

    Turn from "turn" joined with "JOIN thread ON thread.id = turn.thread_id"
        counted by "SELECT max(id) FROM turn" {
        id: i64 = "turn.id",
        session_id: i64 = "thread.session_id",
        thread_id: i64 = "turn.thread_id",
        started_at: Option<Timestamp> = "turn.started_at",
        started_by: Option<String> = "turn.started_by",
    }

    TurnSpan from "turn_span"
        joined with "JOIN turn ON turn.id = turn_span.turn_id JOIN thread ON thread.id = turn.thread_id"
        counted by "SELECT count(*) FROM turn_span" {
        turn_id: i64 = "turn_span.turn_id",
        external_id: String = "turn_span.external_id",
        session_id: i64 = "thread.session_id",
        thread_id: i64 = "turn.thread_id",
        ended_at: Timestamp = "turn_span.ended_at",
        duration_ms: i64 = "turn_span.duration_ms",
    }

    /// Client requests are left out, because they are no messages.
    Message from "message" only "message.purpose IS NULL"
        joined with "JOIN thread ON thread.id = message.thread_id
                     JOIN source_item ON source_item.id = message.source_item_id"
        counted by "SELECT max(id) - (SELECT count(*) FROM message WHERE purpose IS NOT NULL) FROM message" {
        id: i64 = "message.id",
        session_id: i64 = "thread.session_id",
        thread_id: i64 = "message.thread_id",
        turn_id: Option<i64> = "message.turn_id",
        location_id: Option<i64> = "message.location_id",
        source_id: i64 = "source_item.source_id",
        skill_id: Option<i64> = "message.skill_id",
        occurred_at: Timestamp = "message.occurred_at",
        ended_at: Timestamp = "message.ended_at",
    }

    /// Why the model stopped writing a message, apart from [`Message`] because hardly anyone needs it.
    MessageStop from "message" only "message.purpose IS NULL" {
        message_id: i64 = "message.id",
        stop_reason: Option<String> = "message.stop_reason",
    }

    ModelCall from "model_call"
        joined with "JOIN message ON message.id = model_call.message_id
                     JOIN thread ON thread.id = message.thread_id
                     JOIN source_item ON source_item.id = message.source_item_id"
        including changes of "message" {
        /// No [`Message`] has this ID if a client request made the call.
        message_id: i64 = "model_call.message_id",
        position: i64 = "model_call.position",
        /// The message turned out not to have this call, so it must not be counted.
        withdrawn: bool = "model_call.withdrawn",
        session_id: i64 = "thread.session_id",
        thread_id: i64 = "message.thread_id",
        location_id: Option<i64> = "message.location_id",
        source_id: i64 = "source_item.source_id",
        skill_id: Option<i64> = "message.skill_id",
        occurred_at: Timestamp = "message.occurred_at",
        /// Whether another model was only asked for advice, instead of writing the message.
        is_advisor: bool = "model_call.kind = 'advisor'",
        /// Whether neither an advisor nor a client request made it.
        is_step_of_message: bool = "message.purpose IS NULL AND model_call.kind = 'message'",
        model_id: Option<i64> = "model_call.model_id",
        input_tokens: i64 = "model_call.input_tokens",
        output_tokens: i64 = "model_call.output_tokens",
        /// Already counted in `output_tokens`.
        thinking_tokens: Option<i64> = "model_call.thinking_tokens",
        cache_read_tokens: i64 = "model_call.cache_read_tokens",
        cache_write_5m_tokens: i64 = "model_call.cache_write_5m_tokens",
        cache_write_1h_tokens: i64 = "model_call.cache_write_1h_tokens",
        web_searches: i64 = "model_call.web_searches",
        /// `None` if it can't be priced.
        cost_nanodollars: Option<i64> = "model_call.cost_nanodollars",
    }

    ToolCall from "tool_call"
        joined with "LEFT JOIN message ON message.id = tool_call.message_id
                     LEFT JOIN thread ON thread.id = message.thread_id
                     LEFT JOIN source_item ON source_item.id = message.source_item_id"
        including changes of "message"
        counted by "SELECT max(id) - (SELECT count(*) FROM tool_call WHERE message_id IS NULL) FROM tool_call" {
        id: i64 = "tool_call.id",
        external_id: String = "tool_call.external_id",
        /// `None` until the call itself has been seen, and so are the other values that come from it or its message.
        message_id: Option<i64> = "tool_call.message_id",
        session_id: Option<i64> = "thread.session_id",
        thread_id: Option<i64> = "message.thread_id",
        turn_id: Option<i64> = "message.turn_id",
        location_id: Option<i64> = "message.location_id",
        source_id: Option<i64> = "source_item.source_id",
        skill_id: Option<i64> = "message.skill_id",
        tool_id: Option<i64> = "tool_call.tool_id",
        descriptor_id: Option<i64> = "tool_call.descriptor_id",
        started_at: Option<Timestamp> = "tool_call.started_at",
        /// `Some(false)` if the start is only the time of the record that holds the call.
        has_exact_start: Option<bool> = "tool_call.timing_source = 'exact'",
        ended_at: Option<Timestamp> = "tool_call.ended_at",
        outcome: Option<String> = "tool_call.outcome",
        result_bytes: Option<i64> = "tool_call.result_bytes",
    }

    Compaction from "compaction" joined with "JOIN thread ON thread.id = compaction.thread_id"
        counted by "SELECT count(*) FROM compaction" {
        thread_id: i64 = "compaction.thread_id",
        external_id: String = "compaction.external_id",
        session_id: i64 = "thread.session_id",
        occurred_at: Timestamp = "compaction.occurred_at",
        triggered_by: Option<String> = "compaction.triggered_by",
        tokens_before: Option<i64> = "compaction.tokens_before",
        tokens_after: Option<i64> = "compaction.tokens_after",
    }

    /// One model's part of a record. Only a session's newest record is its current total: the one with the latest
    /// message time, then the highest position. No message time counts as the oldest.
    RecordedTotal from "recorded_total" counted by "SELECT count(*) FROM recorded_total" {
        session_id: i64 = "session_id",
        source_item_id: i64 = "source_item_id",
        source_position: i64 = "source_position",
        model_id: i64 = "model_id",
        latest_message_at: Option<Timestamp> = "latest_message_at",
        /// Only what happened from then on is part of the record. `None` if that isn't known.
        starts_at: Option<Timestamp> = "starts_at",
        web_searches: i64 = "web_searches",
        input_tokens: i64 = "input_tokens",
        output_tokens: i64 = "output_tokens",
        cache_read_tokens: i64 = "cache_read_tokens",
        cache_write_tokens: i64 = "cache_write_tokens",
        /// Already counted in `cache_write_tokens`, and `None` if the record doesn't tell lifetimes apart.
        cache_write_1h_tokens: Option<i64> = "cache_write_1h_tokens",
        cost_nanodollars: Option<i64> = "cost_nanodollars",
    }
}
