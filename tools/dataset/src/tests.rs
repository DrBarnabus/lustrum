use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use lustrum_model::{
    Batch, LongContext, Message, ModelCall, ModelCallKind, Outcome, Positions, Price, PriceOrigin, RequestPurpose,
    ThreadId, ThreadKey, TokenRates, Tokens,
};
use lustrum_store::Store;
use rusqlite::{Connection, types::Value};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use crate::{Batches, Error, Spec, Summary, Tally, plan::Plan, prices, proportions};

const EVENTS: u64 = 20_000;
const WRITTEN_EVENTS: u64 = 1_000;
const LIVE_DATASET_EVENTS: u64 = 100;
const LIVE_BATCHES: usize = 5_000;
const WRITTEN_LIVE_BATCHES: usize = 100;

struct Written {
    connection: Connection,
    summary: Summary,
    _folder: TempDir,
}

fn write(spec: Spec) -> Written {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("dataset.db");
    let summary = crate::write(&path, spec).unwrap();
    let connection = Connection::open(&path).unwrap();
    Written {
        connection,
        summary,
        _folder: folder,
    }
}

fn number(connection: &Connection, sql: &str) -> i64 {
    connection.query_row(sql, [], |row| row.get(0)).unwrap()
}

/// Every row of every table, without the columns of `write_run` that no seed decides.
fn contents(connection: &Connection) -> BTreeMap<String, Vec<Vec<Value>>> {
    let tables: Vec<String> = connection
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    tables
        .into_iter()
        .map(|table| {
            let columns: Vec<String> = connection
                .prepare("SELECT name FROM pragma_table_info(?1)")
                .unwrap()
                .query_map([&table], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            let columns: Vec<_> = columns
                .into_iter()
                .filter(|column| table != "write_run" || !["random_id", "changed_at"].contains(&column.as_str()))
                .collect();
            let columns = columns.join(", ");
            let mut statement = connection
                .prepare(&format!("SELECT {columns} FROM {table} ORDER BY {columns}"))
                .unwrap();
            let columns = statement.column_count();
            let rows = statement
                .query_map([], |row| (0..columns).map(|column| row.get(column)).collect())
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            (table, rows)
        })
        .collect()
}

fn tally(spec: Spec) -> Summary {
    let mut tally = Tally::default();
    crate::batches(spec).for_each(|batch| tally.add(&batch));
    tally.summary()
}

fn generated(summary: &Summary, name: &str) -> f64 {
    let row = summary.comparisons.iter().find(|row| row.name == name);
    row.unwrap_or_else(|| panic!("no row named {name}")).generated
}

fn rows_in(spec: Spec) -> BTreeMap<&'static str, usize> {
    let mut items = HashSet::new();
    let mut sessions = HashSet::new();
    let mut threads = HashSet::new();
    let mut turns = HashSet::new();
    let mut turn_spans = HashSet::new();
    let mut messages = HashSet::new();
    let mut model_calls = 0;
    let mut tool_calls = HashSet::new();
    let mut compactions = HashSet::new();
    let mut recorded = HashSet::new();
    for batch in crate::batches(spec) {
        for total in batch.recorded_totals {
            for usage in total.usage {
                recorded.insert((total.session.clone(), batch.item.clone(), total.position, usage.model));
            }
        }
        items.insert((batch.source, batch.item));
        sessions.extend(batch.sessions.into_iter().map(|session| session.id));
        threads.extend(batch.threads.into_iter().map(|thread| thread.key));
        turns.extend(batch.turns.into_iter().map(|turn| (turn.thread, turn.id)));
        for span in batch.turn_spans {
            turn_spans.insert((span.thread, span.turn, span.id));
        }
        for request in batch.client_requests {
            model_calls += request.model_calls.len();
            messages.insert(request.id);
        }
        for message in batch.messages {
            model_calls += message.model_calls.len();
            tool_calls.extend(message.tool_calls.into_iter().map(|call| call.id));
            threads.insert(message.thread);
            messages.insert(message.id);
        }
        compactions.extend(batch.compactions.into_iter().map(|one| (one.thread, one.id)));
    }
    BTreeMap::from([
        ("source", crate::sources().len()),
        ("price", crate::prices(&spec).len()),
        ("source_item", items.len()),
        ("session", sessions.len()),
        ("thread", threads.len()),
        ("turn", turns.len()),
        ("turn_span", turn_spans.len()),
        ("message", messages.len()),
        ("model_call", model_calls),
        ("tool_call", tool_calls.len()),
        ("compaction", compactions.len()),
        ("recorded_total", recorded.len()),
    ])
}

