use super::*;

/// Sessions with subagents, some of them in a workflow run.
fn busy_home() -> Home {
    let home = Home::new();
    for number in 1..=6 {
        let own = |text: String| {
            let text = text.replace("msg_", &format!("msg_{number}_"));
            text.replace("toolu_", &format!("toolu_{number}_"))
        };
        let in_session = |path: &str| path.replace("000000000001", &format!("{number:012}"));
        let mut lines = conversation();
        lines.push(Main.reply(20, "msg_20", &tool_use("toolu_20", "Workflow", "{}")));
        lines.push(Main.spawn_result(21, "p2", "toolu_20", &workflow(RUN)));
        home.write(&in_session(MAIN), own(text_of(&lines)));
        home.write(
            &in_session(IN_RUN),
            own(text_of(&[Subagent.reply(3, "msg_run", &text())])),
        );
        home.write(&in_session(IN_RUN_METADATA), workflow_metadata());
        home.write(
            &in_session(SUBAGENT),
            own(text_of(&[Subagent.reply(3, "msg_sub", &text())])),
        );
        home.write(&in_session(SUBAGENT_METADATA), own(agent_metadata()));
    }
    home
}

#[test]
fn the_newest_files_are_read_first() {
    let home = busy_home();
    for (hours_ago, number) in (0..).zip([4, 2, 6, 1, 3, 5]) {
        home.touch(&MAIN.replace("0001.jsonl", &format!("{number:04}.jsonl")), hours_ago);
    }

    let plan = home.database().collector().plan(Scope::Everything);

    let sessions = plan.tasks.iter().filter(|task| !task.path.contains("subagents"));
    let sessions: Vec<_> = sessions.map(|task| &task.transcript.thread.session[35..]).collect();
    assert_eq!(sessions, ["4", "2", "6", "1", "3", "5"]);
    assert!(plan.tasks.is_sorted_by_key(|task| Reverse(task.modified_at)));
}

#[test]
fn importing_twice_changes_nothing() {
    let home = busy_home();
    let mut database = home.database();
    let look = database.import();
    assert_eq!((look.read.len(), look.failures.len()), (18, 0));
    let before = (database.contents(), database.items());

    assert!(database.collector().plan(Scope::Everything).tasks.is_empty());
    assert!(database.import().is_empty());
    assert_eq!((database.contents(), database.items()), before);
}

#[test]
fn how_much_is_left_goes_down_to_nothing_as_it_is_stored() {
    let home = busy_home();
    home.write(MAIN, text_of(&conversation()).repeat(400));
    home.touch(MAIN, 5);
    let mut database = home.database();
    let mut collector = database.collector();
    let progress = collector.progress().clone();
    let plan = collector.plan(Scope::Everything);
    let sizes = plan.tasks.iter();
    let sizes = sizes.map(|task| (task.path.clone(), fs::metadata(home.path(&task.path)).unwrap().len()));
    let sizes: BTreeMap<_, _> = sizes.collect();
    assert_eq!(progress.remaining(), None);

    let mut left = Remaining {
        files: sizes.len() as u64,
        bytes: sizes.values().sum(),
    };
    let result = collector.collect(Scope::Everything, |collected| {
        assert_eq!(progress.remaining(), Some(left));
        let Collected::Read(items) = &collected else {
            panic!("nothing has gone");
        };
        for item in items {
            left.files -= 1;
            left.bytes -= sizes[&item.batch.item];
        }
        database.store(&collected)
    });

    assert_eq!(result.unwrap(), []);
    assert_eq!((left, progress.remaining()), (Remaining::default(), None));

    let more = text_of(&[Main.reply(30, "msg_more", &text())]);
    home.append(MAIN, &more);
    assert_eq!(collector.plan(Scope::Everything).tasks[0].bytes, more.len() as u64);
    collector.read_again(..);
    let size = fs::metadata(home.path(MAIN)).unwrap().len();
    assert_eq!(collector.plan(Scope::Everything).tasks[0].bytes, size);
}

/// Imports with a stop after that many commits. The next one can't be stored.
fn stop_after(database: &mut Database, commits: usize) -> bool {
    let mut stored = 0;
    let result = database.collector().collect(Scope::Everything, |collected| {
        let Collected::Read(items) = collected else {
            panic!("nothing has gone");
        };
        for item in items {
            if stored == commits {
                return Err(WriteError::UnknownSource);
            }
            database.store(&Collected::Read(vec![item]))?;
            stored += 1;
        }
        Ok(())
    });
    result.is_err()
}

