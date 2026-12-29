use std::{collections::BTreeMap, fs, path::PathBuf};

use lustrum_model::{
    Batch, ClientRequest, FilterOptions, Location, Message, ModelCall, ModelCallKind, Positions, Price, PriceOrigin,
    RecordedTotal, RecordedUsage, RequestPurpose, Session, Source, SourceMode, SourceState, StartedBy, ThreadId,
    ThreadKey, TokenRates, Tokens, Tool, ToolCall, ToolKind, ToolStart, Turn, WorktreeOption,
};
use rusqlite::{params_from_iter, types::Null};
use tempfile::TempDir;

use super::*;
use crate::Store;

struct Database {
    folder: TempDir,
    path: PathBuf,
}

impl Database {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("store.db");
        drop(Store::open(&path).unwrap());
        Self { folder, path }
    }

    /// Opens the database, writes to it and closes it.
    fn write(&self, title: &str) {
        let mut store = Store::open(&self.path).unwrap();
        name_session(&mut store, title);
    }

    fn position(&self) -> Position {
        self.reader().snapshot().unwrap().position()
    }

    fn includes(&self, position: Position) -> bool {
        self.reader().snapshot().unwrap().includes(position).unwrap()
    }

    fn reader(&self) -> ReadOnlyStore {
        ReadOnlyStore::open(&self.path).unwrap()
    }

    fn back_up(&self) {
        fs::copy(&self.path, self.folder.path().join("backup")).unwrap();
    }

    fn restore(&self) {
        fs::copy(self.folder.path().join("backup"), &self.path).unwrap();
    }
}

fn batch() -> Batch {
    Batch {
        source: "home".to_owned(),
        item: "item-1".to_owned(),
        parser_version: 1,
        ..Batch::default()
    }
}

fn apply(store: &mut Store, batch: &Batch) {
    let source = Source {
        name: "home".to_owned(),
        path: "/home/sam".to_owned(),
        agent_type: "agent-a".to_owned(),
        mode: SourceMode::Auto,
        state: SourceState::Online,
    };
    store.register_source(&source).unwrap();
    store.apply(batch).unwrap();
}

fn name_session(store: &mut Store, title: &str) {
    let session = Session {
        id: "session-1".to_owned(),
        holds_main_thread: true,
        last_position: last_change(store),
        first_event_at: None,
        last_event_at: None,
        project: None,
        guessed_project: None,
        start_directory: None,
        entrypoint: None,
        title: Some(title.to_owned()),
        client_version: None,
    };
    apply(
        store,
        &Batch {
            sessions: vec![session],
            ..batch()
        },
    );
}

fn last_change(store: &Store) -> u64 {
    let last: i64 = store
        .connection
        .query_row("SELECT coalesce(sum(value), 0) FROM meta", [], |row| row.get(0))
        .unwrap();
    last.try_into().unwrap()
}

fn message(id: &str, position: u64, calls: &[&str]) -> Message {
    let model_call = ModelCall {
        kind: ModelCallKind::Message,
        model: Some("model-a".to_owned()),
        speed: None,
        inference_region: None,
        web_searches: 0,
        tokens: Tokens::default(),
    };
    Message {
        id: id.to_owned(),
        thread: ThreadKey {
            session: "session-1".to_owned(),
            thread: ThreadId::Main,
        },
        positions: Positions {
            first: position,
            last: position,
        },
        occurred_at: 100,
        ended_at: 100,
        turn: None,
        location: None,
        stop_reason: None,
        skill: None,
        effort: None,
        context_tokens: None,
        model_calls: vec![model_call; calls.len()],
        tool_calls: calls
            .iter()
            .map(|id| ToolCall {
                id: (*id).to_owned(),
                position,
                called_at: 100,
                tool: Tool {
                    name: "Shell".to_owned(),
                    kind: ToolKind::Shell,
                    mcp_server: None,
                },
                descriptor: None,
                input_bytes: None,
            })
            .collect(),
    }
}

fn all<T: StoredRow>(snapshot: &Snapshot<'_>) -> Vec<T> {
    let mut rows = Vec::new();
    snapshot
        .all(|row| {
            rows.push(row);
            Ok::<_, ReadError>(())
        })
        .unwrap();
    rows
}

fn changed<T: StoredRow>(snapshot: &Snapshot<'_>, after: i64) -> Vec<T> {
    let mut rows = Vec::new();
    snapshot
        .changed(after, |row| {
            rows.push(row);
            Ok::<_, ReadError>(())
        })
        .unwrap();
    rows
}

