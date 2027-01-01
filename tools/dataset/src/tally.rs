use std::collections::{BTreeMap, HashMap, HashSet};

use lustrum_model::{Batch, Message, ModelCallKind, Outcome, ThreadId, ThreadKey, ToolResult};

struct Call {
    tool: String,
    called_at: i64,
}

/// Counts the batches given to it. They must be in an order that reads each file from its start.
#[derive(Default)]
pub struct Tally {
    pub messages: u64,
    pub tool_calls: u64,
    pub client_requests: u64,
    messages_by_thread: HashMap<ThreadKey, u64>,
    messages_by_model: HashMap<Option<String>, u64>,
    previous_in_thread: HashMap<ThreadKey, i64>,
    gaps: Vec<i64>,
    main_cache_reads: Vec<u64>,
    subagent_outputs: Vec<u64>,
    calls: HashMap<String, Call>,
    starts: HashMap<String, i64>,
    results: HashMap<String, ToolResult>,
    path_accesses: u64,
    paths: HashSet<(String, String)>,
}

impl Tally {
    pub fn add(&mut self, batch: Batch) {
        self.client_requests += batch.client_requests.len() as u64;
        let starts = batch.tool_starts.into_iter();
        self.starts
            .extend(starts.map(|start| (start.tool_call, start.started_at)));
        let results = batch.tool_results.into_iter();
        self.results
            .extend(results.map(|result| (result.tool_call.clone(), result)));
        batch.messages.into_iter().for_each(|message| self.add_message(message));
    }

    fn add_message(&mut self, message: Message) {
        self.messages += 1;
        *self.messages_by_thread.entry(message.thread.clone()).or_default() += 1;
        let previous = self
            .previous_in_thread
            .insert(message.thread.clone(), message.occurred_at);
        self.gaps
            .extend(previous.map(|previous| message.occurred_at - previous));

        let mut steps = message.model_calls;
        steps.retain(|call| call.kind == ModelCallKind::Message);
        if let Some(first) = steps.first() {
            *self.messages_by_model.entry(first.model.clone()).or_default() += 1;
            if message.thread.thread == ThreadId::Main {
                let cache_read = steps.iter().map(|step| step.tokens.cache_read).sum();
                self.main_cache_reads.push(cache_read);
            } else {
                let output = steps.iter().map(|step| step.tokens.output).sum();
                self.subagent_outputs.push(output);
            }
        }

        for call in message.tool_calls {
            self.tool_calls += 1;
            if let ("Read" | "Edit" | "Write", Some(path)) = (call.tool.name.as_str(), call.descriptor) {
                self.path_accesses += 1;
                self.paths.insert((message.thread.session.clone(), path));
            }
            let (tool, called_at) = (call.tool.name, call.called_at);
            self.calls.insert(call.id, Call { tool, called_at });
        }
    }

    pub fn proportions(&self) -> BTreeMap<&'static str, f64> {
        let (main, subagent): (Vec<_>, Vec<_>) = self
            .messages_by_thread
            .iter()
            .partition(|(key, _)| key.thread == ThreadId::Main);
        let sessions: HashSet<_> = self.messages_by_thread.keys().map(|key| &key.session).collect();
        let mean = |threads: &[(&ThreadKey, &u64)]| {
            ratio(
                threads.iter().map(|(_, messages)| **messages).sum(),
                threads.len() as u64,
            )
        };
        let with_outcome = |outcome| self.results.values().filter(|one| one.outcome == outcome).count() as u64;
        let finished = self.results.len() as u64;
        let (failed, denied) = (with_outcome(Outcome::Failed), with_outcome(Outcome::Denied));
        let exact = self.results.keys().filter(|id| self.starts.contains_key(*id)).count() as u64;
        let share_of_calls = |tool| {
            let calls = self.calls.values().filter(|call| call.tool == tool).count() as u64;
            percent(calls, self.tool_calls)
        };
        let bash = self.results.iter().filter_map(|(id, result)| {
            let call = self.calls.get(id).filter(|call| call.tool == "Bash")?;
            Some(result.ended_at - self.starts.get(id).unwrap_or(&call.called_at))
        });
        let short_gaps = self.gaps.iter().filter(|gap| (1_000..5_000).contains(*gap)).count() as u64;
        let repeats = self.path_accesses - self.paths.len() as u64;
        BTreeMap::from([
            (
                "client requests per 1,000 messages",
                ratio(self.client_requests * 1_000, self.messages),
            ),
            ("messages per main thread, mean", mean(&main)),
            ("messages per subagent thread, mean", mean(&subagent)),
            (
                "subagents per session, mean",
                ratio(subagent.len() as u64, sessions.len() as u64),
            ),
            ("cache read tokens, main, p50", median(&self.main_cache_reads) as f64),
            ("output tokens, subagent, p50", median(&self.subagent_outputs) as f64),
            ("Bash share of calls %", share_of_calls("Bash")),
            ("Read share of calls %", share_of_calls("Read")),
            ("Bash ms p50", median(&bash.collect::<Vec<_>>()) as f64),
            ("errors % of finished calls", percent(failed + denied, finished)),
            ("denials % of errors", percent(denied, failed + denied)),
            ("exact starts %", percent(exact, finished)),
            ("tool calls per message", ratio(self.tool_calls, self.messages)),
            (
                "messages by claude-opus-5-5 %",
                percent(
                    self.messages_by_model[&Some("claude-opus-5-5".to_owned())],
                    self.messages_by_model.values().sum(),
                ),
            ),
            ("repeated paths in a session %", percent(repeats, self.path_accesses)),
            ("message gaps 1-5 s %", percent(short_gaps, self.gaps.len() as u64)),
        ])
    }
}

fn ratio(part: u64, whole: u64) -> f64 {
    part as f64 / whole as f64
}

fn percent(part: u64, whole: u64) -> f64 {
    100.0 * ratio(part, whole)
}

fn median<T: Copy + Ord>(values: &[T]) -> T {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    sorted[(sorted.len() - 1) / 2]
}
