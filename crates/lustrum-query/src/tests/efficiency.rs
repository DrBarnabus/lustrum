//! Every expected number here is worked out by hand from the work described.

use lustrum_model::{
    Batch, BucketSize, ClientRequest, Compaction, Compactions, DateRange, Efficiency, EfficiencyBucket, Filter,
    ModelCall, NamedSession, NamedSubagent, Outcome, Session, SessionCompaction, SessionKey, ThreadId, ThreadKey,
    ThreadKind, Tokens, Weekday,
};

use super::{
    facts::{AGENT, SOURCES, batch, client_request, main_thread},
    overview::{in_hours, of_threads, of_type, project_key, sunday},
    work::*,
};

fn compaction(thread: ThreadKey, occurred_at: &str, tokens_before: Option<u64>) -> Compaction {
    Compaction {
        thread,
        id: format!("compaction-{occurred_at}"),
        occurred_at: at(occurred_at),
        triggered_by: None,
        tokens_before,
        tokens_after: None,
        duration_ms: None,
    }
}

fn cached(model: &str, input: u64, cache_read: u64) -> ModelCall {
    let mut call = call(model, input, 0);
    call.tokens.cache_read = cache_read;
    call
}

/// On Sunday, the main thread changes from `main` to `till` at 10:30, between two compactions. The subagent compacts
/// before its only message and at the moment that it ends. Another session has a compaction and no message at all.
fn work() -> [Batch; 2] {
    let one = || main_thread("session-1");
    let reviewer = || agent("session-1", "agent-1");
    let mut first = on_branch(
        "main",
        said(
            "first",
            one(),
            "2026-10-25T09:00Z",
            "2026-10-25T09:01Z",
            vec![cached("model-a", 10, 30)],
        ),
    );
    first.tool_calls = ["good-1", "good-2", "bad", "denied", "unfinished"]
        .map(|id| tool_call(id, "Shell", "2026-10-25T09:00Z"))
        .to_vec();
    let finished = |id, outcome| result(id, "2026-10-25T09:01Z", outcome, None);
    let home = Batch {
        sessions: vec![session("session-1", Some("shop")), session("session-2", Some("shop"))],
        threads: vec![subagent(reviewer(), Some("reviewer"))],
        messages: vec![
            first,
            on_branch(
                "till",
                said(
                    "second",
                    one(),
                    "2026-10-25T10:30Z",
                    "2026-10-25T10:31Z",
                    vec![cached("model-c", 5, 5)],
                ),
            ),
            on_branch(
                "main",
                said(
                    "of-agent",
                    reviewer(),
                    "2026-10-25T12:30Z",
                    "2026-10-25T13:00Z",
                    vec![cached("model-b", 20, 0)],
                ),
            ),
        ],
        client_requests: vec![ClientRequest {
            started_at: at("2026-10-25T10:00Z"),
            ended_at: at("2026-10-25T10:01Z"),
            model_calls: vec![cached("model-a", 0, 50)],
            ..client_request("request-1", 0)
        }],
        tool_results: vec![
            finished("good-1", Outcome::Succeeded),
            finished("good-2", Outcome::Succeeded),
            finished("bad", Outcome::Failed),
            finished("denied", Outcome::Denied),
        ],
        compactions: vec![
            compaction(one(), "2026-10-25T10:00Z", Some(150_000)),
            compaction(one(), "2026-10-25T11:00Z", None),
            compaction(reviewer(), "2026-10-25T12:00Z", Some(90_000)),
            compaction(reviewer(), "2026-10-25T13:00Z", Some(100_000)),
            compaction(main_thread("session-2"), "2026-10-25T14:00Z", Some(80_000)),
        ],
        ..batch("home-1")
    };
    let mut only = said(
        "only",
        main_thread("session-3"),
        "2026-10-26T10:00Z",
        "2026-10-26T10:00Z",
        vec![call("model-a", 0, 1)],
    );
    only.tool_calls = vec![tool_call("elsewhere", "Shell", "2026-10-26T10:00Z")];
    let work = Batch {
        sessions: vec![session("session-3", Some("site"))],
        messages: vec![only],
        tool_results: vec![result("elsewhere", "2026-10-26T10:03Z", Outcome::Failed, None)],
        compactions: vec![compaction(main_thread("session-3"), "2026-10-26T10:05Z", None)],
        ..from_second_source("work-1")
    };
    [home, work]
}

