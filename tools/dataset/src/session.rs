use std::collections::BTreeSet;

use lustrum_model::{
    Batch, ClientRequest, ModelCall, Price, RecordedTotal, RecordedUsage, Session, Thread, ThreadId, ThreadKey,
    Timestamp,
};

use crate::{
    Spec, client_requests, ids, names,
    plan::{self, Shape},
    prices,
    project::Workspace,
    proportions,
    sample::Rng,
    thread::{self, Step, ThreadPlan},
};

const DETAILS: u64 = 4;
const CLIENT_REQUESTS: u64 = 6;
const MESSAGES_IN_A_BATCH: usize = 200;
pub const PARSER_VERSION: u32 = 1;
const WEEK_MS: i64 = 7 * crate::DAY_MS;

pub struct Item {
    pub modified: Timestamp,
    pub batches: Vec<Batch>,
}

/// Where a session's main thread got to, so that it can be continued.
pub struct Tail {
    pub workspace: Workspace,
    pub session: Session,
    pub item: String,
    pub model: &'static str,
    pub effort: &'static str,
    pub position: u64,
    pub context: u64,
    pub started_at: Option<Timestamp>,
    pub latest_message_at: Timestamp,
    pub usage: Vec<RecordedUsage>,
}

pub struct Built {
    pub items: Vec<Item>,
    pub tail: Tail,
}

struct ThreadFile {
    name: String,
    thread: Thread,
    steps: Vec<Step>,
    end_position: u64,
}

