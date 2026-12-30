use std::convert::Infallible;

use super::*;
use crate::{Outcome, ToolKind};

const MAIN: ThreadId = ThreadId::Main;

fn agent(number: u32) -> ThreadId {
    ThreadId::Subagent(format!("agent-{number}"))
}

fn session(id: &str) -> SessionKey {
    SessionKey {
        agent_type: "agent-a".to_owned(),
        id: id.to_owned(),
    }
}

/// A call of `cargo build` that takes a second from its exact start.
fn called<'a>(id: &'a str, started_at: Timestamp, outcome: impl Into<Option<Outcome>>) -> CallFacts<'a> {
    let outcome = outcome.into();
    CallFacts {
        thread: &MAIN,
        id,
        tool: "Shell",
        kind: ToolKind::Shell,
        descriptor: Some("cargo build"),
        started_at,
        has_exact_start: true,
        ended_at: outcome.map(|_| started_at + 1_000),
        outcome,
        result_bytes: Some(10),
        passes_filter: true,
    }
}

fn found_in_calls<'a>(calls: impl IntoIterator<Item = CallFacts<'a>>) -> Vec<Finding> {
    let mut detector = Detector::<()>::default();
    for call in calls {
        detector.add_tool_call(&call);
    }
    let Ok(findings) = detector.finish(&session("session-1"), |()| Err(())) else {
        panic!("no message was added");
    };
    findings
}

fn evidence(findings: &[Finding]) -> Vec<Evidence> {
    findings.iter().map(|finding| finding.evidence.clone()).collect()
}

fn ids(finding: &Finding) -> Vec<&str> {
    finding.involved.iter().map(|involved| involved.id.as_str()).collect()
}

mod repeated_failure {
    use super::{Outcome::*, *};

    fn failures(descriptor: Option<&str>, failures: u64) -> Evidence {
        Evidence::RepeatedFailure {
            tool: "Shell".to_owned(),
            descriptor: descriptor.map(str::to_owned),
            failures,
        }
    }

    fn found(outcomes: &[Option<Outcome>]) -> Vec<Evidence> {
        let calls = (0..).zip(outcomes).map(|(at, outcome)| called("call", at, *outcome));
        evidence(&found_in_calls(calls))
    }

    #[test]
    fn it_takes_three_in_a_row() {
        let [failed, succeeded] = [Some(Failed), Some(Succeeded)];
        let of = |count| failures(Some("cargo build"), count);

        assert_eq!(found(&[failed; 2]), []);
        assert_eq!(found(&[failed; 3]), [of(3)]);
        assert_eq!(found(&[failed; 4]), [of(4)]);
        assert_eq!(found(&[failed, failed, succeeded, failed, failed]), []);
        assert_eq!(
            found(&[failed, failed, failed, succeeded, failed, failed, failed, failed]),
            [of(4), of(3)]
        );
    }

    #[test]
    fn a_denied_or_unfinished_call_neither_counts_nor_ends_the_row() {
        let failed = Some(Failed);
        for ignored in [Some(Denied), None] {
            assert_eq!(found(&[failed, failed, ignored]), []);
            assert_eq!(
                found(&[failed, ignored, failed, ignored, failed]),
                [failures(Some("cargo build"), 3)]
            );
        }
    }

    #[test]
    fn only_the_same_tool_descriptor_and_thread_make_a_row_and_nothing_else_ends_it() {
        let other_thread = agent(1);
        let failed = |at| called("call", at, Failed);
        let others = [
            CallFacts {
                thread: &other_thread,
                ..called("other", 1, Succeeded)
            },
            CallFacts {
                tool: "Other shell",
                ..called("other", 1, Succeeded)
            },
            CallFacts {
                descriptor: Some("cargo test"),
                ..called("other", 1, Succeeded)
            },
            CallFacts {
                descriptor: None,
                ..called("other", 1, Succeeded)
            },
        ];
        for other in others {
            let found = found_in_calls([failed(0), other, failed(2), failed(3)]);
            assert_eq!(evidence(&found), [failures(Some("cargo build"), 3)], "{other:?}");
            let failed_other = CallFacts {
                outcome: Some(Failed),
                ..other
            };
            assert_eq!(found_in_calls([failed(0), failed_other, failed(2)]), [], "{other:?}");
        }
    }

    #[test]
    fn calls_without_a_descriptor_are_alike() {
        let calls = (0..3).map(|at| CallFacts {
            descriptor: None,
            ..called("call", at, Failed)
        });
        assert_eq!(evidence(&found_in_calls(calls)), [failures(None, 3)]);
    }

    #[test]
    fn it_says_which_calls_failed_and_when() {
        let thread = agent(1);
        let calls = [("one", 5), ("two", 7), ("three", 9)].map(|(id, at)| CallFacts {
            thread: &thread,
            ..called(id, at, Failed)
        });

        let [found] = found_in_calls(calls).try_into().unwrap();

        assert_eq!((found.first_at, found.last_at), (5, 9));
        assert_eq!(
            (found.thread, found.avoidable_nanodollars),
            (Some(thread.clone()), None)
        );
        let involved = [("one", 5), ("two", 7), ("three", 9)].map(|(id, occurred_at)| Involved {
            thread: thread.clone(),
            id: id.to_owned(),
            occurred_at,
        });
        assert_eq!(found.involved, involved);
    }

