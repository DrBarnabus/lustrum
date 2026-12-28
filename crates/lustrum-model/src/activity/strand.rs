use std::{iter, ops::Range};

use crate::{Outcome, Timestamp, ToolKind};

/// Between two events further apart than this, a thread wasn't working, unless something is known to have been running.
pub const LONGEST_GAP_MS: i64 = 5 * 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    Start,
    End,
}

/// A moment at which something is known to have happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Event<M> {
    at: Timestamp,
    /// Set if a recorded duration of the turn starts or ends here.
    duration: Option<Edge>,
    /// Until when something that had begun by now is known to have been running.
    runs_until: Option<Timestamp>,
    /// Set if this is a message's own record. Nothing else makes it the owner of what follows.
    message: Option<M>,
    is_first_record: bool,
}

impl<M> Event<M> {
    fn at(at: Timestamp) -> Self {
        Self {
            at,
            duration: None,
            runs_until: None,
            message: None,
            is_first_record: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stretch<M> {
    pub time: Range<Timestamp>,
    /// `None` if the strand has no messages.
    pub owner: Option<M>,
}

/// What a main thread did in one turn, or all that it did outside its turns, or all that a subagent ever did.
#[derive(Debug, Clone)]
pub struct Strand<M> {
    turn_started_at: Option<Timestamp>,
    durations: Vec<Range<Timestamp>>,
    events: Vec<Event<M>>,
}

impl<M> Default for Strand<M> {
    fn default() -> Self {
        Self {
            turn_started_at: None,
            durations: Vec::new(),
            events: Vec::new(),
        }
    }
}

/// Facts can be added in any order.
impl<M: Copy + Ord> Strand<M> {
    pub fn add_turn(&mut self, started_at: Timestamp) {
        self.turn_started_at = Some(started_at);
        self.events.push(Event::at(started_at));
    }

    /// One that was recorded for the turn. Those of subagents don't count, so they must not be added.
    pub fn add_duration(&mut self, ended_at: Timestamp, duration_ms: i64) {
        self.durations.push(ended_at.saturating_sub(duration_ms)..ended_at);
    }

    /// Of messages with a record at the same moment, the greatest owns what follows.
    pub fn add_message(&mut self, message: M, first_record_at: Timestamp, last_record_at: Timestamp) {
        for at in [first_record_at, last_record_at] {
            self.events.push(Event {
                runs_until: Some(last_record_at),
                message: Some(message),
                is_first_record: at == first_record_at,
                ..Event::at(at)
            });
        }
    }

    /// See [`has_run_throughout`].
    pub fn add_tool_call(&mut self, started_at: Timestamp, ended_at: Option<Timestamp>, has_run_throughout: bool) {
        let runs_until = ended_at.filter(|_| has_run_throughout);
        for at in iter::once(started_at).chain(ended_at) {
            self.events.push(Event {
                runs_until,
                ..Event::at(at)
            });
        }
    }

    /// Only for a subagent, because a compaction doesn't say which turn it was in.
    pub fn add_compaction(&mut self, occurred_at: Timestamp) {
        self.events.push(Event::at(occurred_at));
    }

    /// When it was working. A stretch ends where the work stops or has a new owner. Leaves nothing in the strand, so that
    /// it can be used for the next one.
    pub fn finish(&mut self) -> Vec<Stretch<M>> {
        let starts_at = self.turn_started_at.take().unwrap_or(Timestamp::MIN);
        for duration in self.durations.drain(..).filter(|duration| duration.end > starts_at) {
            for (at, edge) in [(duration.start.max(starts_at), Edge::Start), (duration.end, Edge::End)] {
                self.events.push(Event {
                    duration: Some(edge),
                    ..Event::at(at)
                });
            }
        }
        // Of the records at one moment, a message's first comes last, so that what follows belongs to it.
        self.events
            .sort_unstable_by_key(|event| (event.at, event.is_first_record, event.message));
        let stretches = stretches(&self.events);
        self.events.clear();
        stretches
    }
}

/// Whether a tool call is known to have been running from its start to its end.
pub fn has_run_throughout(kind: ToolKind, has_exact_start: bool, outcome: Option<Outcome>) -> bool {
    has_exact_start && outcome.is_some_and(Outcome::has_run) && !kind.waits_for_others()
}

/// Whose work each event is, given the message that each is a record of: the one at or before it, or the next one if
/// there is none.
pub fn owners<M: Copy>(records: impl Iterator<Item = Option<M>> + Clone) -> impl Iterator<Item = Option<M>> {
    let first = records.clone().flatten().next();
    records.scan(first, |owner, record| {
        *owner = record.or(*owner);
        Some(*owner)
    })
}

fn stretches<M: Copy + PartialEq>(events: &[Event<M>]) -> Vec<Stretch<M>> {
    let ends = events.iter().filter(|event| event.duration == Some(Edge::End));
    let recorded_until = ends.map(|event| event.at).max();
    let mut open_durations = 0_i64;
    let mut runs_until = None;
    let mut stretches: Vec<Stretch<M>> = Vec::new();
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

    fn event(minute: i64) -> Event<i64> {
        Event::at(minute * MINUTE)
    }

    fn duration(minute: i64, edge: Edge) -> Event<i64> {
        Event {
            duration: Some(edge),
            ..event(minute)
        }
    }

    fn call(from: i64, to: i64) -> Event<i64> {
        Event {
            runs_until: Some(to * MINUTE),
            ..event(from)
        }
    }

    fn record(minute: i64, id: i64) -> Event<i64> {
        Event {
            message: Some(id),
            ..event(minute)
        }
    }

    /// The minutes at which each stretch starts and ends, and the message that owns it.
    fn worked(events: &[Event<i64>]) -> Vec<(i64, i64, Option<i64>)> {
        in_minutes(stretches(events))
    }

    fn in_minutes(stretches: Vec<Stretch<i64>>) -> Vec<(i64, i64, Option<i64>)> {
        let stretches = stretches.into_iter();
        stretches
            .map(|Stretch { time, owner }| (time.start / MINUTE, time.end / MINUTE, owner))
            .collect()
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
    fn the_order_in_which_facts_are_added_makes_no_difference() {
        let facts: [fn(&mut Strand<i64>); 5] = [
            |strand| strand.add_turn(0),
            |strand| strand.add_message(1, MINUTE, 2 * MINUTE),
            |strand| strand.add_message(2, 2 * MINUTE, 2 * MINUTE),
            |strand| strand.add_tool_call(2 * MINUTE, Some(20 * MINUTE), true),
            |strand| strand.add_message(3, 21 * MINUTE, 22 * MINUTE),
        ];
        let expected = [(0, 2, Some(1)), (2, 21, Some(2)), (21, 22, Some(3))];
        let mut strand = Strand::default();
        for first in 0..facts.len() {
            for add in facts.iter().cycle().skip(first).take(facts.len()) {
                add(&mut strand);
            }
            assert_eq!(in_minutes(strand.finish()), expected, "{first}");
        }
    }

    #[test]
    fn a_message_that_begins_as_another_ends_owns_what_follows_whichever_is_greater() {
        for (first, second) in [(1, 2), (2, 1)] {
            let mut strand = Strand::default();
            strand.add_message(first, 0, 2 * MINUTE);
            strand.add_message(second, 2 * MINUTE, 3 * MINUTE);
            assert_eq!(in_minutes(strand.finish()), [(0, 2, Some(first)), (2, 3, Some(second))]);
        }
    }

    #[test]
    fn a_duration_counts_only_from_the_start_of_its_turn() {
        let worked = |started_at: Option<i64>, ended_at: i64| {
            let mut strand = Strand::<i64>::default();
            strand.add_duration(ended_at * MINUTE, 30 * MINUTE);
            if let Some(started_at) = started_at {
                strand.add_turn(started_at * MINUTE);
            }
            in_minutes(strand.finish())
        };
        assert_eq!(worked(Some(10), 35), [(10, 35, None)]);
        assert_eq!(worked(Some(1), 35), [(5, 35, None)]);
        assert_eq!(worked(None, 35), [(5, 35, None)]);
        assert_eq!(worked(Some(35), 35), []);
    }

    #[test]
    fn only_a_call_that_ran_from_an_exact_start_and_waited_for_nobody_ran_throughout() {
        let shell = |has_exact_start, outcome| has_run_throughout(ToolKind::Shell, has_exact_start, outcome);
        assert!(shell(true, Some(Outcome::Succeeded)) && shell(true, Some(Outcome::Failed)));
        assert!(!shell(true, Some(Outcome::Denied)) && !shell(true, None));
        assert!(!shell(false, Some(Outcome::Succeeded)));
        let waiting = ToolKind::ALL
            .iter()
            .filter(|kind| !has_run_throughout(**kind, true, Some(Outcome::Succeeded)));
        assert_eq!(waiting.collect::<Vec<_>>(), [&ToolKind::Question, &ToolKind::Subagent]);
    }

    #[test]
    fn a_single_event_is_no_work() {
        assert_eq!(worked(&[]), []);
        assert_eq!(worked(&[record(0, 1), event(0)]), []);
    }
}