#[test]
fn an_import_stopped_after_any_commit_carries_on() {
    let home = busy_home();
    let expected = home.facts_when_imported_at_once();
    let mut commits = 0;
    loop {
        let mut database = home.database_named(&format!("stopped-{commits}.db"));
        let was_stopped = stop_after(&mut database, commits);

        let look = database.import();

        assert_eq!(look.read.len(), 18 - commits);
        assert_eq!(database.facts(), expected);
        if !was_stopped {
            break;
        }
        commits += 1;
    }
    assert_eq!(commits, 18);
}

#[test]
fn the_same_collector_carries_on_after_a_commit_that_failed() {
    let home = busy_home();
    let mut database = home.database();
    let mut collector = database.collector();
    let mut attempts = 0;
    loop {
        let mut may_store = true;
        let result = collector.collect(Scope::Everything, |collected| {
            if !std::mem::take(&mut may_store) {
                return Err(WriteError::UnknownSource);
            }
            database.store(&collected)
        });
        attempts += 1;
        if result.is_ok() {
            break;
        }
        assert!(attempts < 20);
    }

    assert!(database.import().is_empty());
    assert_eq!(database.facts(), home.facts_when_imported_at_once());
}

#[test]
fn a_file_that_cannot_be_read_stops_no_other_and_is_tried_again() {
    let home = busy_home();
    let mut database = home.database();
    let mut collector = database.collector();
    let unreadable = Unreadable::make(&home.path(MAIN));

    for expected in [17, 0] {
        let look = database.look(&mut collector, Scope::Everything);
        assert_eq!(look.read.len(), expected);
        assert_eq!(look.gone, [""; 0]);
        assert_eq!(look.failures.len(), 1);
        assert_eq!(look.failures[0].path, MAIN);
    }

    drop(unreadable);
    let look = database.look(&mut collector, Scope::Everything);
    assert_eq!((look.names(), look.failures.as_slice()), (vec![MAIN], [].as_slice()));
    assert_eq!(database.facts(), home.facts_when_imported_at_once());
}

#[test]
fn a_source_that_goes_away_while_it_is_read_is_unreachable() {
    let home = busy_home();
    let mut collector = home.database().collector();
    let plan = collector.plan(Scope::Everything);
    fs::rename(home.root(), home.folder.path().join("unplugged")).unwrap();

    let mut failures = Vec::new();
    let result = collector.read_all(&plan.tasks, &mut failures, &mut |_| Ok::<_, Infallible>(()));

    assert!(matches!(result, Err(CollectError::Unreachable(_))));
    assert_eq!(failures, []);
}

#[test]
fn what_was_skipped_is_reported_with_its_item() {
    let mut lines = conversation();
    lines.insert(3, r#"{"type":"fruit-basket"}"#.to_owned());
    lines.insert(1, "not a record".to_owned());
    let home = Home::with(MAIN, &lines);
    let modified = fs::metadata(home.path(MAIN)).unwrap().modified().unwrap();

    let look = home.database().import();

    let item = look.only();
    assert_eq!(item.batch.item, MAIN);
    assert_eq!(item.modified_at, milliseconds(modified));
    assert_eq!(item.report.malformed_lines.len(), 1);
    assert_eq!(item.report.malformed_lines[0].position, lines[0].len() as u64 + 1);
    assert_eq!(item.report.unknown_types.len(), 1);
    assert_eq!(item.batch.messages.len(), 7);
}

#[test]
fn projects_and_worktrees_are_resolved() {
    let home = Home::new();
    let project = home.folder.path().canonicalize().unwrap().join("orchard");
    fs::create_dir_all(&project).unwrap();
    let directory = project.to_str().unwrap().replace('\\', r"\\");
    let directory = directory.strip_prefix(r"\\\\?\\").unwrap_or(&directory);
    home.write(MAIN, text_of(&conversation()).replace(r"C:\\dev\\orchard", directory));
    let mut database = home.database();

    database.import();

    let name = database.text("SELECT display_name FROM session JOIN project ON project.id = project_id");
    assert_eq!(name.as_deref(), Some("orchard"));
}
