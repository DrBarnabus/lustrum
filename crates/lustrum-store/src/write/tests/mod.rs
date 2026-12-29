mod apply;
mod order;
mod pricing;
mod repricing;
mod runs;
mod skipped;

use std::collections::BTreeMap;

use lustrum_model::{
    Batch, ClientRequest, Location, Message, ModelCall, ModelCallKind, Positions, Price, RequestPurpose, Session,
    Source, SourceMode, SourceState, Thread, ThreadId, ThreadKey, TokenRates, Tokens, Tool, ToolCall, ToolKind,
};
use rusqlite::{
    Connection, Row,
    types::{FromSql, Value},
};

use crate::{Store, schema, write::Caches};

const CONTENTS: &[(&str, &str)] = &[
    (
        "source_item",
        "SELECT source_item.change_number, source.name, source_item.name, parser_version, expired
         FROM source_item JOIN source ON source.id = source_id",
    ),
    (
        "project",
        "SELECT change_number, root_path, host, display_name FROM project",
    ),
    ("model", "SELECT change_number, name FROM model"),
    ("tool", "SELECT change_number, name, kind, mcp_server FROM tool"),
    ("descriptor", "SELECT change_number, value FROM descriptor"),
    (
        "location",
        "SELECT change_number, host, directory, branch, worktree FROM location",
    ),
    (
        "session",
        "SELECT session.change_number, agent_type, external_id, project.root_path, start_directory, title,
                client_version, entrypoint, first_event_at, last_event_at
         FROM session LEFT JOIN project ON project.id = project_id",
    ),
    (
        "thread",
        "SELECT thread.change_number, session.external_id, thread.external_id, thread.subagent_type, model.name,
                thread.effort, thread.depth, parent.external_id, tool_call.external_id
         FROM thread JOIN session ON session.id = thread.session_id LEFT JOIN model ON model.id = thread.model_id
         LEFT JOIN thread AS parent ON parent.id = thread.parent_thread_id
         LEFT JOIN tool_call ON tool_call.id = thread.spawning_tool_call_id",
    ),
    (
        "turn",
        "SELECT turn.change_number, session.external_id, thread.external_id, turn.external_id, started_at, started_by
         FROM turn JOIN thread ON thread.id = thread_id JOIN session ON session.id = session_id",
    ),
    (
        "turn_span",
        "SELECT turn_span.change_number, session.external_id, thread.external_id, turn.external_id,
                turn_span.external_id, ended_at, duration_ms
         FROM turn_span JOIN turn ON turn.id = turn_id JOIN thread ON thread.id = thread_id
         JOIN session ON session.id = session_id",
    ),
    (
        "message",
        "SELECT message.change_number, message.external_id, session.external_id, thread.external_id, turn.external_id,
                location.directory, location.branch, occurred_at, ended_at, stop_reason, descriptor.value,
                message.effort, context_tokens, source.name, source_item.name, source_position, purpose, request_turn
         FROM message JOIN thread ON thread.id = message.thread_id JOIN session ON session.id = session_id
         LEFT JOIN turn ON turn.id = turn_id LEFT JOIN location ON location.id = location_id
         LEFT JOIN descriptor ON descriptor.id = skill_id JOIN source_item ON source_item.id = source_item_id
         JOIN source ON source.id = source_id",
    ),
    (
        "model_call",
        "SELECT model_call.change_number, message.external_id, position, kind, model.name, speed, inference_region,
                web_searches, input_tokens, output_tokens, thinking_tokens, cache_read_tokens, cache_write_5m_tokens,
                cache_write_1h_tokens, cost_nanodollars, price.starts_at, price.origin
         FROM model_call JOIN message ON message.id = message_id LEFT JOIN model ON model.id = model_call.model_id
         LEFT JOIN price ON price.id = price_id
         WHERE NOT model_call.withdrawn",
    ),
    (
        "tool_call",
        "SELECT tool_call.change_number, tool_call.external_id, message.external_id, tool.name, descriptor.value,
                called_at, started_at, timing_source, tool_call.ended_at, outcome, input_bytes, result_bytes,
                source.name, source_item.name, tool_call.source_position
         FROM tool_call LEFT JOIN message ON message.id = message_id LEFT JOIN tool ON tool.id = tool_id
         LEFT JOIN descriptor ON descriptor.id = descriptor_id
         LEFT JOIN source_item ON source_item.id = tool_call.source_item_id LEFT JOIN source ON source.id = source_id",
    ),
    (
        "compaction",
        "SELECT compaction.change_number, session.external_id, thread.external_id, compaction.external_id, occurred_at,
                triggered_by, tokens_before, tokens_after, duration_ms
         FROM compaction JOIN thread ON thread.id = thread_id JOIN session ON session.id = session_id",
    ),
    (
        "recorded_total",
        "SELECT recorded_total.change_number, session.external_id, source.name, source_item.name, source_position,
                model.name, latest_message_at, web_searches, input_tokens, output_tokens, thinking_tokens,
                cache_read_tokens, cache_write_tokens, cache_write_5m_tokens, cache_write_1h_tokens, cost_nanodollars,
                starts_at
         FROM recorded_total JOIN session ON session.id = session_id JOIN model ON model.id = model_id
         JOIN source_item ON source_item.id = source_item_id JOIN source ON source.id = source_id",
    ),
];

