use std::iter;

use super::{
    Finding,
    rules::{ContextPressure, Found, LowCacheHits, OversizedResults, RepeatedFailures, RepeatedReads, SlowTools},
};
use crate::{Outcome, SessionKey, ThreadId, Timestamp, ToolKind};

#[derive(Debug, Clone, Copy)]
pub struct CallFacts<'a> {
    pub thread: &'a ThreadId,
    /// The agent's own ID for the call.
    pub id: &'a str,
    pub tool: &'a str,
    pub kind: ToolKind,
    pub descriptor: Option<&'a str>,
    pub started_at: Timestamp,
    pub has_exact_start: bool,
    pub ended_at: Option<Timestamp>,
    pub outcome: Option<Outcome>,
    pub result_bytes: Option<u64>,
    /// Whether it passes the filter that the findings are wanted for.
    pub passes_filter: bool,
}

/// One internal step of a message. Neither an advisor call nor a client request is one.
#[derive(Debug, Clone, Copy)]
pub struct StepFacts<'a, M> {
    pub thread: &'a ThreadId,
    pub message: M,
    /// When the message began.
    pub occurred_at: Timestamp,
    /// New input, cache reads and cache writes.
    pub context_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_5m_tokens: u64,
    pub cache_write_1h_tokens: u64,
    pub passes_filter: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct CompactionFacts<'a> {
    pub thread: &'a ThreadId,
    /// The agent's own ID for it.
    pub id: &'a str,
    pub occurred_at: Timestamp,
    pub tokens_before: Option<u64>,
    pub passes_filter: bool,
}

/// What has to be looked up about a message with a low cache hit rate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissedCache {
    /// The agent's own ID for the message.
    pub message_id: String,
    /// What the context tokens of all its steps that weren't read from the cache cost above the price of reading them
    /// from there. `None` if a step is unpriced or a rate isn't known.
    pub avoidable_nanodollars: Option<u64>,
}

/// Applies every rule to the facts of one session, which are added in the order of time: first all its compactions, and
/// then its steps and tool calls, in any order between those two. The steps of a message follow one another.
///
/// The rules see everything, but a finding counts only if something that is involved in it passes the filter.
///
/// It keeps only what may still become a finding. `M` is whatever the caller knows a message by.
#[derive(Debug)]
pub struct Detector<M> {
    repeated_failures: RepeatedFailures,
    oversized_results: OversizedResults,
    repeated_reads: RepeatedReads,
    low_cache_hits: LowCacheHits<M>,
    context_pressure: ContextPressure,
    slow_tools: SlowTools,
    found: Vec<Found>,
}

impl<M> Default for Detector<M> {
    fn default() -> Self {
        Self {
            repeated_failures: RepeatedFailures::default(),
            oversized_results: OversizedResults::default(),
            repeated_reads: RepeatedReads::default(),
            low_cache_hits: LowCacheHits::default(),
            context_pressure: ContextPressure::default(),
            slow_tools: SlowTools::default(),
            found: Vec::new(),
        }
    }
}

impl<M: Copy + PartialEq> Detector<M> {
    pub fn add_compaction(&mut self, compaction: &CompactionFacts<'_>) {
        self.context_pressure.add(compaction);
        self.low_cache_hits.add_compaction(compaction);
    }

    pub fn add_step(&mut self, step: &StepFacts<'_, M>) {
        self.low_cache_hits.add_step(step);
    }

    pub fn add_tool_call(&mut self, call: &CallFacts<'_>) {
        self.found.extend(self.repeated_failures.add(call));
        self.found.extend(self.repeated_reads.add(call));
        self.oversized_results.add(call);
        self.slow_tools.add(call);
    }

    /// Returns every finding that counts, in the order of [`Finding::compare`]. Only the messages of one about low cache
    /// hit rates are looked up.
    pub fn finish<E>(
        self,
        session: &SessionKey,
        look_up: impl FnMut(M) -> Result<MissedCache, E>,
    ) -> Result<Vec<Finding>, E> {
        let found = iter::empty()
            .chain(self.found)
            .chain(self.repeated_failures.finish())
            .chain(self.repeated_reads.finish())
            .chain(self.oversized_results.finish())
            .chain(self.slow_tools.finish())
            .chain(self.context_pressure.finish())
            .chain(self.low_cache_hits.finish(look_up)?);
        let found = found.filter(Found::passes_filter);
        let mut findings: Vec<_> = found.map(|found| found.of(session)).collect();
        findings.sort_unstable_by(Finding::compare);
        Ok(findings)
    }
}