fn weekend() -> Filter {
    Filter::new(LONDON, dates("2026-10-24", "2026-10-26"))
}

fn nothing(starts_at: &str) -> EfficiencyBucket {
    EfficiencyBucket {
        starts_at: at(starts_at),
        tokens: Tokens::default(),
        succeeded_tool_calls: 0,
        failed_tool_calls: 0,
    }
}

#[test]
fn each_day_has_its_tokens_and_failures() {
    let (fixture, replica) = copy_of(work());
    let efficiency = efficiency(&fixture, &replica, weekend());

    let sunday = EfficiencyBucket {
        tokens: Tokens {
            input: 10 + 5 + 20,
            // The client request read 50 of them.
            cache_read: 30 + 5 + 50,
            ..Tokens::default()
        },
        succeeded_tool_calls: 2,
        failed_tool_calls: 1,
        ..nothing("2026-10-24T23:00Z")
    };
    let monday = EfficiencyBucket {
        tokens: Tokens {
            output: 1,
            ..Tokens::default()
        },
        failed_tool_calls: 1,
        ..nothing("2026-10-26T00:00Z")
    };
    assert_eq!(efficiency.bucket_size, BucketSize::Day);
    assert_eq!(efficiency.buckets, [nothing("2026-10-23T23:00Z"), sunday, monday]);
    let rates = efficiency.buckets.iter();
    let rates: Vec<_> = rates
        .map(|bucket| (bucket.tokens.cache_hit_rate(), bucket.failure_rate()))
        .collect();
    assert_eq!(
        rates,
        [(None, None), (Some(85.0 / 120.0), Some(1.0 / 3.0)), (None, Some(1.0))]
    );
}

fn compactions_of(efficiency: &Efficiency) -> (u64, Option<u64>) {
    let Compactions {
        total,
        median_tokens_before,
        ..
    } = efficiency.compactions;
    (total, median_tokens_before)
}

#[test]
fn every_compaction_is_listed_with_its_place_time_and_sizes() {
    let key = |id: &str| SessionKey {
        agent_type: AGENT.to_owned(),
        id: id.to_owned(),
    };
    let reviewer = || agent("session-1", "agent-1");
    let compacted =
        |thread: ThreadKey, occurred_at, triggered_by: Option<&str>, tokens_before, tokens_after| Compaction {
            triggered_by: triggered_by.map(str::to_owned),
            tokens_after,
            ..compaction(thread, occurred_at, tokens_before)
        };
    let main = compacted(
        main_thread("session-1"),
        "2026-10-25T12:00Z",
        Some("auto"),
        Some(160_000),
        Some(20_000),
    );
    let by_hand = compacted(
        reviewer(),
        "2026-10-25T10:00Z",
        Some("manual"),
        Some(90_000),
        Some(9_000),
    );
    let unknown = compacted(main_thread("session-2"), "2026-10-25T11:00Z", None, None, None);
    let (fixture, replica) = copy_of([Batch {
        sessions: vec![
            Session {
                title: Some("Mend the till".to_owned()),
                ..session("session-1", Some("shop"))
            },
            session("session-2", None),
            session("session-3", None),
        ],
        threads: vec![subagent(reviewer(), Some("reviewer"))],
        compactions: vec![main, by_hand, unknown],
        ..batch("item-1")
    }]);

    let efficiency = efficiency(&fixture, &replica, weekend());

    let listed = |session, thread, id: &str, occurred_at, triggered_by: Option<&str>, tokens_before, tokens_after| {
        SessionCompaction {
            session: key(session),
            thread,
            id: format!("compaction-{id}"),
            occurred_at: at(occurred_at),
            triggered_by: triggered_by.map(str::to_owned),
            tokens_before,
            tokens_after,
        }
    };
    let expected = [
        listed(
            "session-1",
            reviewer().thread,
            "2026-10-25T10:00Z",
            "2026-10-25T10:00Z",
            Some("manual"),
            Some(90_000),
            Some(9_000),
        ),
        listed(
            "session-2",
            ThreadId::Main,
            "2026-10-25T11:00Z",
            "2026-10-25T11:00Z",
            None,
            None,
            None,
        ),
        listed(
            "session-1",
            ThreadId::Main,
            "2026-10-25T12:00Z",
            "2026-10-25T12:00Z",
            Some("auto"),
            Some(160_000),
            Some(20_000),
        ),
    ];
    assert_eq!(efficiency.compactions.latest, expected);
    assert_eq!(compactions_of(&efficiency), (3, Some(90_000)));
    // None of them counts in this period, so there are no findings, but the compactions still have names.
    assert_eq!(efficiency.findings().total, 0);
    let named = [
        NamedSession {
            session: key("session-1"),
            title: Some("Mend the till".to_owned()),
            project: Some(project("shop")),
            subagents: vec![NamedSubagent {
                id: "agent-1".to_owned(),
                subagent_type: Some("reviewer".to_owned()),
            }],
        },
        NamedSession {
            session: key("session-2"),
            title: None,
            project: None,
            subagents: Vec::new(),
        },
    ];
    assert_eq!(efficiency.sessions, named);
}

