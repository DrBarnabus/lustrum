use lustrum_model::{
    Batch, ClientRequest, Message, ModelCall, ModelCallKind, Outcome, Positions, Price, PriceOrigin, RecordedTotal,
    RecordedUsage, RequestPurpose, Session, Source, SourceMode, SourceState, Thread as DescribedThread, ThreadKey,
    TokenRates, Tokens,
};
use tempfile::TempDir;

use super::*;
use crate::{ReadOnlyStore, Store};

const SESSION: &str = "session-1";

struct Database {
    _folder: TempDir,
    store: Store,
    reader: ReadOnlyStore,
}

impl Database {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("store.db");
        let mut store = Store::open(&path).unwrap();
        for (name, agent_type) in [("home", "agent-a"), ("away", "agent-a"), ("other", "agent-b")] {
            let source = Source {
                name: name.to_owned(),
                path: format!("/home/sam/{name}"),
                agent_type: agent_type.to_owned(),
                mode: SourceMode::Auto,
                state: SourceState::Online,
            };
            store.register_source(&source).unwrap();
        }
        store.replace_prices(PriceOrigin::Bundled, &[price(1)]).unwrap();
        Self {
            reader: ReadOnlyStore::open(&path).unwrap(),
            store,
            _folder: folder,
        }
    }

    fn with(batches: impl IntoIterator<Item = Batch>) -> Self {
        let mut database = Self::new();
        for batch in batches {
            database.store.apply(&batch).unwrap();
        }
        database
    }

    fn session(&mut self) -> SessionDetail {
        let snapshot = self.reader.snapshot().unwrap();
        let id = snapshot.find_session(SESSION, None).unwrap().unwrap();
        snapshot.session(id).unwrap()
    }

    fn sources(&mut self) -> Vec<String> {
        let snapshot = self.reader.snapshot().unwrap();
        let id = snapshot.find_session(SESSION, None).unwrap().unwrap();
        let sources = snapshot.sources_of_session(id).unwrap().into_iter();
        sources
            .filter_map(|(name, is_present)| is_present.then_some(name))
            .collect()
    }
}

