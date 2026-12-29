use std::{
    env,
    error::Error,
    fs,
    io::{BufRead, BufReader},
    mem,
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

use duckdb::Connection;
use lustrum_model::{Batch, DateRange, Dimension, Filter, OverviewRequest, ReportRequest, StackBy};
use lustrum_store::{ReadError, ReadOnlyStore, Store};

use super::{
    Fixture,
    facts::{batch, busy_batch, message},
    rows_in_copy,
};
use crate::{
    QueryError, RebuildReason, Replica, ReplicaError,
    replica::{ROW_GROUP, build, config, fill},
};

fn next_batch(text: &str) -> Batch {
    let mut next = busy_batch();
    text.clone_into(next.sessions[0].title.as_mut().unwrap());
    next.sessions[0].last_position = 9;
    next
}

impl Fixture {
    fn copied() -> Self {
        let fixture = Self::with(&busy_batch());
        drop(fixture.rebuild());
        fixture
    }

    /// Swaps the database for another file, as restoring a backup would.
    fn replace_database(&mut self, with: PathBuf) {
        let elsewhere = Store::open(self.folder.path().join("unused.db")).unwrap();
        drop(mem::replace(&mut self.store, elsewhere));
        fs::copy(with, self.database()).unwrap();
        self.store = Store::open(self.database()).unwrap();
    }

    fn back_up(&self) -> PathBuf {
        let backup = self.folder.path().join("backup.db");
        rusqlite::Connection::open(self.database())
            .unwrap()
            .execute("VACUUM INTO ?1", [backup.to_str()])
            .unwrap();
        backup
    }

    #[track_caller]
    fn assert_rebuilt(&self) -> RebuildReason {
        let (replica, reason) = self.rebuild();
        self.assert_same_facts(&replica);
        drop(replica);
        self.assert_same_facts(&self.open());
        reason
    }
}

#[test]
fn a_missing_copy_is_built_and_then_kept() {
    let fixture = Fixture::with(&busy_batch());
    assert!(matches!(fixture.assert_rebuilt(), RebuildReason::Missing));
}

#[test]
fn a_damaged_copy_is_rebuilt() {
    let fixture = Fixture::copied();
    let intact = fs::read(fixture.copy()).unwrap();
    let mut scrambled = intact;
    scrambled[12_288..].fill(0xA5);

    for damaged in [b"not a database".repeat(5_000), scrambled, Vec::new()] {
        fs::write(fixture.copy(), damaged).unwrap();
        let reason = fixture.assert_rebuilt();
        assert!(
            matches!(reason, RebuildReason::Damaged(_) | RebuildReason::Unfinished),
            "{reason:?}"
        );
    }
}

#[test]
fn a_build_that_fails_leaves_no_files_but_the_mark() {
    let fixture = Fixture::copied();
    let mark = fixture.copy().with_added_extension("damaged");
    fs::write(&mark, "").unwrap();
    rusqlite::Connection::open(fixture.database())
        .unwrap()
        .execute_batch("DROP TABLE recorded_total")
        .unwrap();

    let error = fixture.try_open().unwrap_err();

    assert!(matches!(error, ReplicaError::Store(_)), "{error:?}");
    assert!(!fixture.copy().exists());
    assert!(!fixture.copy().with_added_extension("wal").exists());
    assert!(mark.exists());
}

#[test]
fn what_an_older_copy_left_behind_is_not_mistaken_for_part_of_a_new_one() {
    let fixture = Fixture::with(&busy_batch());
    let left_behind = ["wal", "wal.checkpoint", "wal.recovery"].map(|name| fixture.copy().with_added_extension(name));
    for file in &left_behind {
        fs::write(file, "left behind").unwrap();
    }
    fs::create_dir(fixture.copy().with_added_extension("tmp")).unwrap();

    assert!(matches!(fixture.assert_rebuilt(), RebuildReason::Missing));
    for file in &left_behind {
        assert!(
            !fs::read(file).is_ok_and(|contents| contents == b"left behind"),
            "{file:?}"
        );
    }
}

#[test]
fn a_build_stops_if_it_cannot_remove_what_an_older_copy_left_behind() {
    let fixture = Fixture::with(&busy_batch());
    fs::create_dir(fixture.copy().with_added_extension("wal.recovery")).unwrap();

    let error = fixture.try_open().unwrap_err();

    assert!(matches!(error, ReplicaError::File(_)), "{error:?}");
    assert!(!fixture.copy().exists());
}

const VICTIM_FOLDER: &str = "LUSTRUM_TEST_VICTIM_FOLDER";
const VICTIM_COMMITS: &str = "LUSTRUM_TEST_VICTIM_COMMITS";
const VICTIM_IS_READY: &str = "ready to be killed";

/// Not a test by itself. Another test runs it in a process of its own, and kills it there.
#[test]
#[ignore = "run by another test"]
fn victim() {
    let folder = PathBuf::from(env::var_os(VICTIM_FOLDER).unwrap());
    let copy = folder.join("analytics.duckdb");
    let mut store = ReadOnlyStore::open(folder.join("store.db")).unwrap();
    let snapshot = store.snapshot().unwrap();
    let wait_to_be_killed = || {
        println!("{VICTIM_IS_READY}");
        thread::sleep(Duration::from_secs(60));
    };
    if env::var_os(VICTIM_COMMITS).is_some() {
        let _connection = build(&copy, &snapshot).unwrap();
        wait_to_be_killed();
    } else {
        let mut connection = Connection::open_with_flags(&copy, config().unwrap()).unwrap();
        let transaction = connection.transaction().unwrap();
        fill(&transaction, &snapshot).unwrap();
        wait_to_be_killed();
    }
}

fn kill_while_building(fixture: &Fixture, commits: bool) {
    let mut command = Command::new(env::current_exe().unwrap());
    command
        .args(["--exact", "tests::rebuild::victim", "--ignored", "--nocapture"])
        .env(VICTIM_FOLDER, fixture.folder.path())
        .stdout(Stdio::piped());
    if commits {
        command.env(VICTIM_COMMITS, "1");
    }
    let mut victim = command.spawn().unwrap();
    let output = BufReader::new(victim.stdout.take().unwrap());
    let is_ready = output.lines().any(|line| line.unwrap().contains(VICTIM_IS_READY));
    victim.kill().unwrap();
    victim.wait().unwrap();
    assert!(is_ready);
}

#[test]
fn a_build_killed_before_its_last_step_is_started_again() {
    let fixture = Fixture::with(&busy_batch());
    kill_while_building(&fixture, false);
    assert!(fixture.copy().exists());

    assert!(matches!(fixture.assert_rebuilt(), RebuildReason::Unfinished));
}

#[test]
fn a_process_killed_after_a_finished_build_leaves_a_usable_copy() {
    let fixture = Fixture::with(&busy_batch());
    kill_while_building(&fixture, true);

    fixture.assert_same_facts(&fixture.open());
}

fn log(fixture: &Fixture) -> PathBuf {
    fixture.copy().with_added_extension("wal")
}

#[test]
fn only_a_build_is_written_from_the_log_to_the_copy_at_once() {
    let mut fixture = Fixture::with(&busy_batch());
    let (mut replica, _) = fixture.rebuild();
    assert!(!log(&fixture).exists());

    fixture.store.apply(&next_batch("Mend the till")).unwrap();
    replica.catch_up(&mut fixture.reader()).unwrap();
    assert!(log(&fixture).exists());
}

/// Gives the next batch this many descriptors.
fn add_descriptors(fixture: &Fixture, name: &str, count: usize) {
    rusqlite::Connection::open(fixture.database())
        .unwrap()
        .execute(
            "WITH RECURSIVE numbers (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < ?1)
             INSERT INTO descriptor (change_number, value)
             SELECT (SELECT value + 1 FROM meta WHERE key = 'change_number'), ?2 || n FROM numbers",
            rusqlite::params![count as i64, name],
        )
        .unwrap();
}

/// Whoever opens the copy next has to wait until all of it is replayed.
#[test]
fn the_log_stays_short_however_much_is_caught_up_on() {
    const LONGEST: u64 = 512 * 1_024;
    let mut fixture = Fixture::with(&busy_batch());
    let (mut replica, _) = fixture.rebuild();
    let mut added = 0;
    for number in 0.. {
        let name = format!("{number} {}", "pears ".repeat(20));
        add_descriptors(&fixture, &name, 1_000);
        added += 1_000 * name.len() as u64;
        let mut batch = next_batch(&name);
        batch.sessions[0].last_position = 9 + number;
        fixture.store.apply(&batch).unwrap();
        let before = replica.position();
        replica.catch_up(&mut fixture.reader()).unwrap();
        assert_ne!(replica.position(), before);

        let size = fs::metadata(log(&fixture)).map_or(0, |log| log.len());
        assert!(size < LONGEST, "{size} bytes after adding {added}");
        if added > 8 * LONGEST {
            break;
        }
    }
}

fn end_without_a_checkpoint(replica: Replica) {
    let copy = &replica.connection;
    copy.execute_batch("PRAGMA disable_checkpoint_on_shutdown").unwrap();
}

#[track_caller]
fn assert_knows_how_many_descriptors(replica: &Replica, expected: usize) {
    let query = "SELECT coalesce((stats(id)).approx_unique::BIGINT, 0) FROM descriptor LIMIT 1";
    let found: i64 = replica.connection.query_row(query, [], |row| row.get(0)).unwrap();
    let error = found.abs_diff(expected as i64) as f64 / expected as f64;
    assert!(error < 0.2, "{found} instead of {expected}");
}

#[test]
fn large_inserts_keep_their_statistics_without_a_checkpoint_at_the_end() {
    let mut fixture = Fixture::new();
    add_descriptors(&fixture, "built", ROW_GROUP);
    fixture.store.apply(&busy_batch()).unwrap();
    let (replica, _) = fixture.rebuild();
    end_without_a_checkpoint(replica);
    let mut replica = fixture.open();
    assert_knows_how_many_descriptors(&replica, ROW_GROUP);

    add_descriptors(&fixture, "caught up", ROW_GROUP);
    fixture.store.apply(&next_batch("Mend the till")).unwrap();
    replica.catch_up(&mut fixture.reader()).unwrap();
    end_without_a_checkpoint(replica);
    assert_knows_how_many_descriptors(&fixture.open(), 2 * ROW_GROUP);
}

fn read_every_table(replica: &Replica) -> Result<(), ReplicaError> {
    replica.using_copy(|copy| {
        for (table, _) in super::FACTS {
            let mut statement = copy.prepare(&format!("SELECT * FROM {table}"))?;
            let mut rows = statement.query([])?;
            while rows.next()?.is_some() {}
        }
        Ok(())
    })
}

fn cut_to_half(copy: &[u8]) -> Vec<u8> {
    copy[..copy.len() / 2].to_vec()
}

/// Each of DuckDB's blocks in turn, overwritten after its checksum. They follow three headers.
fn with_a_block_overwritten(copy: &[u8]) -> impl Iterator<Item = Vec<u8>> {
    const HEADERS: usize = 3 * 4_096;
    const BLOCK: usize = 256 * 1_024;
    (HEADERS..copy.len()).step_by(BLOCK).map(|start| {
        let mut damaged = copy.to_vec();
        damaged[start + 8..start + BLOCK].fill(0xA5);
        damaged
    })
}

#[track_caller]
fn assert_rebuilt_as_marked(fixture: &Fixture) {
    assert!(matches!(fixture.assert_rebuilt(), RebuildReason::MarkedAsDamaged));
}

#[test]
fn damage_found_by_a_read_has_the_copy_rebuilt() {
    let fixture = Fixture::copied();
    let intact = fs::read(fixture.copy()).unwrap();
    fs::write(fixture.copy(), cut_to_half(&intact)).unwrap();
    let replica = fixture.open();

    read_every_table(&replica).unwrap_err();
    drop(replica);

    assert_rebuilt_as_marked(&fixture);
}

#[test]
fn damage_in_any_block_is_either_rebuilt_at_once_or_after_a_read_finds_it() {
    let fixture = Fixture::copied();
    let intact = fs::read(fixture.copy()).unwrap();
    let mut found_by_reading = 0;

    for damaged in with_a_block_overwritten(&intact) {
        fs::write(fixture.copy(), damaged).unwrap();
        let opened = fixture.try_open().unwrap();
        if read_every_table(&opened.replica).is_ok() {
            fixture.assert_same_facts(&opened.replica);
        } else {
            assert!(opened.rebuilt.is_none(), "{:?}", opened.rebuilt);
            drop(opened);
            assert_rebuilt_as_marked(&fixture);
            found_by_reading += 1;
        }
    }

    assert!(found_by_reading > 0);
}

#[track_caller]
fn assert_damage_is_found_by(request: impl Fn(&Replica) -> Option<QueryError>) {
    let fixture = Fixture::copied();
    let intact = fs::read(fixture.copy()).unwrap();
    let mut found = 0;
    for damaged in with_a_block_overwritten(&intact) {
        fs::write(fixture.copy(), damaged).unwrap();
        let opened = fixture.try_open().unwrap();
        if let Some(error) = request(&opened.replica) {
            assert!(matches!(error, QueryError::DuckDb(_)), "{error:?}");
            drop(opened);
            assert_rebuilt_as_marked(&fixture);
            found += 1;
        }
    }
    assert!(found > 0);
}

#[test]
fn damage_found_by_a_request_has_the_copy_rebuilt() {
    let filter = Filter::new("UTC", DateRange::default());
    let overview = OverviewRequest {
        filter: filter.clone(),
        stack_by: StackBy::Model,
        now: 0,
    };
    let by = Dimension::Tool;
    let report = ReportRequest { filter, by };

    assert_damage_is_found_by(|replica| replica.overview(&overview).err());
    assert_damage_is_found_by(|replica| replica.report(&report).err());
}

#[test]
fn damage_found_by_catching_up_has_the_copy_rebuilt() {
    let mut fixture = Fixture::copied();
    let intact = fs::read(fixture.copy()).unwrap();
    fs::write(fixture.copy(), cut_to_half(&intact)).unwrap();
    let mut replica = fixture.open();
    let mut reread = busy_batch();
    reread.reading = 1;
    reread.messages[0].skill = Some("deploy".to_owned());
    fixture.store.apply(&reread).unwrap();

    let error = replica.catch_up(&mut fixture.reader()).unwrap_err();
    assert!(matches!(error, ReplicaError::DuckDb(_)), "{error:?}");
    drop(replica);

    assert_rebuilt_as_marked(&fixture);
}

#[test]
fn an_error_that_says_nothing_about_the_file_does_not_have_the_copy_rebuilt() {
    let fixture = Fixture::copied();
    let replica = fixture.open();

    for (kind, statement) in [
        ("Catalog Error", "SELECT * FROM missing"),
        ("Binder Error", "SELECT missing FROM session"),
        ("Conversion Error", "SELECT 'one'::BIGINT"),
        (
            "Out of Memory Error",
            "SET memory_limit = '1MB'; CREATE TEMP TABLE sorted AS SELECT range AS n FROM range(3000000) ORDER BY n",
        ),
    ] {
        let error = replica
            .using_copy(|copy| Ok(copy.execute_batch(statement)?))
            .unwrap_err();
        assert!(
            matches!(&error, ReplicaError::DuckDb(error) if error.kind() == kind),
            "{statement}: {error:?}"
        );
    }
    drop(replica);

    fixture.open();
}

#[test]
fn a_mark_that_cannot_be_written_leaves_the_error_as_it_was() {
    let fixture = Fixture::copied();
    let intact = fs::read(fixture.copy()).unwrap();
    fs::write(fixture.copy(), cut_to_half(&intact)).unwrap();
    let replica = fixture.open();
    fs::create_dir(fixture.copy().with_added_extension("damaged")).unwrap();

    let error = read_every_table(&replica).unwrap_err();

    assert!(matches!(error, ReplicaError::DuckDb(_)), "{error:?}");
}

#[test]
fn a_mark_that_cannot_be_removed_does_not_cost_the_rebuilt_copy() {
    let fixture = Fixture::copied();
    let mark = fixture.copy().with_added_extension("damaged");
    fs::create_dir(&mark).unwrap();

    for _ in 0..2 {
        let (replica, reason) = fixture.rebuild();
        assert!(matches!(reason, RebuildReason::MarkedAsDamaged));
        fixture.assert_same_facts(&replica);
    }

    fs::remove_dir(&mark).unwrap();
    fixture.assert_same_facts(&fixture.open());
}

#[test]
fn a_copy_arranged_by_another_version_is_rebuilt() {
    let fixture = Fixture::copied();
    fixture.tamper("UPDATE copy_state SET layout = 'CREATE TABLE other (id BIGINT)'");
    assert!(matches!(fixture.assert_rebuilt(), RebuildReason::OtherLayout));
}

#[test]
fn a_copy_of_another_schema_version_is_rebuilt() {
    let fixture = Fixture::copied();
    fixture.tamper("UPDATE copy_state SET schema_version = schema_version + 1");
    assert!(matches!(fixture.assert_rebuilt(), RebuildReason::OtherSchemaVersion));
}

#[test]
fn a_copy_of_a_database_that_was_created_again_is_rebuilt() {
    let mut fixture = Fixture::copied();
    let mut other = Fixture::new();
    for title in ["Fix the till", "Mend the till", "Sell the till"] {
        other.store.apply(&next_batch(title)).unwrap();
    }
    let recreated = other.back_up();
    fixture.replace_database(recreated);
    assert!(matches!(fixture.assert_rebuilt(), RebuildReason::OtherHistory));
}

#[test]
fn a_copy_ahead_of_a_restored_backup_is_rebuilt_even_once_the_database_overtakes_it() {
    for writes_after_restoring in [0, 40] {
        let mut fixture = Fixture::copied();
        let backup = fixture.back_up();
        fixture.store.apply(&next_batch("Mend the till")).unwrap();
        drop(fixture.open());
        fixture.replace_database(backup);
        for n in 0..writes_after_restoring {
            let mut other = batch("item-2");
            other.messages = vec![message(&format!("message-{n}"), n)];
            fixture.store.apply(&other).unwrap();
        }
        assert!(matches!(fixture.assert_rebuilt(), RebuildReason::OtherHistory));
    }
}

#[test]
fn a_copy_older_than_the_backup_is_kept_after_restoring_it() {
    let mut fixture = Fixture::copied();
    fixture.store.apply(&next_batch("Mend the till")).unwrap();
    let backup = fixture.back_up();
    fixture.store.apply(&next_batch("Sell the till")).unwrap();
    fixture.replace_database(backup);
    fixture.assert_same_facts(&fixture.open());
}

#[test]
fn an_open_copy_notices_that_the_database_was_replaced() {
    let mut fixture = Fixture::copied();
    let mut replica = fixture.open();
    let mut other = Fixture::new();
    for title in ["Fix the till", "Mend the till"] {
        other.store.apply(&next_batch(title)).unwrap();
    }
    let recreated = other.back_up();
    fixture.replace_database(recreated);

    let error = replica.catch_up(&mut fixture.reader()).unwrap_err();

    assert!(matches!(error, ReplicaError::OtherHistory));
}

#[test]
fn a_copy_that_drifted_is_rebuilt() {
    let fixture = Fixture::copied();

    for (table, statements) in [
        ("message", "DELETE FROM message WHERE id = 1"),
        ("message", "INSERT INTO message SELECT * FROM message WHERE id = 1"),
        (
            "message",
            "INSERT INTO message SELECT * REPLACE (99 AS id) FROM message WHERE id = 1",
        ),
        ("tool_call", "DELETE FROM tool_call WHERE id = 1"),
        ("recorded_total", "DELETE FROM recorded_total"),
        ("compaction", "DELETE FROM compaction"),
        ("source", "DELETE FROM source WHERE name = 'work'"),
    ] {
        fixture.tamper(statements);
        let reason = fixture.assert_rebuilt();
        assert!(
            matches!(reason, RebuildReason::Drifted(found) if found == table),
            "{statements}: {reason:?}"
        );
    }
}

#[test]
fn a_sqlite_database_is_never_taken_for_a_damaged_copy() {
    let fixture = Fixture::with(&busy_batch());
    let other = fixture.folder.path().join("other.db");
    rusqlite::Connection::open(&other)
        .unwrap()
        .execute_batch("CREATE TABLE precious (x); INSERT INTO precious VALUES (1)")
        .unwrap();

    for path in [other, fixture.database()] {
        let before = fs::read(&path).unwrap();

        let error = Replica::open(&path, &mut fixture.reader()).unwrap_err();

        assert!(matches!(error, ReplicaError::SqliteDatabase), "{error:?}");
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}

#[test]
fn a_schema_change_under_an_open_copy_is_refused() {
    let fixture = Fixture::with(&busy_batch());
    let (mut replica, _) = fixture.rebuild();
    let mut reader = fixture.reader();
    rusqlite::Connection::open(fixture.database())
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    let is_newer_schema =
        |error: &ReplicaError| matches!(error, ReplicaError::Store(ReadError::NewerSchema { found: 99, .. }));

    let error = replica.catch_up(&mut reader).unwrap_err();
    assert!(is_newer_schema(&error), "{error:?}");
    drop(replica);
    let error = Replica::open(fixture.copy(), &mut reader).unwrap_err();
    assert!(is_newer_schema(&error), "{error:?}");

    let copy = Connection::open_with_flags(fixture.copy(), config().unwrap()).unwrap();
    assert_eq!(
        rows_in_copy(&copy, "SELECT schema_version::BIGINT FROM copy_state"),
        [["2"]]
    );
}

#[test]
fn errors_name_duckdbs_kind_of_failure_without_quoting_it() {
    let fixture = Fixture::copied();
    let replica = fixture.open();
    let secret = "/home/sam/secret";
    let failure = replica
        .connection
        .execute_batch(&format!("SELECT * FROM read_text('{secret}')"))
        .unwrap_err();
    assert!(failure.to_string().contains(secret), "{failure}");

    let error = ReplicaError::from(failure);

    let mut shown = format!("{error} {error:?}");
    let mut source = error.source();
    while let Some(cause) = source {
        shown.push_str(&format!(" {cause} {cause:?}"));
        source = cause.source();
    }
    assert!(!shown.contains(secret), "{shown}");
    let ReplicaError::DuckDb(error) = error else {
        panic!("{error:?}");
    };
    assert_eq!(error.kind(), "Permission Error");
    assert!(error.description_for_debug_logging().contains(secret));
    let reason = format!("{:?}", RebuildReason::Damaged(error));
    assert!(!reason.contains(secret), "{reason}");
}

#[test]
fn a_copy_that_no_longer_reaches_outside_still_checkpoints_and_spills() {
    let fixture = Fixture::copied();
    let replica = fixture.open();

    replica
        .connection
        .execute_batch(
            "SET threads = 2;
             SET memory_limit = '60MB';
             CREATE TEMP TABLE sorted AS SELECT range AS n FROM range(3000000) ORDER BY hash(n);
             CHECKPOINT;",
        )
        .unwrap();

    let spilled = "SELECT (count(*) > 0)::BIGINT FROM duckdb_temporary_files()";
    assert_eq!(rows_in_copy(&replica.connection, spilled), [["1"]]);
}

#[track_caller]
#[cfg(windows)]
fn assert_waited_for_and_kept<T>(fixture: &Fixture, holder: T) {
    let error = fixture.try_open().unwrap_err();
    assert!(matches!(error, ReplicaError::InUse), "{error:?}");
    drop(holder);

    let opened = fixture.try_open().unwrap();
    assert!(opened.rebuilt.is_none(), "{:?}", opened.rebuilt);
    fixture.assert_same_facts(&opened.replica);
}

/// As a process that is ending may, after it has let go of the lock.
#[cfg(windows)]
#[test]
fn a_copy_that_duckdb_still_holds_is_in_use_rather_than_damaged() {
    let fixture = Fixture::copied();
    let holder = Connection::open_with_flags(fixture.copy(), config().unwrap()).unwrap();

    assert_waited_for_and_kept(&fixture, holder);
}

#[cfg(windows)]
#[test]
fn a_log_that_duckdb_still_holds_is_in_use_rather_than_damaged() {
    use std::os::windows::fs::OpenOptionsExt;

    const SHARE_ONLY_DELETION: u32 = 4;
    let fixture = Fixture::copied();

    for name in ["wal", "wal.checkpoint"] {
        let holder = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(SHARE_ONLY_DELETION)
            .open(fixture.copy().with_added_extension(name))
            .unwrap();

        assert_waited_for_and_kept(&fixture, holder);
    }
}

/// As a backup tool or an indexer might.
#[cfg(windows)]
#[test]
fn a_copy_that_someone_is_reading_is_in_use_rather_than_damaged() {
    use std::os::windows::fs::OpenOptionsExt;

    const SHARE_ONLY_READING: u32 = 1;
    const SHARE_EVERYTHING: u32 = 7;
    let fixture = Fixture::copied();

    for shared in [SHARE_ONLY_READING, SHARE_EVERYTHING] {
        let reader = fs::OpenOptions::new()
            .read(true)
            .share_mode(shared)
            .open(fixture.copy())
            .unwrap();

        assert_waited_for_and_kept(&fixture, reader);
    }
}

#[test]
fn only_one_process_can_have_the_copy_open() {
    let fixture = Fixture::copied();
    let replica = fixture.open();

    assert!(matches!(fixture.try_open(), Err(ReplicaError::InUse)));

    assert!(!rows_in_copy(&replica.connection, "SELECT * FROM message").is_empty());
    drop(replica);
    fixture.open();
}