fn costs_in(spec: Spec) -> BTreeMap<String, Vec<Option<u64>>> {
    let prices = crate::prices(&spec);
    let mut calls = Vec::new();
    for batch in crate::batches(spec) {
        let messages = batch.messages.into_iter();
        calls.extend(messages.map(|message| (message.id, message.occurred_at, message.model_calls)));
        let requests = batch.client_requests.into_iter();
        calls.extend(requests.map(|request| (request.id, request.started_at, request.model_calls)));
    }
    calls
        .into_iter()
        .map(|(id, at, calls)| {
            let costs = calls.iter().map(|call| prices::cost(&prices, call, at)).collect();
            (id, costs)
        })
        .collect()
}

#[test]
fn a_written_dataset_is_whole_and_the_same_again() {
    let spec = Spec::new(8, WRITTEN_EVENTS);
    let first = write(spec);
    let again = write(spec);

    assert!(contents(&first.connection) == contents(&again.connection));
    assert_eq!(first.summary, again.summary);
    assert_eq!(first.summary, tally(spec));
    assert_eq!(
        number(&first.connection, "SELECT count(*) FROM pragma_foreign_key_check"),
        0
    );
    for (table, expected) in rows_in(spec) {
        let stored = number(&first.connection, &format!("SELECT count(*) FROM {table}"));
        assert!(stored > 0, "{table}");
        assert_eq!(stored as usize, expected, "{table}");
    }
    let mut stored: BTreeMap<String, Vec<Option<u64>>> = BTreeMap::new();
    let mut statement = first
        .connection
        .prepare(
            "SELECT external_id, cost_nanodollars FROM message JOIN model_call ON message_id = message.id
             ORDER BY external_id, position",
        )
        .unwrap();
    let mut rows = statement.query([]).unwrap();
    while let Some(row) = rows.next().unwrap() {
        let cost: Option<i64> = row.get(1).unwrap();
        let costs = stored.entry(row.get(0).unwrap()).or_default();
        costs.push(cost.map(|cost| cost as u64));
    }
    let mut expected = costs_in(spec);
    expected.retain(|_, costs| !costs.is_empty());
    assert_eq!(stored, expected);
}

#[test]
fn the_seed_decides_the_contents() {
    let batches = |seed| crate::batches(Spec::new(seed, 3_000)).collect::<Vec<_>>();
    let first = batches(1);

    assert!(first == batches(1));
    assert!(first != batches(2));
}

#[test]
fn the_event_count_is_met() {
    for events in [1, 500, EVENTS] {
        let spec = Spec::new(3, events);
        let rows = rows_in(spec);
        let summary = tally(spec);

        let made = summary.messages + summary.tool_calls;
        assert_eq!(
            (rows["message"] + rows["tool_call"]) as u64,
            made + summary.client_requests
        );
        assert!(made.abs_diff(events) <= events / 1_000, "{made} of {events}");
    }
}

#[test]
fn proportions_are_within_bounds() {
    let summary = tally(Spec::new(4, EVENTS));
    for (name, low, high) in [
        ("client requests per 1,000 messages", 1.0, 20.0),
        ("messages per main thread, mean", 30.0, 90.0),
        ("messages per subagent thread, mean", 17.0, 35.0),
        ("subagents per session, mean", 2.0, 7.0),
        ("cache read tokens, main, p50", 140_000.0, 190_000.0),
        ("output tokens, subagent, p50", 300.0, 480.0),
        ("Bash share of calls %", 73.0, 80.0),
        ("Read share of calls %", 6.5, 10.5),
        ("Bash ms p50", 450.0, 700.0),
        ("errors % of finished calls", 1.0, 2.5),
        ("denials % of errors", 22.0, 48.0),
        ("exact starts %", 5.0, 7.5),
        ("tool calls per message", 0.9, 1.3),
        ("messages by claude-opus-5-5 %", 65.0, 95.0),
        ("repeated paths in a session %", 35.0, 55.0),
        ("message gaps 1-5 s %", 30.0, 55.0),
    ] {
        let value = generated(&summary, name);
        assert!((low..=high).contains(&value), "{name}: {value}");
    }
}

