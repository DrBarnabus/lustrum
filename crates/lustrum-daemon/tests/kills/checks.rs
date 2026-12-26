use std::{fs, io, path::Path, thread};

use lustrum_query::{Replica, ReplicaError};
use lustrum_store::ReadOnlyStore;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use crate::{comparison::assert_same_facts, copy, reference::Reference, support::Home};

const SHARING_VIOLATION: i32 = 32;

#[derive(Debug)]
pub struct Found {
    /// A batch was committed, but the kill came before that could be said.
    pub has_unreported_batch: bool,
    pub rebuild_reason: Option<String>,
}

/// Looks at a duplicate of the files, so that the next `lustrumd` still finds them as they were left.
pub fn check(home: &Home, reference: &mut Reference, committed: u64, is_caught_up: bool) -> Found {
    let duplicate = duplicate(home);
    thread::scope(|scope| {
        let checking_copy = scope.spawn(|| check_copy(&duplicate, is_caught_up));
        let has_unreported_batch = check_database(&duplicate, reference, committed);
        Found {
            has_unreported_batch,
            rebuild_reason: checking_copy.join().unwrap(),
        }
    })
}

fn check_database(home: &Home, reference: &mut Reference, committed: u64) -> bool {
    let database = home.data().database();
    assert_sound(&database);

    reference.advance_to(committed);
    let has_unreported_batch = reference.advance_if_stored_in(&home.store());
    reference.assert_same_database(&database);
    has_unreported_batch
}

pub fn assert_sound(database: &Path) {
    let connection = rusqlite::Connection::open(database).unwrap();
    let integrity: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    assert!(
        !connection
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap()
    );
}

fn check_copy(home: &Home, is_caught_up: bool) -> Option<String> {
    let (database, analytics) = (home.data().database(), home.data().copy());
    let connection = rusqlite::Connection::open(&database).unwrap();
    if is_caught_up {
        assert_same_facts(&connection, &copy::open(&analytics));
    }
    let mut store = ReadOnlyStore::open(&database).unwrap();
    let opened = copy::retry_while(
        |error| matches!(error, ReplicaError::InUse),
        || Replica::open(&analytics, &mut store),
    )
    .unwrap();
    drop(opened.replica);
    if !is_caught_up {
        assert_same_facts(&connection, &copy::open(&analytics));
    }
    opened.rebuilt.map(|reason| {
        let reason = format!("{reason:?}").to_lowercase();
        reason.split('(').next().unwrap().to_owned()
    })
}

/// Every process that used the files must have gone.
pub fn duplicate(home: &Home) -> Home {
    let duplicate = Home::new();
    let _lock = copy::lock(&home.data());
    for file in home.data().path().read_dir().unwrap() {
        let file = file.unwrap();
        let name = file.file_name().into_string().unwrap();
        // Shared memory means nothing once every process has gone.
        if file.path().is_file() && !name.ends_with(".lock") && !name.ends_with("-shm") {
            let copy = duplicate.data().path().join(name);
            // On Windows, a worker that is ending can let go of its lock before the files.
            let is_open = |error: &io::Error| cfg!(windows) && error.raw_os_error() == Some(SHARING_VIOLATION);
            copy::retry_while(is_open, || fs::copy(file.path(), &copy)).unwrap();
        }
    }
    duplicate
}

pub fn processes_using(home: &Home) -> usize {
    let folder = home.data().path().to_owned();
    let mut system = System::new().unwrap();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    let uses_folder = |process: &&sysinfo::Process| process.cmd().iter().any(|argument| *argument == folder);
    system.processes().values().filter(uses_folder).count()
}
