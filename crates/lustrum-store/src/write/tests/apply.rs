use std::{fs, ops::RangeInclusive, time::Duration};

use lustrum_model::{
    Compaction, Outcome, PriceOrigin, Project, RecordedTotal, RecordedUsage, RequestPurpose, SourceItem, StartedBy,
    StoringFailureReason, ToolResult, ToolStart, Turn, TurnSpan,
};
use rusqlite::{ErrorCode, ffi};

use super::*;
use crate::{WriteError, write::session::SESSIONS_OF_ITEM};

fn tool_result(id: &str, ended_at: i64) -> ToolResult {
    ToolResult {
        tool_call: id.to_owned(),
        ended_at,
        outcome: Outcome::Succeeded,
        result_bytes: Some(900),
    }
}

fn recorded(position: u64, latest_message_at: i64, models: &[(&str, u64)]) -> RecordedTotal {
    RecordedTotal {
        session: "session-1".to_owned(),
        position,
        latest_message_at: Some(latest_message_at),
        starts_at: None,
        usage: models
            .iter()
            .map(|(model, input_tokens)| RecordedUsage {
                model: Some((*model).to_owned()),
                web_searches: 1,
                input_tokens: *input_tokens,
                output_tokens: 5,
                thinking_tokens: None,
                cache_read_tokens: 6,
                cache_write_tokens: 7,
                cache_write_5m_tokens: None,
                cache_write_1h_tokens: None,
                cost_nanodollars: Some(8),
            })
            .collect(),
    }
}

fn project(root_path: &str) -> Option<Project> {
    Some(Project {
        root_path: root_path.to_owned(),
        host: None,
        display_name: "shop".to_owned(),
    })
}

fn busy_batch() -> Batch {
    let mut batch = batch("item-1");
    batch.sessions.push(Session {
        first_event_at: Some(100),
        last_event_at: Some(900),
        project: project("/home/sam/shop"),
        title: Some("Fix the till".to_owned()),
        ..session("session-1", 0)
    });
    batch.threads.push(Thread {
        parent: Some(ThreadId::Main),
        spawning_tool_call: Some("call-1".to_owned()),
        ..thread("session-1", "agent-1")
    });
    batch.turns.push(Turn {
        thread: main_thread("session-1"),
        id: "turn-1".to_owned(),
        started_at: Some(100),
        started_by: Some(StartedBy::Person),
    });
    batch.messages.push(Message {
        turn: Some("turn-1".to_owned()),
        location: Some(location("/home/sam/shop", "main")),
        skill: Some("tidy".to_owned()),
        model_calls: vec![model_call("model-a", 1_000, 200), model_call("model-b", 10, 2)],
        tool_calls: vec![tool_call("call-1", 10, 200)],
        ..message("message-1", 10, 200)
    });
    batch.tool_starts.push(ToolStart {
        tool_call: "call-1".to_owned(),
        started_at: 210,
    });
    batch.tool_results.push(tool_result("call-1", 300));
    batch.recorded_totals.push(recorded(20, 200, &[("model-a", 1_000)]));
    batch
}

#[test]
fn a_batch_applied_twice_changes_nothing() {
    let mut store = empty_store();
    store
        .replace_prices(PriceOrigin::Bundled, &[price("model-a", 0)])
        .unwrap();
    store.apply(&busy_batch()).unwrap();
    let before = dump(&store);
    let writes = store.connection.total_changes();

    store.apply(&busy_batch()).unwrap();

    assert_eq!(dump(&store), before);
    assert_eq!(store.connection.total_changes(), writes);
}

#[test]
fn a_new_checkpoint_alone_does_not_raise_a_change_number() {
    let mut store = empty_store();
    store.apply(&busy_batch()).unwrap();
    let before = numbered_contents(&store);

    store
        .apply(&Batch {
            checkpoint: vec![9, 9],
            ..batch("item-1")
        })
        .unwrap();

    assert_eq!(numbered_contents(&store), before);
    let item = store.source_item("home", "item-1").unwrap().unwrap();
    assert_eq!(
        (item.checkpoint, item.parser_version, item.expired),
        (vec![9, 9], 1, false)
    );
    assert_eq!(store.source_item("work", "item-1").unwrap(), None);
}

#[test]
fn a_source_lists_its_own_items_as_they_were_last_stored() {
    let mut store = empty_store();
    for name in ["item-2", "item-1"] {
        store.apply(&batch(name)).unwrap();
    }
    store
        .apply(&Batch {
            source: "work".to_owned(),
            ..batch("item-3")
        })
        .unwrap();
    store
        .apply(&Batch {
            checkpoint: vec![7],
            reading: 4,
            parser_version: 2,
            ..batch("item-2")
        })
        .unwrap();
    store.mark_expired("home", ["item-1"]).unwrap();

    let item = |name: &str, checkpoint, reading, parser_version, expired| SourceItem {
        name: name.to_owned(),
        checkpoint: vec![checkpoint],
        reading,
        parser_version,
        expired,
    };
    assert_eq!(
        store.source_items("home").unwrap(),
        [item("item-1", 1, 1, 1, true), item("item-2", 7, 4, 2, false)]
    );
    assert_eq!(store.source_items("nowhere").unwrap(), []);

    let id = value(&store, "SELECT id FROM source_item WHERE name = 'item-3'");
    assert_eq!(store.source_item_id("work", "item-3").unwrap(), Some(id));
    assert_eq!(store.source_item_id("home", "item-3").unwrap(), None);
}

#[test]
fn an_item_is_expired_until_it_is_read_again() {
    let mut store = empty_store();
    store.apply(&batch("item-1")).unwrap();
    let before = change_number(&store);

    store.mark_expired("home", ["item-1"]).unwrap();
    store.mark_expired("home", ["item-1"]).unwrap();
    assert!(store.source_item("home", "item-1").unwrap().unwrap().expired);
    assert_eq!(change_number(&store), before + 1);

    store.apply(&batch("item-1")).unwrap();
    assert!(!store.source_item("home", "item-1").unwrap().unwrap().expired);
    assert!(matches!(
        store.mark_expired("home", ["item-2"]),
        Err(WriteError::UnknownSourceItem)
    ));
}

#[test]
fn items_expire_together_or_not_at_all() {
    let items = ["item-1", "item-2", "item-3"];
    let mut store = empty_store();
    for item in items {
        store.apply(&batch(item)).unwrap();
    }
    let before = dump(&store);

    let error = store.mark_expired("home", ["item-1", "nowhere"]).unwrap_err();
    assert!(matches!(error, WriteError::UnknownSourceItem));
    assert_eq!(dump(&store), before);

    store.mark_expired("home", items).unwrap();
    assert!(store.source_items("home").unwrap().iter().all(|item| item.expired));
}

#[test]
fn registering_a_source_again_updates_it_only_if_it_changed() {
    let mut store = empty_store();
    let before = dump(&store);
    store.register_source(&source("home")).unwrap();
    assert_eq!(dump(&store), before);

    store
        .register_source(&Source {
            state: SourceState::Offline,
            ..source("home")
        })
        .unwrap();

    assert_eq!(
        column::<String>(&store, "SELECT state FROM source ORDER BY id"),
        ["offline", "online"]
    );
    assert_eq!(store.source_path("home").unwrap(), Some(source("home").path));
    assert_eq!(store.source_path("nowhere").unwrap(), None);
}

#[test]
fn a_message_split_over_two_batches_is_completed() {
    let mut store = empty_store();
    let mut first = batch("item-1");
    first.messages.push(Message {
        skill: Some("tidy".to_owned()),
        context_tokens: Some(1_000),
        model_calls: vec![model_call("model-a", 1_000, 1)],
        ..message("message-1", 10, 200)
    });
    let mut second = batch("item-1");
    second.messages.push(Message {
        ended_at: 260,
        stop_reason: Some("tool_use".to_owned()),
        model_calls: vec![model_call("model-a", 1_000, 200)],
        tool_calls: vec![tool_call("call-1", 20, 250)],
        ..message("message-1", 20, 190)
    });

    store.apply(&first).unwrap();
    store.apply(&second).unwrap();

    let is_complete = "SELECT (occurred_at, ended_at, stop_reason, descriptor.value, context_tokens, source_position)
                                  = (190, 260, 'tool_use', 'tidy', 1000, 10)
                       FROM message JOIN descriptor ON descriptor.id = skill_id";
    assert!(value::<bool>(&store, is_complete));
    assert_eq!(column::<i64>(&store, "SELECT output_tokens FROM model_call"), [200]);

    let before = dump(&store);
    store.apply(&first).unwrap();
    assert_eq!(dump(&store), before);
}