/// Of `model-a`, with a cost of so many nano-dollars for each token.
fn price(nanodollars: u64) -> Price {
    Price {
        model: "model-a".to_owned(),
        starts_at: 0,
        rates: TokenRates {
            input: nanodollars * 1_000_000,
            output: nanodollars * 1_000_000,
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

fn batch(source: &str, item: &str) -> Batch {
    Batch {
        source: source.to_owned(),
        item: item.to_owned(),
        parser_version: 1,
        sessions: vec![session(0)],
        ..Batch::default()
    }
}

fn session(last_event_at: Timestamp) -> Session {
    Session {
        id: SESSION.to_owned(),
        holds_main_thread: true,
        last_position: 0,
        first_event_at: Some(0),
        last_event_at: Some(last_event_at),
        project: None,
        guessed_project: None,
        start_directory: None,
        entrypoint: None,
        title: None,
        client_version: None,
    }
}

fn key(thread: ThreadId) -> ThreadKey {
    ThreadKey {
        session: SESSION.to_owned(),
        thread,
    }
}

fn subagent(number: u32) -> ThreadId {
    ThreadId::Subagent(format!("agent-{number}"))
}

/// Uses 10 tokens of `model-a`.
fn message(id: &str, thread: ThreadId, occurred_at: Timestamp) -> Message {
    Message {
        id: id.to_owned(),
        thread: key(thread),
        positions: Positions { first: 0, last: 0 },
        occurred_at,
        ended_at: occurred_at,
        turn: None,
        location: None,
        stop_reason: None,
        skill: None,
        effort: None,
        context_tokens: None,
        model_calls: vec![ModelCall {
            kind: ModelCallKind::Message,
            model: Some("model-a".to_owned()),
            speed: None,
            inference_region: None,
            web_searches: 0,
            tokens: Tokens {
                input: 10,
                ..Tokens::default()
            },
        }],
        tool_calls: Vec::new(),
    }
}

fn started_by(number: u32, parent: ThreadId) -> DescribedThread {
    DescribedThread {
        key: key(subagent(number)),
        subagent_type: None,
        model: None,
        effort: None,
        depth: None,
        parent: Some(parent),
        spawning_tool_call: None,
    }
}

fn recorded(position: u64, latest_message_at: Option<Timestamp>, costs: &[(&str, Option<u64>)]) -> RecordedTotal {
    let usage = costs.iter().map(|(model, cost_nanodollars)| RecordedUsage {
        model: Some((*model).to_owned()),
        web_searches: 0,
        input_tokens: 0,
        output_tokens: 0,
        thinking_tokens: None,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        cost_nanodollars: *cost_nanodollars,
    });
    RecordedTotal {
        session: SESSION.to_owned(),
        position,
        latest_message_at,
        usage: usage.collect(),
    }
}

/// The transcript of a session with one message, which ended at 100 and cost 10.
fn transcript(source: &str, recorded_totals: Vec<RecordedTotal>) -> Batch {
    Batch {
        messages: vec![message("message-1", ThreadId::Main, 100)],
        recorded_totals,
        ..batch(source, "main")
    }
}

#[test]
fn no_table_is_read_whole() {
    let database = Database::new();
    for query in [
        rows::FIND,
        rows::SOURCES,
        rows::SESSION,
        rows::TRANSCRIPT,
        rows::THREADS,
        rows::TURNS,
        rows::TURN_SPANS,
        rows::MESSAGES,
        rows::MODEL_CALLS,
        rows::TOOL_CALLS,
        rows::COMPACTIONS,
    ] {
        let mut statement = database
            .reader
            .connection
            .prepare(&format!("EXPLAIN QUERY PLAN {query}"))
            .unwrap();
        let mut steps = statement.raw_query();
        while let Some(step) = steps.next().unwrap() {
            let step: String = step.get("detail").unwrap();
            assert!(!step.starts_with("SCAN") || step == "SCAN newest", "{step}: {query}");
        }
    }
}

#[test]
fn a_session_can_be_read_while_something_is_being_stored() {
    let mut database = Database::with([transcript("home", Vec::new())]);
    let import = database.store.connection.unchecked_transaction().unwrap();
    import.execute("UPDATE session SET title = 'unfinished'", []).unwrap();

    let snapshot = database.reader.snapshot().unwrap();
    let id = snapshot.find_session(SESSION, None).unwrap().unwrap();
    let session = snapshot.session(id).unwrap();

    assert_eq!((session.summary.title, session.threads.len()), (None, 1));
    drop(snapshot);
    import.commit().unwrap();
}

#[test]
fn an_id_is_enough_unless_two_agents_use_it() {
    let later = Batch {
        sessions: vec![session(50)],
        ..batch("other", "main")
    };
    let mut database = Database::with([batch("home", "main"), later]);
    let snapshot = database.reader.snapshot().unwrap();
    let agent_of = |agent_type: Option<&str>| {
        let id = snapshot.find_session(SESSION, agent_type).unwrap()?;
        Some(snapshot.session(id).unwrap().summary.session.agent_type)
    };

    assert_eq!(agent_of(None).as_deref(), Some("agent-b"));
    assert_eq!(agent_of(Some("agent-a")).as_deref(), Some("agent-a"));
    assert_eq!(agent_of(Some("agent-c")), None);
    assert_eq!(snapshot.find_session("session-2", None).unwrap(), None);
}

#[test]
fn the_transcript_is_one_that_is_still_there() {
    let away = Batch {
        sessions: vec![session(200)],
        messages: vec![message("message-2", ThreadId::Main, 200)],
        ..batch("away", "projects/main")
    };
    let of_subagent = Batch {
        sessions: vec![Session {
            holds_main_thread: false,
            ..session(300)
        }],
        messages: vec![message("message-3", subagent(1), 300)],
        ..batch("home", "of-subagent")
    };
    let mut database = Database::with([transcript("home", Vec::new()), away, of_subagent]);
    let location = |database: &mut Database| {
        let found = database.session().transcript.unwrap();
        (found.source, found.path, found.expired)
    };
    let path = |source: &str, names: &[&str]| {
        let mut path = Path::new(&format!("/home/sam/{source}")).to_owned();
        path.extend(names);
        path.display().to_string()
    };
    let in_home = path("home", &["main"]);
    let in_away = path("away", &["projects", "main"]);

    assert_eq!(location(&mut database), ("away".to_owned(), in_away.clone(), false));
    assert_eq!(database.sources(), ["away", "home"]);
    database.store.mark_expired("away", ["projects/main"]).unwrap();
    assert_eq!(location(&mut database), ("home".to_owned(), in_home, false));
    assert_eq!(database.sources(), ["home"]);
    database.store.mark_expired("home", ["main", "of-subagent"]).unwrap();
    assert_eq!(location(&mut database), ("away".to_owned(), in_away, true));
    assert!(database.sources().is_empty());
}

#[test]
fn a_copy_that_owns_no_message_is_the_transcript_once_the_other_is_gone() {
    let mut database = Database::with([transcript("away", Vec::new()), transcript("home", Vec::new())]);
    let source = |database: &mut Database| {
        let found = database.session().transcript.unwrap();
        (found.source, found.expired)
    };

    assert_eq!(source(&mut database), ("away".to_owned(), false));
    database.store.mark_expired("away", ["main"]).unwrap();
    assert_eq!(source(&mut database), ("home".to_owned(), false));
}

#[test]
fn what_a_source_held_expires_once_nobody_follows_it() {
    let mut database = Database::with([transcript("home", Vec::new()), transcript("away", Vec::new())]);
    database.store.expire_other_sources(&["home", "away"]).unwrap();
    assert_eq!(database.sources(), ["away", "home"]);

    database.store.expire_other_sources(&["away", "new"]).unwrap();

    assert_eq!(database.sources(), ["away"]);
    assert_eq!(database.session().transcript.unwrap().source, "away");
    let last_change = database.store.last_change().unwrap();
    database.store.expire_other_sources(&["away", "new"]).unwrap();
    assert_eq!(database.store.last_change().unwrap(), last_change);
}

#[test]
fn a_session_without_a_message_has_nothing_but_a_description() {
    let mut database = Database::with([batch("home", "main")]);
    let session = database.session();
    assert_eq!(session.summary.usage, Usage::ZERO);
    assert_eq!((session.tools, session.threads), (Vec::new(), Vec::new()));
}

#[test]
fn the_model_of_a_thread_is_the_last_known_one_that_wrote_its_messages() {
    let call = |kind, model: Option<&str>| ModelCall {
        kind,
        model: model.map(str::to_owned),
        speed: None,
        inference_region: None,
        web_searches: 0,
        tokens: Tokens::default(),
    };
    let with_calls = |id, occurred_at, model_calls| Message {
        model_calls,
        ..message(id, ThreadId::Main, occurred_at)
    };
    let by_advisor = call(ModelCallKind::Advisor, Some("model-c"));
    let mut database = Database::with([Batch {
        messages: vec![
            with_calls("message-1", 1, vec![call(ModelCallKind::Message, Some("model-a"))]),
            with_calls(
                "message-2",
                2,
                vec![call(ModelCallKind::Message, Some("model-b")), by_advisor],
            ),
            with_calls("message-3", 3, vec![call(ModelCallKind::Message, None)]),
        ],
        ..batch("home", "main")
    }]);

    assert_eq!(database.session().threads[0].model.as_deref(), Some("model-b"));
}

#[test]
fn subagents_that_are_each_others_parent_are_counted_once() {
    let mut database = Database::with([Batch {
        threads: vec![
            started_by(1, subagent(2)),
            started_by(2, subagent(1)),
            started_by(3, subagent(1)),
            started_by(4, subagent(4)),
        ],
        messages: (1..=4)
            .map(|number| message(&format!("message-{number}"), subagent(number), number.into()))
            .collect(),
        ..batch("home", "main")
    }]);

    let session = database.session();

    let tokens = session.threads.iter().map(|thread| {
        let tokens = thread.usage_with_subagents.tokens.total();
        (thread.parent.clone(), tokens)
    });
    let expected = [
        (Some(subagent(2)), 30),
        (Some(subagent(1)), 30),
        (Some(subagent(1)), 10),
        (None, 10),
    ];
    assert_eq!(tokens.collect::<Vec<_>>(), expected);
}

#[test]
fn what_is_unattributed_is_known_only_from_a_current_total() {
    let both = [("model-a", Some(20)), ("model-b", Some(5))];
    let some = [("model-a", Some(20)), ("model-b", None)];
    for (totals, expected) in [
        (vec![], None),
        (vec![recorded(1, Some(100), &both)], Some(15)),
        (vec![recorded(1, Some(100), &both[..1])], Some(10)),
        (vec![recorded(1, Some(100), &[("model-a", Some(4))])], Some(-6)),
        (vec![recorded(1, Some(100), &some)], None),
        // A message ended later than the latest that it covers.
        (vec![recorded(1, Some(99), &both)], None),
        (vec![recorded(1, None, &both)], None),
        // The newest counts: the latest message time, then the position.
        (
            vec![
                recorded(3, Some(99), &some),
                recorded(2, Some(100), &both),
                recorded(1, Some(100), &some),
            ],
            Some(15),
        ),
    ] {
        let mut database = Database::with([transcript("home", totals.clone())]);
        assert_eq!(database.session().unattributed_nanodollars, expected, "{totals:?}");
    }
}

#[test]
fn a_total_that_two_sources_have_counts_once() {
    let total = || vec![recorded(1, Some(100), &[("model-a", Some(25))])];
    let mut database = Database::with([transcript("home", total()), transcript("away", total())]);
    assert_eq!(database.session().unattributed_nanodollars, Some(15));
}

#[test]
fn nothing_is_unattributed_as_long_as_a_cost_is_not_comparable() {
    let total = || vec![recorded(1, Some(100), &[("model-a", Some(25))])];
    let mut database = Database::with([transcript("home", total())]);
    database
        .store
        .replace_prices(PriceOrigin::Override, &[price(3)])
        .unwrap();
    assert_eq!(database.session().unattributed_nanodollars, None);
    database.store.replace_prices(PriceOrigin::Override, &[]).unwrap();
    assert_eq!(database.session().unattributed_nanodollars, Some(15));
    database.store.replace_prices(PriceOrigin::Bundled, &[]).unwrap();
    assert_eq!(database.session().unattributed_nanodollars, None);
}

#[test]
fn nothing_is_unattributed_once_a_client_request_came_after_the_total() {
    let mut transcript = transcript("home", vec![recorded(1, Some(100), &[("model-a", Some(25))])]);
    transcript.client_requests.push(ClientRequest {
        id: "request-1".to_owned(),
        thread: key(ThreadId::Main),
        purpose: RequestPurpose::Compaction,
        position: 0,
        started_at: 90,
        ended_at: 101,
        turn: None,
        location: None,
        effort: None,
        model_calls: Vec::new(),
    });
    let mut database = Database::with([transcript]);
    assert_eq!(database.session().unattributed_nanodollars, None);
}

#[test]
fn the_calls_that_tell_most_are_listed() {
    let call = |id: &str, elapsed_ms: i64, outcome, result_bytes| {
        let call = ToolCallDetail {
            id: id.to_owned(),
            tool: "Shell".to_owned(),
            descriptor: None,
            started_at: 0,
            has_exact_start: false,
            ended_at: Some(elapsed_ms),
            outcome,
            input_bytes: None,
            result_bytes: Some(result_bytes),
        };
        (1, call)
    };
    let succeeded = Some(Outcome::Succeeded);
    let calls = vec![
        call("short", 1, succeeded, 1),
        call("large", 2, succeeded, 900),
        call("denied", 1_000, Some(Outcome::Denied), 2),
        call("long", 500, succeeded, 3),
        call("unfinished", 0, None, 0),
        call("larger", 3, succeeded, 901),
    ];
    let ids = |most| {
        let listed = most_telling(calls.clone(), most).into_iter();
        listed.map(|(_, call)| call.id).collect::<Vec<_>>()
    };

    assert_eq!(ids(4), ["large", "long", "unfinished", "larger"]);
    assert_eq!(ids(2), ["unfinished", "larger"]);
    assert_eq!(ids(6).len(), 6);

    let alike = [
        call("first", 5, succeeded, 5),
        call("second", 5, succeeded, 5),
        call("third", 5, succeeded, 5),
    ];
    assert_eq!(most_telling(alike.to_vec(), 2), alike[..2]);
}
