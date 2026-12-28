//! The worker finds the same as whoever asks for one session, which is read from SQLite.

use std::ops::Range;

use lustrum_model::{
    Batch, ClientRequest, Compaction, DateRange, EfficiencyRequest, Evidence, Filter, Finding, FirstOf, Message,
    ModelCall, ModelCallKind, Outcome, Positions, PriceOrigin, SessionKey, ThreadId, ThreadKey, Timestamp, Tokens,
    ToolCall, ToolKind,
};
use proptest::{collection::vec, option, prelude::*, sample::select};

use super::{
    Fixture,
    facts::{AGENT, SOURCES, batch, client_request, main_thread, message},
    one_session::detail,
    work::*,
};
use crate::{QueryError, Replica};

const SESSION: &str = "session-1";

/// All that is found in a session if it is asked for by itself.
pub fn found_in(fixture: &Fixture, session: &SessionKey) -> Vec<Finding> {
    let findings = detail(fixture, &session.id).findings;
    assert_eq!(findings.first.len() as u64, findings.total);
    findings.first
}

/// Those that aren't all before or after the range.
pub fn ranked(findings: impl Iterator<Item = Finding>, range: &Range<Timestamp>) -> FirstOf<Finding> {
    let overlaps = |finding: &Finding| finding.first_at < range.end && finding.last_at >= range.start;
    let mut findings: Vec<_> = findings.filter(overlaps).collect();
    findings.sort_by(Finding::compare);
    FirstOf::new(findings.into_iter())
}

/// Few enough moments that much happens at the same one.
fn moment() -> impl Strategy<Value = i64> {
    0..8_i64
}

fn time(moment: i64) -> Timestamp {
    at("2026-10-20T00:00Z") + moment * 9 * 60 * MINUTE
}

fn thread() -> impl Strategy<Value = ThreadKey> {
    let threads = [
        main_thread(SESSION),
        agent(SESSION, "agent-1"),
        main_thread("session-2"),
        agent("session-2", "agent-1"),
    ];
    select(threads.to_vec())
}

fn model_call() -> impl Strategy<Value = ModelCall> {
    let kind = prop_oneof![5 => Just(ModelCallKind::Message), 1 => Just(ModelCallKind::Advisor)];
    let model = prop_oneof![8 => Just("model-a"), 4 => Just("model-b"), 1 => Just("model-c")];
    let cache_read = select(vec![0, 40_000, 80_000, 180_000]);
    let uncached = select(vec![10, 60_000, 120_000]);
    (kind, model, cache_read, uncached, any::<bool>()).prop_map(|(kind, model, cache_read, uncached, is_written)| {
        let written = if is_written { uncached } else { 0 };
        ModelCall {
            kind,
            tokens: Tokens {
                input: uncached - written,
                cache_read,
                cache_write_5m: written,
                ..Tokens::default()
            },
            ..call(model, 0, 0)
        }
    })
}

#[derive(Debug, Clone)]
struct Called {
    kind: ToolKind,
    about: Option<&'static str>,
    at: i64,
    has_exact_start: bool,
    end: Option<(i64, Outcome, u64)>,
}

fn called() -> impl Strategy<Value = Called> {
    let kind = select(vec![
        ToolKind::Shell,
        ToolKind::Shell,
        ToolKind::FileRead,
        ToolKind::FileRead,
        ToolKind::FileRead,
        ToolKind::FileEdit,
        ToolKind::Question,
    ]);
    let about = select(vec![Some("C:\\shop\\till.rs"), Some("c:/shop/till.rs"), None]);
    let outcome = prop_oneof![
        5 => Just(Outcome::Succeeded),
        4 => Just(Outcome::Failed),
        1 => Just(Outcome::Denied),
    ];
    let end = (
        select(vec![5, 120_000, 120_001, 300_000]),
        outcome,
        select(vec![10, 100_000, 100_001, 300_000]),
    );
    (kind, about, moment(), any::<bool>(), option::weighted(0.95, end)).prop_map(
        |(kind, about, at, has_exact_start, end)| Called {
            kind,
            about,
            at,
            has_exact_start,
            end,
        },
    )
}

