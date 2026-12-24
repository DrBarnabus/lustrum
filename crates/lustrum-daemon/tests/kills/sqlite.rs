use std::{fs, ops::Range, time::SystemTime};

use lustrum_daemon::DataFolder;

/// Where SQLite's shared memory says how much of its log has been copied into the database, and how much a checkpoint
/// set out to copy: `nBackfill` and `nBackfillAttempted` in <https://www.sqlite.org/walformat.html>.
const COPIED: Range<usize> = 96..100;
const ATTEMPTED: Range<usize> = 128..132;

/// Only a checkpoint writes to the database itself. Everything else goes to the log.
pub fn last_checkpointed(folder: &DataFolder) -> SystemTime {
    fs::metadata(folder.database()).unwrap().modified().unwrap()
}

/// Recovering the log sets the second number too, so a checkpoint must also have begun since `last_checkpointed`.
pub fn has_unfinished_checkpoint(folder: &DataFolder, last_checkpointed: SystemTime) -> bool {
    let Ok(memory) = fs::read(folder.database().with_extension("db-shm")) else {
        return false;
    };
    let number = |place: Range<usize>| {
        let bytes = memory.get(place)?;
        Some(u32::from_ne_bytes(bytes.try_into().unwrap()))
    };
    number(COPIED) < number(ATTEMPTED) && self::last_checkpointed(folder) != last_checkpointed
}