#[test]
fn a_message_described_again_at_the_same_position_is_only_completed() {
    let mut store = empty_store();
    for (effort, stop_reason) in [("low", None), ("high", Some("tool_use"))] {
        let mut batch = batch("item-1");
        batch.messages.push(Message {
            effort: Some(effort.to_owned()),
            stop_reason: stop_reason.map(str::to_owned),
            ..message("message-1", 10, 200)
        });
        store.apply(&batch).unwrap();
    }

    let is_completed = "SELECT (effort, stop_reason) = ('low', 'tool_use') FROM message";
    assert!(value::<bool>(&store, is_completed));
}

#[test]
fn a_session_described_again_at_the_same_position_is_only_completed() {
    let mut store = empty_store();
    for (title, client_version) in [("Fix the till", None), ("Fix the scales", Some("2.1.0"))] {
        let mut batch = batch("item-1");
        batch.sessions.push(Session {
            title: Some(title.to_owned()),
            client_version: client_version.map(str::to_owned),
            ..session("session-1", 10)
        });
        store.apply(&batch).unwrap();
    }

    let is_completed = "SELECT (title, client_version) = ('Fix the till', '2.1.0') FROM session";
    assert!(value::<bool>(&store, is_completed));
}

#[test]
fn an_item_that_once_held_a_main_thread_goes_on_holding_it() {
    for (first, second) in [(true, false), (false, true)] {
        let mut store = empty_store();
        for (holds_main_thread, last_position) in [(first, 10), (second, 20)] {
            let mut batch = batch("item-1");
            batch.sessions.push(Session {
                holds_main_thread,
                ..session("session-1", last_position)
            });
            store.apply(&batch).unwrap();
        }
        assert!(value::<bool>(&store, "SELECT holds_main_thread FROM session_part"));
    }
}

#[test]
fn a_tool_call_is_completed_whatever_order_its_parts_arrive_in() {
    let mut call = batch("item-1");
    call.messages.push(Message {
        tool_calls: vec![tool_call("call-1", 10, 200)],
        ..message("message-1", 10, 200)
    });
    let mut start = batch("item-1");
    start.tool_starts.push(ToolStart {
        tool_call: "call-1".to_owned(),
        started_at: 210,
    });
    let mut result = batch("item-1");
    result.tool_results.push(tool_result("call-1", 300));
    let parts = [call, start, result];

    for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
        let mut store = empty_store();
        for part in order {
            store.apply(&parts[part]).unwrap();
        }
        let is_complete = "SELECT (called_at, started_at, timing_source, ended_at, outcome, input_bytes, result_bytes)
                                      = (200, 210, 'exact', 300, 'succeeded', 40, 900)
                                  AND message_id IS NOT NULL
                           FROM tool_call";
        assert!(value::<bool>(&store, is_complete), "{order:?}");
    }
}

#[test]
fn a_start_is_derived_until_an_exact_one_is_known() {
    let mut store = empty_store();
    let mut batch = batch("item-1");
    batch.messages.push(Message {
        tool_calls: vec![tool_call("call-1", 10, 200)],
        ..message("message-1", 10, 200)
    });

    store.apply(&batch).unwrap();

    let is_derived = "SELECT (started_at, timing_source) = (200, 'derived') FROM tool_call";
    assert!(value::<bool>(&store, is_derived));
}

#[test]
fn the_earliest_exact_start_is_kept_whichever_is_applied_first() {
    let starts = [210, 220].map(|started_at| {
        let mut batch = batch("item-1");
        batch.tool_starts.push(ToolStart {
            tool_call: "call-1".to_owned(),
            started_at,
        });
        batch
    });

    for order in [[0, 1], [1, 0]] {
        let mut store = empty_store();
        for start in order {
            store.apply(&starts[start]).unwrap();
        }
        assert_eq!(
            value::<i64>(&store, "SELECT started_at FROM tool_call"),
            210,
            "{order:?}"
        );
    }
}

#[test]
fn a_tool_call_gets_what_it_lacks_from_a_later_description() {
    let mut store = empty_store();
    let mut first = batch("item-1");
    first.messages.push(Message {
        tool_calls: vec![ToolCall {
            descriptor: None,
            input_bytes: None,
            ..tool_call("call-1", 10, 200)
        }],
        ..message("message-1", 10, 200)
    });
    let mut second = batch("item-1");
    second.messages.push(Message {
        tool_calls: vec![tool_call("call-1", 10, 200)],
        ..message("message-1", 10, 200)
    });

    store.apply(&first).unwrap();
    store.apply(&second).unwrap();

    let descriptors = "SELECT value FROM tool_call JOIN descriptor ON descriptor.id = descriptor_id";
    assert_eq!(column::<String>(&store, descriptors), ["cargo build"]);
    assert_eq!(
        value::<Option<i64>>(&store, "SELECT input_bytes FROM tool_call"),
        Some(40)
    );
}

#[test]
fn an_earlier_description_adds_its_model_calls_only_if_none_count() {
    let mut store = empty_store();
    let mut counted_after = |reading, position, outputs: &[u64]| {
        let mut batch = batch("item-1");
        batch.reading = reading;
        batch.messages.push(Message {
            model_calls: outputs.iter().map(|&output| model_call("model-a", 1, output)).collect(),
            ..message("message-1", position, 200)
        });
        store.apply(&batch).unwrap();
        column::<u32>(
            &store,
            "SELECT output_tokens FROM model_call WHERE NOT withdrawn ORDER BY position",
        )
    };

    assert_eq!(counted_after(1, 20, &[]), []);
    assert_eq!(counted_after(1, 10, &[5, 6]), [5, 6]);
    assert_eq!(counted_after(1, 15, &[7]), [5, 6]);

    assert_eq!(counted_after(2, 20, &[]), []);
    assert_eq!(counted_after(2, 10, &[8]), [8]);
}

/// A copy with as many model calls as its position, so that anything left over from the other copy shows.
fn copy(source: &str, item: &str, occurred_at: i64, position: u32) -> Batch {
    let mut copy = batch(item);
    copy.source = source.to_owned();
    copy.messages.push(Message {
        thread: main_thread(&format!("{source}-{item}")),
        model_calls: vec![model_call("model-a", position.into(), 0); position as usize],
        tool_calls: vec![tool_call(&format!("call-{position}"), position.into(), occurred_at)],
        ..message("message-1", position.into(), occurred_at)
    });
    copy
}

#[track_caller]
fn assert_belongs_to(position: u32, batches: &[&Batch]) {
    let mut store = empty_store();
    for batch in batches {
        store.apply(batch).unwrap();
    }
    assert_eq!(value::<u32>(&store, "SELECT source_position FROM message"), position);
    assert_eq!(
        column::<u32>(&store, "SELECT input_tokens FROM model_call WHERE NOT withdrawn"),
        vec![position; position as usize]
    );
    assert_eq!(
        value::<u32>(&store, "SELECT sum(input_tokens) FROM model_call"),
        position * position
    );
    assert_eq!(
        column::<String>(&store, "SELECT external_id FROM tool_call WHERE message_id IS NOT NULL"),
        [format!("call-{position}")]
    );
}

#[test]
fn a_message_in_two_items_belongs_wholly_to_the_earliest_copy() {
    let early = copy("work", "item-2", 100, 1);
    let late = copy("home", "item-1", 101, 3);
    assert_belongs_to(1, &[&early, &late]);
    assert_belongs_to(1, &[&late, &early]);
}

#[test]
fn copies_that_tie_are_settled_by_source_name_then_item_name() {
    let first = copy("home", "item-2", 100, 1);
    let second = copy("work", "item-1", 100, 3);
    let third = copy("work", "item-2", 100, 2);
    assert_belongs_to(1, &[&first, &second, &third]);
    assert_belongs_to(1, &[&third, &second, &first]);
    assert_belongs_to(3, &[&second, &third]);
    assert_belongs_to(3, &[&third, &second]);
}