    #[test]
    fn a_long_row_lists_its_first_calls_and_counts_all_of_them() {
        let names: Vec<_> = (0..30).map(|number| format!("call-{number}")).collect();
        let calls = (0..).zip(&names).map(|(at, id)| called(id, at, Failed));

        let [found] = found_in_calls(calls).try_into().unwrap();

        assert_eq!((found.evidence.count(), found.last_at), (30, 29));
        assert_eq!(ids(&found), names[..MOST_INVOLVED]);
    }
}

mod oversized_result {
    use super::*;

    fn result<'a>(id: &'a str, at: Timestamp, bytes: impl Into<Option<u64>>) -> CallFacts<'a> {
        CallFacts {
            result_bytes: bytes.into(),
            ..called(id, at, Outcome::Succeeded)
        }
    }

    fn results(results: u64, largest_bytes: u64, total_bytes: u64) -> Evidence {
        Evidence::OversizedResult {
            tool: "Shell".to_owned(),
            results,
            largest_bytes,
            total_bytes,
        }
    }

    #[test]
    fn it_takes_more_than_a_hundred_thousand_bytes() {
        for (bytes, expected) in [
            (None, vec![]),
            (Some(99_999), vec![]),
            (Some(100_000), vec![]),
            (Some(100_001), vec![results(1, 100_001, 100_001)]),
        ] {
            assert_eq!(evidence(&found_in_calls([result("call", 0, bytes)])), expected);
        }
    }

    #[test]
    fn those_of_one_tool_in_a_thread_are_one_finding() {
        let thread = agent(1);
        let calls = [
            result("one", 0, 100_002),
            result("small", 1, 5),
            CallFacts {
                descriptor: Some("git log"),
                outcome: Some(Outcome::Failed),
                ..result("two", 2, 100_005)
            },
            CallFacts {
                thread: &thread,
                ..result("three", 3, 100_009)
            },
        ];

        let found = found_in_calls(calls);

        assert_eq!(
            evidence(&found),
            [results(2, 100_005, 200_007), results(1, 100_009, 100_009)]
        );
        assert_eq!(ids(&found[0]), ["one", "two"]);
        assert_eq!(found[1].thread, Some(agent(1)));
    }

    #[test]
    fn a_call_that_was_denied_has_no_result() {
        let denied = CallFacts {
            outcome: Some(Outcome::Denied),
            ..result("call", 0, 200_000)
        };
        assert_eq!(found_in_calls([denied]), []);
    }

    #[test]
    fn an_image_that_was_read_does_not_count() {
        let count = |kind, path| {
            let call = CallFacts {
                kind,
                descriptor: path,
                ..result("call", 0, 200_000)
            };
            found_in_calls([call]).len()
        };
        for image in [
            "a.png",
            "a.jpg",
            "a.jpeg",
            "a.gif",
            "a.webp",
            r"C:\pears\a.b.PNG",
            "/pears/a.Jpeg",
        ] {
            assert_eq!(count(ToolKind::FileRead, Some(image)), 0, "{image}");
            assert_eq!(count(ToolKind::Shell, Some(image)), 1, "{image}");
        }
        for other in [
            None,
            Some("png"),
            Some("/pears.png/a"),
            Some("a.png.txt"),
            Some("a.svg"),
        ] {
            assert_eq!(count(ToolKind::FileRead, other), 1, "{other:?}");
        }
    }

    #[test]
    fn the_largest_are_listed_in_the_order_of_time() {
        let names: Vec<_> = (0..30).map(|number| format!("call-{number}")).collect();
        let calls = (0..).zip(&names).map(|(at, id)| {
            let bytes = if (5..25).contains(&at) { 300_000 } else { 200_000 };
            result(id, at, bytes)
        });

        let [found] = found_in_calls(calls).try_into().unwrap();

        assert_eq!(found.evidence.count(), 30);
        assert_eq!((found.first_at, found.last_at), (0, 29));
        assert_eq!(ids(&found), names[5..25]);
    }
}

mod repeated_read {
    use super::{Outcome::*, *};

    const PATH: &str = "/home/sam/orchard/pears.rs";

