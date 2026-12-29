//! Everything about a session that stays the same however it is looked at.

use std::{cmp::Reverse, collections::HashMap, ops::Range, sync::Arc};

use lustrum_model::{Outcome, SessionDetail, ThreadDetail, ThreadId, Timestamp, ToolCallDetail};

use super::{marks::Spans, steps::Steps};

const SMALLEST_GAP_IN_ROW: f64 = 0.005;

/// Threads, groups, calls and compactions go by their place in the lists they are in.
#[derive(Debug, Clone)]
pub struct Layout {
    session: Arc<SessionDetail>,
    now: Option<Timestamp>,
    time: Range<Timestamp>,
    threads: Vec<Thread>,
    groups: Vec<Group>,
    packed_subagents: Vec<Vec<usize>>,
}

#[derive(Debug, Clone)]
pub struct Thread {
    pub time: Option<Range<Timestamp>>,
    pub work: Spans,
    pub succeeded: Calls,
    pub denied: Calls,
    pub failures: Calls,
    pub unfinished: Calls,
    pub compactions: Spans,
    pub context: Steps,
    moments: Vec<(Timestamp, Item)>,
    pub parent: Option<usize>,
    pub group: Option<usize>,
}

#[derive(Debug, Default, Clone)]
pub struct Calls {
    pub spans: Spans,
    places: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct Group {
    pub subagent_type: Option<String>,
    pub threads: Vec<usize>,
    pub nanodollars: Option<u64>,
    pub unpriced_tokens: u64,
    pub common_model: Option<String>,
    pub active_ms: u64,
    pub tool_calls: u64,
    pub unlisted_tool_calls: u64,
    pub at_work: Steps,
    pub failures: Spans,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Item {
    Thread(usize),
    Call {
        thread: usize,
        call: usize,
    },
    Compaction {
        thread: usize,
        compaction: usize,
    },
    Moment {
        thread: usize,
        at: Timestamp,
        what: Unlisted,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unlisted {
    Message,
    ToolCall,
    Compaction,
}

impl Group {
    pub fn listed_failures(&self) -> u64 {
        self.failures.times().len() as u64
    }
}

impl Item {
    pub fn thread(self) -> usize {
        match self {
            Self::Thread(thread)
            | Self::Call { thread, .. }
            | Self::Compaction { thread, .. }
            | Self::Moment { thread, .. } => thread,
        }
    }
}

impl Calls {
    fn new<'a>(calls: impl Iterator<Item = (usize, &'a ToolCallDetail)>, open_until: Option<Timestamp>) -> Self {
        let mut calls: Vec<_> = calls.map(|(index, call)| (time_of(call, open_until), index)).collect();
        calls.sort_by_key(|(time, _)| time.start);
        let (times, places): (Vec<_>, Vec<_>) = calls.into_iter().unzip();
        Self {
            spans: Spans::new(times),
            places,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }

    pub fn call(&self, span: usize) -> Option<usize> {
        self.places.get(span).copied()
    }
}

impl Layout {
    pub fn new(session: Arc<SessionDetail>, now: Option<Timestamp>) -> Self {
        let time = time_of_session(&session, now);
        let open_until = now.map(|_| time.end);
        let mut threads: Vec<_> = session
            .threads
            .iter()
            .enumerate()
            .map(|(place, thread)| Thread::new(place, thread, open_until, time.end))
            .collect();
        let places = session.threads.iter().enumerate();
        let places: HashMap<_, _> = places.map(|(place, thread)| (&thread.thread, place)).collect();
        for (thread, detail) in threads.iter_mut().zip(&session.threads) {
            thread.parent = detail.parent.as_ref().and_then(|parent| places.get(parent)).copied();
        }
        let groups = groups(&session, &threads, &time);
        for (place, group) in groups.iter().enumerate() {
            for thread in &group.threads {
                if let Some(thread) = threads.get_mut(*thread) {
                    thread.group = Some(place);
                }
            }
        }
        let mut layout = Self {
            session,
            now,
            time,
            threads,
            groups,
            packed_subagents: Vec::new(),
        };
        layout.packed_subagents = layout.packed(layout.subagents());
        layout
    }

    pub fn packed(&self, threads: impl Iterator<Item = usize>) -> Vec<Vec<usize>> {
        let times = threads.filter_map(|thread| Some((self.thread(thread)?.time.clone()?, thread)));
        let mut times: Vec<_> = times.collect();
        times.sort_by_key(|(time, _)| time.start);
        let gap = (SMALLEST_GAP_IN_ROW * (self.time.end - self.time.start) as f64) as Timestamp;
        let mut rows: Vec<(Timestamp, Vec<usize>)> = Vec::new();
        for (time, thread) in times {
            match rows.iter_mut().find(|(end, _)| end.saturating_add(gap) < time.start) {
                Some((end, threads)) => {
                    *end = time.end;
                    threads.push(thread);
                }
                None => rows.push((time.end, vec![thread])),
            }
        }
        rows.into_iter().map(|(_, threads)| threads).collect()
    }

    pub fn packed_subagents(&self) -> &[Vec<usize>] {
        &self.packed_subagents
    }

    pub fn session(&self) -> &Arc<SessionDetail> {
        &self.session
    }

    /// If the session isn't running, nobody knows how long an open call lasted.
    fn open_until(&self) -> Option<Timestamp> {
        self.now.map(|_| self.time.end)
    }

    pub fn now(&self) -> Option<Timestamp> {
        self.now
    }

    pub fn time(&self) -> &Range<Timestamp> {
        &self.time
    }

    pub fn threads(&self) -> &[Thread] {
        &self.threads
    }

    pub fn thread(&self, thread: usize) -> Option<&Thread> {
        self.threads.get(thread)
    }

    pub fn detail(&self, thread: usize) -> Option<&ThreadDetail> {
        self.session.threads.get(thread)
    }

    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn group(&self, group: usize) -> Option<&Group> {
        self.groups.get(group)
    }

    pub fn group_of(&self, thread: usize) -> Option<usize> {
        self.thread(thread)?.group
    }

    pub fn main_thread(&self) -> Option<usize> {
        self.session
            .threads
            .iter()
            .position(|thread| thread.thread == ThreadId::Main)
    }

    pub fn subagents(&self) -> impl Iterator<Item = usize> {
        let threads = self.session.threads.iter().enumerate();
        threads
            .filter(|(_, thread)| thread.thread != ThreadId::Main)
            .map(|(place, _)| place)
    }

    pub fn find_thread(&self, id: &ThreadId) -> Option<usize> {
        self.session.threads.iter().position(|thread| thread.thread == *id)
    }

    pub fn call(&self, thread: usize, call: usize) -> Option<&ToolCallDetail> {
        self.detail(thread)?.tool_calls.get(call)
    }

    pub fn time_of(&self, item: Item) -> Option<Range<Timestamp>> {
        match item {
            Item::Thread(thread) => self.thread(thread)?.time.clone(),
            Item::Call { thread, call } => Some(time_of(self.call(thread, call)?, self.open_until())),
            Item::Compaction { thread, compaction } => {
                let at = self.detail(thread)?.compactions.get(compaction)?.occurred_at;
                Some(at..at)
            }
            Item::Moment { at, .. } => Some(at..at),
        }
    }

    pub fn unlisted_tool_calls(&self) -> u64 {
        self.session
            .threads
            .iter()
            .map(|thread| thread.unlisted_tool_calls)
            .sum()
    }

    pub fn unlisted_failures(&self) -> u64 {
        let listed = self.threads.iter().map(|thread| thread.failures.spans.times().len());
        let listed = listed.sum::<usize>() as u64;
        self.session.summary.failed_tool_calls.saturating_sub(listed)
    }

    pub fn models_by_cost(&self) -> Vec<&str> {
        let models = models_by_cost(&self.session.threads);
        models.into_iter().map(|(model, _)| model).collect()
    }
}

/// The most costly first. Those without a price come last.
pub fn models_by_cost(threads: &[ThreadDetail]) -> Vec<(&str, Option<u64>)> {
    let mut costs: HashMap<&str, Option<u64>> = HashMap::new();
    for thread in threads {
        if let Some(model) = &thread.model {
            let cost = costs.entry(model).or_default();
            let both = [*cost, thread.usage.cost.nanodollars];
            *cost = both.into_iter().flatten().reduce(u64::saturating_add);
        }
    }
    let mut models: Vec<_> = costs.into_iter().collect();
    models.sort_unstable_by_key(|(model, cost)| (Reverse(*cost), *model));
    models
}

impl Thread {
    fn new(place: usize, detail: &ThreadDetail, open_until: Option<Timestamp>, end: Timestamp) -> Self {
        let calls = |is_wanted: fn(Option<Outcome>) -> bool| {
            let calls = detail.tool_calls.iter().enumerate();
            Calls::new(calls.filter(|(_, call)| is_wanted(call.outcome)), open_until)
        };
        let compactions = detail.compactions.iter().map(|compaction| compaction.occurred_at);
        let after_compactions = detail
            .compactions
            .iter()
            .filter_map(|compaction| Some((compaction.occurred_at, compaction.tokens_after?)));
        let of_messages = detail
            .context_over_time
            .iter()
            .map(|size| (size.occurred_at, size.tokens));
        // Of two at once the later stays, so a message outranks a compaction.
        let sizes = after_compactions.chain(of_messages);
        let time = time_of_thread(detail, open_until);
        Self {
            work: Spans::new(worked(detail)),
            succeeded: calls(|outcome| outcome == Some(Outcome::Succeeded)),
            denied: calls(|outcome| outcome == Some(Outcome::Denied)),
            failures: calls(|outcome| outcome == Some(Outcome::Failed)),
            unfinished: calls(|outcome| outcome.is_none()),
            compactions: Spans::new(compactions.map(|at| at..at)),
            context: Steps::new(sizes, time.as_ref().map_or(end, |time| time.end)),
            moments: moments(place, detail),
            parent: None,
            group: None,
            time,
        }
    }

    pub fn moments(&self) -> &[(Timestamp, Item)] {
        &self.moments
    }
}

fn moments(thread: usize, detail: &ThreadDetail) -> Vec<(Timestamp, Item)> {
    let calls = detail.tool_calls.iter().enumerate();
    let calls = calls.map(|(call, detail)| (detail.started_at, Item::Call { thread, call }));
    let compactions = detail.compactions.iter().enumerate();
    let compactions =
        compactions.map(|(compaction, detail)| (detail.occurred_at, Item::Compaction { thread, compaction }));
    let mut moments: Vec<_> = calls.chain(compactions).collect();
    moments.sort_by_key(|(at, _)| *at);
    moments
}

fn time_of(call: &ToolCallDetail, open_until: Option<Timestamp>) -> Range<Timestamp> {
    let end = match call.outcome {
        None => call.ended_at.or(open_until).unwrap_or(call.started_at),
        // It never ran, so the time until the answer isn't its own.
        Some(Outcome::Denied) => call.started_at,
        Some(_) => call.ended_at.unwrap_or(call.started_at),
    };
    call.started_at..end.max(call.started_at)
}

fn time_of_thread(detail: &ThreadDetail, open_until: Option<Timestamp>) -> Option<Range<Timestamp>> {
    let calls = detail.tool_calls.iter().map(|call| time_of(call, open_until));
    let known = detail.started_at.into_iter().chain(detail.ended_at).map(|at| at..at);
    calls
        .chain(known)
        .chain(worked(detail))
        .reduce(|one, other| one.start.min(other.start)..one.end.max(other.end))
}

fn time_of_session(session: &SessionDetail, now: Option<Timestamp>) -> Range<Timestamp> {
    let threads = session.threads.iter();
    let of_threads = threads
        .flat_map(|thread| [thread.started_at, thread.ended_at])
        .flatten();
    let known = [session.summary.started_at, session.ended_at].into_iter().flatten();
    let known = known.chain(of_threads).chain(now).map(|at| at..at);
    // Work can be known to have begun before the first event.
    known
        .chain(session.threads.iter().flat_map(worked))
        .reduce(|one, other| one.start.min(other.start)..one.end.max(other.end))
        .unwrap_or(0..0)
}

fn worked(detail: &ThreadDetail) -> impl Iterator<Item = Range<Timestamp>> {
    detail.worked.iter().map(|time| time.start..time.end)
}

fn groups(session: &SessionDetail, threads: &[Thread], time: &Range<Timestamp>) -> Vec<Group> {
    let mut by_type: HashMap<Option<&str>, Vec<usize>> = HashMap::new();
    for (place, detail) in session.threads.iter().enumerate() {
        if detail.thread != ThreadId::Main {
            by_type.entry(detail.subagent_type.as_deref()).or_default().push(place);
        }
    }
    let mut groups: Vec<_> = by_type
        .into_iter()
        .map(|(subagent_type, members)| {
            let details = members.iter().filter_map(|member| session.threads.get(*member));
            let laid_out = members.iter().filter_map(|member| threads.get(*member));
            let costs = details.clone().filter_map(|detail| detail.usage.cost.nanodollars);
            let first_model = details.clone().next().and_then(|detail| detail.model.clone());
            let has_one_model = details.clone().all(|detail| detail.model == first_model);
            let work = laid_out.clone().flat_map(|thread| thread.work.times().iter().cloned());
            let failures = laid_out.flat_map(|thread| thread.failures.spans.times().iter().cloned());
            Group {
                subagent_type: subagent_type.map(str::to_owned),
                nanodollars: costs.reduce(u64::saturating_add),
                common_model: first_model.filter(|_| has_one_model),
                unpriced_tokens: details.clone().map(|detail| detail.usage.cost.unpriced_tokens).sum(),
                active_ms: details.clone().map(|detail| detail.active_ms).sum(),
                tool_calls: details
                    .clone()
                    .map(|detail| detail.tool_calls.len() as u64 + detail.unlisted_tool_calls)
                    .sum(),
                unlisted_tool_calls: details.map(|detail| detail.unlisted_tool_calls).sum(),
                at_work: Steps::counting(work, time),
                failures: Spans::new(failures),
                threads: members,
            }
        })
        .collect();
    groups.sort_by(|one, other| {
        let key = |group: &Group| (Reverse(group.nanodollars), group.subagent_type.is_none());
        key(one)
            .cmp(&key(other))
            .then_with(|| one.subagent_type.cmp(&other.subagent_type))
    });
    groups
}

#[cfg(test)]
#[expect(clippy::single_range_in_vec_init, reason = "ranges are what is compared")]
mod tests {
    use lustrum_model::{CompactionDetail, ContextSize, Usage};
    use proptest::prelude::*;

    use super::{
        super::made_up::{
            HOUR, MINUTE, SECOND, call, compaction, failed, main_thread, session, subagent, thread, turn, unfinished,
            usage, working,
        },
        *,
    };

    fn layout(threads: Vec<ThreadDetail>) -> Layout {
        Layout::new(Arc::new(session(threads)), None)
    }

    fn work_of(layout: &Layout, thread: usize) -> &[Range<Timestamp>] {
        layout.threads()[thread].work.times()
    }

    #[test]
    fn a_gap_during_a_turn_is_not_work() {
        let times = [0..MINUTE, 2 * MINUTE..3 * MINUTE];
        let main = ThreadDetail {
            turns: vec![turn(0..3 * MINUTE)],
            ..working(main_thread(vec![call("a", "Read", 0..SECOND)]), &times)
        };
        assert_eq!(work_of(&layout(vec![main]), 0), times);
    }

    fn compacted(tokens_after: Option<u64>, sizes: &[(Timestamp, u64)]) -> ThreadDetail {
        let compaction = CompactionDetail {
            tokens_after,
            ..compaction("a", 8 * SECOND, 555_958, 0)
        };
        let sizes = sizes.iter().map(|(occurred_at, tokens)| ContextSize {
            occurred_at: *occurred_at,
            tokens: *tokens,
        });
        ThreadDetail {
            compactions: vec![compaction],
            context_over_time: sizes.collect(),
            ..main_thread(vec![call("a", "Read", 0..HOUR)])
        }
    }

    #[test]
    fn the_context_size_falls_at_a_compaction_and_not_at_the_next_message() {
        let later = 12 * MINUTE;
        let main = compacted(Some(60_127), &[(0, 555_958), (later, 121_736)]);
        let context = &layout(vec![main]).threads()[0].context.clone();
        assert_eq!(context.at(8 * SECOND - 1), Some(555_958));
        assert_eq!(context.at(8 * SECOND), Some(60_127));
        assert_eq!(context.at(later - 1), Some(60_127));
        assert_eq!(context.at(later), Some(121_736));
        assert_eq!(context.most(), 555_958);

        let main = compacted(Some(60_127), &[(0, 555_958), (8 * SECOND, 121_736)]);
        assert_eq!(layout(vec![main]).threads()[0].context.at(8 * SECOND), Some(121_736));
    }

    #[test]
    fn a_compaction_without_a_known_size_leaves_the_context_size_until_the_next_message() {
        let main = compacted(None, &[(0, 555_958), (12 * MINUTE, 121_736)]);
        let layout = layout(vec![main]);
        let context = &layout.threads()[0].context;
        assert_eq!(context.at(8 * SECOND), Some(555_958));
        assert_eq!(context.next_change(0), Some(12 * MINUTE));
    }

    #[test]
    fn work_before_the_first_event_belongs_to_the_session() {
        let calls = vec![call("a", "Read", 90 * SECOND..2 * MINUTE)];
        let detail = session(vec![working(main_thread(calls), &[20 * SECOND..2 * MINUTE])]);
        assert_eq!(detail.summary.started_at, Some(90 * SECOND));
        let layout = layout(detail.threads);
        assert_eq!(*layout.time(), 20 * SECOND..2 * MINUTE);
        assert_eq!(layout.time_of(Item::Thread(0)), Some(20 * SECOND..2 * MINUTE));
    }

    #[test]
    fn what_has_not_finished_reaches_until_now_if_the_session_runs() {
        let calls = vec![
            unfinished(call("a", "Bash", MINUTE..MINUTE)),
            call("b", "Read", 0..2 * MINUTE),
        ];
        let detail = Arc::new(session(vec![main_thread(calls)]));
        for (now, end_of_call, end) in [(None, MINUTE, 2 * MINUTE), (Some(HOUR), HOUR, HOUR)] {
            let layout = Layout::new(detail.clone(), now);
            assert_eq!(layout.threads()[0].unfinished.spans.times(), [MINUTE..end_of_call]);
            let open = Item::Call { thread: 0, call: 0 };
            assert_eq!(layout.time_of(open), Some(MINUTE..end_of_call));
            assert_eq!(*layout.time(), 0..end);
        }
    }

    #[test]
    fn a_subagent_that_was_stopped_during_a_call_ends_there() {
        let calls = vec![
            call("a", "Read", 0..MINUTE),
            unfinished(call("b", "Bash", MINUTE..MINUTE)),
        ];
        let layout = layout(vec![
            main_thread(vec![call("a", "Read", 0..HOUR)]),
            subagent("one", "Explore", calls),
        ]);
        assert_eq!(layout.time_of(Item::Thread(1)), Some(0..MINUTE));
    }

    #[test]
    fn the_model_that_cost_most_comes_first_and_an_unknown_cost_last() {
        let costing = |id: &str, cost, model: &str| ThreadDetail {
            usage: usage(cost),
            model: Some(model.to_owned()),
            ..subagent(id, "Explore", Vec::new())
        };
        let layout = layout(vec![
            costing("1", Some(3), "cheap"),
            costing("2", None, "unpriced"),
            costing("3", Some(2), "dear"),
            costing("4", Some(2), "dear"),
            subagent("5", "Explore", Vec::new()),
        ]);
        assert_eq!(layout.models_by_cost(), ["dear", "cheap", "unpriced"]);
    }

    #[test]
    fn failures_that_are_not_listed_are_known_from_the_session() {
        let main = ThreadDetail {
            unlisted_tool_calls: 10,
            ..main_thread(vec![failed(call("a", "Bash", 0..1))])
        };
        let mut detail = session(vec![main]);
        assert_eq!(Layout::new(Arc::new(detail.clone()), None).unlisted_failures(), 0);
        detail.summary.failed_tool_calls = 4;
        assert_eq!(Layout::new(Arc::new(detail), None).unlisted_failures(), 3);
    }

    #[test]
    fn a_denied_call_takes_no_time() {
        let denied = ToolCallDetail {
            outcome: Some(Outcome::Denied),
            ..call("a", "Bash", 0..HOUR)
        };
        let layout = layout(vec![main_thread(vec![denied])]);
        assert_eq!(layout.threads()[0].denied.spans.times(), [0..0]);
    }

    #[test]
    fn a_session_with_nothing_in_it_has_a_layout() {
        for threads in [vec![], vec![thread(ThreadId::Main)]] {
            let layout = layout(threads);
            assert_eq!(*layout.time(), 0..0);
            assert!(layout.groups().is_empty());
            assert!(layout.packed_subagents().is_empty());
        }
    }

    #[test]
    fn the_group_that_cost_most_comes_first_and_an_unknown_cost_last() {
        let costing = |id: &str, subagent_type: Option<&str>, cost, model: &str| ThreadDetail {
            subagent_type: subagent_type.map(str::to_owned),
            usage: usage(cost),
            model: Some(model.to_owned()),
            ..subagent(id, "", vec![failed(call("a", "Read", 0..MINUTE))])
        };
        let layout = layout(vec![
            costing("1", Some("Explore"), Some(5), "one"),
            costing("2", None, Some(9), "one"),
            costing("3", Some("Explore"), Some(7), "another"),
            costing("4", Some("unpriced"), None, "one"),
        ]);
        let groups: Vec<_> = layout.groups().iter().collect();
        let shown = groups.iter().map(|group| {
            (
                group.subagent_type.as_deref(),
                group.nanodollars,
                group.common_model.as_deref(),
            )
        });
        let expected = [
            (Some("Explore"), Some(12), None),
            (None, Some(9), Some("one")),
            (Some("unpriced"), None, Some("one")),
        ];
        assert_eq!(shown.collect::<Vec<_>>(), expected);
        assert_eq!(groups[0].threads, [0, 2]);
        assert_eq!(groups[0].at_work.most(), 2);
        assert_eq!(groups[0].failures.times().len(), 2);
        assert_eq!(layout.group_of(3), Some(2));
    }

    #[test]
    fn a_nested_subagent_knows_its_parent() {
        let calls = || vec![call("a", "Read", 0..MINUTE)];
        let nested = ThreadDetail {
            parent: Some(ThreadId::Subagent("one".to_owned())),
            ..subagent("two", "Explore", calls())
        };
        let orphan = ThreadDetail {
            parent: Some(ThreadId::Subagent("gone".to_owned())),
            ..subagent("three", "Explore", calls())
        };
        let layout = layout(vec![
            main_thread(calls()),
            subagent("one", "Explore", calls()),
            nested,
            orphan,
        ]);
        let parents: Vec<_> = layout.threads().iter().map(|thread| thread.parent).collect();
        assert_eq!(parents, [None, Some(0), Some(1), None]);
        assert_eq!(layout.detail(0).map(|main| main.usage), Some(Usage::ZERO));
    }

    #[test]
    fn subagents_share_a_row_only_with_more_than_a_little_room_between_them() {
        let little = HOUR / 200;
        for (start, rows) in [
            (MINUTE + little, vec![vec![1], vec![2]]),
            (MINUTE + little + 1, vec![vec![1, 2]]),
        ] {
            let layout = layout(vec![
                main_thread(vec![call("a", "Read", 0..HOUR)]),
                subagent("one", "Explore", vec![call("a", "Read", 0..MINUTE)]),
                subagent("two", "Explore", vec![call("a", "Read", start..start + MINUTE)]),
            ]);
            assert_eq!(layout.packed_subagents(), rows, "{start}");
        }
    }

    proptest! {
        #[test]
        fn each_subagent_is_in_one_row_and_none_there_overlap(
            times in prop::collection::vec((0..10 * HOUR, 0..HOUR), 0..80),
        ) {
            let subagents = times.iter().enumerate().map(|(index, (start, length))| {
                subagent(&index.to_string(), "Explore", vec![call("a", "Read", *start..start + length)])
            });
            let layout = layout(subagents.collect());
            let mut packed: Vec<_> = layout.packed_subagents().concat();
            for row in layout.packed_subagents() {
                for pair in row.windows(2) {
                    let time = |thread: usize| layout.threads()[thread].time.clone().unwrap();
                    prop_assert!(time(pair[0]).end < time(pair[1]).start);
                }
            }
            packed.sort_unstable();
            prop_assert_eq!(packed, (0..times.len()).collect::<Vec<_>>());
        }
    }
}
