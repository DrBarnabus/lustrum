use std::collections::BTreeMap;

use lustrum_model::{
    Batch, Compaction, Message, ModelCall, Positions, RecordedTotal, RecordedUsage, Session, StartedBy, Thread,
    ThreadId, ThreadKey, Timestamp, ToolResult, Turn, TurnSpan,
};

use crate::{
    Spec,
    calls::{self, Cache, Usage},
    ids, names,
    plan::Plan,
    prices,
    project::Workspace,
    proportions::{self, TokenCurves},
    sample::Rng,
    session::{self, PARSER_VERSION, Tail},
    thread,
};

const LIVE: u64 = 5;
const SESSIONS: usize = 3;
const BATCH_MS: i64 = 50;
const BATCHES_BETWEEN_SUBAGENTS: u64 = 40;
const BATCHES_BETWEEN_SESSIONS: u64 = 400;
const SPLIT_MESSAGES: f64 = 0.25;
const SPLIT_MESSAGES_THAT_CONSULT: f64 = 0.3;
const LONG_CALLS: f64 = 0.15;
const COMPACTIONS: f64 = 0.02;
const TURN_SPANS: f64 = 0.5;
const RECORDED_TOTALS: f64 = 0.05;
const SUBAGENTS_DESCRIBED_LATE: f64 = 0.5;

struct Rest {
    message: Message,
    tool_calls: u8,
}

struct Running {
    /// The first batch count at which the result can be delivered.
    due: u64,
    result: ToolResult,
}

struct LiveTurn {
    id: String,
    started_at: Timestamp,
    messages_left: usize,
}

struct Runner {
    workspace: Workspace,
    session: Session,
    item: String,
    key: ThreadKey,
    threads: Vec<Thread>,
    model: &'static str,
    effort: &'static str,
    position: u64,
    context: u64,
    started_at: Option<Timestamp>,
    latest_message_at: Timestamp,
    turn: Option<LiveTurn>,
    rest: Option<Rest>,
    calls: Vec<Running>,
    /// A subagent stops when these run out.
    messages_left: Option<usize>,
}

/// An endless stream of further batches, which carries the dataset on as if a few sessions were running now. Each
/// batch is timed 50 ms after the one before.
pub struct Live {
    rng: Rng,
    seed: u64,
    clock: Timestamp,
    batches: u64,
    is_session_due: bool,
    runners: Vec<Runner>,
    usage: BTreeMap<String, Vec<RecordedUsage>>,
    end: Timestamp,
}

pub(crate) fn new(spec: Spec) -> Live {
    let plan = Plan::new(&spec);
    let mut live = Live {
        rng: Rng::new(spec.seed, LIVE, 0),
        seed: spec.seed,
        clock: spec.end,
        batches: 0,
        is_session_due: false,
        runners: Vec::with_capacity(SESSIONS * 2),
        usage: BTreeMap::new(),
        end: spec.end,
    };
    for index in 0..SESSIONS as u64 {
        if let Some((shape, start)) = plan.session(index) {
            let tail = session::build(&spec, index, &shape, start).tail;
            live.continue_from(tail);
        }
    }
    while live.runners.len() < SESSIONS {
        let runner = live.new_session();
        live.runners.push(runner);
    }
    live
}

impl Runner {
    fn new(workspace: Workspace, session: Session, item: String, thread: ThreadId) -> Self {
        Self {
            key: ThreadKey {
                session: session.id.clone(),
                thread,
            },
            workspace,
            session,
            item,
            threads: Vec::new(),
            model: "claude-opus-5-5",
            effort: "high",
            position: 0,
            context: 0,
            started_at: None,
            latest_message_at: 0,
            turn: None,
            rest: None,
            calls: Vec::new(),
            messages_left: None,
        }
    }

    fn is_main(&self) -> bool {
        self.key.thread == ThreadId::Main
    }

    fn curves(&self) -> &'static TokenCurves {
        if self.is_main() {
            &proportions::MAIN_TOKENS
        } else {
            &proportions::SUBAGENT_TOKENS
        }
    }

    fn is_idle(&self) -> bool {
        self.calls.is_empty() && self.rest.is_none()
    }
}

fn bare_thread(key: ThreadKey) -> Thread {
    Thread {
        key,
        subagent_type: None,
        model: None,
        effort: None,
        depth: None,
        parent: None,
        spawning_tool_call: None,
    }
}

