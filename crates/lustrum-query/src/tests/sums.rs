//! Whatever the work and the filter, the parts add up to the whole, and the whole agrees with a second, much simpler way
//! of working it out.

use std::collections::{BTreeMap, BTreeSet};

use jiff::{
    civil::{Date, DateTime},
    tz::TimeZone,
};
use lustrum_model::{
    Batch, Compaction, Cost, DateRange, Dimension, Efficiency, EfficiencyBucket, Filter, Hour, Message, Outcome,
    Overview, ProjectKey, SessionPage, ThreadKey, ThreadKind, ToolKind, ToolResult, ToolStart, Totals, Turn, TurnSpan,
    Weekday,
};
use proptest::{collection::vec, option, prelude::*, sample::select};

use super::{
    facts::{SOURCES, batch, main_thread, message},
    filtered::weekday_and_hour,
    work::*,
};
use crate::Replica;

const PROJECTS: [Option<&str>; 3] = [None, Some("shop"), Some("site")];
const BRANCHES: [Option<&str>; 3] = [None, Some("main"), Some("till")];
const WORKTREES: [Option<&str>; 2] = [None, Some("/home/sam/shop-till")];
const MODELS: [Option<&str>; 4] = [None, Some("model-a"), Some("model-b"), Some("model-c")];
pub const DIMENSIONS: [Dimension; 7] = [
    Dimension::Day,
    Dimension::Project,
    Dimension::Branch,
    Dimension::Model,
    Dimension::Tool,
    Dimension::Skill,
    Dimension::Subagent,
];
/// Work happens on the days around either change of London's clocks.
const DAYS: [&str; 2] = ["2026-03-27", "2026-10-23"];
const MINUTES_OF_WORK: i64 = 4 * 24 * 60;
const SESSIONS: usize = 4;
/// Of those numbered from 1.
const SUBAGENT_TYPES: [Option<&str>; 2] = [Some("reviewer"), None];

/// What works by itself: one turn of a main thread, whatever a main thread does outside its turns, or a subagent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Strand {
    Turn(usize),
    NoTurn,
    Subagent(usize),
}

impl Strand {
    fn kind(self) -> ThreadKind {
        match self {
            Self::Turn(_) | Self::NoTurn => ThreadKind::MainThread,
            Self::Subagent(number) => ThreadKind::SubagentType(SUBAGENT_TYPES[number - 1].map(str::to_owned)),
        }
    }
}

#[derive(Debug, Clone)]
struct Called {
    at: i64,
    exact_start: Option<i64>,
    end: Option<(i64, Outcome)>,
    kind: ToolKind,
}

impl Called {
    fn starts_at(&self) -> i64 {
        self.exact_start.unwrap_or(self.at)
    }

    fn has_ended_as(&self, outcome: Outcome) -> bool {
        self.end.is_some_and(|(_, end)| end == outcome)
    }

