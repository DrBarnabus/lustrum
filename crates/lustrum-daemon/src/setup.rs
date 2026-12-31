use std::{
    env,
    io::{self, Write},
    panic,
    path::PathBuf,
    sync::{Mutex, OnceLock, PoisonError},
    thread,
};

use jiff::Timestamp;
use lustrum_log::DailyLog;
use tracing_subscriber::{filter::LevelFilter, fmt::writer::MakeWriterExt};

use crate::{contained::is_contained, platform};

const LOG_LEVEL: &str = "LUSTRUM_LOG";
const PANICKED: u8 = 101;

static DAILY_LOG: OnceLock<Mutex<DailyLog>> = OnceLock::new();

/// Starts the log on standard error, and makes a panic in any thread end the whole process, unless it is
/// [contained](crate::contained::contain).
///
/// Only the place of a panic is logged, because its message can quote what was being read.
pub fn set_up_process() {
    let level = env::var(LOG_LEVEL).ok().and_then(|level| level.parse().ok());
    tracing_subscriber::fmt()
        .with_max_level(level.unwrap_or(LevelFilter::INFO))
        .with_writer(io::stderr.and(|| LogFile))
        // It would report a closed standard error on standard error, and panic.
        .log_internal_errors(false)
        .init();
    panic::set_hook(Box::new(|panic| {
        let place = panic.location().map(ToString::to_string);
        if is_contained() {
            tracing::error!(
                place,
                thread = thread::current().name(),
                "a panic ended what this thread did"
            );
            return;
        }
        tracing::error!(place, thread = thread::current().name(), "lustrumd panicked and stops");
        platform::exit_now(PANICKED)
    }));
}

/// Also logs to files in this folder from now on. Processes that run at the same time need different names.
pub fn log_to_files(folder: PathBuf, name: &str) {
    let _ = DAILY_LOG.set(Mutex::new(DailyLog::new(folder, name)));
}

struct LogFile;

impl Write for LogFile {
    fn write(&mut self, text: &[u8]) -> io::Result<usize> {
        let Some(log) = DAILY_LOG.get() else {
            return Ok(text.len());
        };
        let now = Timestamp::now();
        // The lock must be released before the problem is logged, because that comes back here.
        let (written, problem) = log.lock().unwrap_or_else(PoisonError::into_inner).write(text, now);
        if let Some(problem) = problem {
            tracing::warn!("{problem}");
        }
        written.map(|()| text.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
