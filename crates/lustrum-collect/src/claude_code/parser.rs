use std::{borrow::Cow, collections::BTreeSet};

use indexmap::IndexMap;
use lustrum_model::{
    Batch, Compaction, Location, Message, Outcome, Positions, RecordedTotal, Session, SkipReason, Skipped, Thread,
    ThreadId, ThreadKey, Timestamp, ToolCall, ToolResult, ToolStart, Turn, TurnSpan,
};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::{
    PARSER_VERSION,
    client_request::Sent,
    json::{MAX_COUNT, Object, text_length},
    metadata,
    record::{self, CompactMetadata, Record, ResultBlock, Started, Usage},
    report::{MalformedLine, RecordError, Report, TypeOf, UnknownType},
    tool,
    turn::{CurrentTurn, is_new_work},
    usage::{self, Calls},
};

const SYNTHETIC_MODEL: &str = "<synthetic>";

/// The start of 2025, before the first release of Claude Code.
const EARLIEST_TIME: Timestamp = 1_735_689_600_000;
/// How far another machine's clock may be ahead of this one.
const CLOCK_TOLERANCE_MS: Timestamp = 24 * 60 * 60 * 1000;

const UNUSED_RECORDS: &[&str] = &[
    "agent-name",
    "api-request",
    "api-request-blob",
    "api-request-route",
    "api-request-shape",
    "artifact-autoreact-ledger",
    "atis-latch",
    "attachment",
    "bridge-session",
    "custom-title",
    "file-history-delta",
    "file-history-snapshot",
    "fork-context-ref",
    "last-prompt",
    "mode",
    "permission-mode",
    "pr-link",
    "queue-operation",
    "session-owner",
    "tools-used",
];

const UNUSED_SYSTEM_RECORDS: &[&str] = &[
    "agents_killed",
    "informational",
    "local_command",
    "scheduled_task_fire",
    "stop_hook_summary",
];

/// What must be kept between two lines of a transcript to carry on from the second in a new [`Parser`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// The time of the nearest earlier record that has one.
    pub latest_time: Option<Timestamp>,
    pub latest_message_at: Option<Timestamp>,
    pub start_directory: Option<String>,
    pub entrypoint: Option<String>,
    pub turn: Option<CurrentTurn>,
    /// Calls that can start subagents and have no result yet.
    pub spawning_calls: BTreeSet<String>,
    /// Client requests without an answer yet, in the order they were sent.
    pub sent: Vec<Sent>,
}

/// A call to `Workflow`, and the run it started. The run's folder holds the transcripts of its subagents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowRun {
    pub run: String,
    pub tool_call: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    /// Its source, item, reading and checkpoint are left for the caller to fill in.
    pub batch: Batch,
    pub state: State,
    pub report: Report,
    /// Always started by the thread that the transcript belongs to.
    pub workflow_runs: Vec<WorkflowRun>,
    /// When the thread last finished its work. It has gone on if anything happened in it later.
    pub finished_at: Option<Timestamp>,
    /// When the main thread last got a prompt. Its turn is only in the batch once it has a reply.
    pub prompted_at: Option<Timestamp>,
    pub launches: Vec<Launch>,
}

/// A call that was answered as soon as the agents it starts were launched, so that they go on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    /// The agent's own ID for the call.
    pub tool_call: String,
    pub at: Timestamp,
}

/// What the lines of a file are about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    Thread,
    /// Requests that Claude Code made for itself. The file describes neither its thread nor its session.
    ClientRequests,
}

/// Turns consecutive lines of one transcript into a batch.
pub struct Parser {
    pub(super) thread: ThreadKey,
    content: Content,
    now: Timestamp,
    /// Of the line that is being read.
    position: u64,
    pub(super) state: State,
    session: Option<Session>,
    messages: IndexMap<String, Message>,
    pub(super) batch: Batch,
    pub(super) report: Report,
    workflow_runs: Vec<WorkflowRun>,
    finished_at: Option<Timestamp>,
    prompted_at: Option<Timestamp>,
    launches: Vec<Launch>,
}

