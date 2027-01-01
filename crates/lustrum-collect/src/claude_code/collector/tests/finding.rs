use lustrum_model::{ThreadId, ThreadKey};

use super::*;
use crate::claude_code::parser::Content;

const SESSION_FOLDER: &str = "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001";

#[test]
fn the_path_of_a_transcript_names_its_session_thread_and_run() {
    let transcript = |thread, run: Option<&str>| {
        Some(Transcript {
            thread: ThreadKey {
                session: SESSION.to_owned(),
                thread,
            },
            content: Content::Thread,
            run: run.map(str::to_owned),
        })
    };
    let subagent = |id: &str| ThreadId::Subagent(id.to_owned());

    assert_eq!(Transcript::at(MAIN), transcript(ThreadId::Main, None));
    assert_eq!(Transcript::at(SUBAGENT), transcript(subagent(AGENT), None));
    assert_eq!(Transcript::at(IN_RUN), transcript(subagent(AGENT), Some(RUN)));
    assert_eq!(
        Transcript::at(&format!("{SESSION_FOLDER}/subagents/deeper/still/agent-{MEMBER}.jsonl")),
        transcript(subagent(MEMBER), None)
    );
    let of_requests = Transcript::at(CLIENT_REQUESTS).unwrap();
    assert_eq!(of_requests.content, Content::ClientRequests);
    assert_eq!(
        Some(of_requests.thread),
        transcript(ThreadId::Main, None).map(|main| main.thread)
    );
    for other in [
        format!("{SESSION_FOLDER}/subagents/workflows/{RUN}/journal.jsonl"),
        format!("{SESSION_FOLDER}/subagents/agent-{AGENT}.meta.json"),
        format!("{SESSION_FOLDER}/subagents/agent-.jsonl"),
        format!("{SESSION_FOLDER}/tool-results/agent-{AGENT}.jsonl"),
        format!("projects/C--dev-orchard/agent-{AGENT}.jsonl"),
        format!("{SESSION_FOLDER}/subagents/calls.jsonl.record"),
        format!("{SESSION_FOLDER}/subagents/model-calls/calls.jsonl"),
        format!("{SESSION_FOLDER}/subagents/deeper/model-calls/calls.jsonl.record"),
        format!("{SESSION_FOLDER}/model-calls/calls.jsonl.record"),
        "projects/C--dev-orchard/.jsonl".to_owned(),
        "projects/5e550000.jsonl".to_owned(),
        "history.jsonl".to_owned(),
    ] {
        assert_eq!(Transcript::at(&other), None, "{other}");
    }
}

#[test]
fn main_threads_and_subagents_at_any_depth_are_found_and_nothing_else() {
    let home = Home::with(MAIN, &conversation());
    let reply = text_of(&[Subagent.reply(3, "msg_1", &text())]);
    let deep = format!("{SESSION_FOLDER}/subagents/deeper/still/agent-{OTHER_AGENT}.jsonl");
    for path in [SUBAGENT, IN_RUN, &deep] {
        home.write(path, &reply);
    }
    for other in [
        "history.jsonl".to_owned(),
        "projects/notes.jsonl".to_owned(),
        format!("{SESSION_FOLDER}/subagents/workflows/{RUN}/journal.jsonl"),
        format!("{SESSION_FOLDER}/tool-results/agent-{AGENT}.jsonl"),
        format!("{SESSION_FOLDER}/workflows/{RUN}.json"),
    ] {
        home.write(&other, &reply);
    }

    home.write(CLIENT_REQUESTS, text_of(&every_request_record()));

    let look = home.database().import();

    let mut expected = [MAIN, SUBAGENT, IN_RUN, CLIENT_REQUESTS, deep.as_str()];
    expected.sort_unstable();
    assert_eq!(look.names(), expected);
}

#[test]
fn a_source_without_projects_is_empty() {
    let home = Home::new();
    fs::remove_dir(home.path("projects")).unwrap();

    assert!(home.database().import().is_empty());
}

