//! What the rows of the activity say, and those of the threads that are at work.

use std::borrow::Cow;

use jiff::tz::TimeZone;
use lustrum_format::{count, duration, one_line};
use lustrum_model::{
    CompactionDetail, LiveEvent, LiveEventKind, LiveSession, LiveState, Outcome, StartedBy, ThreadAtWork, ThreadId,
    Timestamp, ToolCallDetail, TurnDetail,
};

use crate::{
    running::{counting, seconds_since},
    timeline::{Selection, clock, type_name},
    wording::NOT_KNOWN,
};

const MAIN_THREAD: &str = "Main thread";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub time: String,
    pub what: String,
    /// What it was done with, or to.
    pub detail: Option<String>,
    /// The type of the subagent that did it.
    pub by: Option<String>,
    pub is_turn: bool,
    pub outcome: Option<Outcome>,
    pub took: Option<Took>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Took {
    pub text: String,
    /// Still counting.
    pub is_running: bool,
}

/// What of a session decides which of its events still go on.
#[derive(Debug, Default)]
pub struct Work {
    pub threads: Vec<ThreadAtWork>,
    pub is_waiting: bool,
    /// The latest turn as it was when the main thread last wasn't at work. Once something begins after it, the main thread
    /// is at work again before there is a newer turn.
    over: Option<LiveEvent>,
}

impl Work {
    pub fn follow(&mut self, session: &LiveSession, events: &[LiveEvent]) {
        self.threads.clone_from(&session.at_work.first);
        self.is_waiting = session.state == Some(LiveState::Waiting);
        if !self.has_main() {
            self.over = latest_turn(events).cloned();
        }
    }

    pub fn is_of(&self, session: &LiveSession) -> bool {
        self.threads == session.at_work.first && self.is_waiting == (session.state == Some(LiveState::Waiting))
    }

    /// Nobody is at work in a session that has ended.
    pub fn end(&mut self, events: &[LiveEvent]) {
        *self = Self {
            over: latest_turn(events).cloned(),
            ..Self::default()
        };
    }

    fn has_main(&self) -> bool {
        self.threads.iter().any(|thread| thread.thread == ThreadId::Main)
    }

    fn is_open_turn(&self, event: &LiveEvent, events: &[LiveEvent]) -> bool {
        self.has_main() && self.over.as_ref() != Some(event) && latest_turn(events) == Some(event)
    }

    /// The open call of a thread is the first of those that are open. An older one without an end was given up.
    fn is_open_call(&self, thread: &ThreadId, call: &ToolCallDetail) -> bool {
        let at_work = self.threads.iter().find(|at_work| at_work.thread == *thread);
        let first = at_work.and_then(|at_work| at_work.open_call.as_ref());
        call.outcome.is_none() && first.is_some_and(|first| call.started_at >= first.started_at)
    }

    /// Whether anything is there whose time counts on.
    pub fn is_counting(&self, events: &[LiveEvent]) -> bool {
        let has_call = self.threads.iter().any(|thread| thread.open_call.is_some());
        (has_call && !self.is_waiting) || latest_turn(events).is_some_and(|turn| self.is_open_turn(turn, events))
    }
}

fn latest_turn(events: &[LiveEvent]) -> Option<&LiveEvent> {
    let mut turns = events.iter().rev();
    turns.find(|event| matches!(event.event, LiveEventKind::Turn(_)))
}

fn between(started_at: Timestamp, ended_at: Timestamp) -> String {
    duration(u64::try_from(ended_at - started_at).unwrap_or(0))
}

