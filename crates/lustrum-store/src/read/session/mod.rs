//! Everything about one session, from the rows that belong to it.

mod missed_cache;
mod names;
mod rows;
mod search;
#[cfg(test)]
mod tests;

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
};

use lustrum_model::{
    ContextSize, FirstOf, SessionDetail, SessionRow, ThreadDetail, ThreadId, TimeSpan, Timestamp, Tool, ToolCallDetail,
    ToolRow, ToolTotals, TranscriptLocation, TurnDetail, Usage, UsageSum,
    activity::{Strand, has_run_throughout, length, united},
    findings::{CallFacts, CompactionFacts, Detector, StepFacts},
};
use rusqlite::{OptionalExtension, params};

use super::{Snapshot, rows::FromRow};
use crate::ReadError;
pub use missed_cache::MissedCaches;
pub use names::SessionNames;

/// Of one session. Keeps an answer well within the size that can be sent.
pub const MOST_LISTED_CALLS: usize = 20_000;

/// What a main thread does outside its turns, and all that a subagent does.
const NO_TURN: i64 = 0;

impl Snapshot<'_> {
    /// If several agents have a session with that ID, `None` stands for the one with the latest event.
    pub fn find_session(&self, id: &str, agent_type: Option<&str>) -> Result<Option<i64>, ReadError> {
        let mut statement = self.transaction.prepare_cached(rows::FIND)?;
        let found = statement.query_row(params![id, agent_type], |row| row.get(0));
        Ok(found.optional()?)
    }

    /// The names of the sources that ever had a transcript of the session, and whether they still have one.
    pub fn sources_of_session(&self, session_id: i64) -> Result<BTreeMap<String, bool>, ReadError> {
        let mut statement = self.transaction.prepare_cached(rows::SOURCES)?;
        let names = statement.query_map([session_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(names.collect::<rusqlite::Result<_>>()?)
    }

    /// Leaves it to the caller to say whether the session is synced.
    pub fn session(&self, session_id: i64) -> Result<SessionDetail, ReadError> {
        let mut threads = Threads::read(self, session_id)?;
        threads.add_turns(self, session_id)?;
        let branches = threads.add_messages(self, session_id)?;
        let mut detector = Detector::default();
        threads.add_compactions(self, session_id, &mut detector)?;
        let sum = threads.add_model_calls(self, session_id, &mut detector)?;
        let tools = threads.add_tool_calls(self, session_id, &mut detector)?;

        let transcript = self.transcript(session_id)?;
        let unattributed_nanodollars = self.unattributed(session_id, &sum)?;
        let failed_tool_calls = tools.iter().map(|tool| tool.totals.failed).sum();
        let tool_calls = tools.iter().map(|tool| tool.totals.calls).sum();
        let subagents_in_use = threads.subagents_in_use();
        let (active_ms, threads) = threads.finish()?;
        let (main, subagents): (Vec<_>, Vec<_>) = threads.iter().partition(|thread| thread.thread == ThreadId::Main);
        let context_tokens = main.first().and_then(|main| main.context_tokens);
        let combined_subagent_ms = subagents.iter().map(|thread| thread.active_ms).sum();

        let session = self.session_row(session_id)?;
        let mut missed_caches = MissedCaches::new(self);
        let findings = detector.finish(&session.key, |message_id| missed_caches.look_up(message_id))?;
        Ok(SessionDetail {
            summary: SessionRow {
                session: session.key,
                title: session.title,
                project: session.project,
                started_at: session.first_event_at,
                branches: branches.into_iter().collect(),
                active_ms,
                usage: sum.usage(),
                tool_calls,
                failed_tool_calls,
                subagents: subagents_in_use,
            },
            is_synced: None,
            ended_at: session.last_event_at,
            client_version: session.client_version,
            transcript,
            context_tokens,
            combined_subagent_ms,
            unattributed_nanodollars,
            tools,
            threads,
            findings: FirstOf::new(findings.into_iter()),
        })
    }

    fn session_row(&self, session_id: i64) -> Result<rows::Session, ReadError> {
        let mut statement = self.transaction.prepare_cached(rows::SESSION)?;
        Ok(statement.query_row([session_id], rows::Session::read)?)
    }

    fn transcript(&self, session_id: i64) -> Result<Option<TranscriptLocation>, ReadError> {
        let mut statement = self.transaction.prepare_cached(rows::TRANSCRIPT)?;
        let location = statement.query_row([session_id], |row| {
            let (folder, item): (String, String) = (row.get("path")?, row.get("item")?);
            let mut path = Path::new(&folder).to_owned();
            path.extend(item.split('/'));
            Ok(TranscriptLocation {
                source: row.get("source")?,
                path: path.display().to_string(),
                expired: row.get("expired")?,
            })
        });
        Ok(location.optional()?)
    }

    fn unattributed(&self, session_id: i64, computed: &UsageSum) -> Result<Option<i64>, ReadError> {
        if computed.unpriced_tokens > 0 {
            return Ok(None);
        }
        let recorded = self.compare_with_total(session_id)?.recorded_cost();
        let unattributed = recorded.map(|recorded| i64::try_from(recorded - i128::from(computed.nanodollars)));
        unattributed.transpose().map_err(|_| ReadError::TotalTooLarge)
    }
}

struct Threads {
    all: Vec<Thread>,
    index: HashMap<i64, usize>,
}

/// A thread while what it did is still being added.
struct Thread {
    detail: ThreadDetail,
    parent_id: Option<i64>,
    is_in_use: bool,
    sum: UsageSum,
    /// By turn, in the order of their IDs in the database.
    turns: BTreeMap<i64, Turn>,
    strands: BTreeMap<i64, Strand<()>>,
}

struct Turn {
    detail: TurnDetail,
    sum: UsageSum,
}

impl Thread {
    fn is_main(&self) -> bool {
        self.detail.thread == ThreadId::Main
    }

    fn strand(&mut self, turn_id: Option<i64>) -> &mut Strand<()> {
        let turn_id = turn_id.filter(|_| self.is_main());
        self.strands.entry(turn_id.unwrap_or(NO_TURN)).or_default()
    }

    /// Something happened then, in that turn if it is known.
    fn extend(&mut self, turn_id: Option<i64>, from: Timestamp, to: Timestamp) {
        let ThreadDetail {
            started_at, ended_at, ..
        } = &mut self.detail;
        *started_at = Some(started_at.map_or(from, |known| known.min(from)));
        *ended_at = (*ended_at).max(Some(to));
        if let Some(turn) = turn_id.and_then(|id| self.turns.get_mut(&id)) {
            turn.detail.ended_at = turn.detail.ended_at.max(Some(to));
        }
    }
}

impl Threads {
    fn read(snapshot: &Snapshot<'_>, session_id: i64) -> Result<Self, ReadError> {
        let mut threads = Self {
            all: Vec::new(),
            index: HashMap::new(),
        };
        snapshot.visit(rows::THREADS, [session_id], |row: rows::Thread| {
            threads.index.insert(row.id, threads.all.len());
            threads.all.push(Thread {
                parent_id: row.parent_id.filter(|parent_id| *parent_id != row.id),
                is_in_use: false,
                sum: UsageSum::default(),
                turns: BTreeMap::new(),
                strands: BTreeMap::new(),
                detail: ThreadDetail {
                    thread: row.thread,
                    subagent_type: row.subagent_type,
                    model: row.model,
                    effort: row.effort,
                    depth: row.depth,
                    parent: None,
                    spawning_tool_call: row.spawning_tool_call,
                    started_at: None,
                    ended_at: None,
                    active_ms: 0,
                    worked: Vec::new(),
                    usage: Usage::ZERO,
                    usage_with_subagents: Usage::ZERO,
                    context_tokens: None,
                    turns: Vec::new(),
                    tool_calls: Vec::new(),
                    unlisted_tool_calls: 0,
                    compactions: Vec::new(),
                    context_over_time: Vec::new(),
                },
            });
            Ok::<_, ReadError>(())
        })?;
        Ok(threads)
    }

    fn get(&mut self, id: i64) -> Result<&mut Thread, ReadError> {
        let index = self.index.get(&id).ok_or(ReadError::UnexpectedValue)?;
        self.all.get_mut(*index).ok_or(ReadError::UnexpectedValue)
    }

    fn add_turns(&mut self, snapshot: &Snapshot<'_>, session_id: i64) -> Result<(), ReadError> {
        snapshot.visit(rows::TURNS, [session_id], |row: rows::Turn| {
            let thread = self.get(row.thread_id)?;
            thread.turns.insert(
                row.id,
                Turn {
                    detail: TurnDetail {
                        id: row.external_id,
                        started_by: row.started_by,
                        started_at: row.started_at,
                        ended_at: row.started_at,
                        usage: Usage::ZERO,
                    },
                    sum: UsageSum::default(),
                },
            );
            if let Some(started_at) = row.started_at {
                thread.extend(None, started_at, started_at);
                thread.strand(Some(row.id)).add_turn(started_at);
            }
            Ok::<_, ReadError>(())
        })?;
        snapshot.visit(rows::TURN_SPANS, [session_id], |row: rows::TurnSpan| {
            let thread = self.get(row.thread_id)?;
            if thread.is_main() {
                thread.extend(Some(row.turn_id), row.ended_at, row.ended_at);
                let strand = thread.strand(Some(row.turn_id));
                strand.add_duration(row.ended_at, row.duration_ms);
            }
            Ok(())
        })
    }

    /// Returns the known branches.
    fn add_messages(&mut self, snapshot: &Snapshot<'_>, session_id: i64) -> Result<BTreeSet<String>, ReadError> {
        let mut branches = BTreeSet::new();
        snapshot.visit(rows::MESSAGES, [session_id], |row: rows::Message| {
            branches.extend(row.branch);
            let thread = self.get(row.thread_id)?;
            thread.is_in_use = true;
            if row.is_client_request {
                return Ok(());
            }
            thread.extend(row.turn_id, row.occurred_at, row.ended_at);
            thread
                .strand(row.turn_id)
                .add_message((), row.occurred_at, row.ended_at);
            if row.effort.is_some() {
                thread.detail.effort = row.effort;
            }
            if let Some(tokens) = row.context_tokens {
                thread.detail.context_tokens = Some(tokens);
                thread.detail.context_over_time.push(ContextSize {
                    occurred_at: row.occurred_at,
                    tokens,
                });
            }
            Ok::<_, ReadError>(())
        })?;
        Ok(branches)
    }

    /// Returns the usage of the whole session.
    fn add_model_calls(
        &mut self,
        snapshot: &Snapshot<'_>,
        session_id: i64,
        detector: &mut Detector<i64>,
    ) -> Result<UsageSum, ReadError> {
        let mut whole = UsageSum::default();
        let add = |sum: &mut UsageSum, more: &UsageSum| {
            *sum = sum.plus(more).ok_or(ReadError::TotalTooLarge)?;
            Ok::<_, ReadError>(())
        };
        snapshot.visit(rows::MODEL_CALLS, [session_id], |row: rows::ModelCall| {
            let used = UsageSum::of_call(row.tokens, row.cost_nanodollars);
            let thread = self.get(row.thread_id)?;
            add(&mut whole, &used)?;
            add(&mut thread.sum, &used)?;
            if let Some(turn) = row.turn_id.and_then(|id| thread.turns.get_mut(&id)) {
                add(&mut turn.sum, &used)?;
            }
            if row.is_step_of_message {
                detector.add_step(&StepFacts {
                    thread: &thread.detail.thread,
                    message: row.message_id,
                    occurred_at: row.occurred_at,
                    context_tokens: row.tokens.context(),
                    cache_read_tokens: row.tokens.cache_read,
                    cache_write_5m_tokens: row.tokens.cache_write_5m,
                    cache_write_1h_tokens: row.tokens.cache_write_1h,
                    passes_filter: true,
                });
                if row.model.is_some() {
                    thread.detail.model = row.model;
                }
            }
            Ok::<_, ReadError>(())
        })?;
        Ok(whole)
    }

    /// Returns what the calls of each tool add up to.
    fn add_tool_calls(
        &mut self,
        snapshot: &Snapshot<'_>,
        session_id: i64,
        detector: &mut Detector<i64>,
    ) -> Result<Vec<ToolRow>, ReadError> {
        let mut tools: BTreeMap<String, Tool> = BTreeMap::new();
        let mut calls = Vec::new();
        snapshot.visit(rows::TOOL_CALLS, [session_id], |row: rows::ToolCall| {
            let rows::ToolCall {
                thread_id,
                turn_id,
                tool,
                call,
            } = row;
            let thread = self.get(thread_id)?;
            let ended_at = call.ended_at.unwrap_or(call.started_at);
            thread.extend(turn_id, call.started_at.min(ended_at), ended_at);
            thread.strand(turn_id).add_tool_call(
                call.started_at,
                call.ended_at,
                has_run_throughout(tool.kind, call.has_exact_start, call.outcome),
            );
            detector.add_tool_call(&CallFacts {
                thread: &thread.detail.thread,
                id: &call.id,
                tool: &tool.name,
                kind: tool.kind,
                descriptor: call.descriptor.as_deref(),
                started_at: call.started_at,
                has_exact_start: call.has_exact_start,
                ended_at: call.ended_at,
                outcome: call.outcome,
                result_bytes: call.result_bytes,
                passes_filter: true,
            });
            if !tools.contains_key(&tool.name) {
                tools.insert(tool.name.clone(), tool);
            }
            calls.push((thread_id, call));
            Ok::<_, ReadError>(())
        })?;
        let mut by_tool: HashMap<&str, Vec<&ToolCallDetail>> = HashMap::new();
        for (_, call) in &calls {
            by_tool.entry(&call.tool).or_default().push(call);
        }
        let rows = tools.into_values().map(|tool| ToolRow {
            totals: ToolTotals::of(by_tool.remove(tool.name.as_str()).unwrap_or_default()),
            tool,
        });
        let mut rows: Vec<_> = rows.collect();
        rows.sort_by_key(|row| Reverse(row.totals.calls));
        for (thread_id, _) in &calls {
            self.get(*thread_id)?.detail.unlisted_tool_calls += 1;
        }
        for (thread_id, call) in most_telling(calls, MOST_LISTED_CALLS) {
            let thread = &mut self.get(thread_id)?.detail;
            thread.unlisted_tool_calls -= 1;
            thread.tool_calls.push(call);
        }
        Ok(rows)
    }

    /// The messages have to be there already.
    fn add_compactions(
        &mut self,
        snapshot: &Snapshot<'_>,
        session_id: i64,
        detector: &mut Detector<i64>,
    ) -> Result<(), ReadError> {
        snapshot.visit(rows::COMPACTIONS, [session_id], |row: rows::Compaction| {
            let thread = self.get(row.thread_id)?;
            let occurred_at = row.compaction.occurred_at;
            thread.extend(None, occurred_at, occurred_at);
            if !thread.is_main() {
                thread.strand(None).add_compaction(occurred_at);
            }
            detector.add_compaction(&CompactionFacts {
                thread: &thread.detail.thread,
                id: &row.compaction.id,
                occurred_at,
                tokens_before: row.compaction.tokens_before,
                passes_filter: true,
            });
            let latest_message_at = thread.detail.context_over_time.last().map(|size| size.occurred_at);
            if row.compaction.tokens_after.is_some() && latest_message_at < Some(occurred_at) {
                thread.detail.context_tokens = row.compaction.tokens_after;
            }
            thread.detail.compactions.push(row.compaction);
            Ok(())
        })
    }

    fn subagents_in_use(&self) -> u64 {
        let in_use = self.all.iter().filter(|thread| thread.is_in_use && !thread.is_main());
        in_use.count() as u64
    }

    /// Returns the active time of the whole session as well.
    fn finish(mut self) -> Result<(u64, Vec<ThreadDetail>), ReadError> {
        self.add_up_subagents()?;
        self.name_parents();
        let mut worked = Vec::new();
        let mut threads = Vec::with_capacity(self.all.len());
        for mut thread in self.all {
            let strands = thread.strands.values_mut().flat_map(Strand::finish);
            let work = united(strands.map(|stretch| stretch.time).collect());
            thread.detail.active_ms = work.iter().map(length).sum();
            let spans = work.iter().map(|range| TimeSpan {
                start: range.start,
                end: range.end,
            });
            thread.detail.worked = spans.collect();
            worked.extend(work);
            thread.detail.usage = thread.sum.usage();
            let turns = thread.turns.into_values().map(|turn| TurnDetail {
                usage: turn.sum.usage(),
                ..turn.detail
            });
            thread.detail.turns = turns.collect();
            thread.detail.turns.sort_by_key(|turn| turn.started_at);
            threads.push(thread.detail);
        }
        threads.sort_by(|one, other| {
            let key = |thread: &ThreadDetail| {
                let is_subagent = thread.thread != ThreadId::Main;
                (is_subagent, thread.started_at.is_none(), thread.started_at)
            };
            key(one).cmp(&key(other)).then_with(|| one.thread.cmp(&other.thread))
        });
        Ok((united(worked).iter().map(length).sum(), threads))
    }

    fn add_up_subagents(&mut self) -> Result<(), ReadError> {
        let mut sums: Vec<_> = self.all.iter().map(|thread| thread.sum).collect();
        for (index, thread) in self.all.iter().enumerate() {
            // Descriptions that contradict each other could make a thread its own ancestor.
            let mut counted = BTreeSet::from([index]);
            let mut ancestor = self.parent_of(thread);
            while let Some(index) = ancestor.filter(|index| counted.insert(*index)) {
                if let Some(sum) = sums.get_mut(index) {
                    *sum = sum.plus(&thread.sum).ok_or(ReadError::TotalTooLarge)?;
                }
                ancestor = self.all.get(index).and_then(|thread| self.parent_of(thread));
            }
        }
        for (thread, sum) in self.all.iter_mut().zip(sums) {
            thread.detail.usage_with_subagents = sum.usage();
        }
        Ok(())
    }

    fn name_parents(&mut self) {
        let parents: Vec<_> = self
            .all
            .iter()
            .map(|thread| Some(self.all.get(self.parent_of(thread)?)?.detail.thread.clone()))
            .collect();
        for (thread, parent) in self.all.iter_mut().zip(parents) {
            thread.detail.parent = parent;
        }
    }

    fn parent_of(&self, thread: &Thread) -> Option<usize> {
        self.index.get(&thread.parent_id?).copied()
    }
}

/// All of them if there aren't more, and otherwise those that aren't finished, took longest or have the largest results.
/// Leaves them in their order.
fn most_telling(calls: Vec<(i64, ToolCallDetail)>, most: usize) -> Vec<(i64, ToolCallDetail)> {
    if calls.len() <= most {
        return calls;
    }
    let time = |call: &ToolCallDetail| match call.outcome {
        None => u64::MAX,
        Some(_) => call.elapsed_ms().unwrap_or(0),
    };
    let size = |call: &ToolCallDetail| call.result_bytes.unwrap_or(0);
    let mut kept = BTreeSet::new();
    let mut keep_more = |rank: &dyn Fn(&ToolCallDetail) -> u64| {
        let mut ranked: Vec<_> = calls
            .iter()
            .enumerate()
            .filter(|(index, _)| !kept.contains(index))
            .map(|(index, (_, call))| (Reverse(rank(call)), index))
            .collect();
        ranked.sort_unstable();
        kept.extend(ranked.into_iter().take(most / 2).map(|(_, index)| index));
    };
    keep_more(&time);
    keep_more(&size);
    let numbered = calls.into_iter().enumerate();
    numbered
        .filter(|(index, _)| kept.contains(index))
        .map(|(_, call)| call)
        .collect()
}