#[test]
fn only_the_given_files_and_folders_are_looked_at() {
    let other = MAIN.replace("0001.jsonl", "0002.jsonl");
    let home = Home::with(MAIN, &conversation());
    let reply = text_of(&[Subagent.reply(3, "msg_1", &text())]);
    for path in [SUBAGENT, IN_RUN, &other] {
        home.write(path, &reply);
    }
    home.write(SUBAGENT_METADATA, agent_metadata());
    let subagents = format!("{SESSION_FOLDER}/subagents");
    let workflows = format!("{subagents}/workflows");

    for (paths, expected) in [
        (vec![MAIN], vec![MAIN]),
        (vec![SUBAGENT_METADATA], vec![SUBAGENT]),
        (vec![SUBAGENT, SUBAGENT_METADATA, SUBAGENT], vec![SUBAGENT]),
        (vec![SESSION_FOLDER], vec![SUBAGENT, IN_RUN]),
        (vec![&subagents], vec![SUBAGENT, IN_RUN]),
        (vec![&workflows], vec![IN_RUN]),
        (vec!["projects/C--dev-orchard"], vec![MAIN, SUBAGENT, IN_RUN, &other]),
        (vec!["projects"], vec![MAIN, SUBAGENT, IN_RUN, &other]),
        (vec![""], vec![MAIN, SUBAGENT, IN_RUN, &other]),
        (vec!["history.jsonl", "projects/C--dev-orchard/missing.jsonl"], vec![]),
    ] {
        let paths: Vec<_> = paths.into_iter().map(|path| home.path(path)).collect();
        let plan = home.database().collector().plan(Scope::Only(&paths));
        let mut found: Vec<_> = plan.tasks.iter().map(|task| task.path.as_str()).collect();
        let mut expected = expected;
        found.sort_unstable();
        expected.sort_unstable();
        assert_eq!(found, expected, "{paths:?}");
        assert_eq!(plan.failures, []);
    }
    let elsewhere = home.folder.path().join("projects").join("a").join("b.jsonl");
    assert!(
        home.database()
            .collector()
            .plan(Scope::Only(&[elsewhere]))
            .tasks
            .is_empty()
    );
}

#[test]
fn only_what_was_looked_for_can_have_gone() {
    let other = MAIN.replace("0001.jsonl", "0002.jsonl");
    let home = Home::with(MAIN, &conversation());
    for path in [SUBAGENT, IN_RUN, &other] {
        home.write(path, "");
    }
    let mut database = home.database();
    database.import();
    home.remove("projects/C--dev-orchard");
    let collector = database.collector();
    let gone = |path: &str| collector.plan(Scope::Only(&[home.path(path)])).gone;

    assert_eq!(gone(&other), [other.as_str()]);
    assert_eq!(gone(SESSION_FOLDER), [SUBAGENT, IN_RUN]);
    assert_eq!(gone("projects").len(), 4);
    assert_eq!(collector.plan(Scope::Everything).gone.len(), 4);
}

#[test]
fn looking_for_recent_changes_lists_only_main_threads_and_active_sessions() {
    let quiet = MAIN.replace("0001.jsonl", "0002.jsonl");
    let new = MAIN.replace("0001.jsonl", "0003.jsonl");
    let quiet_subagent = SUBAGENT.replace("0001/", "0002/");
    let home = Home::with(MAIN, &conversation()[..5]);
    home.write(&quiet, text_of(&conversation()));
    home.touch(&quiet, 5);
    let mut database = home.database();
    let mut collector = database.collector();
    database.look(&mut collector, Scope::Everything);
    let since = Scope::ChangedSince(milliseconds(hours_before_now(1)));
    assert!(database.look(&mut collector, since).is_empty());

    for path in [&new, &quiet_subagent, SUBAGENT, IN_RUN] {
        home.write(path, "");
    }
    home.append(MAIN, text_of(&conversation()[5..]));
    let mut expected = [MAIN, new.as_str(), SUBAGENT, IN_RUN];
    expected.sort_unstable();
    assert_eq!(database.look(&mut collector, since).names(), expected);
    assert_eq!(
        database.look(&mut collector, Scope::Everything).names(),
        [quiet_subagent.as_str()]
    );

    home.touch(&quiet_subagent, 5);
    assert!(database.import().is_empty());
    for path in [quiet.as_str(), &quiet_subagent, SUBAGENT] {
        home.remove(path);
    }
    let mut look = database.look(&mut collector, since);
    look.gone.sort_unstable();
    let mut expected = vec![quiet.as_str(), SUBAGENT, quiet_subagent.as_str()];
    expected.sort_unstable();
    assert_eq!(look.gone, expected);
}