#[test]
fn the_rarer_things_are_present() {
    let spec = Spec::new(5, EVENTS);
    let prices = crate::prices(&spec);
    let mut present = BTreeSet::new();
    let mut price_starts = BTreeSet::new();
    let mut calls = BTreeSet::new();
    let mut spawning = Vec::new();
    for batch in crate::batches(spec) {
        present.extend(batch.client_requests.iter().map(|request| match request.purpose {
            RequestPurpose::Compaction => "request to compact",
            RequestPurpose::WebFetch => "request to fetch",
            RequestPurpose::WebSearch => "request to search",
            RequestPurpose::Other => "unknown request",
        }));
        for message in &batch.messages {
            for call in &message.model_calls {
                let price = prices
                    .iter()
                    .filter(|price| Some(&price.model) == call.model.as_ref() && price.starts_at <= message.occurred_at)
                    .max_by_key(|price| price.starts_at);
                price_starts.extend(price.map(|price| price.starts_at));
                let tokens = call.tokens;
                let context = tokens.input + tokens.cache_read + tokens.cache_write_5m + tokens.cache_write_1h;
                let long = price.and_then(|price| price.long_context.as_ref());
                for (name, is_it) in [
                    ("fast", call.speed.as_deref() == Some("fast")),
                    ("in the US", call.inference_region.as_deref() == Some("us")),
                    ("web search", call.web_searches > 0),
                    ("unpriced", prices::cost(&prices, call, message.occurred_at).is_none()),
                    ("advisor", call.kind == ModelCallKind::Advisor),
                    ("long context", long.is_some_and(|long| context > long.threshold_tokens)),
                ] {
                    if is_it {
                        present.insert(name);
                    }
                }
            }
            if let Some(location) = &message.location {
                if location.host.as_deref() == Some("devbox") {
                    present.insert("second host");
                }
                if location.worktree.is_some() {
                    present.insert("worktree");
                }
            }
            calls.extend(message.tool_calls.iter().map(|call| call.id.clone()));
        }
        if !batch.compactions.is_empty() {
            present.insert("compaction");
        }
        if !batch.turn_spans.is_empty() {
            present.insert("turn span");
        }
        if batch
            .tool_results
            .iter()
            .any(|result| result.outcome == Outcome::Denied)
        {
            present.insert("denial");
        }
        spawning.extend(batch.threads.into_iter().filter_map(|thread| thread.spawning_tool_call));
    }
    if spawning.iter().any(|call| calls.contains(call)) {
        present.insert("spawned thread");
    }

    let expected = BTreeSet::from([
        "advisor",
        "compaction",
        "denial",
        "fast",
        "in the US",
        "long context",
        "request to compact",
        "request to fetch",
        "request to search",
        "second host",
        "spawned thread",
        "turn span",
        "unpriced",
        "web search",
        "worktree",
    ]);
    assert_eq!(present, expected);
    assert!(price_starts.len() > 1);
}

#[test]
fn times_are_in_order_and_end_by_the_end() {
    let spec = Spec::new(6, EVENTS);
    let mut seen = Seen::default();
    let mut covered = BTreeMap::new();
    let mut ended = BTreeMap::new();
    let mut requests = Vec::new();
    let mut earliest = spec.end;
    let mut latest = 0;
    for batch in crate::batches(spec) {
        seen.check(&batch);
        for total in batch.recorded_totals {
            if let Some(at) = total.latest_message_at {
                let newest = covered.entry(total.session).or_insert(at);
                *newest = at.max(*newest);
            }
        }
        for message in batch.messages {
            earliest = earliest.min(message.occurred_at);
            latest = latest.max(message.ended_at);
            let newest = ended.entry(message.thread.session).or_insert(message.ended_at);
            *newest = message.ended_at.max(*newest);
        }
        requests.extend(batch.client_requests);
        for result in batch.tool_results {
            latest = latest.max(result.ended_at);
        }
    }

    assert!(!covered.is_empty());
    for (session, at) in covered {
        assert!(ended[&session] <= at, "{session}");
    }
    assert!(!requests.is_empty());
    for request in requests {
        assert!(request.started_at <= request.ended_at && request.ended_at <= ended[&request.thread.session]);
    }
    assert!(latest <= spec.end);
    assert!(spec.end - earliest < 1_100 * 86_400_000);
}

