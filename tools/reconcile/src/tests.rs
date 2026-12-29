use std::{collections::BTreeMap, fs, path::PathBuf};

use lustrum_model::{
    Batch, ClientRequest, LongContext, Measure, Message, ModelCall, ModelCallKind, Positions, Price, PriceOrigin,
    RecordedTotal, RecordedUsage, RequestPurpose, Source, SourceMode, SourceState, StartedBy, ThreadId, ThreadKey,
    Timestamp, TokenRates, Tokens, Turn,
};
use lustrum_store::{
    ReadOnlyStore, Store,
    comparison::{Recorded, Subject},
};

#[allow(dead_code)]
#[path = "../../../crates/lustrum-collect/src/claude_code/tests/fixtures.rs"]
mod fixtures;
#[path = "../../../crates/lustrum-collect/src/claude_code/collector/tests/unreadable.rs"]
mod unreadable;

use fixtures::{MARKER, SESSION, request_answer, request_prompt, request_sent};
use unreadable::Unreadable;

use crate::{
    compare::{Compared, Comparison, compare},
    import::Skipped,
    limits::{Fault, Limit, are_met, faults},
    reconcile,
    report::describe,
};

/// 4,000 nano-dollars per token, with output at 20,000, cache reads at 400, and writes at 5,000 and 8,000.
fn rates() -> TokenRates {
    TokenRates {
        input: 4_000_000_000,
        output: 20_000_000_000,
        cache_read: Some(400_000_000),
        cache_write_5m: Some(5_000_000_000),
        cache_write_1h: Some(8_000_000_000),
    }
}

fn times(rates: TokenRates, factor: u64) -> TokenRates {
    TokenRates {
        input: rates.input * factor,
        output: rates.output * factor,
        cache_read: rates.cache_read.map(|rate| rate * factor),
        cache_write_5m: rates.cache_write_5m.map(|rate| rate * factor),
        cache_write_1h: rates.cache_write_1h.map(|rate| rate * factor),
    }
}

fn price(model: &str, starts_at: Timestamp, rates: TokenRates) -> Price {
    Price {
        model: model.to_owned(),
        starts_at,
        rates,
        long_context: None,
        web_search_nanodollars: Some(10_000_000),
        speed_multipliers: BTreeMap::new(),
        inference_region_multipliers: BTreeMap::new(),
    }
}

/// Costs three times as much over 1,000 tokens.
fn price_of_long_model() -> Price {
    Price {
        long_context: Some(LongContext {
            threshold_tokens: 1_000,
            rates: times(rates(), 3),
        }),
        ..price("claude-long", 0, rates())
    }
}

fn prices() -> Vec<Price> {
    vec![price("claude-a", 0, rates()), price_of_long_model()]
}

fn call(model: &str, tokens: Tokens) -> ModelCall {
    ModelCall {
        kind: ModelCallKind::Message,
        model: Some(model.to_owned()),
        speed: None,
        inference_region: None,
        web_searches: 0,
        tokens,
    }
}

fn tokens(input: u64, output: u64) -> Tokens {
    Tokens {
        input,
        output,
        ..Tokens::default()
    }
}