impl Live {
    fn continue_from(&mut self, tail: Tail) {
        self.usage.insert(tail.session.id.clone(), tail.usage);
        let mut runner = Runner::new(tail.workspace, tail.session, tail.item, ThreadId::Main);
        runner.model = tail.model;
        runner.effort = tail.effort;
        runner.position = tail.position + 1;
        runner.context = tail.context;
        runner.started_at = tail.started_at;
        runner.latest_message_at = tail.latest_message_at;
        self.runners.push(runner);
    }

    fn new_session(&mut self) -> Runner {
        let rng = &mut self.rng;
        let size = rng.unit();
        let workspace = Workspace::new(self.seed, rng, size);
        let id = ids::uuid(rng);
        let entrypoint = rng.weighted(proportions::ENTRYPOINTS).copied().unwrap_or("cli");
        let session = Session {
            id: id.clone(),
            holds_main_thread: true,
            last_position: 0,
            first_event_at: None,
            last_event_at: None,
            project: Some(workspace.project.clone()),
            guessed_project: None,
            start_directory: Some(workspace.root().to_owned()),
            entrypoint: Some(entrypoint.to_owned()),
            title: Some(names::title(rng)),
            client_version: Some("2.1.360".to_owned()),
        };
        let mut runner = Runner::new(workspace, session, format!("projects/live/{id}.jsonl"), ThreadId::Main);
        runner.started_at = Some(self.clock);
        runner.threads.push(bare_thread(runner.key.clone()));
        runner.model = rng.weighted(proportions::MAIN_MODELS).copied().unwrap_or(runner.model);
        runner.effort = rng.weighted(proportions::EFFORTS).copied().unwrap_or(runner.effort);
        runner
    }

    fn subagent_of(&mut self, index: usize) -> Option<Runner> {
        let rng = &mut self.rng;
        let parent = self.runners.get(index).filter(|parent| parent.is_main())?;
        let agent = rng.hex(16);
        let item = format!("projects/live/{}/subagents/agent-{agent}.jsonl", parent.session.id);
        let mut runner = Runner::new(
            parent.workspace.clone(),
            parent.session.clone(),
            item,
            ThreadId::Subagent(agent),
        );
        runner.model = thread::draw_model(rng, parent.model);
        runner.effort = parent.effort;
        runner.threads.push(Thread {
            subagent_type: rng.weighted(proportions::SUBAGENT_TYPES).map(|&kind| kind.to_owned()),
            model: Some(runner.model.to_owned()),
            effort: Some(runner.effort.to_owned()),
            depth: Some(1),
            ..bare_thread(runner.key.clone())
        });
        if rng.chance(SUBAGENTS_DESCRIBED_LATE) {
            runner.threads.push(bare_thread(runner.key.clone()));
        }
        runner.messages_left = Some(rng.draw(proportions::SUBAGENT_MESSAGES).max(3) as usize);
        Some(runner)
    }

    fn change_who_is_running(&mut self) {
        self.is_session_due |= self.batches.is_multiple_of(BATCHES_BETWEEN_SESSIONS);
        if self.is_session_due
            && let Some(index) = self
                .runners
                .iter()
                .position(|runner| runner.is_main() && runner.is_idle())
        {
            let new = self.new_session();
            if let Some(runner) = self.runners.get_mut(index) {
                *runner = new;
                self.is_session_due = false;
            }
        }
        if self.batches.is_multiple_of(BATCHES_BETWEEN_SUBAGENTS) && self.runners.len() < SESSIONS * 2 {
            let index = self.rng.below(self.runners.len());
            if let Some(subagent) = self.subagent_of(index) {
                self.runners.push(subagent);
            }
        }
    }

    fn advance(&mut self, index: usize) -> Option<Batch> {
        let (clock, batches) = (self.clock, self.batches);
        let rng = &mut self.rng;
        let runner = self.runners.get_mut(index)?;
        let mut batch = Batch {
            source: runner.workspace.source().to_owned(),
            item: runner.item.clone(),
            parser_version: PARSER_VERSION,
            threads: runner.threads.pop().into_iter().collect(),
            ..Batch::default()
        };
        let is_finishing = runner.messages_left == Some(0);
        let is_due = |running: &Running| is_finishing || running.due <= batches;
        let finished = if let Some(rest) = runner.rest.take() {
            Some(finish(rng, runner, rest, clock, batches, &mut batch))
        } else if runner.calls.iter().any(is_due) {
            let (due, waiting) = std::mem::take(&mut runner.calls).into_iter().partition(is_due);
            runner.calls = waiting;
            deliver(runner, due, clock, &mut batch);
            None
        } else {
            message(rng, runner, clock, batches, &mut batch)
        };
        if let Some(calls) = finished {
            let usage = self.usage.entry(runner.key.session.clone()).or_default();
            let prices = prices::prices(self.end);
            for call in &calls {
                session::add(usage, call, prices::cost(&prices, call, clock));
            }
        }
        self.record_total(index, &mut batch);
        let runner = self.runners.get_mut(index)?;
        batch.sessions.push(Session {
            last_position: runner.position,
            first_event_at: Some(clock),
            last_event_at: Some(clock),
            title: runner.session.title.clone().filter(|_| runner.is_main()),
            holds_main_thread: runner.is_main(),
            ..runner.session.clone()
        });
        batch.checkpoint = ids::checkpoint(&mut self.rng, runner.position, clock);
        if runner.messages_left == Some(0) && runner.is_idle() {
            self.runners.remove(index);
        }
        Some(batch)
    }