    fn is_known_to_run_at(&self, minute: i64) -> bool {
        let waits_for_others = matches!(self.kind, ToolKind::Question | ToolKind::Subagent);
        match (self.exact_start, self.end) {
            (Some(start), Some((end, Outcome::Succeeded | Outcome::Failed))) if !waits_for_others => {
                start <= minute && minute < end
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
struct Said {
    from: i64,
    to: i64,
    branch: Option<&'static str>,
    worktree: Option<&'static str>,
    model_calls: Vec<(Option<&'static str>, u64, u64)>,
    tools: Vec<Called>,
}

/// What one strand did around one moment. Everything is counted in whole minutes from the start of the first day.
#[derive(Debug, Clone)]
struct Scene {
    session: usize,
    strand: Strand,
    turn_starts_at: Option<i64>,
    /// When each recorded duration starts and ends.
    durations: Vec<(i64, i64)>,
    said: Vec<Said>,
    /// When each one happened, and how large the context was.
    compactions: Vec<(i64, Option<u64>)>,
}

impl Scene {
    fn subagent(&self) -> Option<usize> {
        match self.strand {
            Strand::Subagent(number) => Some(number),
            Strand::Turn(_) | Strand::NoTurn => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Work {
    day: usize,
    projects: Vec<Option<&'static str>>,
    scenes: Vec<Scene>,
}

/// Often midnight or a change of the clocks.
fn moment() -> impl Strategy<Value = i64> {
    prop_oneof![
        4 => select(vec![23, 47, 48, 49, 50, 72]).prop_map(|hour| hour * 60),
        1 => 0..MINUTES_OF_WORK,
    ]
}

/// Often longer than the longest gap that counts by itself.
fn length() -> impl Strategy<Value = i64> {
    prop_oneof![0..6_i64, 6..40_i64]
}

fn outcome() -> impl Strategy<Value = Outcome> {
    prop_oneof![
        3 => Just(Outcome::Succeeded),
        1 => Just(Outcome::Failed),
        1 => Just(Outcome::Denied),
    ]
}

fn kind() -> impl Strategy<Value = ToolKind> {
    prop_oneof![
        3 => Just(ToolKind::Shell),
        1 => Just(ToolKind::Question),
        1 => Just(ToolKind::Subagent),
    ]
}

prop_compose! {
    fn called()(
        at in 0..4_i64,
        delay in option::weighted(0.7, 0..3_i64),
        end in option::weighted(0.9, (length(), outcome())),
        kind in kind(),
    ) -> Called {
        let start = at + delay.unwrap_or(0);
        Called {
            at,
            exact_start: delay.map(|_| start),
            end: end.map(|(length, outcome)| (start + length, outcome)),
            kind,
        }
    }
}

prop_compose! {
    fn said_around(moment: i64)(
        from in -40..40_i64,
        length in prop_oneof![4 => 0..6_i64, 1 => 6..40_i64],
        branch in select(BRANCHES.to_vec()),
        worktree in select(WORKTREES.to_vec()),
        model_calls in vec((select(MODELS.to_vec()), 0..3_u64, 0..3_u64), 0..3),
        tools in vec(called(), 0..3),
    ) -> Said {
        let from = moment + from;
        let tools = tools.into_iter().map(|tool| Called {
            at: from + tool.at,
            exact_start: tool.exact_start.map(|start| from + start),
            end: tool.end.map(|(end, outcome)| (from + end, outcome)),
            kind: tool.kind,
        });
        Said { from, to: from + length, branch, worktree, model_calls, tools: tools.collect() }
    }
}

fn scene() -> impl Strategy<Value = Scene> {
    let strand = prop_oneof![
        4 => (0..2_usize).prop_map(Strand::Turn),
        1 => Just(Strand::NoTurn),
        3 => (1..3_usize).prop_map(Strand::Subagent),
    ];
    (0..SESSIONS, strand, moment()).prop_flat_map(|(session, strand, moment)| {
        let most_durations = if matches!(strand, Strand::Turn(_)) { 3 } else { 0 };
        (
            option::of(-45..0_i64),
            vec((-40..40_i64, 0..25_i64), 0..=most_durations),
            vec(said_around(moment), 0..6),
            vec((-40..40_i64, option::weighted(0.8, 0..9_u64)), 0..4),
        )
            .prop_map(move |(turn_starts_at, durations, said, compactions)| Scene {
                session,
                strand,
                turn_starts_at: turn_starts_at.map(|at| moment + at),
                durations: durations
                    .into_iter()
                    .map(|(from, length)| (moment + from, moment + from + length))
                    .collect(),
                said,
                compactions: compactions.into_iter().map(|(at, size)| (moment + at, size)).collect(),
            })
    })
}

pub fn work() -> impl Strategy<Value = Work> {
    let projects = vec(select(PROJECTS.to_vec()), SESSIONS);
    (0..DAYS.len(), projects, vec(scene(), 0..9)).prop_map(|(day, projects, scenes)| Work { day, projects, scenes })
}

/// Two sessions in each source.
fn source_of(session: usize) -> usize {
    session % SOURCES.len()
}

fn thread_key(session: usize, strand: Strand) -> ThreadKey {
    let session = format!("session-{session}");
    match strand {
        Strand::Subagent(number) => agent(&session, &format!("agent-{number}")),
        Strand::Turn(_) | Strand::NoTurn => main_thread(&session),
    }
}

impl Work {
    pub fn time(&self, minute: i64) -> i64 {
        at(&format!("{}T00:00Z", DAYS[self.day])) + minute * MINUTE
    }

    fn local(&self, minute: i64) -> DateTime {
        let moment = jiff::Timestamp::from_millisecond(self.time(minute)).unwrap();
        TimeZone::get(LONDON).unwrap().to_datetime(moment)
    }

    pub fn batches(&self) -> Vec<Batch> {
        let mut batches: Vec<Batch> = SOURCES
            .iter()
            .map(|source| Batch {
                source: (*source).to_owned(),
                ..batch("item-1")
            })
            .collect();
        for (number, project) in self.projects.iter().enumerate() {
            let batch = &mut batches[source_of(number)];
            batch.sessions.push(session(&format!("session-{number}"), *project));
            for (index, subagent_type) in SUBAGENT_TYPES.into_iter().enumerate() {
                let key = thread_key(number, Strand::Subagent(index + 1));
                batch.threads.push(subagent(key, subagent_type));
            }
        }
        for (number, scene) in self.scenes.iter().enumerate() {
            self.add_scene(scene, number, &mut batches[source_of(scene.session)]);
        }
        batches
    }

    fn add_scene(&self, scene: &Scene, number: usize, batch: &mut Batch) {
        let thread = thread_key(scene.session, scene.strand);
        let mut turn_id = None;
        if let Strand::Turn(turn) = scene.strand {
            let id = format!("turn-{turn}");
            batch.turns.push(Turn {
                thread: thread.clone(),
                id: id.clone(),
                started_at: scene.turn_starts_at.map(|minute| self.time(minute)),
                started_by: None,
            });
            for (index, &(from, to)) in scene.durations.iter().enumerate() {
                batch.turn_spans.push(TurnSpan {
                    thread: thread.clone(),
                    turn: id.clone(),
                    id: format!("span-{number}-{index}"),
                    ended_at: self.time(to),
                    duration_ms: ((to - from) * MINUTE).unsigned_abs(),
                });
            }
            turn_id = Some(id);
        }
        for (index, &(minute, tokens_before)) in scene.compactions.iter().enumerate() {
            batch.compactions.push(Compaction {
                thread: thread.clone(),
                id: format!("compaction-{number}-{index}"),
                occurred_at: self.time(minute),
                triggered_by: None,
                tokens_before,
                tokens_after: None,
                duration_ms: None,
            });
        }
        for (index, said) in scene.said.iter().enumerate() {
            let mut tool_calls = Vec::new();
            for (tool_index, tool) in said.tools.iter().enumerate() {
                let id = format!("tool-{number}-{index}-{tool_index}");
                let mut call = tool_call(&id, tool.kind.name(), "2026-01-01T00:00Z");
                call.called_at = self.time(tool.at);
                call.tool.kind = tool.kind;
                tool_calls.push(call);
                batch.tool_starts.extend(tool.exact_start.map(|start| ToolStart {
                    tool_call: id.clone(),
                    started_at: self.time(start),
                }));
                batch.tool_results.extend(tool.end.map(|(end, outcome)| ToolResult {
                    tool_call: id,
                    ended_at: self.time(end),
                    outcome,
                    result_bytes: Some(10),
                }));
            }
            let model_calls = said.model_calls.iter().map(|&(model, input, output)| {
                let mut call = call("", input, output);
                call.model = model.map(str::to_owned);
                call
            });
            batch.messages.push(Message {
                thread: thread.clone(),
                occurred_at: self.time(said.from),
                ended_at: self.time(said.to),
                turn: turn_id.clone(),
                location: Some(location(said.branch, said.worktree)),
                model_calls: model_calls.collect(),
                tool_calls,
                ..message(&format!("message-{number}-{index}"), 0)
            });
        }
    }
}

#[derive(Debug, Clone)]
pub struct Choice {
    first: i64,
    days: i64,
    pub now: i64,
    pub by: Dimension,
    projects: Vec<Option<&'static str>>,
    models: Vec<Option<&'static str>>,
    sources: Vec<&'static str>,
    branches: Vec<Option<&'static str>>,
    worktrees: Vec<Option<&'static str>>,
    weekdays: Vec<Weekday>,
    hours: Vec<Hour>,
    threads: Vec<ThreadKind>,
}

fn some_of<T: Clone + std::fmt::Debug + 'static>(values: &[T]) -> impl Strategy<Value = Vec<T>> + use<T> {
    prop_oneof![3 => Just(Vec::new()), 2 => vec(select(values.to_vec()), 1..3)]
}

prop_compose! {
    pub fn choice()(
        first in 0..4_i64,
        days in 1..4_i64,
        days_to_now in -1..4_i64,
        time_of_day in prop_oneof![0..4 * 60_i64, 0..24 * 60_i64],
        by in select(DIMENSIONS.to_vec()).prop_filter("has no usage", |by| *by != Dimension::Tool),
        projects in some_of(&PROJECTS),
        models in some_of(&MODELS),
        sources in some_of(&SOURCES),
        branches in some_of(&BRANCHES),
        worktrees in some_of(&WORKTREES),
        weekdays in some_of(Weekday::ALL),
        hours in some_of(&[23, 0, 1, 2, 3].map(hour)),
        threads in some_of(&[Strand::NoTurn, Strand::Subagent(1), Strand::Subagent(2)].map(Strand::kind)),
    ) -> Choice {
        let now = (first + days_to_now) * 24 * 60 + time_of_day;
        Choice {
            first, days, now, by, projects, models, sources, branches, worktrees, weekdays, hours, threads,
        }
    }
}

fn owned(names: &[Option<&str>]) -> Vec<Option<String>> {
    names.iter().map(|name| name.map(str::to_owned)).collect()
}

fn allows<T: PartialEq>(chosen: &[T], value: &T) -> bool {
    chosen.is_empty() || chosen.contains(value)
}

fn days_after(date: Date, days: i64) -> Date {
    date.checked_add(jiff::Span::new().days(days)).unwrap()
}

impl Choice {
    fn dates(&self, work: &Work) -> (Date, Date) {
        let first = days_after(date(DAYS[work.day]), self.first);
        (first, days_after(first, self.days - 1))
    }

    pub fn filter(&self, work: &Work) -> Filter {
        let (first, last) = self.dates(work);
        let key = |name: &Option<&str>| {
            name.map(|name| ProjectKey {
                root_path: project(name).root_path,
                host: None,
            })
        };
        let dates = DateRange {
            first: Some(first),
            last: Some(last),
        };
        Filter {
            projects: self.projects.iter().map(key).collect(),
            models: owned(&self.models),
            sources: self.sources.iter().map(|source| (*source).to_owned()).collect(),
            branches: owned(&self.branches),
            worktrees: owned(&self.worktrees),
            weekdays: self.weekdays.clone(),
            hours: self.hours.clone(),
            threads: self.threads.clone(),
            ..Filter::new(LONDON, dates)
        }
    }

    /// Whether the clocks show a chosen weekday and hour in this minute.
    fn has_hour(&self, work: &Work, minute: i64) -> bool {
        let (weekday, hour) = weekday_and_hour(work.time(minute), LONDON);
        allows(&self.weekdays, &weekday) && allows(&self.hours, &hour)
    }

    fn has_thread(&self, work: &Work, session: usize, thread: &ThreadKind) -> bool {
        allows(&self.projects, &work.projects[session]) && allows(&self.threads, thread)
    }

    /// Whenever it started.
    fn has_message(&self, work: &Work, session: usize, thread: &ThreadKind, said: &Said) -> bool {
        self.has_thread(work, session, thread)
            && allows(&self.sources, &SOURCES[source_of(session)])
            && allows(&self.branches, &said.branch)
            && allows(&self.worktrees, &said.worktree)
            && (self.models.is_empty() || said.model_calls.iter().any(|(model, ..)| self.models.contains(model)))
    }

    /// Work that belongs to no message has no known source, model, branch or worktree either.
    fn has_work_without_message(&self, work: &Work, session: usize, thread: &ThreadKind) -> bool {
        self.has_thread(work, session, thread)
            && self.sources.is_empty()
            && self.models.is_empty()
            && allows(&self.branches, &None)
            && allows(&self.worktrees, &None)
    }
}

/// Everything one strand did, from all of its scenes.
#[derive(Default)]
struct Deeds<'a> {
    turn_starts_at: Option<i64>,
    durations: Vec<(i64, i64)>,
    said: Vec<&'a Said>,
    compactions: Vec<i64>,
}

impl Deeds<'_> {
    fn leave_out_durations_before_the_turn(&mut self) {
        let Some(start) = self.turn_starts_at else {
            return;
        };
        self.durations.retain(|&(_, to)| to > start);
        for (from, _) in &mut self.durations {
            *from = start.max(*from);
        }
    }

    fn events(&self) -> BTreeSet<i64> {
        let mut events: BTreeSet<_> = self.turn_starts_at.into_iter().collect();
        events.extend(&self.compactions);
        for said in &self.said {
            events.extend([said.from, said.to]);
            for tool in &said.tools {
                events.insert(tool.starts_at());
                events.extend(tool.end.map(|(end, _)| end));
            }
        }
        events
    }

    /// Whether the strand worked from this minute to the next.
    fn works_at(&self, events: &BTreeSet<i64>, minute: i64) -> bool {
        if self.durations.iter().any(|&(from, to)| from <= minute && minute < to) {
            return true;
        }
        let before = events.range(..=minute).next_back();
        let after = events.range(minute + 1..).next();
        let (Some(before), Some(after)) = (before, after) else {
            return false;
        };
        if self.durations.iter().any(|(_, to)| before <= to) {
            return false;
        }
        let is_busy = |said: &&Said| {
            let is_being_written = said.from <= minute && minute < said.to;
            is_being_written || said.tools.iter().any(|tool| tool.is_known_to_run_at(minute))
        };
        after - before <= 5 || self.said.iter().any(is_busy)
    }

    /// The message whose first or last record came latest, or else the first one to come.
    fn owner_at(&self, minute: i64) -> Option<&Said> {
        let latest_record = |said: &&&Said| {
            if said.from < said.to && said.to <= minute {
                (said.to, false)
            } else {
                (said.from, true)
            }
        };
        let begun = self.said.iter().filter(|said| said.from <= minute);
        let owner = begun.max_by_key(latest_record);
        owner.or_else(|| self.said.iter().min_by_key(|said| said.from)).copied()
    }
}

/// Every minute of the chosen hours in which each session was active, found by looking at each minute of each strand in turn.
fn active_minutes(work: &Work, choice: &Choice) -> BTreeSet<(i64, usize)> {
    let mut strands: BTreeMap<(usize, Strand), Deeds<'_>> = BTreeMap::new();
    for scene in &work.scenes {
        let deeds = strands.entry((scene.session, scene.strand)).or_default();
        deeds.said.extend(&scene.said);
        match scene.strand {
            Strand::Turn(_) => {
                deeds.durations.extend(&scene.durations);
                let starts = deeds.turn_starts_at.into_iter().chain(scene.turn_starts_at);
                deeds.turn_starts_at = starts.min();
            }
            Strand::Subagent(_) => deeds
                .compactions
                .extend(scene.compactions.iter().map(|(minute, _)| minute)),
            Strand::NoTurn => {}
        }
    }
    let mut active = BTreeSet::new();
    for ((session, strand), mut deeds) in strands {
        let thread = strand.kind();
        deeds.leave_out_durations_before_the_turn();
        let events = deeds.events();
        for minute in -200..MINUTES_OF_WORK + 200 {
            if !deeds.works_at(&events, minute) || !choice.has_hour(work, minute) {
                continue;
            }
            let is_chosen = match deeds.owner_at(minute) {
                Some(said) => choice.has_message(work, session, &thread, said),
                None => choice.has_work_without_message(work, session, &thread),
            };
            if is_chosen {
                active.insert((minute, session));
            }
        }
    }
    active
}

fn sessions_by_minute(active: &BTreeSet<(i64, usize)>, is_in: impl Fn(i64) -> bool) -> BTreeMap<i64, u64> {
    let mut sessions = BTreeMap::new();
    for &(minute, _) in active.iter().filter(|(minute, _)| is_in(*minute)) {
        *sessions.entry(minute).or_default() += 1;
    }
    sessions
}

fn assert_totals(
    totals: &Totals,
    work: &Work,
    choice: &Choice,
    active: &BTreeSet<(i64, usize)>,
    is_in: impl Fn(i64) -> bool,
) -> Result<(), TestCaseError> {
    let (mut nanodollars, mut priced_calls, mut unpriced_tokens, mut tokens) = (0, 0, 0, 0);
    let mut sessions = BTreeSet::new();
    for scene in &work.scenes {
        let has_message = |said: &&Said| {
            is_in(said.from)
                && choice.has_hour(work, said.from)
                && choice.has_message(work, scene.session, &scene.strand.kind(), said)
        };
        for said in scene.said.iter().filter(has_message) {
            sessions.insert(scene.session);
            let calls = said.model_calls.iter();
            for &(model, input, output) in calls.filter(|(model, ..)| allows(&choice.models, model)) {
                tokens += input + output;
                let price = match model {
                    Some("model-a") => 1,
                    Some("model-b") => 2,
                    _ => {
                        unpriced_tokens += input + output;
                        continue;
                    }
                };
                priced_calls += 1;
                nanodollars += price * (input + 10 * output);
            }
        }
    }
    let is_unknown = priced_calls == 0 && unpriced_tokens > 0;
    let cost = Cost {
        nanodollars: (!is_unknown).then_some(nanodollars),
        unpriced_tokens,
    };
    prop_assert_eq!(totals.usage.cost, cost);
    prop_assert_eq!(totals.usage.tokens.total(), tokens);
    prop_assert_eq!(totals.sessions, sessions.len() as u64);
    let active_minutes = sessions_by_minute(active, is_in).len();
    prop_assert_eq!(totals.active_ms, active_minutes as u64 * 60_000);
    Ok(())
}

/// Agrees with the simple way, minute by minute and message by message.
fn assert_is_true(work: &Work, choice: &Choice, overview: &Overview) -> Result<(), TestCaseError> {
    let active = active_minutes(work, choice);
    let (first, last) = choice.dates(work);
    let is_in = |minute: i64| (first..=last).contains(&work.local(minute).date());
    assert_totals(&overview.totals, work, choice, &active, is_in)?;

    let mut heatmap = [[0_u64; 24]; 7];
    let mut peaks: BTreeMap<i64, u64> = BTreeMap::new();
    let measured = &overview.concurrent_sessions.peaks;
    for (minute, sessions) in sessions_by_minute(&active, is_in) {
        let local = work.local(minute);
        heatmap[local.weekday().to_monday_zero_offset() as usize][local.hour() as usize] += 60_000;
        let moment = work.time(minute);
        let bucket = measured.iter().rev().find(|peak| peak.starts_at <= moment).unwrap();
        let peak = peaks.entry(bucket.starts_at).or_default();
        *peak = sessions.max(*peak);
    }
    prop_assert_eq!(overview.activity.active_ms, heatmap);
    for peak in measured {
        prop_assert_eq!(peak.sessions, peaks.get(&peak.starts_at).copied().unwrap_or(0));
    }

    let Some(previous) = overview.previous else {
        return Ok(());
    };
    let now = work.local(choice.now);
    let is_unfinished = is_in(choice.now);
    let compared_until = if is_unfinished { now.date() } else { last };
    let (previous_first, previous_last) = (
        days_after(first, -choice.days),
        days_after(compared_until, -choice.days),
    );
    prop_assert_eq!(previous.period.first, previous_first);
    prop_assert_eq!(previous.period.last, previous_last);
    let has_reached_the_time = |minute: &i64| {
        let local = work.local(*minute);
        local.date() == previous_last && local.time() >= now.time()
    };
    let mut minutes = choice.now - (choice.days + 1) * 24 * 60..choice.now;
    let stops_at = is_unfinished.then(|| minutes.find(has_reached_the_time).unwrap());
    prop_assert_eq!(previous.stops_at, stops_at.map(|minute| work.time(minute)));
    let is_in_previous = |minute: i64| {
        (previous_first..=previous_last).contains(&work.local(minute).date())
            && stops_at.is_none_or(|stops_at| minute < stops_at)
    };
    assert_totals(&previous.totals, work, choice, &active, is_in_previous)
}

/// Each session by itself, as if there were no other.
fn assert_sessions_are_true(
    work: &Work,
    choice: &Choice,
    page: &SessionPage,
    totals: &Totals,
) -> Result<(), TestCaseError> {
    let active = active_minutes(work, choice);
    let (first, last) = choice.dates(work);
    let is_in = |minute: i64| (first..=last).contains(&work.local(minute).date());
    prop_assert_eq!((page.total, page.rows.len() as u64), (totals.sessions, totals.sessions));
    for row in &page.rows {
        let number: usize = row.session.id.trim_start_matches("session-").parse().unwrap();
        let mut alone = work.clone();
        alone.scenes.retain(|scene| scene.session == number);
        let active = active
            .iter()
            .copied()
            .filter(|&(_, session)| session == number)
            .collect();
        let totals = Totals {
            usage: row.usage,
            sessions: 1,
            active_ms: row.active_ms,
        };
        assert_totals(&totals, &alone, choice, &active, is_in)?;

        let (mut branches, mut subagents) = (BTreeSet::new(), BTreeSet::new());
        let (mut calls, mut failed) = (0, 0);
        for scene in &alone.scenes {
            let has_started = |minute| is_in(minute) && choice.has_hour(work, minute);
            let said = scene.said.iter();
            for said in said.filter(|said| choice.has_message(work, number, &scene.strand.kind(), said)) {
                if has_started(said.from) {
                    branches.extend(said.branch);
                    subagents.extend(matches!(scene.strand, Strand::Subagent(_)).then_some(scene.strand));
                }
                let started = said.tools.iter().filter(|tool| has_started(tool.starts_at()));
                for tool in started {
                    calls += 1;
                    failed += u64::from(tool.has_ended_as(Outcome::Failed));
                }
            }
        }
        prop_assert_eq!(&row.branches, &branches.into_iter().collect::<Vec<_>>());
        prop_assert_eq!(row.subagents, subagents.len() as u64);
        prop_assert_eq!((row.tool_calls, row.failed_tool_calls), (calls, failed));
    }
    Ok(())
}

/// The smallest value that at least half of them don't exceed.
fn median(values: &[u64]) -> Option<u64> {
    let is_enough = |value: &&u64| 2 * values.iter().filter(|other| other <= value).count() >= values.len();
    values.iter().filter(is_enough).min().copied()
}

fn assert_efficiency_is_true(work: &Work, choice: &Choice, efficiency: &Efficiency) -> Result<(), TestCaseError> {
    let buckets = &efficiency.buckets;
    let (first, last) = choice.dates(work);
    let bucket_of = |minute: i64| {
        let is_in = (first..=last).contains(&work.local(minute).date()) && choice.has_hour(work, minute);
        let has_begun = |bucket: &EfficiencyBucket| bucket.starts_at <= work.time(minute);
        is_in.then(|| buckets.iter().rposition(has_begun).unwrap())
    };
    let mut threads: BTreeMap<_, Deeds<'_>> = BTreeMap::new();
    let mut outcomes = vec![(0, 0); buckets.len()];
    for scene in &work.scenes {
        let deeds = threads.entry((scene.session, scene.subagent())).or_default();
        deeds.said.extend(&scene.said);
        let said = scene.said.iter();
        let said = said.filter(|said| choice.has_message(work, scene.session, &scene.strand.kind(), said));
        for tool in said.flat_map(|said| &said.tools) {
            if let Some(bucket) = bucket_of(tool.starts_at()) {
                outcomes[bucket].0 += u64::from(tool.has_ended_as(Outcome::Succeeded));
                outcomes[bucket].1 += u64::from(tool.has_ended_as(Outcome::Failed));
            }
        }
    }
    let mut compactions = Vec::new();
    for scene in &work.scenes {
        let deeds = &threads[&(scene.session, scene.subagent())];
        for &(minute, size) in &scene.compactions {
            let is_chosen = match deeds.owner_at(minute) {
                Some(said) => choice.has_message(work, scene.session, &scene.strand.kind(), said),
                None => choice.has_work_without_message(work, scene.session, &scene.strand.kind()),
            };
            if is_chosen && bucket_of(minute).is_some() {
                compactions.push((work.time(minute), size));
            }
        }
    }
    let sizes: Vec<_> = compactions.iter().filter_map(|(_, size)| *size).collect();
    let found = &efficiency.compactions;
    prop_assert_eq!(found.total, compactions.len() as u64);
    prop_assert_eq!(found.median_tokens_before, median(&sizes));
    let listed = found.latest.iter().map(|one| (one.occurred_at, one.tokens_before));
    let mut listed: Vec<_> = listed.collect();
    prop_assert!(listed.is_sorted_by_key(|(occurred_at, _)| *occurred_at));
    listed.sort();
    compactions.sort();
    prop_assert_eq!(listed, compactions);
    for (bucket, outcomes) in buckets.iter().zip(outcomes) {
        prop_assert_eq!((bucket.succeeded_tool_calls, bucket.failed_tool_calls), outcomes);
    }
    Ok(())
}

pub fn total_of(costs: impl IntoIterator<Item = Cost>) -> (u64, u64) {
    costs.into_iter().fold((0, 0), |(nanodollars, unpriced_tokens), cost| {
        (
            nanodollars + cost.nanodollars.unwrap_or(0),
            unpriced_tokens + cost.unpriced_tokens,
        )
    })
}

fn assert_parts_add_up(replica: &Replica, filter: Filter, overview: &Overview) -> Result<(), TestCaseError> {
    let totals = overview.totals;
    let cost = total_of([totals.usage.cost]);
    let series = &overview.cost_over_time;
    prop_assert_eq!(total_of(series.buckets.iter().map(|bucket| bucket.cost)), cost);
    for (number, bucket) in series.buckets.iter().enumerate() {
        let stacked = total_of(series.stacks.iter().map(|stack| stack.costs[number]));
        prop_assert_eq!(stacked, total_of([bucket.cost]));
    }
    for rows in [&overview.by_project, &overview.by_model, &overview.by_subagent] {
        prop_assert_eq!(total_of(rows.iter().map(|row| row.usage.cost)), cost);
        let tokens: u64 = rows.iter().map(|row| row.usage.tokens.total()).sum();
        prop_assert_eq!(tokens, totals.usage.tokens.total());
        prop_assert!(rows.iter().all(|row| row.sessions <= totals.sessions));
    }
    let tools = tool_report(replica, filter);
    let calls: u64 = tools.rows.iter().map(|row| row.totals.calls).sum();
    prop_assert_eq!(calls, tools.total.calls);
    Ok(())
}

fn assert_report_adds_up(
    replica: &Replica,
    filter: Filter,
    by: Dimension,
    totals: &Totals,
) -> Result<(), TestCaseError> {
    let report = report(replica, filter, by);
    prop_assert_eq!(report.total, *totals);
    let costs = report.rows.iter().map(|row| row.totals.usage.cost);
    prop_assert_eq!(total_of(costs), total_of([totals.usage.cost]));
    let active_ms: u64 = report.rows.iter().map(|row| row.totals.active_ms).sum();
    let sessions: u64 = report.rows.iter().map(|row| row.totals.sessions).sum();
    match by {
        Dimension::Day => prop_assert_eq!(active_ms, totals.active_ms),
        // Messages without a model call are in no row.
        Dimension::Model => {}
        _ => {
            prop_assert!(active_ms >= totals.active_ms);
            prop_assert!(sessions >= totals.sessions);
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 10, ..ProptestConfig::default() })]

    #[test]
    fn numbers_add_up_and_are_true(work in work(), choices in vec(choice(), 3)) {
        let (fixture, replica) = copy_of(work.batches());
        for choice in &choices {
            let filter = choice.filter(&work);
            let overview = overview_at(&replica, filter.clone(), work.time(choice.now));
            assert_is_true(&work, choice, &overview)?;
            assert_parts_add_up(&replica, filter.clone(), &overview)?;
            assert_sessions_are_true(&work, choice, &sessions(&replica, filter.clone()), &overview.totals)?;
            assert_efficiency_is_true(&work, choice, &efficiency(&fixture, &replica, filter.clone()))?;
            assert_report_adds_up(&replica, filter, choice.by, &overview.totals)?;
        }
    }
}