/// By session, what each recorded total says was spent and what the messages it covers cost.
fn recorded_and_computed_costs(spec: Spec, batches: impl Iterator<Item = Batch>) -> BTreeMap<String, Vec<(u64, u64)>> {
    let prices = crate::prices(&spec);
    let mut messages: HashMap<String, HashMap<String, (i64, u64)>> = HashMap::new();
    let mut totals = Vec::new();
    let mut positions = HashSet::new();
    for batch in batches {
        for total in &batch.recorded_totals {
            let key = (
                total.session.clone(),
                batch.source.clone(),
                batch.item.clone(),
                total.position,
            );
            assert!(
                positions.insert(key),
                "two totals of {} share a position",
                total.session
            );
        }
        for message in batch.messages {
            let cost = |call| prices::cost(&prices, call, message.occurred_at);
            let cost = message.model_calls.iter().filter_map(cost).sum();
            let session = messages.entry(message.thread.session).or_default();
            session.insert(message.id, (message.ended_at, cost));
        }
        for request in batch.client_requests {
            let cost = |call| prices::cost(&prices, call, request.started_at);
            let cost = request.model_calls.iter().filter_map(cost).sum();
            let session = messages.entry(request.thread.session).or_default();
            session.insert(request.id, (request.ended_at, cost));
        }
        totals.extend(batch.recorded_totals);
    }

    let mut costs: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for total in totals {
        let recorded = total.usage.iter().filter_map(|usage| usage.cost_nanodollars).sum();
        let computed = messages[&total.session]
            .values()
            .filter(|(ended_at, _)| Some(*ended_at) <= total.latest_message_at)
            .map(|(_, cost)| cost)
            .sum();
        costs.entry(total.session).or_default().push((recorded, computed));
    }
    costs
}

#[test]
fn recorded_totals_are_a_little_above_the_computed_ones() {
    let spec = Spec::new(7, EVENTS);
    let of_dataset = recorded_and_computed_costs(spec, crate::batches(spec));
    let live = crate::live(spec).take(LIVE_BATCHES);
    let with_live = recorded_and_computed_costs(spec, crate::batches(spec).chain(live));

    for (session, costs) in &with_live {
        for &(recorded, computed) in costs {
            let most = computed + computed * 3 / 100 + 50_000_000;
            assert!(
                (computed..=most).contains(&recorded),
                "{session}: {recorded} for {computed}"
            );
        }
    }
    let count = |costs: &BTreeMap<_, Vec<_>>| costs.values().map(Vec::len).sum::<usize>();
    assert!(of_dataset.values().any(|costs| costs.len() > 1));
    assert!(count(&with_live) > count(&of_dataset) + 10);
}

#[test]
fn an_existing_file_is_left_alone() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("dataset.db");
    std::fs::write(&path, "kept").unwrap();

    let error = crate::write(&path, Spec::new(1, 100)).unwrap_err();

    assert!(matches!(error, Error::Create(_)));
    assert_eq!(std::fs::read(&path).unwrap(), b"kept");
}

/// What has been seen of each file, to hold later batches to the batch type's rules.
#[derive(Default)]
struct Seen {
    positions: BTreeMap<(String, String), u64>,
    /// Where each message got to: its last position, end, number of model calls and thread.
    messages: BTreeMap<String, (u64, i64, usize, ThreadKey)>,
    extended: usize,
    open_calls: BTreeMap<String, (String, i64)>,
    exact_starts: BTreeMap<String, i64>,
    finished_later: usize,
    threads: HashMap<ThreadKey, i64>,
}