#[test]
fn looking_for_recent_changes_finds_a_quiet_main_thread_that_goes_on() {
    let home = Home::with(MAIN, &conversation()[..5]);
    home.touch(MAIN, 5);
    let mut database = home.database();
    let mut collector = database.collector();
    database.look(&mut collector, Scope::Everything);
    let since = Scope::ChangedSince(milliseconds(hours_before_now(1)));

    home.append(MAIN, text_of(&conversation()[5..]));
    home.touch(MAIN, 4);

    assert_eq!(database.look(&mut collector, since).names(), [MAIN]);
}

#[test]
fn a_look_that_lists_only_main_threads_expires_no_client_requests() {
    let home = Home::with(MAIN, &conversation());
    home.write(CLIENT_REQUESTS, text_of(&every_request_record()));
    for path in [MAIN, CLIENT_REQUESTS] {
        home.touch(path, 5);
    }
    let mut database = home.database();
    database.import();
    home.remove(CLIENT_REQUESTS);
    // A new collector knows of no session that changed recently.
    let mut collector = database.collector();

    let since = Scope::ChangedSince(milliseconds(hours_before_now(1)));
    assert!(database.look(&mut collector, since).is_empty());

    assert_eq!(database.look(&mut collector, Scope::Everything).gone, [CLIENT_REQUESTS]);
}

#[test]
fn folders_without_anything_to_read_are_not_searched() {
    for folder in ["tool-results", "workflows"] {
        assert!(
            !transcript::is_unknown(&format!("{SESSION_FOLDER}/{folder}")),
            "{folder}"
        );
    }
    assert!(transcript::is_unknown(&format!("{SESSION_FOLDER}/pears")));
}