/// What was read of a message that calls a tool with each of its three records.
fn records_of_a_message(source: &str, records: RangeInclusive<u32>) -> Batch {
    let (first, last) = (*records.start(), *records.end());
    let time = |record: u32| 200 + i64::from(record);
    let position = |record: u32| u64::from(record) * 10;
    let mut batch = batch("item-1");
    batch.source = source.to_owned();
    batch.messages.push(Message {
        positions: Positions {
            first: position(first),
            last: position(last),
        },
        ended_at: time(last),
        stop_reason: (last == 3).then(|| "tool_use".to_owned()),
        model_calls: vec![model_call("model-a", 1_000, last.into())],
        tool_calls: records
            .map(|record| tool_call(&format!("call-{record}"), position(record), time(record)))
            .collect(),
        ..message("message-1", position(first), time(first))
    });
    batch
}

/// The source of the message, its end, its output tokens, whether it says why it stopped, and how many calls it has.
fn known_of_the_message(store: &Store) -> (String, i64, i64, bool, i64) {
    let query = "SELECT source.name, ended_at, (SELECT sum(output_tokens) FROM model_call), stop_reason IS NOT NULL,
                        (SELECT count(*) FROM tool_call WHERE message_id = message.id)
                 FROM message JOIN source_item ON source_item.id = source_item_id JOIN source ON source.id = source_id";
    let read = |row: &Row<'_>| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?));
    store.connection.query_row(query, [], read).unwrap()
}

#[test]
fn a_message_that_an_expired_item_has_only_in_part_is_completed_by_a_copy() {
    for (former, present) in [("home", "work"), ("work", "home")] {
        for ends in [&[3][..], &[2, 3], &[1, 2, 3]] {
            let mut store = empty_store();
            store.apply(&records_of_a_message(former, 1..=2)).unwrap();
            store.mark_expired(former, ["item-1"]).unwrap();
            let mut first = 1;
            for last in ends {
                store.apply(&records_of_a_message(present, first..=*last)).unwrap();
                first = last + 1;
            }
            let expected = (former.to_owned(), 203, 3, true, 3);
            assert_eq!(known_of_the_message(&store), expected, "{former} {ends:?}");
        }
    }
}

#[test]
fn a_shorter_copy_takes_nothing_from_an_expired_item() {
    for (former, present) in [("home", "work"), ("work", "home")] {
        let mut store = empty_store();
        store.apply(&records_of_a_message(former, 1..=3)).unwrap();
        store.mark_expired(former, ["item-1"]).unwrap();
        store.apply(&records_of_a_message(present, 1..=2)).unwrap();
        let expected = (former.to_owned(), 203, 3, true, 3);
        assert_eq!(known_of_the_message(&store), expected, "{former}");
    }
}

#[test]
fn a_copy_that_was_read_too_early_completes_an_expired_item_when_it_is_read_again() {
    let mut store = empty_store();
    store.apply(&records_of_a_message("home", 1..=2)).unwrap();
    store.apply(&records_of_a_message("work", 1..=3)).unwrap();
    store.mark_expired("home", ["item-1"]).unwrap();
    assert_eq!(known_of_the_message(&store), ("home".to_owned(), 202, 2, false, 2));

    store.apply(&records_of_a_message("work", 1..=3)).unwrap();
    assert_eq!(known_of_the_message(&store), ("home".to_owned(), 203, 3, true, 3));
}

#[test]
fn a_newer_parser_corrects_what_an_expired_item_had_from_a_copy() {
    for (former, present) in [("home", "work"), ("work", "home")] {
        let mut store = empty_store();
        store.apply(&records_of_a_message(former, 1..=2)).unwrap();
        store.mark_expired(former, ["item-1"]).unwrap();
        let mut corrected = records_of_a_message(present, 1..=2);
        corrected.parser_version = 2;
        corrected.messages[0].model_calls = vec![model_call("model-b", 900, 5)];
        corrected.messages[0].tool_calls[0].descriptor = Some("cargo test".to_owned());
        store.apply(&corrected).unwrap();

        assert_eq!(known_of_the_message(&store), (former.to_owned(), 202, 5, false, 2));
        let descriptors = "SELECT value FROM tool_call JOIN descriptor ON descriptor.id = descriptor_id
                           ORDER BY external_id";
        assert_eq!(column::<String>(&store, descriptors), ["cargo test", "cargo build"]);
        let before = dump(&store);
        store.apply(&corrected).unwrap();
        assert_eq!(dump(&store), before);
    }
}

#[test]
fn an_item_that_comes_back_with_less_takes_nothing_from_what_it_had() {
    for (former, present) in [("home", Some("work")), ("work", Some("home")), ("home", None)] {
        let mut store = empty_store();
        store.apply(&records_of_a_message(former, 1..=3)).unwrap();
        store.mark_expired(former, ["item-1"]).unwrap();
        if let Some(present) = present {
            store.apply(&records_of_a_message(present, 1..=3)).unwrap();
        }
        let expected = (former.to_owned(), 203, 3, true, 3);
        let mut shorter = |reading, parser_version, records| {
            store
                .apply(&Batch {
                    reading,
                    parser_version,
                    ..records_of_a_message(former, records)
                })
                .unwrap();
            assert_eq!(known_of_the_message(&store), expected, "{former} {present:?} {reading}");
        };
        shorter(2, 1, 1..=1);
        shorter(2, 1, 2..=2);
        shorter(3, 2, 1..=2);
    }
}

#[test]
fn an_item_that_comes_back_unchanged_goes_on_where_it_was_whatever_a_copy_had() {
    for (former, present) in [("home", "work"), ("work", "home")] {
        let mut store = empty_store();
        store.apply(&records_of_a_message(former, 1..=2)).unwrap();
        store.mark_expired(former, ["item-1"]).unwrap();
        let mut further_down = records_of_a_message(present, 1..=2);
        further_down.messages[0].positions = Positions { first: 510, last: 520 };
        store.apply(&further_down).unwrap();

        store.apply(&records_of_a_message(former, 3..=3)).unwrap();

        let expected = (former.to_owned(), 203, 3, true, 3);
        assert_eq!(known_of_the_message(&store), expected, "{former}");
    }
}

#[test]
fn a_newer_parser_can_find_another_thread_for_a_request_of_an_expired_item() {
    for (former, present) in [("home", "work"), ("work", "home")] {
        let request = |source: &str, thread, input| {
            let mut batch = batch("item-1");
            batch.source = source.to_owned();
            batch.client_requests.push(ClientRequest {
                thread: ThreadKey {
                    session: "session-1".to_owned(),
                    thread,
                },
                model_calls: vec![model_call("model-a", input, 0)],
                ..client_request("request-1", 10, 200)
            });
            batch
        };
        let mut store = empty_store();
        store.apply(&request(former, ThreadId::Main, 1_000)).unwrap();
        store.mark_expired(former, ["item-1"]).unwrap();
        let mut corrected = request(present, ThreadId::Subagent("agent-1".to_owned()), 2_000);
        corrected.parser_version = 2;
        store.apply(&corrected).unwrap();

        let known = "SELECT thread.external_id || ' ' || input_tokens
                     FROM message JOIN thread ON thread.id = thread_id JOIN model_call ON message_id = message.id";
        assert_eq!(column::<String>(&store, known), ["agent-1 2000"], "{former}");
    }
}

#[test]
fn a_message_stays_in_the_session_of_an_expired_item_unless_another_has_it_earlier() {
    let in_another_session = |occurred_at| {
        let mut store = empty_store();
        store.apply(&copy("work", "item-1", 100, 2)).unwrap();
        store.mark_expired("work", ["item-1"]).unwrap();
        store.apply(&copy("home", "item-2", occurred_at, 3)).unwrap();
        value::<String>(
            &store,
            "SELECT session.external_id || ' ' || (SELECT sum(input_tokens) FROM model_call)
             FROM message JOIN thread ON thread.id = thread_id JOIN session ON session.id = session_id",
        )
    };
    assert_eq!(in_another_session(100), "work-item-1 4");
    assert_eq!(in_another_session(99), "home-item-2 9");
}