fn message(session: &str, thread: ThreadId, ended_at: Timestamp, model_calls: Vec<ModelCall>) -> Message {
    let position = ended_at.unsigned_abs();
    Message {
        id: format!("{session}-{ended_at}"),
        thread: ThreadKey {
            session: session.to_owned(),
            thread,
        },
        positions: Positions {
            first: position,
            last: position,
        },
        occurred_at: ended_at,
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

fn usage(model: &str, input: u64, output: u64) -> RecordedUsage {
    RecordedUsage {
        model: Some(model.to_owned()),
        web_searches: 0,
        input_tokens: input,
        output_tokens: output,
        thinking_tokens: None,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        cache_write_5m_tokens: Some(0),
        cache_write_1h_tokens: Some(0),
        cost_nanodollars: Some(input * 4_000 + output * 20_000),
    }
}

fn total(session: &str, latest_message_at: Timestamp, usage: Vec<RecordedUsage>) -> RecordedTotal {
    RecordedTotal {
        session: session.to_owned(),
        position: 1_000,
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
        messages,
        recorded_totals,
        ..Batch::default()
    }
}

fn comparison_of(batches: &[Batch], prices: &[Price]) -> Comparison {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("store.db");
    let mut store = Store::open(&path).unwrap();
    store.replace_prices(PriceOrigin::Bundled, prices).unwrap();
    for batch in batches {
        let source = Source {
            name: batch.source.clone(),
            path: "/home/sam".to_owned(),
            agent_type: "agent-a".to_owned(),
            mode: SourceMode::Auto,
            state: SourceState::Online,
        };
        store.register_source(&source).unwrap();
        store.apply(batch).unwrap();
    }
    let mut reader = ReadOnlyStore::open(&path).unwrap();
    compare(&reader.snapshot().unwrap(), prices).unwrap()
}

/// One session with one message.
fn session_of(calls: Vec<ModelCall>, recorded: Vec<RecordedUsage>) -> Comparison {
    let messages = vec![message("session-1", ThreadId::Main, 100, calls)];
    comparison_of(&[batch(messages, vec![total("session-1", 100, recorded)])], &prices())
}

fn only(comparison: &Comparison) -> &Compared {
    let compared: Vec<_> = comparison.models().collect();
    assert_eq!(compared.len(), 1, "{comparison:?}");
    compared[0]
}

/// The limit, measure and how far beyond it each case is.
type Case = (Limit, Measure, Option<i128>);

fn cases(comparison: &Comparison) -> Vec<Case> {
    let case = |fault: &Fault<'_>| (fault.limit, fault.measure, fault.beyond);
    faults(comparison).iter().map(case).collect()
}

fn is_met(comparison: &Comparison) -> bool {
    are_met(comparison, &Skipped::default())
}

fn limit_in(text: &str, number: usize) -> &str {
    let start = format!("{number}. ");
    text.lines().find(|line| line.starts_with(&start)).unwrap()
}

#[test]
fn only_a_total_that_nothing_ended_after_is_compared() {
    let subagent = || ThreadId::Subagent("agent-1".to_owned());
    let reply = |session, thread, at| message(session, thread, at, vec![call("claude-a", tokens(10, 1))]);
    let recorded = |session| total(session, 200, vec![usage("claude-a", 20, 2)]);
    let messages = vec![
        reply("current", ThreadId::Main, 200),
        reply("current", subagent(), 150),
        reply("resumed", ThreadId::Main, 201),
        reply("subagent-ran-on", ThreadId::Main, 200),
        reply("subagent-ran-on", subagent(), 201),
        reply("no-total", ThreadId::Main, 200),
    ];
    let totals = vec![recorded("current"), recorded("resumed"), recorded("subagent-ran-on")];

    let comparison = comparison_of(&[batch(messages, totals)], &prices());

    assert_eq!(
        (comparison.sessions, comparison.outdated, comparison.without_total),
        (4, 2, 1)
    );
    assert_eq!(only(&comparison).numbers(Measure::Input), Some((20, 20)));
}

#[test]
fn a_total_that_leaves_out_the_start_of_a_session_is_not_compared() {
    let reply = |session, at| message(session, ThreadId::Main, at, vec![call("claude-a", tokens(10, 1))]);
    let recorded = |session| RecordedTotal {
        starts_at: Some(150),
        ..total(session, 200, vec![usage("claude-a", 10, 1)])
    };
    let messages = vec![reply("whole", 200), reply("continued", 100), reply("continued", 200)];

    let comparison = comparison_of(
        &[batch(messages, vec![recorded("whole"), recorded("continued")])],
        &prices(),
    );

    assert_eq!((comparison.sessions, comparison.partial), (2, 1));
    assert_eq!(only(&comparison).numbers(Measure::Input), Some((10, 10)));
    assert!(!is_met(&comparison));
    let text = describe(&comparison, &Skipped::default());
    assert!(text.contains("Compared: 1."), "{text}");
    assert!(text.contains("or usage from before it starts to count: 1."), "{text}");
}

#[test]
fn too_many_sessions_whose_total_is_not_current_prove_nothing() {
    let sessions = |outdated: usize, without_total: usize| {
        let mut messages = Vec::new();
        let mut totals = Vec::new();
        for number in 0..20 + without_total {
            let session = format!("session-{number}");
            let ended_at = if number < outdated { 101 } else { 100 };
            let calls = vec![call("claude-a", tokens(10, 1))];
            messages.push(message(&session, ThreadId::Main, ended_at, calls));
            if number < 20 {
                totals.push(total(&session, 100, vec![usage("claude-a", 10, 1)]));
            }
        }
        comparison_of(&[batch(messages, totals)], &prices())
    };

    assert!(is_met(&sessions(2, 0)));
    // Sessions without a total are no reason to accept more.
    for comparison in [sessions(3, 0), sessions(3, 20)] {
        assert!(!is_met(&comparison));
        let text = describe(&comparison, &Skipped::default());
        assert!(text.contains("BROKEN: At most one in ten of the sessions"), "{text}");
    }
}

#[test]
fn what_cannot_be_read_fails_and_what_is_unknown_is_only_shown() {
    let comparison = session_of(vec![call("claude-a", tokens(10, 1))], vec![usage("claude-a", 10, 1)]);
    let nothing = Skipped::default;
    for (skipped, is_met) in [
        (nothing(), true),
        (Skipped { files: 1, ..nothing() }, false),
        (Skipped { lines: 1, ..nothing() }, false),
        (
            Skipped {
                metadata: 1,
                unknown: 1,
                unmatched_answers: 1,
                unread_files: 1,
                ..nothing()
            },
            true,
        ),
    ] {
        assert_eq!(are_met(&comparison, &skipped), is_met, "{skipped:?}");
        assert_eq!(!describe(&comparison, &skipped).contains("BROKEN"), is_met);
    }
}

#[test]
fn what_one_model_exceeds_hides_nothing_that_another_lacks() {
    let calls = vec![call("claude-a", tokens(0, 1_009)), call("claude-long", tokens(0, 975))];
    let recorded = vec![usage("claude-a", 0, 1_000), usage("claude-long", 0, 1_000)];

    let comparison = session_of(calls, recorded);

    assert_eq!(cases(&comparison), []);
    // 25 of 2,000 are missing, and the 9 that are too many make up for none of them.
    let text = describe(&comparison, &Skipped::default());
    assert!(limit_in(&text, 8).contains("and it is 1.250%."), "{text}");
    let rows = text.lines().filter(|line| line.contains("| Output "));
    let rows: Vec<_> = rows
        .map(|line| line.split('|').skip(1).take(7).map(str::trim).collect::<Vec<_>>())
        .collect();
    assert_eq!(
        rows,
        [
            // Model, measure, sessions, exceeded, recorded, computed, shortfall.
            ["claude-a", "Output", "1", "1", "1000", "1009", "0.000%"],
            ["claude-long", "Output", "1", "0", "1000", "975", "2.500%"],
            ["All", "Output", "2", "1", "2000", "1984", "1.250%"],
            // Measure, sessions, exceeded, none, up to 1%, up to 5%, up to 10%.
            ["Output", "1", "1", "0", "0", "0", "0"],
        ]
    );
}

#[test]
fn every_measure_is_compared_with_what_was_recorded_of_it() {
    let tokens = Tokens {
        input: 10,
        output: 20,
        thinking: None,
        cache_read: 30,
        cache_write_5m: 40,
        cache_write_1h: 50,
    };
    let call = ModelCall {
        web_searches: 2,
        ..call("claude-a", tokens)
    };
    let recorded = RecordedUsage {
        web_searches: 5,
        cache_read_tokens: 61,
        cache_write_tokens: 182,
        cache_write_5m_tokens: Some(81),
        cache_write_1h_tokens: Some(101),
        cost_nanodollars: Some(50_000_000),
        ..usage("claude-a", 21, 41)
    };

    let comparison = session_of(vec![call.clone(), call], vec![recorded]);

    let compared = only(&comparison);
    assert_eq!(
        Measure::ALL.map(|measure| compared.numbers(measure).unwrap()),
        [
            (20, 21),
            (40, 41),
            (60, 61),
            (180, 182),
            (4, 5),
            // 2 x (10 x 4,000 + 20 x 20,000 + 30 x 400 + 40 x 5,000 + 50 x 8,000 + 2 x 10,000,000)
            (42_104_000, 50_000_000),
        ]
    );
    // One more of each: 4,000 + 20,000 + 400 + 5,000 + 8,000 + 10,000,000
    assert_eq!(compared.recorded_usage_cost, Some(52_141_400));
}

#[test]
fn only_the_newest_record_of_a_session_counts() {
    let record = |position, latest_message_at, output| RecordedTotal {
        position,
        ..total("session-1", latest_message_at, vec![usage("claude-a", 0, output)])
    };
    let mut without_message = record(4_000, 0, 9);
    without_message.latest_message_at = None;
    let mut with_another_model = record(1_000, 100, 9);
    with_another_model.usage.push(usage("claude-long", 9, 9));
    let messages = vec![message(
        "session-1",
        ThreadId::Main,
        100,
        vec![call("claude-a", tokens(0, 7))],
    )];
    let totals = vec![
        record(3_000, 90, 9),
        record(2_000, 100, 7),
        with_another_model,
        without_message,
    ];

    let comparison = comparison_of(&[batch(messages, totals)], &prices());

    assert_eq!(only(&comparison).numbers(Measure::Output), Some((7, 7)));
}

#[test]
fn a_record_under_two_sources_counts_once() {
    let work = batch(
        vec![message(
            "session-1",
            ThreadId::Main,
            100,
            vec![call("claude-a", tokens(10, 1))],
        )],
        vec![total("session-1", 100, vec![usage("claude-a", 10, 1)])],
    );
    let renamed = Batch {
        source: "renamed".to_owned(),
        ..work.clone()
    };

    let comparison = comparison_of(&[work, renamed], &prices());

    let compared = only(&comparison);
    assert_eq!(compared.numbers(Measure::Input), Some((10, 10)));
    assert_eq!(compared.numbers(Measure::CostNanodollars), Some((60_000, 60_000)));
}

#[test]
fn a_total_is_exceeded_by_more_than_a_hundredth_of_it_however_small() {
    let computed = |output, recorded| {
        let recorded = usage("claude-a", 0, recorded);
        session_of(vec![call("claude-a", tokens(0, output))], vec![recorded])
    };

    assert_eq!(cases(&computed(1_010, 1_000)), []);
    assert_eq!(
        cases(&computed(1_011, 1_000)),
        [
            (Limit::Excess, Measure::Output, Some(1)),
            (Limit::Excess, Measure::CostNanodollars, Some(20_000)),
        ]
    );
    assert_eq!(cases(&computed(3, 2)).len(), 2);
    assert!(!is_met(&computed(3, 2)));
}

/// One session, whose recorded cost isn't known.
struct Made {
    started_by: Vec<StartedBy>,
    /// Why each message stopped, and its calls.
    main: Vec<(&'static str, Vec<ModelCall>)>,
    subagent: Vec<ModelCall>,
    request: Vec<ModelCall>,
    recorded: Vec<RecordedUsage>,
}

impl Made {
    /// Interactive, with one message that finished.
    fn new(calls: Vec<ModelCall>, recorded: Vec<RecordedUsage>) -> Self {
        Self {
            started_by: vec![StartedBy::Person],
            main: vec![("end_turn", calls)],
            subagent: Vec::new(),
            request: Vec::new(),
            recorded,
        }
    }

    fn batch(self, session: &str) -> Batch {
        let thread = |thread| ThreadKey {
            session: session.to_owned(),
            thread,
        };
        let turns = (0..).zip(self.started_by).map(|(number, started_by)| Turn {
            thread: thread(ThreadId::Main),
            id: format!("turn-{number}"),
            started_at: None,
            started_by: Some(started_by),
        });
        let of_main = (1..).zip(self.main).map(|(at, (stop_reason, calls))| Message {
            stop_reason: Some(stop_reason.to_owned()),
            ..message(session, ThreadId::Main, at, calls)
        });
        let of_subagent = Message {
            stop_reason: Some("end_turn".to_owned()),
            ..message(session, ThreadId::Subagent("agent-1".to_owned()), 50, self.subagent)
        };
        Batch {
            item: session.to_owned(),
            turns: turns.collect(),
            client_requests: vec![ClientRequest {
                id: format!("{session}-request"),
                thread: thread(ThreadId::Main),
                purpose: RequestPurpose::Compaction,
                position: 60,
                started_at: 60,
                ended_at: 60,
                turn: None,
                location: None,
                effort: None,
                model_calls: self.request,
            }],
            ..batch(
                of_main.chain([of_subagent]).collect(),
                vec![total(session, 100, self.recorded)],
            )
        }
    }
}

fn compared(sessions: impl IntoIterator<Item = Made>) -> Comparison {
    let batches = (1..)
        .zip(sessions)
        .map(|(number, made)| made.batch(&format!("session-{number}")));
    comparison_of(&batches.collect::<Vec<_>>(), &prices())
}

fn recorded(model: &str, output: u64, cache_read: u64, cache_write: u64) -> RecordedUsage {
    RecordedUsage {
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        cost_nanodollars: None,
        ..usage(model, 0, output)
    }
}

fn cached(cache_read: u64, cache_write: u64) -> Tokens {
    Tokens {
        cache_read,
        cache_write_5m: cache_write,
        ..Tokens::default()
    }
}

const NONE: [usize; 0] = [];

/// The numbers of the broken limits.
fn broken(comparison: &Comparison) -> Vec<usize> {
    let text = describe(comparison, &Skipped::default());
    let broken: Vec<_> = (1..=10)
        .filter(|number| limit_in(&text, *number).contains("BROKEN"))
        .collect();
    assert_eq!(broken.is_empty(), is_met(comparison), "{text}");
    broken
}

#[test]
fn a_session_run_through_the_sdk_must_be_equal_on_every_measure() {
    use StartedBy::{Person, Sdk, Task};

    let spent = Tokens {
        input: 1_000,
        output: 1_000,
        cache_read: 1_000,
        cache_write_5m: 1_000,
        ..Tokens::default()
    };
    // 1,000 x (4,000 + 20,000 + 400 + 5,000), and 200 searches for 10,000,000 each
    let cost = 29_400_000 + 2_000_000_000;
    let equal = RecordedUsage {
        input_tokens: 1_000,
        web_searches: 200,
        cost_nanodollars: Some(cost),
        ..recorded("claude-a", 1_000, 1_000, 1_000)
    };
    let session = |started_by: &[StartedBy], recorded: &RecordedUsage| {
        let call = ModelCall {
            web_searches: 200,
            ..call("claude-a", spent)
        };
        compared([Made {
            started_by: started_by.to_vec(),
            ..Made::new(vec![call], vec![recorded.clone()])
        }])
    };

    assert_eq!(broken(&session(&[Sdk, Task], &equal)), NONE);
    for measure in Measure::ALL {
        for difference in [-1_i64, 1] {
            let mut other = equal.clone();
            let number = match measure {
                Measure::Input => &mut other.input_tokens,
                Measure::Output => &mut other.output_tokens,
                Measure::CacheRead => &mut other.cache_read_tokens,
                Measure::CacheWrite => &mut other.cache_write_tokens,
                Measure::WebSearches => &mut other.web_searches,
                Measure::CostNanodollars => other.cost_nanodollars.as_mut().unwrap(),
            };
            *number = number.checked_add_signed(difference).unwrap();

            let of_sdk = session(&[Sdk, Task], &other);
            assert_eq!(cases(&of_sdk), [(Limit::SdkSession, measure, Some(1))]);
            assert_eq!(broken(&of_sdk), [3]);
            for started_by in [[Sdk, Person].as_slice(), &[Task], &[]] {
                assert_eq!(broken(&session(started_by, &other)), NONE, "{started_by:?} {measure:?}");
            }
        }
    }
}

#[test]
fn only_haiku_may_lack_something_in_a_session_run_through_the_sdk() {
    let spent = Tokens {
        output: 1_000,
        ..cached(1_000, 1_000)
    };
    let session = |model: &str, recorded: RecordedUsage| {
        compared([Made {
            started_by: vec![StartedBy::Sdk],
            ..Made::new(vec![call(model, spent)], vec![recorded])
        }])
    };
    let haiku = "claude-haiku-5-5";
    let lacking = |model| recorded(model, 2_000, 2_000, 1_010);

    assert_eq!(broken(&session(haiku, lacking(haiku))), NONE);
    assert_eq!(broken(&session("claude-a", lacking("claude-a"))), [3, 8]);
    // Every other limit still holds for it: 1,000 is over 1% above 990, and 87 of 1,087 are over 8%.
    assert_eq!(broken(&session(haiku, recorded(haiku, 990, 1_000, 1_000))), [1]);
    assert_eq!(broken(&session(haiku, recorded(haiku, 1_000, 1_000, 1_087))), [5, 6]);
}

#[test]
fn the_context_of_a_message_is_never_that_of_its_advisor() {
    let advisor = ModelCall {
        kind: ModelCallKind::Advisor,
        ..call("claude-long", cached(5_000, 0))
    };
    let session = |missing: u64| {
        compared([Made::new(
            vec![call("claude-a", cached(100, 0)), advisor.clone()],
            vec![
                recorded("claude-a", 0, 100 + missing, 0),
                recorded("claude-long", 0, 5_000, 0),
            ],
        )])
    };

    assert_eq!(broken(&session(100)), NONE);
    assert_eq!(cases(&session(101)), [(Limit::CacheRead, Measure::CacheRead, Some(1))]);
}

#[test]
fn cache_reads_may_lack_the_context_that_the_main_thread_finished_with() {
    let last_step = Tokens {
        input: 50,
        cache_read: 100,
        cache_write_5m: 20,
        cache_write_1h: 3,
        ..Tokens::default()
    };
    let session = |missing: u64| {
        let session = Made {
            main: vec![
                ("tool_use", vec![call("claude-a", cached(5_000, 0))]),
                (
                    "end_turn",
                    vec![call("claude-a", cached(7_000, 0)), call("claude-a", last_step)],
                ),
                ("end_turn", vec![call("claude-a", cached(200, 0))]),
            ],
            subagent: vec![call("claude-a", cached(9_000, 0))],
            request: vec![call("claude-a", cached(9_000, 0))],
            // 5,000 + 7,000 + 100 + 200 + 9,000 + 9,000 = 30,300 are read, and a suggestion had another model.
            recorded: vec![
                RecordedUsage {
                    input_tokens: 50,
                    ..recorded("claude-a", 0, 30_300 + missing - 120, 23)
                },
                recorded("claude-b", 0, 120, 0),
            ],
            ..Made::new(Vec::new(), Vec::new())
        };
        let other = Made::new(
            vec![call("claude-a", tokens(0, 1))],
            vec![recorded("claude-a", 1, 0, 0)],
        );
        compared([other, session])
    };

    // 100 + 20 + 3, and 200
    assert_eq!(broken(&session(323)), NONE);
    let beyond = session(324);
    assert_eq!(cases(&beyond), [(Limit::CacheRead, Measure::CacheRead, Some(1))]);
    assert_eq!(broken(&beyond), [4]);
    let text = describe(&beyond, &Skipped::default());
    assert!(
        limit_in(&text, 4).contains("324 are missing where 323 may be"),
        "{text}"
    );
    let case = text.trim_end().lines().last().unwrap();
    let cells: Vec<_> = case.split('|').map(str::trim).collect();
    assert_eq!(
        cells,
        ["", "1", "4", "2", "All", "Cache read", "30624", "30300", "1", ""],
        "{text}"
    );
}

#[test]
fn cache_writes_may_lack_a_hundredth_overall_and_eight_in_one_session() {
    let sessions = |missing: [(u64, u64); 2]| {
        compared(missing.map(|(missing, written)| {
            let calls = vec![call("claude-a", cached(0, written - missing))];
            Made::new(calls, vec![recorded("claude-a", 0, 0, written)])
        }))
    };

    // 100 of 10,000 overall, and 80 of 1,000 in one session.
    let at_both_limits = sessions([(20, 9_000), (80, 1_000)]);
    assert_eq!(broken(&at_both_limits), NONE);
    let text = describe(&at_both_limits, &Skipped::default());
    let (overall, in_one) = (limit_in(&text, 5), limit_in(&text, 6));
    assert!(overall.contains("at most 1.0% overall, and they are 1.000%"), "{text}");
    assert!(
        in_one.contains("at most 8.0% in any session, and the most is 8.000%"),
        "{text}"
    );
    let too_many_overall = sessions([(21, 9_000), (80, 1_000)]);
    assert_eq!((broken(&too_many_overall), cases(&too_many_overall)), (vec![5], vec![]));
    let too_many_in_one = sessions([(19, 9_000), (81, 1_000)]);
    assert_eq!(broken(&too_many_in_one), [6]);
    assert_eq!(
        cases(&too_many_in_one),
        [(Limit::CacheWrite, Measure::CacheWrite, Some(1))]
    );
}

#[test]
fn a_model_that_wrote_nothing_on_the_main_thread_may_lack_no_cache_writes() {
    let session = |missing: u64, is_on_main_thread: bool| {
        let nothing = || call("claude-long", cached(0, 0));
        let mut main = vec![call("claude-a", tokens(0, 1))];
        main.extend(is_on_main_thread.then(nothing));
        compared([Made {
            subagent: vec![call("claude-long", cached(0, 1_000 - missing))],
            request: vec![nothing()],
            ..Made::new(
                main,
                vec![recorded("claude-a", 1, 0, 0), recorded("claude-long", 0, 0, 1_000)],
            )
        }])
    };

    assert_eq!(broken(&session(0, false)), NONE);
    assert_eq!(broken(&session(1, true)), NONE);
    let lacking = session(1, false);
    assert_eq!(broken(&lacking), [7]);
    assert_eq!(
        cases(&lacking),
        [(Limit::CacheWriteOfSubagents, Measure::CacheWrite, Some(1))]
    );
    assert_eq!(
        cases(&session(40, false)),
        [(Limit::CacheWriteOfSubagents, Measure::CacheWrite, Some(40))]
    );
}

#[test]
fn output_may_lack_a_hundredth_overall_and_that_of_haiku_is_only_shown() {
    let sessions = |missing: u64| {
        let session = |missing: u64, output: u64| {
            let calls = vec![
                call("claude-a", tokens(0, output - missing)),
                call("claude-haiku-5-5", tokens(0, 500)),
            ];
            Made::new(
                calls,
                vec![
                    recorded("claude-a", output, 0, 0),
                    recorded("claude-haiku-5-5", 1_000, 0, 0),
                ],
            )
        };
        compared([session(0, 9_000), session(missing, 1_000)])
    };

    assert_eq!(broken(&sessions(100)), NONE);
    let lacking = sessions(101);
    assert_eq!((broken(&lacking), cases(&lacking)), (vec![8], vec![]));
    let text = describe(&lacking, &Skipped::default());
    let limit = limit_in(&text, 8);
    assert!(
        limit.contains("it is 1.010%. Haiku's is short by 50.000%, without a limit"),
        "{text}"
    );
}

#[test]
fn a_model_that_is_only_computed_or_only_recorded_is_compared_with_nothing() {
    let comparison = session_of(
        vec![call("claude-a", tokens(10, 1))],
        vec![usage("claude-long", 500, 30)],
    );

    let [computed, recorded] = &comparison.compared[0].models[..] else {
        panic!("{comparison:?}");
    };
    assert_eq!(computed.subject, Subject::Model("claude-a".to_owned()));
    assert_eq!(
        cases(&comparison),
        [
            (Limit::Excess, Measure::Input, Some(10)),
            (Limit::Excess, Measure::Output, Some(1)),
            (Limit::Excess, Measure::CostNanodollars, Some(60_000)),
        ]
    );
    assert_eq!(recorded.subject, Subject::Model("claude-long".to_owned()));
    assert_eq!(recorded.numbers(Measure::Input), Some((0, 500)));
    // 500 x 4,000 + 30 x 20,000
    assert_eq!(recorded.numbers(Measure::CostNanodollars), Some((0, 2_600_000)));
    assert_eq!(recorded.recorded_usage_cost, Some(2_600_000));
}

#[test]
fn a_total_without_a_model_is_compared_with_the_cost_of_the_whole_session() {
    let recorded = RecordedUsage {
        model: None,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        cost_nanodollars: Some(200_000),
        ..usage("", 0, 0)
    };
    let calls = vec![call("claude-a", tokens(10, 1)), call("claude-long", tokens(10, 5))];

    let comparison = session_of(calls, vec![recorded]);

    let compared = only(&comparison);
    assert_eq!(compared.subject, Subject::WholeSession);
    assert_eq!(
        compared.recorded,
        Recorded {
            usage: None,
            cost: Some(200_000)
        }
    );
    assert_eq!(compared.numbers(Measure::Output), None);
    // 10 x 4,000 + 1 x 20,000, and 10 x 4,000 + 5 x 20,000
    assert_eq!(compared.numbers(Measure::CostNanodollars), Some((200_000, 200_000)));
    assert_eq!(cases(&comparison), []);
}

#[test]
fn usage_without_a_model_is_compared_on_its_own() {
    let unnamed = |input| RecordedUsage {
        model: None,
        ..usage("", input, 0)
    };
    for recorded in [vec![unnamed(10)], vec![unnamed(0), usage("claude-a", 10, 0)]] {
        let comparison = session_of(vec![call("claude-a", tokens(10, 0))], recorded);

        let subjects: Vec<_> = comparison.models().map(|one| one.subject.clone()).collect();
        assert_eq!(subjects, [Subject::Model("claude-a".to_owned()), Subject::UnnamedModel]);
    }
}

#[test]
fn only_calls_with_a_long_context_are_priced_as_such() {
    let long = Tokens {
        cache_read: 1_000,
        ..tokens(1, 10)
    };
    let short = Tokens {
        cache_read: 1_000,
        ..tokens(0, 10)
    };
    // 3 x (4,000 + 1,000 x 400 + 10 x 20,000), 1,000 x 400 + 10 x 20,000, and 2,000 x 4,000 that no call has
    let cost = 1_812_000 + 600_000 + 8_000_000;
    let recorded = |cost| RecordedUsage {
        cache_read_tokens: 2_000,
        cost_nanodollars: Some(cost),
        ..usage("claude-long", 2_001, 20)
    };
    let calls = || vec![call("claude-long", long), call("claude-long", short)];

    let comparison = session_of(calls(), vec![recorded(cost)]);
    assert_eq!(only(&comparison).recorded_usage_cost, Some(10_412_000));
    assert_eq!(cases(&comparison), []);

    // Half a percent of the recorded cost either way.
    for (recorded_cost, is_right) in [
        (10_360_200, true),
        (10_360_199, false),
        (10_464_321, true),
        (10_464_322, false),
    ] {
        let faults = cases(&session_of(calls(), vec![recorded(recorded_cost)]));
        let expected = (Limit::Price, Measure::CostNanodollars, Some(1));
        assert_eq!(faults, if is_right { vec![] } else { vec![expected] });
    }
}

#[test]
fn the_costs_of_a_model_are_added_up_over_its_sessions() {
    let session = |cost_nanodollars| {
        let used = tokens(1_000_000, 0);
        let recorded_usage = RecordedUsage {
            cost_nanodollars: Some(cost_nanodollars),
            ..usage("claude-a", 1_000_000, 0)
        };
        let without_cost = recorded("claude-long", 1, 0, 0);
        Made::new(
            vec![call("claude-a", used), call("claude-long", tokens(0, 1))],
            vec![recorded_usage, without_cost],
        )
    };
    let comparison = compared([session(4_000_000_000), session(4_020_000_000)]);

    let text = describe(&comparison, &Skipped::default());

    let rows: Vec<Vec<_>> = text
        .lines()
        .skip_while(|line| *line != "## Recorded usage at Lustrum's prices")
        .skip(4)
        .take_while(|line| !line.is_empty())
        .map(|line| line.trim_matches('|').split('|').map(str::trim).collect())
        .collect();
    // Model, sessions, recorded cost, our cost, difference, largest in a session.
    let expected = ["claude-a", "2", "$8.020000", "$8.000000", "-0.249%", "-0.498%"];
    assert_eq!(rows, [expected], "{text}");
}

#[test]
fn recorded_usage_beyond_the_calls_has_the_price_of_the_day_of_the_total() {
    let prices = [
        price("claude-a", 0, rates()),
        price("claude-a", 150, times(rates(), 2)),
        price("claude-a", 250, times(rates(), 5)),
    ];
    let messages = vec![
        message("session-1", ThreadId::Main, 100, vec![call("claude-a", tokens(1, 0))]),
        message("session-1", ThreadId::Main, 200, vec![call("claude-a", tokens(1, 0))]),
    ];
    let recorded = RecordedUsage {
        web_searches: 3,
        ..usage("claude-a", 4, 0)
    };

    let comparison = comparison_of(
        &[batch(messages, vec![total("session-1", 200, vec![recorded])])],
        &prices,
    );

    // 1 x 4,000 + 1 x 8,000, then 2 x 8,000 + 3 x 10,000,000
    assert_eq!(only(&comparison).recorded_usage_cost, Some(30_028_000));
}

#[test]
fn a_cache_write_of_unknown_lifetime_is_a_5_minute_one_unless_the_calls_say_more() {
    let written = Tokens {
        cache_write_1h: 100,
        ..Tokens::default()
    };
    let cost = |written_5m, written_1h| {
        let recorded = RecordedUsage {
            cache_write_tokens: 130,
            cache_write_5m_tokens: written_5m,
            cache_write_1h_tokens: written_1h,
            ..usage("claude-a", 0, 0)
        };
        let comparison = session_of(vec![call("claude-a", written)], vec![recorded]);
        only(&comparison).recorded_usage_cost
    };

    // 100 x 8,000 + 30 x 5,000
    assert_eq!(cost(Some(30), Some(100)), Some(950_000));
    assert_eq!(cost(Some(10), Some(100)), Some(950_000));
    assert_eq!(cost(None, None), Some(950_000));
    // 110 x 8,000 + 20 x 5,000
    assert_eq!(cost(Some(20), Some(110)), Some(980_000));
}

#[test]
fn a_recorded_cost_without_a_price_to_check_it_with_fails() {
    let comparison = session_of(
        vec![call("claude-unlisted", tokens(1, 1))],
        vec![usage("claude-unlisted", 1, 1)],
    );

    assert_eq!(only(&comparison).computed.unpriced_calls, 1);
    assert_eq!(cases(&comparison), [(Limit::Price, Measure::CostNanodollars, None)]);
}

#[test]
fn a_missing_rate_matters_only_for_usage_that_no_call_has() {
    let incomplete = Price {
        web_search_nanodollars: None,
        ..price(
            "claude-a",
            0,
            TokenRates {
                cache_read: None,
                ..rates()
            },
        )
    };
    let cost = |cache_read_tokens, web_searches| {
        let recorded = RecordedUsage {
            cache_read_tokens,
            web_searches,
            ..usage("claude-a", 12, 1)
        };
        let calls = vec![call("claude-a", tokens(10, 1))];
        let work = batch(
            vec![message("session-1", ThreadId::Main, 100, calls)],
            vec![total("session-1", 100, vec![recorded])],
        );
        only(&comparison_of(&[work], std::slice::from_ref(&incomplete))).recorded_usage_cost
    };

    // 12 x 4,000 + 1 x 20,000
    assert_eq!(cost(0, 0), Some(68_000));
    assert_eq!(cost(1, 0), None);
    assert_eq!(cost(0, 1), None);
}

#[test]
fn nothing_to_compare_is_not_a_success() {
    let comparison = comparison_of(&[], &prices());

    assert!(!is_met(&comparison));
    assert!(describe(&comparison, &Skipped::default()).ends_with("There is nothing to compare.\n"));
}

#[test]
fn failing_cases_are_numbered_and_only_plain_model_names_are_shown() {
    let account = "arn:aws:bedrock:eu-west-1:123456789012:application-inference-profile/pear";
    let comparison = session_of(
        vec![call(account, tokens(300, 0)), call("claude-a", tokens(300, 0))],
        vec![usage(account, 200, 0), usage("claude-a", 200, 0)],
    );

    let text = describe(
        &comparison,
        &Skipped {
            files: 2,
            lines: 3,
            metadata: 4,
            unknown: 5,
            unmatched_answers: 7,
            unread_files: 6,
        },
    );

    let skipped = "Not read: 2 files that can't be, 3 malformed lines, 4 malformed files that describe a subagent, \
                   5 records or parts of an unknown type, 7 answers to unknown requests, and 6 files of sessions that nobody reads. \
                   Calls without a price: 1.";
    assert!(text.contains(skipped), "{text}");
    assert!(!text.contains("arn") && !text.contains("123456789012"), "{text}");
    let cases: Vec<Vec<_>> = text
        .lines()
        .skip_while(|line| *line != "## Failing cases")
        .skip(4)
        .map(|line| line.split('|').map(str::trim).collect())
        .filter(|cells: &Vec<_>| cells.len() == 10)
        .collect();
    // 100 beyond 1% of 200, and 400,000 beyond 1% of 800,000 nano-dollars.
    assert_eq!(
        cases,
        [
            ["", "1", "1", "1", "another model", "Input", "200", "300", "98", ""],
            ["", "2", "2", "1", "another model", "Cost", "$0.000800", "-", "-", ""],
            ["", "3", "1", "1", "claude-a", "Input", "200", "300", "98", ""],
            [
                "",
                "4",
                "1",
                "1",
                "claude-a",
                "Cost",
                "$0.000800",
                "$0.001200",
                "$0.000392",
                ""
            ],
        ]
    );
}

/// The records of one session, with the fields and order of real ones.
fn transcript(recorded_output: u64, recorded_dollars: &str) -> String {
    let title = format!(r#"{{"type":"ai-title","aiTitle":"{MARKER}","sessionId":"{SESSION}"}}"#);
    let step = r#"{"input_tokens":12,"output_tokens":340,"cache_read_input_tokens":5600,"cache_creation_input_tokens":978,"cache_creation":{"ephemeral_5m_input_tokens":78,"ephemeral_1h_input_tokens":900},"type":"message"}"#;
    let reply = format!(
        r#"{{"parentUuid":null,"isSidechain":false,"message":{{"model":"claude-opus-5-5","id":"msg_01","type":"message","role":"assistant","content":[{{"type":"text","text":"{MARKER}"}}],"container":null,"stop_reason":"end_turn","stop_sequence":null,"stop_details":null,"usage":{{"input_tokens":12,"cache_creation_input_tokens":978,"cache_read_input_tokens":5600,"output_tokens":340,"output_tokens_details":{{"thinking_tokens":150}},"server_tool_use":{{"web_search_requests":0,"web_fetch_requests":0}},"service_tier":"standard","cache_creation":{{"ephemeral_1h_input_tokens":900,"ephemeral_5m_input_tokens":78}},"inference_geo":"global","iterations":[{step}],"speed":"standard","fallback_credit":null}},"context_management":null}},"type":"assistant","uuid":"00000000-0000-4000-8000-000000000001","timestamp":"2026-11-02T10:00:01.250Z","userType":"external","entrypoint":"cli","cwd":"C:\\dev\\{MARKER}","sessionId":"{SESSION}","version":"9.1.4","gitBranch":"{MARKER}"}}"#
    );
    let total = format!(
        r#"{{"type":"cost-state","sessionId":"{SESSION}","totalCostUSD":{recorded_dollars},"totalAPIDuration":90000,"totalAPIDurationWithoutRetries":89000,"totalToolDuration":0,"totalLinesAdded":0,"totalLinesRemoved":0,"totalDuration":400000,"startTime":1772445600000,"modelUsage":{{"claude-opus-5-5":{{"inputTokens":12,"outputTokens":{recorded_output},"thinkingTokens":150,"cacheReadInputTokens":5600,"cacheCreationInputTokens":978,"cacheCreationEphemeral5mInputTokens":78,"cacheCreationEphemeral1hInputTokens":900,"webSearchRequests":0,"costUSD":{recorded_dollars}}}}},"hasUnknownModelCost":false}}"#
    );
    format!("{title}\n{reply}\n{total}\n")
}

#[test]
fn a_claude_code_folder_is_compared_without_being_changed_or_quoted() {
    // 12 x 4,000 + 340 x 20,000 + 5,600 x 200 + 78 x 5,000 + 900 x 8,000 nano-dollars
    let of_reply = "0.015558";
    // Another 60 x 20,000 nano-dollars.
    let of_both = "0.016758";
    for (recorded_output, dollars, has_request, is_right) in [
        (340, of_reply, false, true),
        (300, of_reply, false, false),
        (400, of_both, true, true),
        (400, of_both, false, false),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let path: PathBuf = ["projects", "C--dev-orchard", &format!("{SESSION}.jsonl")]
            .iter()
            .collect();
        let path = folder.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let content = transcript(recorded_output, dollars);
        fs::write(&path, &content).unwrap();
        if has_request {
            let request = [
                request_sent(2, "compact"),
                request_prompt(3, 2, "p1"),
                request_answer(4, 3, "compact", "req_1", &fixtures::usage(0, 60, 0, 0, 0, 0)),
            ];
            let log = path.with_extension("").join("subagents").join("model-calls");
            fs::create_dir_all(&log).unwrap();
            let request = request.join("\n").replace("claude-alder-9", "claude-opus-5-5") + "\n";
            fs::write(log.join("calls.jsonl.record"), request).unwrap();
            fs::write(log.join("pears.txt"), "").unwrap();
        }

        let (comparison, skipped) = reconcile(folder.path()).unwrap();

        assert_eq!(
            skipped,
            Skipped {
                unread_files: usize::from(has_request),
                ..Skipped::default()
            }
        );
        let computed_output = if has_request { 400 } else { 340 };
        assert_eq!(
            only(&comparison).numbers(Measure::Output),
            Some((computed_output, recorded_output.into()))
        );
        assert_eq!(is_met(&comparison), is_right);
        let text = describe(&comparison, &skipped);
        for private in [MARKER, SESSION, "orchard", folder.path().to_str().unwrap()] {
            assert!(!text.contains(private), "{text}");
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), content);
        let entries = fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(entries, 1 + usize::from(has_request));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }
}

#[test]
fn what_an_import_could_not_use_is_counted() {
    let folder = tempfile::tempdir().unwrap();
    let project = folder.path().join("projects").join("C--dev-orchard");
    let subagents = project.join(SESSION).join("subagents");
    fs::create_dir_all(&subagents).unwrap();
    let main = transcript(340, "0.015558") + "not a record\n{\"type\":\"fruit-basket\"}\n";
    fs::write(project.join(format!("{SESSION}.jsonl")), main).unwrap();
    fs::write(subagents.join("agent-a1.jsonl"), "").unwrap();
    fs::write(subagents.join("agent-a1.meta.json"), "{").unwrap();
    fs::write(subagents.join("agent-a2.jsonl"), "").unwrap();
    let _unreadable = Unreadable::make(&subagents.join("agent-a2.jsonl"));

    let (comparison, skipped) = reconcile(folder.path()).unwrap();

    assert_eq!(
        skipped,
        Skipped {
            files: 1,
            lines: 1,
            metadata: 1,
            unknown: 1,
            ..Skipped::default()
        }
    );
    assert!(is_met(&comparison) && !are_met(&comparison, &skipped));
}

#[test]
fn an_answer_without_a_known_request_is_shown() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("projects/C--dev-orchard").join(SESSION);
    let log = log.join("subagents").join("model-calls");
    fs::create_dir_all(&log).unwrap();
    let answer = request_answer(4, 3, "compact", "req_1", &fixtures::usage(0, 60, 0, 0, 0, 0));
    fs::write(log.join("calls.jsonl.record"), answer + "\n").unwrap();

    let (comparison, skipped) = reconcile(folder.path()).unwrap();

    assert_eq!(skipped.unmatched_answers, 1);
    assert!(describe(&comparison, &skipped).contains(" 1 answers to unknown requests, "));
}

#[test]
fn a_folder_that_does_not_exist_is_an_error_that_does_not_name_it() {
    let folder = tempfile::tempdir().unwrap();

    let error = reconcile(&folder.path().join("Zebra")).unwrap_err().to_string();

    assert_eq!(error, "the source can't be reached");
}