impl Parser {
    /// `state` is the default one at the start of a transcript.
    pub fn new(thread: ThreadKey, content: Content, state: State, now: Timestamp) -> Self {
        Self {
            thread,
            content,
            now,
            position: 0,
            state,
            session: None,
            messages: IndexMap::new(),
            batch: Batch {
                parser_version: PARSER_VERSION,
                ..Batch::default()
            },
            report: Report::default(),
            workflow_runs: Vec::new(),
            finished_at: None,
            prompted_at: None,
            launches: Vec::new(),
        }
    }

    /// Describes the subagent that the transcript belongs to from its metadata file, unless that is malformed.
    pub fn read_metadata(&mut self, json: &[u8]) -> Option<&Thread> {
        match metadata::describe(self.thread.clone(), json) {
            Ok(described) => {
                self.batch.threads.push(described);
                self.batch.threads.last()
            }
            Err(error) => {
                self.report.malformed_metadata = Some(error);
                None
            }
        }
    }

    /// `line` must be complete, with or without its line ending.
    pub fn read_line(&mut self, position: u64, line: &[u8]) {
        if line.trim_ascii().is_empty() {
            return;
        }
        self.position = position;
        let read = match self.content {
            Content::Thread => self.read_record(position, line),
            Content::ClientRequests => self.read_client_request(position, line),
        };
        if let Err(error) = read {
            self.report.malformed_lines.push(MalformedLine { position, error });
            self.skip(error.into());
        }
    }

    pub fn finish(mut self) -> Parsed {
        self.batch.sessions.extend(self.session);
        self.batch.messages.extend(self.messages.into_values());
        Parsed {
            batch: self.batch,
            state: self.state,
            report: self.report,
            workflow_runs: self.workflow_runs,
            finished_at: self.finished_at,
            prompted_at: self.prompted_at,
            launches: self.launches,
        }
    }

    pub(super) fn skip_unknown(&mut self, of: TypeOf, name: Option<&str>) {
        let unknown = UnknownType::new(of, name);
        self.skip((&unknown).into());
        *self.report.unknown_types.entry(unknown).or_default() += 1;
    }

    fn skip(&mut self, reason: SkipReason) {
        let skipped = &mut self.batch.skipped;
        match skipped.iter_mut().find(|skipped| skipped.reason == reason) {
            Some(same) => same.positions.push(self.position),
            None => skipped.push(Skipped {
                reason,
                positions: vec![self.position],
            }),
        }
    }

    /// A record that is refused describes nothing but the session.
    fn read_record(&mut self, position: u64, line: &[u8]) -> Result<(), RecordError> {
        let Object(mut record): Object<Record<'_>> = serde_json::from_slice(line)?;
        record.timestamp = self.possible(record.timestamp);
        let kind = record.kind.as_deref().ok_or(RecordError::MissingValue)?;
        self.read_session(position, &record);
        match kind {
            "assistant" => self.read_reply(position, &record),
            "user" => self.read_user_record(&record),
            "system" => self.read_system_record(&record),
            "call-started" => self.read_tool_start(&record),
            "cost-state" => self.read_recorded_total(position, &record),
            "ai-title" => {
                self.read_title(&record);
                Ok(())
            }
            _ => {
                if !UNUSED_RECORDS.contains(&kind) {
                    self.skip_unknown(TypeOf::Record, Some(kind));
                }
                Ok(())
            }
        }
    }

    fn read_system_record(&mut self, record: &Record<'_>) -> Result<(), RecordError> {
        match record.subtype.as_deref() {
            Some("turn_duration") => self.read_turn_span(record),
            Some("compact_boundary") => self.read_compaction(record),
            Some(subtype) if UNUSED_SYSTEM_RECORDS.contains(&subtype) => Ok(()),
            subtype => {
                self.skip_unknown(TypeOf::SystemRecord, subtype);
                Ok(())
            }
        }
    }

    fn possible(&self, time: Option<Timestamp>) -> Option<Timestamp> {
        let possible_times = EARLIEST_TIME..=self.now.saturating_add(CLOCK_TOLERANCE_MS);
        time.filter(|time| possible_times.contains(time))
    }

    pub(super) fn read_time(&mut self, time: Option<Timestamp>) {
        self.state.latest_time = self.possible(time).or(self.state.latest_time);
    }