#[derive(Debug, Clone)]
struct Said {
    source: usize,
    thread: ThreadKey,
    at: i64,
    model_calls: Vec<ModelCall>,
    /// How many of the calls it turned out to have, if it is read again.
    kept: Option<usize>,
    tools: Vec<Called>,
}

prop_compose! {
    fn said()(
        source in 0..SOURCES.len(),
        thread in thread(),
        at in moment(),
        model_calls in vec(model_call(), 0..4),
        kept in option::weighted(0.2, 1..3_usize),
        tools in vec(called(), 0..5),
    ) -> Said {
        Said { source, thread, at, model_calls, kept, tools }
    }
}

prop_compose! {
    fn compacted()(thread in thread(), at in moment(), id in 0..4_u8, size in option::of(0..200_000_u64)) -> Compaction {
        Compaction {
            thread,
            id: format!("compaction-{id}"),
            occurred_at: time(at),
            triggered_by: None,
            tokens_before: size,
            tokens_after: None,
            duration_ms: None,
        }
    }
}

prop_compose! {
    fn requested()(thread in thread(), at in moment(), model_call in model_call()) -> ClientRequest {
        ClientRequest {
            thread,
            started_at: time(at),
            ended_at: time(at),
            model_calls: vec![ModelCall { kind: ModelCallKind::Message, ..model_call }],
            ..client_request("", 0)
        }
    }
}

impl Said {
    fn add_to(&self, number: usize, batches: &mut Vec<Batch>) {
        let id = format!("message-{number}");
        let mut of_message = Batch {
            source: SOURCES[self.source].to_owned(),
            ..batch(&format!("item-{number}"))
        };
        let mut tool_calls = Vec::new();
        for (index, tool) in self.tools.iter().enumerate() {
            let id = format!("call-{number}-{index}");
            let started_at = time(tool.at);
            let mut call = ToolCall {
                called_at: started_at,
                descriptor: tool.about.map(str::to_owned),
                ..tool_call(&id, tool.kind.name(), "2026-10-20T00:00Z")
            };
            call.tool.kind = tool.kind;
            tool_calls.push(call);
            if tool.has_exact_start {
                of_message.tool_starts.push(lustrum_model::ToolStart {
                    tool_call: id.clone(),
                    started_at,
                });
            }
            let result = tool.end.map(|(elapsed_ms, outcome, bytes)| lustrum_model::ToolResult {
                tool_call: id,
                ended_at: started_at + elapsed_ms,
                outcome,
                result_bytes: Some(bytes),
            });
            of_message.tool_results.extend(result);
        }
        of_message.messages = vec![Message {
            thread: self.thread.clone(),
            occurred_at: time(self.at),
            ended_at: time(self.at),
            model_calls: self.model_calls.clone(),
            tool_calls,
            ..message(&id, 0)
        }];
        let mut again = of_message.clone();
        batches.push(of_message);
        if let Some(kept) = self.kept {
            again.messages[0].model_calls.truncate(kept);
            again.messages[0].positions = Positions { first: 0, last: 1 };
            batches.push(again);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 20, ..ProptestConfig::default() })]

    #[test]
    fn a_session_has_the_same_findings_whichever_way_they_are_asked_for(
        said in vec(said(), 1..24),
        compactions in vec(compacted(), 0..5),
        requests in vec(requested(), 0..3),
        first_day in 0..3_i64,
        days in 1..3_i64,
    ) {
        let mut batches = vec![Batch {
            compactions,
            client_requests: requests
                .into_iter()
                .enumerate()
                .map(|(number, request)| ClientRequest { id: format!("request-{number}"), ..request })
                .collect(),
            ..batch("others")
        }];
        for (number, said) in said.iter().enumerate() {
            said.add_to(number, &mut batches);
        }
        let (fixture, replica) = copy_of(batches);

        let first = date("2026-10-20").checked_add(jiff::Span::new().days(first_day)).unwrap();
        let last = first.checked_add(jiff::Span::new().days(days - 1)).unwrap();
        let starts_at = time(0) + first_day * 24 * 60 * MINUTE;
        let part = DateRange { first: Some(first), last: Some(last) };
        for (dates, range) in [
            (DateRange::default(), i64::MIN..i64::MAX),
            (part, starts_at..starts_at + days * 24 * 60 * MINUTE),
        ] {
            let filter = Filter::new("UTC", dates);
            let rows = sessions(&replica, filter.clone()).rows;
            let found = rows.iter().flat_map(|row| found_in(&fixture, &row.session));
            let expected = ranked(found, &range);
            prop_assert_eq!(efficiency(&fixture, &replica, filter).findings, expected);
        }
    }
}