impl Row {
    pub fn new(event: &LiveEvent, events: &[LiveEvent], work: &Work, now: Timestamp, zone: &TimeZone) -> Self {
        let own_type = || type_name(event.subagent_type.as_deref()).into_owned();
        let row = |what: &str| Self {
            time: event
                .began_at()
                .map_or_else(String::new, |at| clock(at, zone, "%H:%M:%S")),
            what: what.to_owned(),
            detail: None,
            by: (event.thread != ThreadId::Main).then(own_type),
            is_turn: false,
            outcome: None,
            took: None,
        };
        let took = |text| {
            Some(Took {
                text,
                is_running: false,
            })
        };
        let counting = |started_at| Took {
            text: counting(seconds_since(started_at, now)),
            is_running: true,
        };
        match &event.event {
            LiveEventKind::Turn(turn) => Self {
                is_turn: true,
                took: match (turn.started_at, turn.ended_at) {
                    (Some(started_at), _) if work.is_open_turn(event, events) => {
                        took(format!("{} so far", counting(started_at).text))
                    }
                    (Some(started_at), Some(ended_at)) => took(between(started_at, ended_at)),
                    _ => None,
                },
                ..row(&started_by(turn))
            },
            LiveEventKind::ToolCall(call) => Self {
                detail: descriptor(call),
                outcome: call.outcome.filter(|outcome| *outcome != Outcome::Succeeded),
                took: match call.elapsed_ms() {
                    Some(elapsed) => took(duration(elapsed)),
                    None if work.is_open_call(&event.thread, call) && !work.is_waiting => {
                        Some(counting(call.started_at))
                    }
                    None => None,
                },
                ..row(&one_line(&call.tool))
            },
            LiveEventKind::Compaction(compaction) => Self {
                detail: sizes(compaction),
                took: compaction.duration_ms.and_then(|elapsed| took(duration(elapsed))),
                ..row("Compaction")
            },
            LiveEventKind::SubagentStarted { .. } => Self {
                detail: Some(own_type()),
                by: None,
                ..row("Subagent started")
            },
            LiveEventKind::SubagentEnded { started_at, ended_at } => Self {
                detail: Some(own_type()),
                by: None,
                took: started_at.and_then(|started_at| took(between(started_at, *ended_at))),
                ..row("Subagent ended")
            },
        }
    }

    /// Without a time that still counts, because a screen reader reads the name of the current row out again.
    pub fn spoken(&self) -> String {
        let what = match (&self.detail, self.is_turn) {
            (Some(detail), _) => format!("{} {detail}", self.what),
            (None, _) => self.what.clone(),
        };
        let took = self.took.as_ref().filter(|took| !took.is_running && !self.is_turn);
        let parts = [
            Some(what),
            self.by.as_ref().map(|by| format!("in {by}")),
            self.outcome.map(|outcome| outcome_word(outcome).to_owned()),
            took.map(|took| took.text.clone()),
            Some(self.time.clone()).filter(|time| !time.is_empty()),
        ];
        parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
    }
}

pub fn outcome_word(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Succeeded => "Succeeded",
        Outcome::Failed => "Failed",
        Outcome::Denied => "Denied",
    }
}

fn started_by(turn: &TurnDetail) -> String {
    let by = match turn.started_by {
        None => return "Turn".to_owned(),
        Some(StartedBy::Person) => "by you",
        Some(StartedBy::Sdk) => "by a program",
        Some(StartedBy::Task) => "by a background task",
        Some(StartedBy::Agent) => "by another agent",
        Some(StartedBy::Schedule) => "by a schedule",
        Some(StartedBy::Client) => "by the client",
    };
    format!("Turn, started {by}")
}

fn descriptor(call: &ToolCallDetail) -> Option<String> {
    call.descriptor.as_deref().map(|text| one_line(text).into_owned())
}

fn sizes(compaction: &CompactionDetail) -> Option<String> {
    match (compaction.tokens_before, compaction.tokens_after) {
        (Some(before), Some(after)) => Some(format!("{} to {}", count(before), count(after))),
        (Some(before), None) => Some(format!("from {}", count(before))),
        (None, Some(after)) => Some(format!("to {}", count(after))),
        (None, None) => None,
    }
}