pub fn build(spec: &Spec, index: u64, shape: &Shape, start: Timestamp) -> Built {
    let rng = &mut Rng::new(spec.seed, DETAILS, index);
    let mut workspace = Workspace::new(spec.seed, rng, shape.size);
    let session_id = ids::uuid(rng);
    let folder = format!(
        "projects/{}/{session_id}",
        workspace.root().replace(['/', '\\', ':', '.'], "-")
    );
    let model = rng
        .weighted(proportions::MAIN_MODELS)
        .copied()
        .unwrap_or("claude-opus-5-5");
    let effort = rng.weighted(proportions::EFFORTS).copied().unwrap_or("high");
    let entrypoint = rng.weighted(proportions::ENTRYPOINTS).copied().unwrap_or("cli");

    let key = |thread: ThreadId| ThreadKey {
        session: session_id.clone(),
        thread,
    };
    let mut position = 0;
    let main_plan = ThreadPlan {
        key: key(ThreadId::Main),
        turns: &shape.main,
        model,
        effort,
        entrypoint,
    };
    let mut main = thread::thread(rng, &mut workspace, &main_plan, &mut position);
    thread::place(&mut main, &workspace, None);
    let main_position = position;

    let mut agent_calls: Vec<(String, Timestamp)> = main
        .iter()
        .flat_map(|step| &step.message.tool_calls)
        .filter(|call| call.tool.name == "Agent")
        .map(|call| (call.id.clone(), call.called_at))
        .collect();
    let mut files: Vec<ThreadFile> = Vec::with_capacity(shape.subagents.len() + 1);
    let mut last_subagent_end = 0;
    for tools in &shape.subagents {
        let agent = rng.hex(16);
        let spawning = if !agent_calls.is_empty() && rng.chance(proportions::SUBAGENTS_WITH_A_SPAWNING_CALL) {
            Some(agent_calls.remove(0))
        } else {
            None
        };
        let model = thread::draw_model(rng, model);
        let team_member = spawning.is_none() && rng.chance(proportions::TEAM_MEMBERS);
        let nested = spawning.is_none() && !team_member && rng.chance(proportions::NESTED_SUBAGENTS);
        let parent = files.last().filter(|_| nested);
        let spawner_steps = parent.map_or(&main, |parent| &parent.steps);
        let spawned_from = spawner_steps.get(rng.below(spawner_steps.len()));
        let spawned_at = match &spawning {
            Some((_, at)) => *at,
            None => spawned_from.map_or(0, |step| step.message.occurred_at),
        };
        let depth = match (team_member, parent) {
            (true, _) => 0,
            (false, None) => 1,
            (false, Some(parent)) => parent.thread.depth.unwrap_or_default() + 1,
        };
        let parent = parent.map(|parent| parent.thread.key.thread.clone());
        let spawner = spawned_from.and_then(|step| step.message.location.clone());
        let subagent_type = if team_member {
            Some(format!("{}-{}", names::word(rng), rng.below(100)))
        } else {
            rng.weighted(proportions::SUBAGENT_TYPES).map(|&kind| kind.to_owned())
        };
        let thread = Thread {
            key: key(ThreadId::Subagent(agent.clone())),
            subagent_type,
            model: Some(model.to_owned()),
            effort: Some(effort.to_owned()),
            depth: Some(depth),
            parent: parent.or(spawning.is_some().then_some(ThreadId::Main)),
            spawning_tool_call: spawning.map(|(id, _)| id),
        };
        let plan = ThreadPlan {
            key: thread.key.clone(),
            turns: std::slice::from_ref(tools),
            model,
            effort,
            entrypoint,
        };
        let mut position = 0;
        let mut steps = thread::thread(rng, &mut workspace, &plan, &mut position);
        let location = if rng.chance(proportions::SUBAGENTS_ELSEWHERE) {
            let directory = 1 + rng.below(workspace.directory_count().saturating_sub(1));
            workspace.location(directory, 0).map(|mut location| {
                location.branch = spawner.and_then(|spawner| spawner.branch);
                location
            })
        } else {
            spawner
        };
        thread::place(&mut steps, &workspace, Some(location));
        for step in &mut steps {
            step.retime(spawned_at);
        }
        last_subagent_end = steps.iter().map(Step::ends_at).fold(last_subagent_end, Timestamp::max);
        files.push(ThreadFile {
            name: format!("{folder}/subagents/agent-{agent}.jsonl"),
            thread,
            steps,
            end_position: position,
        });
    }

    if let Some(last) = main.last_mut() {
        let wait = last_subagent_end + 2_000 - last.message.occurred_at;
        if wait > 0 {
            last.retime(wait);
            if let Some(turn) = &mut last.turn {
                turn.started_at = turn.started_at.map(|at| at - wait);
            }
            if let Some(span) = &mut last.span {
                span.duration_ms += wait as u64;
            }
        }
    }
    let item = format!("{folder}.jsonl");
    files.push(ThreadFile {
        name: item.clone(),
        thread: Thread {
            key: key(ThreadId::Main),
            subagent_type: None,
            model: None,
            effort: None,
            depth: None,
            parent: None,
            spawning_tool_call: None,
        },
        steps: main,
        end_position: main_position,
    });

    let end = files
        .iter()
        .flat_map(|file| &file.steps)
        .map(Step::ends_at)
        .fold(0, Timestamp::max);
    // The hours weighted are those of messages, so the start drawn is where the session's middle message falls.
    let mut times: Vec<_> = files
        .iter()
        .flat_map(|file| &file.steps)
        .map(|step| step.message.occurred_at)
        .collect();
    times.sort_unstable();
    let middle = times.get(times.len() / 2).copied().unwrap_or_default();
    let mut offset = start - middle;
    // Drawn again rather than moved back, which would pile sessions up against the end. A start that fits is always
    // earlier than the one planned, so import order still holds.
    while offset + end > spec.end {
        offset = plan::start(rng, spec.end) - middle;
    }
    for step in files.iter_mut().flat_map(|file| &mut file.steps) {
        step.retime(offset);
    }

    let weeks = (offset - (spec.end - 157 * WEEK_MS)).max(0) / WEEK_MS;
    let session = Session {
        id: session_id,
        holds_main_thread: true,
        last_position: 0,
        first_event_at: None,
        last_event_at: None,
        project: Some(workspace.project.clone()),
        guessed_project: None,
        start_directory: Some(workspace.root().to_owned()),
        entrypoint: Some(entrypoint.to_owned()),
        title: rng.chance(0.95).then(|| names::title(rng)),
        client_version: Some(format!("2.1.{}", 200 + weeks)),
    };
    let prices = prices::prices(spec.end);
    let main = files.last().map(|file| file.steps.as_slice()).unwrap_or_default();
    let own_rng = &mut Rng::new(spec.seed, CLIENT_REQUESTS, index);
    let requests = client_requests::client_requests(own_rng, &main_plan.key, model, effort, main);
    let calls = priced_calls(&prices, &files, &requests);
    let usage = usage_until(&calls, Timestamp::MAX);
    let latest_message_at = files
        .last()
        .and_then(|file| file.steps.iter().map(|step| step.message.ended_at).max())
        .unwrap_or_default();
    let started_at = calls.iter().map(|priced| priced.started_at).min();
    let totals = recorded_totals(spec, rng, &session.id, &files, &calls, started_at);
    let context = files
        .last()
        .and_then(|file| file.steps.last())
        .and_then(|step| step.message.context_tokens)
        .unwrap_or_default();

    let source = workspace.source();
    let mut items: Vec<_> = files
        .into_iter()
        .map(|file| {
            let is_main = file.thread.key.thread == ThreadId::Main;
            let totals = if is_main { totals.clone() } else { Vec::new() };
            item_of(rng, source, &session, file, totals)
        })
        .collect();
    let requests_item = format!("{folder}/subagents/model-calls/calls.jsonl.record");
    items.extend(item_of_requests(own_rng, source, requests_item, requests));
    Built {
        items,
        tail: Tail {
            workspace,
            session,
            item,
            model,
            effort,
            position: main_position,
            context,
            started_at,
            latest_message_at,
            usage,
        },
    }
}

