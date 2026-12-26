//! The first import as a user gets it, by the real `lustrumd`.

use std::{
    collections::HashMap,
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use lustrum_daemon::DataFolder;
use lustrum_model::Source;
use rusqlite::{Connection, OpenFlags};

use super::{interruption::Interruption, transcripts::Transcripts};
use crate::{
    dataset::empty_folder,
    error::Error,
    lustrumd::Lustrumd,
    memory::{self, Watched},
};

/// Also how much later than it was stored the last transcript can be noticed.
const TIME_BETWEEN_LOOKS: Duration = Duration::from_millis(10);
/// How long nothing may be stored before the transcripts that are still missing are looked for on the disk.
const QUIET: Duration = Duration::from_secs(1);
const PATIENCE: Duration = Duration::from_mins(10);

pub struct Whole {
    /// From starting the process until the last transcript was stored.
    pub time: Duration,
    pub events: u32,
    pub used: Watched,
}

pub fn import(
    program: &Path,
    home: &Path,
    source: &Source,
    transcripts: &Transcripts,
    interruption: &Interruption,
) -> Result<Whole, Error> {
    fs::write(empty_folder(home)?.join("config.toml"), configuration(source)?)?;
    let database = DataFolder::new(home.join("data")).database();

    let started = Instant::now();
    let mut lustrumd = Lustrumd::start(program, home)?;
    let id = lustrumd.id();
    let (stored, used) = memory::watch(
        || Some(id),
        || {
            let database = open(&database)?;
            let stored_at = wait_until_stored(&database, transcripts, || {
                interruption.check()?;
                lustrumd.has_stopped()
            })?;
            Ok((stored_at, count_events(&database)?))
        },
    )?;
    let (stored_at, events) = stored;
    Ok(Whole {
        time: stored_at.duration_since(started),
        events,
        used,
    })
}

/// Escaped as JSON, a string means the same in TOML.
fn configuration(source: &Source) -> Result<String, Error> {
    let [name, path] = [&source.name, &source.path].map(serde_json::to_string);
    Ok(format!("[[source]]\nname = {}\npath = {}\n", name?, path?))
}

pub fn open(database: &Path) -> Result<Connection, Error> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    Ok(Connection::open_with_flags(database, flags)?)
}

/// Says when the last of them was. The first time that a transcript is stored, it is stored as a whole, up to where it
/// ended when it was opened. One that grows meanwhile is therefore not waited for again, and one that is deleted
/// before it was read isn't waited for at all.
fn wait_until_stored(
    database: &Connection,
    transcripts: &Transcripts,
    mut has_stopped: impl FnMut() -> Result<bool, Error>,
) -> Result<Instant, Error> {
    let all = transcripts.all().iter();
    let mut missing: HashMap<_, _> = all.map(|transcript| (transcript.item.as_str(), transcript)).collect();
    // Rows are never deleted, and IDs are given out in turn.
    let mut new_items = database.prepare("SELECT id, name FROM source_item WHERE id > ?1 ORDER BY id")?;
    let mut last_id = 0;
    let started = Instant::now();
    let mut stored_at = started;
    let mut quiet_since = started;
    while !missing.is_empty() {
        let mut rows = new_items.query([last_id])?;
        let mut has_stored = false;
        while let Some(row) = rows.next()? {
            last_id = row.get(0)?;
            let item: String = row.get(1)?;
            has_stored |= missing.remove(item.as_str()).is_some();
        }
        // A reader that isn't done keeps SQLite from starting its log again.
        drop(rows);
        let now = Instant::now();
        if has_stored {
            stored_at = now;
            quiet_since = now;
        } else if now.duration_since(quiet_since) >= QUIET {
            missing.retain(|_, transcript| transcript.exists());
            quiet_since = now;
        }
        if has_stopped()? {
            return Err(Error::Unexpected("lustrumd stopped during the import"));
        }
        if started.elapsed() > PATIENCE {
            return Err(Error::Unexpected(
                "lustrumd didn't store every transcript in 10 minutes",
            ));
        }
        thread::sleep(TIME_BETWEEN_LOOKS);
    }
    Ok(stored_at)
}

/// Client requests are no messages. A tool call has no message until the call itself has been read, and may only be known
/// from its result.
fn count_events(database: &Connection) -> Result<u32, Error> {
    let query = "SELECT (SELECT count(*) FROM message WHERE purpose IS NULL)
                 + (SELECT count(message_id) FROM tool_call)";
    Ok(database.query_row(query, [], |row| row.get(0))?)
}
