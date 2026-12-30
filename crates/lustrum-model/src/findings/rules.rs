use std::{
    borrow::Cow,
    cmp::Reverse,
    collections::{BTreeMap, HashMap, VecDeque},
};

use super::{
    COMPACTIONS_IN_A_SESSION, Evidence, FAILURES_IN_A_ROW, Finding, Involved, JUDGED_CONTEXT_TOKENS,
    LARGEST_RESULT_BYTES, LONGEST_CALL_MS, LOWEST_CACHE_HIT_PERCENT, MOST_INVOLVED, READS_WITHOUT_AN_EDIT,
    detector::{CallFacts, CompactionFacts, MissedCache, StepFacts},
};
use crate::{
    Outcome, SessionKey, ThreadId, Timestamp, ToolKind,
    activity::{has_run_throughout, length},
};

/// What a finding is about, added in the order of time.
#[derive(Debug)]
struct Group {
    count: u64,
    first_at: Timestamp,
    last_at: Timestamp,
    /// The weight of each.
    listed: Vec<(u64, Involved)>,
    /// Whether any does, listed or not.
    passes_filter: bool,
}

struct Member {
    weight: u64,
    involved: Involved,
    passes_filter: bool,
}

impl Group {
    fn new(first: Member) -> Self {
        Self {
            count: 1,
            first_at: first.involved.occurred_at,
            last_at: first.involved.occurred_at,
            listed: vec![(first.weight, first.involved)],
            passes_filter: first.passes_filter,
        }
    }

    fn add(&mut self, next: Member) {
        self.count += 1;
        self.last_at = next.involved.occurred_at;
        self.passes_filter |= next.passes_filter;
        self.listed.push((next.weight, next.involved));
        if self.listed.len() > MOST_INVOLVED {
            let numbered = self.listed.iter().enumerate();
            let least = numbered.min_by_key(|(index, (weight, _))| (*weight, Reverse(*index)));
            if let Some((index, _)) = least {
                self.listed.remove(index);
            }
        }
    }

    fn found(self, thread: Option<ThreadId>, evidence: Evidence) -> Found {
        Found {
            thread,
            evidence,
            group: self,
            avoidable_nanodollars: None,
        }
    }
}

/// A finding of a session that isn't named yet.
#[derive(Debug)]
pub struct Found {
    thread: Option<ThreadId>,
    evidence: Evidence,
    group: Group,
    avoidable_nanodollars: Option<u64>,
}

impl Found {
    pub fn passes_filter(&self) -> bool {
        self.group.passes_filter
    }

    pub fn of(self, session: &SessionKey) -> Finding {
        Finding {
            session: session.clone(),
            thread: self.thread,
            evidence: self.evidence,
            first_at: self.group.first_at,
            last_at: self.group.last_at,
            involved: self.group.listed.into_iter().map(|(_, involved)| involved).collect(),
            avoidable_nanodollars: self.avoidable_nanodollars,
        }
    }
}

impl CallFacts<'_> {
    fn member(&self, weight: u64) -> Member {
        Member {
            weight,
            involved: Involved {
                thread: self.thread.clone(),
                id: self.id.to_owned(),
                occurred_at: self.started_at,
            },
            passes_filter: self.passes_filter,
        }
    }

    fn called(&self) -> Called {
        let descriptor = self.descriptor.map(str::to_owned);
        (self.thread.clone(), self.tool.to_owned(), descriptor)
    }
}

#[derive(Debug, Default)]
pub struct RepeatedFailures {
    /// Those that no success has ended yet.
    rows: BTreeMap<Called, Group>,
}

/// A thread, a tool and a descriptor.
type Called = (ThreadId, String, Option<String>);

