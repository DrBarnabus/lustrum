use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use lustrum_model::{Batch, ModelCallKind, Outcome, ThreadId, ThreadKey};

use crate::DAY_MS;

#[derive(Default)]
struct SessionCounts {
    messages: u64,
    tool_calls: u64,
    subagents: BTreeSet<String>,
    turns: u64,
    compactions: u64,
    directories: BTreeSet<String>,
    branches: BTreeSet<String>,
    paths: BTreeSet<String>,
}

struct ThreadCounts {
    messages: u64,
    first: i64,
    last: i64,
}

#[derive(Default)]
struct ToolCounts {
    calls: u64,
    finished: u64,
    failed: u64,
    denied: u64,
    exact: u64,
    milliseconds: Vec<u64>,
    input_bytes: Vec<u64>,
    result_bytes: Vec<u64>,
}

struct OpenCall {
    tool: String,
    called_at: i64,
    exact: bool,
}

#[derive(Default)]
struct TokenSamples {
    cache_read: Vec<u64>,
    cache_write: Vec<u64>,
    output: Vec<u64>,
    thinking: Vec<u64>,
}

/// Counts the batches given to it. They must be in an order that reads each file from its start.
#[derive(Default)]
pub struct Tally {
    batches: u64,
    items: BTreeSet<(String, String)>,
    sessions: BTreeMap<String, SessionCounts>,
    threads: BTreeMap<(String, String), ThreadCounts>,
    /// The first and last event of each session.
    spans: BTreeMap<String, (i64, i64)>,
    tools: BTreeMap<String, ToolCounts>,
    open_calls: BTreeMap<String, OpenCall>,
    starts: BTreeMap<String, i64>,
    models: BTreeMap<String, u64>,
    main_tokens: TokenSamples,
    subagent_tokens: TokenSamples,
    hours: [u64; 24],
    weekdays: [u64; 7],
    previous_in_thread: BTreeMap<(String, String), i64>,
    gaps: Vec<u64>,
    messages: u64,
    client_requests: u64,
    sessions_with_requests: BTreeSet<String>,
    tool_calls: u64,
    two_steps: u64,
    advised: u64,
    path_accesses: u64,
    path_repeats: u64,
}

fn thread_name(key: &ThreadKey) -> (String, String) {
    let thread = match &key.thread {
        ThreadId::Main => String::new(),
        ThreadId::Subagent(id) => id.clone(),
    };
    (key.session.clone(), thread)
}