    fn read_session(&mut self, position: u64, record: &Record<'_>) {
        let time = record.timestamp;
        self.state.latest_time = time.or(self.state.latest_time);

        // A subagent can start in another directory than its session did.
        if self.thread.thread == ThreadId::Main {
            keep_first(&mut self.state.start_directory, record.cwd.as_deref());
        }
        keep_first(&mut self.state.entrypoint, record.entrypoint.as_deref());

        let session = self.session.get_or_insert_with(|| Session {
            id: self.thread.session.clone(),
            holds_main_thread: self.thread.thread == ThreadId::Main,
            last_position: position,
            first_event_at: None,
            last_event_at: None,
            project: None,
            guessed_project: None,
            start_directory: None,
            entrypoint: None,
            title: None,
            client_version: None,
        });
        session.last_position = position;
        session.first_event_at = session.first_event_at.into_iter().chain(time).min();
        session.last_event_at = session.last_event_at.max(time);
        session.start_directory.clone_from(&self.state.start_directory);
        session.entrypoint.clone_from(&self.state.entrypoint);
        keep_last(&mut session.client_version, record.version.as_deref());
    }

    fn read_title(&mut self, record: &Record<'_>) {
        if let Some(session) = &mut self.session {
            keep_last(&mut session.title, record.ai_title.as_deref());
        }
    }

    pub(super) fn time(&self) -> Result<Timestamp, RecordError> {
        self.state.latest_time.ok_or(RecordError::UnknownTime)
    }

    fn read_reply(&mut self, position: u64, record: &Record<'_>) -> Result<(), RecordError> {
        let reply = message(record)?;
        let id = reply.id.as_deref().ok_or(RecordError::MissingValue)?;
        let time = self.time()?;
        let calls = match &reply.usage {
            Some(Object(usage)) if reply.model.as_deref() != Some(SYNTHETIC_MODEL) => {
                Some(Calls::of(usage, reply.model.as_deref())?)
            }
            _ => None,
        };
        let tool_calls = tool_calls(&reply, position, time)?;
        let turn = self.read_turn_of_reply(record, time)?;

        if let Some(Object(usage)) = &reply.usage {
            self.report_usage_entries(usage);
        }
        let spawning = tool_calls.iter().filter(|call| tool::starts_agents(&call.tool.name));
        self.state.spawning_calls.extend(spawning.map(|call| call.id.clone()));
        self.state.latest_message_at = self.state.latest_message_at.max(Some(time));
        let is_final = |reason| !matches!(reason, "pause_turn" | "tool_use");
        if reply.stop_reason.as_deref().is_some_and(is_final) {
            self.finished_at = Some(time);
        }

        let message = self.messages.entry(id.to_owned()).or_insert_with(|| Message {
            id: id.to_owned(),
            thread: self.thread.clone(),
            positions: Positions {
                first: position,
                last: position,
            },
            occurred_at: time,
            ended_at: time,
            turn: None,
            location: None,
            stop_reason: None,
            skill: None,
            effort: None,
            context_tokens: None,
            model_calls: Vec::new(),
            tool_calls: Vec::new(),
        });
        message.positions.last = position;
        message.occurred_at = message.occurred_at.min(time);
        message.ended_at = message.ended_at.max(time);
        message.turn = turn.or(message.turn.take());
        message.location = location_of(record.cwd.as_deref(), record.git_branch.as_deref()).or(message.location.take());
        keep_last(&mut message.stop_reason, reply.stop_reason.as_deref());
        let skill = record.attribution_skill.as_deref().and_then(tool::label);
        keep_last(&mut message.skill, skill.as_deref());
        keep_last(&mut message.effort, record.effort.as_deref());
        if let Some(Calls { calls, context_tokens }) = calls {
            message.model_calls = calls;
            message.context_tokens = Some(context_tokens);
        }
        for call in tool_calls {
            match message.tool_calls.iter_mut().find(|known| known.id == call.id) {
                Some(known) => {
                    known.descriptor = known.descriptor.take().or(call.descriptor);
                    known.input_bytes = known.input_bytes.or(call.input_bytes);
                }
                None => message.tool_calls.push(call),
            }
        }
        Ok(())
    }

