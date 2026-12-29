use lustrum_model::{
    Batch, ClientRequest, Message, ModelCall, ModelCallKind, Positions, Price, PriceOrigin, RecordedTotal,
    RecordedUsage as Usage, RequestPurpose, Source, SourceMode, SourceState, ThreadId, ThreadKey, TokenRates, Tokens,
};
use tempfile::TempDir;

use super::*;
use crate::{ReadOnlyStore, Store};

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
        let source = Source {
            name: "home".to_owned(),
            path: "/home/sam".to_owned(),
            agent_type: "agent-a".to_owned(),
            mode: SourceMode::Auto,
            state: SourceState::Online,
        };
        store.register_source(&source).unwrap();
        store
            .replace_prices(PriceOrigin::Bundled, &[price("model-a", 2), price("model-b", 2)])
            .unwrap();
        Self {
            reader: ReadOnlyStore::open(&path).unwrap(),
            store,
            _folder: folder,
        }
    }

    fn with(batch: &Batch) -> Self {
        let mut database = Self::new();
        database.store.apply(batch).unwrap();
        database
    }

    fn last_change(&self) -> i64 {
        self.store.last_change().unwrap().unwrap().number
    }

    fn sessions(&mut self, changed_after: Option<i64>) -> Vec<String> {
        let ids = self
            .reader
            .snapshot()
            .unwrap()
            .sessions_with_total(changed_after)
            .unwrap();
        let name = "SELECT external_id FROM session WHERE id = ?1";
        let names = ids.into_iter();
        let names = names.map(|id| self.store.connection.query_row(name, [id], |row| row.get(0)).unwrap());
        names.collect()
    }

    fn defect(&mut self, session: &str) -> Option<(Option<String>, Measure, u64, u64)> {
        let id = "SELECT id FROM session WHERE external_id = ?1";
        let id = self
            .store
            .connection
            .query_row(id, [session], |row| row.get(0))
            .unwrap();
        let defect = self.reader.snapshot().unwrap().defect(id).unwrap()?;
        let expected = SessionKey {
            agent_type: "agent-a".to_owned(),
            id: session.to_owned(),
        };
        assert_eq!(defect.session, expected);
        Some((defect.model, defect.measure, defect.computed, defect.recorded))
    }
}

/// Every token costs that many nano-dollars.
fn price(model: &str, nanodollars: u64) -> Price {
    let rate = nanodollars * 1_000_000;
    Price {
        model: model.to_owned(),
        starts_at: 0,
        rates: TokenRates {
            input: rate,
            output: rate,
            cache_read: Some(rate),
            cache_write_5m: Some(rate),
            cache_write_1h: Some(rate),
        },
        long_context: None,
        web_search_nanodollars: Some(0),
        speed_multipliers: BTreeMap::new(),
        inference_region_multipliers: BTreeMap::new(),
    }
}