impl RepeatedFailures {
    /// Returns the row that the call ends, if that is a finding.
    pub fn add(&mut self, call: &CallFacts<'_>) -> Option<Found> {
        match call.outcome? {
            Outcome::Failed => {
                self.rows
                    .entry(call.called())
                    .and_modify(|failures| failures.add(call.member(0)))
                    .or_insert_with(|| Group::new(call.member(0)));
                None
            }
            Outcome::Succeeded if self.rows.is_empty() => None,
            Outcome::Succeeded => self.rows.remove_entry(&call.called()).and_then(found_failures),
            Outcome::Denied => None,
        }
    }

    pub fn finish(self) -> impl Iterator<Item = Found> {
        self.rows.into_iter().filter_map(found_failures)
    }
}

fn found_failures(((thread, tool, descriptor), group): (Called, Group)) -> Option<Found> {
    let evidence = Evidence::RepeatedFailure {
        tool,
        descriptor,
        failures: group.count,
    };
    (group.count >= FAILURES_IN_A_ROW).then(|| group.found(Some(thread), evidence))
}

#[derive(Debug, Default)]
pub struct OversizedResults {
    by_tool: BTreeMap<(ThreadId, String), Sum>,
}

/// Of calls, with how many bytes or milliseconds each has.
#[derive(Debug)]
struct Sum {
    calls: Group,
    largest: u64,
    total: u64,
}

impl Sum {
    fn new(amount: u64, call: &CallFacts<'_>) -> Self {
        Self {
            calls: Group::new(call.member(amount)),
            largest: amount,
            total: amount,
        }
    }

    fn add(&mut self, amount: u64, call: &CallFacts<'_>) {
        self.calls.add(call.member(amount));
        self.largest = self.largest.max(amount);
        self.total = self.total.saturating_add(amount);
    }
}

const IMAGE_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

impl OversizedResults {
    pub fn add(&mut self, call: &CallFacts<'_>) {
        let bytes = call.result_bytes.filter(|bytes| *bytes > LARGEST_RESULT_BYTES);
        let (Some(bytes), true) = (bytes, call.outcome.is_some_and(Outcome::has_run)) else {
            return;
        };
        if call.kind == ToolKind::FileRead && call.descriptor.is_some_and(is_image) {
            return;
        }
        self.by_tool
            .entry((call.thread.clone(), call.tool.to_owned()))
            .and_modify(|sum| sum.add(bytes, call))
            .or_insert_with(|| Sum::new(bytes, call));
    }

    pub fn finish(self) -> impl Iterator<Item = Found> {
        self.by_tool.into_iter().map(|((thread, tool), sum)| {
            let evidence = Evidence::OversizedResult {
                tool,
                results: sum.calls.count,
                largest_bytes: sum.largest,
                total_bytes: sum.total,
            };
            sum.calls.found(Some(thread), evidence)
        })
    }
}

fn is_image(path: &str) -> bool {
    let extension = path.rsplit_once('.').map(|(_, extension)| extension);
    extension.is_some_and(|extension| {
        IMAGE_EXTENSIONS
            .iter()
            .any(|image| extension.eq_ignore_ascii_case(image))
    })
}

#[derive(Debug, Default)]
pub struct SlowTools {
    by_descriptor: BTreeMap<Called, Sum>,
}

impl SlowTools {
    pub fn add(&mut self, call: &CallFacts<'_>) {
        if !has_run_throughout(call.kind, call.has_exact_start, call.outcome) {
            return;
        }
        let elapsed_ms = call.ended_at.map(|ended_at| length(&(call.started_at..ended_at)));
        let Some(elapsed_ms) = elapsed_ms.filter(|elapsed_ms| *elapsed_ms > LONGEST_CALL_MS) else {
            return;
        };
        self.by_descriptor
            .entry(call.called())
            .and_modify(|sum| sum.add(elapsed_ms, call))
            .or_insert_with(|| Sum::new(elapsed_ms, call));
    }

