//! Made-up sessions for the pages that need more than the history of the Overview can hold, record by record.

use lustrum_model::{
    Batch, Compaction, Message, Outcome, Price, Thread, ThreadId, ThreadKey, Timestamp, TokenRates, Tokens, Tool,
    ToolCall, ToolKind, ToolResult, ToolStart,
};

use crate::history::{batch_of, location, message_of, price, project};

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
    /// For five minutes.
    pub cache_write: u64,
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
        cache_write: 0,
        call: None,
    }
}

impl Msg {
    pub fn tokens(mut self, input: u64, cache_read: u64) -> Self {
        (self.input, self.cache_read) = (input, cache_read);
        self
    }

    pub fn writing(mut self, tokens: u64) -> Self {
        self.cache_write = tokens;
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

    /// A denied call never ran. The size that is stored is that of the refusal.
    pub fn denied(mut self) -> Self {
        if let Some(ended) = &mut self.ended {
            ended.outcome = Outcome::Denied;
            ended.bytes = Some(2_000);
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
        Batch {
            threads: subagents
                .into_iter()
                .map(|kind| Thread {
                    key: self.thread(Some(kind)),
                    subagent_type: Some(kind.to_owned()),
                    model: None,
                    effort: None,
                    depth: Some(1),
                    parent: Some(ThreadId::Main),
                    spawning_tool_call: calls()
                        .find(|(_, call, _)| call.kind == ToolKind::Subagent && call.descriptor == Some(kind))
                        .map(|(_, _, id)| id),
                })
                .collect(),
            messages: self
                .messages
                .iter()
                .zip(0..)
                .map(|(msg, position)| self.message(msg, position))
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
            ..batch_of(
                self.session,
                Some(project("orchard")),
                self.messages.len() as u64,
                self.span(),
            )
        }
    }

    fn message(&self, msg: &Msg, position: u64) -> Message {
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
        let tokens = Tokens {
            input: msg.input,
            cache_read: msg.cache_read,
            cache_write_5m: msg.cache_write,
            ..Tokens::default()
        };
        message_of(
            self.thread(msg.subagent),
            position,
            msg.at,
            location(project("orchard").root_path, Some("main".to_owned())),
            Some(msg.model.to_owned()),
            tokens,
            tool_call.into_iter().collect(),
        )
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
    let rates = TokenRates {
        input: 1_000_000_000,
        output: 0,
        cache_read: Some(100_000_000),
        cache_write_5m: Some(1_250_000_000),
        cache_write_1h: None,
    };
    vec![price(PRICED, rates)]
}