    fn read(at: Timestamp) -> CallFacts<'static> {
        CallFacts {
            tool: "Read",
            kind: ToolKind::FileRead,
            descriptor: Some(PATH),
            ..called("read", at, Succeeded)
        }
    }

    fn edit(at: Timestamp, outcome: Option<Outcome>) -> CallFacts<'static> {
        CallFacts {
            tool: "Edit",
            kind: ToolKind::FileEdit,
            descriptor: Some(PATH),
            ..called("edit", at, outcome)
        }
    }

    fn reads(path: &str, reads: u64) -> Evidence {
        Evidence::RepeatedRead {
            path: path.to_owned(),
            reads,
            result_bytes: 10,
        }
    }

    #[test]
    fn it_takes_four_reads() {
        for (count, expected) in [(3, vec![]), (4, vec![reads(PATH, 4)]), (5, vec![reads(PATH, 5)])] {
            assert_eq!(evidence(&found_in_calls((0..count).map(read))), expected);
        }
    }

    #[test]
    fn only_results_of_the_same_size_count_together() {
        let sized = |result_bytes| {
            move |at| CallFacts {
                result_bytes,
                ..read(at)
            }
        };
        let small = || (0..8).step_by(2).map(sized(Some(10)));
        let large = |reads| (1..8).step_by(2).map(sized(Some(20))).take(reads);
        let of_large = Evidence::RepeatedRead {
            path: PATH.to_owned(),
            reads: 4,
            result_bytes: 20,
        };
        let found = |mut calls: Vec<CallFacts<'static>>| {
            calls.sort_by_key(|call| call.started_at);
            evidence(&found_in_calls(calls))
        };

        assert_eq!(found(small().chain(large(3)).collect()), [reads(PATH, 4)]);
        assert_eq!(found(small().chain(large(4)).collect()), [of_large, reads(PATH, 4)]);
        assert_eq!(found(small().take(3).chain(large(3)).collect()), []);
        assert_eq!(found((0..8).map(sized(None)).collect()), []);
    }

    #[test]
    fn an_edit_that_may_have_changed_the_file_starts_the_count_again() {
        for (outcome, may_have_changed) in [
            (Some(Succeeded), true),
            (None, true),
            (Some(Failed), false),
            (Some(Denied), false),
        ] {
            let edited_after = |count| {
                let calls = (0..count).map(read).chain([edit(count, outcome)]);
                evidence(&found_in_calls(calls.chain((10..13).map(read))))
            };
            let (after_three, after_four) = if may_have_changed {
                (vec![], reads(PATH, 4))
            } else {
                (vec![reads(PATH, 6)], reads(PATH, 7))
            };
            assert_eq!(edited_after(3), after_three, "{outcome:?}");
            assert_eq!(edited_after(4), [after_four], "{outcome:?}");
        }
    }

    #[test]
    fn an_edit_of_another_thread_counts_and_one_of_another_file_does_not() {
        let thread = agent(1);
        let by_another = CallFacts {
            thread: &thread,
            ..edit(3, Some(Succeeded))
        };
        let of_another = CallFacts {
            descriptor: Some("/home/sam/orchard/plums.rs"),
            ..edit(3, Some(Succeeded))
        };
        let with = |edit| evidence(&found_in_calls([read(1), read(2), edit, read(4), read(5)]));

        assert_eq!(with(by_another), []);
        assert_eq!(with(of_another), [reads(PATH, 4)]);
    }

    #[test]
    fn only_successful_reads_of_the_same_file_and_thread_count() {
        let thread = agent(1);
        for other in [
            CallFacts {
                outcome: Some(Failed),
                ..read(3)
            },
            CallFacts {
                outcome: None,
                ..read(3)
            },
            CallFacts {
                descriptor: Some("/home/sam/orchard/plums.rs"),
                ..read(3)
            },
            CallFacts {
                descriptor: None,
                ..read(3)
            },
            CallFacts {
                thread: &thread,
                ..read(3)
            },
            CallFacts {
                kind: ToolKind::Shell,
                ..read(3)
            },
        ] {
            assert_eq!(found_in_calls([read(0), read(1), read(2), other]), [], "{other:?}");
        }
    }

    /// Whether reads under one name and an edit under the other are of the same file.
    fn are_the_same(one: &str, other: &str) -> bool {
        let read = |at, path| CallFacts {
            descriptor: Some(path),
            ..read(at)
        };
        let edited = CallFacts {
            descriptor: Some(other),
            ..edit(2, Some(Succeeded))
        };
        let mixed = found_in_calls([read(0, one), read(1, other), read(2, other), read(3, one)]);
        let ended = found_in_calls([read(0, one), read(1, one), edited, read(3, one), read(4, one)]);
        assert_ne!(mixed.is_empty(), ended.is_empty(), "{one} {other}");
        if let [mixed] = mixed.as_slice() {
            assert_eq!(mixed.evidence, reads(one, 4));
        }
        ended.is_empty()
    }

    #[test]
    fn a_windows_path_is_the_same_with_other_slashes_or_another_case_of_its_drive() {
        let path = r"C:\dev\pears.rs";
        for other in [
            "C:/dev/pears.rs",
            r"C:/dev\pears.rs",
            r"c:\dev\pears.rs",
            "c:/dev/pears.rs",
        ] {
            assert!(are_the_same(path, other), "{other}");
        }
        assert!(are_the_same(r"\\pi\orchard\pears.rs", "//pi/orchard/pears.rs"));
        for other in [r"D:\dev\pears.rs", r"C:\dev\Pears.rs", r"C:\dev\plums.rs"] {
            assert!(!are_the_same(path, other), "{other}");
        }
    }

    #[test]
    fn a_backslash_is_part_of_a_name_in_any_other_path() {
        for (one, other) in [(r"/a\b", "/a/b"), (r"a:b\c", "a:b/c"), (r"é:\b", "é:/b")] {
            assert!(!are_the_same(one, other), "{one}");
        }
    }
}

mod slow_tool {
    use super::*;