    pub(super) fn report_usage_entries(&mut self, usage: &Usage<'_>) {
        for Object(entry) in usage.iterations.iter().flatten() {
            let kind = entry.kind.as_deref();
            if !matches!(kind, Some(usage::STEP | usage::ADVISOR)) {
                self.skip_unknown(TypeOf::UsageEntry, kind);
            }
        }
    }

    fn read_turn_of_reply(&mut self, record: &Record<'_>, time: Timestamp) -> Result<Option<String>, RecordError> {
        let reply = CurrentTurn::read_reply(&mut self.state.turn, &self.thread.thread, record, time)?;
        let Some((turn, is_first)) = reply else {
            return Ok(None);
        };
        if is_first {
            self.batch.turns.push(Turn {
                thread: self.thread.clone(),
                id: turn.id.clone(),
                started_at: turn.started_at,
                started_by: turn.started_by,
            });
        }
        Ok(Some(turn.id.clone()))
    }

    fn read_user_record(&mut self, record: &Record<'_>) -> Result<(), RecordError> {
        let message = message(record)?;
        let is_denied = record.tool_denial_kind.is_some();
        let results = message
            .blocks("tool_result")
            .map(|block| {
                Ok(ToolResult {
                    tool_call: required(block.tool_use_id.as_deref())?,
                    ended_at: self.time()?,
                    outcome: match block.is_error {
                        _ if is_denied => Outcome::Denied,
                        Some(true) => Outcome::Failed,
                        _ => Outcome::Succeeded,
                    },
                    result_bytes: block.content.map(result_length),
                })
            })
            .collect::<Result<Vec<_>, RecordError>>()?;
        CurrentTurn::read_user_record(
            &mut self.state.turn,
            &self.thread.thread,
            record,
            !results.is_empty(),
            self.state.latest_time,
        )?;
        if self.thread.thread == ThreadId::Main && is_new_work(record, !results.is_empty()) {
            self.prompted_at = self.state.latest_time;
        }
        for result in &results {
            if self.state.spawning_calls.remove(&result.tool_call) {
                self.read_started_agents(record.tool_use_result, result);
            }
        }
        if record.tool_ends_turn == Some(true) {
            self.finished_at = results.last().map(|result| result.ended_at).or(self.finished_at);
        }
        self.batch.tool_results.extend(results);
        Ok(())
    }

    fn read_started_agents(&mut self, details: Option<&RawValue>, answer: &ToolResult) {
        let tool_call = answer.tool_call.as_str();
        let Object(started): Object<Started<'_>> = details
            .and_then(|details| serde_json::from_str(details.get()).ok())
            .unwrap_or_default();
        let names_any = started.agent_id.is_some() || started.run_id.is_some();
        if names_any && started.status.as_deref() != Some("completed") {
            self.launches.push(Launch {
                tool_call: tool_call.to_owned(),
                at: answer.ended_at,
            });
        }
        if let Some(agent) = started.agent_id {
            self.batch.threads.push(Thread {
                key: ThreadKey {
                    session: self.thread.session.clone(),
                    thread: ThreadId::Subagent(agent.into_owned()),
                },
                subagent_type: None,
                model: None,
                effort: None,
                depth: None,
                parent: Some(self.thread.thread.clone()),
                spawning_tool_call: Some(tool_call.to_owned()),
            });
        }
        if let Some(run) = started.run_id {
            self.workflow_runs.push(WorkflowRun {
                run: run.into_owned(),
                tool_call: tool_call.to_owned(),
            });
        }
    }

    /// One without a time of its own is refused, because an exact start can't be guessed.
    fn read_tool_start(&mut self, record: &Record<'_>) -> Result<(), RecordError> {
        self.batch.tool_starts.push(ToolStart {
            tool_call: required(record.tool_use_id.as_deref())?,
            started_at: record.timestamp.ok_or(RecordError::UnknownTime)?,
        });
        Ok(())
    }