impl Seen {
    fn check(&mut self, batch: &Batch) {
        let item = (batch.source.clone(), batch.item.clone());
        assert_eq!(batch.reading, 0);
        assert!(!batch.checkpoint.is_empty());
        let known_calls: BTreeSet<_> = self.open_calls.keys().cloned().collect();
        for message in &batch.messages {
            let now = (
                message.positions.last,
                message.ended_at,
                message.model_calls.len(),
                message.thread.clone(),
            );
            if let Some((position, ended_at, calls, thread)) = self.messages.insert(message.id.clone(), now) {
                assert!(position < message.positions.first);
                assert!(ended_at <= message.ended_at);
                assert!(calls <= message.model_calls.len());
                assert_eq!(thread, message.thread);
                self.extended += 1;
            }
            assert!(message.positions.first <= message.positions.last);
            assert!(message.occurred_at <= message.ended_at);
            if let Some(previous) = self.positions.insert(item.clone(), message.positions.last) {
                assert!(previous < message.positions.first, "positions rise");
            }
            if let Some(previous) = self.threads.insert(message.thread.clone(), message.occurred_at) {
                assert!(previous <= message.occurred_at);
            }
            let step = message
                .model_calls
                .iter()
                .rfind(|call| call.kind == ModelCallKind::Message);
            if let Some(step) = step {
                let tokens = step.tokens;
                let context = tokens.input + tokens.cache_read + tokens.cache_write_5m + tokens.cache_write_1h;
                assert_eq!(message.context_tokens, Some(context));
                assert!(tokens.thinking.unwrap_or_default() <= tokens.output);
                assert!(context <= proportions::MOST_CONTEXT);
            }
            for call in &message.tool_calls {
                assert!(call.called_at >= message.occurred_at);
                let known = self
                    .open_calls
                    .insert(call.id.clone(), (batch.item.clone(), call.called_at));
                assert!(known.is_none());
            }
        }
        for request in &batch.client_requests {
            if let Some(previous) = self.positions.insert(item.clone(), request.position) {
                assert!(previous < request.position, "positions rise");
            }
        }
        for start in &batch.tool_starts {
            let (file, called_at) = &self.open_calls[&start.tool_call];
            assert_eq!(file, &batch.item);
            assert!(start.started_at >= *called_at);
            self.exact_starts.insert(start.tool_call.clone(), start.started_at);
        }
        for result in &batch.tool_results {
            let call = self.open_calls.remove(&result.tool_call);
            let (file, called_at) = call.expect("a result follows its call");
            assert_eq!(file, batch.item);
            assert!(result.ended_at >= called_at);
            if let Some(started_at) = self.exact_starts.remove(&result.tool_call) {
                assert!(result.ended_at >= started_at);
                assert_ne!(result.outcome, Outcome::Denied);
            }
            self.finished_later += usize::from(known_calls.contains(&result.tool_call));
        }
        for session in &batch.sessions {
            assert!(session.first_event_at <= session.last_event_at);
        }
    }
}

#[test]
fn the_live_stream_carries_the_dataset_on() {
    let spec = Spec::new(8, 3_000);
    let mut seen = Seen::default();
    crate::batches(spec).for_each(|batch| seen.check(&batch));
    let dataset_items: BTreeSet<_> = seen.positions.keys().cloned().collect();
    let in_dataset = seen.finished_later;
    assert_eq!(seen.extended, 0);

    let mut continued = BTreeSet::new();
    let mut new = BTreeSet::new();
    for batch in crate::live(spec).take(LIVE_BATCHES) {
        let item = (batch.source.clone(), batch.item.clone());
        if dataset_items.contains(&item) {
            continued.insert(item);
        } else {
            new.insert(item);
        }
        assert!(batch.messages.iter().all(|message| message.occurred_at > spec.end));
        seen.check(&batch);
    }

    assert_eq!(continued.len(), 3);
    assert!(new.iter().any(|(_, item)| item.contains("/subagents/")));
    assert!(new.iter().any(|(_, item)| !item.contains("/subagents/")));
    assert!(seen.finished_later > in_dataset + 100);
    assert!(seen.extended > 100);
    let first: Vec<_> = crate::live(spec).take(200).collect();
    let second: Vec<_> = crate::live(spec).take(200).collect();
    assert!(first == second);
}