/// Everything that is known of an event, for hover text.
pub fn details(event: &LiveEvent, zone: &TimeZone) -> (String, Vec<(&'static str, String)>) {
    let at = |at| clock(at, zone, "%a %-d %b, %H:%M:%S");
    let thread = thread_name(&event.thread, event.subagent_type.as_deref()).into_owned();
    let mut details = vec![("Thread", thread)];
    let title = match &event.event {
        LiveEventKind::Turn(turn) => {
            details.extend(turn.started_at.map(|started| ("Started", at(started))));
            started_by(turn)
        }
        LiveEventKind::ToolCall(call) => {
            details.push(("Started", at(call.started_at)));
            let took = match (call.elapsed_ms(), call.outcome) {
                (Some(elapsed), _) if call.has_exact_start => duration(elapsed),
                (Some(elapsed), _) => format!("{}, may include waiting", duration(elapsed)),
                (None, Some(Outcome::Denied)) => "Never ran".to_owned(),
                (None, Some(_)) => "No end recorded".to_owned(),
                (None, None) => "Not finished".to_owned(),
            };
            details.push(("Took", took));
            let bad = call.outcome.filter(|outcome| *outcome != Outcome::Succeeded);
            details.extend(bad.map(|outcome| ("Outcome", outcome_word(outcome).to_owned())));
            let tool = one_line(&call.tool).into_owned();
            descriptor(call).map_or_else(|| tool.clone(), |descriptor| format!("{tool}, {descriptor}"))
        }
        LiveEventKind::Compaction(compaction) => {
            let tokens = |tokens: Option<u64>| tokens.map_or_else(|| NOT_KNOWN.to_owned(), count);
            details.push(("At", at(compaction.occurred_at)));
            details.push(("Context before", tokens(compaction.tokens_before)));
            details.push(("After", tokens(compaction.tokens_after)));
            details.extend(compaction.duration_ms.map(|elapsed| ("Took", duration(elapsed))));
            let by = compaction.triggered_by.as_deref();
            details.extend(by.map(|by| ("Triggered by", one_line(by).into_owned())));
            "Compaction".to_owned()
        }
        LiveEventKind::SubagentStarted { started_at } => {
            details.push(("Started", at(*started_at)));
            "Subagent started".to_owned()
        }
        LiveEventKind::SubagentEnded { started_at, ended_at } => {
            details.extend(started_at.map(|started| ("Started", at(started))));
            details.push(("Ended", at(*ended_at)));
            "Subagent ended".to_owned()
        }
    };
    (title, details)
}

/// Where an event is in the timeline of its session.
pub fn place(event: &LiveEvent) -> Selection {
    let thread = event.thread.clone();
    match &event.event {
        LiveEventKind::Turn(TurnDetail {
            id,
            started_at: Some(started_at),
            ..
        }) => Selection::Message {
            thread,
            id: id.clone(),
            occurred_at: *started_at,
        },
        LiveEventKind::ToolCall(call) => Selection::Call {
            thread,
            id: call.id.clone(),
            started_at: call.started_at,
        },
        LiveEventKind::Compaction(compaction) => Selection::Compaction {
            thread,
            id: compaction.id.clone(),
            occurred_at: compaction.occurred_at,
        },
        LiveEventKind::Turn(_) | LiveEventKind::SubagentStarted { .. } | LiveEventKind::SubagentEnded { .. } => {
            Selection::Thread(thread)
        }
    }
}

/// A thread at work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtWork {
    pub thread: String,
    /// `None` between calls.
    pub call: Option<(String, Option<String>)>,
    pub time: Option<String>,
}

impl AtWork {
    pub fn new(at_work: &ThreadAtWork, is_waiting: bool, now: Timestamp) -> Self {
        let call = at_work.open_call.as_ref();
        Self {
            thread: thread_name(&at_work.thread, at_work.subagent_type.as_deref()).into_owned(),
            call: call.map(|call| (one_line(&call.tool).into_owned(), descriptor(call))),
            time: call
                .filter(|_| !is_waiting)
                .map(|call| counting(seconds_since(call.started_at, now))),
        }
    }

    pub fn spoken(&self) -> String {
        let doing = match &self.call {
            Some((tool, Some(descriptor))) => format!("{tool} {descriptor}"),
            Some((tool, None)) => tool.clone(),
            None => BETWEEN_CALLS.to_owned(),
        };
        format!("{}, {doing}", self.thread)
    }
}

pub const BETWEEN_CALLS: &str = "Between calls";