    fn read_turn_span(&mut self, record: &Record<'_>) -> Result<(), RecordError> {
        let duration = record.duration_ms.ok_or(RecordError::MissingValue)?;
        let duration_ms: u64 = serde_json::from_str(duration.get())?;
        if duration_ms > MAX_COUNT {
            return Err(RecordError::UnexpectedValue);
        }
        let id = required(record.uuid.as_deref())?;
        let ended_at = self.time()?;
        if let Some(turn) = self.state.turn.as_ref().filter(|turn| turn.has_reply) {
            self.batch.turn_spans.push(TurnSpan {
                thread: self.thread.clone(),
                turn: turn.id.clone(),
                id,
                ended_at,
                duration_ms,
            });
        }
        Ok(())
    }

    fn read_compaction(&mut self, record: &Record<'_>) -> Result<(), RecordError> {
        let Object(metadata): Object<CompactMetadata<'_>> = record
            .compact_metadata
            .map(|metadata| serde_json::from_str(metadata.get()))
            .transpose()?
            .unwrap_or_default();
        self.batch.compactions.push(Compaction {
            thread: self.thread.clone(),
            id: required(record.uuid.as_deref())?,
            occurred_at: self.time()?,
            triggered_by: metadata.trigger.map(Cow::into_owned),
            tokens_before: metadata.pre_tokens,
            tokens_after: metadata.post_tokens,
            duration_ms: metadata.duration_ms,
        });
        Ok(())
    }

    fn read_recorded_total(&mut self, position: u64, record: &Record<'_>) -> Result<(), RecordError> {
        self.batch.recorded_totals.push(RecordedTotal {
            session: self.thread.session.clone(),
            position,
            latest_message_at: self.state.latest_message_at,
            starts_at: self.possible(usage::parse(record.start_time)?),
            usage: usage::recorded(record)?,
        });
        Ok(())
    }
}

fn message<'a>(record: &Record<'a>) -> Result<record::Message<'a>, RecordError> {
    let message = record.message.map(|message| serde_json::from_str(message.get()));
    let Object(message) = message.transpose()?.unwrap_or_default();
    Ok(message)
}

fn tool_calls(reply: &record::Message<'_>, position: u64, called_at: Timestamp) -> Result<Vec<ToolCall>, RecordError> {
    reply
        .blocks("tool_use")
        .map(|block| {
            let name = block.name.as_deref().ok_or(RecordError::MissingValue)?;
            let (tool, descriptor) = tool::describe(name, block.input);
            Ok(ToolCall {
                id: required(block.id.as_deref())?,
                position,
                called_at,
                tool,
                descriptor,
                input_bytes: block.input.map(json_length),
            })
        })
        .collect()
}

pub(super) fn location_of(directory: Option<&str>, branch: Option<&str>) -> Option<Location> {
    Some(Location {
        host: None,
        directory: directory?.to_owned(),
        branch: branch.map(str::to_owned),
        worktree: None,
        guessed_worktree: None,
    })
}

/// Text counts once unescaped, and an image as it is encoded. Anything else counts as it is written.
fn result_length(content: &RawValue) -> u64 {
    if let Some(length) = text_length(content) {
        return length;
    }
    match serde_json::from_str::<Vec<&RawValue>>(content.get()) {
        Ok(blocks) => blocks.into_iter().map(result_block_length).sum(),
        Err(_) => json_length(content),
    }
}

fn result_block_length(block: &RawValue) -> u64 {
    let Object(known): Object<ResultBlock<'_>> = serde_json::from_str(block.get()).unwrap_or_default();
    let encoded = known.source.and_then(|Object(source)| source.data);
    known
        .text
        .or(encoded)
        .and_then(text_length)
        .unwrap_or_else(|| json_length(block))
}

fn json_length(value: &RawValue) -> u64 {
    value.get().len() as u64
}

pub(super) fn required(value: Option<&str>) -> Result<String, RecordError> {
    value.map(str::to_owned).ok_or(RecordError::MissingValue)
}

fn keep_first(known: &mut Option<String>, value: Option<&str>) {
    if known.is_none() {
        *known = value.map(str::to_owned);
    }
}

fn keep_last(known: &mut Option<String>, value: Option<&str>) {
    if let Some(value) = value
        && known.as_deref() != Some(value)
    {
        *known = Some(value.to_owned());
    }
}