/// Counts, with triggers, the rows that are inserted and those whose change number moves.
fn count_changes(connection: &Connection) {
    connection
        .execute_batch("CREATE TABLE changed (name TEXT, kind TEXT)")
        .unwrap();
    for table in [
        "session",
        "thread",
        "turn",
        "turn_span",
        "message",
        "model_call",
        "tool_call",
        "compaction",
        "recorded_total",
    ] {
        connection
            .execute_batch(&format!(
                "CREATE TRIGGER {table}_inserted AFTER INSERT ON {table}
                 BEGIN INSERT INTO changed VALUES ('{table}', 'inserted'); END;
                 CREATE TRIGGER {table}_updated AFTER UPDATE ON {table} WHEN old.change_number <> new.change_number
                 BEGIN INSERT INTO changed VALUES ('{table}', 'updated'); END;"
            ))
            .unwrap();
    }
}

#[test]
fn the_live_stream_inserts_and_updates_facts() {
    let spec = Spec::new(8, LIVE_DATASET_EVENTS);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("dataset.db");
    let mut store = Store::open(&path).unwrap();
    crate::load(&mut store, spec).unwrap();
    let connection = Connection::open(&path).unwrap();
    count_changes(&connection);

    for batch in crate::live(spec).take(WRITTEN_LIVE_BATCHES) {
        store.apply(&batch).unwrap();
    }

    let count = |table: &str, kind: &str| {
        let sql = format!("SELECT count(*) FROM changed WHERE name = '{table}' AND kind = '{kind}'");
        number(&connection, &sql)
    };
    for table in [
        "session",
        "thread",
        "turn",
        "turn_span",
        "message",
        "model_call",
        "tool_call",
        "compaction",
        "recorded_total",
    ] {
        assert!(count(table, "inserted") > 0, "{table} inserts");
    }
    for table in ["session", "thread", "message", "model_call", "tool_call"] {
        assert!(count(table, "updated") > 0, "{table} updates");
    }
    assert!(count("session", "inserted") >= 2);
}

fn assert_newest_first(batches: impl Iterator<Item = Batch>) {
    let mut files = BTreeMap::new();
    for (order, batch) in batches.enumerate() {
        let messages = batch.messages.iter().map(|message| message.ended_at);
        let requests = batch.client_requests.iter().map(|request| request.ended_at);
        let ended = messages.chain(requests).max();
        let file = files.entry(batch.item).or_insert((order, None));
        file.1 = file.1.max(ended);
    }
    let mut in_order: Vec<_> = files.into_values().collect();
    in_order.sort_unstable();

    assert!(in_order.windows(2).all(|pair| pair[0].1 >= pair[1].1));
}

/// The batches of sessions that all overlap.
fn crowded(spec: Spec, before_end: i64) -> Batches {
    Batches {
        plan: Plan::crowded(&spec, before_end),
        ..crate::batches(spec)
    }
}

#[test]
fn files_are_read_newest_first() {
    assert_newest_first(crate::batches(Spec::new(9, EVENTS)));
    assert_newest_first(crowded(Spec::new(9, EVENTS), 30 * 86_400_000));
}

#[test]
fn sessions_that_would_pass_the_end_are_moved_apart() {
    let spec = Spec::new(9, EVENTS);
    let mut ends = BTreeMap::new();
    for batch in crowded(spec, 0) {
        for session in batch.sessions {
            let end = ends.entry(session.id).or_insert(session.last_event_at);
            *end = session.last_event_at.max(*end);
        }
    }

    let ends: Vec<_> = ends.into_values().flatten().collect();
    assert!(ends.iter().all(|&end| end < spec.end));
    assert_eq!(ends.iter().collect::<BTreeSet<_>>().len(), ends.len());
    assert_newest_first(crowded(spec, 0));
}

#[test]
fn a_large_file_is_split_into_batches() {
    let mut batches: BTreeMap<String, usize> = BTreeMap::new();
    for batch in crate::batches(Spec::new(10, EVENTS)) {
        *batches.entry(batch.item).or_default() += 1;
    }

    assert!(batches.values().any(|&count| count > 1));
}

#[derive(Default)]
struct ThreadSeen {
    /// By time, the context and cache read of each message that has usage.
    messages: BTreeMap<i64, (u64, Option<u64>)>,
    /// By time, the tokens before and after.
    compactions: BTreeMap<i64, (Option<u64>, Option<u64>)>,
}