fn call(model: &str, input: u64, output: u64) -> ModelCall {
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

fn thread(session: &str, thread: ThreadId) -> ThreadKey {
    ThreadKey {
        session: session.to_owned(),
        thread,
    }
}

fn message(session: &str, ended_at: Timestamp, model_calls: Vec<ModelCall>) -> Message {
    Message {
        id: format!("{session} {ended_at}"),
        thread: thread(session, ThreadId::Main),
        positions: Positions { first: 0, last: 1 },
        occurred_at: ended_at - 10,
        ended_at,
        turn: None,
        location: None,
        stop_reason: None,
        skill: None,
        effort: None,
        context_tokens: None,
        model_calls,
        tool_calls: Vec::new(),
    }
}

fn request(session: &str, started_at: Timestamp, ended_at: Timestamp, model_calls: Vec<ModelCall>) -> ClientRequest {
    ClientRequest {
        id: format!("{session} request"),
        thread: thread(session, ThreadId::Main),
        purpose: RequestPurpose::Compaction,
        position: 20,
        started_at,
        ended_at,
        turn: None,
        location: None,
        effort: None,
        model_calls,
    }
}

fn usage(model: Option<&str>, input: u64, output: u64) -> Usage {
    Usage {
        model: model.map(str::to_owned),
        web_searches: 0,
        input_tokens: input,
        output_tokens: output,
        thinking_tokens: None,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        cost_nanodollars: Some(2 * (input + output)),
    }
}

fn total(session: &str, latest_message_at: Timestamp, usage: Vec<Usage>) -> RecordedTotal {
    RecordedTotal {
        session: session.to_owned(),
        position: 10,
        latest_message_at: Some(latest_message_at),
        starts_at: None,
        usage,
    }
}

fn batch(messages: Vec<Message>, recorded_totals: Vec<RecordedTotal>) -> Batch {
    Batch {
        source: "home".to_owned(),
        item: "item-1".to_owned(),
        parser_version: 1,
        reading: 1,
        messages,
        recorded_totals,
        ..Batch::default()
    }
}

#[test]
fn a_session_that_exceeds_its_total_by_over_a_hundredth_has_a_defect() {
    for (computed, recorded, is_defect) in [(1_010, 1_000, false), (1_011, 1_000, true), (1, 0, true), (0, 9, false)] {
        let mut database = Database::with(&batch(
            vec![message("pear", 100, vec![call("model-a", computed, 0)])],
            vec![total("pear", 100, vec![usage(Some("model-a"), recorded, 0)])],
        ));

        let defect = database.defect("pear");

        let measures = [Measure::Input, Measure::CostNanodollars];
        assert_eq!(defect.is_some(), is_defect, "{computed} {recorded}");
        assert!(defect.is_none_or(|(_, measure, ..)| measures.contains(&measure)));
    }
}

#[test]
fn a_defect_shows_the_largest_excess_for_what_was_recorded() {
    let calls = vec![call("model-a", 120, 300), call("model-b", 1_000, 10)];
    let recorded = vec![usage(Some("model-a"), 100, 100), usage(Some("model-b"), 700, 10)];
    let mut database = Database::with(&batch(
        vec![message("pear", 100, calls)],
        vec![total("pear", 100, recorded)],
    ));

    assert_eq!(
        database.defect("pear"),
        Some((Some("model-a".to_owned()), Measure::Output, 300, 100))
    );
}

#[test]
fn only_a_total_that_is_current_can_show_a_defect() {
    let too_many = || vec![call("model-a", 200, 0)];
    let recorded = |at| total("pear", at, vec![usage(Some("model-a"), 100, 0)]);
    let current = batch(vec![message("pear", 100, too_many())], vec![recorded(100)]);
    // It started before the latest message of the total, and ended after it.
    let ended_later = batch(vec![message("pear", 105, too_many())], vec![recorded(100)]);
    let started_later = batch(vec![message("pear", 150, too_many())], vec![recorded(100)]);
    let without_total = batch(vec![message("pear", 100, too_many())], vec![]);
    let with_request = |started_at, ended_at| Batch {
        client_requests: vec![request("pear", started_at, ended_at, vec![call("model-a", 200, 0)])],
        ..batch(vec![message("pear", 100, vec![])], vec![recorded(100)])
    };

    for (batch, is_defect) in [
        (current, true),
        (ended_later, false),
        (started_later, false),
        (without_total, false),
        (with_request(90, 100), true),
        (with_request(90, 101), false),
        (with_request(200, 210), false),
    ] {
        assert_eq!(Database::with(&batch).defect("pear").is_some(), is_defect, "{batch:?}");
    }
}

#[test]
fn a_total_that_leaves_out_the_start_of_the_session_shows_no_defect() {
    // Messages take 10 ms.
    let of = |thread, ended_at| Message {
        id: format!("{thread:?} {ended_at}"),
        thread: self::thread("pear", thread),
        ..message("pear", ended_at, vec![call("model-a", 200, 0)])
    };
    let main = |ended_at| of(ThreadId::Main, ended_at);
    let with = |starts_at, messages| {
        let total = RecordedTotal {
            starts_at,
            ..total("pear", 100, vec![usage(Some("model-a"), 100, 0)])
        };
        batch(messages, vec![total])
    };
    let with_request = |started_at| Batch {
        client_requests: vec![request("pear", started_at, 95, vec![call("model-a", 1, 0)])],
        ..with(Some(80), vec![main(100)])
    };
    let of_another_session = message("plum", 30, vec![call("model-a", 1, 0)]);
    let without_calls = message("pear", 50, vec![]);

    for (batch, is_defect) in [
        (with(None, vec![main(50), main(100)]), true),
        (with(Some(40), vec![main(50), main(100)]), true),
        // It began before the total starts, and ended after it.
        (with(Some(41), vec![main(50), main(100)]), false),
        (with(Some(60), vec![main(50), main(100)]), false),
        (
            with(
                Some(60),
                vec![of(ThreadId::Subagent("agent-1".to_owned()), 50), main(100)],
            ),
            false,
        ),
        (with(Some(60), vec![of_another_session, main(100)]), true),
        (with(Some(60), vec![without_calls, main(100)]), true),
        (with_request(80), true),
        (with_request(79), false),
    ] {
        assert_eq!(Database::with(&batch).defect("pear").is_some(), is_defect, "{batch:?}");
    }
}

#[test]
fn a_withdrawn_call_from_before_a_total_starts_does_not_make_it_a_part() {
    let total = RecordedTotal {
        starts_at: Some(60),
        ..total("pear", 100, vec![usage(Some("model-a"), 100, 0)])
    };
    let read_with = |early_calls, version| Batch {
        parser_version: version,
        reading: version,
        ..batch(
            vec![
                message("pear", 50, early_calls),
                message("pear", 100, vec![call("model-a", 200, 0)]),
            ],
            vec![total.clone()],
        )
    };
    let mut database = Database::with(&read_with(vec![call("model-a", 1, 0)], 1));
    assert_eq!(database.defect("pear"), None);

    database.store.apply(&read_with(vec![], 2)).unwrap();

    assert!(database.defect("pear").is_some());
}

#[test]
fn a_total_that_leaves_out_the_start_of_the_session_is_told_from_an_outdated_one() {
    let recorded = |position, latest_message_at, starts_at| RecordedTotal {
        position,
        starts_at,
        ..total("pear", latest_message_at, vec![usage(Some("model-a"), 1, 0)])
    };
    let messages = || {
        [50, 100]
            .map(|at| message("pear", at, vec![call("model-a", 1, 0)]))
            .to_vec()
    };
    for (totals, is_expected) in [
        (
            vec![recorded(10, 100, Some(60))],
            (|found| matches!(found, SessionComparison::Partial)) as fn(&_) -> bool,
        ),
        (vec![recorded(10, 99, Some(60))], |found| {
            matches!(found, SessionComparison::Outdated)
        }),
        // Only the start of the newest record counts.
        (vec![recorded(10, 50, Some(0)), recorded(20, 100, Some(60))], |found| {
            matches!(found, SessionComparison::Partial)
        }),
        (vec![recorded(20, 100, Some(0)), recorded(10, 100, Some(60))], |found| {
            matches!(found, SessionComparison::Current { .. })
        }),
    ] {
        let mut database = Database::with(&batch(messages(), totals.clone()));
        let snapshot = database.reader.snapshot().unwrap();
        let [session] = Vec::from_iter(snapshot.sessions_with_total(None).unwrap())[..] else {
            panic!("{totals:?}");
        };

        let found = snapshot.compare_with_total(session).unwrap();

        assert!(is_expected(&found), "{totals:?}: {found:?}");
        assert_eq!(
            found.recorded_cost().is_some(),
            matches!(found, SessionComparison::Current { .. })
        );
    }
}

#[test]
fn of_two_copies_of_a_total_the_one_by_the_newer_parser_counts() {
    let copy = |item: &str, parser_version, recorded| Batch {
        item: item.to_owned(),
        parser_version,
        ..batch(
            vec![message("pear", 100, vec![call("model-a", 2_000, 0)])],
            vec![total("pear", 100, vec![usage(Some("model-a"), recorded, 0)])],
        )
    };
    let (older, newer) = (copy("item-1", 1, 1_000), copy("item-2", 2, 2_000));
    for batches in [[&older, &newer], [&newer, &older]] {
        let mut database = Database::new();
        for batch in batches {
            database.store.apply(batch).unwrap();
        }
        assert_eq!(database.defect("pear"), None);
    }
}

#[test]
fn a_call_without_a_model_is_only_compared_with_a_total_without_one() {
    let unnamed = || ModelCall {
        model: None,
        ..call("", 200, 0)
    };
    let calls = || vec![call("model-a", 100, 0), unnamed()];
    let of_model_a = || usage(Some("model-a"), 100, 0);
    for (recorded, defect) in [
        (vec![of_model_a()], None),
        (vec![of_model_a(), usage(None, 200, 0)], None),
        (
            vec![of_model_a(), usage(None, 100, 0)],
            Some((None, Measure::Input, 200, 100)),
        ),
    ] {
        let mut database = Database::with(&batch(
            vec![message("pear", 100, calls())],
            vec![total("pear", 100, recorded.clone())],
        ));

        assert_eq!(database.defect("pear"), defect, "{recorded:?}");
    }
}

#[test]
fn a_total_without_usage_is_compared_with_the_cost_of_the_whole_session() {
    let calls = vec![call("model-a", 60, 0), call("model-b", 60, 0)];
    let only_cost = Usage {
        cost_nanodollars: Some(200),
        ..usage(None, 0, 0)
    };
    let mut database = Database::with(&batch(
        vec![message("pear", 100, calls)],
        vec![total("pear", 100, vec![only_cost])],
    ));

    assert_eq!(
        database.defect("pear"),
        Some((None, Measure::CostNanodollars, 240, 200))
    );

    let overrides = [price("model-b", 9)];
    database
        .store
        .replace_prices(PriceOrigin::Override, &overrides)
        .unwrap();
    assert_eq!(database.defect("pear"), None);
}

#[test]
fn a_price_that_the_user_has_set_is_no_defect() {
    let messages = vec![
        message("pear", 100, vec![call("model-a", 100, 0)]),
        message("plum", 100, vec![call("model-a", 200, 0)]),
    ];
    let totals = ["pear", "plum"].map(|session| total(session, 100, vec![usage(Some("model-a"), 100, 0)]));
    let mut database = Database::with(&batch(messages, totals.to_vec()));
    let set = |database: &mut Database, prices: &[Price]| {
        database.store.replace_prices(PriceOrigin::Override, prices).unwrap();
    };
    let model_a = || Some("model-a".to_owned());
    assert_eq!(database.defect("pear"), None);

    set(&mut database, &[price("model-a", 50)]);
    assert_eq!(database.defect("pear"), None);
    assert_eq!(database.defect("plum"), Some((model_a(), Measure::Input, 200, 100)));

    // Without the override, a price that is too high is one.
    set(&mut database, &[]);
    let bundled = [price("model-a", 50)];
    database.store.replace_prices(PriceOrigin::Bundled, &bundled).unwrap();
    assert_eq!(
        database.defect("pear"),
        Some((model_a(), Measure::CostNanodollars, 5_000, 200))
    );
}

#[test]
fn only_sessions_with_a_total_that_changed_are_looked_at_again() {
    let of = |session: &str, input| message(session, 100, vec![call("model-a", input, 0)]);
    let recorded = |session: &str| total(session, 100, vec![usage(Some("model-a"), 100, 0)]);
    let mut database = Database::with(&batch(
        vec![of("fig", 1), of("pear", 1), of("plum", 1), of("quince", 1)],
        vec![recorded("fig"), recorded("pear"), recorded("plum")],
    ));
    assert_eq!(database.sessions(None), ["fig", "pear", "plum"]);
    let mut after = database.last_change();
    assert!(database.sessions(Some(after)).is_empty());

    let mut change = |batch: &Batch, expected: &[&str]| {
        database.store.apply(batch).unwrap();
        assert_eq!(database.sessions(Some(after)), expected);
        after = database.last_change();
    };
    let elsewhere = |batch| Batch {
        item: "item-2".to_owned(),
        ..batch
    };
    let later = |session: &str| message(session, 200, vec![call("model-a", 1, 0)]);
    change(
        &elsewhere(batch(vec![later("pear"), later("quince")], vec![])),
        &["pear"],
    );
    let without_calls = message("fig", 300, vec![]);
    change(&elsewhere(batch(vec![without_calls], vec![])), &["fig"]);
    change(&elsewhere(batch(vec![], vec![recorded("quince")])), &["quince"]);

    let dearer = [price("model-a", 3)];
    database.store.replace_prices(PriceOrigin::Bundled, &dearer).unwrap();
    assert_eq!(database.sessions(Some(after)), ["fig", "pear", "plum", "quince"]);
}

#[test]
fn looking_at_one_session_reads_nothing_of_the_others() {
    let mut database = Database::new();
    let snapshot = database.reader.snapshot().unwrap();
    let calls = of_session_query::<rows::ModelCall>();
    let totals = of_session_query::<rows::RecordedTotal>();

    for query in [
        &calls,
        &totals,
        ENDED_AFTER,
        USED_BEFORE,
        WITH_TOTAL,
        CHANGED_WITH_TOTAL,
    ] {
        let explained = format!("EXPLAIN QUERY PLAN {query}");
        let mut statement = snapshot.transaction.prepare(&explained).unwrap();
        let parameters = vec![1; statement.parameter_count()];
        let steps = statement
            .query_map(rusqlite::params_from_iter(parameters), |row| row.get("detail"))
            .unwrap();
        let steps: Vec<String> = steps.map(Result::unwrap).collect();
        let scans = steps
            .iter()
            .filter(|step| step.starts_with("SCAN") && *step != "SCAN CONSTANT ROW");
        assert_eq!(scans.count(), 0, "{query}: {steps:?}");
    }
}