#[test]
fn a_newer_parser_corrects_what_was_read_from_the_same_item() {
    let mut store = empty_store();
    let mut old = busy_batch();
    old.messages[0].tool_calls.push(tool_call("call-2", 11, 201));
    store.apply(&old).unwrap();

    let mut new = busy_batch();
    new.parser_version = 2;
    new.reading = 2;
    new.sessions[0].title = None;
    new.sessions[0].project = None;
    new.sessions[0].first_event_at = Some(150);
    new.threads[0].spawning_tool_call = Some("call-2".to_owned());
    new.messages[0].skill = None;
    new.messages[0].model_calls.pop();
    new.tool_results[0].outcome = Outcome::Denied;
    new.tool_results[0].result_bytes = Some(950);
    store.apply(&new).unwrap();

    let session = "SELECT title IS NULL AND first_event_at = 150 AND project_id IS NOT NULL FROM session";
    assert!(value::<bool>(&store, session));
    assert!(value::<bool>(
        &store,
        "SELECT tool_call.external_id = 'call-2' AND parent_thread_id IS NOT NULL
         FROM thread JOIN tool_call ON tool_call.id = spawning_tool_call_id"
    ));
    assert!(value::<bool>(&store, "SELECT skill_id IS NULL FROM message"));
    assert_eq!(
        column::<String>(
            &store,
            "SELECT name FROM model_call JOIN model ON model.id = model_id WHERE NOT withdrawn"
        ),
        ["model-a"]
    );
    assert_eq!(value::<i64>(&store, "SELECT sum(input_tokens) FROM model_call"), 1_000);
    assert_eq!(
        column::<bool>(
            &store,
            "SELECT message_id IS NOT NULL AND (outcome, result_bytes) IS ('denied', 950) FROM tool_call
             ORDER BY external_id"
        ),
        [true, false]
    );
}

#[test]
fn a_newer_parser_that_reads_the_same_facts_only_changes_the_item() {
    let mut store = empty_store();
    store.apply(&busy_batch()).unwrap();
    let before = change_number(&store);

    store
        .apply(&Batch {
            parser_version: 2,
            reading: 2,
            ..busy_batch()
        })
        .unwrap();

    let raised: Vec<_> = numbered_contents(&store)
        .into_iter()
        .filter(|(number, ..)| *number > before)
        .map(|(_, table, _)| table)
        .collect();
    assert_eq!(raised, ["source_item"]);
}

#[test]
fn a_worktree_stays_known_when_it_can_no_longer_be_found() {
    let mut store = empty_store();
    let mut batch = batch("item-1");
    let known = Location {
        worktree: Some("till".to_owned()),
        ..location("/home/sam/till", "main")
    };
    batch.messages.push(Message {
        location: Some(known),
        ..message("message-1", 0, 100)
    });
    store.apply(&batch).unwrap();

    batch.parser_version = 2;
    batch.reading = 2;
    batch.messages[0].location = Some(location("/home/sam/till", "main"));
    store.apply(&batch).unwrap();

    assert_eq!(column::<String>(&store, "SELECT worktree FROM location"), ["till"]);
}

#[test]
fn a_model_that_a_recorded_total_no_longer_names_stops_counting() {
    let mut store = empty_store();
    let mut batch = batch("item-1");
    batch.recorded_totals = vec![
        recorded(0, 50, &[("model-a", 10)]),
        recorded(20, 100, &[("model-a", 1_000)]),
    ];
    store.apply(&batch).unwrap();

    batch.parser_version = 2;
    batch.reading = 2;
    batch.recorded_totals = vec![RecordedTotal {
        starts_at: Some(30),
        ..recorded(20, 110, &[("model-b", 1_000)])
    }];
    store.apply(&batch).unwrap();

    assert!(value::<bool>(
        &store,
        "SELECT (web_searches, input_tokens, output_tokens, thinking_tokens, cache_read_tokens, cache_write_tokens,
                 cache_write_5m_tokens, cache_write_1h_tokens, cost_nanodollars, latest_message_at,
                 starts_at) = (0, 0, 0, 0, 0, 0, 0, 0, 0, 110, 30)
         FROM recorded_total JOIN model ON model.id = model_id WHERE name = 'model-a' AND source_position = 20"
    ));
    assert_eq!(
        column::<i64>(
            &store,
            "SELECT sum(input_tokens) FROM recorded_total GROUP BY source_position"
        ),
        [10, 1_000]
    );

    let before = dump(&store);
    store.apply(&batch).unwrap();
    assert_eq!(dump(&store), before);
}

#[test]
fn a_session_is_combined_from_every_item_that_describes_it() {
    let mut main = batch("item-1");
    main.sessions.push(Session {
        first_event_at: Some(100),
        last_event_at: Some(500),
        start_directory: Some("/home/sam/shop".to_owned()),
        title: Some("Fix the till".to_owned()),
        client_version: Some("1.0".to_owned()),
        ..session("session-1", 0)
    });
    let mut subagent = batch("item-2");
    subagent.sessions.push(Session {
        first_event_at: Some(200),
        last_event_at: Some(600),
        start_directory: Some("/home/sam/shop/till".to_owned()),
        client_version: Some("1.1".to_owned()),
        ..session("session-1", 0)
    });

    for batches in [[&main, &subagent], [&subagent, &main]] {
        let mut store = empty_store();
        for batch in batches {
            store.apply(batch).unwrap();
        }
        assert!(value::<bool>(
            &store,
            "SELECT (first_event_at, last_event_at, start_directory, title, client_version)
                        = (100, 600, '/home/sam/shop', 'Fix the till', '1.1')
             FROM session"
        ));
    }
}

#[test]
fn of_two_copies_of_a_session_the_longer_one_has_its_title() {
    let copy = |item: &str, title: &str, last_position| {
        let mut batch = batch(item);
        batch.sessions.push(Session {
            last_event_at: Some(500),
            title: Some(title.to_owned()),
            ..session("session-1", last_position)
        });
        batch
    };
    let (shorter, longer) = (copy("item-1", "Fix the till", 40), copy("item-2", "Mend the till", 50));
    let only_begun = copy("item-2", "Mend the till", 30);

    for batches in [
        vec![&shorter, &longer],
        vec![&longer, &shorter],
        vec![&only_begun, &shorter, &longer],
    ] {
        let mut store = empty_store();
        for batch in batches {
            store.apply(batch).unwrap();
        }
        assert_eq!(value::<String>(&store, "SELECT title FROM session"), "Mend the till");
    }
}

#[test]
fn of_two_copies_of_a_session_the_one_by_the_newer_parser_counts() {
    let copy = |source: &str, parser_version, title: &str, root_path| {
        let mut batch = batch("item-1");
        batch.source = source.to_owned();
        batch.parser_version = parser_version;
        batch.reading = parser_version;
        batch.sessions.push(Session {
            first_event_at: Some(100),
            last_event_at: Some(500),
            project: project(root_path),
            title: Some(title.to_owned()),
            ..session("session-1", 40)
        });
        batch
    };
    for (former, present) in [("home", "work"), ("work", "home")] {
        let mut store = empty_store();
        store.apply(&copy(former, 1, "Fix the till", "/home/sam")).unwrap();
        store.mark_expired(former, ["item-1"]).unwrap();
        store.apply(&copy(present, 1, "Fix the till", "/home/sam")).unwrap();
        store
            .apply(&copy(present, 2, "Mend the till", "/home/sam/shop"))
            .unwrap();
        let is_corrected = "SELECT (title, root_path) = ('Mend the till', '/home/sam/shop')
                            FROM session JOIN project ON project.id = project_id";
        assert!(value::<bool>(&store, is_corrected), "{former}");

        store.apply(&copy(present, 1, "Fix the till", "/home/sam")).unwrap();
        assert!(value::<bool>(&store, is_corrected), "{former}");
    }
}