impl Tally {
    pub fn add(&mut self, batch: &Batch) {
        self.batches += 1;
        self.items.insert((batch.source.clone(), batch.item.clone()));
        for turn in &batch.turns {
            if turn.thread.thread == ThreadId::Main {
                self.sessions.entry(turn.thread.session.clone()).or_default().turns += 1;
            }
        }
        for compaction in &batch.compactions {
            self.sessions
                .entry(compaction.thread.session.clone())
                .or_default()
                .compactions += 1;
        }
        for session in &batch.sessions {
            let (Some(first), Some(last)) = (session.first_event_at, session.last_event_at) else {
                continue;
            };
            let span = self.spans.entry(session.id.clone()).or_insert((first, last));
            *span = (span.0.min(first), span.1.max(last));
        }
        for start in &batch.tool_starts {
            self.starts.insert(start.tool_call.clone(), start.started_at);
        }
        for request in &batch.client_requests {
            self.client_requests += 1;
            self.sessions_with_requests.insert(request.thread.session.clone());
        }
        for message in &batch.messages {
            self.messages += 1;
            let thread = thread_name(&message.thread);
            let counts = self.threads.entry(thread.clone()).or_insert(ThreadCounts {
                messages: 0,
                first: message.occurred_at,
                last: message.ended_at,
            });
            counts.messages += 1;
            counts.last = counts.last.max(message.ended_at);
            if let Some(previous) = self.previous_in_thread.insert(thread.clone(), message.occurred_at) {
                self.gaps.push((message.occurred_at - previous).max(0) as u64);
            }
            let hour = message.occurred_at.rem_euclid(DAY_MS) / 3_600_000;
            if let Some(count) = self.hours.get_mut(hour as usize) {
                *count += 1;
            }
            let weekday = (message.occurred_at.div_euclid(DAY_MS) + 3).rem_euclid(7);
            if let Some(count) = self.weekdays.get_mut(weekday as usize) {
                *count += 1;
            }

            let session = self.sessions.entry(message.thread.session.clone()).or_default();
            session.messages += 1;
            session.tool_calls += message.tool_calls.len() as u64;
            if !thread.1.is_empty() {
                session.subagents.insert(thread.1.clone());
            }
            if let Some(location) = &message.location {
                session.directories.insert(location.directory.clone());
                session.branches.extend(location.branch.clone());
            }

            let steps: Vec<_> = message
                .model_calls
                .iter()
                .filter(|call| call.kind == ModelCallKind::Message)
                .collect();
            self.two_steps += u64::from(steps.len() > 1);
            self.advised += u64::from(steps.len() < message.model_calls.len());
            if let Some(call) = steps.first() {
                *self.models.entry(call.model.clone().unwrap_or_default()).or_default() += 1;
                let samples = if thread.1.is_empty() {
                    &mut self.main_tokens
                } else {
                    &mut self.subagent_tokens
                };
                let sum = |of: fn(&lustrum_model::Tokens) -> u64| steps.iter().map(|step| of(&step.tokens)).sum();
                samples.cache_read.push(sum(|tokens| tokens.cache_read));
                samples
                    .cache_write
                    .push(sum(|tokens| tokens.cache_write_5m + tokens.cache_write_1h));
                samples.output.push(sum(|tokens| tokens.output));
                samples.thinking.push(sum(|tokens| tokens.thinking.unwrap_or_default()));
            }

            for call in &message.tool_calls {
                self.tool_calls += 1;
                let name = match call.tool.mcp_server {
                    Some(_) => "mcp".to_owned(),
                    None => call.tool.name.clone(),
                };
                if matches!(name.as_str(), "Read" | "Edit" | "Write")
                    && let Some(path) = &call.descriptor
                {
                    self.path_accesses += 1;
                    self.path_repeats += u64::from(!session.paths.insert(path.clone()));
                }
                let counts = self.tools.entry(name.clone()).or_default();
                counts.calls += 1;
                counts.input_bytes.extend(call.input_bytes);
                self.open_calls.insert(
                    call.id.clone(),
                    OpenCall {
                        tool: name,
                        called_at: call.called_at,
                        exact: false,
                    },
                );
            }
        }
        for (id, started_at) in std::mem::take(&mut self.starts) {
            match self.open_calls.get_mut(&id) {
                Some(call) => {
                    call.called_at = started_at;
                    call.exact = true;
                }
                None => {
                    self.starts.insert(id, started_at);
                }
            }
        }
        for result in &batch.tool_results {
            let Some(call) = self.open_calls.remove(&result.tool_call) else {
                continue;
            };
            let counts = self.tools.entry(call.tool).or_default();
            counts.finished += 1;
            counts.exact += u64::from(call.exact);
            counts.failed += u64::from(result.outcome == Outcome::Failed);
            counts.denied += u64::from(result.outcome == Outcome::Denied);
            counts
                .milliseconds
                .push((result.ended_at - call.called_at).max(0) as u64);
            counts.result_bytes.extend(result.result_bytes);
        }
    }

    pub fn summary(mut self) -> Summary {
        let mut rows = Vec::new();
        self.session_rows(&mut rows);
        self.message_rows(&mut rows);
        self.tool_rows(&mut rows);
        Summary {
            batches: self.batches,
            items: self.items.len() as u64,
            sessions: self.sessions.len() as u64,
            messages: self.messages,
            client_requests: self.client_requests,
            tool_calls: self.tool_calls,
            comparisons: rows,
        }
    }

    fn session_rows(&self, rows: &mut Vec<Comparison>) {
        let of = |count: fn(&SessionCounts) -> u64| -> Vec<u64> { self.sessions.values().map(count).collect() };
        spread(
            rows,
            "messages per session",
            of(|session| session.messages),
            [30.0, 590.0, 160.0],
        );
        spread(
            rows,
            "tool calls per session",
            of(|session| session.tool_calls),
            [45.0, 750.0, 180.0],
        );
        spread(
            rows,
            "subagents per session",
            of(|session| session.subagents.len() as u64),
            [0.0, 7.0, 4.0],
        );
        spread(
            rows,
            "turns per session",
            of(|session| session.turns),
            [2.0, 25.0, 11.0],
        );
        spread(
            rows,
            "directories per session",
            of(|session| session.directories.len() as u64),
            [1.0, 7.0, 3.0],
        );
        spread(
            rows,
            "branches per session",
            of(|session| session.branches.len() as u64),
            [1.0, 4.0, 1.9],
        );
        let compacted = self.sessions.values().filter(|session| session.compactions > 0).count();
        push(
            rows,
            "sessions with a compaction %",
            8.5,
            percent(compacted as u64, self.sessions.len() as u64),
        );
        let compactions = self.sessions.values().map(|session| session.compactions).sum::<u64>();
        push(
            rows,
            "compactions per session",
            0.15,
            compactions as f64 / self.sessions.len().max(1) as f64,
        );
        push(
            rows,
            "sessions with a client request %",
            12.5,
            percent(self.sessions_with_requests.len() as u64, self.sessions.len() as u64),
        );
        push(
            rows,
            "client requests per 1,000 messages",
            5.0,
            self.client_requests as f64 * 1_000.0 / self.messages.max(1) as f64,
        );
        let threads = |main: bool, of: fn(&ThreadCounts) -> u64| -> Vec<u64> {
            self.threads
                .iter()
                .filter(|((_, thread), _)| thread.is_empty() == main)
                .map(|(_, counts)| of(counts))
                .collect()
        };
        let messages: fn(&ThreadCounts) -> u64 = |thread| thread.messages;
        spread(
            rows,
            "messages per main thread",
            threads(true, messages),
            [20.0, 180.0, 58.0],
        );
        spread(
            rows,
            "messages per subagent thread",
            threads(false, messages),
            [12.0, 57.0, 25.0],
        );
        let sessions = self
            .spans
            .values()
            .map(|&(first, last)| (last - first).max(0) as u64 / 1_000)
            .collect();
        spread(
            rows,
            "seconds from a session's first event to its last",
            sessions,
            [720.0, 15_000.0, 4_900.0],
        );
        let seconds = threads(false, |thread| (thread.last - thread.first).max(0) as u64 / 1_000);
        spread(
            rows,
            "seconds a subagent thread lasts",
            seconds,
            [120.0, 1_200.0, 810.0],
        );
    }

