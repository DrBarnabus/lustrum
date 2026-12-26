use lustrum_model::{Batch, Location, Message, Outcome, PriceOrigin, ToolResult};

use super::{
    Fixture,
    facts::{SOURCES, batch, busy_batch, main_thread, message, model_call, price, tool_call},
    rows_in_copy,
};
use crate::ReplicaError;

const STATE: &str = "SELECT write_run, change_number FROM copy_state";

#[test]
fn a_new_copy_has_a_row_in_every_table() {
    let mut fixture = Fixture::new();
    fixture
        .store
        .replace_prices(PriceOrigin::Bundled, &[price("model-a")])
        .unwrap();
    fixture.store.apply(&busy_batch()).unwrap();

    let (replica, _) = fixture.rebuild();

    fixture.assert_same_facts(&replica);
    for (table, _) in super::FACTS {
        let rows = rows_in_copy(&replica.connection, &format!("SELECT * FROM {table}"));
        assert!(!rows.is_empty(), "{table}");
    }
    let unpriced = "SELECT * FROM model_call WHERE cost_nanodollars IS NULL";
    assert!(rows_in_copy(&replica.connection, unpriced).is_empty());
}

#[test]
fn catching_up_after_every_kind_of_change_gives_the_same_facts() {
    let mut fixture = Fixture::new();
    let (mut replica, _) = fixture.rebuild();
    let mut reader = fixture.reader();
    let mut check = |fixture: &Fixture| {
        replica.catch_up(&mut reader).unwrap();
        fixture.assert_same_facts(&replica);
        let last_change = fixture.store.last_change().unwrap();
        assert_eq!(replica.changed_at(), last_change.map(|change| change.stored_at));
    };

    fixture.store.apply(&busy_batch()).unwrap();
    check(&fixture);

    // The same file with other content, so rows are changed, withdrawn and detached.
    let mut replaced = busy_batch();
    replaced.reading = 1;
    replaced.messages[0].model_calls.truncate(1);
    replaced.messages[0].tool_calls.remove(1);
    replaced.messages[1].occurred_at = 90;
    replaced.messages[1].skill = Some("deploy".to_owned());
    replaced.sessions[0].title = Some("Mend the till".to_owned());
    fixture.store.apply(&replaced).unwrap();
    check(&fixture);

    fixture.store.mark_expired("home", ["item-1"]).unwrap();
    check(&fixture);
}

#[test]
fn a_withdrawn_call_leaves_the_copy() {
    let fixture_with = |calls: usize, reading: u32| Batch {
        reading,
        messages: vec![Message {
            model_calls: vec![model_call(10); calls],
            ..message("message-1", 0)
        }],
        ..batch("item-1")
    };
    let mut fixture = Fixture::with(&fixture_with(2, 0));
    let (mut replica, _) = fixture.rebuild();
    let calls = "SELECT position FROM model_call";
    assert_eq!(rows_in_copy(&replica.connection, calls), [["0"], ["1"]]);

    fixture.store.apply(&fixture_with(1, 1)).unwrap();
    replica.catch_up(&mut fixture.reader()).unwrap();
    assert_eq!(rows_in_copy(&replica.connection, calls), [["0"]]);
    drop(replica);
    assert_eq!(rows_in_copy(&fixture.open().connection, calls), [["0"]]);

    std::fs::remove_file(fixture.copy()).unwrap();
    let (mut replica, _) = fixture.rebuild();
    assert_eq!(rows_in_copy(&replica.connection, calls), [["0"]]);

    fixture.store.apply(&fixture_with(2, 2)).unwrap();
    replica.catch_up(&mut fixture.reader()).unwrap();
    assert_eq!(rows_in_copy(&replica.connection, calls), [["0"], ["1"]]);
}

#[test]
fn a_tool_call_is_copied_once_the_call_itself_is_seen() {
    let result = Batch {
        tool_results: vec![ToolResult {
            tool_call: "call-1".to_owned(),
            ended_at: 400,
            outcome: Outcome::Failed,
            result_bytes: None,
        }],
        ..batch("item-1")
    };
    let mut fixture = Fixture::with(&result);
    let (mut replica, _) = fixture.rebuild();
    let outcomes = "SELECT outcome FROM tool_call";
    assert!(rows_in_copy(&replica.connection, outcomes).is_empty());

    let call = Batch {
        messages: vec![Message {
            tool_calls: vec![tool_call("call-1", 0)],
            ..message("message-1", 0)
        }],
        ..batch("item-1")
    };
    fixture.store.apply(&call).unwrap();
    replica.catch_up(&mut fixture.reader()).unwrap();

    assert_eq!(rows_in_copy(&replica.connection, outcomes), [["'failed'"]]);
    fixture.assert_same_facts(&replica);
}

