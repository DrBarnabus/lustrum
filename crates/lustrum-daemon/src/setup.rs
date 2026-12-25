use std::{env, io, panic, thread};

use tracing_subscriber::filter::LevelFilter;

use crate::platform;

const LOG_LEVEL: &str = "LUSTRUM_LOG";
const PANICKED: u8 = 101;

/// Starts the log on standard error, and makes a panic in any thread end the whole process.
///
/// Only the place of a panic is logged, because its message can quote what was being read.
pub fn set_up_process() {
    let level = env::var(LOG_LEVEL).ok().and_then(|level| level.parse().ok());
    tracing_subscriber::fmt()
        .with_max_level(level.unwrap_or(LevelFilter::INFO))
        .with_writer(io::stderr)
        // It would report a closed standard error on standard error, and panic.
        .log_internal_errors(false)
        .init();
    panic::set_hook(Box::new(|panic| {
        let place = panic.location().map(ToString::to_string);
        tracing::error!(place, thread = thread::current().name(), "lustrumd panicked and stops");
        platform::exit_now(PANICKED)
    }));
}