    fn message_rows(&mut self, rows: &mut Vec<Comparison>) {
        for (kind, samples, targets) in [
            (
                "main",
                std::mem::take(&mut self.main_tokens),
                [
                    [160_000.0, 340_000.0, 190_000.0],
                    [1_200.0, 5_800.0, 3_200.0],
                    [390.0, 1_700.0, 880.0],
                    [63.0, 600.0, 320.0],
                ],
            ),
            (
                "subagent",
                std::mem::take(&mut self.subagent_tokens),
                [
                    [110_000.0, 250_000.0, 130_000.0],
                    [2_200.0, 9_600.0, 6_200.0],
                    [380.0, 2_200.0, 990.0],
                    [97.0, 1_100.0, 450.0],
                ],
            ),
        ] {
            let [read, write, output, thinking] = targets;
            spread(rows, &format!("cache read tokens, {kind}"), samples.cache_read, read);
            spread(rows, &format!("cache write tokens, {kind}"), samples.cache_write, write);
            spread(rows, &format!("output tokens, {kind}"), samples.output, output);
            spread(rows, &format!("thinking tokens, {kind}"), samples.thinking, thinking);
        }
        let modelled: u64 = self.models.values().sum();
        for (model, share) in [
            ("claude-opus-5-5", 85.0),
            ("claude-opus-5-6", 5.5),
            ("claude-fable-5-2", 4.5),
            ("claude-sonnet-5-5", 3.0),
            ("claude-sonnet-5-6", 1.0),
            ("claude-haiku-5-5", 1.0),
        ] {
            let count = self.models.get(model).copied().unwrap_or_default();
            push(rows, &format!("messages by {model} %"), share, percent(count, modelled));
        }
        push(
            rows,
            "messages with two steps %",
            1.0,
            percent(self.two_steps, self.messages),
        );
        push(
            rows,
            "messages with an advisor %",
            1.0,
            percent(self.advised, self.messages),
        );

        let gaps = self.gaps.len() as u64;
        for (name, low, high, share) in [
            ("under 1 s", 0, 1_000, 0.5),
            ("1-5 s", 1_000, 5_000, 43.0),
            ("5-15 s", 5_000, 15_000, 30.0),
            ("15-60 s", 15_000, 60_000, 17.0),
            ("1-5 min", 60_000, 300_000, 7.5),
            ("over 5 min", 300_000, u64::MAX, 2.5),
        ] {
            let count = self.gaps.iter().filter(|&&gap| gap >= low && gap < high).count();
            push(
                rows,
                &format!("message gaps {name} %"),
                share,
                percent(count as u64, gaps),
            );
        }
        for (hour, share) in [(3, 0.0), (10, 13.0), (12, 7.0), (15, 12.0), (20, 1.0)] {
            let count = self.hours.get(hour).copied().unwrap_or_default();
            push(
                rows,
                &format!("messages at {hour:02}:00 %"),
                share,
                percent(count, self.messages),
            );
        }
        let days = [
            ("Monday", 18.0),
            ("Tuesday", 20.0),
            ("Wednesday", 20.0),
            ("Thursday", 19.0),
            ("Friday", 17.0),
            ("Saturday", 3.0),
            ("Sunday", 3.0),
        ];
        for ((name, share), &count) in days.into_iter().zip(&self.weekdays) {
            push(
                rows,
                &format!("messages on {name} %"),
                share,
                percent(count, self.messages),
            );
        }
    }