#[test]
fn an_empty_database_is_at_the_start_which_every_database_includes() {
    let (empty, other) = (Database::new(), Database::new());
    other.write("Fix the till");

    let start = empty.position();

    assert_eq!(
        start,
        Position {
            write_run: None,
            change_number: 0
        }
    );
    assert!(empty.includes(start) && other.includes(start));
}

#[test]
fn a_database_includes_what_it_held_before_it_was_written_to_and_opened_again() {
    let database = Database::new();
    database.write("Fix the till");
    let before = database.position();
    drop(Store::open(&database.path).unwrap());
    assert_eq!(database.position(), before);

    database.write("Mend the till");
    database.write("Replace the till");

    assert!(database.position().change_number > before.change_number);
    assert!(database.includes(before) && database.includes(database.position()));
}

#[test]
fn another_database_with_the_same_contents_is_told_apart() {
    let (one, other) = (Database::new(), Database::new());
    one.write("Fix the till");
    other.write("Fix the till");

    assert_eq!(one.position().change_number, other.position().change_number);
    assert!(!other.includes(one.position()));
}

#[test]
fn a_restored_backup_does_not_include_what_was_written_after_it() {
    let database = Database::new();
    database.write("Fix the till");
    let at_backup = database.position();
    let mut store = Store::open(&database.path).unwrap();
    name_session(&mut store, "Mend the till");
    let mid_run = database.position();
    drop(store);
    database.back_up();
    database.write("Replace the till");
    let after_backup = database.position();

    database.restore();
    assert!(database.includes(at_backup) && database.includes(mid_run));
    assert!(!database.includes(after_backup));

    for title in ["Sell the till", "Buy a till", "Paint the till"] {
        database.write(title);
    }
    assert!(database.position().change_number > after_backup.change_number);
    assert!(database.includes(at_backup) && database.includes(mid_run));
    assert!(!database.includes(after_backup));
}

#[test]
fn a_backup_made_partway_through_a_run_does_not_include_the_rest_of_it() {
    let database = Database::new();
    let mut store = Store::open(&database.path).unwrap();
    name_session(&mut store, "Fix the till");
    let at_backup = database.position();
    store
        .connection
        .execute("VACUUM INTO ?1", [database.folder.path().join("backup").to_str()])
        .unwrap();
    name_session(&mut store, "Mend the till");
    let after_backup = database.position();
    drop(store);
    assert_eq!(at_backup.write_run, after_backup.write_run);

    database.restore();
    for _ in 0..2 {
        assert!(database.includes(at_backup));
        assert!(!database.includes(after_backup));
        for title in ["Sell the till", "Buy a till"] {
            database.write(title);
        }
    }
}

#[test]
fn a_snapshot_does_not_see_later_commits() {
    let database = Database::new();
    let mut store = Store::open(&database.path).unwrap();
    name_session(&mut store, "Fix the till");
    let mut reader = database.reader();
    let snapshot = reader.snapshot().unwrap();
    let position = snapshot.position();
    let changed_at = snapshot.changed_at();
    assert_eq!(changed_at, store.last_change().unwrap().map(|change| change.stored_at));

    name_session(&mut store, "Mend the till");
    store
        .connection
        .execute("UPDATE write_run SET changed_at = changed_at + 1000", [])
        .unwrap();

    assert_eq!(snapshot.position(), position);
    assert_eq!(snapshot.changed_at(), changed_at);
    assert_eq!(snapshot.schema_version(), 2);
    let sessions: Vec<rows::Session> = all(&snapshot);
    assert_eq!(sessions[0].title.as_deref(), Some("Fix the till"));
    drop(snapshot);
    assert!(reader.snapshot().unwrap().position().change_number > position.change_number);
}

#[test]
fn a_snapshot_of_a_schema_that_changed_since_opening_is_refused() {
    let database = Database::new();
    let mut reader = database.reader();
    let writer = rusqlite::Connection::open(&database.path).unwrap();

    writer.pragma_update(None, "user_version", 3).unwrap();
    assert!(matches!(
        reader.snapshot(),
        Err(ReadError::NewerSchema { found: 3, supported: 2 })
    ));

    writer.pragma_update(None, "user_version", 0).unwrap();
    assert!(matches!(
        reader.snapshot(),
        Err(ReadError::OlderSchema { found: 0, supported: 2 })
    ));
}