#[test]
fn only_the_latest_compactions_are_listed_but_all_of_them_count() {
    const MORE: u64 = Compactions::MOST as u64 + 2;
    let start = at("2026-10-25T10:00Z");
    let (fixture, replica) = copy_of([Batch {
        compactions: (0..MORE)
            .map(|number| Compaction {
                id: format!("compaction-{number}"),
                occurred_at: start + number as i64,
                ..compaction(main_thread("session-1"), "2026-10-25T10:00Z", Some(number))
            })
            .collect(),
        ..batch("item-1")
    }]);
    let efficiency = efficiency(&fixture, &replica, weekend());

    assert_eq!(compactions_of(&efficiency), (MORE, Some(MORE / 2 - 1)));
    let sizes = efficiency.compactions.latest.iter().map(|one| one.tokens_before);
    assert!(sizes.eq((2..MORE).map(Some)));
}

#[test]
fn a_compaction_belongs_to_the_message_before_it() {
    let (fixture, replica) = copy_of(work());
    let compactions = |change: fn(&mut Filter)| {
        let mut filter = weekend();
        change(&mut filter);
        compactions_of(&efficiency(&fixture, &replica, filter))
    };

    // Of 80,000, 90,000, 100,000 and 150,000
    assert_eq!(compactions(|_| {}), (6, Some(90_000)));
    assert_eq!(
        compactions(|filter| filter.projects = vec![project_key("shop")]),
        (5, Some(90_000))
    );
    assert_eq!(
        compactions(|filter| filter.projects = vec![project_key("site")]),
        (1, None)
    );
    assert_eq!(
        compactions(|filter| filter.sources = vec![SOURCES[0].to_owned()]),
        (4, Some(100_000))
    );
    assert_eq!(
        compactions(|filter| filter.sources = vec![SOURCES[1].to_owned()]),
        (1, None)
    );
    // 10:00, and both of the subagent's.
    assert_eq!(
        compactions(|filter| filter.branches = vec![Some("main".to_owned())]),
        (3, Some(100_000))
    );
    assert_eq!(
        compactions(|filter| filter.branches = vec![Some("till".to_owned())]),
        (1, None)
    );
    // The other source's message has no branch, and session 2 has no message.
    assert_eq!(compactions(|filter| filter.branches = vec![None]), (2, Some(80_000)));
    assert_eq!(
        compactions(|filter| filter.models = vec![Some("model-b".to_owned())]),
        (2, Some(90_000))
    );
    assert_eq!(
        compactions(|filter| filter.models = vec![Some("model-c".to_owned())]),
        (1, None)
    );
}

#[test]
fn only_what_happened_in_the_chosen_hours_and_threads_counts() {
    let (fixture, replica) = copy_of(work());
    let days = |filter| {
        let efficiency = efficiency(&fixture, &replica, filter);
        let tokens: Vec<_> = efficiency.buckets.iter().map(|bucket| bucket.tokens.total()).collect();
        (compactions_of(&efficiency), tokens)
    };

    // The request and the second message
    let at_ten = days(in_hours(&[Weekday::Sunday], &[10], weekend()));
    assert_eq!(at_ten, ((1, Some(150_000)), vec![0, 50 + 10, 0]));
    // Its message began at half past twelve, and still says which branch it is on.
    let at_one = Filter {
        branches: vec![Some("main".to_owned())],
        ..in_hours(&[], &[13], weekend())
    };
    assert_eq!(days(at_one), ((1, Some(100_000)), vec![0, 0, 0]));

    let main_threads = days(of_threads(&[ThreadKind::MainThread], weekend()));
    // Of 80,000 and 150,000, with two of unknown size
    assert_eq!(main_threads.0, (4, Some(80_000)));
    let reviewers = days(of_threads(&[of_type("reviewer")], weekend()));
    assert_eq!(reviewers, ((2, Some(90_000)), vec![0, 20, 0]));
    let failures = |filter| {
        let buckets = efficiency(&fixture, &replica, filter).buckets;
        buckets.iter().map(|bucket| bucket.failed_tool_calls).sum::<u64>()
    };
    assert_eq!(failures(in_hours(&[], &[9], weekend())), 1);
    assert_eq!(failures(in_hours(&[], &[11], weekend())), 0);
}