    fn tool_rows(&mut self, rows: &mut Vec<Comparison>) {
        let total = |of: fn(&ToolCounts) -> u64| self.tools.values().map(of).sum::<u64>();
        let (calls, finished) = (total(|tool| tool.calls), total(|tool| tool.finished));
        let (failed, denied) = (total(|tool| tool.failed), total(|tool| tool.denied));
        push(
            rows,
            "errors % of finished calls",
            1.5,
            percent(failed + denied, finished),
        );
        push(rows, "denials % of errors", 35.0, percent(denied, failed + denied));
        push(rows, "unfinished calls %", 0.01, percent(calls - finished, calls));
        push(rows, "exact starts %", 6.0, percent(total(|tool| tool.exact), finished));
        push(
            rows,
            "tool calls per message",
            1.1,
            calls as f64 / self.messages.max(1) as f64,
        );
        push(
            rows,
            "repeated paths in a session %",
            45.0,
            percent(self.path_repeats, self.path_accesses),
        );
        let mut tools = std::mem::take(&mut self.tools);
        for (name, share, errors, milliseconds, input, result) in [
            ("Bash", 76.0, 2.0, [570.0, 12_000.0], 280.0, 2_000.0),
            ("Read", 8.5, 0.5, [30.0, 130.0], 100.0, 9_700.0),
            ("Grep", 2.5, 0.5, [60.0, 200.0], 150.0, 1_500.0),
            ("Edit", 2.5, 0.5, [50.0, 230.0], 510.0, 120.0),
            ("Write", 2.5, 2.5, [80.0, 420.0], 5_700.0, 190.0),
            ("AskUserQuestion", 1.0, 0.0, [73_000.0, 800_000.0], 2_400.0, 1_200.0),
            ("mcp", 0.5, 4.0, [2_700.0, 14_000.0], 110.0, 360.0),
            ("Agent", 0.5, 5.0, [3_200.0, 33_000.0], 3_500.0, 310.0),
        ] {
            let mut tool = tools.remove(name).unwrap_or_default();
            push(
                rows,
                &format!("{name} share of calls %"),
                share,
                percent(tool.calls, calls),
            );
            push(
                rows,
                &format!("{name} errors %"),
                errors,
                percent(tool.failed + tool.denied, tool.finished),
            );
            tool.milliseconds.sort_unstable();
            tool.input_bytes.sort_unstable();
            tool.result_bytes.sort_unstable();
            let [p50, p90] = milliseconds;
            push(rows, &format!("{name} ms p50"), p50, percentile(&tool.milliseconds, 50));
            push(rows, &format!("{name} ms p90"), p90, percentile(&tool.milliseconds, 90));
            push(
                rows,
                &format!("{name} input bytes p50"),
                input,
                percentile(&tool.input_bytes, 50),
            );
            push(
                rows,
                &format!("{name} result bytes p50"),
                result,
                percentile(&tool.result_bytes, 50),
            );
        }
    }
}

fn percent(part: u64, whole: u64) -> f64 {
    part as f64 * 100.0 / whole.max(1) as f64
}

fn percentile(sorted: &[u64], percent: usize) -> f64 {
    let rank = (sorted.len() * percent).div_ceil(100).saturating_sub(1);
    sorted.get(rank).copied().unwrap_or_default() as f64
}

fn push(rows: &mut Vec<Comparison>, name: &str, target: f64, generated: f64) {
    rows.push(Comparison {
        name: name.to_owned(),
        target,
        generated,
    });
}

fn spread(rows: &mut Vec<Comparison>, name: &str, mut values: Vec<u64>, [p50, p90, mean]: [f64; 3]) {
    values.sort_unstable();
    push(rows, &format!("{name}, p50"), p50, percentile(&values, 50));
    push(rows, &format!("{name}, p90"), p90, percentile(&values, 90));
    let average = values.iter().sum::<u64>() as f64 / values.len().max(1) as f64;
    push(rows, &format!("{name}, mean"), mean, average);
}

#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    pub name: String,
    pub target: f64,
    pub generated: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub batches: u64,
    pub items: u64,
    pub sessions: u64,
    pub messages: u64,
    /// These are no events.
    pub client_requests: u64,
    pub tool_calls: u64,
    pub comparisons: Vec<Comparison>,
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "{} events: {} messages and {} tool calls",
            self.messages + self.tool_calls,
            self.messages,
            self.tool_calls
        )?;
        writeln!(
            f,
            "{} sessions, {} files, {} client requests, {} batches\n",
            self.sessions, self.items, self.client_requests, self.batches
        )?;
        writeln!(f, "{:<52} {:>12} {:>12}", "", "target", "generated")?;
        for row in &self.comparisons {
            writeln!(f, "{:<52} {:>12.2} {:>12.2}", row.name, row.target, row.generated)?;
        }
        Ok(())
    }
}
