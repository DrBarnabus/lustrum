use super::*;

/// Checks that carrying on from what is stored gives the same as starting over.
#[track_caller]
fn assert_same_as_at_once(home: &Home, database: &Database) {
    assert_eq!(database.facts(), home.facts_when_imported_at_once());
}

#[test]
fn only_what_was_added_is_read() {
    let lines = conversation();
    let home = Home::with(MAIN, &lines[..6]);
    let mut database = home.database();
    let mut collector = database.collector();
    database.look(&mut collector, Scope::Everything);

    home.append(MAIN, text_of(&lines[6..9]));
    let by_the_same = database.look(&mut collector, Scope::Everything);
    home.append(MAIN, text_of(&lines[9..]));
    let after_a_restart = database.import();

    assert_eq!(by_the_same.messages(), ["msg_7", "msg_11"]);
    assert_eq!(after_a_restart.messages(), [""; 0]);
    assert_eq!(after_a_restart.only().batch.tool_results.len(), 1);
    assert_eq!(database.reading(MAIN), 1);
    assert_same_as_at_once(&home, &database);
}

#[test]
fn a_prompt_after_a_final_reply_is_told_whether_or_not_they_are_read_together() {
    let final_reply = |second| {
        let reply = Main.reply(second, &format!("msg_{second}"), &text());
        reply.but(r#""stop_reason":"tool_use""#, r#""stop_reason":"end_turn""#)
    };
    let home = Home::with(MAIN, &[Main.prompt(1, "p1"), final_reply(2)]);
    let mut database = home.database();
    let mut collector = database.collector();
    let mut ends_with = |lines: &[String]| {
        home.append(MAIN, text_of(lines));
        let look = database.look(&mut collector, Scope::Everything);
        let item = look.only();
        (item.finished.as_ref().map(|end| end.at), item.prompted_at)
    };
    let time = |second| Some(at(second).parse::<jiff::Timestamp>().unwrap().as_millisecond());

    assert_eq!(ends_with(&[]), (time(2), time(1)));
    assert_eq!(ends_with(&[Main.prompt(3, "p2")]), (None, time(3)));
    assert_eq!(ends_with(&[final_reply(4)]), (time(4), None));
    assert_eq!(
        ends_with(&[Main.prompt(5, "p3"), final_reply(6), Main.prompt(7, "p4")]),
        (time(6), time(7))
    );
}

#[test]
fn a_file_shorter_than_what_is_compared_can_grow() {
    let lines = conversation();
    assert!(lines[0].len() < 4096);
    let home = Home::with(MAIN, &lines[..1]);
    let mut database = home.database();
    database.import();

    home.append(MAIN, text_of(&lines[1..]));
    database.import();

    assert_eq!(database.reading(MAIN), 1);
    assert_same_as_at_once(&home, &database);
}

#[test]
fn an_empty_file_is_known_and_can_grow() {
    let home = Home::with(MAIN, &[]);
    let mut database = home.database();
    assert_eq!(database.import().names(), [MAIN]);
    assert!(database.import().is_empty());

    home.append(MAIN, text_of(&conversation()));
    database.import();

    assert_eq!(database.reading(MAIN), 1);
    assert_same_as_at_once(&home, &database);
}

#[test]
fn an_incomplete_last_line_is_left_until_it_is_complete() {
    let lines = conversation();
    let whole = text_of(&lines);
    let last_line = whole.trim_end().rfind('\n').unwrap() + 1;
    let home = Home::new();
    home.write(MAIN, &whole[..last_line + 10]);
    let mut database = home.database();
    let mut collector = database.collector();
    let first = database.look(&mut collector, Scope::Everything);
    assert_eq!(first.only().report, Report::default());
    let before = database.contents();

    home.append(MAIN, &whole[last_line + 10..whole.len() - 1]);
    assert!(database.look(&mut collector, Scope::Everything).is_empty());
    assert!(database.import().is_empty());
    assert_eq!(database.contents(), before);

    home.append(MAIN, "\n");
    let last = database.look(&mut collector, Scope::Everything);
    assert_eq!(last.only().batch.recorded_totals.len(), 1);
    assert_same_as_at_once(&home, &database);
}

#[test]
fn a_shorter_or_different_file_starts_a_new_reading() {
    let lines = conversation();
    let whole = text_of(&lines);
    let other_start = whole.replacen("p1", "p9", 1);
    // The same start and the same length up to a point, so only the end of what was read shows it.
    let without_a_message = text_of(&[&lines[..5], &lines[6..], &[Main.prompt(20, "p3")], &lines[..8]].concat());
    assert_eq!(without_a_message[..4096], whole[..4096]);
    assert!(without_a_message.len() > whole.len());

    for replacement in [
        whole[..whole.len() / 2].to_owned(),
        String::new(),
        other_start.clone(),
        format!("{other_start}{}\n", Main.prompt(20, "p3")),
        without_a_message,
    ] {
        let home = Home::with(MAIN, &lines);
        let mut database = home.database();
        database.import();

        home.write(MAIN, &replacement);
        home.touch(MAIN, 1);
        let look = database.import();

        let batch = &look.only().batch;
        assert_eq!(batch.reading, 2);
        let mut at_once = home.database_named("at-once.db");
        let whole = at_once.import();
        assert_eq!(batch.messages, whole.only().batch.messages);
        assert_eq!(batch.sessions, whole.only().batch.sessions);
        assert!(database.import().is_empty());
    }
}

#[test]
fn a_new_modified_time_alone_stores_nothing() {
    let home = Home::with(MAIN, &conversation());
    let mut database = home.database();
    let mut collector = database.collector();
    database.look(&mut collector, Scope::Everything);
    let before = database.contents();

    home.touch(MAIN, 3);

    assert!(database.look(&mut collector, Scope::Everything).is_empty());
    assert!(collector.plan(Scope::Everything).tasks.is_empty());
    assert!(database.import().is_empty());
    assert_eq!(database.contents(), before);
}

#[test]
fn a_file_that_has_gone_is_expired_until_it_comes_back() {
    let lines = conversation();
    let home = Home::with(MAIN, &lines[..8]);
    home.write(SUBAGENT, text_of(&[Subagent.reply(3, "msg_sub", &text())]));
    let mut database = home.database();
    let mut collector = database.collector();
    database.look(&mut collector, Scope::Everything);
    let facts = database.facts();

    home.remove(MAIN);
    let look = database.look(&mut collector, Scope::Everything);
    assert_eq!(look.gone, [MAIN]);
    assert!(database.item(MAIN).expired);
    assert_ne!(database.facts(), facts);
    assert!(database.look(&mut collector, Scope::Everything).is_empty());
    assert!(database.import().is_empty());

    home.write(MAIN, text_of(&lines[..8]));
    let look = database.look(&mut collector, Scope::Everything);
    assert_eq!(look.messages(), [""; 0]);
    assert_eq!(database.facts(), facts);
    assert!(database.look(&mut collector, Scope::Everything).is_empty());

    home.remove(MAIN);
    database.import();
    home.write(MAIN, text_of(&lines));
    assert_eq!(database.import().messages(), ["msg_11"]);
    assert_eq!(database.reading(MAIN), 1);
    assert_same_as_at_once(&home, &database);
}

#[test]
fn everything_in_a_deleted_folder_has_gone() {
    for folder in [
        "projects/C--dev-orchard",
        "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001",
        "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001/subagents/workflows",
    ] {
        let home = Home::with(IN_RUN, &[Subagent.reply(3, "msg_1", &text())]);
        let mut database = home.database();
        database.import();

        home.remove(folder);

        assert_eq!(database.import().gone, [IN_RUN], "{folder}");
    }
}

#[test]
fn nothing_has_gone_from_a_folder_that_cannot_be_listed() {
    let home = Home::with(MAIN, &conversation());
    home.write(SUBAGENT, text_of(&[Subagent.reply(3, "msg_sub", &text())]));
    let mut database = home.database();
    database.import();
    let before = database.contents();

    let project = home.path("projects/C--dev-orchard");
    let aside = home.path("elsewhere");
    fs::rename(&project, &aside).unwrap();
    fs::write(&project, "").unwrap();
    assert_eq!(database.import().gone, [""; 0]);
    fs::remove_file(&project).unwrap();
    fs::rename(&aside, &project).unwrap();

    fs::rename(home.path("projects"), &aside).unwrap();
    assert!(database.import().is_empty());
    fs::rename(&aside, home.path("projects")).unwrap();

    fs::rename(home.root(), home.folder.path().join("unplugged")).unwrap();
    for scope in [
        Scope::Everything,
        Scope::ChangedSince(0),
        Scope::Only(&[home.path(MAIN), home.root()]),
    ] {
        let result = database
            .collector()
            .collect(scope, |collected| -> Result<(), Infallible> { panic!("{collected:?}") });
        assert!(matches!(result, Err(CollectError::Unreachable(_))));
    }
    assert_eq!(database.contents(), before);
}

#[test]
fn metadata_that_appears_or_changes_later_describes_the_subagent_again() {
    let agent_type = "SELECT max(subagent_type) FROM thread";
    let home = Home::with(SUBAGENT, &[Subagent.reply(3, "msg_1", &text())]);
    let mut database = home.database();
    let mut collector = database.collector();
    database.look(&mut collector, Scope::Everything);
    assert_eq!(database.text(agent_type), None);

    home.write(SUBAGENT_METADATA, &agent_metadata()[..90]);
    let look = database.look(&mut collector, Scope::Everything);
    assert_eq!(
        look.only().report.malformed_metadata,
        Some(crate::claude_code::RecordError::CutOff)
    );
    assert!(database.look(&mut collector, Scope::Everything).is_empty());

    home.write(SUBAGENT_METADATA, agent_metadata());
    let look = database.look(&mut collector, Scope::Everything);
    assert_eq!(look.messages(), [""; 0]);
    assert_eq!(database.text(agent_type).as_deref(), Some("general-purpose"));
    assert!(database.look(&mut collector, Scope::Everything).is_empty());

    home.remove(SUBAGENT_METADATA);
    assert!(database.look(&mut collector, Scope::Everything).is_empty());
    assert!(database.import().is_empty());
}

#[test]
fn metadata_that_cannot_be_read_keeps_nothing_else_from_being_read() {
    let home = Home::with(SUBAGENT, &[Subagent.reply(3, "msg_1", &text())]);
    home.write(SUBAGENT_METADATA, agent_metadata());
    let mut database = home.database();
    let mut collector = database.collector();
    let unreadable = Unreadable::make(&home.path(SUBAGENT_METADATA));

    let look = database.look(&mut collector, Scope::Everything);
    assert_eq!(look.messages(), ["msg_1"]);
    assert_eq!(look.failures.len(), 1);
    assert_eq!(look.failures[0].path, SUBAGENT_METADATA);
    let look = database.look(&mut collector, Scope::Everything);
    assert!(look.read.is_empty());
    assert_eq!(look.failures.len(), 1);

    drop(unreadable);
    let look = database.look(&mut collector, Scope::Everything);
    assert_eq!(look.failures, []);
    assert_eq!(look.only().batch.threads.len(), 1);
    assert_same_as_at_once(&home, &database);
}

#[test]
fn reading_again_with_the_same_parser_changes_nothing() {
    let home = Home::with(MAIN, &conversation());
    home.write(SUBAGENT, text_of(&[Subagent.reply(3, "msg_sub", &text())]));
    home.write(SUBAGENT_METADATA, agent_metadata());
    let mut database = home.database();
    database.import();
    let before = database.contents();
    let mut collector = database.collector();

    collector.read_again(..);
    let look = database.look(&mut collector, Scope::Everything);

    assert_eq!(look.names(), [MAIN, SUBAGENT]);
    assert_eq!(look.messages().len(), 8);
    assert_eq!(database.contents(), before);
    assert!(database.look(&mut collector, Scope::Everything).is_empty());
}

#[test]
fn only_files_with_events_in_the_range_are_read_again() {
    let time = |second: u32| at(second).parse::<jiff::Timestamp>().unwrap().as_millisecond();
    let home = Home::with(MAIN, &conversation());
    let other = MAIN.replace("0001.jsonl", "0002.jsonl");
    home.write(&other, text_of(&[Main.reply(100, "msg_100", &text())]));
    let mut database = home.database();
    database.import();

    for (first, last, expected) in [
        (time(12), time(99), vec![MAIN]),
        (time(13), time(99), vec![]),
        (time(13), time(100), vec![&other]),
        (time(0), time(1), vec![MAIN]),
        (time(5), time(6), vec![MAIN]),
        (time(5), time(100), vec![MAIN, &other]),
    ] {
        let mut collector = database.collector();
        collector.read_again(first..=last);
        assert_eq!(database.look(&mut collector, Scope::Everything).names(), expected);
    }

    let after = |second| (Bound::Excluded(time(second)), Bound::Unbounded);
    let before = |second| (Bound::Unbounded, Bound::Excluded(time(second)));
    for (range, expected) in [
        (after(11), vec![MAIN, &other]),
        (after(12), vec![&other]),
        (after(100), vec![]),
        (before(1), vec![]),
        (before(100), vec![MAIN]),
        (before(101), vec![MAIN, &other]),
    ] {
        let mut collector = database.collector();
        collector.read_again(range);
        assert_eq!(
            database.look(&mut collector, Scope::Everything).names(),
            expected,
            "{range:?}"
        );
    }
}

/// Makes it look as if an older parser had read it.
fn by_an_older_parser(item: &mut Item) {
    let mut checkpoint = Checkpoint::decode(&item.batch.checkpoint).unwrap();
    checkpoint.parser_version = PARSER_VERSION - 1;
    item.batch.checkpoint = checkpoint.encode();
    item.batch.parser_version = PARSER_VERSION - 1;
}

#[test]
fn a_newer_parser_starts_a_new_reading_by_itself() {
    let lines = conversation();
    let home = Home::with(MAIN, &lines[..8]);
    let mut database = home.database();
    let mut collector = database.collector();
    let collected = collector.collect(Scope::Everything, |collected| {
        let Collected::Read(mut items) = collected else {
            panic!("nothing has gone");
        };
        items.iter_mut().for_each(by_an_older_parser);
        for message in &mut items[0].batch.messages {
            message.stop_reason = Some("misread".to_owned());
        }
        database.store(&Collected::Read(items))
    });
    assert_eq!(collected.unwrap(), []);

    let look = database.import();

    assert_eq!(look.only().batch.reading, 2);
    assert_eq!(look.messages().len(), 6);
    assert!(database.import().is_empty());
    assert_eq!(
        database
            .text("SELECT group_concat(DISTINCT stop_reason) FROM message")
            .as_deref(),
        Some("tool_use")
    );

    home.append(MAIN, text_of(&lines[8..]));
    assert_eq!(database.import().only().batch.reading, 2);
}

#[test]
fn what_an_older_parser_added_is_read_again_by_a_newer_one() {
    let lines = conversation();
    let home = Home::with(MAIN, &lines[..8]);
    let mut database = home.database();
    let mut newer = database.import().read.remove(0);
    let mut checkpoint = Checkpoint::decode(&newer.batch.checkpoint).unwrap();
    checkpoint.parser_version = PARSER_VERSION + 1;
    newer.batch.checkpoint = checkpoint.encode();
    newer.batch.parser_version = PARSER_VERSION + 1;
    database.store.apply(&newer.batch).unwrap();
    assert!(database.import().is_empty());

    home.append(MAIN, text_of(&lines[8..]));
    let look = database.import();

    assert_eq!(look.only().batch.reading, 1);
    let item = database.item(MAIN);
    assert_eq!(item.parser_version, PARSER_VERSION + 1);
    let checkpoint = Checkpoint::decode(&item.checkpoint).unwrap();
    assert_eq!(checkpoint.parser_version, PARSER_VERSION);
}

#[test]
fn what_is_skipped_is_counted_once_and_until_the_file_or_the_parser_is_another() {
    let mut lines = conversation();
    lines.insert(3, r#"{"type":"fruit-basket"}"#.to_owned());
    lines.insert(1, "not a record".to_owned());
    let home = Home::with(MAIN, &lines);
    let mut database = home.database();
    let mut collector = database.collector();
    let counted = |database: &Database| {
        let skipped = database.store.skipped_in("home", MAIN).unwrap();
        skipped.iter().map(|skipped| skipped.times).collect::<Vec<_>>()
    };

    database.look(&mut collector, Scope::Everything);
    assert_eq!(counted(&database), [1, 1]);
    home.append(MAIN, "not a record either\n{\"type\":\"fruit-basket\"}\n");
    let batch = database.look(&mut collector, Scope::Everything).read.remove(0).batch;
    assert_eq!(counted(&database), [2, 2]);

    let before = database.contents();
    collector.read_again(..);
    assert_eq!(database.look(&mut collector, Scope::Everything).read.len(), 1);
    assert_eq!(database.contents(), before);

    // As if an older parser hadn't known the ordinary records either.
    let mut checkpoint = Checkpoint::decode(&batch.checkpoint).unwrap();
    checkpoint.parser_version = PARSER_VERSION - 1;
    let mut older = Batch {
        checkpoint: checkpoint.encode(),
        parser_version: PARSER_VERSION - 1,
        ..batch
    };
    older.skipped[0].reason = SkipReason::UnknownType {
        of: "record".to_owned(),
        name: Some("assistant".to_owned()),
    };
    database.store.apply(&older).unwrap();
    assert_eq!(counted(&database).len(), 3);
    database.import();
    assert_eq!(counted(&database), [2, 2]);

    home.write(MAIN, text_of(&conversation()));
    database.import();
    assert!(counted(&database).is_empty());
}

#[test]
fn a_checkpoint_that_cannot_be_read_starts_a_new_reading() {
    let home = Home::with(MAIN, &conversation());
    let mut database = home.database();
    let batch = database.import().read.remove(0).batch;
    let other_version = String::from_utf8(batch.checkpoint.clone()).unwrap();
    let other_version = other_version.replacen(r#""version":1"#, r#""version":2"#, 1);

    for (checkpoint, reading) in [(Vec::new(), 2), (b"{}".to_vec(), 3), (other_version.into_bytes(), 4)] {
        let mut batch = batch.clone();
        batch.checkpoint = checkpoint;
        batch.reading = reading - 1;
        database.store.apply(&batch).unwrap();
        assert_eq!(database.import().only().batch.reading, reading);
        assert!(database.import().is_empty());
    }
}

#[test]
#[cfg(windows)]
fn an_append_that_the_folder_does_not_list_yet_is_read() {
    let lines = conversation();
    let home = Home::with(MAIN, &lines[..1]);
    let mut database = home.database();
    let mut collector = database.collector();
    database.look(&mut collector, Scope::Everything);
    let listed = || Disk::new(home.root()).list("projects/C--dev-orchard").unwrap();
    let mut held_open = OpenOptions::new().append(true).open(home.path(MAIN)).unwrap();

    let since = Scope::ChangedSince(milliseconds(hours_before_now(1)));
    for (line, scope) in lines[1..3].iter().zip([Scope::Everything, since]) {
        let before = listed();
        held_open.write_all(format!("{line}\n").as_bytes()).unwrap();
        assert_eq!(listed(), before);
        assert_eq!(database.look(&mut collector, scope).messages().len(), 1);
    }
}

#[test]
#[cfg(windows)]
fn files_are_only_checked_directly_where_the_folder_may_be_out_of_date() {
    let lines = conversation();
    let home = Home::with(MAIN, &lines[..1]);
    let mut database = home.database();
    let mut collector = database.collector();
    database.look(&mut collector, Scope::Everything);
    let mut held_open = OpenOptions::new().append(true).open(home.path(MAIN)).unwrap();
    held_open.write_all(format!("{}\n", lines[1]).as_bytes()).unwrap();

    collector.lists_open_files_exactly = true;
    assert!(collector.plan(Scope::Everything).tasks.is_empty());

    collector.lists_open_files_exactly = false;
    assert_eq!(collector.plan(Scope::Everything).tasks.len(), 1);
}

#[test]
fn an_item_is_as_recent_as_its_transcript_or_its_metadata() {
    for (transcript, metadata) in [(5, 3), (3, 5)] {
        let home = Home::with(SUBAGENT, &[Subagent.reply(3, "msg_1", &text())]);
        home.write(SUBAGENT_METADATA, agent_metadata());
        home.touch(SUBAGENT, transcript);
        home.touch(SUBAGENT_METADATA, metadata);

        let look = home.database().import();

        let age = milliseconds(SystemTime::now()) - look.only().modified_at;
        assert_eq!(age / (60 * 60 * 1000), 3);
    }
}

#[test]
fn a_source_that_comes_back_may_be_somewhere_else() {
    let home = Home::with(MAIN, &conversation());
    let mut database = home.database();
    let mut collector = database.collector();
    database.look(&mut collector, Scope::Everything);
    assert!(collector.resolver.is_some());

    let away = home.folder.path().join("unplugged");
    fs::rename(home.root(), &away).unwrap();
    let result = collector.collect(Scope::Everything, |_| Ok::<_, Infallible>(()));
    assert!(matches!(result, Err(CollectError::Unreachable(_))));
    assert!(collector.resolver.is_none());

    fs::rename(&away, home.root()).unwrap();
    assert!(database.look(&mut collector, Scope::Everything).is_empty());
    assert!(collector.resolver.is_some());
}
