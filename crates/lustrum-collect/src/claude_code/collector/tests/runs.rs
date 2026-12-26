use super::*;

const WORKFLOW_CALL: &str = "toolu_workflow";

fn starting() -> Vec<String> {
    vec![
        Main.prompt(1, "p1"),
        Main.reply(2, "msg_1", &tool_use(WORKFLOW_CALL, "Workflow", "{}")),
        Main.spawn_result(3, "p1", WORKFLOW_CALL, &workflow(RUN)),
    ]
}

fn working() -> String {
    text_of(&[Subagent.reply(4, "msg_2", &text())])
}

fn write_worker(home: &Home, path: &str) {
    home.write(path, working());
    home.write(&transcript::metadata_of(path), workflow_metadata());
}

fn linked_to(parent: &str, call: &str) -> Option<(String, String)> {
    Some((parent.to_owned(), call.to_owned()))
}

#[test]
fn a_subagent_is_linked_whichever_file_is_read_first() {
    for order in [[MAIN, IN_RUN], [IN_RUN, MAIN]] {
        for is_restarted in [false, true] {
            let home = Home::new();
            let mut database = home.database();
            let mut collector = database.collector();
            for path in order {
                assert_eq!(database.link(), None);
                if is_restarted {
                    collector = database.collector();
                }
                if path == MAIN {
                    home.write(MAIN, text_of(&starting()));
                } else {
                    write_worker(&home, IN_RUN);
                }
                database.look(&mut collector, Scope::Everything);
            }

            assert_eq!(database.link(), linked_to("", WORKFLOW_CALL));
            assert_eq!(database.facts(), home.facts_when_imported_at_once());
        }
    }
}

#[test]
fn subagents_that_appear_later_are_linked_too() {
    let home = Home::with(MAIN, &starting());
    write_worker(&home, IN_RUN);
    let mut database = home.database();
    database.import();
    let later = IN_RUN.replace(AGENT, OTHER_AGENT);
    write_worker(&home, &later);

    let look = database.import();

    let threads = &look.only().batch.threads;
    let calls: Vec<_> = threads
        .iter()
        .filter_map(|thread| thread.spawning_tool_call.as_deref())
        .collect();
    assert_eq!(calls, [WORKFLOW_CALL]);

    home.append(&later, text_of(&[Subagent.reply(5, "msg_3", &text())]));
    assert_eq!(database.import().only().batch.threads, []);
}

#[test]
fn a_run_stays_known_after_its_transcript_was_replaced() {
    let home = Home::with(MAIN, &starting());
    let mut database = home.database();
    database.import();
    home.write(MAIN, text_of(&starting()[..1]));
    assert_eq!(database.import().only().batch.reading, 2);
    home.remove(MAIN);
    database.import();

    write_worker(&home, IN_RUN);
    database.import();

    assert_eq!(database.link(), linked_to("", WORKFLOW_CALL));
}

#[test]
fn a_subagent_can_start_a_run() {
    let starting = [
        Subagent.reply(2, "msg_1", &tool_use(WORKFLOW_CALL, "Workflow", "{}")),
        Subagent.spawn_result(3, "p1", WORKFLOW_CALL, &workflow(RUN)),
    ];
    let home = Home::with(SUBAGENT, &starting);
    write_worker(&home, &IN_RUN.replace(AGENT, OTHER_AGENT));
    let mut database = home.database();

    database.import();

    assert_eq!(database.link(), linked_to(AGENT, WORKFLOW_CALL));
}

