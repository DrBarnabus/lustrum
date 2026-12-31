//! What `session --json` prints. It is converted from the model's types, so that a change to the protocol doesn't change
//! it by itself.
//!
//! Times are in UTC, as RFC 3339.

use std::cmp::Reverse;

use lustrum_model::{self as model, Outcome, ThreadDetail, ThreadId, ToolCallDetail, ToolKind};
use serde::Serialize;

use crate::{
    dates,
    finding::{Descriptor, Findings, Subagent},
    output::List,
    project::Project,
    spent::{self, Spent},
};

/// Of the slowest calls, and of those with the largest results.
const MOST_CALLS: usize = 5;

#[derive(Debug, Serialize)]
pub struct Session {
    pub agent_type: String,
    pub id: String,
    pub title: Option<String>,
    pub project: Option<Project>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    /// Numbers can then be too low.
    pub is_importing: bool,
    /// `false` if the latest calls may be missing.
    pub is_synced: Option<bool>,
    pub cost_basis: &'static str,
    #[serde(flatten)]
    pub spent: Spent,
    pub context_tokens: Option<u64>,
    pub active_ms: u64,
    pub combined_subagent_ms: u64,
    /// The cost that the agent recorded, less `cost_usd`.
    pub unattributed_cost_usd: Option<f64>,
    pub tool_calls: u64,
    pub failed_tool_calls: u64,
    pub denied_tool_calls: u64,
    /// Without those of tools that wait for a person or a subagent.
    pub slowest_tool_calls: Vec<Call>,
    /// Of those that ran and finished.
    pub largest_tool_calls: Vec<Call>,
    /// The main thread first, and then the most costly.
    pub threads: List<Thread>,
    /// How many of the unpriced tokens are in threads that aren't in `threads`.
    pub omitted_unpriced_tokens: u64,
    pub findings: Findings,
    #[serde(skip)]
    pub has_subagents: bool,
    #[serde(skip)]
    pub started: Option<i64>,
    #[serde(skip)]
    pub ended: Option<i64>,
    #[serde(skip)]
    pub unattributed_nanodollars: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct Call {
    /// The agent's own ID for the call.
    pub id: String,
    pub tool: String,
    pub descriptor: Option<String>,
    /// `false` for a shell command whose program isn't certain, which has a `descriptor` of `None`.
    pub is_descriptor_known: bool,
    /// `None` for the main thread.
    pub subagent: Option<Subagent>,
    pub started_at: Option<String>,
    /// `succeeded`, `failed` or `denied`, or `None` if it hasn't finished.
    pub outcome: Option<&'static str>,
    pub elapsed_ms: Option<u64>,
    pub may_include_waiting: bool,
    pub result_bytes: Option<u64>,
    #[serde(skip)]
    pub started: i64,
}

#[derive(Debug, Serialize)]
pub struct Thread {
    /// `None` for the main thread.
    pub subagent: Option<Subagent>,
    pub model: Option<String>,
    #[serde(flatten)]
    pub spent: Spent,
    pub context_tokens: Option<u64>,
    pub active_ms: u64,
}

impl Session {
    pub fn new(detail: model::SessionDetail, is_importing: bool, limit: usize) -> Self {
        let model::SessionDetail {
            summary,
            is_synced,
            ended_at,
            context_tokens,
            combined_subagent_ms,
            unattributed_nanodollars,
            tools,
            mut threads,
            findings,
            client_version: _,
            transcript: _,
        } = detail;
        let kinds: Vec<_> = threads
            .iter()
            .map(|thread| (thread.thread.clone(), thread.subagent_type.clone()))
            .collect();
        let kind_of = |id: &ThreadId| {
            let found = kinds.iter().find(|(thread, _)| thread == id);
            found.and_then(|(_, kind)| kind.clone())
        };
        let calls: Vec<(&ThreadId, &ToolCallDetail)> = threads
            .iter()
            .flat_map(|thread| thread.tool_calls.iter().map(|call| (&thread.thread, call)))
            .collect();
        let is_shell = |name: &str| {
            tools
                .iter()
                .any(|row| row.tool.name == name && row.tool.kind == ToolKind::Shell)
        };
        let call_of = |&(thread, call): &(&ThreadId, &ToolCallDetail)| {
            let descriptor = Descriptor::of(is_shell(&call.tool), &call.tool, call.descriptor.as_deref());
            let (descriptor, is_descriptor_known) = descriptor.in_json();
            Call {
                id: call.id.clone(),
                tool: call.tool.clone(),
                descriptor,
                is_descriptor_known,
                subagent: Subagent::of(thread, kind_of),
                started_at: dates::utc(call.started_at),
                outcome: call.outcome.map(outcome_name),
                elapsed_ms: call.elapsed_ms(),
                may_include_waiting: !call.has_exact_start,
                result_bytes: call.result_bytes,
                started: call.started_at,
            }
        };
        let waits_for_others = |name: &str| {
            tools
                .iter()
                .any(|row| row.tool.name == name && row.tool.kind.waits_for_others())
        };
        let timed = calls
            .iter()
            .filter(|(_, call)| !waits_for_others(&call.tool) && call.elapsed_ms().is_some());
        let slowest_tool_calls = largest_by(timed, |call| call.elapsed_ms()).map(call_of).collect();
        let sized = calls
            .iter()
            .filter(|(_, call)| call.outcome.is_some_and(Outcome::has_run) && call.result_bytes.is_some());
        let largest_tool_calls = largest_by(sized, |call| call.result_bytes).map(call_of).collect();

        threads.sort_by_key(|thread| {
            (
                thread.thread != ThreadId::Main,
                Reverse(thread.usage.cost.nanodollars),
                Reverse(thread.usage.tokens.total()),
            )
        });
        let count = threads.len() as u64;
        let has_subagents = threads.iter().any(|thread| thread.thread != ThreadId::Main);
        let omitted_unpriced_tokens = threads
            .iter()
            .skip(limit)
            .map(|thread| thread.usage.cost.unpriced_tokens)
            .sum();
        let threads = threads.into_iter().take(limit).map(thread_of).collect();

        Self {
            agent_type: summary.session.agent_type,
            id: summary.session.id,
            title: summary.title,
            project: summary.project.as_ref().map(Project::of),
            started_at: summary.started_at.and_then(dates::utc),
            ended_at: ended_at.and_then(dates::utc),
            is_importing,
            is_synced,
            cost_basis: "api_equivalent",
            spent: Spent::of(summary.usage),
            context_tokens,
            active_ms: summary.active_ms,
            combined_subagent_ms,
            unattributed_cost_usd: unattributed_nanodollars.map(|nanodollars| spent::dollars(nanodollars as f64)),
            tool_calls: summary.tool_calls,
            failed_tool_calls: summary.failed_tool_calls,
            denied_tool_calls: tools.iter().map(|row| row.totals.denied).sum(),
            slowest_tool_calls,
            largest_tool_calls,
            threads: List::new(count, threads),
            omitted_unpriced_tokens,
            findings: Findings::new(findings, limit, is_shell, |_, thread| kind_of(thread)),
            has_subagents,
            started: summary.started_at,
            ended: ended_at,
            unattributed_nanodollars,
        }
    }
}

/// The first few by `amount`, the largest first, and the earliest of those that are equal.
fn largest_by<'a, 'b: 'a>(
    calls: impl Iterator<Item = &'a (&'b ThreadId, &'b ToolCallDetail)>,
    amount: impl Fn(&ToolCallDetail) -> Option<u64>,
) -> impl Iterator<Item = &'a (&'b ThreadId, &'b ToolCallDetail)> {
    let mut calls: Vec<_> = calls.collect();
    calls.sort_by_key(|(_, call)| (Reverse(amount(call)), call.started_at, &call.id));
    calls.into_iter().take(MOST_CALLS)
}

fn outcome_name(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Succeeded => "succeeded",
        Outcome::Failed => "failed",
        Outcome::Denied => "denied",
    }
}

fn thread_of(thread: ThreadDetail) -> Thread {
    Thread {
        subagent: Subagent::of(&thread.thread, |_| thread.subagent_type.clone()),
        model: thread.model,
        spent: Spent::of(thread.usage),
        context_tokens: thread.context_tokens,
        active_ms: thread.active_ms,
    }
}
