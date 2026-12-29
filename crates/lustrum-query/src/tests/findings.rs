//! The worker finds the same as whoever asks for one session, which is read from SQLite.

use std::{cell::RefCell, ops::Range};

use lustrum_model::{
    Batch, ClientRequest, Compaction, DateRange, Efficiency, EfficiencyRequest, Evidence, Filter, Finding, FirstOf,
    Location, Message, ModelCall, ModelCallKind, NamedSession, NamedSubagent, Outcome, Positions, PriceOrigin,
    ProjectKey, Rule, Session, SessionDetail, SessionKey, SessionRow, ThreadId, ThreadKey, ThreadKind, Timestamp,
    Tokens, ToolCall, ToolKind, Weekday,
};
use proptest::{collection::vec, option, prelude::*, sample::select, test_runner::TestRunner};

use super::{
    Fixture,
    facts::{AGENT, SOURCES, batch, client_request, main_thread, message},
    filtered::Work,
    one_session::detail,
    work::*,
};
use crate::{QueryError, Replica};

const SESSION: &str = "session-1";

/// Checks what was found in the sessions that count under a filter against `sessions`, what each of these has by itself.
/// Returns the rules of the findings that had to pass, and of those that must not.
pub fn assert_filtered<'a>(
    answer: &Efficiency,
    sessions: impl Iterator<Item = &'a SessionDetail> + Clone,
    range: &Range<Timestamp>,
    work: &Work,
    filter: &Filter,
) -> [Vec<Rule>; 2] {
    let found = &answer.findings;
    let of_sessions = sessions.clone().flat_map(|session| {
        assert_eq!(session.findings.first.len() as u64, session.findings.total);
        session.findings.first.iter().cloned()
    });
    let mut rules = [Vec::new(), Vec::new()];
    let mut expected = Vec::new();
    let (mut least, mut most) = (0, 0);
    for finding in of_sessions.filter(|finding| finding.first_at < range.end && finding.last_at >= range.start) {
        let passes = work.passes(&finding, filter);
        if let Some(passes) = passes {
            rules[usize::from(!passes)].push(finding.evidence.rule());
        }
        least += u64::from(passes == Some(true));
        most += u64::from(passes != Some(false));
        if passes.unwrap_or_else(|| found.first.contains(&finding)) {
            expected.push(finding);
        }
    }
    expected.sort_by(Finding::compare);
    expected.truncate(FirstOf::<Finding>::MOST);
    assert_eq!(found.first, expected, "{filter:?}");
    assert!((least..=most).contains(&found.total), "{filter:?}");
    let mut named: Vec<_> = sessions.filter_map(|session| named_by(&found.first, session)).collect();
    named.sort_by(|one, other| one.session.cmp(&other.session));
    assert_eq!(answer.sessions, named, "{filter:?}");
    rules
}