#[test]
fn a_message_that_moves_takes_its_calls_along() {
    let mut fixture = Fixture::with(&busy_batch());
    let (mut replica, _) = fixture.rebuild();
    let branches = "SELECT DISTINCT branch FROM (
                        SELECT message_id, location_id FROM model_call UNION ALL
                        SELECT message_id, location_id FROM tool_call
                    ) JOIN location ON location.id = location_id WHERE message_id = 1";
    assert_eq!(rows_in_copy(&replica.connection, branches), [["'main'"]]);

    let moved = Batch {
        messages: vec![Message {
            location: Some(Location {
                host: None,
                directory: "/home/sam/shop".to_owned(),
                branch: Some("till".to_owned()),
                worktree: None,
                guessed_worktree: None,
            }),
            ..message("message-1", 5)
        }],
        ..batch("item-1")
    };
    fixture.store.apply(&moved).unwrap();
    replica.catch_up(&mut fixture.reader()).unwrap();

    assert_eq!(rows_in_copy(&replica.connection, branches), [["'till'"]]);
    fixture.assert_same_facts(&replica);
}

#[test]
fn each_move_alone_reaches_the_copy() {
    let sent = |id: &str, call: &str| Message {
        model_calls: vec![model_call(1), model_call(2)],
        tool_calls: vec![tool_call(call, 0)],
        ..message(id, 0)
    };
    let from = |source: &str, reading, messages| Batch {
        source: source.to_owned(),
        reading,
        messages,
        ..batch("item-1")
    };
    let [first_by_name, second_by_name] = SOURCES;
    let start = from(second_by_name, 0, vec![sent("m", "c1"), sent("n", "c2")]);
    let read_again = |reading, message| from(second_by_name, reading, vec![message]);

    for (name, moves) in [
        ("the source item", vec![from(first_by_name, 0, vec![sent("m", "c1")])]),
        (
            "the session",
            vec![read_again(
                1,
                Message {
                    thread: main_thread("session-2"),
                    ..sent("m", "c1")
                },
            )],
        ),
        (
            "the skill",
            vec![read_again(
                1,
                Message {
                    skill: Some("review".to_owned()),
                    ..sent("m", "c1")
                },
            )],
        ),
        (
            "the time",
            vec![read_again(
                1,
                Message {
                    occurred_at: 50,
                    ..sent("m", "c1")
                },
            )],
        ),
        (
            "a tool call, to another message and back",
            vec![
                read_again(1, sent("m", "c2")),
                from(second_by_name, 2, vec![sent("n", "c2"), sent("m", "c1")]),
            ],
        ),
        (
            "model calls, withdrawn and restored",
            vec![
                read_again(
                    1,
                    Message {
                        model_calls: Vec::new(),
                        ..sent("m", "c1")
                    },
                ),
                read_again(2, sent("m", "c1")),
            ],
        ),
    ] {
        let mut fixture = Fixture::with(&start);
        let (mut replica, _) = fixture.rebuild();
        let mut reader = fixture.reader();
        for (step, batch) in moves.iter().enumerate() {
            fixture.store.apply(batch).unwrap();
            replica.catch_up(&mut reader).unwrap();
            println!("{name}, step {step}");
            fixture.assert_same_facts(&replica);
        }
    }
}

#[test]
fn a_catch_up_that_fails_partway_applies_nothing() {
    let mut fixture = Fixture::with(&busy_batch());
    let (mut replica, _) = fixture.rebuild();
    let state = rows_in_copy(&replica.connection, STATE);
    let sessions = "SELECT * FROM session";
    let before = rows_in_copy(&replica.connection, sessions);
    replica.connection.execute_batch("DROP TABLE recorded_total").unwrap();

    let mut next = busy_batch();
    next.sessions[0].title = Some("Mend the till".to_owned());
    next.sessions[0].last_position = 9;
    next.recorded_totals[0].position = 9;
    fixture.store.apply(&next).unwrap();
    let mut reader = fixture.reader();

    for _ in 0..2 {
        let error = replica.catch_up(&mut reader).unwrap_err();
        assert!(matches!(error, ReplicaError::DuckDb(_)), "{error:?}");
        assert_eq!(rows_in_copy(&replica.connection, STATE), state);
        assert_eq!(rows_in_copy(&replica.connection, sessions), before);
    }
    drop(replica);

    let (replica, _) = fixture.rebuild();
    fixture.assert_same_facts(&replica);
}

#[test]
fn rows_are_not_applied_if_the_position_cannot_be_saved() {
    let mut fixture = Fixture::with(&batch("item-1"));
    let (mut replica, _) = fixture.rebuild();
    replica
        .connection
        .execute_batch("ALTER TABLE copy_state RENAME TO other")
        .unwrap();
    fixture.store.apply(&busy_batch()).unwrap();

    let error = replica.catch_up(&mut fixture.reader()).unwrap_err();

    assert!(matches!(error, ReplicaError::DuckDb(_)), "{error:?}");
    for (table, _) in super::FACTS.iter().filter(|(table, _)| *table != "source") {
        let rows = rows_in_copy(&replica.connection, &format!("SELECT * FROM {table}"));
        assert!(rows.is_empty(), "{table}");
    }
}

#[test]
fn the_position_is_saved_with_the_rows() {
    let mut fixture = Fixture::new();
    let (mut replica, _) = fixture.rebuild();
    fixture.store.apply(&busy_batch()).unwrap();
    let mut reader = fixture.reader();
    let position = reader.snapshot().unwrap().position();

    replica.catch_up(&mut reader).unwrap();

    let expected = [[
        position.write_run.unwrap().to_string(),
        position.change_number.to_string(),
    ]];
    assert_eq!(rows_in_copy(&replica.connection, STATE), expected);
}
