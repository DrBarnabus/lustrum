//! Made-up batches.

use std::collections::BTreeMap;

use lustrum_model::{
    Batch, ClientRequest, Compaction, Location, Message, ModelCall, ModelCallKind, Outcome, Positions, Price, Project,
    RecordedTotal, RecordedUsage, RequestPurpose, Session, StartedBy, Thread, ThreadId, ThreadKey, TokenRates, Tokens,
    Tool, ToolCall, ToolKind, ToolResult, ToolStart, Turn, TurnSpan,
};

pub const AGENT: &str = "agent-a";
pub const SOURCES: [&str; 2] = ["home", "work"];

pub fn main_thread(session: &str) -> ThreadKey {
    ThreadKey {
        session: session.to_owned(),
        thread: ThreadId::Main,
    }
}

pub fn batch(item: &str) -> Batch {
    Batch {
        source: SOURCES[0].to_owned(),
        item: item.to_owned(),
        parser_version: 1,
        checkpoint: vec![1],
        ..Batch::default()
    }
}

pub fn model_call(input: u64) -> ModelCall {
    ModelCall {
        kind: ModelCallKind::Message,
        model: Some("model-a".to_owned()),
        speed: None,
        inference_region: None,
        web_searches: 0,
        tokens: Tokens {
            input,
            output: 20,
            thinking: Some(5),
            cache_read: 1_000,
            cache_write_5m: 30,
            cache_write_1h: 40,
        },
    }
}

pub fn tool_call(id: &str, position: u64) -> ToolCall {
    ToolCall {
        id: id.to_owned(),
        position,
        called_at: 100,
        tool: Tool {
            name: "Shell".to_owned(),
            kind: ToolKind::Shell,
            mcp_server: None,
        },
        descriptor: Some("cargo build".to_owned()),
        input_bytes: Some(40),
    }
}

pub fn message(id: &str, position: u64) -> Message {
    Message {
        id: id.to_owned(),
        thread: main_thread("session-1"),
        positions: Positions {
            first: position,
            last: position,
        },
        occurred_at: 100,
        ended_at: 200,
        turn: None,
        location: None,
        stop_reason: None,
        skill: None,
        effort: None,
        context_tokens: None,
        model_calls: Vec::new(),
        tool_calls: Vec::new(),
    }
}

pub fn client_request(id: &str, position: u64) -> ClientRequest {
    ClientRequest {
        id: id.to_owned(),
        thread: main_thread("session-1"),
        purpose: RequestPurpose::Compaction,
        position,
        started_at: 100,
        ended_at: 200,
        turn: None,
        location: None,
        effort: None,
        model_calls: Vec::new(),
    }
}

pub fn price(model: &str) -> Price {
    Price {
        model: model.to_owned(),
        starts_at: 0,
        rates: TokenRates {
            input: 3_000_000_000,
            output: 15_000_000_000,
            cache_read: Some(300_000_000),
            cache_write_5m: Some(3_750_000_000),
            cache_write_1h: Some(6_000_000_000),
        },
        long_context: None,
        web_search_nanodollars: None,
        speed_multipliers: BTreeMap::new(),
        inference_region_multipliers: BTreeMap::new(),
    }
}

/// At least one row for every table of the copy.
pub fn busy_batch() -> Batch {
    let subagent = ThreadKey {
        session: "session-1".to_owned(),
        thread: ThreadId::Subagent("agent-1".to_owned()),
    };
    Batch {
        sessions: vec![Session {
            id: "session-1".to_owned(),
            holds_main_thread: true,
            last_position: 0,
            first_event_at: Some(50),
            last_event_at: Some(900),
            project: Some(Project {
                root_path: "/home/sam/shop".to_owned(),
                host: None,
                display_name: "shop".to_owned(),
            }),
            guessed_project: None,
            start_directory: Some("/home/sam/shop".to_owned()),
            entrypoint: Some("cli".to_owned()),
            title: Some("Fix the till".to_owned()),
            client_version: Some("1.0".to_owned()),
        }],
        threads: vec![Thread {
            key: subagent.clone(),
            subagent_type: Some("reviewer".to_owned()),
            model: Some("model-b".to_owned()),
            effort: None,
            depth: Some(1),
            parent: Some(ThreadId::Main),
            spawning_tool_call: Some("call-1".to_owned()),
        }],
        turns: vec![Turn {
            thread: main_thread("session-1"),
            id: "turn-1".to_owned(),
            started_at: Some(60),
            started_by: Some(StartedBy::Person),
        }],
        turn_spans: vec![TurnSpan {
            thread: main_thread("session-1"),
            turn: "turn-1".to_owned(),
            id: "span-1".to_owned(),
            ended_at: 900,
            duration_ms: 840,
        }],
        messages: vec![
            Message {
                turn: Some("turn-1".to_owned()),
                location: Some(Location {
                    host: None,
                    directory: "/home/sam/shop".to_owned(),
                    branch: Some("main".to_owned()),
                    worktree: Some("till".to_owned()),
                    guessed_worktree: None,
                }),
                skill: Some("review".to_owned()),
                model_calls: vec![model_call(10), model_call(20)],
                tool_calls: vec![tool_call("call-1", 0), tool_call("call-2", 0)],
                ..message("message-1", 0)
            },
            Message {
                thread: subagent,
                model_calls: vec![model_call(30)],
                ..message("message-2", 1)
            },
        ],
        client_requests: vec![ClientRequest {
            turn: Some("turn-1".to_owned()),
            model_calls: vec![model_call(40)],
            ..client_request("request-1", 1)
        }],
        tool_starts: vec![ToolStart {
            tool_call: "call-1".to_owned(),
            started_at: 150,
        }],
        tool_results: vec![ToolResult {
            tool_call: "call-1".to_owned(),
            ended_at: 400,
            outcome: Outcome::Succeeded,
            result_bytes: Some(900),
        }],
        compactions: vec![Compaction {
            thread: main_thread("session-1"),
            id: "compaction-1".to_owned(),
            occurred_at: 800,
            triggered_by: Some("auto".to_owned()),
            tokens_before: Some(150_000),
            tokens_after: Some(20_000),
            duration_ms: Some(30),
        }],
        recorded_totals: vec![RecordedTotal {
            session: "session-1".to_owned(),
            position: 2,
            latest_message_at: Some(200),
            starts_at: Some(100),
            usage: vec![RecordedUsage {
                model: Some("model-a".to_owned()),
                web_searches: 0,
                input_tokens: 60,
                output_tokens: 60,
                thinking_tokens: None,
                cache_read_tokens: 3_000,
                cache_write_tokens: 210,
                cache_write_5m_tokens: None,
                cache_write_1h_tokens: None,
                cost_nanodollars: Some(1_000),
            }],
        }],
        ..batch("item-1")
    }
}