fn item_of(rng: &mut Rng, source: &str, session: &Session, file: ThreadFile, totals: Vec<RecordedTotal>) -> Item {
    let mut totals = totals.into_iter().peekable();
    let is_main = file.thread.key.thread == ThreadId::Main;
    let mut steps = file.steps.into_iter().peekable();
    let mut batches: Vec<Batch> = Vec::new();
    // Results of a batch's last message are read with the next one.
    let mut late_starts = Vec::new();
    let mut late_results = Vec::new();
    let mut thread = Some(file.thread);
    let mut latest = 0;
    while steps.peek().is_some() {
        let mut batch = Batch {
            source: source.to_owned(),
            item: file.name.clone(),
            parser_version: PARSER_VERSION,
            threads: thread.take().into_iter().collect(),
            tool_starts: std::mem::take(&mut late_starts),
            tool_results: std::mem::take(&mut late_results),
            ..Batch::default()
        };
        let mut chunk: Vec<Step> = steps.by_ref().take(MESSAGES_IN_A_BATCH).collect();
        if steps.peek().is_some()
            && let Some(last) = chunk.last_mut()
        {
            for invocation in &mut last.invocations {
                late_starts.extend(invocation.start.take());
                late_results.extend(invocation.result.take());
            }
        }
        let first_event_at = chunk.first().map(Step::starts_at);
        let last_event_at = chunk.iter().map(Step::ends_at).max();
        let mut last_position = 0;
        for step in chunk {
            latest = step.message.ended_at.max(latest);
            last_position = step.message.positions.last;
            batch.turns.extend(step.turn);
            batch.turn_spans.extend(step.span);
            batch.compactions.extend(step.compaction);
            batch.messages.push(step.message);
            for invocation in step.invocations {
                batch.tool_starts.extend(invocation.start);
                batch.tool_results.extend(invocation.result);
            }
        }
        batch.sessions.push(Session {
            last_position,
            first_event_at,
            last_event_at,
            title: session.title.clone().filter(|_| is_main),
            holds_main_thread: is_main,
            ..session.clone()
        });
        let position = if steps.peek().is_some() {
            batch.recorded_totals.extend(std::iter::from_fn(|| {
                totals.next_if(|total| total.position <= last_position + 1)
            }));
            last_position + 1
        } else {
            batch.recorded_totals.extend(totals.by_ref());
            file.end_position
        };
        batch.checkpoint = ids::checkpoint(rng, position, latest);
        batches.push(batch);
    }
    Item {
        modified: latest,
        batches,
    }
}

fn item_of_requests(rng: &mut Rng, source: &str, item: String, requests: Vec<ClientRequest>) -> Option<Item> {
    let last = requests.last()?;
    let modified = last.ended_at;
    let batch = Batch {
        source: source.to_owned(),
        item,
        parser_version: PARSER_VERSION,
        checkpoint: ids::checkpoint(rng, last.position + 1, modified),
        client_requests: requests,
        ..Batch::default()
    };
    Some(Item {
        modified,
        batches: vec![batch],
    })
}

struct PricedCall<'a> {
    started_at: Timestamp,
    ended_at: Timestamp,
    call: &'a ModelCall,
    cost: Option<u64>,
}

fn priced_calls<'a>(prices: &[Price], files: &'a [ThreadFile], requests: &'a [ClientRequest]) -> Vec<PricedCall<'a>> {
    let messages = files.iter().flat_map(|file| &file.steps).map(|step| &step.message);
    let of_messages = messages.map(|message| (message.occurred_at, message.ended_at, &message.model_calls));
    let of_requests = requests.iter();
    let of_requests = of_requests.map(|request| (request.started_at, request.ended_at, &request.model_calls));
    of_messages
        .chain(of_requests)
        .flat_map(|(started_at, ended_at, calls)| {
            calls.iter().map(move |call| PricedCall {
                started_at,
                ended_at,
                call,
                cost: prices::cost(prices, call, started_at),
            })
        })
        .collect()
}