    fn lasting(id: &str, started_at: Timestamp, elapsed_ms: i64) -> CallFacts<'_> {
        CallFacts {
            ended_at: Some(started_at + elapsed_ms),
            ..called(id, started_at, Outcome::Succeeded)
        }
    }

    fn slow(calls: u64, longest_ms: u64, total_ms: u64) -> Evidence {
        Evidence::SlowTool {
            tool: "Shell".to_owned(),
            descriptor: Some("cargo build".to_owned()),
            calls,
            longest_ms,
            total_ms,
        }
    }

    #[test]
    fn it_takes_more_than_two_minutes() {
        for (elapsed_ms, expected) in [
            (119_999, vec![]),
            (120_000, vec![]),
            (120_001, vec![slow(1, 120_001, 120_001)]),
        ] {
            assert_eq!(evidence(&found_in_calls([lasting("call", 5, elapsed_ms)])), expected);
        }
    }

    #[test]
    fn only_a_call_that_is_known_to_have_run_all_the_time_is_slow() {
        let long = lasting("call", 0, 900_000);
        for call in [
            CallFacts {
                has_exact_start: false,
                ..long
            },
            CallFacts {
                outcome: Some(Outcome::Denied),
                ..long
            },
            CallFacts {
                outcome: None,
                ended_at: None,
                ..long
            },
            CallFacts {
                kind: ToolKind::Question,
                ..long
            },
            CallFacts {
                kind: ToolKind::Subagent,
                ..long
            },
        ] {
            assert_eq!(found_in_calls([call]), [], "{call:?}");
        }
        let failed = CallFacts {
            outcome: Some(Outcome::Failed),
            ..long
        };
        assert_eq!(evidence(&found_in_calls([failed])), [slow(1, 900_000, 900_000)]);
    }

    #[test]
    fn those_with_the_same_descriptor_are_one_finding() {
        let found = found_in_calls([
            lasting("one", 0, 200_000),
            lasting("quick", 1, 5),
            CallFacts {
                descriptor: Some("cargo test"),
                ..lasting("other", 2, 130_000)
            },
            lasting("two", 3, 150_000),
        ]);

        assert_eq!(evidence(&found)[0], slow(2, 200_000, 350_000));
        assert_eq!(ids(&found[0]), ["one", "two"]);
        assert_eq!((found.len(), ids(&found[1])), (2, vec!["other"]));
    }

    #[test]
    fn the_slowest_are_listed_in_the_order_of_time() {
        let names: Vec<_> = (0..30).map(|number| format!("call-{number}")).collect();
        let calls = (0..).zip(&names).map(|(at, id)| {
            let elapsed_ms = if (5..25).contains(&at) { 300_000 } else { 200_000 };
            lasting(id, at, elapsed_ms)
        });

        let [found] = found_in_calls(calls).try_into().unwrap();

        assert_eq!(found.evidence, slow(30, 300_000, 20 * 300_000 + 10 * 200_000));
        assert_eq!(ids(&found), names[5..25]);
    }
}

/// Compacted in these threads, one after another.
fn compacted(threads: &[ThreadId]) -> Detector<usize> {
    let mut detector = Detector::default();
    for (at, thread) in (0..).zip(threads) {
        detector.add_compaction(&CompactionFacts {
            thread,
            id: &format!("compaction-{at}"),
            occurred_at: at,
            tokens_before: (at != 1).then(|| 150_000 - at.unsigned_abs()),
            passes_filter: true,
        });
    }
    detector
}

#[test]
fn two_compactions_anywhere_in_a_session_are_pressure_on_its_context() {
    let found = |threads: &[ThreadId]| {
        let detector = compacted(threads);
        detector.finish(&session("session-1"), |_| Err(())).unwrap()
    };
    let pressure = |compactions, in_subagents| Evidence::ContextPressure {
        compactions,
        in_subagents,
        largest_tokens_before: Some(150_000),
    };

    assert_eq!(found(&[]), []);
    assert_eq!(found(&[MAIN]), []);
    assert_eq!(evidence(&found(&[MAIN, MAIN])), [pressure(2, 0)]);
    assert_eq!(evidence(&found(&[agent(1), agent(2)])), [pressure(2, 2)]);
    let [three] = found(&[MAIN, agent(1), MAIN]).try_into().unwrap();
    assert_eq!((three.thread, &three.evidence), (None, &pressure(3, 1)));
    let involved = three
        .involved
        .iter()
        .map(|involved| (&involved.thread, involved.occurred_at));
    assert_eq!(involved.collect::<Vec<_>>(), [(&MAIN, 0), (&agent(1), 1), (&MAIN, 2)]);
}

mod low_cache_hit {
    use super::*;

    /// How many tokens each step read from the cache, and how many it didn't.
    type Steps<'a> = &'a [(u64, u64)];

