//! Made-up sessions for the pages that need more than the history of the Overview can hold, record by record.

use lustrum_model::{
    Batch, Compaction, Location, Message, ModelCall, ModelCallKind, Outcome, Positions, Price, Session, Thread,
    ThreadId, ThreadKey, Timestamp, TokenRates, Tokens, Tool, ToolCall, ToolKind, ToolResult, ToolStart, Turn,
};

use crate::history::{project, source};

pub const PRICED: &str = "model-2";
pub const UNPRICED: &str = "model-new";

#[derive(Debug, Clone)]
pub struct Made {
    pub session: &'static str,
    pub messages: Vec<Msg>,
    pub compactions: Vec<Shrunk>,
}

#[derive(Debug, Clone)]
pub struct Msg {
    pub at: Timestamp,
    pub subagent: Option<&'static str>,
    pub model: &'static str,
    pub input: u64,
    pub cache_read: u64,
    pub call: Option<Call>,
}

/// Starts ten seconds after its message.
#[derive(Debug, Clone)]
pub struct Call {
    pub tool: &'static str,
    pub kind: ToolKind,
    pub server: Option<&'static str>,
    pub descriptor: Option<&'static str>,
    /// `None` while it hasn't finished.
    pub ended: Option<Ended>,
    pub exact: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Ended {
    pub seconds: u64,
    pub outcome: Outcome,
    pub bytes: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct Shrunk {
    pub at: Timestamp,
    pub subagent: Option<&'static str>,
    pub before: u64,
}

pub const SECOND: i64 = 1000;

pub fn at(time: &str) -> Timestamp {
    time.parse::<jiff::Timestamp>().unwrap().as_millisecond()
}

pub fn said(time: &str) -> Msg {
    Msg {
        at: at(time),
        subagent: None,
        model: PRICED,
        input: 100,
        cache_read: 900,
        call: None,
    }
}

impl Msg {
    pub fn tokens(mut self, input: u64, cache_read: u64) -> Self {
        (self.input, self.cache_read) = (input, cache_read);
        self
    }

    pub fn by(mut self, subagent: &'static str) -> Self {
        self.subagent = Some(subagent);
        self
    }

    pub fn model(mut self, model: &'static str) -> Self {
        self.model = model;
        self
    }

    pub fn calling(mut self, call: Call) -> Self {
        self.call = Some(call);
        self
    }
}

pub fn call(tool: &'static str, kind: ToolKind, descriptor: &'static str, seconds: u64, bytes: u64) -> Call {
    Call {
        tool,
        kind,
        server: None,
        descriptor: Some(descriptor),
        ended: Some(Ended {
            seconds,
            outcome: Outcome::Succeeded,
            bytes: Some(bytes),
        }),
        exact: false,
    }
}

impl Call {
    pub fn outcome(mut self, outcome: Outcome) -> Self {
        if let Some(ended) = &mut self.ended {
            ended.outcome = outcome;
        }
        self
    }

    /// A denied call never ran, so it has no result to speak of.
    pub fn denied(mut self) -> Self {
        if let Some(ended) = &mut self.ended {
            ended.outcome = Outcome::Denied;
            ended.bytes = None;
        }
        self
    }

    pub fn exact(mut self) -> Self {
        self.exact = true;
        self
    }
}

impl Made {
    pub fn new(session: &'static str, messages: Vec<Msg>) -> Self {
        Self {
            session,
            messages,
            compactions: Vec::new(),
        }
    }

    /// When the first message began, and when the last of anything ended.
    pub fn span(&self) -> [Timestamp; 2] {
        let start = self.messages.iter().map(|msg| msg.at).min().unwrap();
        let ends = self.messages.iter().map(|msg| {
            let call = msg.call.as_ref().and_then(|call| call.ended);
            call.map_or(msg.at + 10 * SECOND, |ended| {
                msg.at + (10 + ended.seconds as i64) * SECOND
            })
        });
        [start, ends.max().unwrap()]
    }

    fn thread(&self, subagent: Option<&str>) -> ThreadKey {
        ThreadKey {
            session: self.session.to_owned(),
            thread: thread_id(subagent),
        }
    }

    fn batch(&self) -> Batch {
        let turn = format!("{}-turn", self.session);
        let calls = || {
            self.messages.iter().zip(0..).filter_map(|(msg, position)| {
                let call = msg.call.as_ref()?;
                Some((msg.at + 10 * SECOND, call, call_id(self.session, position)))
            })
        };
        let subagents = self.messages.iter().filter_map(|msg| msg.subagent);
        let mut subagents: Vec<_> = subagents.collect();
        subagents.sort_unstable();
        subagents.dedup();
        let [start, end] = self.span();
        Batch {
            source: source().name,
            item: self.session.to_owned(),
            parser_version: 1,
            checkpoint: vec![1],
            sessions: vec![Session {
                id: self.session.to_owned(),
                holds_main_thread: true,
                last_position: self.messages.len() as u64,
                first_event_at: Some(start),
                last_event_at: Some(end),
                project: Some(project("orchard")),
                guessed_project: None,
                start_directory: None,
                entrypoint: Some("cli".to_owned()),
                title: Some(self.session.to_owned()),
                client_version: Some("2.1.354".to_owned()),
            }],
            threads: subagents
                .into_iter()
                .map(|kind| Thread {
                    key: self.thread(Some(kind)),
                    subagent_type: Some(kind.to_owned()),
                    model: None,
                    effort: None,
                    depth: Some(1),
                    parent: Some(ThreadId::Main),
                    spawning_tool_call: None,
                })
                .collect(),
            turns: vec![Turn {
                thread: self.thread(None),
                id: turn.clone(),
                started_at: Some(start),
                started_by: None,
            }],
            messages: self
                .messages
                .iter()
                .zip(0..)
                .map(|(msg, position)| self.message(msg, position, &turn))
                .collect(),
            tool_starts: calls()
                .filter(|(_, call, _)| call.exact)
                .map(|(started_at, _, tool_call)| ToolStart { tool_call, started_at })
                .collect(),
            tool_results: calls()
                .filter_map(|(started_at, call, tool_call)| {
                    let ended = call.ended?;
                    Some(ToolResult {
                        tool_call,
                        ended_at: started_at + ended.seconds as i64 * SECOND,
                        outcome: ended.outcome,
                        result_bytes: ended.bytes,
                    })
                })
                .collect(),
            compactions: self
                .compactions
                .iter()
                .map(|shrunk| Compaction {
                    thread: self.thread(shrunk.subagent),
                    id: format!("compaction-{}", shrunk.at),
                    occurred_at: shrunk.at,
                    triggered_by: Some("auto".to_owned()),
                    tokens_before: Some(shrunk.before),
                    tokens_after: Some(20_000),
                    duration_ms: None,
                })
                .collect(),
            ..Batch::default()
        }
    }

    fn message(&self, msg: &Msg, position: u64, turn: &str) -> Message {
        let tool_call = msg.call.as_ref().map(|call| ToolCall {
            id: call_id(self.session, position),
            position,
            called_at: msg.at + 10 * SECOND,
            tool: Tool {
                name: call.tool.to_owned(),
                kind: call.kind,
                mcp_server: call.server.map(str::to_owned),
            },
            descriptor: call.descriptor.map(str::to_owned),
            input_bytes: Some(80),
        });
        Message {
            id: format!("{}-{position}", self.session),
            thread: self.thread(msg.subagent),
            positions: Positions {
                first: position,
                last: position,
            },
            occurred_at: msg.at,
            ended_at: msg.at + 10 * SECOND,
            turn: msg.subagent.is_none().then(|| turn.to_owned()),
            location: Some(Location {
                host: None,
                directory: project("orchard").root_path,
                branch: Some("main".to_owned()),
                worktree: None,
                guessed_worktree: None,
            }),
            stop_reason: None,
            skill: None,
            effort: None,
            context_tokens: Some(msg.input + msg.cache_read),
            model_calls: vec![ModelCall {
                kind: ModelCallKind::Message,
                model: Some(msg.model.to_owned()),
                speed: None,
                inference_region: None,
                web_searches: 0,
                tokens: Tokens {
                    input: msg.input,
                    cache_read: msg.cache_read,
                    ..Tokens::default()
                },
            }],
            tool_calls: tool_call.into_iter().collect(),
        }
    }
}

fn thread_id(subagent: Option<&str>) -> ThreadId {
    subagent.map_or(ThreadId::Main, |kind| ThreadId::Subagent(format!("agent-{kind}")))
}

fn call_id(session: &str, position: u64) -> String {
    format!("{session}-call-{position}")
}

pub fn batches(made: &[Made]) -> Vec<Batch> {
    made.iter().map(Made::batch).collect()
}

/// A dollar for a million tokens of input, and a tenth of that for one that was read from the cache.
pub fn prices() -> Vec<Price> {
    vec![Price {
        model: PRICED.to_owned(),
        starts_at: 0,
        rates: TokenRates {
            input: 1_000_000_000,
            output: 0,
            cache_read: Some(100_000_000),
            cache_write_5m: None,
            cache_write_1h: None,
        },
        long_context: None,
        web_search_nanodollars: None,
        speed_multipliers: Default::default(),
        inference_region_multipliers: Default::default(),
    }]
}
