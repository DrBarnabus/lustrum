use std::io::ErrorKind;

use lustrum_collect::claude_code::Failure;
use lustrum_model::{
    ConfigurationProblemKind, ConfigurationWarningKind, Following, Place, PollReason, SourceMode, UpdateCheckProblem,
};

use super::*;
use crate::{DataFolder, UnknownKey};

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
    let without_progress = SourceStatus {
        remaining: None,
        ..complete
    };
    assert_eq!(board.describe_without_progress().sources, [without_progress]);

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
    assert!(board.is_reindexing(HOME) && !board.is_reindexing("work"));
    assert_eq!(board.note_reindex(None, 4), Some(true));
    assert_eq!(board.note_reindex(None, 5), Some(false));
    // How much there is to read isn't known before it has been listed.
    assert_eq!(since(), [(Some(4), false), (Some(3), false)]);
    assert!(!board.is_importing());

    board.note_reindexed(HOME, 3);
    assert_eq!(since(), [(Some(4), false), (Some(3), false)]);
    board.note_reindexed("work", 2);
    assert!(board.is_reindexing(HOME) && !board.is_reindexing("work"));
    board.note_reindexed(HOME, 1);
    assert_eq!(since(), [(None, true), (None, true)]);
}

#[test]
fn a_failure_to_store_lasts_until_everything_was_looked_at_again() {
    let board = board(&["work", HOME]);
    for source in ["work", HOME] {
        board.note_online(source, online(true), 1);
    }
    let failure = |since, reason| Some(StoringFailure { since, reason });
    assert_eq!(board.describe().storing_failure, None);

    board.note_storing_failure(HOME, StoringFailureReason::DatabaseLocked, 2);
    assert!(board.is_importing());
    board.note_storing_failure("work", StoringFailureReason::Other, 3);
    board.note_storing_failure(HOME, StoringFailureReason::DiskFull, 4);
    board.note_online(HOME, online(false), 5);
    let longest = failure(2, StoringFailureReason::DiskFull);
    assert_eq!(board.describe().storing_failure, longest);

    board.note_online(HOME, online(true), 6);
    assert_eq!(
        board.describe().storing_failure,
        failure(3, StoringFailureReason::Other)
    );
    board.note_offline("work");
    assert_eq!(board.describe().storing_failure, None);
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

#[test]
fn only_a_source_that_stays_as_it_is_keeps_what_is_known_about_it() {
    let board = board(&["work", HOME]);
    for name in ["work", HOME] {
        board.note_online(name, online(true), 1);
        board.note_reindex(Some(name), 2);
    }
    let known = board.describe().sources;
    let polled = Source {
        mode: SourceMode::Poll,
        ..source("work")
    };

    board.list(&[source(HOME), polled, source("new")]);

    let sources = board.describe().sources;
    assert_eq!(sources[0], known[1]);
    for (source, name) in sources[1..].iter().zip(["work", "new"]) {
        assert_eq!((source.name.as_str(), source.state), (name, None));
        assert_eq!((source.up_to_date_since, source.reindexing_since), (None, None));
    }
}

#[test]
fn a_source_that_never_answers_counts_as_importing_but_not_as_being_read() {
    let board = board(&[HOME, "stuck"]);
    assert_eq!((board.is_importing(), board.is_reading_import()), (true, false));

    board.note_online(HOME, online(false), 1);
    assert!(board.is_reading_import());
    board.note_online(HOME, online(true), 2);
    assert_eq!((board.is_importing(), board.is_reading_import()), (true, false));
}

#[test]
fn the_configuration_can_fail_to_be_understood_or_stored() {
    let board = board(&[HOME]);
    let configuration = || board.describe().configuration;
    assert_eq!((configuration().problem, configuration().warnings.total), (None, 0));

    board.configure(&Config {
        sources: vec![source(HOME)],
        uses_default_source: false,
        price_overrides: Vec::new(),
        auto_update_prices: false,
        check_updates: true,
        warnings: vec![Warning::UnknownKey(UnknownKey {
            name: "colour".to_owned(),
            place: Some(Place { line: 1, column: 2 }),
        })],
    });
    let [warning] = configuration().warnings.first.try_into().unwrap();
    assert_eq!(warning.kind, ConfigurationWarningKind::UnknownKey);
    assert!(
        warning.message.ends_with(" at line 1, column 2: colour"),
        "{}",
        warning.message
    );

    board.note_configuration_problem(&ConfigError::NoName(1), 1);
    board.note_configuration_problem(&ConfigError::WrongType { line: 2, column: 3 }, 2);
    let problem = configuration().problem.unwrap();
    assert_eq!((problem.since, problem.kind), (1, ConfigurationProblemKind::WrongType));
    assert_eq!(problem.place, Some(Place { line: 2, column: 3 }));
    assert_eq!(configuration().waiting, None);
    assert!(board.note_configuration_understood(Understood::Changed, 3));
    assert!(!board.note_configuration_understood(Understood::AsBefore, 3));
    assert_eq!(configuration().problem, None);

    board.note_configuration_not_stored(StoringFailureReason::DiskFull, 3);
    board.note_configuration_not_stored(StoringFailureReason::DiskError, 4);
    board.note_storing_failure(HOME, StoringFailureReason::Other, 5);
    let failure = |since, reason| Some(StoringFailure { since, reason });
    assert_eq!(
        board.describe().storing_failure,
        failure(3, StoringFailureReason::DiskError)
    );
    board.note_configuration_stored(1);
    assert_eq!(
        board.describe().storing_failure,
        failure(5, StoringFailureReason::Other)
    );
}

#[test]
fn a_change_waits_until_it_is_in_use() {
    use WaitingReason::*;

    let board = board(&[HOME]);
    let waiting = || {
        let waiting = board.describe().configuration.waiting;
        waiting.map(|waiting| (waiting.reason, waiting.since, waiting.takes_effect_at))
    };
    let without_source = |takes_effect_at| Understood::NamesNoSource { takes_effect_at };

    board.note_configuration_understood(Understood::Changed, 1);
    assert_eq!(waiting(), Some((TakingUp, 1, None)));
    board.note_configuration_not_stored(StoringFailureReason::DiskFull, 3);
    assert_eq!(waiting(), Some((NotStored, 1, None)));
    board.note_configuration_understood(Understood::Changed, 4);
    board.note_configuration_stored(1);
    assert_eq!(waiting(), Some((TakingUp, 4, None)));

    board.note_configuration_understood(without_source(65), 5);
    board.note_configuration_understood(without_source(66), 6);
    board.note_configuration_stored(2);
    assert_eq!(waiting(), Some((NamesNoSource, 5, Some(65))));
    board.note_configuration_understood(Understood::AsBefore, 7);
    assert_eq!(waiting(), None);

    board.note_configuration_understood(without_source(68), 8);
    board.note_configuration_problem(&ConfigError::NoName(1), 9);
    assert_eq!(waiting(), None);
}

#[test]
fn a_newer_release_is_due_a_minute_after_the_start_then_daily_and_an_hour_after_a_failure() {
    const HOUR: i64 = 60 * 60 * 1_000;
    let start = 1_000 * HOUR;
    let board = board(&[HOME]);
    let time = |now| board.time_until_update_check(now);
    let config = |check_updates| Config {
        sources: vec![source(HOME)],
        uses_default_source: false,
        price_overrides: Vec::new(),
        auto_update_prices: false,
        check_updates,
        warnings: Vec::new(),
    };
    board.configure(&config(true));
    assert_eq!((time(start), board.describe().update), (None, None));

    board.note_updates_begun(start);
    assert_eq!(board.describe().update, Some(UpdateStatus::default()));
    let after_start = TIME_AFTER_START.as_millis() as i64;
    assert_eq!(time(start), Some(TIME_AFTER_START));
    assert_eq!(time(start + after_start - 1), Some(Duration::from_millis(1)));
    assert_eq!(time(start + after_start), Some(Duration::ZERO));

    board.note_update_checked(None, start);
    assert_eq!(time(start), Some(Duration::from_hours(24)));
    assert_eq!(time(start + 23 * HOUR), Some(Duration::from_hours(1)));
    assert_eq!(time(start + 24 * HOUR), Some(Duration::ZERO));
    // The clock was set back.
    assert_eq!(time(start - 1), Some(Duration::ZERO));

    board.note_update_check_failed(UpdateProblem {
        at: start + 24 * HOUR,
        kind: UpdateCheckProblem::TimedOut,
        message: "it took too long".to_owned(),
    });
    assert_eq!(time(start + 24 * HOUR), Some(Duration::from_hours(1)));
    assert_eq!(time(start + 25 * HOUR), Some(Duration::ZERO));

    board.note_configuration_problem(&ConfigError::NoName(1), start);
    assert_eq!(time(start + 25 * HOUR), Some(LONGEST_WAIT));
    board.note_configuration_understood(Understood::AsBefore, start);
    board.configure(&config(false));
    assert_eq!((time(start + 25 * HOUR), board.describe().update), (None, None));
}

#[test]
fn newer_prices_are_only_due_while_the_file_is_in_use_as_it_is() {
    let board = board(&[HOME]);
    let time = || board.time_until_price_check(100);
    let without_source = Understood::NamesNoSource { takes_effect_at: 65 };
    assert_eq!(time(), None);
    board.configure(&Config {
        sources: vec![source(HOME)],
        uses_default_source: false,
        price_overrides: Vec::new(),
        auto_update_prices: true,
        check_updates: false,
        warnings: Vec::new(),
    });
    assert_eq!(time(), Some(Duration::ZERO));

    let paused = Some(LONGEST_WAIT);
    let happenings: [(&dyn Fn(), _); 7] = [
        (&|| board.note_configuration_problem(&ConfigError::NoName(1), 1), paused),
        (
            &|| assert!(board.note_configuration_understood(without_source, 2)),
            paused,
        ),
        (
            &|| assert!(!board.note_configuration_understood(Understood::AsBefore, 3)),
            Some(Duration::ZERO),
        ),
        (
            &|| assert!(!board.note_configuration_understood(Understood::Changed, 4)),
            paused,
        ),
        (
            &|| board.note_configuration_not_stored(StoringFailureReason::DiskFull, 5),
            paused,
        ),
        (&|| board.note_configuration_stored(1), Some(Duration::ZERO)),
        (&|| assert!(board.note_price_check_begun(6)), None),
    ];
    for (index, (happen, expected)) in happenings.into_iter().enumerate() {
        happen();
        assert_eq!(time(), expected, "{index}");
        assert_eq!(board.describe().prices.is_paused, expected == paused, "{index}");
    }
}