    pub fn finish(self) -> impl Iterator<Item = Found> {
        self.by_descriptor.into_iter().map(|((thread, tool, descriptor), sum)| {
            let evidence = Evidence::SlowTool {
                tool,
                descriptor,
                calls: sum.calls.count,
                longest_ms: sum.largest,
                total_ms: sum.total,
            };
            sum.calls.found(Some(thread), evidence)
        })
    }
}

#[derive(Debug, Default)]
pub struct RepeatedReads {
    /// By file, those since the last edit.
    by_file: HashMap<String, BTreeMap<AlikeReads, Reads>>,
}

/// A thread and the size of the result.
type AlikeReads = (ThreadId, u64);

#[derive(Debug)]
struct Reads {
    path: String,
    reads: Group,
}

impl RepeatedReads {
    /// Returns the reads that an edit ends, as far as they are findings.
    pub fn add(&mut self, call: &CallFacts<'_>) -> impl Iterator<Item = Found> + use<> {
        let edited = call.descriptor.and_then(|path| match (call.kind, call.outcome) {
            (ToolKind::FileRead, Some(Outcome::Succeeded)) => {
                self.add_read(path, call);
                None
            }
            // One that hasn't finished may have changed the file.
            (ToolKind::FileEdit, Some(Outcome::Succeeded) | None) => self.by_file.remove(&*file(path)),
            _ => None,
        });
        edited.into_iter().flatten().filter_map(found_reads)
    }

    fn add_read(&mut self, path: &str, call: &CallFacts<'_>) {
        let Some(result_bytes) = call.result_bytes else {
            return;
        };
        let of_file = self.by_file.entry(file(path).into_owned()).or_default();
        of_file
            .entry((call.thread.clone(), result_bytes))
            .and_modify(|reads| reads.reads.add(call.member(0)))
            .or_insert_with(|| Reads {
                path: path.to_owned(),
                reads: Group::new(call.member(0)),
            });
    }

    pub fn finish(self) -> impl Iterator<Item = Found> {
        self.by_file.into_values().flatten().filter_map(found_reads)
    }
}

/// Agents on Windows write the same path with either kind of slash, and with a drive letter of either case. Elsewhere, a
/// backslash is part of a name.
fn file(path: &str) -> Cow<'_, str> {
    let mut start = path.chars();
    let is_windows = match (start.next(), start.next(), start.next()) {
        (Some(drive), Some(':'), Some('\\' | '/')) => drive.is_ascii_alphabetic(),
        (Some('\\'), Some('\\'), _) => true,
        _ => false,
    };
    if !is_windows {
        return path.into();
    }
    let mut path = path.replace('\\', "/");
    if let Some(drive) = path.get_mut(..1) {
        drive.make_ascii_uppercase();
    }
    path.into()
}

fn found_reads(((thread, result_bytes), Reads { path, reads: group }): (AlikeReads, Reads)) -> Option<Found> {
    let evidence = Evidence::RepeatedRead {
        path,
        reads: group.count,
        result_bytes,
    };
    (group.count >= READS_WITHOUT_AN_EDIT).then(|| group.found(Some(thread), evidence))
}

#[derive(Debug, Default)]
pub struct ContextPressure {
    compactions: Option<Group>,
    in_subagents: u64,
    largest_tokens_before: Option<u64>,
}

impl ContextPressure {
    pub fn add(&mut self, compaction: &CompactionFacts<'_>) {
        let member = Member {
            weight: 0,
            involved: Involved {
                thread: compaction.thread.clone(),
                id: compaction.id.to_owned(),
                occurred_at: compaction.occurred_at,
            },
            passes_filter: compaction.passes_filter,
        };
        match &mut self.compactions {
            Some(compactions) => compactions.add(member),
            None => self.compactions = Some(Group::new(member)),
        }
        self.in_subagents += u64::from(*compaction.thread != ThreadId::Main);
        self.largest_tokens_before = self.largest_tokens_before.max(compaction.tokens_before);
    }