/// Each token costs 0.9 nano-dollars more than one that is read from the cache.
fn missed(tokens_of_steps: &[u64]) -> Message {
    let steps = tokens_of_steps.iter().map(|&tokens| call("model-a", tokens, 0));
    said_at("missed", "2026-10-20T12:01Z", steps.collect())
}

fn said_at(id: &str, occurred_at: &str, model_calls: Vec<ModelCall>) -> Message {
    super::work::said(id, main_thread(SESSION), occurred_at, occurred_at, model_calls)
}

fn shell_calls(id: &str, starts: &[&str]) -> Batch {
    let ids: Vec<_> = (0..starts.len()).map(|number| format!("{id}-{number}")).collect();
    let calls = ids.iter().zip(starts).map(|(id, start)| tool_call(id, "Shell", start));
    let results = ids.iter().zip(starts);
    Batch {
        messages: vec![Message {
            tool_calls: calls.collect(),
            ..said_at(id, starts[0], Vec::new())
        }],
        tool_results: results
            .map(|(id, start)| result(id, start, Outcome::Failed, None))
            .collect(),
        ..batch(id)
    }
}

fn first_and_last(filter: Filter, fixture: &Fixture, replica: &Replica) -> Vec<(Timestamp, Timestamp)> {
    let findings = efficiency(fixture, replica, filter).findings.first;
    findings
        .iter()
        .map(|finding| (finding.first_at, finding.last_at))
        .collect()
}

#[test]
fn a_finding_belongs_to_every_day_from_its_first_to_its_last_call() {
    let row = ["2026-10-20T23:59:59.999Z", "2026-10-22T00:00Z", "2026-10-23T00:00Z"];
    let every_day = ["19", "20", "21", "22", "23", "24"].map(|day| {
        let noon = format!("2026-10-{day}T12:00Z");
        said_at(&format!("message-{day}"), &noon, Vec::new())
    });
    let (fixture, replica) = copy_of([
        shell_calls("row", &row),
        Batch {
            messages: every_day.to_vec(),
            ..batch("every-day")
        },
    ]);
    for (day, is_found) in [(19, false), (20, true), (21, true), (22, true), (23, true), (24, false)] {
        let day = format!("2026-10-{day}");
        let found = first_and_last(Filter::new("UTC", dates(&day, &day)), &fixture, &replica);
        // The rule needs all three calls, so it saw those on other days.
        let expected = is_found.then(|| (at(row[0]), at(row[2])));
        assert_eq!(found, Vec::from_iter(expected), "{day}");
    }
}

#[test]
fn a_session_that_does_not_count_on_a_day_has_no_finding_there() {
    let (fixture, replica) = copy_of([shell_calls(
        "row",
        &["2026-10-20T12:00Z", "2026-10-21T12:00Z", "2026-10-22T12:00Z"],
    )]);
    let on = |day| first_and_last(Filter::new("UTC", dates(day, day)), &fixture, &replica).len();
    assert_eq!((on("2026-10-20"), on("2026-10-21")), (1, 0));
}