    /// Totals are recorded only while no message of the session is part read, so that they cover all they claim to.
    fn record_total(&mut self, index: usize, batch: &mut Batch) {
        let Some(runner) = self.runners.get(index) else {
            return;
        };
        let session = &runner.key.session;
        let is_part_read = self
            .runners
            .iter()
            .any(|other| &other.key.session == session && other.rest.is_some());
        if !runner.is_main() || batch.messages.is_empty() || is_part_read || !self.rng.chance(RECORDED_TOTALS) {
            return;
        }
        let mut usage = self.usage.get(session).cloned().unwrap_or_default();
        session::raise(
            &mut usage,
            self.rng.unit() * proportions::MOST_EXCESS_OF_RECORDED_TOTALS,
        );
        let total = RecordedTotal {
            session: session.clone(),
            position: runner.position,
            latest_message_at: Some(runner.latest_message_at),
            starts_at: runner.started_at,
            usage,
        };
        batch.recorded_totals.push(total);
        if let Some(runner) = self.runners.get_mut(index) {
            runner.position += 1_000;
        }
    }
}

fn deliver(runner: &mut Runner, due: Vec<Running>, clock: Timestamp, batch: &mut Batch) {
    for running in due {
        let mut result = running.result;
        result.ended_at = clock;
        runner.position += 800 + result.result_bytes.unwrap_or_default();
        batch.tool_results.push(result);
    }
}

fn invoke(rng: &mut Rng, runner: &mut Runner, count: u8, clock: Timestamp, batches: u64, batch: &mut Batch) -> Message {
    let is_subagent = !runner.is_main();
    let first = runner.position;
    let mut tool_calls = Vec::new();
    for _ in 0..count {
        runner.position += 2_000;
        let mut invocation = calls::invocation(rng, &mut runner.workspace, runner.position, clock, is_subagent);
        if let Some(mut start) = invocation.start.take() {
            start.started_at = clock;
            batch.tool_starts.push(start);
        }
        if let Some(result) = invocation.result {
            let wait = if rng.chance(LONG_CALLS) {
                rng.between(20, 200)
            } else {
                0
            };
            runner.calls.push(Running {
                due: batches + wait,
                result,
            });
        }
        tool_calls.push(invocation.call);
    }
    let last = runner.position;
    runner.position += 2_000;
    runner.latest_message_at = clock;
    Message {
        id: String::new(),
        thread: runner.key.clone(),
        positions: Positions { first, last },
        occurred_at: clock,
        ended_at: clock,
        turn: None,
        location: runner.workspace.location(0, 0),
        stop_reason: None,
        skill: None,
        effort: Some(runner.effort.to_owned()),
        context_tokens: None,
        model_calls: Vec::new(),
        tool_calls,
    }
}

fn end_turn(rng: &mut Rng, runner: &mut Runner, clock: Timestamp, batch: &mut Batch) {
    let Some(turn) = runner.turn.take_if(|turn| turn.messages_left == 0) else {
        return;
    };
    if runner.is_main() && rng.chance(TURN_SPANS) {
        batch.turn_spans.push(TurnSpan {
            thread: runner.key.clone(),
            turn: turn.id,
            id: ids::uuid(rng),
            ended_at: clock,
            duration_ms: (clock - turn.started_at).max(0) as u64,
        });
    }
}