    pub fn finish(self) -> Option<Found> {
        let group = self
            .compactions
            .filter(|group| group.count >= COMPACTIONS_IN_A_SESSION)?;
        let evidence = Evidence::ContextPressure {
            compactions: group.count,
            in_subagents: self.in_subagents,
            largest_tokens_before: self.largest_tokens_before,
        };
        Some(group.found(None, evidence))
    }
}

#[derive(Debug)]
pub struct LowCacheHits<M> {
    threads: BTreeMap<ThreadId, CacheUse<M>>,
}

/// How one thread used the cache.
#[derive(Debug)]
struct CacheUse<M> {
    /// Those after the last message that was judged.
    compactions: VecDeque<Timestamp>,
    /// When the last message that was judged began.
    used_at: Option<Timestamp>,
    /// That of the latest write.
    lifetime: Option<Lifetime>,
    /// Its later steps may still be missing.
    latest: Option<MessageUse<M>>,
    low: Vec<MessageUse<M>>,
}

/// How long a cache is kept after it was last used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lifetime {
    FiveMinutes,
    OneHour,
}

impl Lifetime {
    fn ms(self) -> u64 {
        match self {
            Self::FiveMinutes => 5 * 60_000,
            Self::OneHour => 60 * 60_000,
        }
    }
}

#[derive(Debug)]
struct MessageUse<M> {
    message: M,
    occurred_at: Timestamp,
    /// That of its last step.
    context_tokens: u64,
    cache_read_tokens: u64,
    uncached_tokens: u64,
    written_5m_tokens: u64,
    written_1h_tokens: u64,
    /// That of the cache, if the message began longer than that after the one before it.
    outlived: Option<Lifetime>,
    passes_filter: bool,
}

impl<M> Default for LowCacheHits<M> {
    fn default() -> Self {
        Self {
            threads: BTreeMap::new(),
        }
    }
}

impl<M> Default for CacheUse<M> {
    fn default() -> Self {
        Self {
            compactions: VecDeque::new(),
            used_at: None,
            lifetime: None,
            latest: None,
            low: Vec::new(),
        }
    }
}

impl<M: Copy + PartialEq> LowCacheHits<M> {
    pub fn add_compaction(&mut self, compaction: &CompactionFacts<'_>) {
        let thread = self.threads.entry(compaction.thread.clone()).or_default();
        thread.compactions.push_back(compaction.occurred_at);
    }

    pub fn add_step(&mut self, step: &StepFacts<'_, M>) {
        let StepFacts {
            context_tokens,
            cache_read_tokens,
            cache_write_5m_tokens,
            cache_write_1h_tokens,
            ..
        } = *step;
        let uncached_tokens = context_tokens.saturating_sub(cache_read_tokens);
        let thread = self.threads.entry(step.thread.clone()).or_default();
        match &mut thread.latest {
            Some(latest) if latest.message == step.message => {
                latest.context_tokens = context_tokens;
                latest.cache_read_tokens = latest.cache_read_tokens.saturating_add(cache_read_tokens);
                latest.uncached_tokens = latest.uncached_tokens.saturating_add(uncached_tokens);
                latest.written_5m_tokens = latest.written_5m_tokens.saturating_add(cache_write_5m_tokens);
                latest.written_1h_tokens = latest.written_1h_tokens.saturating_add(cache_write_1h_tokens);
            }
            _ => {
                thread.judge_latest();
                thread.latest = Some(MessageUse {
                    message: step.message,
                    occurred_at: step.occurred_at,
                    context_tokens,
                    cache_read_tokens,
                    uncached_tokens,
                    written_5m_tokens: cache_write_5m_tokens,
                    written_1h_tokens: cache_write_1h_tokens,
                    outlived: None,
                    passes_filter: step.passes_filter,
                });
            }
        }
    }