#[test]
fn of_two_calls_that_started_a_run_the_same_one_always_counts() {
    let resuming = |call| {
        text_of(&[
            Subagent.reply(5, "msg_9", &tool_use(call, "Workflow", "{}")),
            Subagent.spawn_result(6, "p1", call, &workflow(RUN)),
        ])
    };
    for (call, expected) in [
        ("toolu_a", linked_to("", WORKFLOW_CALL)),
        ("toolu_z", linked_to(AGENT, "toolu_z")),
    ] {
        for order in [
            [SUBAGENT, MAIN, IN_RUN],
            [MAIN, SUBAGENT, IN_RUN],
            [SUBAGENT, IN_RUN, MAIN],
            [MAIN, IN_RUN, SUBAGENT],
            [IN_RUN, SUBAGENT, MAIN],
            [IN_RUN, MAIN, SUBAGENT],
        ] {
            let home = Home::new();
            let mut database = home.database();
            let mut collector = database.collector();
            for path in order {
                match path {
                    MAIN => home.write(MAIN, text_of(&starting())),
                    SUBAGENT => home.write(SUBAGENT, resuming(call)),
                    _ => write_worker(&home, &IN_RUN.replace(AGENT, OTHER_AGENT)),
                }
                database.look(&mut collector, Scope::Everything);
            }

            assert_eq!(database.link(), expected, "{order:?}");
            assert_eq!(database.facts(), home.facts_when_imported_at_once());
        }
    }
}

#[test]
fn a_call_named_by_the_metadata_counts_before_that_of_the_run() {
    for is_subagent_first in [false, true] {
        let home = Home::new();
        let mut database = home.database();
        let write_subagent = || {
            home.write(IN_RUN, working());
            home.write(IN_RUN_METADATA, nested_agent_metadata());
        };
        if is_subagent_first {
            write_subagent();
            database.import();
        }
        home.write(MAIN, text_of(&starting()));
        database.import();
        write_subagent();

        database.import();

        assert_eq!(database.link(), linked_to(OTHER_AGENT, "toolu_nested"));
    }
}

#[test]
fn a_run_of_another_session_links_nothing() {
    let home = Home::with(&MAIN.replace("0001.jsonl", "0002.jsonl"), &starting());
    write_worker(&home, IN_RUN);
    let mut database = home.database();

    database.import();

    assert_eq!(database.link(), None);
}

#[test]
fn a_run_links_nothing_while_the_metadata_cannot_be_read() {
    let home = Home::with(MAIN, &starting());
    home.write(IN_RUN, working());
    home.write(IN_RUN_METADATA, nested_agent_metadata());
    let mut database = home.database();
    let unreadable = Unreadable::make(&home.path(IN_RUN_METADATA));
    database.import();
    assert_eq!(database.link(), None);

    drop(unreadable);
    database.import();

    assert_eq!(database.link(), linked_to(OTHER_AGENT, "toolu_nested"));
}

#[test]
fn a_run_links_nothing_until_the_metadata_is_there_and_complete() {
    for (metadata, expected) in [
        (nested_agent_metadata(), linked_to(OTHER_AGENT, "toolu_nested")),
        (workflow_metadata(), linked_to("", WORKFLOW_CALL)),
    ] {
        for is_main_first in [false, true] {
            for is_restarted in [false, true] {
                let home = Home::with(IN_RUN, &[]);
                let mut database = home.database();
                let mut collector = database.collector();
                let mut look = |database: &mut Database| {
                    if is_restarted {
                        collector = database.collector();
                    }
                    database.look(&mut collector, Scope::Everything);
                };
                if is_main_first {
                    home.write(MAIN, text_of(&starting()));
                }
                look(&mut database);
                home.write(IN_RUN, working());
                look(&mut database);
                home.write(IN_RUN_METADATA, &metadata[..90]);
                look(&mut database);
                home.write(MAIN, text_of(&starting()));
                look(&mut database);
                assert_eq!(database.link(), None);

                home.write(IN_RUN_METADATA, &metadata);
                look(&mut database);

                assert_eq!(database.link(), expected);
                assert_eq!(database.facts(), home.facts_when_imported_at_once());
            }
        }
    }
}

#[test]
fn a_subagent_without_readable_metadata_stays_without_a_call() {
    let home = Home::with(MAIN, &starting());
    home.write(IN_RUN, working());
    home.write(&IN_RUN.replace(AGENT, OTHER_AGENT), working());
    home.write(&IN_RUN_METADATA.replace(AGENT, OTHER_AGENT), &workflow_metadata()[..90]);
    let mut database = home.database();

    database.import();

    assert_eq!(database.link(), None);
}
