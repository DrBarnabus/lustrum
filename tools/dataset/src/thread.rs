use lustrum_model::{Compaction, Location, Message, Positions, ThreadKey, Timestamp, Turn, TurnSpan};

use crate::{
    calls::{self, Cache, Invocation, Usage},
    ids,
    project::Workspace,
    proportions::{self, TokenCurves},
    sample::Rng,
};

/// After this long, a thread hurries to its end, so that no session outlasts the window that import order relies on.
const LONGEST_MS: i64 = 36 * 3_600_000;
const OUTPUT_TOKENS_PER_SECOND: u64 = 400;

pub struct Step {
    pub turn: Option<Turn>,
    pub message: Message,
    pub invocations: Vec<Invocation>,
    pub span: Option<TurnSpan>,
    pub compaction: Option<Compaction>,
}

impl Step {
    pub fn retime(&mut self, by: i64) {
        self.message.occurred_at += by;
        self.message.ended_at += by;
        if let Some(turn) = &mut self.turn {
            turn.started_at = turn.started_at.map(|at| at + by);
        }
        if let Some(span) = &mut self.span {
            span.ended_at += by;
        }
        if let Some(compaction) = &mut self.compaction {
            compaction.occurred_at += by;
        }
        for call in &mut self.message.tool_calls {
            call.called_at += by;
        }
        for invocation in &mut self.invocations {
            if let Some(start) = &mut invocation.start {
                start.started_at += by;
            }
            if let Some(result) = &mut invocation.result {
                result.ended_at += by;
            }
        }
    }

    pub fn starts_at(&self) -> Timestamp {
        let turn = self.turn.as_ref().and_then(|turn| turn.started_at);
        turn.unwrap_or(self.message.occurred_at)
    }

    pub fn ends_at(&self) -> Timestamp {
        self.invocations
            .iter()
            .filter_map(|invocation| invocation.result.as_ref())
            .map(|result| result.ended_at)
            .fold(self.message.ended_at, Timestamp::max)
    }
}

pub struct ThreadPlan<'a> {
    pub key: ThreadKey,
    pub turns: &'a [Vec<u8>],
    pub model: &'a str,
    pub effort: &'a str,
    pub entrypoint: &'a str,
}

/// Where a thread is compacted, as the number of the first message after it and the context that is left.
fn compaction_points(rng: &mut Rng, messages: usize, is_subagent: bool) -> Vec<(usize, u64)> {
    let (long, share) = if is_subagent {
        (
            proportions::COMPACTING_SUBAGENT_MESSAGES,
            proportions::LONG_SUBAGENT_THREADS_THAT_COMPACT,
        )
    } else {
        (
            proportions::COMPACTING_MAIN_MESSAGES,
            proportions::LONG_MAIN_THREADS_THAT_COMPACT,
        )
    };
    if messages < long || !rng.chance(share) {
        return Vec::new();
    }
    let count = rng.weighted(proportions::COMPACTIONS).copied().unwrap_or(1);
    (1..=count)
        .map(|index| {
            let after = rng.draw(proportions::TOKENS_AFTER_COMPACTION);
            (index * messages / (count + 1), after)
        })
        .collect()
}

/// Context grows through a thread until it is compacted, so each stretch takes its draws in order.
fn caches(rng: &mut Rng, curves: &TokenCurves, messages: usize, compactions: &[(usize, u64)]) -> Vec<Cache> {
    let mut caches = Vec::with_capacity(messages);
    let mut opening = rng.draw(curves.first_context);
    let ends = compactions.iter().map(|&(point, after)| (point, after));
    for (end, next) in ends.chain([(messages, 0)]) {
        let mut reads: Vec<u64> = (caches.len()..end).map(|_| rng.draw(curves.cache_read)).collect();
        reads.sort_unstable();
        caches.extend(reads.iter().enumerate().map(|(index, &read)| match index {
            0 => Cache::Opening(opening),
            _ => Cache::Grown(read.max(opening)),
        }));
        opening = next;
    }
    caches
}

fn message_gap(rng: &mut Rng, is_subagent: bool) -> i64 {
    let &(low, high) = rng.weighted(proportions::MESSAGE_GAPS).unwrap_or(&(1.0, 5.0));
    let mut seconds = rng.spread(low, high);
    if is_subagent && seconds > 1.0 {
        seconds = 1.0 + (seconds - 1.0) * proportions::SUBAGENT_GAP_SCALE;
    }
    (seconds * 1_000.0) as i64
}

