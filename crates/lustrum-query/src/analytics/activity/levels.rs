use std::ops::Range;

use lustrum_model::{ActivityHeatmap, Timestamp};

use super::ranges::length;
use crate::{QueryError, analytics::calendar::Calendar};

/// A stretch of time during which the same number of sessions was active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Level {
    pub starts_at: Timestamp,
    pub ends_at: Timestamp,
    pub sessions: u64,
}

/// Takes when each session was active. None of the ranges of one session may touch.
pub fn levels(active: impl Iterator<Item = Range<Timestamp>>) -> Vec<Level> {
    let mut changes: Vec<_> = active
        .flat_map(|range| [(range.start, true), (range.end, false)])
        .collect();
    changes.sort_unstable();
    let mut sessions = 0_u64;
    let mut levels = Vec::new();
    for pair in changes.windows(2) {
        let &[(starts_at, is_start), (ends_at, _)] = pair else {
            continue;
        };
        sessions = if is_start { sessions + 1 } else { sessions - 1 };
        if sessions > 0 && starts_at < ends_at {
            levels.push(Level {
                starts_at,
                ends_at,
                sessions,
            });
        }
    }
    levels
}

pub fn active_ms(levels: &[Level], range: &Range<Timestamp>) -> u64 {
    levels
        .iter()
        .map(|level| length(&(level.starts_at.max(range.start)..level.ends_at.min(range.end))))
        .sum()
}

fn split(levels: &[Level], starts: &[Timestamp], mut visit: impl FnMut(usize, Level)) {
    for level in levels {
        let first = starts
            .partition_point(|&start| start <= level.starts_at)
            .saturating_sub(1);
        for (bucket, &start) in starts.iter().enumerate().skip(first) {
            if start >= level.ends_at {
                break;
            }
            let next = starts.get(bucket + 1).copied().unwrap_or(Timestamp::MAX);
            let part = Level {
                starts_at: level.starts_at.max(start),
                ends_at: level.ends_at.min(next),
                sessions: level.sessions,
            };
            if part.starts_at < part.ends_at {
                visit(bucket, part);
            }
        }
    }
}

pub fn active_ms_by_bucket(levels: &[Level], starts: &[Timestamp]) -> Vec<u64> {
    let mut active_ms = vec![0; starts.len()];
    split(levels, starts, |bucket, part| {
        if let Some(active_ms) = active_ms.get_mut(bucket) {
            *active_ms += length(&(part.starts_at..part.ends_at));
        }
    });
    active_ms
}

pub fn peaks(levels: &[Level], starts: &[Timestamp]) -> Vec<u64> {
    let mut peaks = vec![0; starts.len()];
    split(levels, starts, |bucket, part| {
        if let Some(peak) = peaks.get_mut(bucket) {
            *peak = part.sessions.max(*peak);
        }
    });
    peaks
}

pub fn heatmap(levels: &[Level], range: &Range<Timestamp>, calendar: &Calendar) -> Result<ActivityHeatmap, QueryError> {
    let mut heatmap = ActivityHeatmap::default();
    for level in levels {
        let mut at = level.starts_at.max(range.start);
        while at < level.ends_at {
            let hour = calendar.local_hour(at)?;
            let until = hour.ends_at.min(level.ends_at);
            let day = heatmap.active_ms.get_mut(hour.weekday);
            if let Some(active_ms) = day.and_then(|day| day.get_mut(hour.hour)) {
                *active_ms += length(&(at..until));
            }
            at = until;
        }
    }
    Ok(heatmap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_ends_when_a_session_starts_or_stops() {
        let level = |starts_at, ends_at, sessions| Level {
            starts_at,
            ends_at,
            sessions,
        };
        assert_eq!(
            levels([0..20, 10..30, 30..40, 50..60].into_iter()),
            [
                level(0, 10, 1),
                level(10, 20, 2),
                level(20, 30, 1),
                level(30, 40, 1),
                level(50, 60, 1)
            ]
        );
    }
}
