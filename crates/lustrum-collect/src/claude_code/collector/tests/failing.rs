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