#[test]
fn a_session_that_a_newer_parser_no_longer_mentions_is_the_same_in_any_order() {
    let mut old = batch("item-1");
    old.sessions.push(Session {
        title: Some("Fix the till".to_owned()),
        ..session("session-1", 40)
    });
    let mut other = batch("item-2");
    other.sessions.push(Session {
        title: Some("Mend the till".to_owned()),
        ..session("session-1", 40)
    });
    let silent = Batch {
        parser_version: 2,
        reading: 2,
        ..batch("item-2")
    };
    for batches in [
        [&old, &other, &silent],
        [&other, &silent, &old],
        [&other, &old, &silent],
    ] {
        let mut store = empty_store();
        for batch in batches {
            store.apply(batch).unwrap();
        }
        assert_eq!(value::<String>(&store, "SELECT title FROM session"), "Mend the till");
    }
}

#[test]
fn the_sessions_of_an_item_are_found_by_index() {
    let plan: String = empty_store()
        .connection
        .query_row(&format!("EXPLAIN QUERY PLAN {SESSIONS_OF_ITEM}"), [1], |row| {
            row.get("detail")
        })
        .unwrap();
    assert!(plan.starts_with("SEARCH"), "{plan}");
}

#[test]
fn a_thread_can_name_a_parent_and_a_call_that_have_not_been_imported() {
    let mut store = empty_store();
    let mut child = batch("item-1");
    child.threads.push(Thread {
        parent: Some(ThreadId::Subagent("agent-1".to_owned())),
        spawning_tool_call: Some("call-1".to_owned()),
        ..thread("session-1", "agent-2")
    });
    store.apply(&child).unwrap();

    let mut parent = batch("item-2");
    parent.threads.push(Thread {
        subagent_type: Some("reviewer".to_owned()),
        ..thread("session-1", "agent-1")
    });
    parent.messages.push(Message {
        tool_calls: vec![tool_call("call-1", 0, 100)],
        ..message("message-1", 0, 100)
    });
    store.apply(&parent).unwrap();

    assert!(value::<bool>(
        &store,
        "SELECT parent.subagent_type = 'reviewer' AND tool_call.message_id IS NOT NULL
         FROM thread JOIN thread AS parent ON parent.id = thread.parent_thread_id
         JOIN tool_call ON tool_call.id = thread.spawning_tool_call_id"
    ));
}

#[test]
fn a_parent_and_a_call_that_were_described_together_stay_together() {
    let main = || Some(ThreadId::Main);
    let agent = || Some(ThreadId::Subagent("agent-2".to_owned()));
    let described = |item: &str, parser_version, parent: Option<ThreadId>, call: Option<&str>| {
        let mut batch = batch(item);
        batch.parser_version = parser_version;
        batch.threads.push(Thread {
            parent,
            spawning_tool_call: call.map(str::to_owned),
            ..thread("session-1", "agent-1")
        });
        batch
    };
    for (one, other, expected) in [
        (
            (1, main(), Some("call-z")),
            (1, agent(), Some("call-a")),
            ("", "call-z"),
        ),
        (
            (1, main(), Some("call-a")),
            (1, agent(), Some("call-a")),
            ("agent-2", "call-a"),
        ),
        (
            (1, main(), Some("call-z")),
            (2, agent(), Some("call-a")),
            ("agent-2", "call-a"),
        ),
        ((1, main(), Some("call-a")), (2, None, Some("call-z")), ("", "call-a")),
        ((1, main(), Some("call-a")), (1, agent(), None), ("", "call-a")),
        ((1, main(), None), (2, None, Some("call-a")), ("", "call-a")),
    ] {
        let one = described("item-1", one.0, one.1, one.2);
        let other = described("item-2", other.0, other.1, other.2);
        for order in [[&one, &other], [&other, &one]] {
            let mut store = empty_store();
            for batch in order {
                store.apply(batch).unwrap();
            }
            assert_eq!(
                start_of(&store, "agent-1"),
                (Some(expected.0.to_owned()), Some(expected.1.to_owned()))
            );
        }
    }
}

#[test]
fn a_failed_batch_leaves_nothing_behind_and_the_next_one_is_not_affected() {
    let mut store = empty_store();
    store.apply(&batch("item-1")).unwrap();
    let before = dump(&store);
    let mut failing = Batch {
        checkpoint: vec![7],
        ..busy_batch()
    };
    failing.recorded_totals[0].usage[0].input_tokens = u64::MAX;

    let error = store.apply(&failing).unwrap_err();

    assert!(matches!(error, WriteError::NumberTooLarge));
    assert_eq!(dump(&store), before);

    let mut untouched = empty_store();
    untouched.apply(&batch("item-1")).unwrap();
    for store in [&mut store, &mut untouched] {
        store.apply(&busy_batch()).unwrap();
    }
    assert_eq!(dump(&store), dump(&untouched));
}

#[test]
fn batches_stored_together_are_stored_as_if_one_after_another() {
    let mut unfinished = busy_batch();
    let results = std::mem::take(&mut unfinished.tool_results);
    let batches = [
        unfinished,
        batch("item-2"),
        Batch {
            checkpoint: vec![2],
            tool_results: results,
            ..batch("item-1")
        },
    ];
    let mut together = empty_store();
    let mut in_turn = empty_store();

    together.apply_all(&batches).unwrap();
    for batch in &batches {
        in_turn.apply(batch).unwrap();
    }

    assert_eq!(dump(&together), dump(&in_turn));
}

#[test]
fn one_failed_batch_leaves_nothing_behind_of_those_stored_with_it() {
    let mut store = empty_store();
    store.apply(&batch("item-1")).unwrap();
    let before = dump(&store);
    let unknown = Batch {
        source: "elsewhere".to_owned(),
        ..batch("item-2")
    };

    let error = store
        .apply_all([&busy_batch(), &unknown, &batch("item-3")])
        .unwrap_err();

    assert!(matches!(error, WriteError::UnknownSource));
    assert_eq!(dump(&store), before);

    let mut untouched = empty_store();
    untouched.apply(&batch("item-1")).unwrap();
    for store in [&mut store, &mut untouched] {
        store.apply_all([&busy_batch(), &batch("item-3")]).unwrap();
    }
    assert_eq!(dump(&store), dump(&untouched));
}

#[test]
fn a_full_disk_fails_the_whole_batch_without_repeating_what_was_being_stored() {
    let mut store = empty_store();
    let before = dump(&store);
    let pages: i64 = value(&store, "SELECT page_count FROM pragma_page_count");
    store
        .connection
        .pragma_update(None, "max_page_count", pages + 2)
        .unwrap();
    let mut batch = busy_batch();
    batch
        .messages
        .extend((0..1_000).map(|n| message(&format!("secret-{n}"), 30 + n, 300)));

    let error = store.apply(&batch).unwrap_err();

    assert!(matches!(&error, WriteError::Sqlite(error) if error.code == ErrorCode::DiskFull));
    assert!(!error.is_corruption());
    assert_eq!(error.reason(), StoringFailureReason::DiskFull);
    for text in [format!("{error:?}"), error.to_string()] {
        assert!(!text.contains("secret") && !text.contains("INSERT"), "{text}");
    }
    assert_eq!(dump(&store), before);
}

#[test]
fn a_database_that_cannot_be_written_to_says_why() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("store.db");
    let mut store = Store::open(&path).unwrap();
    store.connection.busy_timeout(Duration::ZERO).unwrap();
    let mut reason = || store.register_source(&source("home")).map_err(|error| error.reason());

    let other = Connection::open(&path).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(reason(), Err(StoringFailureReason::DatabaseLocked));
    other.execute_batch("ROLLBACK").unwrap();
    assert_eq!(reason(), Ok(()));

    store.connection.pragma_update(None, "query_only", true).unwrap();
    let error = store.register_source(&source("work")).unwrap_err();
    assert_eq!(error.reason(), StoringFailureReason::DatabaseReadOnly);
    let broken_disk = WriteError::Sqlite(ffi::Error::new(ffi::SQLITE_IOERR_WRITE));
    assert_eq!(broken_disk.reason(), StoringFailureReason::DiskError);
    assert_eq!(WriteError::UnknownSource.reason(), StoringFailureReason::Other);
}

