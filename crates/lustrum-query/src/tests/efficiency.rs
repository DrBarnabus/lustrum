//! Every expected number here is worked out by hand from the work described.

use lustrum_model::{
    Batch, BucketSize, ClientRequest, Compaction, DateRange, EfficiencyBucket, Filter, ModelCall, Outcome, ThreadKey,
    ThreadKind, Tokens, Weekday,
};

use super::{
    facts::{SOURCES, batch, client_request, main_thread},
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
        compactions: 0,
        median_tokens_before_compaction: None,
        succeeded_tool_calls: 0,
        failed_tool_calls: 0,
    }
}

#[test]
fn each_day_has_its_tokens_compactions_and_failures() {
    let (fixture, replica) = copy_of(work());
    let efficiency = efficiency(&fixture, &replica, weekend());

    let sunday = EfficiencyBucket {
        tokens: Tokens {
            input: 10 + 5 + 20,
            // The client request read 50 of them.
            cache_read: 30 + 5 + 50,
            ..Tokens::default()
        },
        compactions: 5,
        // Of 80,000, 90,000, 100,000 and 150,000
        median_tokens_before_compaction: Some(90_000),
        succeeded_tool_calls: 2,
        failed_tool_calls: 1,
        ..nothing("2026-10-24T23:00Z")
    };
    let monday = EfficiencyBucket {
        tokens: Tokens {
            output: 1,
            ..Tokens::default()
        },
        compactions: 1,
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

#[test]
fn a_compaction_belongs_to_the_message_before_it() {
    let (fixture, replica) = copy_of(work());
    let compactions = |change: fn(&mut Filter)| {
        let mut filter = weekend();
        change(&mut filter);
        let buckets = efficiency(&fixture, &replica, filter).buckets;
        let compactions = buckets.iter().map(|bucket| bucket.compactions).sum::<u64>();
        (compactions, buckets[1].median_tokens_before_compaction)
    };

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
fn each_day_has_only_what_happened_in_the_chosen_hours_and_threads() {
    let (fixture, replica) = copy_of(work());
    let days = |filter| {
        let buckets = efficiency(&fixture, &replica, filter).buckets;
        let compactions = compactions_of(&buckets);
        let tokens: Vec<_> = buckets.iter().map(|bucket| bucket.tokens.total()).collect();
        (compactions, tokens)
    };
    let none = (0, None);

    // The request and the second message
    let at_ten = days(in_hours(&[Weekday::Sunday], &[10], weekend()));
    assert_eq!(at_ten, (vec![none, (1, Some(150_000)), none], vec![0, 50 + 10, 0]));
    // Its message began at half past twelve, and still says which branch it is on.
    let at_one = Filter {
        branches: vec![Some("main".to_owned())],
        ..in_hours(&[], &[13], weekend())
    };
    assert_eq!(days(at_one), (vec![none, (1, Some(100_000)), none], vec![0, 0, 0]));

    let main_threads = days(of_threads(&[ThreadKind::MainThread], weekend()));
    // Of 80,000 and 150,000, with one of unknown size
    assert_eq!(main_threads.0, [none, (3, Some(80_000)), (1, None)]);
    let reviewers = days(of_threads(&[of_type("reviewer")], weekend()));
    assert_eq!(reviewers, (vec![none, (2, Some(90_000)), none], vec![0, 20, 0]));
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
            efficiency(&fixture, &replica, filter).buckets[1].compactions,
            expected,
            "{branch}"
        );
    }
}

/// How many compactions each bucket has, and their median size.
fn compactions_of(buckets: &[EfficiencyBucket]) -> Vec<(u64, Option<u64>)> {
    let compactions = buckets.iter();
    compactions
        .map(|bucket| (bucket.compactions, bucket.median_tokens_before_compaction))
        .collect()
}

#[test]
fn a_compaction_on_the_edge_of_a_bucket_is_in_the_later_one() {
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
    let buckets = efficiency(&fixture, &replica, weekend()).buckets;
    assert_eq!(compactions_of(&buckets), [(2, Some(2)), (1, Some(4)), (1, Some(5))]);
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
        // Half past one twice, and the moment at which the clocks go back.
        compactions: vec![
            compaction(one(), "2026-10-25T00:30Z", Some(10)),
            compaction(one(), "2026-10-25T01:00Z", Some(20)),
            compaction(one(), "2026-10-25T01:30Z", Some(30)),
        ],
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
        compactions: 1,
        median_tokens_before_compaction: Some(10),
        ..nothing("2026-10-25T00:00Z")
    };
    let second = EfficiencyBucket {
        compactions: 2,
        median_tokens_before_compaction: Some(20),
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