#[test]
fn a_compaction_at_the_moment_of_a_message_belongs_to_it() {
    let one = || main_thread("session-1");
    let (fixture, replica) = copy_of([Batch {
        messages: vec![
            on_branch(
                "main",
                said("first", one(), "2026-10-25T09:00Z", "2026-10-25T09:05Z", Vec::new()),
            ),
            on_branch(
                "till",
                said("second", one(), "2026-10-25T09:10Z", "2026-10-25T09:11Z", Vec::new()),
            ),
        ],
        compactions: vec![compaction(one(), "2026-10-25T09:10Z", Some(1_000))],
        ..batch("item-1")
    }]);
    for (branch, expected) in [("main", 0), ("till", 1)] {
        let filter = Filter {
            branches: vec![Some(branch.to_owned())],
            ..weekend()
        };
        assert_eq!(
            efficiency(&fixture, &replica, filter).compactions.total,
            expected,
            "{branch}"
        );
    }
}

#[test]
fn a_compaction_counts_from_the_first_moment_of_the_period_until_its_end() {
    let one = || main_thread("session-1");
    let (fixture, replica) = copy_of([Batch {
        compactions: vec![
            compaction(one(), "2026-10-23T22:59:59.999Z", Some(1)),
            compaction(one(), "2026-10-23T23:00Z", Some(2)),
            compaction(one(), "2026-10-24T22:59:59.999Z", Some(3)),
            compaction(one(), "2026-10-24T23:00Z", Some(4)),
            compaction(one(), "2026-10-26T23:59:59.999Z", Some(5)),
            compaction(one(), "2026-10-27T00:00Z", Some(6)),
        ],
        ..batch("item-1")
    }]);
    let efficiency = efficiency(&fixture, &replica, weekend());
    assert_eq!(compactions_of(&efficiency), (4, Some(3)));
    let sizes = efficiency.compactions.latest.iter().map(|one| one.tokens_before);
    assert_eq!(sizes.collect::<Vec<_>>(), [Some(2), Some(3), Some(4), Some(5)]);
}

#[test]
fn an_hour_that_the_clocks_repeat_has_two_buckets() {
    let one = || main_thread("session-1");
    let mut said = said(
        "message-1",
        one(),
        "2026-10-25T00:30Z",
        "2026-10-25T01:30Z",
        vec![cached("model-a", 1, 0)],
    );
    said.tool_calls = vec![tool_call("later", "Shell", "2026-10-25T01:59Z")];
    let (fixture, replica) = copy_of([Batch {
        messages: vec![said],
        tool_results: vec![result("later", "2026-10-25T02:01Z", Outcome::Failed, None)],
        ..batch("item-1")
    }]);
    let efficiency = efficiency(&fixture, &replica, sunday());

    assert_eq!(
        (efficiency.bucket_size, efficiency.buckets.len()),
        (BucketSize::Hour, 25)
    );
    let first = EfficiencyBucket {
        tokens: Tokens {
            input: 1,
            ..Tokens::default()
        },
        ..nothing("2026-10-25T00:00Z")
    };
    let second = EfficiencyBucket {
        failed_tool_calls: 1,
        ..nothing("2026-10-25T01:00Z")
    };
    let expected = [
        nothing("2026-10-24T23:00Z"),
        first,
        second,
        nothing("2026-10-25T02:00Z"),
    ];
    assert_eq!(efficiency.buckets[..4], expected);
}

#[test]
fn a_database_without_data_has_empty_trends() {
    let (fixture, replica) = copy_of([]);
    let all_time = efficiency(&fixture, &replica, Filter::new(LONDON, DateRange::default()));
    assert_eq!((all_time.period, all_time.buckets), (None, vec![]));
    let starts = ["2026-10-23T23:00Z", "2026-10-24T23:00Z", "2026-10-26T00:00Z"];
    assert_eq!(efficiency(&fixture, &replica, weekend()).buckets, starts.map(nothing));
}