#[test]
fn a_failed_query_is_reported_as_sqlites_error_without_being_quoted() {
    let database = Database::new();
    rusqlite::Connection::open(&database.path)
        .unwrap()
        .execute_batch("DROP TABLE descriptor")
        .unwrap();

    let error = database
        .reader()
        .snapshot()
        .unwrap()
        .all(|_: rows::Descriptor| Ok::<_, ReadError>(()))
        .unwrap_err();

    let ReadError::Sqlite(cause) = &error else {
        panic!("{error:?}");
    };
    let shown = format!("{error} {error:?} {cause}");
    assert!(!shown.contains("descriptor"), "{shown}");
}

#[test]
fn a_changed_message_brings_its_calls_along_once() {
    let database = Database::new();
    let mut store = Store::open(&database.path).unwrap();
    let mut first = batch();
    first.messages = vec![
        message("message-1", 0, &["call-1", "call-2"]),
        message("message-2", 1, &["call-3"]),
    ];
    apply(&mut store, &first);
    let mut reader = database.reader();
    let before = reader.snapshot().unwrap().position().change_number;

    let mut second = batch();
    second.messages = vec![Message {
        skill: Some("review".to_owned()),
        thread: ThreadKey {
            session: "session-2".to_owned(),
            thread: ThreadId::Main,
        },
        ..message("message-1", 2, &[])
    }];
    second.tool_starts = vec![ToolStart {
        tool_call: "call-1".to_owned(),
        started_at: 150,
    }];
    apply(&mut store, &second);

    let snapshot = reader.snapshot().unwrap();
    let last = snapshot.position().change_number;
    let model_calls: Vec<rows::ModelCall> = changed(&snapshot, before);
    let mut tool_calls: Vec<rows::ToolCall> = changed(&snapshot, before);
    tool_calls.sort_by_key(|call| call.id);
    assert_eq!(model_calls, all::<rows::ModelCall>(&snapshot)[..2]);
    assert_eq!(tool_calls, all::<rows::ToolCall>(&snapshot)[..2]);
    assert!(
        model_calls
            .iter()
            .all(|call| call.session_id == 2 && call.skill_id.is_some())
    );
    assert_eq!(tool_calls[0].has_exact_start, Some(true));
    assert!(changed::<rows::ModelCall>(&snapshot, last).is_empty());
}

#[test]
fn a_tool_call_that_was_only_mentioned_has_no_message() {
    let database = Database::new();
    let mut store = Store::open(&database.path).unwrap();
    let mut mentioned = batch();
    mentioned.tool_starts = vec![ToolStart {
        tool_call: "call-1".to_owned(),
        started_at: 150,
    }];
    apply(&mut store, &mentioned);

    let mut reader = database.reader();
    let calls: Vec<rows::ToolCall> = all(&reader.snapshot().unwrap());

    assert_eq!(calls.len(), 1);
    assert_eq!((calls[0].message_id, calls[0].tool_id), (None, None));
}

#[test]
fn every_number_of_a_recorded_total_and_a_call_is_read_from_its_own_column() {
    let database = Database::new();
    let mut store = Store::open(&database.path).unwrap();
    let mut work = batch();
    work.messages = vec![message("message-1", 1, &["call-1"])];
    work.messages[0].model_calls[0].web_searches = 3;
    let advisor = ModelCall {
        kind: ModelCallKind::Advisor,
        ..work.messages[0].model_calls[0].clone()
    };
    work.messages[0].model_calls.push(advisor);
    work.client_requests = vec![ClientRequest {
        id: "request-1".to_owned(),
        thread: work.messages[0].thread.clone(),
        purpose: RequestPurpose::Compaction,
        position: 5,
        started_at: 100,
        ended_at: 100,
        turn: None,
        location: None,
        effort: None,
        model_calls: vec![work.messages[0].model_calls[0].clone()],
    }];
    work.recorded_totals = vec![RecordedTotal {
        session: "session-1".to_owned(),
        position: 7,
        latest_message_at: Some(100),
        starts_at: Some(40),
        usage: vec![RecordedUsage {
            model: Some("model-a".to_owned()),
            web_searches: 1,
            input_tokens: 2,
            output_tokens: 30,
            thinking_tokens: Some(4),
            cache_read_tokens: 5,
            cache_write_tokens: 60,
            cache_write_5m_tokens: Some(7),
            cache_write_1h_tokens: Some(8),
            cost_nanodollars: Some(9),
        }],
    }];
    apply(&mut store, &work);

    let mut reader = database.reader();
    let snapshot = reader.snapshot().unwrap();

    let calls = all::<rows::ModelCall>(&snapshot);
    let calls: Vec<_> = calls
        .iter()
        .map(|call| (call.web_searches, call.is_advisor, call.is_step_of_message))
        .collect();
    assert_eq!(calls, [(3, false, true), (3, true, false), (3, false, false)]);
    assert_eq!(
        all::<rows::RecordedTotal>(&snapshot),
        [rows::RecordedTotal {
            session_id: 1,
            source_item_id: 1,
            source_position: 7,
            model_id: 1,
            latest_message_at: Some(100),
            starts_at: Some(40),
            web_searches: 1,
            input_tokens: 2,
            output_tokens: 30,
            cache_read_tokens: 5,
            cache_write_tokens: 60,
            cache_write_1h_tokens: Some(8),
            cost_nanodollars: Some(9),
        }]
    );
}

