use lustrum_model::{
    Batch, ClientRequest, Compaction, Evidence, FindSessionsRequest, Finding, FoundSession, LongContext, Message,
    ModelCall, ModelCallKind, Outcome, Positions, Price, PriceOrigin, Project, RecordedTotal, RecordedUsage,
    RequestPurpose, Session, SessionKey, Source, SourceMode, SourceState, Thread as DescribedThread, ThreadKey,
    TokenRates, Tokens, ToolCall, ToolKind, ToolResult, ToolStart, Turn as DescribedTurn, TurnSpan,
};
use proptest::{collection::vec, prelude::*};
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
        starts_at: None,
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

fn spans(spans: &[(Timestamp, Timestamp)]) -> Vec<TimeSpan> {
    let spans = spans.iter();
    spans.map(|&(start, end)| TimeSpan { start, end }).collect()
}

#[test]
fn a_thread_says_when_it_worked() {
    const MINUTE: Timestamp = 60_000;
    let wrote = |id: &str, thread: ThreadId, from: Timestamp, to: Timestamp| Message {
        ended_at: to * MINUTE,
        ..message(id, thread, from * MINUTE)
    };
    let mut database = Database::with([Batch {
        threads: vec![started_by(1, ThreadId::Main), started_by(2, ThreadId::Main)],
        messages: vec![
            wrote("message-1", ThreadId::Main, 0, 2),
            wrote("message-2", ThreadId::Main, 4, 5),
            wrote("message-3", ThreadId::Main, 30, 31),
            wrote("message-4", subagent(1), 10, 13),
        ],
        ..batch("home", "main")
    }]);

    let threads = database.session().threads;

    let worked: Vec<_> = threads
        .into_iter()
        .map(|thread| (thread.thread, thread.worked))
        .collect();
    assert_eq!(
        worked,
        [
            (ThreadId::Main, spans(&[(0, 5 * MINUTE), (30 * MINUTE, 31 * MINUTE)])),
            (subagent(1), spans(&[(10 * MINUTE, 13 * MINUTE)])),
            (subagent(2), Vec::new()),
        ]
    );
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn the_times_worked_are_in_order_apart_and_add_up_to_the_active_time(
        messages in vec((0_u32..3, proptest::option::of(0_u32..3), 0_i64..3_600_000, 0_i64..900_000), 1..25),
        durations in vec((0_u32..3, 0_i64..3_600_000, 0_u64..900_000), 0..6),
    ) {
        let thread = |number| if number == 0 { ThreadId::Main } else { subagent(number) };
        let turn_id = |number: u32| format!("turn-{number}");
        let messages = messages.into_iter().enumerate().map(|(index, (number, turn, from, length))| Message {
            ended_at: from + length,
            turn: turn.map(turn_id),
            ..message(&format!("message-{index}"), thread(number), from)
        });
        let turns = (0..3).map(|number| DescribedTurn {
            thread: key(ThreadId::Main),
            id: turn_id(number),
            started_at: Some(i64::from(number) * 1_000_000),
            started_by: None,
        });
        let durations = durations.into_iter().enumerate().map(|(index, (turn, ended_at, duration_ms))| TurnSpan {
            thread: key(ThreadId::Main),
            turn: turn_id(turn),
            id: format!("span-{index}"),
            ended_at,
            duration_ms,
        });
        let mut database = Database::with([Batch {
            threads: vec![started_by(1, ThreadId::Main), started_by(2, ThreadId::Main)],
            turns: turns.collect(),
            turn_spans: durations.collect(),
            messages: messages.collect(),
            ..batch("home", "main")
        }]);

        for thread in database.session().threads {
            prop_assert!(thread.worked.iter().all(|span| span.start < span.end));
            prop_assert!(thread.worked.windows(2).all(|pair| pair[0].end < pair[1].start));
            let total: i64 = thread.worked.iter().map(|span| span.end - span.start).sum();
            prop_assert_eq!(u64::try_from(total).ok(), Some(thread.active_ms));
        }
    }
}