/// Returns the message's model calls if all of it has been read.
fn message(
    rng: &mut Rng,
    runner: &mut Runner,
    clock: Timestamp,
    batches: u64,
    batch: &mut Batch,
) -> Option<Vec<ModelCall>> {
    let curves = runner.curves();
    let is_subagent = !runner.is_main();
    let mut turn = match runner.turn.take() {
        Some(turn) => turn,
        None => {
            let turn = LiveTurn {
                id: ids::uuid(rng),
                started_at: clock,
                messages_left: runner
                    .messages_left
                    .unwrap_or_else(|| rng.draw(proportions::TURN_MESSAGES).max(1) as usize),
            };
            batch.turns.push(Turn {
                thread: runner.key.clone(),
                id: turn.id.clone(),
                started_at: Some(clock),
                started_by: (!is_subagent).then_some(StartedBy::Person),
            });
            turn
        }
    };
    turn.messages_left = turn.messages_left.saturating_sub(1);
    runner.messages_left = runner.messages_left.map(|left| left.saturating_sub(1));
    let is_last = turn.messages_left == 0;
    let turn_id = turn.id.clone();
    runner.turn = Some(turn);

    let cache = if runner.context == 0 {
        Cache::Opening(rng.draw(curves.first_context))
    } else if runner.context > proportions::MOST_CONTEXT * 9 / 10 || rng.chance(COMPACTIONS) {
        let after = rng.draw(proportions::TOKENS_AFTER_COMPACTION);
        batch.compactions.push(Compaction {
            thread: runner.key.clone(),
            id: ids::uuid(rng),
            occurred_at: clock,
            triggered_by: Some("auto".to_owned()),
            tokens_before: Some(runner.context),
            tokens_after: Some(after),
            duration_ms: Some(rng.draw(proportions::COMPACTION_MS)),
        });
        Cache::Opening(after)
    } else {
        Cache::Grown(runner.context)
    };
    let usage = Usage::draw(rng, curves, cache);
    runner.context = usage.context();
    let mut model_calls = calls::model_calls(rng, runner.model, &usage, is_subagent);

    let is_split = rng.chance(SPLIT_MESSAGES);
    let mut tool_count = if is_last {
        0
    } else {
        rng.weighted(proportions::TOOL_CALLS_IN_A_MESSAGE).copied().unwrap_or(1)
    };
    let mut held_back = 0;
    if is_split && !is_last {
        tool_count = tool_count.max(2);
        held_back = 1 + rng.below(usize::from(tool_count)) as u8;
    }
    let mut message = invoke(rng, runner, tool_count - held_back, clock, batches, batch);
    message.id = ids::message(rng);
    message.turn = Some(turn_id);
    let stop_reason = Some(if is_last { "end_turn" } else { "tool_use" }.to_owned());

    if !is_split {
        message.stop_reason = stop_reason;
        message.context_tokens = Some(runner.context);
        message.model_calls = model_calls.clone();
        batch.messages.push(message);
        end_turn(rng, runner, clock, batch);
        return Some(model_calls);
    }

    let mut read_so_far = model_calls.clone();
    if let [only] = model_calls.as_slice()
        && rng.chance(SPLIT_MESSAGES_THAT_CONSULT)
    {
        model_calls = calls::consult(rng, only.clone());
        read_so_far = model_calls.iter().take(1).cloned().collect();
    } else {
        for call in &mut read_so_far {
            call.tokens.output /= 4;
            call.tokens.thinking = call.tokens.thinking.map(|thinking| thinking / 4);
        }
    }
    message.context_tokens = read_so_far.last().map(|call| {
        let tokens = call.tokens;
        tokens.input + tokens.cache_read + tokens.cache_write_5m + tokens.cache_write_1h
    });
    message.model_calls = read_so_far;
    runner.rest = Some(Rest {
        message: Message {
            stop_reason,
            context_tokens: Some(runner.context),
            model_calls,
            tool_calls: Vec::new(),
            ..message.clone()
        },
        tool_calls: held_back,
    });
    batch.messages.push(message);
    None
}

fn finish(
    rng: &mut Rng,
    runner: &mut Runner,
    rest: Rest,
    clock: Timestamp,
    batches: u64,
    batch: &mut Batch,
) -> Vec<ModelCall> {
    let read_now = invoke(rng, runner, rest.tool_calls, clock, batches, batch);
    let message = Message {
        positions: read_now.positions,
        occurred_at: clock,
        ended_at: clock,
        tool_calls: read_now.tool_calls,
        ..rest.message
    };
    let calls = message.model_calls.clone();
    batch.messages.push(message);
    end_turn(rng, runner, clock, batch);
    calls
}

impl Iterator for Live {
    type Item = Batch;

    fn next(&mut self) -> Option<Batch> {
        self.clock += BATCH_MS;
        self.batches += 1;
        self.change_who_is_running();
        let index = (self.batches % self.runners.len().max(1) as u64) as usize;
        self.advance(index)
    }
}