/// What a session's own answer calls it and those of its subagents that are in its findings. `None` if it has none here.
fn named_by(findings: &[Finding], detail: &SessionDetail) -> Option<NamedSession> {
    let SessionRow {
        session,
        title,
        project,
        ..
    } = detail.summary.clone();
    let of_session = findings.iter().filter(|finding| finding.session == session);
    let threads: Vec<_> = of_session
        .flat_map(|finding| {
            let involved = finding.involved.iter().map(|involved| &involved.thread);
            involved.map(Some).chain([finding.thread.as_ref()])
        })
        .collect();
    let mut subagents: Vec<_> = detail
        .threads
        .iter()
        .filter(|thread| threads.contains(&Some(&thread.thread)))
        .filter_map(|thread| match &thread.thread {
            ThreadId::Main => None,
            ThreadId::Subagent(id) => Some(NamedSubagent {
                id: id.clone(),
                subagent_type: thread.subagent_type.clone(),
            }),
        })
        .collect();
    subagents.sort_by(|one, other| one.id.cmp(&other.id));
    (!threads.is_empty()).then_some(NamedSession {
        session,
        title,
        project,
        subagents,
    })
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
    let model = prop_oneof![
        8 => Just(Some("model-a")),
        4 => Just(Some("model-b")),
        1 => Just(Some("model-c")),
        1 => Just(None),
    ];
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
            model: model.map(str::to_owned),
            ..call("", 0, 0)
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

/// Reads or failures that are alike, also with those of other messages.
fn row_of_calls() -> impl Strategy<Value = Vec<Called>> {
    let alike = select(vec![
        (ToolKind::FileRead, (5, Outcome::Succeeded, 10)),
        (ToolKind::Shell, (120_001, Outcome::Failed, 100_001)),
    ]);
    (alike, vec((moment(), any::<bool>()), 1..5)).prop_map(|((kind, end), calls)| {
        let call = |(at, has_exact_start)| Called {
            kind,
            about: Some("C:\\shop\\till.rs"),
            at,
            has_exact_start,
            end: Some(end),
        };
        calls.into_iter().map(call).collect()
    })
}

#[derive(Debug, Clone)]
struct Said {
    source: usize,
    thread: ThreadKey,
    at: i64,
    location: Option<Location>,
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
        location in select(vec![
            None,
            Some(location(None, None)),
            Some(location(Some("main"), None)),
            Some(location(Some("till"), Some("/home/sam/till"))),
        ]),
        model_calls in vec(model_call(), 0..4),
        kept in option::weighted(0.2, 1..3_usize),
        tools in prop_oneof![vec(called(), 0..5), row_of_calls()],
    ) -> Said {
        Said { source, thread, at, location, model_calls, kept, tools }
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
            location: self.location.clone(),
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

#[derive(Debug, Clone)]
struct Period {
    dates: DateRange,
    range: Range<Timestamp>,
}

const ALL_TIME: Period = Period {
    dates: DateRange {
        first: None,
        last: None,
    },
    range: i64::MIN..i64::MAX,
};

fn period() -> impl Strategy<Value = Period> {
    let part = (0..3_i64, 1..3_i64).prop_map(|(first_day, days)| {
        let first = date("2026-10-20")
            .checked_add(jiff::Span::new().days(first_day))
            .unwrap();
        let last = first.checked_add(jiff::Span::new().days(days - 1)).unwrap();
        let starts_at = time(0) + first_day * 24 * 60 * MINUTE;
        Period {
            dates: DateRange {
                first: Some(first),
                last: Some(last),
            },
            range: starts_at..starts_at + days * 24 * 60 * MINUTE,
        }
    });
    prop_oneof![Just(ALL_TIME), part]
}

fn named(names: &[Option<&str>]) -> Vec<Option<String>> {
    names.iter().map(|name| name.map(str::to_owned)).collect()
}

prop_compose! {
    fn filter()(
        period in period(),
        models in select(vec![named(&[]), named(&[Some("model-a")]), named(&[Some("model-b"), None])]),
        branches in select(vec![named(&[]), named(&[]), named(&[Some("till")]), named(&[Some("main"), None])]),
        worktrees in prop_oneof![4 => Just(named(&[])), 1 => Just(named(&[None]))],
        projects in select(vec![vec![], vec![], vec![Some("shop")], vec![None]]),
        sources in prop_oneof![4 => Just(vec![]), 1 => Just(vec![SOURCES[1].to_owned()])],
        weekdays in prop_oneof![3 => Just(vec![]), 1 => vec(select(Weekday::ALL.to_vec()), 1..4)],
        hours in prop_oneof![3 => Just(vec![]), 1 => vec(select(vec![0, 3, 9, 12, 18, 21]).prop_map(hour), 1..4)],
        threads in prop_oneof![
            3 => Just(vec![]),
            1 => Just(vec![ThreadKind::MainThread]),
            1 => Just(vec![ThreadKind::SubagentType(Some("explore".to_owned()))]),
            1 => Just(vec![ThreadKind::SubagentType(None)]),
        ],
    ) -> (Filter, Range<Timestamp>) {
        let key = |name| ProjectKey { root_path: project(name).root_path, host: None };
        let filter = Filter {
            projects: projects.into_iter().map(|name| name.map(key)).collect(),
            models,
            sources,
            branches,
            worktrees,
            weekdays,
            hours,
            threads,
            ..Filter::new("UTC", period.dates)
        };
        (filter, period.range)
    }
}

prop_compose! {
    fn batches()(
        said in vec(said(), 1..24),
        compactions in vec(compacted(), 0..7),
        requests in vec(requested(), 0..3),
    ) -> Vec<Batch> {
        let numbered = requests.into_iter().enumerate();
        let mut batches = vec![Batch {
            sessions: vec![
                Session { title: Some("Mend the till".to_owned()), ..session(SESSION, Some("shop")) },
                session("session-2", None),
            ],
            threads: vec![subagent(agent(SESSION, "agent-1"), Some("explore"))],
            compactions,
            client_requests: numbered
                .map(|(number, request)| ClientRequest { id: format!("request-{number}"), ..request })
                .collect(),
            ..batch("others")
        }];
        for (number, said) in said.iter().enumerate() {
            said.add_to(number, &mut batches);
        }
        batches
    }
}

#[test]
fn a_session_has_the_same_findings_whichever_way_they_are_asked_for_as_far_as_they_pass() {
    let config = ProptestConfig {
        cases: 20,
        failure_persistence: None,
        ..ProptestConfig::default()
    };
    let rules = RefCell::new([Vec::new(), Vec::new()]);
    let cases = (batches(), vec(filter(), 4));
    let result = TestRunner::new(config).run(&cases, |(batches, mut filters)| {
        let (fixture, replica) = copy_of(batches);
        let work = Work::read(&fixture);
        filters.push((Filter::new("UTC", ALL_TIME.dates), ALL_TIME.range));
        for (filter, range) in filters {
            let rows = sessions(&replica, filter.clone()).rows;
            let details: Vec<_> = rows.iter().map(|row| detail(&fixture, &row.session.id)).collect();
            let answer = efficiency(&fixture, &replica, filter.clone());
            let [passing, others] = assert_filtered(&answer, details.iter(), &range, &work, &filter);
            let [all_passing, all_others] = &mut *rules.borrow_mut();
            all_passing.extend(passing);
            all_others.extend(others);
        }
        Ok(())
    });
    if let Err(error) = result {
        panic!("{error}");
    }
    let [passing, others] = rules.into_inner();
    for rule in Rule::ALL {
        assert!(passing.contains(rule), "{rule:?} should have found something");
    }
    assert!(!others.is_empty(), "the filters should have left something out");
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
    let every_day = ["19", "20", "21", "22", "23", "24"].map(|day| {
        let noon = format!("2026-10-{day}T12:00Z");
        said_at(&format!("message-{day}"), &noon, Vec::new())
    });
    for first in ["2026-10-20T00:00Z", "2026-10-20T23:59:59.999Z"] {
        let row = [first, "2026-10-22T00:00Z", "2026-10-23T00:00Z"];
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
            assert_eq!(found, Vec::from_iter(expected), "{first} {day}");
        }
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
fn a_finding_counts_as_a_whole_if_one_message_with_a_call_of_it_passes_the_filter() {
    let failure = |id: &str, model, branch, starts_at| {
        let mut batch = shell_calls(id, &[starts_at]);
        let said = on_branch(branch, said_at(id, starts_at, vec![call(model, 1, 0)]));
        batch.messages[0].location = said.location;
        batch.messages[0].model_calls = said.model_calls;
        batch
    };
    let (fixture, replica) = copy_of([
        failure("one", "model-a", "main", "2026-10-20T12:00Z"),
        failure("two", "model-b", "till", "2026-10-20T12:01Z"),
        failure("three", "model-a", "main", "2026-10-20T12:02Z"),
        Batch {
            messages: vec![on_branch(
                "elsewhere",
                said_at("no-calls", "2026-10-20T13:00Z", vec![call("model-c", 1, 0)]),
            )],
            ..batch("no-calls")
        },
    ]);
    let failures = |models: &[Option<&str>], branches: &[Option<&str>]| {
        let filter = Filter {
            models: named(models),
            branches: named(branches),
            ..Filter::new("UTC", DateRange::default())
        };
        let found = efficiency(&fixture, &replica, filter).findings.first;
        found.first().map(|one| one.evidence.count())
    };
    assert_eq!(failures(&[Some("model-b")], &[]), Some(3));
    assert_eq!(failures(&[], &[Some("till")]), Some(3));
    assert_eq!(failures(&[Some("model-c")], &[]), None);
    assert_eq!(failures(&[], &[Some("elsewhere")]), None);
    assert_eq!(failures(&[Some("model-a")], &[Some("till")]), None);
}

#[test]
fn a_finding_of_a_session_that_counts_needs_a_call_that_started_in_the_chosen_hours() {
    let elsewhere = |id, occurred_at| Batch {
        messages: vec![said_at(id, occurred_at, Vec::new())],
        ..batch(id)
    };
    let of_agent = super::work::said(
        "of-agent",
        agent(SESSION, "agent-1"),
        "2026-10-20T12:30Z",
        "2026-10-20T12:30Z",
        Vec::new(),
    );
    // The 20th is a Tuesday.
    let (fixture, replica) = copy_of([
        shell_calls("row", &["2026-10-20T11:59Z", "2026-10-20T12:00Z", "2026-10-20T12:01Z"]),
        elsewhere("at-ten", "2026-10-20T10:00Z"),
        elsewhere("at-noon", "2026-10-20T12:00Z"),
        elsewhere("at-one", "2026-10-20T13:00Z"),
        elsewhere("on-wednesday", "2026-10-21T12:00Z"),
        Batch {
            messages: vec![of_agent],
            ..batch("of-agent")
        },
    ]);
    let found = |weekdays: &[Weekday], hours: &[u8], threads: &[ThreadKind]| {
        let filter = Filter {
            weekdays: weekdays.to_vec(),
            hours: hours.iter().copied().map(hour).collect(),
            threads: threads.to_vec(),
            ..Filter::new("UTC", DateRange::default())
        };
        // Every one of these filters leaves a message, so the session counts.
        assert_eq!(sessions(&replica, filter.clone()).total, 1);
        let findings = efficiency(&fixture, &replica, filter).findings.first;
        findings.first().map(|one| one.evidence.count())
    };
    let any_type = [ThreadKind::SubagentType(None)];
    assert_eq!(found(&[], &[11], &[]), Some(3));
    assert_eq!(found(&[], &[12], &[]), Some(3));
    assert_eq!(found(&[], &[10, 13], &[]), None);
    assert_eq!(found(&[Weekday::Tuesday], &[], &[]), Some(3));
    assert_eq!(found(&[Weekday::Wednesday], &[], &[]), None);
    assert_eq!(found(&[Weekday::Tuesday], &[12], &[ThreadKind::MainThread]), Some(3));
    assert_eq!(found(&[], &[], &any_type), None);
}

#[test]
fn a_call_in_a_chosen_hour_outside_the_dates_is_enough_for_a_finding() {
    let row = ["2026-10-19T12:00Z", "2026-10-20T00:00Z", "2026-10-21T00:00Z"];
    let (fixture, replica) = copy_of([
        shell_calls("row", &row),
        Batch {
            messages: vec![said_at("at-noon", "2026-10-20T12:00Z", Vec::new())],
            ..batch("at-noon")
        },
    ]);
    let filter = Filter {
        hours: vec![hour(12)],
        ..Filter::new("UTC", dates("2026-10-20", "2026-10-20"))
    };

    let found = first_and_last(filter, &fixture, &replica);

    assert_eq!(found, [(at(row[0]), at(row[2]))]);
}

#[test]
fn a_call_in_a_chosen_hour_has_no_finding_if_no_message_of_its_session_started_then() {
    let (fixture, replica) = copy_of([Batch {
        messages: vec![Message {
            tool_calls: vec![tool_call("build", "Shell", "2026-10-20T09:59:50Z")],
            ..said_at("message-1", "2026-10-20T09:59:50Z", Vec::new())
        }],
        tool_starts: vec![exact_start("build", "2026-10-20T10:00:01Z")],
        tool_results: vec![result("build", "2026-10-20T10:30Z", Outcome::Failed, None)],
        ..batch("item-1")
    }]);
    // How many sessions, failed calls and slow calls there are.
    let of_hours = |hours: &[u8]| {
        let filter = Filter {
            hours: hours.iter().copied().map(hour).collect(),
            ..Filter::new("UTC", DateRange::default())
        };
        let findings = efficiency(&fixture, &replica, filter.clone()).findings.first;
        let slow = findings.iter().filter(|one| one.evidence.rule() == Rule::SlowTool);
        (
            sessions(&replica, filter.clone()).total,
            tool_report(&replica, filter).total.failed,
            slow.count(),
        )
    };
    assert_eq!(of_hours(&[9]), (1, 0, 0));
    assert_eq!(of_hours(&[10]), (0, 1, 0));
    assert_eq!(of_hours(&[9, 10]), (1, 1, 1));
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

    // The request makes the session count, but has nothing to do with the compactions.
    let filter = Filter {
        models: named(&[Some("model-a")]),
        ..Filter::new("UTC", DateRange::default())
    };
    assert_eq!(sessions(&replica, filter.clone()).total, 1);
    assert_eq!(efficiency(&fixture, &replica, filter).findings.total, 0);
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
    let (mut reader, mut later_reader) = (fixture.reader(), fixture.reader());
    let found = |replica: &Replica, main_database| {
        let findings = replica.efficiency(&request, main_database).unwrap().findings.first;
        findings.iter().map(|one| one.avoidable_nanodollars).collect::<Vec<_>>()
    };
    let as_at_first = replica.catch_up(&mut reader).unwrap();

    let mut dearer = prices();
    dearer[0].rates.input *= 2;
    fixture.store.replace_prices(PriceOrigin::Bundled, &dearer).unwrap();
    fixture.store.apply(&said(1, [first(), missed(&[120_000])])).unwrap();

    assert_eq!(found(&replica, as_at_first), [Some(216_000)]);
    let later = later_reader.snapshot().unwrap();
    assert!(matches!(
        replica.efficiency(&request, later),
        Err(QueryError::OutOfStep)
    ));
    let later = replica.catch_up(&mut later_reader).unwrap();
    assert_eq!(found(&replica, later), [Some(120_000 * 19 / 10)]);
}