/// A session of the source's agent with one message.
fn with_message(source: &str, described: Session) -> Batch {
    let id = format!("{source}-{}", described.id);
    let mut message = message(&id, ThreadId::Main, 0);
    message.thread.session.clone_from(&described.id);
    Batch {
        sessions: vec![described],
        messages: vec![message],
        ..batch(source, &id)
    }
}

/// One session for each, which did something for the last time at the given moment.
fn titled(sessions: &[(&str, Option<&str>, Option<Timestamp>)]) -> Database {
    Database::with(sessions.iter().map(|&(id, title, last_event_at)| {
        let described = Session {
            id: id.to_owned(),
            title: title.map(str::to_owned),
            first_event_at: last_event_at.map(|_| 0),
            last_event_at,
            ..session(0)
        };
        with_message("home", described)
    }))
}

fn found(database: &mut Database, text: &str, limit: u32) -> Vec<String> {
    let request = FindSessionsRequest {
        text: text.to_owned(),
        limit,
    };
    let found = database.reader.snapshot().unwrap().find_sessions(&request).unwrap();
    found.into_iter().map(|found| found.session.id).collect()
}

#[test]
fn the_latest_sessions_come_first_and_those_without_a_title_only_without_a_text() {
    let mut database = titled(&[
        ("old", Some("Pears"), Some(10)),
        ("untitled", None, Some(30)),
        ("new", Some("More pears"), Some(20)),
        ("never", Some("Pears to come"), None),
    ]);

    assert_eq!(found(&mut database, "", 10), ["untitled", "new", "old", "never"]);
    assert_eq!(found(&mut database, "pears", 10), ["new", "old", "never"]);
    assert_eq!(found(&mut database, "pears", 2), ["new", "old"]);
    assert_eq!(found(&mut database, "", 0), [""; 0]);
    assert_eq!(found(&mut database, "plums", 10), [""; 0]);
}

#[test]
fn case_is_ignored_in_every_alphabet_and_no_character_is_special() {
    let mut database = titled(&[
        ("french", Some("\u{c9}lagage"), Some(1)),
        ("german", Some("Stra\u{df}e"), Some(2)),
        ("greek", Some("\u{39f}\u{394}\u{39f}\u{3a3}"), Some(3)),
        ("percent", Some("100% done"), Some(4)),
        ("underscore", Some("a_b"), Some(5)),
        ("backslash", Some("C:\\pears"), Some(6)),
        ("plain", Some("1000 axb"), Some(7)),
    ]);

    for (text, expected) in [
        ("\u{e9}LAG", "french"),
        ("STRASSE", "german"),
        ("\u{3bf}\u{3b4}\u{3bf}\u{3c3}", "greek"),
        ("100%", "percent"),
        ("%", "percent"),
        ("_", "underscore"),
        ("a_b", "underscore"),
        ("\\", "backslash"),
    ] {
        assert_eq!(found(&mut database, text, 10), [expected], "{text}");
    }
}

#[test]
fn a_session_without_a_message_is_not_found() {
    let described = |id: &str| Session {
        id: id.to_owned(),
        title: Some("Pears".to_owned()),
        ..session(0)
    };
    let mut request_only = with_message("home", described("only-a-request"));
    let thread = request_only.messages.remove(0).thread;
    request_only.client_requests = vec![ClientRequest {
        id: "request-1".to_owned(),
        thread,
        purpose: RequestPurpose::Other,
        position: 0,
        started_at: 0,
        ended_at: 0,
        turn: None,
        location: None,
        effort: None,
        model_calls: Vec::new(),
    }];
    let title_only = Batch {
        sessions: vec![described("only-a-title")],
        ..batch("home", "only-a-title")
    };
    let mut database = Database::with([title_only, request_only]);

    for text in ["", "pears"] {
        assert_eq!(found(&mut database, text, 10), ["only-a-request"], "{text}");
    }
}