#[test]
fn what_started_a_turn_and_stopped_a_message_is_read() {
    let database = Database::new();
    let mut store = Store::open(&database.path).unwrap();
    let mut work = batch();
    work.messages = vec![
        Message {
            stop_reason: Some("done".to_owned()),
            ..message("message-1", 1, &[])
        },
        message("message-2", 2, &[]),
    ];
    let turn = |id: &str, started_by| Turn {
        thread: work.messages[0].thread.clone(),
        id: id.to_owned(),
        started_at: None,
        started_by,
    };
    work.turns = vec![turn("turn-1", Some(StartedBy::Sdk)), turn("turn-2", None)];
    apply(&mut store, &work);

    let mut reader = database.reader();
    let snapshot = reader.snapshot().unwrap();

    let stops = all::<rows::MessageStop>(&snapshot);
    let stops: Vec<_> = stops.iter().map(|stop| stop.stop_reason.as_deref()).collect();
    assert_eq!(stops, [Some("done"), None]);
    let turns = all::<rows::Turn>(&snapshot);
    let turns: Vec<_> = turns.iter().map(|turn| turn.started_by.as_deref()).collect();
    assert_eq!(turns, [Some("sdk"), None]);
}

#[test]
fn a_client_request_is_no_message_but_its_calls_are_read() {
    let database = Database::new();
    let mut store = Store::open(&database.path).unwrap();
    let request = ClientRequest {
        id: "request-1".to_owned(),
        thread: message("message-1", 1, &[]).thread,
        purpose: RequestPurpose::WebFetch,
        position: 1,
        started_at: 100,
        ended_at: 200,
        turn: None,
        location: None,
        effort: None,
        model_calls: message("message-1", 1, &["call-1"]).model_calls,
    };
    let requests = Batch {
        client_requests: vec![request],
        ..batch()
    };
    let messages = Batch {
        messages: vec![message("message-1", 2, &["call-1"])],
        ..batch()
    };
    let mut reader = database.reader();

    apply(&mut store, &requests);
    let snapshot = reader.snapshot().unwrap();
    assert!(all::<rows::Message>(&snapshot).is_empty() && changed::<rows::Message>(&snapshot, 0).is_empty());
    assert_eq!(snapshot.count::<rows::Message>().unwrap(), Some(0));
    assert_eq!(all::<rows::ModelCall>(&snapshot).len(), 1);
    drop(snapshot);

    apply(&mut store, &messages);
    let snapshot = reader.snapshot().unwrap();
    assert_eq!(all::<rows::Message>(&snapshot).len(), 1);
    assert_eq!(all::<rows::Message>(&snapshot), changed::<rows::Message>(&snapshot, 0));
    assert_eq!(snapshot.count::<rows::Message>().unwrap(), Some(1));
    assert_eq!(all::<rows::ModelCall>(&snapshot).len(), 2);
}

fn plan(database: &Database, query: &str) -> Vec<String> {
    let reader = database.reader();
    let mut statement = reader
        .connection
        .prepare(&format!("EXPLAIN QUERY PLAN {query}"))
        .unwrap();
    let unknown = vec![Null; statement.parameter_count()];
    let steps = statement
        .query_map(params_from_iter(unknown), |row| row.get("detail"))
        .unwrap();
    steps.collect::<Result<_, _>>().unwrap()
}

#[test]
fn changes_are_read_without_scanning_a_table_that_grows() {
    let database = Database::new();
    for query in [
        changed_query::<rows::Descriptor>(),
        changed_query::<rows::Location>(),
        changed_query::<rows::Session>(),
        changed_query::<rows::Thread>(),
        changed_query::<rows::Turn>(),
        changed_query::<rows::TurnSpan>(),
        changed_query::<rows::Message>(),
        changed_query::<rows::ModelCall>(),
        changed_query::<rows::ToolCall>(),
        changed_query::<rows::Compaction>(),
        changed_query::<rows::RecordedTotal>(),
    ] {
        let plan = plan(&database, &query);
        assert!(!plan.iter().any(|step| step.starts_with("SCAN")), "{query}: {plan:?}");
    }
}