/// Times count from the thread's start, at zero. Locations are left for the caller.
pub fn thread(rng: &mut Rng, workspace: &mut Workspace, plan: &ThreadPlan<'_>, position: &mut u64) -> Vec<Step> {
    let is_subagent = plan.key.thread != lustrum_model::ThreadId::Main;
    let curves = if is_subagent {
        &proportions::SUBAGENT_TOKENS
    } else {
        &proportions::MAIN_TOKENS
    };
    let messages = plan.turns.iter().map(Vec::len).sum();
    let compactions = compaction_points(rng, messages, is_subagent);
    let mut caches = caches(rng, curves, messages, &compactions).into_iter();

    let mut steps: Vec<Step> = Vec::with_capacity(messages);
    let mut previous_start = 0;
    let mut free_at = 0;
    let mut context = 0;
    for turn_tools in plan.turns {
        let turn_id = ids::uuid(rng);
        let mut skill = None;
        if rng.chance(proportions::TURNS_WITH_A_SKILL) {
            skill = rng.weighted(proportions::SKILLS).map(|&skill| skill.to_owned());
        }
        let turn_start = if steps.is_empty() {
            0
        } else {
            free_at + rng.draw(proportions::TURN_GAPS) as i64 * 1_000
        };
        for (index, &tool_count) in turn_tools.iter().enumerate() {
            let number = steps.len();
            let mut occurred_at = if index == 0 {
                turn_start + rng.between(800, 4_000) as i64
            } else {
                let gap = if free_at > LONGEST_MS {
                    1_000
                } else {
                    message_gap(rng, is_subagent)
                };
                (previous_start + gap).max(free_at)
            };
            let compacted = compactions.iter().find(|&&(point, _)| point == number);
            let compaction = compacted.map(|&(_, tokens_after)| {
                let duration_ms = rng.draw(proportions::COMPACTION_MS);
                let compaction = Compaction {
                    thread: plan.key.clone(),
                    id: ids::uuid(rng),
                    occurred_at,
                    triggered_by: Some(
                        if rng.chance(proportions::AUTOMATIC_COMPACTIONS) {
                            "auto"
                        } else {
                            "manual"
                        }
                        .to_owned(),
                    ),
                    tokens_before: Some(context),
                    tokens_after: Some(tokens_after),
                    duration_ms: Some(duration_ms),
                };
                occurred_at += duration_ms as i64 + 500;
                compaction
            });

            let cache = caches.next().unwrap_or(Cache::Grown(context));
            let usage = Usage::draw(rng, curves, cache);
            context = usage.context();
            let ended_at = occurred_at + 100 + (usage.output * 1_000 / OUTPUT_TOKENS_PER_SECOND) as i64;
            let first = *position;
            let mut last = first;
            *position += rng.spread(600.0, 6_000.0) as u64;
            let invocations: Vec<Invocation> = (0..i64::from(tool_count))
                .map(|call| {
                    let called_at = occurred_at + (ended_at - occurred_at) * (call + 1) / i64::from(tool_count);
                    last = *position;
                    let invocation = calls::invocation(rng, workspace, last, called_at, is_subagent);
                    let bytes = |count: Option<u64>| count.unwrap_or_default();
                    *position += 800
                        + bytes(invocation.call.input_bytes)
                        + bytes(invocation.result.as_ref().and_then(|result| result.result_bytes));
                    invocation
                })
                .collect();
            let message = Message {
                id: ids::message(rng),
                thread: plan.key.clone(),
                positions: Positions { first, last },
                occurred_at,
                ended_at,
                turn: Some(turn_id.clone()),
                location: None,
                stop_reason: Some(if tool_count == 0 { "end_turn" } else { "tool_use" }.to_owned()),
                skill: skill.clone(),
                effort: Some(plan.effort.to_owned()),
                context_tokens: Some(context),
                model_calls: calls::model_calls(rng, plan.model, &usage, is_subagent),
                tool_calls: invocations.iter().map(|invocation| invocation.call.clone()).collect(),
            };
            let turn = (index == 0).then(|| Turn {
                thread: plan.key.clone(),
                id: turn_id.clone(),
                started_at: Some(turn_start),
                started_by: started_by(rng, plan, is_subagent),
            });
            let step = Step {
                turn,
                message,
                invocations,
                span: None,
                compaction,
            };
            previous_start = occurred_at;
            free_at = step.ends_at() + 50;
            steps.push(step);
        }
        if !is_subagent
            && rng.chance(proportions::TURNS_WITH_A_DURATION)
            && let Some(step) = steps.last_mut()
        {
            let ended_at = free_at;
            step.span = Some(TurnSpan {
                thread: plan.key.clone(),
                turn: turn_id,
                id: ids::uuid(rng),
                ended_at,
                duration_ms: (ended_at - turn_start).max(0) as u64,
            });
        }
    }
    steps
}

fn started_by(rng: &mut Rng, plan: &ThreadPlan<'_>, is_subagent: bool) -> Option<String> {
    if is_subagent {
        None
    } else if plan.entrypoint == "sdk-cli" {
        Some("sdk".to_owned())
    } else {
        let from = rng.weighted(proportions::PROMPTS_FROM).copied().flatten();
        from.map(str::to_owned)
    }
}

pub fn place(steps: &mut [Step], workspace: &Workspace, subagent: Option<Option<Location>>) {
    let count = steps.len();
    for (number, step) in steps.iter_mut().enumerate() {
        step.message.location = match &subagent {
            Some(location) => location.clone(),
            None => {
                let directories = workspace.directory_count();
                let stretch = number * directories * 2 / count.max(1);
                let directory = if stretch.is_multiple_of(2) { 0 } else { stretch / 2 + 1 };
                let branch = number * workspace.branch_count() / count.max(1);
                workspace.location(directory, branch)
            }
        };
    }
}

pub fn draw_model(rng: &mut Rng, session_model: &'static str) -> &'static str {
    let is_offered = proportions::SUBAGENT_MODELS
        .iter()
        .any(|&(model, _)| model == session_model);
    if is_offered && rng.chance(proportions::SUBAGENT_KEEPS_SESSION_MODEL) {
        session_model
    } else {
        rng.weighted(proportions::SUBAGENT_MODELS)
            .copied()
            .unwrap_or(session_model)
    }
}