#[test]
fn sessions_that_ended_at_the_same_time_are_ordered_by_when_they_began_and_their_names() {
    let described = |id: &str, first_event_at| Session {
        id: id.to_owned(),
        first_event_at: Some(first_event_at),
        ..session(100)
    };
    let mut database = Database::with([
        with_message("other", described("apple", 10)),
        with_message("home", described("pear", 10)),
        with_message("home", described("apple", 10)),
        with_message("home", described("quince", 20)),
    ]);
    let request = FindSessionsRequest {
        text: String::new(),
        limit: 10,
    };

    let found = database.reader.snapshot().unwrap().find_sessions(&request).unwrap();

    let found: Vec<_> = found
        .into_iter()
        .map(|found| (found.session.id, found.session.agent_type))
        .collect();
    let expected = [
        ("quince", "agent-a"),
        ("apple", "agent-a"),
        ("apple", "agent-b"),
        ("pear", "agent-a"),
    ];
    assert_eq!(
        found,
        expected.map(|(id, agent_type)| (id.to_owned(), agent_type.to_owned()))
    );
}

#[test]
fn a_found_session_has_what_opens_it() {
    let project = Project {
        root_path: "/home/sam/orchard".to_owned(),
        host: Some("pi".to_owned()),
        display_name: "orchard".to_owned(),
    };
    let described = Session {
        title: Some("Pears".to_owned()),
        project: Some(project.clone()),
        ..session(50)
    };
    let mut database = Database::with([with_message("home", described)]);
    let request = FindSessionsRequest {
        text: String::new(),
        limit: 1,
    };

    let found = database.reader.snapshot().unwrap().find_sessions(&request).unwrap();

    let expected = FoundSession {
        session: SessionKey {
            agent_type: "agent-a".to_owned(),
            id: SESSION.to_owned(),
        },
        title: Some("Pears".to_owned()),
        project: Some(project),
        started_at: Some(0),
        ended_at: Some(50),
    };
    assert_eq!(found, [expected]);
}