fn usage_until(calls: &[PricedCall<'_>], latest: Timestamp) -> Vec<RecordedUsage> {
    let mut usage = Vec::new();
    for priced in calls.iter().filter(|priced| priced.ended_at <= latest) {
        add(&mut usage, priced.call, priced.cost);
    }
    usage
}

fn recorded_totals(
    spec: &Spec,
    rng: &mut Rng,
    session: &str,
    files: &[ThreadFile],
    calls: &[PricedCall<'_>],
    starts_at: Option<Timestamp>,
) -> Vec<RecordedTotal> {
    let Some(main) = files.last() else {
        return Vec::new();
    };
    if main.steps.is_empty() || !rng.chance(proportions::SESSIONS_WITH_A_RECORDED_TOTAL) {
        return Vec::new();
    }
    let count = rng.weighted(proportions::RECORDED_TOTALS).copied().unwrap_or(1);
    let last = main.steps.len() - 1;
    let mut cuts: BTreeSet<usize> = (1..count).map(|_| rng.below(main.steps.len())).collect();
    cuts.insert(last);
    let unseen = rng.chance(proportions::SESSIONS_WITH_UNSEEN_USAGE).then(|| ModelCall {
        kind: lustrum_model::ModelCallKind::Message,
        model: Some("claude-haiku-5-5".to_owned()),
        speed: None,
        inference_region: None,
        web_searches: 0,
        tokens: lustrum_model::Tokens {
            input: rng.between(500, 5_000),
            output: rng.between(20, 400),
            ..lustrum_model::Tokens::default()
        },
    });
    let unseen_cost = unseen
        .as_ref()
        .and_then(|call| prices::cost(&prices::prices(spec.end), call, spec.end));
    let excess = rng.unit() * proportions::MOST_EXCESS_OF_RECORDED_TOTALS;
    cuts.into_iter()
        .map(|cut| {
            let latest = main.steps.iter().take(cut + 1).map(|step| step.message.ended_at).max();
            let mut usage = usage_until(calls, latest.unwrap_or_default());
            if let Some(call) = &unseen {
                add(&mut usage, call, unseen_cost);
            }
            raise(&mut usage, excess);
            let position = match main.steps.get(cut) {
                Some(step) if cut < last => step.message.positions.last + 1,
                _ => main.end_position,
            };
            RecordedTotal {
                session: session.to_owned(),
                position,
                latest_message_at: latest,
                starts_at,
                usage,
            }
        })
        .collect()
}

pub fn raise(usage: &mut [RecordedUsage], excess: f64) {
    let raise = |value: u64| value + (value as f64 * excess) as u64;
    for model in usage {
        model.input_tokens = raise(model.input_tokens);
        model.output_tokens = raise(model.output_tokens);
        model.cache_read_tokens = raise(model.cache_read_tokens);
        model.cost_nanodollars = model.cost_nanodollars.map(raise);
    }
}

pub fn add(usage: &mut Vec<RecordedUsage>, call: &ModelCall, cost: Option<u64>) {
    if call.model.is_none() {
        return;
    }
    let index = usage
        .iter()
        .position(|usage| usage.model == call.model)
        .unwrap_or_else(|| {
            usage.push(RecordedUsage {
                model: call.model.clone(),
                web_searches: 0,
                input_tokens: 0,
                output_tokens: 0,
                thinking_tokens: Some(0),
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                cache_write_5m_tokens: Some(0),
                cache_write_1h_tokens: Some(0),
                cost_nanodollars: cost.map(|_| 0),
            });
            usage.len() - 1
        });
    let Some(sum) = usage.get_mut(index) else { return };
    let tokens = &call.tokens;
    sum.web_searches += call.web_searches;
    sum.input_tokens += tokens.input;
    sum.output_tokens += tokens.output;
    sum.thinking_tokens = sum.thinking_tokens.map(|sum| sum + tokens.thinking.unwrap_or_default());
    sum.cache_read_tokens += tokens.cache_read;
    sum.cache_write_tokens += tokens.cache_write_5m + tokens.cache_write_1h;
    sum.cache_write_5m_tokens = sum.cache_write_5m_tokens.map(|sum| sum + tokens.cache_write_5m);
    sum.cache_write_1h_tokens = sum.cache_write_1h_tokens.map(|sum| sum + tokens.cache_write_1h);
    sum.cost_nanodollars = sum.cost_nanodollars.zip(cost).map(|(sum, cost)| sum + cost);
}