fn threads(spec: Spec) -> HashMap<ThreadKey, ThreadSeen> {
    let mut threads: HashMap<ThreadKey, ThreadSeen> = HashMap::new();
    for batch in crate::batches(spec) {
        for message in batch.messages {
            let step = message
                .model_calls
                .iter()
                .rfind(|call| call.kind == ModelCallKind::Message);
            let seen = (message.context_tokens.unwrap(), step.map(|call| call.tokens.cache_read));
            threads
                .entry(message.thread)
                .or_default()
                .messages
                .insert(message.occurred_at, seen);
        }
        for compaction in batch.compactions {
            let tokens = (compaction.tokens_before, compaction.tokens_after);
            let thread = threads.entry(compaction.thread).or_default();
            thread.compactions.insert(compaction.occurred_at, tokens);
        }
    }
    threads
}

#[test]
fn context_opens_full_grows_and_is_compacted() {
    let mut compactions = 0;
    let (mut messages, mut expired_caches) = (0, 0);
    for (key, thread) in threads(Spec::new(11, 100_000)) {
        let first = thread.messages.values().next().unwrap();
        assert!(first.0 >= 6_000, "{key:?} opens with {}", first.0);

        for (&at, &(before, after)) in &thread.compactions {
            let previous = thread.messages.range(..at).next_back().unwrap().1;
            let next = thread.messages.range(at..).next().unwrap().1;
            assert_eq!(before, Some(previous.0));
            assert_eq!(after, Some(next.0));
            compactions += 1;
        }

        let mut read_before = 0;
        let mut previous_at = 0;
        for (&at, &(context, read)) in &thread.messages {
            assert!(context <= proportions::MOST_CONTEXT);
            if thread.compactions.range(previous_at..=at).next().is_some() {
                read_before = 0;
            }
            if let Some(read) = read {
                messages += 1;
                if read >= read_before {
                    read_before = read;
                } else {
                    assert!(read * 10 < context, "{key:?}");
                    expired_caches += 1;
                }
            }
            previous_at = at + 1;
        }
    }
    assert!(compactions > 10);
    let per_thousand = expired_caches * 1_000 / messages;
    assert!((8..=18).contains(&per_thousand), "{per_thousand}");
}

#[test]
fn work_is_spread_over_projects() {
    let mut projects_of_sessions = BTreeMap::new();
    for session in crate::batches(Spec::new(12, EVENTS)).flat_map(|batch| batch.sessions) {
        let project = session.project.map(|project| (project.host, project.root_path));
        let known = projects_of_sessions.entry(session.id).or_insert(None);
        *known = project.or(known.take());
    }
    let mut sessions_in_projects = BTreeMap::new();
    for project in projects_of_sessions.values() {
        *sessions_in_projects.entry(project).or_insert(0) += 1;
    }

    let projects = sessions_in_projects.keys().filter(|project| project.is_some()).count();
    let largest = sessions_in_projects.values().max().unwrap() * 100 / projects_of_sessions.len();
    assert!(projects >= 5, "{projects}");
    assert!((55..=92).contains(&largest), "{largest}");
}

#[test]
fn only_main_threads_ask_questions_and_nested_subagents_follow_their_parents() {
    let spec = Spec::new(13, 100_000);
    let mut began: HashMap<ThreadKey, i64> = HashMap::new();
    let mut parents = Vec::new();
    for batch in crate::batches(spec) {
        for thread in batch.threads {
            if let Some(parent @ ThreadId::Subagent(_)) = thread.parent {
                let session = thread.key.session.clone();
                parents.push((
                    thread.key,
                    ThreadKey {
                        session,
                        thread: parent,
                    },
                ));
            }
        }
        for message in batch.messages {
            let asks = message
                .tool_calls
                .iter()
                .any(|call| call.tool.name == "AskUserQuestion");
            assert!(!asks || message.thread.thread == ThreadId::Main);
            let first = began.entry(message.thread).or_insert(message.occurred_at);
            *first = message.occurred_at.min(*first);
        }
    }

    assert!(!parents.is_empty());
    for (child, parent) in parents {
        assert!(began[&child] >= began[&parent]);
    }
}