#[test]
fn a_damaged_database_is_told_from_other_failures() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("store.db");
    let mut store = Store::open(&path).unwrap();
    store.register_source(&source("home")).unwrap();
    store.apply(&busy_batch()).unwrap();
    let page: i64 = value(&store, "SELECT page_size FROM pragma_page_size");
    drop(store);
    let mut store = Store::open(&path).unwrap();
    let mut bytes = fs::read(&path).unwrap();
    bytes[page as usize..].fill(0xFF);
    fs::write(&path, bytes).unwrap();

    let error = store.apply(&busy_batch()).unwrap_err();

    assert!(error.is_corruption(), "{error:?}");
}

#[test]
fn a_batch_from_an_unknown_source_is_refused() {
    let mut store = empty_store();
    let unknown = Batch {
        source: "elsewhere".to_owned(),
        ..busy_batch()
    };
    assert!(matches!(store.apply(&unknown), Err(WriteError::UnknownSource)));
}

#[test]
fn batches_are_kept_after_closing() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("store.db");
    let mut store = Store::open(&path).unwrap();
    store.register_source(&source("home")).unwrap();
    store.apply(&busy_batch()).unwrap();
    let before = dump(&store);
    drop(store);

    let mut store = Store::open(&path).unwrap();
    store.apply(&busy_batch()).unwrap();

    assert_eq!(dump(&store), before);
}

#[test]
fn a_replaced_file_leaves_no_stale_values() {
    let mut store = empty_store();
    let mut old = batch("item-1");
    old.sessions.push(Session {
        title: Some("Fix the till".to_owned()),
        project: project("/home/sam/shop"),
        client_version: Some("1.0".to_owned()),
        last_event_at: Some(900),
        ..session("session-1", 900)
    });
    old.messages.push(Message {
        stop_reason: Some("tool_use".to_owned()),
        model_calls: vec![model_call("model-a", 1_000, 500), model_call("model-a", 1, 1)],
        tool_calls: vec![tool_call("call-1", 900, 200)],
        ..message("message-1", 900, 200)
    });
    store.apply(&old).unwrap();

    let mut new = batch("item-1");
    new.reading = 2;
    new.sessions.push(Session {
        project: project("/home/sam/till"),
        title: Some("Mend the till".to_owned()),
        last_event_at: Some(800),
        ..session("session-1", 10)
    });
    new.messages.push(Message {
        model_calls: vec![model_call("model-a", 1_000, 20)],
        ..message("message-1", 10, 200)
    });
    store.apply(&new).unwrap();

    assert!(value::<bool>(
        &store,
        "SELECT (root_path, title, client_version, last_event_at) IS ('/home/sam/till', 'Mend the till', NULL, 800)
         FROM session JOIN project ON project.id = project_id"
    ));
    assert!(value::<bool>(
        &store,
        "SELECT (source_position, stop_reason) IS (10, NULL) FROM message"
    ));
    assert_eq!(value::<i64>(&store, "SELECT sum(output_tokens) FROM model_call"), 20);
    assert!(value::<bool>(&store, "SELECT message_id IS NULL FROM tool_call"));

    let before = dump(&store);
    store.apply(&new).unwrap();
    assert_eq!(dump(&store), before);
}

#[test]
fn a_project_kept_from_an_earlier_reading_gives_way_to_one_found_later() {
    let mut store = empty_store();
    let readings = [
        (1, 0, project("/home/sam/shop")),
        (2, 0, None),
        (2, 10, project("/home/sam/till")),
    ];
    let mut roots = Vec::new();
    for (reading, position, project) in readings {
        let mut batch = batch("item-1");
        batch.reading = reading;
        batch.sessions.push(Session {
            project,
            ..session("session-1", position)
        });
        store.apply(&batch).unwrap();
        roots.push(value::<String>(
            &store,
            "SELECT root_path FROM session JOIN project ON project.id = project_id",
        ));
    }
    assert_eq!(roots, ["/home/sam/shop", "/home/sam/shop", "/home/sam/till"]);
}

#[test]
fn a_project_kept_from_an_earlier_reading_counts_before_that_of_a_later_item() {
    let mut store = empty_store();
    for (item, reading, first_event_at, project) in [
        ("item-1", 1, 100, project("/home/sam/shop")),
        ("item-1", 2, 100, None),
        ("item-2", 1, 200, project("/home/sam/till")),
    ] {
        let mut batch = batch(item);
        batch.reading = reading;
        batch.sessions.push(Session {
            project,
            first_event_at: Some(first_event_at),
            ..session("session-1", 0)
        });
        store.apply(&batch).unwrap();
    }

    let root = "SELECT root_path FROM session JOIN project ON project.id = project_id";
    assert_eq!(value::<String>(&store, root), "/home/sam/shop");
}

