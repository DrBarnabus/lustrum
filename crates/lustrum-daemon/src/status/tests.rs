use std::io::ErrorKind;

use lustrum_collect::claude_code::Failure;
use lustrum_model::{Following, Measure, PollReason, SessionKey, SourceMode};

use super::*;
use crate::DataFolder;

const HOME: &str = "home";

fn source(name: &str) -> Source {
    Source {
        name: name.to_owned(),
        path: format!("/home/sam/{name}"),
        agent_type: "claude-code".to_owned(),
        mode: SourceMode::Auto,
        state: SourceState::Online,
    }
}

fn board(sources: &[&str]) -> StatusBoard {
    let folders = Folders {
        config: "/config".into(),
        data: DataFolder::new("/data"),
        default_source: "/claude".into(),
    };
    let board = StatusBoard::new(Path::new("/state"), &folders, 7);
    let sources: Vec<_> = sources.iter().map(|name| source(name)).collect();
    board.list(&sources);
    board
}

fn online(is_complete: bool) -> Online {
    Online {
        following: Following::Watching,
        failures: Vec::new(),
        unread_files: Vec::new(),
        has_sessions_folder: true,
        is_complete,
    }
}

fn only(board: &StatusBoard) -> SourceStatus {
    let [source] = board.describe().sources.try_into().unwrap();
    source
}

fn count(reason: SkipReason, times: u64) -> SkippedCount {
    SkippedCount { reason, times }
}

fn unknown(name: Option<&str>) -> SkipReason {
    SkipReason::UnknownType {
        of: "record".to_owned(),
        name: name.map(str::to_owned),
    }
}

fn malformed(error: &str) -> SkipReason {
    SkipReason::Malformed {
        error: error.to_owned(),
    }
}

#[test]
fn versions_folders_and_sources_are_known_before_anything_is_collected() {
    let board = board(&["work", HOME]);
    board.list(&[source(HOME)]);

    let status = board.describe();

    assert_eq!(
        (status.protocol_version, status.database_version),
        (PROTOCOL_VERSION, 7)
    );
    let expected = ["/state", "/config", "/data", "/claude"];
    let ServiceFolders {
        state,
        config,
        data,
        default_source,
    } = &status.folders;
    assert_eq!([state, config, data, default_source], expected);
    let names = status.sources.iter().map(|source| source.name.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["work", HOME]);
    assert_eq!((status.sources[0].state, status.sources[0].remaining), (None, None));
    assert!(board.is_importing());
}

#[test]
fn a_source_is_up_to_date_from_when_it_is_complete_until_it_goes_offline() {
    let board = board(&[HOME]);

    assert!(board.note_online(HOME, online(false), 1).is_none());
    assert!(board.is_importing());
    let importing = only(&board);
    assert_eq!((importing.up_to_date_since, importing.remaining), (None, None));
    assert_eq!(importing.state, Some(SourceState::Online));

    assert_eq!(board.note_online(HOME, online(true), 2), Some((online(false), true)));
    let polling = Online {
        following: Following::Polling(PollReason::MissedChange),
        ..online(true)
    };
    board.note_online(HOME, polling.clone(), 3);
    assert!(!board.is_importing());
    let complete = only(&board);
    assert_eq!(complete.up_to_date_since, Some(2));
    assert_eq!(complete.remaining, Some(Remaining::default()));
    assert_eq!(complete.following, Some(polling.following));
    assert_eq!(complete.has_sessions_folder, Some(true));

    board.note_offline(HOME);
    assert!(!board.is_importing());
    let offline = only(&board);
    assert_eq!(offline.state, Some(SourceState::Offline));
    assert_eq!((offline.up_to_date_since, offline.remaining), (None, None));
    assert_eq!((offline.following, offline.has_sessions_folder), (None, None));

    assert_eq!(board.note_online(HOME, online(false), 4), Some((polling, false)));
    assert!(board.is_importing());
    board.note_online(HOME, online(true), 5);
    assert_eq!(only(&board).up_to_date_since, Some(5));
}

#[test]
fn every_source_must_be_complete_or_offline_for_an_import_to_end() {
    let board = board(&["work", HOME]);
    board.note_online("work", online(true), 1);
    assert!(board.is_importing());

    board.note_offline(HOME);
    assert!(!board.is_importing());
    board.note_online(HOME, online(false), 2);
    assert!(board.is_importing());
}

#[test]
fn a_reindex_lasts_until_every_one_that_was_asked_for_is_carried_out() {
    let board = board(&["work", HOME]);
    for source in ["work", HOME] {
        board.note_online(source, online(true), 1);
    }
    let since = || {
        let sources = board.describe().sources.into_iter();
        let since: Vec<_> = sources
            .map(|source| (source.reindexing_since, source.remaining.is_some()))
            .collect();
        since
    };

    assert_eq!(board.note_reindex(Some("orchard"), 2), None);
    assert_eq!(since(), [(None, true), (None, true)]);
    assert_eq!(board.note_reindex(Some(HOME), 3), Some(true));
    assert_eq!(board.note_reindex(Some(HOME), 4), Some(false));
    assert_eq!(board.note_reindex(None, 4), Some(true));
    assert_eq!(board.note_reindex(None, 5), Some(false));
    // How much there is to read isn't known before it has been listed.
    assert_eq!(since(), [(Some(4), false), (Some(3), false)]);
    assert!(!board.is_importing());

    board.note_reindexed(HOME, 3);
    assert_eq!(since(), [(Some(4), false), (Some(3), false)]);
    board.note_reindexed("work", 2);
    board.note_reindexed(HOME, 1);
    assert_eq!(since(), [(None, true), (None, true)]);
}