fn thread_name<'a>(thread: &ThreadId, subagent_type: Option<&'a str>) -> Cow<'a, str> {
    match thread {
        ThreadId::Main => MAIN_THREAD.into(),
        ThreadId::Subagent(_) => type_name(subagent_type),
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::FirstOf;

    use super::{super::super::testing::*, *};
    use crate::running::testing::session;

    const NOON: Timestamp = 1_798_545_600_000;
    const SECOND: Timestamp = 1000;

    fn thread(thread: ThreadId, open_call: Option<ToolCallDetail>) -> ThreadAtWork {
        ThreadAtWork {
            subagent_type: (thread != ThreadId::Main).then(|| "Explore".to_owned()),
            thread,
            open_call,
        }
    }

    fn pear() -> ThreadId {
        ThreadId::Subagent("pear".to_owned())
    }

    fn work(state: LiveState, threads: Vec<ThreadAtWork>, events: &[LiveEvent]) -> Work {
        let mut work = Work::default();
        follow(&mut work, state, threads, events);
        work
    }

    fn follow(work: &mut Work, state: LiveState, threads: Vec<ThreadAtWork>, events: &[LiveEvent]) {
        let session = LiveSession {
            at_work: FirstOf::new(threads.into_iter()),
            ..session("a", Some(state), 0)
        };
        work.follow(&session, events);
    }

    fn row(event: &LiveEvent, events: &[LiveEvent], work: &Work) -> Row {
        Row::new(event, events, work, NOON + 72 * SECOND + 300, &TimeZone::UTC)
    }

    fn took(row: &Row) -> Option<(&str, bool)> {
        row.took.as_ref().map(|took| (took.text.as_str(), took.is_running))
    }

    #[test]
    fn a_call_says_what_it_did_who_made_it_and_how_it_ended() {
        let idle = Work::default();
        let done = call("test", NOON, Some(NOON + 41_200));
        let shown = row(&done, &[], &idle);
        assert_eq!(took(&shown), Some(("41.2s", false)));
        assert_eq!(shown.spoken(), "Bash cargo test, 41.2s, 12:00:00");

        let failed = with_outcome(of_subagent("pear", done.clone()), Outcome::Failed);
        let shown = row(&failed, &[], &idle);
        assert_eq!(
            shown.spoken(),
            "Bash cargo test, in general-purpose, Failed, 41.2s, 12:00:00"
        );
        let denied = with_outcome(done, Outcome::Denied);
        let shown = row(&denied, &[], &idle);
        assert_eq!((shown.outcome, took(&shown)), (Some(Outcome::Denied), None));
    }

    fn with_outcome(mut event: LiveEvent, outcome: Outcome) -> LiveEvent {
        if let LiveEventKind::ToolCall(call) = &mut event.event {
            call.outcome = Some(outcome);
        }
        event
    }

    #[test]
    fn only_an_open_call_counts_and_none_while_the_session_waits() {
        let events = [
            call("given-up", NOON - SECOND, None),
            call("first", NOON, None),
            call("beside-it", NOON + SECOND, None),
            of_subagent("pear", call("other", NOON, None)),
        ];
        let threads = || {
            vec![
                thread(ThreadId::Main, Some(detail("first", NOON, None))),
                thread(pear(), None),
            ]
        };
        let busy = work(LiveState::Busy, threads(), &events);
        let times: Vec<_> = events.iter().map(|event| row(event, &events, &busy).took).collect();
        let times: Vec<_> = times
            .iter()
            .map(|took| took.as_ref().map(|took| took.text.as_str()))
            .collect();
        assert_eq!(times, [None, Some("1m 12s"), Some("1m 11s"), None]);
        assert!(busy.is_counting(&events));

        let waiting = work(LiveState::Waiting, threads(), &events);
        assert!(events.iter().all(|event| row(event, &events, &waiting).took.is_none()));
        assert!(!waiting.is_counting(&events));
    }

    #[test]
    fn a_session_that_begins_to_wait_or_whose_threads_change_has_other_work() {
        let session = |state, open_call| LiveSession {
            at_work: FirstOf::new([thread(ThreadId::Main, open_call)].into_iter()),
            ..session("a", Some(state), 0)
        };
        let in_call = || Some(detail("test", NOON, None));
        let busy = session(LiveState::Busy, in_call());
        let mut work = Work::default();
        work.follow(&busy, &[]);
        assert!(work.is_of(&busy));
        assert!(!work.is_of(&session(LiveState::Waiting, in_call())));
        assert!(!work.is_of(&session(LiveState::Busy, None)));
    }

    #[test]
    fn the_latest_turn_goes_on_while_the_main_thread_is_at_work() {
        let main = || vec![thread(ThreadId::Main, None)];
        let events = [
            turn("one", NOON - 90 * SECOND, NOON - 80 * SECOND),
            turn("two", NOON, NOON + SECOND),
        ];
        let mut work = work(LiveState::Busy, main(), &events);
        assert_eq!(took(&row(&events[0], &events, &work)), Some(("10.0s", false)));
        assert_eq!(took(&row(&events[1], &events, &work)), Some(("1m 12s so far", false)));
        assert!(work.is_counting(&events));

        follow(&mut work, LiveState::Idle, Vec::new(), &events);
        assert_eq!(took(&row(&events[1], &events, &work)), Some(("1.00s", false)));

        // The next turn isn't known before its first reply, and the one before doesn't go on until then.
        follow(&mut work, LiveState::Busy, main(), &events);
        assert_eq!(took(&row(&events[1], &events, &work)), Some(("1.00s", false)));
        assert!(!work.is_counting(&events));
        let next = [events[1].clone(), turn("three", NOON + 60 * SECOND, NOON + 61 * SECOND)];
        follow(&mut work, LiveState::Busy, main(), &next);
        assert_eq!(took(&row(&next[1], &next, &work)), Some(("12s so far", false)));

        work.end(&next);
        assert_eq!(took(&row(&next[1], &next, &work)), Some(("1.00s", false)));

        // It is back, and its next turn isn't known yet.
        follow(&mut work, LiveState::Busy, main(), &next);
        assert_eq!(took(&row(&next[1], &next, &work)), Some(("1.00s", false)));
    }

    #[test]
    fn turns_compactions_and_subagents_have_words_of_their_own() {
        let idle = Work::default();
        let spoken = |event: &LiveEvent| row(event, &[], &idle).spoken();
        assert_eq!(spoken(&turn("a", NOON, NOON)), "Turn, started by you, 12:00:00");
        assert_eq!(
            spoken(&compaction("a", NOON)),
            "Compaction 163K to 27K, 36.0s, 12:00:00"
        );
        assert_eq!(
            spoken(&started("pear", NOON)),
            "Subagent started general-purpose, 12:00:00"
        );
        assert_eq!(
            spoken(&ended("pear", NOON)),
            "Subagent ended general-purpose, 1m 37s, 12:00:00"
        );

        let mut unknown = turn("a", NOON, NOON);
        if let LiveEventKind::Turn(turn) = &mut unknown.event {
            (turn.started_at, turn.started_by) = (None, None);
        }
        let shown = row(&unknown, &[], &idle);
        assert_eq!((shown.spoken().as_str(), took(&shown)), ("Turn", None));
        assert_eq!(place(&unknown), Selection::Thread(ThreadId::Main));
    }

    #[test]
    fn the_hover_text_says_what_a_time_can_include() {
        let mut event = call("test", NOON, Some(NOON + 41_200));
        let took = |event: &LiveEvent| {
            let (title, details) = details(event, &TimeZone::UTC);
            assert_eq!(title, "Bash, cargo test");
            assert_eq!(details[1].1, "Tue 29 Dec, 12:00:00");
            details[2].1.clone()
        };
        assert_eq!(took(&event), "41.2s");
        if let LiveEventKind::ToolCall(call) = &mut event.event {
            call.has_exact_start = false;
        }
        assert_eq!(took(&event), "41.2s, may include waiting");
        assert_eq!(took(&call("test", NOON, None)), "Not finished");
    }

    #[test]
    fn the_hover_text_names_the_outcome_of_a_call_only_if_it_did_not_succeed() {
        let done = call("test", NOON, Some(NOON + 41_200));
        let outcome = |event: &LiveEvent| {
            let (_, details) = details(event, &TimeZone::UTC);
            let mut details = details.into_iter();
            details.find_map(|(label, value)| (label == "Outcome").then_some(value))
        };
        assert_eq!(outcome(&done), None);
        for (bad, word) in [(Outcome::Failed, "Failed"), (Outcome::Denied, "Denied")] {
            assert_eq!(outcome(&with_outcome(done.clone(), bad)).as_deref(), Some(word));
        }
    }

    #[test]
    fn a_thread_at_work_has_no_time_while_the_session_waits() {
        let main = thread(ThreadId::Main, Some(detail("test", NOON, None)));
        let shown = AtWork::new(&main, false, NOON + 2_100);
        assert_eq!(
            (shown.spoken().as_str(), shown.time.as_deref()),
            ("Main thread, Bash cargo test", Some("2s"))
        );
        assert_eq!(AtWork::new(&main, true, NOON + 2_100).time, None);
        // The clocks of two machines differ.
        assert_eq!(AtWork::new(&main, false, NOON - 9_000).time.as_deref(), Some("0s"));

        let between = AtWork::new(&thread(pear(), None), false, NOON);
        assert_eq!(
            (between.spoken().as_str(), between.time),
            ("Explore, Between calls", None)
        );
    }
}