type Contents = Vec<(&'static str, Vec<Value>)>;

/// Every row of every table that others copy, with natural keys in place of row IDs, and its change number.
fn numbered_contents(store: &Store) -> Vec<(i64, &'static str, Vec<Value>)> {
    let mut contents = Vec::new();
    for (table, query) in CONTENTS {
        let mut statement = store.connection.prepare_cached(query).unwrap();
        let columns = statement.column_count();
        let rows = statement
            .query_map([], |row| {
                let values = (1..columns).map(|column| row.get(column)).collect::<Result<_, _>>()?;
                Ok((row.get(0)?, *table, values))
            })
            .unwrap();
        contents.extend(rows.map(Result::unwrap));
    }
    contents
}

fn contents(store: &Store) -> Contents {
    let mut contents: Contents = numbered_contents(store)
        .into_iter()
        .map(|(_, table, values)| (table, values))
        .collect();
    contents.sort_by_cached_key(|row| format!("{row:?}"));
    contents
}

/// Every table but `write_run`, whose rows are random.
fn dump(store: &Store) -> Vec<(String, Vec<Value>)> {
    let tables: Vec<String> = column(
        store,
        "SELECT name FROM sqlite_schema WHERE type = 'table' AND name <> 'write_run' ORDER BY name",
    );
    let mut rows = Vec::new();
    for table in tables {
        let mut statement = store.connection.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let columns = statement.column_count();
        let found = statement
            .query_map([], |row| (0..columns).map(|column| row.get(column)).collect())
            .unwrap();
        rows.extend(found.map(|row| (table.clone(), row.unwrap())));
    }
    rows
}

fn value<T: FromSql>(store: &Store, query: &str) -> T {
    store.connection.query_row(query, [], |row| row.get(0)).unwrap()
}

fn column<T: FromSql>(store: &Store, query: &str) -> Vec<T> {
    let mut statement = store.connection.prepare(query).unwrap();
    let rows = statement.query_map([], |row| row.get(0)).unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

fn change_number(store: &Store) -> i64 {
    value(
        store,
        "SELECT coalesce(max(value), 0) FROM meta WHERE key = 'change_number'",
    )
}

fn source(name: &str) -> Source {
    Source {
        name: name.to_owned(),
        path: format!("/home/sam/{name}"),
        agent_type: "agent-a".to_owned(),
        mode: SourceMode::Auto,
        state: SourceState::Online,
    }
}

fn empty_store() -> Store {
    let mut connection = Connection::open_in_memory().unwrap();
    schema::migrate(&mut connection).unwrap();
    connection.set_prepared_statement_cache_capacity(128);
    let mut store = Store {
        connection,
        caches: Caches::default(),
        has_write_run: false,
    };
    for name in ["home", "work"] {
        store.register_source(&source(name)).unwrap();
    }
    store
}

fn batch(item: &str) -> Batch {
    Batch {
        source: "home".to_owned(),
        item: item.to_owned(),
        parser_version: 1,
        reading: 1,
        checkpoint: vec![1],
        ..Batch::default()
    }
}

fn main_thread(session: &str) -> ThreadKey {
    ThreadKey {
        session: session.to_owned(),
        thread: ThreadId::Main,
    }
}

fn at(position: u64) -> Positions {
    Positions {
        first: position,
        last: position,
    }
}

fn session(id: &str, last_position: u64) -> Session {
    Session {
        id: id.to_owned(),
        holds_main_thread: true,
        last_position,
        first_event_at: None,
        last_event_at: None,
        project: None,
        guessed_project: None,
        start_directory: None,
        entrypoint: None,
        title: None,
        client_version: None,
    }
}

fn thread(session: &str, id: &str) -> Thread {
    Thread {
        key: ThreadKey {
            session: session.to_owned(),
            thread: ThreadId::Subagent(id.to_owned()),
        },
        subagent_type: None,
        model: None,
        effort: None,
        depth: None,
        parent: None,
        spawning_tool_call: None,
    }
}

/// The parent of the thread and the call that started it.
fn start_of(store: &Store, thread: &str) -> (Option<String>, Option<String>) {
    let query = "SELECT parent.external_id, tool_call.external_id
                 FROM thread LEFT JOIN thread AS parent ON parent.id = thread.parent_thread_id
                 LEFT JOIN tool_call ON tool_call.id = thread.spawning_tool_call_id
                 WHERE thread.external_id = ?1";
    let read = |row: &Row<'_>| Ok((row.get(0)?, row.get(1)?));
    store.connection.query_row(query, [thread], read).unwrap()
}

fn message(id: &str, position: u64, occurred_at: i64) -> Message {
    Message {
        id: id.to_owned(),
        thread: main_thread("session-1"),
        positions: at(position),
        occurred_at,
        ended_at: occurred_at,
        turn: None,
        location: None,
        stop_reason: None,
        skill: None,
        effort: None,
        context_tokens: None,
        model_calls: Vec::new(),
        tool_calls: Vec::new(),
    }
}

fn client_request(id: &str, position: u64, started_at: i64) -> ClientRequest {
    ClientRequest {
        id: id.to_owned(),
        thread: main_thread("session-1"),
        purpose: RequestPurpose::Compaction,
        position,
        started_at,
        ended_at: started_at,
        turn: None,
        location: None,
        effort: None,
        model_calls: Vec::new(),
    }
}

fn model_call(model: &str, input: u64, output: u64) -> ModelCall {
    ModelCall {
        kind: ModelCallKind::Message,
        model: Some(model.to_owned()),
        speed: None,
        inference_region: None,
        web_searches: 0,
        tokens: Tokens {
            input,
            output,
            ..Tokens::default()
        },
    }
}

fn tool_call(id: &str, position: u64, called_at: i64) -> ToolCall {
    ToolCall {
        id: id.to_owned(),
        position,
        called_at,
        tool: Tool {
            name: "Shell".to_owned(),
            kind: ToolKind::Shell,
            mcp_server: None,
        },
        descriptor: Some("cargo build".to_owned()),
        input_bytes: Some(40),
    }
}

fn location(directory: &str, branch: &str) -> Location {
    Location {
        host: None,
        directory: directory.to_owned(),
        branch: Some(branch.to_owned()),
        worktree: None,
        guessed_worktree: None,
    }
}

const DOLLAR: u64 = 1_000_000_000;

/// 3 dollars per million input tokens and 15 per million output tokens.
fn price(model: &str, starts_at: i64) -> Price {
    Price {
        model: model.to_owned(),
        starts_at,
        rates: TokenRates {
            input: 3 * DOLLAR,
            output: 15 * DOLLAR,
            cache_read: Some(3 * DOLLAR / 10),
            cache_write_5m: Some(15 * DOLLAR / 4),
            cache_write_1h: Some(6 * DOLLAR),
        },
        long_context: None,
        web_search_nanodollars: Some(DOLLAR / 100),
        speed_multipliers: BTreeMap::new(),
        inference_region_multipliers: BTreeMap::new(),
    }
}

fn with_input(price: Price, dollars: u64) -> Price {
    Price {
        rates: TokenRates {
            input: dollars * DOLLAR,
            ..price.rates
        },
        ..price
    }
}