#[test]
fn files_that_nobody_reads_are_noticed_unless_they_are_known() {
    let home = Home::with(MAIN, &conversation());
    let known = [
        SUBAGENT_METADATA.to_owned(),
        IN_RUN_METADATA.to_owned(),
        IN_RUN.replace(&format!("agent-{AGENT}"), "journal"),
        CLIENT_REQUESTS.to_owned(),
        "projects/notes.md".to_owned(),
        "projects/C--dev-orchard/notes.md".to_owned(),
        "projects/C--dev-orchard/memory/pears.md".to_owned(),
        format!("{SESSION_FOLDER}/custom-title.json"),
        format!("{SESSION_FOLDER}/precompact.json"),
        format!("{SESSION_FOLDER}/.DS_Store"),
        format!("{SESSION_FOLDER}/subagents/agent-{AGENT}.forked-skill.json"),
        format!("{SESSION_FOLDER}/subagents/agent-{AGENT}.forked-skill.marker.json"),
        format!("{SESSION_FOLDER}/subagents/Thumbs.db"),
        format!("{SESSION_FOLDER}/subagents/deeper/Desktop.ini"),
        format!("{SESSION_FOLDER}/tool-results/deeper/pears.txt"),
        format!("{SESSION_FOLDER}/workflows/{RUN}.json"),
        format!("{SESSION_FOLDER}/workflows/scripts/pears.js"),
    ];
    for path in known {
        home.write(&path, "");
    }
    let unread = |collector: &Collector| collector.unread_files().map(str::to_owned).collect::<Vec<_>>();
    let mut database = home.database();
    let mut collector = database.collector();
    database.look(&mut collector, Scope::Everything);
    assert!(unread(&collector).is_empty());

    let beside_subagents = format!("{SESSION_FOLDER}/subagents/model-calls/more.jsonl");
    let json_beside_subagents = format!("{SESSION_FOLDER}/subagents/agent-{AGENT}.forked-skill.usage.json");
    let outside = format!("{SESSION_FOLDER}/pears/deep/basket.jsonl");
    let json_outside = format!("{SESSION_FOLDER}/pears.json");
    // Its main thread is gone, but it still has subagents.
    let of_another = "projects/C--dev-hedge/5e55/pears.txt".to_owned();
    home.write("projects/C--dev-hedge/5e55/subagents/agent-a1.jsonl", "");
    let without_subagents = "projects/C--dev-hedge/5e56/pears.txt".to_owned();
    home.write("projects/C--dev-hedge/5e56.jsonl", "");
    for path in [
        &beside_subagents,
        &json_beside_subagents,
        &outside,
        &json_outside,
        &of_another,
        &without_subagents,
    ] {
        home.write(path, "");
    }

    database.look(&mut collector, Scope::Everything);
    assert_eq!(unread(&collector), [json_beside_subagents.as_str(), &beside_subagents]);
    let mut collector = database.collector();
    database.look(&mut collector, Scope::Only(&[home.path(MAIN)]));
    assert!(unread(&collector).is_empty());
    database.look(&mut collector, Scope::Everything);
    let mut expected = vec![
        beside_subagents.clone(),
        json_beside_subagents.clone(),
        outside.clone(),
        json_outside.clone(),
        of_another.clone(),
        without_subagents.clone(),
    ];
    expected.sort_unstable();
    assert_eq!(unread(&collector), expected);

    for path in [&beside_subagents, &json_beside_subagents, &outside, &json_outside] {
        home.remove(path);
    }
    database.look(&mut collector, Scope::Only(&[home.path(MAIN)]));
    assert_eq!(unread(&collector), expected);
    database.look(&mut collector, Scope::Everything);
    assert_eq!(unread(&collector), [of_another, without_subagents]);
}

#[test]
fn an_answer_that_comes_later_completes_its_request() {
    let lines = every_request_record();
    let home = Home::with(CLIENT_REQUESTS, &lines[..4]);
    let mut database = home.database();
    assert!(database.import().only().batch.client_requests.is_empty());

    home.append(CLIENT_REQUESTS, text_of(&lines[4..]));
    let look = database.import();

    let requests = &look.only().batch.client_requests;
    let facts: Vec<_> = requests
        .iter()
        .map(|request| (request.id.as_str(), request.turn.as_deref()))
        .collect();
    assert_eq!(
        facts,
        [
            ("req_1", Some("p1")),
            ("req_2", Some("p1")),
            ("req_3", Some("p2")),
            ("req_4", Some("p3"))
        ]
    );
    assert_eq!(database.facts(), home.facts_when_imported_at_once());
}

#[test]
#[cfg(any(windows, target_os = "macos"))]
fn a_file_has_one_name_however_its_path_is_spelled() {
    let home = Home::with(MAIN, &conversation());
    let shouted = home.path(&MAIN.replace("C--dev-orchard", "C--DEV-Orchard"));
    if !shouted.exists() {
        return;
    }

    let mut database = home.database();
    let look = database.look(&mut database.collector(), Scope::Only(&[shouted]));

    assert_eq!(look.names(), [MAIN]);
}

#[test]
#[cfg(unix)]
fn linked_projects_are_followed_and_loops_are_not() {
    use std::os::unix::fs::symlink;

    let home = Home::with(SUBAGENT, &[Subagent.reply(3, "msg_1", &text())]);
    let aside = home.folder.path().join("elsewhere");
    fs::rename(home.path("projects/C--dev-orchard"), &aside).unwrap();
    symlink(&aside, home.path("projects/C--dev-orchard")).unwrap();
    symlink(
        home.path("projects"),
        home.path(SESSION_FOLDER).join("subagents").join("loop"),
    )
    .unwrap();

    assert_eq!(home.database().import().names(), [SUBAGENT]);
}
