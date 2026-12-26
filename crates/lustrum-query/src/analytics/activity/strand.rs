use std::ops::Range;

use lustrum_model::Timestamp;

/// Between two events further apart than this, a thread wasn't working, unless something is known to have been running.
pub const LONGEST_GAP_MS: i64 = 5 * 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Message {
    pub id: i64,
    pub location_id: Option<i64>,
    pub skill_id: Option<i64>,
    pub passes_filter: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// A moment at which something is known to have happened in a strand: a turn of a main thread, or all of a subagent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub at: Timestamp,
    /// Set if a recorded duration of the turn starts or ends here.
    pub duration: Option<Edge>,
    /// Until when something that had begun by now is known to have been running.
    pub runs_until: Option<Timestamp>,
    /// Set if this is a message's own record. Nothing else makes it the owner of what follows.
    pub message: Option<Message>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stretch {
    pub time: Range<Timestamp>,
    /// `None` if the strand has no messages.
    pub owner: Option<Message>,
}

/// Whose work each event is, given the message that each is a record of: the one at or before it, or the next one if
/// there is none.
pub fn owners(records: impl Iterator<Item = Option<Message>> + Clone) -> impl Iterator<Item = Option<Message>> {
    let first = records.clone().flatten().next();
    records.scan(first, |owner, record| {
        *owner = record.or(*owner);
        Some(*owner)
    })
}

/// When a strand was working, given all of its events in order. A stretch ends where the work stops or has a new owner.
pub fn stretches(events: &[Event]) -> Vec<Stretch> {
    debug_assert!(events.is_sorted_by_key(|event| event.at));
    let ends = events.iter().filter(|event| event.duration == Some(Edge::End));
    let recorded_until = ends.map(|event| event.at).max();
    let mut open_durations = 0_i64;
    let mut runs_until = None;
    let mut stretches: Vec<Stretch> = Vec::new();
    let owned = events.iter().zip(owners(events.iter().map(|event| event.message)));
    for ((event, owner), next) in owned.zip(events.iter().skip(1)) {
        match event.duration {
            Some(Edge::Start) => open_durations += 1,
            Some(Edge::End) => open_durations -= 1,
            None => {}
        }
        runs_until = runs_until.max(event.runs_until);

        let is_after_durations = recorded_until.is_none_or(|until| event.at > until);
        let is_short = next.at - event.at <= LONGEST_GAP_MS;
        let is_running = runs_until >= Some(next.at);
        let is_work = open_durations > 0 || (is_after_durations && (is_short || is_running));
        if !is_work || event.at == next.at {
            continue;
        }
        match stretches.last_mut() {
            Some(last) if last.time.end == event.at && last.owner == owner => last.time.end = next.at,
            _ => stretches.push(Stretch {
                time: event.at..next.at,
                owner,
            }),
        }
    }
    stretches
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: i64 = 60_000;

    fn event(minute: i64) -> Event {
        Event {
            at: minute * MINUTE,
            duration: None,
            runs_until: None,
            message: None,
        }
    }

    fn duration(minute: i64, edge: Edge) -> Event {
        Event {
            duration: Some(edge),
            ..event(minute)
        }
    }

    fn call(from: i64, to: i64) -> Event {
        Event {
            runs_until: Some(to * MINUTE),
            ..event(from)
        }
    }

    fn message(id: i64) -> Message {
        Message {
            id,
            location_id: None,
            skill_id: None,
            passes_filter: true,
        }
    }

    fn record(minute: i64, id: i64) -> Event {
        Event {
            message: Some(message(id)),
            ..event(minute)
        }
    }

    /// The minutes at which each stretch starts and ends, and the message that owns it.
    fn worked(events: &[Event]) -> Vec<(i64, i64, Option<i64>)> {
        let stretches = stretches(events).into_iter();
        let in_minutes = |stretch: Stretch| {
            let Range { start, end } = stretch.time;
            (start / MINUTE, end / MINUTE, stretch.owner.map(|message| message.id))
        };
        stretches.map(in_minutes).collect()
    }

    #[test]
    fn a_gap_is_work_up_to_exactly_the_longest() {
        let gap = |length| {
            let next = Event { at: length, ..event(0) };
            stretches(&[event(0), next]).len()
        };
        assert_eq!(gap(LONGEST_GAP_MS), 1);
        assert_eq!(gap(LONGEST_GAP_MS + 1), 0);
    }

    #[test]
    fn up_to_the_end_of_the_last_duration_only_durations_are_work() {
        let events = [
            event(0),
            duration(2, Edge::Start),
            duration(12, Edge::End),
            event(13),
            event(14),
            duration(15, Edge::Start),
            duration(35, Edge::End),
            event(37),
            event(39),
            event(50),
        ];
        assert_eq!(worked(&events), [(2, 12, None), (15, 35, None), (37, 39, None)]);
    }

    #[test]
    fn a_duration_within_another_does_not_end_it() {
        let events = [
            duration(0, Edge::Start),
            duration(10, Edge::Start),
            duration(20, Edge::End),
            duration(40, Edge::End),
        ];
        assert_eq!(worked(&events), [(0, 40, None)]);
    }

    #[test]
    fn a_long_call_fills_a_gap_only_if_it_ran_until_the_end_of_it() {
        assert_eq!(worked(&[call(0, 20), event(20)]), [(0, 20, None)]);
        assert_eq!(worked(&[call(0, 30), event(4), event(30)]), [(0, 30, None)]);
        assert_eq!(worked(&[call(0, 4), event(4), event(20)]), [(0, 4, None)]);
        assert_eq!(worked(&[call(0, 19), event(20)]), []);
    }

    #[test]
    fn work_belongs_to_the_message_at_or_before_it() {
        let events = [record(0, 1), event(2), record(3, 2), event(4), record(6, 1), event(7)];
        assert_eq!(worked(&events), [(0, 3, Some(1)), (3, 6, Some(2)), (6, 7, Some(1))]);
    }

    #[test]
    fn work_before_the_first_message_belongs_to_it() {
        assert_eq!(
            worked(&[event(0), event(2), record(3, 1), record(4, 2), event(5)]),
            [(0, 4, Some(1)), (4, 5, Some(2))]
        );
        assert_eq!(worked(&[event(0), event(2)]), [(0, 2, None)]);
    }

    #[test]
    fn of_the_records_at_one_moment_the_last_owns_what_follows() {
        let events = [record(0, 1), record(2, 1), record(2, 2), event(3)];
        assert_eq!(worked(&events), [(0, 2, Some(1)), (2, 3, Some(2))]);
    }

    #[test]
    fn a_single_event_is_no_work() {
        assert_eq!(worked(&[]), []);
        assert_eq!(worked(&[record(0, 1), event(0)]), []);
    }
}
