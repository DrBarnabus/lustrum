//! When to look for something on the network again without being asked.

use std::time::Duration;

use lustrum_model::Timestamp;

pub const TIME_AFTER_SUCCESS: Duration = Duration::from_hours(24);
pub const TIME_AFTER_FAILURE: Duration = Duration::from_hours(1);

/// From looking whether that is due until looking again. Time passes unnoticed in a machine that is asleep, and nobody
/// says when `config.toml` can be relied on again.
pub const LONGEST_WAIT: Duration = if cfg!(test) {
    Duration::from_millis(20)
} else {
    Duration::from_mins(1)
};

/// What is left at `now` of a pause that began at `since`.
pub fn time_left(since: Timestamp, pause: Duration, now: Timestamp) -> Duration {
    // A time that is still to come was noted before the clock was set back, and could be years away.
    let waited = u64::try_from(now.saturating_sub(since)).map_or(Duration::MAX, Duration::from_millis);
    pause.saturating_sub(waited)
}