    fn step(thread: &ThreadId, message: usize, (cache_read, uncached): (u64, u64)) -> StepFacts<'_, usize> {
        StepFacts {
            thread,
            message,
            occurred_at: message as Timestamp * 60_000,
            context_tokens: cache_read + uncached,
            cache_read_tokens: cache_read,
            cache_write_5m_tokens: 0,
            cache_write_1h_tokens: 0,
            passes_filter: true,
        }
    }

    /// Of messages that are a minute apart. Each one that is looked up would have cost ten more than its number less.
    fn found_after(mut detector: Detector<usize>, messages: &[(&ThreadId, Steps<'_>)]) -> Vec<Finding> {
        for (message, (thread, steps)) in messages.iter().enumerate() {
            for tokens in *steps {
                detector.add_step(&step(thread, message, *tokens));
            }
        }
        let look_up = |message| {
            Ok::<_, Infallible>(MissedCache {
                message_id: format!("message-{message}"),
                avoidable_nanodollars: Some(message as u64 + 10),
            })
        };
        detector.finish(&session("session-1"), look_up).unwrap()
    }

    fn found(messages: &[Steps<'_>]) -> Vec<Finding> {
        let messages: Vec<_> = messages.iter().map(|steps| (&MAIN, *steps)).collect();
        found_after(Detector::default(), &messages)
    }

    fn low(messages: u64, cache_read_tokens: u64, uncached_tokens: u64) -> Evidence {
        Evidence::LowCacheHit {
            messages,
            cache_read_tokens,
            uncached_tokens,
            after_5m_lifetime: 0,
            after_1h_lifetime: 0,
        }
    }

    const FIRST: Steps<'_> = &[(0, 120_000)];
    const HIT: Steps<'_> = &[(120_000, 100)];
    const MISS: Steps<'_> = &[(10_000, 120_000)];

    #[test]
    fn it_takes_less_than_half() {
        for (step, expected) in [
            ((60_001, 60_000), vec![]),
            ((60_000, 60_000), vec![]),
            ((59_999, 60_000), vec![low(1, 59_999, 60_000)]),
            ((0, 120_000), vec![low(1, 0, 120_000)]),
        ] {
            assert_eq!(evidence(&found(&[FIRST, &[step]])), expected, "{step:?}");
        }
    }

    #[test]
    fn it_takes_a_context_of_more_than_a_hundred_thousand_tokens() {
        for (context, count) in [(99_999, 0), (100_000, 0), (100_001, 1)] {
            assert_eq!(found(&[FIRST, &[(0, context)]]).len(), count, "{context}");
        }
    }

    #[test]
    fn those_of_a_thread_are_one_finding_that_adds_up_what_they_cost() {
        let thread = agent(1);
        let messages = [
            (&MAIN, FIRST),
            (&MAIN, MISS),
            (&thread, FIRST),
            (&MAIN, HIT),
            (&thread, MISS),
            (&MAIN, MISS),
        ];

        let found = found_after(Detector::default(), &messages);

        assert_eq!(evidence(&found), [low(2, 20_000, 240_000), low(1, 10_000, 120_000)]);
        assert_eq!(ids(&found[0]), ["message-1", "message-5"]);
        assert_eq!((found[0].first_at, found[0].last_at), (60_000, 300_000));
        let costs = found.iter().map(|finding| finding.avoidable_nanodollars);
        assert_eq!(costs.collect::<Vec<_>>(), [Some(11 + 15), Some(14)]);
        assert_eq!(found[1].thread, Some(thread));
    }

    #[test]
    fn the_messages_that_missed_most_are_listed_in_the_order_of_time() {
        let most: Steps<'_> = &[(10_000, 130_000)];
        let messages = (0..31).map(|message| if (6..26).contains(&message) { most } else { MISS });

        let [found] = found(&messages.collect::<Vec<_>>()).try_into().unwrap();

        assert_eq!(found.evidence, low(30, 300_000, 20 * 130_000 + 10 * 120_000));
        let expected: Vec<_> = (6..26).map(|message| format!("message-{message}")).collect();
        assert_eq!(ids(&found), expected);
        assert_eq!((found.first_at, found.last_at), (60_000, 30 * 60_000));
    }

    #[test]
    fn the_first_message_of_a_thread_that_has_a_context_cannot_hit() {
        assert_eq!(found(&[MISS]), []);
        assert_eq!(found(&[&[(0, 0)], MISS]), []);
        assert_eq!(found(&[MISS, MISS]).len(), 1);
    }

    #[test]
    fn the_first_message_after_a_compaction_of_its_own_thread_cannot_hit() {
        let other = agent(1);
        let after = |compacted_at: &[Timestamp], thread: &ThreadId| {
            let mut detector = Detector::default();
            for occurred_at in compacted_at {
                detector.add_compaction(&CompactionFacts {
                    thread,
                    id: "compaction",
                    occurred_at: *occurred_at,
                    tokens_before: None,
                    passes_filter: true,
                });
            }
            let messages = [FIRST, MISS, MISS, MISS].map(|steps| (&MAIN, steps));
            let found = found_after(detector, &messages).into_iter();
            let low = found.filter(|finding| finding.evidence.rule() == Rule::LowCacheHit);
            low.flat_map(|finding| finding.involved)
                .map(|involved| involved.occurred_at / 60_000)
                .collect::<Vec<_>>()
        };

        assert_eq!(after(&[], &MAIN), [1, 2, 3]);
        assert_eq!(after(&[60_001], &MAIN), [1, 3]);
        assert_eq!(after(&[120_000], &MAIN), [1, 3]);
        assert_eq!(after(&[60_001, 60_002], &MAIN), [1, 3]);
        assert_eq!(after(&[1, 120_001], &MAIN), [2]);
        assert_eq!(after(&[60_001], &other), [1, 2, 3]);
    }

    #[test]
    fn a_message_is_judged_by_all_its_steps_but_its_context_is_that_of_the_last() {
        // The second step reads what the first one wrote.
        assert_eq!(
            evidence(&found(&[FIRST, &[(0, 120_000), (119_000, 100)]])),
            [low(1, 119_000, 120_100)]
        );
        assert_eq!(found(&[FIRST, &[(0, 120_000), (120_000, 0)]]), []);
        assert_eq!(found(&[FIRST, &[(0, 60_000), (0, 60_000)]]), []);
    }

    #[test]
    fn the_cost_is_unknown_if_that_of_any_message_is() {
        let mut detector = Detector::default();
        for message in 0..4_usize {
            detector.add_step(&step(&MAIN, message, (0, 120_000)));
        }
        let look_up = |message| {
            Ok::<_, Infallible>(MissedCache {
                message_id: String::new(),
                avoidable_nanodollars: (message != 2).then_some(5),
            })
        };
        let [found] = detector
            .finish(&session("session-1"), look_up)
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!((found.evidence.count(), found.avoidable_nanodollars), (3, None));
    }

    #[test]
    fn a_failed_look_up_is_passed_on() {
        let mut detector = Detector::default();
        for message in 0..2 {
            detector.add_step(&step(&MAIN, message, (0, 120_000)));
        }
        assert_eq!(detector.finish(&session("session-1"), Err), Err(1));
    }
}

mod cache_lifetime {
    use super::*;

    const MINUTE: Timestamp = 60_000;
    const HOUR: Timestamp = 60 * MINUTE;

    /// Tokens written for 5 minutes and for an hour, by each step.
    type Writes<'a> = &'a [(u64, u64)];

    const NOTHING: Writes<'_> = &[(0, 0)];
    const SHORT: Writes<'_> = &[(30_000, 0)];
    const LONG: Writes<'_> = &[(0, 30_000)];

    /// Of messages that read nothing from the cache: how many of them count, and how many of these began after the
    /// lifetime of 5 minutes and of an hour.
    fn counted(mut detector: Detector<usize>, messages: &[(&ThreadId, Timestamp, Writes<'_>)]) -> Vec<(u64, u64, u64)> {
        for (message, (thread, occurred_at, writes)) in messages.iter().enumerate() {
            for (cache_write_5m_tokens, cache_write_1h_tokens) in writes.iter().copied() {
                detector.add_step(&StepFacts {
                    thread,
                    message,
                    occurred_at: *occurred_at,
                    context_tokens: 150_000,
                    cache_read_tokens: 0,
                    cache_write_5m_tokens,
                    cache_write_1h_tokens,
                    passes_filter: true,
                });
            }
        }
        let look_up = |message: usize| {
            Ok::<_, Infallible>(MissedCache {
                message_id: message.to_string(),
                avoidable_nanodollars: None,
            })
        };
        let found = detector.finish(&session("session-1"), look_up).unwrap();
        let counted = found.into_iter().map(|finding| match finding.evidence {
            Evidence::LowCacheHit {
                messages,
                after_5m_lifetime,
                after_1h_lifetime,
                ..
            } => (messages, after_5m_lifetime, after_1h_lifetime),
            other => panic!("{other:?}"),
        });
        counted.collect()
    }

    /// Those of the main thread.
    fn after(messages: &[(Timestamp, Writes<'_>)]) -> (u64, u64, u64) {
        let messages: Vec<_> = messages.iter().map(|(at, writes)| (&MAIN, *at, *writes)).collect();
        let [counted] = counted(Detector::default(), &messages).try_into().unwrap();
        counted
    }

    #[test]
    fn it_takes_longer_than_the_lifetime_since_the_message_before() {
        for (written, elapsed_ms, expected) in [
            (SHORT, 5 * MINUTE - 1, (1, 0, 0)),
            (SHORT, 5 * MINUTE, (1, 0, 0)),
            (SHORT, 5 * MINUTE + 1, (1, 1, 0)),
            (SHORT, HOUR + 1, (1, 1, 0)),
            (LONG, 5 * MINUTE + 1, (1, 0, 0)),
            (LONG, HOUR - 1, (1, 0, 0)),
            (LONG, HOUR, (1, 0, 0)),
            (LONG, HOUR + 1, (1, 0, 1)),
        ] {
            let started_at = 7;
            for own in [NOTHING, SHORT, LONG] {
                let messages = [(started_at, written), (started_at + elapsed_ms, own)];
                assert_eq!(after(&messages), expected, "{written:?} {elapsed_ms} {own:?}");
            }
        }
    }

    #[test]
    fn the_lifetime_is_that_of_the_latest_write_and_the_time_since_the_message_before() {
        // The third is 8 minutes after the write, but only 4 after the message before it.
        let kept_in_use = [(0, SHORT), (4 * MINUTE, NOTHING), (8 * MINUTE, NOTHING)];
        assert_eq!(after(&kept_in_use), (2, 0, 0));
        let then_left = [&kept_in_use[..], &[(13 * MINUTE + 1, NOTHING)]].concat();
        assert_eq!(after(&then_left), (3, 1, 0));
    }

    #[test]
    fn each_message_goes_by_the_kind_of_cache_that_was_written_before_it() {
        let messages = [
            (0, LONG),
            // After 10 minutes, with the cache of an hour.
            (10 * MINUTE, SHORT),
            // After 10 minutes, with the cache of 5 minutes.
            (20 * MINUTE, LONG),
            (30 * MINUTE, NOTHING),
            // Over an hour after the one before, with the cache of an hour still.
            (90 * MINUTE + 1, SHORT),
            (95 * MINUTE + 1, NOTHING),
            (100 * MINUTE + 2, NOTHING),
        ];
        assert_eq!(after(&messages), (6, 2, 1));
    }

    #[test]
    fn a_message_that_wrote_both_kinds_goes_by_the_larger_part_of_all_its_steps() {
        for (writes, is_short) in [
            (&[(30, 20)][..], true),
            (&[(20, 30)], false),
            (&[(30, 0), (0, 20), (0, 20)], false),
            (&[(0, 30), (20, 0), (20, 0)], true),
            // The longer one still holds half of it.
            (&[(25, 25)], false),
        ] {
            let expected = (1, u64::from(is_short), 0);
            assert_eq!(after(&[(0, writes), (6 * MINUTE, NOTHING)]), expected, "{writes:?}");
        }
    }

    #[test]
    fn without_an_earlier_write_a_message_is_after_neither() {
        assert_eq!(after(&[(0, NOTHING), (24 * HOUR, SHORT)]), (1, 0, 0));
        assert_eq!(
            after(&[(0, NOTHING), (24 * HOUR, LONG), (48 * HOUR, NOTHING)]),
            (2, 0, 1)
        );
    }

    #[test]
    fn a_message_without_a_context_did_not_use_the_cache() {
        let mut detector = Detector::default();
        // The second one is in the way of the third, which began 6 minutes after the first.
        for (message, occurred_at, context_tokens) in [(10, 0, 150_000), (11, 4 * MINUTE, 0), (12, 6 * MINUTE, 150_000)]
        {
            detector.add_step(&StepFacts {
                thread: &MAIN,
                message,
                occurred_at,
                context_tokens,
                cache_read_tokens: 0,
                cache_write_5m_tokens: context_tokens,
                cache_write_1h_tokens: 0,
                passes_filter: true,
            });
        }
        assert_eq!(counted(detector, &[]), [(1, 1, 0)]);
    }

    #[test]
    fn a_thread_only_knows_its_own_messages() {
        let other = agent(1);
        let messages = [
            (&MAIN, 0, SHORT),
            // The first of a thread is never low.
            (&other, 2 * MINUTE, LONG),
            (&MAIN, 6 * MINUTE, NOTHING),
            (&other, 10 * MINUTE, NOTHING),
            (&other, 11 * MINUTE, NOTHING),
        ];
        assert_eq!(counted(Detector::default(), &messages), [(2, 0, 0), (1, 1, 0)]);
    }

    #[test]
    fn the_first_message_after_a_compaction_is_not_counted_but_uses_the_cache() {
        let mut detector = Detector::default();
        detector.add_compaction(&CompactionFacts {
            thread: &MAIN,
            id: "compaction",
            occurred_at: 8 * MINUTE,
            tokens_before: None,
            passes_filter: true,
        });
        let messages = [
            (0, SHORT),
            (10 * MINUTE, NOTHING),
            (14 * MINUTE, NOTHING),
            (20 * MINUTE, NOTHING),
        ];
        let messages = messages.map(|(at, writes)| (&MAIN, at, writes));
        assert_eq!(counted(detector, &messages), [(2, 1, 0)]);
    }

    #[test]
    fn a_message_that_hit_the_cache_is_not_counted_but_uses_it() {
        let mut detector = Detector::default();
        for (message, occurred_at, cache_read_tokens) in [
            (0, 0, 0),
            (1, 10 * MINUTE, 149_000),
            (2, 14 * MINUTE, 0),
            (3, 20 * MINUTE, 0),
        ] {
            detector.add_step(&StepFacts {
                thread: &MAIN,
                message,
                occurred_at,
                context_tokens: 150_000,
                cache_read_tokens,
                cache_write_5m_tokens: 1_000,
                cache_write_1h_tokens: 0,
                passes_filter: true,
            });
        }
        assert_eq!(counted(detector, &[]), [(2, 1, 0)]);
    }

    #[test]
    fn those_that_are_not_listed_are_counted_too() {
        let messages: Vec<_> = (0..31).map(|number| (number * 6 * MINUTE, SHORT)).collect();
        assert_eq!(after(&messages), (30, 30, 0));
    }
}

mod filter {
    use super::*;

    /// How many findings each rule has if only this one of 25 calls, compactions and messages passes.
    fn found(passing: Option<usize>) -> Vec<(Rule, u64)> {
        let ids: Vec<_> = (0..25).map(|number| format!("call-{number}")).collect();
        let mut detector = Detector::default();
        for (number, id) in ids.iter().enumerate() {
            detector.add_compaction(&CompactionFacts {
                thread: &MAIN,
                id,
                occurred_at: number as Timestamp,
                tokens_before: None,
                passes_filter: Some(number) == passing,
            });
        }
        for (number, id) in ids.iter().enumerate() {
            let started_at = 100 + number as Timestamp;
            detector.add_step(&StepFacts {
                thread: &MAIN,
                message: number,
                occurred_at: started_at,
                context_tokens: 200_000,
                cache_read_tokens: 0,
                cache_write_5m_tokens: 0,
                cache_write_1h_tokens: 0,
                passes_filter: Some(number) == passing,
            });
            let call = CallFacts {
                ended_at: Some(started_at + 200_000),
                result_bytes: Some(200_000),
                passes_filter: Some(number) == passing,
                ..called(id, started_at, Outcome::Failed)
            };
            detector.add_tool_call(&call);
            detector.add_tool_call(&CallFacts {
                tool: "Read",
                kind: ToolKind::FileRead,
                descriptor: Some("a.png"),
                outcome: Some(Outcome::Succeeded),
                has_exact_start: false,
                ..call
            });
        }
        let look_up = |message: usize| match passing {
            Some(_) => Ok(MissedCache {
                message_id: message.to_string(),
                avoidable_nanodollars: Some(1),
            }),
            None => Err(()),
        };
        let findings = detector.finish(&session("session-1"), look_up).unwrap();
        findings
            .iter()
            .map(|finding| (finding.evidence.rule(), finding.evidence.count()))
            .collect()
    }

    #[test]
    fn a_finding_counts_as_a_whole_if_anything_involved_passes_even_if_it_is_not_listed() {
        // The first message can't have hit the cache, and isn't involved.
        for passing in [1, 12, 24] {
            let mut found = found(Some(passing));
            found.sort();
            let counts = Rule::ALL.iter().map(|&rule| match rule {
                Rule::LowCacheHit => (rule, 24),
                _ => (rule, 25),
            });
            assert_eq!(found, counts.collect::<Vec<_>>(), "{passing}");
        }
        assert!(!found(Some(0)).iter().any(|(rule, _)| *rule == Rule::LowCacheHit));
    }

    #[test]
    fn a_finding_does_not_count_and_is_not_looked_up_if_nothing_involved_passes() {
        assert_eq!(found(None), []);
    }
}

mod order {
    use super::*;

    fn finding(id: &str, avoidable_nanodollars: Option<u64>, reads: u64) -> Finding {
        Finding {
            session: session("session-1"),
            thread: Some(MAIN),
            evidence: Evidence::RepeatedRead {
                path: "/home/sam/orchard/pears.rs".to_owned(),
                reads,
                result_bytes: 10,
            },
            first_at: 0,
            last_at: 5,
            involved: vec![Involved {
                thread: MAIN,
                id: id.to_owned(),
                occurred_at: 0,
            }],
            avoidable_nanodollars,
        }
    }

    #[test]
    fn the_costliest_come_first_and_then_those_with_the_most_involved() {
        let other_rule = |id| Finding {
            evidence: Evidence::LowCacheHit {
                messages: 4,
                cache_read_tokens: 0,
                uncached_tokens: 0,
                after_5m_lifetime: 0,
                after_1h_lifetime: 0,
            },
            ..finding(id, None, 0)
        };
        let ranked = [
            finding("costliest", Some(9), 4),
            finding("many", Some(8), 7),
            finding("few", Some(8), 6),
            finding("free", Some(0), 4),
            finding("most", None, 90),
            Finding {
                last_at: 6,
                ..finding("latest", None, 4)
            },
            finding("call-1", None, 4),
            finding("call-2", None, 4),
            Finding {
                session: session("session-2"),
                ..finding("call-0", None, 4)
            },
            other_rule("call-0"),
        ];
        for (index, one) in ranked.iter().enumerate() {
            for (other_index, other) in ranked.iter().enumerate() {
                assert_eq!(one.compare(other), index.cmp(&other_index), "{index} {other_index}");
            }
        }
    }

    #[test]
    fn the_findings_of_a_session_are_in_that_order() {
        let mut detector = compacted(&[MAIN, MAIN, MAIN]);
        for message in 0..2 {
            detector.add_step(&StepFacts {
                thread: &MAIN,
                message,
                occurred_at: 9,
                context_tokens: 120_000,
                cache_read_tokens: 0,
                cache_write_5m_tokens: 0,
                cache_write_1h_tokens: 0,
                passes_filter: true,
            });
        }
        for at in 0..5 {
            detector.add_tool_call(&CallFacts {
                ended_at: Some(at + 200_000),
                result_bytes: Some(200_000),
                ..called("call", at, Outcome::Failed)
            });
        }
        let look_up = |_| {
            Ok::<_, Infallible>(MissedCache {
                message_id: "message".to_owned(),
                avoidable_nanodollars: Some(1),
            })
        };

        let found = detector.finish(&session("session-1"), look_up).unwrap();

        let rules: Vec<_> = found.iter().map(|finding| finding.evidence.rule()).collect();
        assert_eq!(
            rules,
            [
                Rule::LowCacheHit,
                Rule::RepeatedFailure,
                Rule::OversizedResult,
                Rule::SlowTool,
                Rule::ContextPressure
            ]
        );
        assert!(found.iter().all(|finding| finding.session == session("session-1")));
    }
}

#[test]
fn evidence_is_serialised_under_the_name_of_its_rule() {
    let evidence = Evidence::RepeatedRead {
        path: "pears.rs".to_owned(),
        reads: 4,
        result_bytes: 10,
    };
    let expected =
        serde_json::json!({ evidence.rule().name(): { "path": "pears.rs", "reads": 4, "result_bytes": 10 } });
    assert_eq!(serde_json::to_value(evidence).unwrap(), expected);
}