fn rates(dollars: u64, cache_read: bool, cache_write_1h: bool) -> TokenRates {
    let input = dollars * 1_000_000_000 + 7;
    TokenRates {
        input,
        output: input * 5,
        cache_read: cache_read.then_some(input / 10),
        cache_write_5m: Some(input * 5 / 4),
        cache_write_1h: cache_write_1h.then_some(input * 2),
    }
}

fn price(model: &str, short: TokenRates, long: TokenRates, web_search: Option<u64>) -> Price {
    Price {
        model: model.to_owned(),
        starts_at: 0,
        rates: short,
        long_context: Some(LongContext {
            threshold_tokens: 1_000,
            rates: long,
        }),
        web_search_nanodollars: web_search,
        speed_multipliers: [("fast".to_owned(), 6_000_000)].into(),
        inference_region_multipliers: [("us".to_owned(), 1_100_000)].into(),
    }
}

fn every_kind_of_call() -> Vec<ModelCall> {
    let mut calls = Vec::new();
    for model in ["complete", "partial", "unknown"] {
        for speed in [None, Some("fast"), Some("slow")] {
            for region in [None, Some("us"), Some("eu")] {
                for web_searches in [0, 2] {
                    for (cache_read, cache_write_1h) in [(0, 0), (999, 0), (1_000, 0), (0, 3_333), (5_001, 17)] {
                        calls.push(ModelCall {
                            kind: ModelCallKind::Message,
                            model: Some(model.to_owned()),
                            speed: speed.map(str::to_owned),
                            inference_region: region.map(str::to_owned),
                            web_searches,
                            tokens: Tokens {
                                input: 1,
                                output: 333,
                                thinking: None,
                                cache_read,
                                cache_write_5m: 0,
                                cache_write_1h,
                            },
                        });
                    }
                }
            }
        }
    }
    calls
}

#[test]
fn costs_are_worked_out_as_the_store_does() {
    let prices = [
        price("complete", rates(3, true, true), rates(6, true, true), Some(10_000_000)),
        price("partial", rates(3, true, false), rates(6, false, true), None),
    ];
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("prices.db");
    let mut store = Store::open(&path).unwrap();
    store.replace_prices(PriceOrigin::Bundled, &prices).unwrap();
    let [source, _] = crate::sources();
    store.register_source(&source).unwrap();
    let calls = every_kind_of_call();
    let messages = (0..)
        .zip(&calls)
        .map(|(position, call)| Message {
            id: format!("{position:06}"),
            thread: ThreadKey {
                session: "session".to_owned(),
                thread: ThreadId::Main,
            },
            positions: Positions {
                first: position,
                last: position,
            },
            occurred_at: 1,
            ended_at: 1,
            turn: None,
            location: None,
            stop_reason: None,
            skill: None,
            effort: None,
            context_tokens: None,
            model_calls: vec![call.clone()],
            tool_calls: Vec::new(),
        })
        .collect();
    store
        .apply(&Batch {
            source: source.name,
            item: "item".to_owned(),
            messages,
            ..Batch::default()
        })
        .unwrap();

    let connection = Connection::open(&path).unwrap();
    let stored: Vec<Option<u64>> = connection
        .prepare(
            "SELECT cost_nanodollars FROM model_call JOIN message ON message.id = message_id
             ORDER BY message.external_id",
        )
        .unwrap()
        .query_map([], |row| row.get::<_, Option<i64>>(0))
        .unwrap()
        .map(|cost| cost.unwrap().map(|cost| cost as u64))
        .collect();
    let expected: Vec<_> = calls.iter().map(|call| prices::cost(&prices, call, 1)).collect();
    assert_eq!(stored, expected);
    assert!(expected.iter().any(Option::is_none));
    assert!(expected.iter().any(Option::is_some));
}

/// Any change to what is generated changes this, and so does a platform that generates something else.
#[test]
fn every_platform_generates_the_same_data() {
    let spec = Spec::new(1, 4_000);
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&crate::prices(&spec)).unwrap());
    hash.update(serde_json::to_vec(&crate::sources()).unwrap());
    for batch in crate::batches(spec).chain(crate::live(spec).take(1_000)) {
        hash.update(serde_json::to_vec(&batch).unwrap());
    }

    let digest: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(
        digest,
        "f07e269ea2edbb7e6c6f36359de00c36518036769114b2cfd400f8c8fe8c79a0"
    );
}