    pub fn finish<E>(self, mut look_up: impl FnMut(M) -> Result<MissedCache, E>) -> Result<Vec<Found>, E> {
        let mut found = Vec::new();
        for (thread, mut cache) in self.threads {
            cache.judge_latest();
            found.extend(found_misses(thread, cache.low, &mut look_up)?);
        }
        Ok(found)
    }
}

impl<M> CacheUse<M> {
    fn judge_latest(&mut self) {
        // Without a context it never reached the model, and so left nothing in the cache.
        let Some(mut message) = self.latest.take().filter(|message| message.context_tokens > 0) else {
            return;
        };
        let used_at = self.used_at.replace(message.occurred_at);
        // A message can't outlive what it writes itself.
        let lifetime = self.lifetime;
        self.lifetime = message.lifetime_of_writes().or(lifetime);
        message.outlived = used_at.zip(lifetime).and_then(|(used_at, lifetime)| {
            let elapsed_ms = length(&(used_at..message.occurred_at));
            (elapsed_ms > lifetime.ms()).then_some(lifetime)
        });
        let mut can_hit = used_at.is_some();
        while self.compactions.front().is_some_and(|at| *at <= message.occurred_at) {
            self.compactions.pop_front();
            can_hit = false;
        }
        if can_hit && message.context_tokens > JUDGED_CONTEXT_TOKENS && message.has_low_hit_rate() {
            self.low.push(message);
        }
    }
}

impl<M> MessageUse<M> {
    fn has_low_hit_rate(&self) -> bool {
        let read = u128::from(self.cache_read_tokens);
        let all = read + u128::from(self.uncached_tokens);
        read * 100 < all * u128::from(LOWEST_CACHE_HIT_PERCENT)
    }

    /// That of the larger part, if it wrote for both. `None` if it wrote nothing.
    fn lifetime_of_writes(&self) -> Option<Lifetime> {
        match (self.written_5m_tokens, self.written_1h_tokens) {
            (0, 0) => None,
            (short, long) if short > long => Some(Lifetime::FiveMinutes),
            _ => Some(Lifetime::OneHour),
        }
    }
}

fn found_misses<M, E>(
    thread: ThreadId,
    messages: Vec<MessageUse<M>>,
    look_up: &mut impl FnMut(M) -> Result<MissedCache, E>,
) -> Result<Option<Found>, E> {
    if !messages.iter().any(|message| message.passes_filter) {
        return Ok(None);
    }
    let mut group: Option<Group> = None;
    let (mut cache_read_tokens, mut uncached_tokens) = (0_u64, 0_u64);
    let (mut after_5m_lifetime, mut after_1h_lifetime) = (0, 0);
    let mut avoidable_nanodollars = Some(0_u64);
    for message in messages {
        cache_read_tokens = cache_read_tokens.saturating_add(message.cache_read_tokens);
        uncached_tokens = uncached_tokens.saturating_add(message.uncached_tokens);
        match message.outlived {
            Some(Lifetime::FiveMinutes) => after_5m_lifetime += 1,
            Some(Lifetime::OneHour) => after_1h_lifetime += 1,
            None => {}
        }
        let missed = look_up(message.message)?;
        avoidable_nanodollars = avoidable_nanodollars
            .zip(missed.avoidable_nanodollars)
            .and_then(|(sum, more)| sum.checked_add(more));
        let member = Member {
            weight: message.uncached_tokens,
            involved: Involved {
                thread: thread.clone(),
                id: missed.message_id,
                occurred_at: message.occurred_at,
            },
            passes_filter: message.passes_filter,
        };
        match &mut group {
            Some(group) => group.add(member),
            None => group = Some(Group::new(member)),
        }
    }
    Ok(group.map(|group| {
        let evidence = Evidence::LowCacheHit {
            messages: group.count,
            cache_read_tokens,
            uncached_tokens,
            after_5m_lifetime,
            after_1h_lifetime,
        };
        Found {
            avoidable_nanodollars,
            ..group.found(Some(thread), evidence)
        }
    }))
}
