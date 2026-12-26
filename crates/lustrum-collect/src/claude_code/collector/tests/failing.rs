use super::*;

const FOLDER: &str = "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001/subagents";

#[test]
fn a_failure_is_known_until_it_has_passed() {
    for (unreadable, item) in [
        (MAIN, MAIN),
        (SUBAGENT, SUBAGENT),
        (SUBAGENT_METADATA, SUBAGENT),
        (FOLDER, FOLDER),
    ] {
        let home = Home::with(MAIN, &conversation());
        home.write(SUBAGENT, text_of(&[Subagent.reply(3, "msg_sub", &text())]));
        home.write(SUBAGENT_METADATA, agent_metadata());
        let elsewhere = [home.path("projects/C--dev-hedge")];
        let mut database = home.database();
        let mut collector = database.collector();
        let mut failing_after = |scope| {
            database.look(&mut collector, scope);
            collector.failures()
        };

        for _ in 0..2 {
            let held = Unreadable::make(&home.path(unreadable));
            for scope in [Scope::Everything, Scope::Only(&elsewhere), Scope::Everything] {
                let failures = failing_after(scope);
                assert_eq!(failures.len(), 1, "{unreadable}");
                assert_eq!(failures[0].path, unreadable);
                assert_eq!(failures[0].item(), item);
            }
            drop(held);
            assert_eq!(failing_after(Scope::Everything), [], "{unreadable}");
            // Changed, because a file that was read before is only opened again for something new.
            if home.path(unreadable).is_file() {
                home.append(unreadable, "\n");
            }
        }
    }
}

#[test]
fn a_look_for_recent_changes_ends_only_the_failures_that_it_would_have_met() {
    let since = Scope::ChangedSince(milliseconds(hours_before_now(1)));
    for (folder, is_met) in [("projects/C--dev-orchard", true), (FOLDER, false)] {
        let home = Home::with(MAIN, &conversation());
        home.write(SUBAGENT, text_of(&[Subagent.reply(3, "msg_sub", &text())]));
        for path in [MAIN, SUBAGENT] {
            home.touch(path, 5);
        }
        let mut database = home.database();
        let mut collector = database.collector();
        let held = Unreadable::make(&home.path(folder));
        database.look(&mut collector, Scope::Everything);
        assert_eq!(collector.failures().len(), 1, "{folder}");
        drop(held);

        database.look(&mut collector, since);
        assert_eq!(collector.failures().is_empty(), is_met, "{folder}");
        database.look(&mut collector, Scope::Everything);
        assert_eq!(collector.failures(), []);
    }
}

#[test]
fn only_what_still_cannot_be_read_stays_a_failure() {
    let home = Home::with(MAIN, &conversation());
    let other = MAIN.replace("0001.jsonl", "0002.jsonl");
    home.write(&other, text_of(&[Main.reply(1, "msg_other", &text())]));
    let mut database = home.database();
    let mut collector = database.collector();
    let one = Unreadable::make(&home.path(MAIN));
    let _other = Unreadable::make(&home.path(&other));
    database.look(&mut collector, Scope::Everything);
    assert_eq!(collector.failures().len(), 2);

    drop(one);
    database.look(&mut collector, Scope::Everything);

    let failures = collector.failures();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].path, other);
}