#[test]
fn no_table_is_read_whole() {
    let database = Database::new();
    for query in [
        rows::FIND,
        rows::SOURCES,
        rows::SESSION,
        rows::SESSION_NAME,
        rows::THREAD_NAMES,
        rows::SUBAGENT_TYPE,
        rows::TRANSCRIPT,
        rows::THREADS,
        rows::TURNS,
        rows::TURN_SPANS,
        rows::MESSAGES,
        rows::MODEL_CALLS,
        rows::STEPS_OF_MESSAGE,
        rows::TOOL_CALLS,
        rows::COMPACTIONS,
        rows::HAS_MESSAGES,
    ] {
        let mut statement = database
            .reader
            .connection
            .prepare(&format!("EXPLAIN QUERY PLAN {query}"))
            .unwrap();
        let mut steps = statement.raw_query();
        while let Some(step) = steps.next().unwrap() {
            let step: String = step.get("detail").unwrap();
            assert!(
                !step.starts_with("SCAN") || step == "SCAN newest" || step == "SCAN CONSTANT ROW",
                "{step}: {query}"
            );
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
fn a_session_is_named_by_its_own_agent_with_the_subagents_that_are_asked_for() {
    let titled = |name: &str, title: &str, subagent_type: &str| Batch {
        sessions: vec![Session {
            title: Some(title.to_owned()),
            ..session(50)
        }],
        threads: vec![DescribedThread {
            subagent_type: Some(subagent_type.to_owned()),
            ..started_by(1, ThreadId::Main)
        }],
        messages: vec![message(&format!("message-{name}"), subagent(2), 50)],
        ..batch(name, "main")
    };
    let mut database = Database::with([
        titled("home", "Fix the till", "explore"),
        titled("other", "Prune the pears", "plan"),
    ]);
    let snapshot = database.reader.snapshot().unwrap();
    let named = |agent_type: &str, subagents: &[&'static str]| {
        let key = SessionKey {
            agent_type: agent_type.to_owned(),
            id: SESSION.to_owned(),
        };
        let named = snapshot.named_session(&key, subagents.iter().copied()).ok()?;
        assert_eq!(named.session, key);
        let types = named.subagents.into_iter().map(|subagent| subagent.subagent_type);
        Some((named.title?, types.collect::<Vec<_>>()))
    };

    assert_eq!(named("agent-a", &[]), Some(("Fix the till".to_owned(), vec![])));
    assert_eq!(
        named("agent-b", &["agent-1", "agent-2"]),
        Some(("Prune the pears".to_owned(), vec![Some("plan".to_owned()), None]))
    );
    assert_eq!(named("agent-c", &[]), None);
    assert_eq!(named("agent-a", &["agent-3"]), None);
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
fn the_context_has_the_size_that_the_latest_compaction_left_until_the_next_message() {
    let context_tokens = |messages: &[(Timestamp, Option<u64>)], compactions: &[(Timestamp, Option<u64>)]| {
        let messages = messages.iter().map(|&(occurred_at, context_tokens)| Message {
            context_tokens,
            ..message(&format!("at {occurred_at}"), ThreadId::Main, occurred_at)
        });
        let of_subagent = Message {
            context_tokens: Some(70_000),
            ..message("of subagent", subagent(1), 10)
        };
        let compactions = compactions.iter().map(|&(occurred_at, tokens_after)| Compaction {
            thread: key(ThreadId::Main),
            id: format!("compaction at {occurred_at}"),
            occurred_at,
            triggered_by: None,
            tokens_before: Some(160_000),
            tokens_after,
            duration_ms: None,
        });
        let session = Database::with([Batch {
            messages: messages.chain([of_subagent]).collect(),
            compactions: compactions.collect(),
            ..batch("home", "session")
        }])
        .session();
        let of_threads = session.threads.iter().map(|thread| thread.context_tokens);
        assert_eq!(of_threads.collect::<Vec<_>>(), [session.context_tokens, Some(70_000)]);
        session.context_tokens
    };
    let full = (10, Some(160_000));
    let compacted = (20, Some(30_000));

    assert_eq!(context_tokens(&[full], &[compacted]), Some(30_000));
    assert_eq!(context_tokens(&[full], &[compacted, (30, Some(25_000))]), Some(25_000));
    assert_eq!(context_tokens(&[full, (30, Some(45_000))], &[compacted]), Some(45_000));
    assert_eq!(context_tokens(&[full], &[(10, Some(30_000))]), Some(160_000));
    assert_eq!(context_tokens(&[(10, None)], &[compacted]), Some(30_000));

    assert_eq!(context_tokens(&[full], &[(20, None)]), Some(160_000));
    assert_eq!(context_tokens(&[full], &[compacted, (30, None)]), Some(30_000));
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

/// In nano-dollars, a token of `model-a` costs 3,000 as input, 300 if read from the cache, and 3,750 or 6,000 if
/// written to it.
fn cached_price() -> Price {
    Price {
        rates: TokenRates {
            input: 3_000_000_000,
            output: 15_000_000_000,
            cache_read: Some(300_000_000),
            cache_write_5m: Some(3_750_000_000),
            cache_write_1h: Some(6_000_000_000),
        },
        web_search_nanodollars: Some(10_000_000),
        ..price(1)
    }
}

/// A step with a context of 160,000 tokens, of which a quarter was read from the cache.
fn missed_step() -> ModelCall {
    ModelCall {
        kind: ModelCallKind::Message,
        model: Some("model-a".to_owned()),
        speed: None,
        inference_region: None,
        web_searches: 1,
        tokens: Tokens {
            input: 20_000,
            output: 7_000,
            thinking: None,
            cache_read: 40_000,
            cache_write_5m: 80_000,
            cache_write_1h: 20_000,
        },
    }
}

/// What that step cost above the cache-read price: 20,000 x 2,700 + 80,000 x 3,450 + 20,000 x 5,700.
const MISSED: u64 = 54_000_000 + 276_000_000 + 114_000_000;

/// The findings about the second of two messages, which has these calls.
fn findings_of(price: Price, model_calls: Vec<ModelCall>) -> Vec<Finding> {
    let mut database = Database::with([Batch {
        messages: vec![
            message("message-1", ThreadId::Main, 1),
            Message {
                model_calls,
                ..message("message-2", ThreadId::Main, 2)
            },
        ],
        ..batch("home", "main")
    }]);
    database.store.replace_prices(PriceOrigin::Bundled, &[price]).unwrap();
    database.session().findings.first
}

#[track_caller]
fn cost_of_missing(price: Price, model_calls: Vec<ModelCall>) -> Option<u64> {
    let [finding] = findings_of(price, model_calls).try_into().unwrap();
    assert_eq!(finding.involved[0].id, "message-2");
    finding.avoidable_nanodollars
}

#[test]
fn missing_the_cache_costs_what_its_tokens_cost_above_reading_them_from_it() {
    assert_eq!(cost_of_missing(cached_price(), vec![missed_step()]), Some(MISSED));

    let mut adjusted = cached_price();
    adjusted.speed_multipliers.insert("fast".to_owned(), 2_000_000);
    adjusted
        .inference_region_multipliers
        .insert("region-a".to_owned(), 1_100_000);
    let call = ModelCall {
        speed: Some("fast".to_owned()),
        inference_region: Some("region-a".to_owned()),
        ..missed_step()
    };
    assert_eq!(cost_of_missing(adjusted, vec![call]), Some(MISSED * 22 / 10));

    let mut dear_reads = cached_price();
    dear_reads.rates.cache_read = Some(9_000_000_000);
    assert_eq!(cost_of_missing(dear_reads, vec![missed_step()]), Some(0));
}

#[test]
fn a_long_context_misses_the_cache_at_its_own_prices_step_by_step() {
    let with_threshold = |threshold_tokens| Price {
        long_context: Some(LongContext {
            threshold_tokens,
            rates: TokenRates {
                input: 6_000_000_000,
                output: 1,
                cache_read: Some(600_000_000),
                cache_write_5m: Some(7_500_000_000),
                cache_write_1h: Some(12_000_000_000),
            },
        }),
        ..cached_price()
    };
    assert_eq!(
        cost_of_missing(with_threshold(160_000), vec![missed_step()]),
        Some(MISSED)
    );
    assert_eq!(
        cost_of_missing(with_threshold(159_999), vec![missed_step()]),
        Some(2 * MISSED)
    );

    // Together they have more than the threshold, but only the second has by itself.
    let mut longer = missed_step();
    longer.tokens.cache_read += 1;
    assert_eq!(
        cost_of_missing(with_threshold(160_000), vec![missed_step(), longer]),
        Some(MISSED + 2 * MISSED)
    );
}

#[test]
fn what_missing_the_cache_cost_is_rounded_once() {
    let mut price = cached_price();
    price.rates.input = 12;
    price.rates.cache_read = Some(3);
    let mut call = missed_step();
    call.tokens = Tokens {
        input: 125_000,
        ..Tokens::default()
    };
    // 1.5 less 0.375
    assert_eq!(cost_of_missing(price.clone(), vec![call.clone()]), Some(1));
    price.rates.cache_read = Some(0);
    assert_eq!(cost_of_missing(price, vec![call]), Some(2));
}

#[test]
fn a_missed_cache_without_a_known_price_is_found_without_a_cost() {
    let mut without_reads = missed_step();
    without_reads.tokens.cache_read = 0;
    let mut price = cached_price();
    price.rates.cache_read = None;
    assert_eq!(cost_of_missing(price, vec![without_reads]), None);

    let mut unpriced = missed_step();
    unpriced.model = Some("model-b".to_owned());
    assert_eq!(cost_of_missing(cached_price(), vec![unpriced.clone()]), None);
    assert_eq!(cost_of_missing(cached_price(), vec![missed_step(), unpriced]), None);

    let mut price = cached_price();
    price.web_search_nanodollars = None;
    assert_eq!(cost_of_missing(price, vec![missed_step()]), None);
}

#[test]
fn an_advisor_and_a_client_request_miss_no_cache() {
    let hit = ModelCall {
        tokens: Tokens {
            cache_read: 160_000,
            ..Tokens::default()
        },
        ..missed_step()
    };
    let by_advisor = ModelCall {
        kind: ModelCallKind::Advisor,
        ..missed_step()
    };
    assert_eq!(findings_of(cached_price(), vec![hit, by_advisor.clone()]), []);
    assert_eq!(
        cost_of_missing(cached_price(), vec![missed_step(), by_advisor]),
        Some(MISSED)
    );

    let mut database = Database::with([Batch {
        messages: vec![message("message-1", ThreadId::Main, 1)],
        client_requests: vec![ClientRequest {
            id: "request-1".to_owned(),
            thread: key(ThreadId::Main),
            purpose: RequestPurpose::Compaction,
            position: 0,
            started_at: 2,
            ended_at: 2,
            turn: None,
            location: None,
            effort: None,
            model_calls: vec![missed_step()],
        }],
        ..batch("home", "main")
    }]);
    assert_eq!(database.session().findings.first, []);
}

#[test]
fn a_step_that_a_message_turned_out_not_to_have_misses_no_cache() {
    let described = |last, model_calls| Batch {
        messages: vec![
            message("message-1", ThreadId::Main, 1),
            Message {
                positions: Positions { first: 1, last },
                model_calls,
                ..message("message-2", ThreadId::Main, 2)
            },
        ],
        ..batch("home", "main")
    };
    let mut database = Database::with([
        described(1, vec![missed_step(), missed_step()]),
        described(2, vec![missed_step()]),
    ]);
    database
        .store
        .replace_prices(PriceOrigin::Bundled, &[cached_price()])
        .unwrap();
    let withdrawn: i64 = database
        .store
        .connection
        .query_row("SELECT count(*) FROM model_call WHERE withdrawn", [], |row| row.get(0))
        .unwrap();

    let [finding] = database.session().findings.first.try_into().unwrap();

    assert_eq!((withdrawn, finding.avoidable_nanodollars), (1, Some(MISSED)));
}

#[test]
fn a_message_without_a_step_cannot_be_looked_up() {
    let mut database = Database::with([Batch {
        messages: vec![Message {
            model_calls: Vec::new(),
            ..message("message-1", ThreadId::Main, 1)
        }],
        ..batch("home", "main")
    }]);
    let snapshot = database.reader.snapshot().unwrap();
    let mut missed_caches = MissedCaches::new(&snapshot);
    for message_id in [1, 2] {
        let result = missed_caches.look_up(message_id);
        assert!(matches!(result, Err(ReadError::UnexpectedValue)), "{message_id}");
    }
}

/// Calls of a tool that follow one another, a minute apart. They end in that way after so many milliseconds.
fn calls(name: &str, kind: ToolKind, outcomes: &[(Outcome, i64)], result_bytes: u64) -> Batch {
    let ids: Vec<_> = (0..outcomes.len()).map(|number| format!("{name}-{number}")).collect();
    let starts = || (1..).map(|minute| minute * 60_000);
    let called = starts().zip(&ids).map(|(called_at, id)| ToolCall {
        id: id.clone(),
        position: 0,
        called_at,
        tool: Tool {
            name: name.to_owned(),
            kind,
            mcp_server: None,
        },
        descriptor: Some(format!("{name} pears")),
        input_bytes: None,
    });
    let started = starts().zip(&ids).map(|(started_at, id)| ToolStart {
        tool_call: id.clone(),
        started_at,
    });
    let ended = starts().zip(&ids).zip(outcomes);
    let ended = ended.map(|((started_at, id), (outcome, elapsed_ms))| ToolResult {
        tool_call: id.clone(),
        ended_at: started_at + elapsed_ms,
        outcome: *outcome,
        result_bytes: Some(result_bytes),
    });
    Batch {
        messages: vec![Message {
            tool_calls: called.collect(),
            ..message(&format!("message-of-{name}"), ThreadId::Main, 1)
        }],
        tool_starts: started.collect(),
        tool_results: ended.collect(),
        ..batch("home", name)
    }
}

#[test]
fn a_session_has_what_every_rule_finds_in_it() {
    let succeeded = Outcome::Succeeded;
    let compaction = |id: &str, thread, occurred_at| Compaction {
        thread: key(thread),
        id: id.to_owned(),
        occurred_at,
        triggered_by: None,
        tokens_before: Some(160_000),
        tokens_after: None,
        duration_ms: None,
    };
    let missed = |id: &str, occurred_at| Message {
        model_calls: vec![missed_step()],
        ..message(id, subagent(1), occurred_at)
    };
    let mut database = Database::with([
        calls("Build", ToolKind::Shell, &[(Outcome::Failed, 5); 3], 1),
        calls("Read", ToolKind::FileRead, &[(succeeded, 5); 4], 1),
        calls("Fetch", ToolKind::Web, &[(succeeded, 5)], 100_001),
        calls("Test", ToolKind::Shell, &[(succeeded, 120_001)], 1),
        Batch {
            messages: vec![missed("first", 1), missed("after-compaction", 20), missed("missed", 30)],
            compactions: vec![
                compaction("compaction-1", ThreadId::Main, 5),
                compaction("compaction-2", subagent(1), 10),
            ],
            ..batch("home", "of-subagent")
        },
    ]);
    database
        .store
        .replace_prices(PriceOrigin::Bundled, &[cached_price()])
        .unwrap();

    let findings = database.session().findings;

    let evidence: Vec<_> = findings.first.iter().map(|finding| finding.evidence.clone()).collect();
    let expected = [
        Evidence::LowCacheHit {
            messages: 1,
            cache_read_tokens: 40_000,
            uncached_tokens: 120_000,
            after_5m_lifetime: 0,
            after_1h_lifetime: 0,
        },
        Evidence::RepeatedRead {
            path: "Read pears".to_owned(),
            reads: 4,
            result_bytes: 1,
        },
        Evidence::RepeatedFailure {
            tool: "Build".to_owned(),
            descriptor: Some("Build pears".to_owned()),
            failures: 3,
        },
        Evidence::ContextPressure {
            compactions: 2,
            in_subagents: 1,
            largest_tokens_before: Some(160_000),
        },
        Evidence::OversizedResult {
            tool: "Fetch".to_owned(),
            results: 1,
            largest_bytes: 100_001,
            total_bytes: 100_001,
        },
        Evidence::SlowTool {
            tool: "Test".to_owned(),
            descriptor: Some("Test pears".to_owned()),
            calls: 1,
            longest_ms: 120_001,
            total_ms: 120_001,
        },
    ];
    assert_eq!(evidence, expected);
    assert_eq!(
        (findings.total, findings.first[0].avoidable_nanodollars),
        (6, Some(MISSED))
    );
    assert_eq!(findings.first[0].thread, Some(subagent(1)));
    let involved = findings.first.iter().flat_map(|finding| &finding.involved);
    let involved: Vec<_> = involved.map(|involved| involved.id.as_str()).collect();
    assert_eq!(
        involved,
        [
            "missed",
            "Read-0",
            "Read-1",
            "Read-2",
            "Read-3",
            "Build-0",
            "Build-1",
            "Build-2",
            "compaction-1",
            "compaction-2",
            "Fetch-0",
            "Test-0",
        ]
    );
}

#[test]
fn calls_that_start_at_the_same_moment_follow_one_another_as_in_their_message() {
    let (failed, succeeded) = ((Outcome::Failed, 5), (Outcome::Succeeded, 5));
    for (outcomes, count) in [
        ([failed, failed, failed, succeeded], 1),
        ([failed, failed, succeeded, failed], 0),
    ] {
        let mut batch = calls("Build", ToolKind::Shell, &outcomes, 1);
        for call in &mut batch.messages[0].tool_calls {
            call.called_at = 60_000;
        }
        for start in &mut batch.tool_starts {
            start.started_at = 60_000;
        }
        for result in &mut batch.tool_results {
            result.ended_at = 60_005;
        }
        let findings = Database::with([batch]).session().findings.first;
        assert_eq!(findings.len(), count);
        for finding in findings {
            let ids = finding.involved.iter().map(|involved| involved.id.as_str());
            assert_eq!(ids.collect::<Vec<_>>(), ["Build-0", "Build-1", "Build-2"]);
        }
    }
}

#[test]
fn a_session_with_very_many_findings_says_how_many_there_are() {
    let names: Vec<_> = (0..101).map(|number| format!("Build-{number}")).collect();
    let failed = names
        .iter()
        .map(|name| calls(name, ToolKind::Shell, &[(Outcome::Failed, 5); 3], 1));
    let findings = Database::with(failed).session().findings;
    assert_eq!((findings.total, findings.first.len()), (101, 100));
}