#[derive(Clone, Copy)]
enum Resolved {
    Known(&'static str),
    Guessed(&'static str),
}

use Resolved::{Guessed, Known};

fn resolved(item: &str, (parser_version, reading, position): (u32, u32, u64), resolved: Resolved) -> Batch {
    let (known, guessed) = match resolved {
        Known(root) => (Some(root), None),
        Guessed(root) => (None, Some(root)),
    };
    let mut batch = batch(item);
    batch.parser_version = parser_version;
    batch.reading = reading;
    batch.sessions.push(Session {
        project: known.and_then(project),
        guessed_project: guessed.and_then(project),
        ..session("session-1", position)
    });
    batch.messages.push(Message {
        location: Some(Location {
            worktree: known.map(str::to_owned),
            guessed_worktree: guessed.map(str::to_owned),
            ..location("/home/sam/shop/till", "main")
        }),
        ..message(&format!("{item}-message"), position, 100)
    });
    batch
}

fn project_and_worktree(batches: &[&Batch]) -> (String, String) {
    let mut store = empty_store();
    for batch in batches {
        store.apply(batch).unwrap();
    }
    let before = dump(&store);
    store.apply(batches.last().unwrap()).unwrap();
    assert_eq!(dump(&store), before);
    (
        value(
            &store,
            "SELECT root_path FROM session JOIN project ON project.id = project_id",
        ),
        value(&store, "SELECT worktree FROM location"),
    )
}

#[test]
fn a_guess_never_replaces_what_is_known_whichever_is_read_first() {
    let first = (2, 1, 10);
    for (case, second) in [
        ("the same records again", first),
        ("later records", (2, 1, 20)),
        ("a new reading", (2, 2, 10)),
        ("a new reading that is shorter", (2, 2, 0)),
        ("a newer parser", (3, 2, 10)),
        ("an older parser", (1, 2, 10)),
    ] {
        for (known, guess) in [("/home/sam", "/srv/shop"), ("/srv/shop", "/home/sam")] {
            let expected = (known.to_owned(), known.to_owned());
            for item in ["item-1", "item-2"] {
                for (one, other) in [(Known(known), Guessed(guess)), (Guessed(guess), Known(known))] {
                    let batches = [resolved("item-1", first, one), resolved(item, second, other)];
                    let settled = project_and_worktree(&[&batches[0], &batches[1]]);
                    assert_eq!(settled, expected, "{case}, {item}");
                }
            }
        }
    }
}

#[test]
fn a_guess_lasts_until_the_project_is_known() {
    let guess = resolved("item-1", (1, 1, 10), Guessed("/home/sam/shop/till"));
    let mut nothing = resolved("item-1", (1, 2, 10), Guessed(""));
    nothing.sessions[0].guessed_project = None;
    nothing.messages[0].location = Some(location("/home/sam/shop/till", "main"));
    let known = resolved("item-1", (1, 2, 20), Known("/home/sam/shop"));

    assert_eq!(project_and_worktree(&[&guess, &nothing]).0, "/home/sam/shop/till");
    assert_eq!(project_and_worktree(&[&guess, &nothing, &known]).0, "/home/sam/shop");
    assert_eq!(project_and_worktree(&[&known, &nothing, &guess]).0, "/home/sam/shop");
}

#[test]
fn the_first_guess_stays_until_something_is_known() {
    let first = (2, 1, 10);
    for second in [first, (2, 1, 20), (2, 2, 10), (3, 2, 10), (1, 2, 10)] {
        for item in ["item-1", "item-2"] {
            for (one, other) in [("/home/sam", "/srv/shop"), ("/srv/shop", "/home/sam")] {
                let batches = [
                    resolved("item-1", first, Guessed(one)),
                    resolved(item, second, Guessed(other)),
                ];
                let settled = project_and_worktree(&[&batches[0], &batches[1]]);
                assert_eq!(settled, (one.to_owned(), one.to_owned()), "{second:?}, {item}");
            }
        }
    }
}

#[test]
fn a_guess_that_does_not_count_adds_no_project() {
    for first in [Known("/home/sam"), Guessed("/home/sam")] {
        let mut store = empty_store();
        store.apply(&resolved("item-1", (1, 1, 10), first)).unwrap();
        let before = change_number(&store);

        store
            .apply(&resolved("item-1", (1, 1, 10), Guessed("/srv/shop")))
            .unwrap();

        assert_eq!(column::<String>(&store, "SELECT root_path FROM project"), ["/home/sam"]);
        assert_eq!(change_number(&store), before);
    }
}

#[test]
fn a_new_reading_goes_on_growing_after_its_first_batch() {
    let mut store = empty_store();
    store.apply(&busy_batch()).unwrap();
    store
        .apply(&Batch {
            reading: 2,
            ..busy_batch()
        })
        .unwrap();
    let mut more = batch("item-1");
    more.reading = 2;
    more.messages.push(Message {
        stop_reason: Some("end_turn".to_owned()),
        ..message("message-1", 30, 260)
    });
    store.apply(&more).unwrap();

    assert!(value::<bool>(
        &store,
        "SELECT (stop_reason, source_position, ended_at) = ('end_turn', 10, 260) AND skill_id IS NOT NULL FROM message"
    ));
    assert_eq!(
        value::<i64>(&store, "SELECT count(*) FROM model_call WHERE NOT withdrawn"),
        2
    );
}

#[test]
fn a_recorded_total_that_names_a_model_twice_is_added_up() {
    let mut store = empty_store();
    let mut batch = batch("item-1");
    let mut total = recorded(20, 100, &[("model-a", 1_000), ("model-b", 7), ("model-a", 500)]);
    total.usage[0].thinking_tokens = Some(3);
    batch.recorded_totals.push(total);
    store.apply(&batch).unwrap();

    assert!(value::<bool>(
        &store,
        "SELECT (web_searches, input_tokens, output_tokens, thinking_tokens, cache_read_tokens, cache_write_tokens,
                 cost_nanodollars) IS (2, 1500, 10, NULL, 12, 14, 16)
         FROM recorded_total JOIN model ON model.id = model_id WHERE name = 'model-a'"
    ));
    let before = dump(&store);
    store.apply(&batch).unwrap();
    assert_eq!(dump(&store), before);
}

#[test]
fn a_recorded_total_can_name_no_model() {
    let mut store = empty_store();
    let mut batch = batch("item-1");
    let mut total = recorded(20, 100, &[("model-a", 1_000), ("model-b", 500)]);
    for usage in &mut total.usage {
        usage.model = None;
    }
    batch.recorded_totals.push(total);
    store.apply(&batch).unwrap();

    assert!(value::<bool>(
        &store,
        "SELECT (name, input_tokens) = ('', 1500) FROM recorded_total JOIN model ON model.id = model_id"
    ));
    let before = dump(&store);
    store.apply(&batch).unwrap();
    assert_eq!(dump(&store), before);
}

fn shared_facts(item: &str, parser_version: u32, value: u32) -> Batch {
    let marker = format!("as-{value}");
    let time = i64::from(value);
    let mut batch = batch(item);
    batch.parser_version = parser_version;
    batch.threads.push(Thread {
        subagent_type: Some(marker.clone()),
        parent: Some(ThreadId::Subagent(marker.clone())),
        ..thread("session-1", "agent-1")
    });
    batch.turns.push(Turn {
        thread: main_thread("session-1"),
        id: "turn-1".to_owned(),
        started_at: Some(time),
        started_by: Some(if value == 1 {
            StartedBy::Agent
        } else {
            StartedBy::Person
        }),
    });
    batch.turn_spans.push(TurnSpan {
        thread: main_thread("session-1"),
        turn: "turn-1".to_owned(),
        id: "span-1".to_owned(),
        ended_at: time,
        duration_ms: value.into(),
    });
    batch.compactions.push(Compaction {
        thread: main_thread("session-1"),
        id: "compaction-1".to_owned(),
        occurred_at: time,
        triggered_by: Some(marker.clone()),
        tokens_before: Some(value.into()),
        tokens_after: None,
        duration_ms: None,
    });
    batch.tool_starts.push(ToolStart {
        tool_call: "call-1".to_owned(),
        started_at: time,
    });
    batch.tool_results.push(ToolResult {
        result_bytes: Some(value.into()),
        ..tool_result("call-1", time)
    });
    batch.sessions.push(Session {
        project: Some(Project {
            root_path: "/home/sam/shop".to_owned(),
            host: None,
            display_name: marker.clone(),
        }),
        ..session("session-1", 0)
    });
    let mut call = tool_call(&format!("{item}-call"), 0, 100);
    call.tool.kind = if value == 1 {
        ToolKind::FileEdit
    } else {
        ToolKind::Shell
    };
    call.tool.mcp_server = Some(marker.clone());
    batch.messages.push(Message {
        location: Some(Location {
            worktree: Some(marker),
            ..location("/home/sam/shop", "main")
        }),
        tool_calls: vec![call],
        ..message(&format!("{item}-message"), 0, 100)
    });
    batch
}

#[test]
fn every_kind_of_tool_can_be_stored() {
    let mut store = empty_store();
    let mut batch = batch("item-1");
    let calls = ToolKind::ALL.iter().map(|&kind| {
        let mut call = tool_call(kind.name(), 0, 100);
        call.tool.name = kind.name().to_owned();
        call.tool.kind = kind;
        call
    });
    batch.messages.push(Message {
        tool_calls: calls.collect(),
        ..message("message-1", 0, 100)
    });

    store.apply(&batch).unwrap();

    let stored = value::<i64>(&store, "SELECT count(*) FROM tool WHERE kind = name");
    assert_eq!(stored, ToolKind::ALL.len() as i64);
}

#[test]
fn every_kind_of_model_call_can_be_stored() {
    let mut store = empty_store();
    let mut batch = batch("item-1");
    let calls = ModelCallKind::ALL.iter().map(|&kind| ModelCall {
        kind,
        ..model_call("model-a", 1, 1)
    });
    batch.messages.push(Message {
        model_calls: calls.collect(),
        ..message("message-1", 0, 100)
    });

    store.apply(&batch).unwrap();

    let stored = column::<String>(&store, "SELECT kind FROM model_call ORDER BY position");
    let names: Vec<_> = ModelCallKind::ALL.iter().map(|kind| kind.name()).collect();
    assert_eq!(stored, names);
}

#[test]
fn a_client_request_can_have_every_purpose() {
    let mut store = empty_store();
    let mut batch = batch("item-1");
    batch.client_requests = (0..)
        .zip(RequestPurpose::ALL)
        .map(|(position, &purpose)| ClientRequest {
            purpose,
            ..client_request(&format!("request-{position}"), position, 100)
        })
        .collect();

    store.apply(&batch).unwrap();

    let stored = column::<String>(&store, "SELECT purpose FROM message ORDER BY external_id");
    let names: Vec<_> = RequestPurpose::ALL.iter().map(|purpose| purpose.name()).collect();
    assert_eq!(stored, names);
}

#[test]
fn a_client_request_is_priced_on_its_own_thread_and_makes_no_turn() {
    let mut store = empty_store();
    store
        .replace_prices(PriceOrigin::Bundled, &[price("model-a", 0)])
        .unwrap();
    let mut batch = batch("item-1");
    let subagent = ThreadKey {
        thread: ThreadId::Subagent("agent-1".to_owned()),
        ..main_thread("session-1")
    };
    for (id, thread, input) in [
        ("request-1", main_thread("session-1"), 1_000_000),
        ("request-2", subagent, 2_000_000),
    ] {
        batch.client_requests.push(ClientRequest {
            thread,
            turn: Some("turn-1".to_owned()),
            model_calls: vec![model_call("model-a", input, 0)],
            ..client_request(id, 5, 100)
        });
    }

    store.apply(&batch).unwrap();

    let costs = "SELECT thread.external_id || ' ' || cost_nanodollars FROM model_call
                 JOIN message ON message.id = message_id JOIN thread ON thread.id = thread_id
                 WHERE request_turn = 'turn-1' ORDER BY 1";
    assert_eq!(column::<String>(&store, costs), [" 3000000000", "agent-1 6000000000"]);
    assert_eq!(value::<i64>(&store, "SELECT count(*) FROM turn"), 0);
    let twice = with_input(price("model-a", 0), 6);
    store.replace_prices(PriceOrigin::Bundled, &[twice]).unwrap();
    assert_eq!(column::<String>(&store, costs), [" 6000000000", "agent-1 12000000000"]);
}

#[test]
fn every_outcome_can_be_stored() {
    let mut store = empty_store();
    let mut batch = batch("item-1");
    let results = Outcome::ALL.iter().map(|&outcome| ToolResult {
        outcome,
        ..tool_result(outcome.name(), 100)
    });
    batch.tool_results.extend(results);

    store.apply(&batch).unwrap();

    let stored = value::<i64>(&store, "SELECT count(*) FROM tool_call WHERE outcome = external_id");
    assert_eq!(stored, Outcome::ALL.len() as i64);
}

#[test]
fn a_turn_can_be_started_by_anything_on_the_list() {
    let mut store = empty_store();
    let mut batch = batch("item-1");
    batch.turns.extend(StartedBy::ALL.iter().map(|&started_by| Turn {
        thread: main_thread("session-1"),
        id: started_by.name().to_owned(),
        started_at: None,
        started_by: Some(started_by),
    }));

    store.apply(&batch).unwrap();

    let stored = value::<i64>(&store, "SELECT count(*) FROM turn WHERE started_by = external_id");
    assert_eq!(stored, StartedBy::ALL.len() as i64);
}

#[test]
fn a_price_of_every_origin_can_be_stored() {
    let mut store = empty_store();
    for &origin in PriceOrigin::ALL {
        store.replace_prices(origin, &[price(origin.name(), 0)]).unwrap();
    }

    let stored = value::<i64>(
        &store,
        "SELECT count(*) FROM price JOIN model ON model.id = model_id WHERE origin = name",
    );
    assert_eq!(stored, PriceOrigin::ALL.len() as i64);
}

#[test]
fn a_source_can_have_every_mode_and_state() {
    let mut store = empty_store();
    for &mode in SourceMode::ALL {
        for &state in SourceState::ALL {
            let source = Source {
                mode,
                state,
                ..source("home")
            };
            store.register_source(&source).unwrap();

            let stored = value::<String>(&store, "SELECT mode || ' ' || state FROM source WHERE name = 'home'");
            assert_eq!(stored, format!("{} {}", mode.name(), state.name()));
        }
    }
}

const SHARED_VALUES: [&str; 8] = [
    "SELECT json_array(child.subagent_type, parent.external_id) FROM (SELECT * FROM thread WHERE external_id = 'agent-1')
     AS child JOIN thread AS parent ON parent.id = child.parent_thread_id",
    "SELECT json_array(started_at, started_by) FROM turn",
    "SELECT json_array(ended_at, duration_ms) FROM turn_span",
    "SELECT json_array(occurred_at, triggered_by, tokens_before) FROM compaction",
    "SELECT json_array(started_at, ended_at, result_bytes) FROM tool_call WHERE external_id = 'call-1'",
    "SELECT json_array(display_name) FROM project",
    "SELECT json_array(kind, mcp_server) FROM tool",
    "SELECT json_array(worktree) FROM location",
];

#[test]
fn the_newest_parser_counts_in_every_shared_row_whatever_its_values_and_order() {
    for (older_value, newer_value) in [(1, 2), (2, 1)] {
        let older = shared_facts("item-1", 1, older_value);
        let newer = shared_facts("item-2", 2, newer_value);
        let shared = |batches: &[&Batch]| {
            let mut store = empty_store();
            for batch in batches {
                store.apply(batch).unwrap();
            }
            SHARED_VALUES.map(|query| value::<String>(&store, query))
        };
        let expected = shared(&[&newer]);
        assert_eq!(shared(&[&older, &newer]), expected);
        assert_eq!(shared(&[&newer, &older]), expected);
    }
}

#[test]
fn an_older_parser_only_fills_in_what_is_missing() {
    let turn = |item: &str, parser_version, started_at, started_by: Option<StartedBy>| {
        let mut batch = batch(item);
        batch.parser_version = parser_version;
        batch.turns.push(Turn {
            thread: main_thread("session-1"),
            id: "turn-1".to_owned(),
            started_at,
            started_by,
        });
        batch.threads.push(Thread {
            subagent_type: started_by.map(|started_by| started_by.name().to_owned()),
            depth: started_at.map(|_| parser_version),
            ..thread("session-1", "agent-1")
        });
        batch
    };
    let newer = turn("item-1", 2, Some(5), None);
    let older = turn("item-2", 1, Some(9), Some(StartedBy::Person));
    for order in [[&newer, &older], [&older, &newer]] {
        let mut store = empty_store();
        for batch in order {
            store.apply(batch).unwrap();
        }
        assert!(value::<bool>(
            &store,
            "SELECT (started_at, started_by) = (5, 'person') FROM turn"
        ));
        assert!(value::<bool>(
            &store,
            "SELECT (depth, subagent_type) = (2, 'person') FROM thread WHERE external_id = 'agent-1'"
        ));
    }
}

#[test]
fn an_older_parser_reading_the_same_item_again_keeps_what_the_newer_one_said() {
    let mut store = empty_store();
    let mut newer = busy_batch();
    newer.parser_version = 2;
    newer.messages[0].skill = None;
    newer.messages[0].effort = Some("high".to_owned());
    store.apply(&newer).unwrap();

    let mut older = busy_batch();
    older.reading = 2;
    older.sessions[0].last_position = 50;
    older.sessions[0].title = Some("Mend the till".to_owned());
    older.sessions[0].project = project("/home/sam");
    older.sessions[0].start_directory = Some("/home/sam/shop".to_owned());
    older.messages[0].positions = at(50);
    older.messages[0].effort = Some("low".to_owned());
    older.messages[0].turn = None;
    older.messages[0].model_calls = vec![model_call("model-b", 7, 7)];
    older.messages[0].tool_calls = vec![tool_call("call-2", 10, 200)];
    older.recorded_totals = vec![recorded(20, 200, &[("model-b", 3)])];
    older.messages.push(message("message-2", 40, 300));
    store.apply(&older).unwrap();

    assert!(value::<bool>(
        &store,
        "SELECT (title, start_directory, project.root_path) = ('Fix the till', '/home/sam/shop', '/home/sam/shop')
         FROM session JOIN project ON project.id = project_id"
    ));
    assert_eq!(
        column::<bool>(
            &store,
            "SELECT turn_id IS NOT NULL AND skill_id IS NOT NULL AND effort = 'high' FROM message ORDER BY external_id"
        ),
        [true, false]
    );
    assert_eq!(
        column::<i64>(&store, "SELECT input_tokens FROM model_call WHERE NOT withdrawn"),
        [1_000, 10]
    );
    assert_eq!(
        value::<i64>(&store, "SELECT count(*) FROM tool_call WHERE message_id IS NOT NULL"),
        2
    );
    assert_eq!(
        column::<i64>(&store, "SELECT input_tokens FROM recorded_total"),
        [1_000]
    );
    assert_eq!(store.source_item("home", "item-1").unwrap().unwrap().parser_version, 2);
}

#[test]
fn a_subagent_without_an_id_is_refused_instead_of_becoming_the_main_thread() {
    let nameless = || ThreadId::Subagent(String::new());
    let mut own = busy_batch();
    own.messages[0].thread.thread = nameless();
    let mut parent = busy_batch();
    parent.threads[0].parent = Some(nameless());
    for batch in [own, parent] {
        let mut store = empty_store();
        let before = dump(&store);
        assert!(matches!(store.apply(&batch), Err(WriteError::MissingThreadId)));
        assert_eq!(dump(&store), before);
    }
}