#[test]
fn whole_tables_are_read_in_the_order_they_are_stored() {
    let database = Database::new();
    for (query, table) in [
        (all_query::<rows::Message>(), "message"),
        (all_query::<rows::ModelCall>(), "model_call"),
        (all_query::<rows::ToolCall>(), "tool_call"),
    ] {
        let plan = plan(&database, &query);
        assert_eq!(plan[0], format!("SCAN {table}"), "{query}");
        assert!(
            !plan.iter().any(|step| step.contains("TEMP B-TREE")),
            "{query}: {plan:?}"
        );
    }
}

/// A session with one message for each place, given as a host, a branch and a worktree, and with calls of the given
/// models.
fn session_in(id: &str, places: &[(Option<&str>, Option<&str>, Option<&str>)], models: &[Option<&str>]) -> Batch {
    let messages = places.iter().enumerate().map(|(index, &(host, branch, worktree))| {
        let mut message = message(&format!("{id}-{index}"), index as u64, &[]);
        message.thread.session = id.to_owned();
        message.location = Some(Location {
            host: host.map(str::to_owned),
            directory: worktree.unwrap_or("/home/sam/orchard").to_owned(),
            branch: branch.map(str::to_owned),
            worktree: None,
            guessed_worktree: worktree.map(str::to_owned),
        });
        message.model_calls = models
            .iter()
            .map(|model| ModelCall {
                kind: ModelCallKind::Message,
                model: model.map(str::to_owned),
                speed: None,
                inference_region: None,
                web_searches: 0,
                tokens: Tokens::default(),
            })
            .collect();
        message
    });
    Batch {
        item: id.to_owned(),
        sessions: vec![Session {
            id: id.to_owned(),
            holds_main_thread: true,
            last_position: 0,
            first_event_at: Some(100),
            last_event_at: Some(100),
            project: None,
            guessed_project: None,
            start_directory: None,
            entrypoint: None,
            title: None,
            client_version: None,
        }],
        messages: messages.collect(),
        ..batch()
    }
}

fn price(model: &str) -> Price {
    Price {
        model: model.to_owned(),
        starts_at: 0,
        rates: TokenRates {
            input: 1,
            output: 1,
            cache_read: None,
            cache_write_5m: None,
            cache_write_1h: None,
        },
        long_context: None,
        web_search_nanodollars: None,
        speed_multipliers: BTreeMap::new(),
        inference_region_multipliers: BTreeMap::new(),
    }
}

#[test]
fn a_model_whose_only_call_was_withdrawn_is_not_offered() {
    let database = Database::new();
    let mut store = Store::open(&database.path).unwrap();
    let described = |position, models: &[Option<&str>]| {
        let mut batch = session_in("session-1", &[(None, None, None)], models);
        batch.messages[0].positions = Positions {
            first: position,
            last: position,
        };
        batch
    };

    apply(&mut store, &described(0, &[Some("model-a"), Some("model-b")]));
    apply(&mut store, &described(1, &[Some("model-a")]));

    let options = database.reader().snapshot().unwrap().filter_options().unwrap();
    assert_eq!(options.models, ["model-a"]);
}

#[test]
fn a_filter_can_choose_each_called_model_known_branch_and_worktree_once() {
    let database = Database::new();
    let mut store = Store::open(&database.path).unwrap();
    store
        .replace_prices(PriceOrigin::Bundled, &[price("model-only-priced")])
        .unwrap();
    let pears = "/home/sam/orchard/trees/pears";
    for batch in [
        session_in(
            "session-1",
            &[(None, Some("main"), None), (None, Some("Pears"), Some(pears))],
            &[Some("model-b"), Some("Model-C"), None],
        ),
        session_in(
            "session-2",
            &[
                (None, Some("main"), Some("/srv/barn")),
                (Some("pi"), Some("main"), Some(pears)),
                (None, None, None),
            ],
            &[Some("model-a"), Some("model-b")],
        ),
    ] {
        apply(&mut store, &batch);
    }

    let options = database.reader().snapshot().unwrap().filter_options().unwrap();

    let worktree = |path: &str, host: Option<&str>| WorktreeOption {
        path: path.to_owned(),
        host: host.map(str::to_owned),
    };
    assert_eq!(
        options,
        FilterOptions {
            models: ["model-a", "model-b", "Model-C"].map(str::to_owned).to_vec(),
            branches: ["main", "Pears"].map(str::to_owned).to_vec(),
            worktrees: vec![
                worktree(pears, None),
                worktree(pears, Some("pi")),
                worktree("/srv/barn", None),
            ],
        }
    );
}