#[test]
fn only_other_defects_than_before_are_news() {
    let board = board(&[]);
    let defect = |session: &str, computed| Defect {
        session: SessionKey {
            agent_type: "claude-code".to_owned(),
            id: session.to_owned(),
        },
        model: Some("model-a".to_owned()),
        measure: Measure::Output,
        computed,
        recorded: 100,
    };
    let note = |defects: Vec<Defect>| board.note_defects(defects.into_iter());

    assert!(!note(vec![]));
    assert_eq!(board.describe().defects.unwrap().total, 0);
    assert!(note(vec![defect("pear", 200)]));
    assert!(!note(vec![defect("pear", 200)]));
    assert!(note(vec![defect("pear", 300)]));
    assert!(note(vec![defect("plum", 300)]));
    assert!(note(vec![]));
    assert!(!note(vec![]));
}

#[test]
fn a_failure_to_store_lasts_until_everything_was_looked_at_again() {
    let board = board(&["work", HOME]);
    for source in ["work", HOME] {
        board.note_online(source, online(true), 1);
    }
    let failure = |since, reason| Some(StoringFailure { since, reason });
    assert_eq!(board.storing_failure(), None);

    board.note_storing_failure(HOME, StoringFailureReason::DatabaseLocked, 2);
    assert!(board.is_importing());
    board.note_storing_failure("work", StoringFailureReason::Other, 3);
    board.note_storing_failure(HOME, StoringFailureReason::DiskFull, 4);
    board.note_online(HOME, online(false), 5);
    let longest = failure(2, StoringFailureReason::DiskFull);
    assert_eq!(board.storing_failure(), longest);
    assert_eq!(board.describe().storing_failure, longest);

    board.note_online(HOME, online(true), 6);
    assert_eq!(board.storing_failure(), failure(3, StoringFailureReason::Other));
    board.note_offline("work");
    assert_eq!(board.storing_failure(), None);
    assert!(!board.is_importing());
}

#[test]
fn what_cannot_be_read_says_why_in_a_fixed_word() {
    let board = board(&[HOME]);
    let causes = [
        (ErrorKind::PermissionDenied, UnreadableError::PermissionDenied),
        (ErrorKind::ResourceBusy, UnreadableError::Busy),
        (ErrorKind::ExecutableFileBusy, UnreadableError::Busy),
        (ErrorKind::TimedOut, UnreadableError::TimedOut),
        (ErrorKind::InvalidData, UnreadableError::Other),
    ];
    let failures = causes.map(|(error, _)| Failure {
        path: "projects/orchard".to_owned(),
        error,
    });
    let told = Online {
        failures: failures.into(),
        ..online(true)
    };
    board.note_online(HOME, told, 1);

    let errors = only(&board).unreadable.first.into_iter().map(|part| part.error);

    assert_eq!(errors.collect::<Vec<_>>(), causes.map(|(_, error)| error));
}

#[test]
fn long_lists_are_cut_short_and_counted() {
    let board = board(&[HOME]);
    let paths = |count: usize| (0..count).map(|number| format!("projects/orchard/{number:03}"));
    let failures = paths(250).map(|path| Failure {
        path,
        error: ErrorKind::PermissionDenied,
    });
    let told = Online {
        failures: failures.collect(),
        unread_files: paths(101).collect(),
        ..online(true)
    };
    board.note_online(HOME, told, 1);
    let types = (0..300).map(|number| count(unknown(Some(&format!("type-{number}"))), 1));
    board.note_skipped(HOME, [("item".to_owned(), types.collect())].into());

    let status = only(&board);

    assert_eq!((status.unreadable.total, status.unreadable.first.len()), (250, 100));
    let first = Unreadable {
        path: "projects/orchard/000".to_owned(),
        error: UnreadableError::PermissionDenied,
    };
    assert_eq!(status.unreadable.first[0], first);
    let files = status.unrecognised_files;
    assert_eq!((files.total, files.first), (101, paths(100).collect()));
    assert_eq!(
        (status.unknown_types.total, status.unknown_types.first.len()),
        (300, 100)
    );
}

#[test]
fn what_was_skipped_is_added_up_over_the_files_of_a_source() {
    let board = board(&["work", HOME]);
    let first = vec![
        count(malformed("cut_off"), 1),
        count(unknown(Some("pear")), 2),
        count(unknown(None), 3),
    ];
    let second = vec![count(malformed("cut_off"), 4), count(unknown(Some("pear")), 5)];
    let skipped = [("item-1".to_owned(), first), ("item-2".to_owned(), second)];
    board.note_skipped(HOME, skipped.into());
    assert!(board.has_skipped(HOME, "item-1") && !board.has_skipped("work", "item-1"));

    let [work, home] = board.describe().sources.try_into().unwrap();

    assert!(work.malformed_lines.is_empty() && work.unknown_types.total == 0);
    let lines = MalformedLines {
        error: "cut_off".to_owned(),
        lines: 5,
        files: 2,
    };
    assert_eq!(home.malformed_lines, [lines]);
    let types = home.unknown_types.first.iter();
    let types: Vec<_> = types
        .map(|seen| (seen.name.as_deref(), seen.times, seen.files))
        .collect();
    assert_eq!(types, [(Some("pear"), 7, 2), (None, 3, 1)]);

    board.note_skipped(HOME, [("item-1".to_owned(), Vec::new())].into());
    assert!(!board.has_skipped(HOME, "item-1"));
    assert_eq!(board.describe().sources[1].unknown_types.total, 1);
}