#[test]
fn a_filter_chooses_sessions_and_not_what_the_rules_see_of_them() {
    let row = shell_calls("row", &["2026-10-20T12:00Z", "2026-10-20T12:01Z", "2026-10-20T12:02Z"]);
    let (fixture, replica) = copy_of([
        row,
        Batch {
            messages: vec![on_branch(
                "till",
                said_at("elsewhere", "2026-10-20T13:00Z", vec![call("model-b", 1, 0)]),
            )],
            ..batch("elsewhere")
        },
    ]);
    let found = |change: fn(&mut Filter)| {
        let mut filter = Filter::new("UTC", DateRange::default());
        change(&mut filter);
        efficiency(&fixture, &replica, filter).findings.total
    };
    assert_eq!(found(|filter| filter.branches = vec![Some("till".to_owned())]), 1);
    assert_eq!(found(|filter| filter.models = vec![Some("model-b".to_owned())]), 1);
    assert_eq!(found(|filter| filter.models = vec![Some("model-a".to_owned())]), 0);
}

#[test]
fn a_session_with_nothing_but_compactions_and_a_request_has_its_finding() {
    let compacted = |id: &str, occurred_at: &str| Compaction {
        thread: main_thread(SESSION),
        id: id.to_owned(),
        occurred_at: at(occurred_at),
        triggered_by: None,
        tokens_before: Some(150_000),
        tokens_after: None,
        duration_ms: None,
    };
    let (fixture, replica) = copy_of([Batch {
        compactions: vec![
            compacted("compaction-1", "2026-10-20T12:00Z"),
            compacted("compaction-2", "2026-10-20T13:00Z"),
        ],
        client_requests: vec![ClientRequest {
            started_at: at("2026-10-20T12:00Z"),
            ended_at: at("2026-10-20T12:01Z"),
            model_calls: vec![call("model-a", 1, 0)],
            ..client_request("request-1", 0)
        }],
        ..batch("item-1")
    }]);
    let findings = efficiency(&fixture, &replica, Filter::new("UTC", DateRange::default())).findings;
    let expected = Evidence::ContextPressure {
        compactions: 2,
        in_subagents: 0,
        largest_tokens_before: Some(150_000),
    };
    let session = SessionKey {
        agent_type: AGENT.to_owned(),
        id: SESSION.to_owned(),
    };
    assert_eq!(findings.total, 1);
    assert_eq!(
        (&findings.first[0].evidence, &findings.first[0].session),
        (&expected, &session)
    );
    assert_eq!(findings.first[0].involved[1].thread, ThreadId::Main);
}

#[test]
fn a_cost_is_looked_up_as_the_copy_has_it_whatever_is_stored_meanwhile() {
    let said = |last, messages: [Message; 2]| Batch {
        messages: messages
            .map(|message| Message {
                positions: Positions { first: 0, last },
                ..message
            })
            .to_vec(),
        ..batch("item-1")
    };
    let first = || said_at("first", "2026-10-20T12:00Z", vec![call("model-a", 1_000, 0)]);
    let mut fixture = fixture([said(0, [first(), missed(&[120_000, 120_000])])]);
    let (mut replica, _) = fixture.rebuild();
    let request = EfficiencyRequest {
        filter: Filter::new("UTC", DateRange::default()),
    };
    let mut reader = fixture.reader();
    let found = |replica: &Replica, snapshot: &lustrum_store::Snapshot<'_>| {
        let findings = replica.efficiency(&request, snapshot).unwrap().findings.first;
        findings.iter().map(|one| one.avoidable_nanodollars).collect::<Vec<_>>()
    };
    let snapshot = replica.catch_up(&mut reader).unwrap();
    assert_eq!(found(&replica, &snapshot), [Some(216_000)]);

    let mut dearer = prices();
    dearer[0].rates.input *= 2;
    fixture.store.replace_prices(PriceOrigin::Bundled, &dearer).unwrap();
    assert_eq!(found(&replica, &snapshot), [Some(216_000)]);
    fixture.store.apply(&said(1, [first(), missed(&[120_000])])).unwrap();
    assert_eq!(found(&replica, &snapshot), [Some(216_000)]);
    drop(snapshot);

    let later = reader.snapshot().unwrap();
    assert!(matches!(
        replica.efficiency(&request, &later),
        Err(QueryError::OutOfStep)
    ));
    drop(later);
    let snapshot = replica.catch_up(&mut reader).unwrap();
    assert_eq!(found(&replica, &snapshot), [Some(120_000 * 19 / 10)]);
}
