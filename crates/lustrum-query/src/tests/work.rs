//! Short ways to describe made-up work, at times that are easy to add up by hand.

use lustrum_model::{
    Batch, BreakdownRow, CallList, Cost, DateRange, DescriptorChoice, DescriptorOrder, Dimension, Direction,
    Efficiency, EfficiencyRequest, Filter, Group, Hour, Location, Message, ModelCall, Outcome, Overview,
    OverviewRequest, Price, PriceOrigin, Project, Report, ReportRequest, Session, SessionColumn, SessionPage,
    SessionsRequest, StackBy, Thread, ThreadId, ThreadKey, Timestamp, TokenRates, Tokens, Tool, ToolCall, ToolDetail,
    ToolKind, ToolReport, ToolRequest, ToolResult, ToolStart, Turn, TurnSpan, UsageReport,
};

use super::{
    Fixture,
    facts::{SOURCES, batch, main_thread, message, model_call, price},
};
use crate::{QueryError, Replica};

pub const LONDON: &str = "Europe/London";
pub const MINUTE: i64 = 60_000;

pub fn at(moment: &str) -> Timestamp {
    moment.parse::<jiff::Timestamp>().unwrap().as_millisecond()
}

pub fn date(date: &str) -> jiff::civil::Date {
    date.parse().unwrap()
}

pub fn hour(hour: u8) -> Hour {
    Hour::try_from(hour).unwrap()
}

pub fn dates(first: &str, last: &str) -> DateRange {
    DateRange {
        first: Some(date(first)),
        last: Some(date(last)),
    }
}

/// In nano-dollars, one token of `model-a` costs 1 as input, 10 as output, 0.1 if read from the cache, 2 if written to
/// it for 5 minutes and 3 for an hour. `model-b` costs twice as much, and `model-c` has no price.
pub fn prices() -> [Price; 2] {
    [("model-a", 1), ("model-b", 2)].map(|(model, times)| Price {
        rates: TokenRates {
            input: times * 1_000_000,
            output: times * 10_000_000,
            cache_read: Some(times * 100_000),
            cache_write_5m: Some(times * 2_000_000),
            cache_write_1h: Some(times * 3_000_000),
        },
        ..price(model)
    })
}

pub fn fixture(batches: impl IntoIterator<Item = Batch>) -> Fixture {
    let mut fixture = Fixture::new();
    fixture.store.replace_prices(PriceOrigin::Bundled, &prices()).unwrap();
    for batch in batches {
        fixture.store.apply(&batch).unwrap();
    }
    fixture
}

pub fn copy_of(batches: impl IntoIterator<Item = Batch>) -> (Fixture, Replica) {
    let fixture = fixture(batches);
    let (replica, _) = fixture.rebuild();
    replica.connection.execute_batch("SET threads = 1").unwrap();
    (fixture, replica)
}

pub fn from_second_source(item: &str) -> Batch {
    Batch {
        source: SOURCES[1].to_owned(),
        ..batch(item)
    }
}

pub fn project(name: &str) -> Project {
    Project {
        root_path: format!("/home/sam/{name}"),
        host: None,
        display_name: name.to_owned(),
    }
}

pub fn session(id: &str, project_name: Option<&str>) -> Session {
    Session {
        id: id.to_owned(),
        holds_main_thread: true,
        last_position: 0,
        first_event_at: None,
        last_event_at: None,
        project: project_name.map(project),
        guessed_project: None,
        start_directory: None,
        entrypoint: None,
        title: None,
        client_version: None,
    }
}

pub fn agent(session: &str, id: &str) -> ThreadKey {
    ThreadKey {
        session: session.to_owned(),
        thread: ThreadId::Subagent(id.to_owned()),
    }
}

pub fn subagent(key: ThreadKey, subagent_type: Option<&str>) -> Thread {
    Thread {
        key,
        subagent_type: subagent_type.map(str::to_owned),
        model: None,
        effort: None,
        depth: None,
        parent: None,
        spawning_tool_call: None,
    }
}

pub fn turn(session: &str, id: &str, started_at: &str) -> Turn {
    Turn {
        thread: main_thread(session),
        id: id.to_owned(),
        started_at: Some(at(started_at)),
        started_by: None,
    }
}

pub fn span(session: &str, turn: &str, ended_at: &str, minutes: u64) -> TurnSpan {
    TurnSpan {
        thread: main_thread(session),
        turn: turn.to_owned(),
        id: format!("{turn}-{ended_at}"),
        ended_at: at(ended_at),
        duration_ms: minutes * 60_000,
    }
}

pub fn call(model: &str, input: u64, output: u64) -> ModelCall {
    ModelCall {
        model: Some(model.to_owned()),
        tokens: Tokens {
            input,
            output,
            ..Tokens::default()
        },
        ..model_call(0)
    }
}

/// Without a turn or a location.
pub fn said(id: &str, thread: ThreadKey, from: &str, to: &str, model_calls: Vec<ModelCall>) -> Message {
    Message {
        thread,
        occurred_at: at(from),
        ended_at: at(to),
        model_calls,
        ..message(id, 0)
    }
}

pub fn on_branch(branch: &str, message: Message) -> Message {
    Message {
        location: Some(location(Some(branch), None)),
        ..message
    }
}

pub fn location(branch: Option<&str>, worktree: Option<&str>) -> Location {
    Location {
        host: None,
        directory: worktree.unwrap_or("/home/sam/shop").to_owned(),
        branch: branch.map(str::to_owned),
        worktree: worktree.map(str::to_owned),
        guessed_worktree: None,
    }
}

pub fn in_turn(turn: &str, message: Message) -> Message {
    Message {
        turn: Some(turn.to_owned()),
        ..message
    }
}

pub fn tool_call(id: &str, tool: &str, called_at: &str) -> ToolCall {
    ToolCall {
        id: id.to_owned(),
        position: 0,
        called_at: at(called_at),
        tool: Tool {
            name: tool.to_owned(),
            kind: ToolKind::Shell,
            mcp_server: None,
        },
        descriptor: None,
        input_bytes: None,
    }
}

pub fn exact_start(id: &str, started_at: &str) -> ToolStart {
    ToolStart {
        tool_call: id.to_owned(),
        started_at: at(started_at),
    }
}

pub fn result(id: &str, ended_at: &str, outcome: Outcome, result_bytes: Option<u64>) -> ToolResult {
    ToolResult {
        tool_call: id.to_owned(),
        ended_at: at(ended_at),
        outcome,
        result_bytes,
    }
}

pub fn priced(nanodollars: u64) -> Cost {
    Cost {
        nanodollars: Some(nanodollars),
        unpriced_tokens: 0,
    }
}

pub fn unpriced(unpriced_tokens: u64) -> Cost {
    Cost {
        nanodollars: None,
        unpriced_tokens,
    }
}

/// Long after everything here has happened.
pub fn much_later() -> Timestamp {
    at("2040-01-01T00:00Z")
}

pub fn try_overview(replica: &Replica, filter: Filter, now: Timestamp) -> Result<Overview, QueryError> {
    let stack_by = StackBy::Model;
    replica.overview(&OverviewRequest { filter, stack_by, now })
}

pub fn overview_at(replica: &Replica, filter: Filter, now: Timestamp) -> Overview {
    try_overview(replica, filter, now).unwrap()
}

pub fn overview(replica: &Replica, filter: Filter) -> Overview {
    overview_at(replica, filter, much_later())
}

pub fn report(replica: &Replica, filter: Filter, by: Dimension) -> UsageReport {
    match replica.report(&ReportRequest { filter, by }).unwrap() {
        Report::Usage(report) => report,
        Report::Tools(_) => panic!("{by:?}"),
    }
}

pub fn tool_report(replica: &Replica, filter: Filter) -> ToolReport {
    let by = Dimension::Tool;
    match replica.report(&ReportRequest { filter, by }).unwrap() {
        Report::Tools(report) => report,
        Report::Usage(_) => panic!("no tools"),
    }
}

pub fn session_page(
    replica: &Replica,
    filter: Filter,
    (sort_by, direction): (SessionColumn, Direction),
    offset: u32,
    limit: u32,
) -> SessionPage {
    let request = SessionsRequest {
        filter,
        sort_by,
        direction,
        offset,
        limit,
        with_totals: false,
    };
    replica.sessions(&request).unwrap()
}

/// All of them on one page, the latest to begin first.
pub fn sessions(replica: &Replica, filter: Filter) -> SessionPage {
    let latest_first = (SessionColumn::StartedAt, Direction::Descending);
    session_page(replica, filter, latest_first, 0, u32::MAX)
}

pub fn tool_request(filter: Filter, name: &str) -> ToolRequest {
    ToolRequest {
        filter,
        name: name.to_owned(),
        descriptor: DescriptorChoice::Any,
        descriptors_by: DescriptorOrder::Calls,
        calls: CallList::Slowest,
    }
}

pub fn tool(replica: &Replica, filter: Filter, name: &str) -> ToolDetail {
    replica.tool(&tool_request(filter, name)).unwrap()
}

pub fn efficiency(fixture: &Fixture, replica: &Replica, filter: Filter) -> Efficiency {
    let mut reader = fixture.reader();
    let request = EfficiencyRequest { filter };
    replica.efficiency(&request, reader.snapshot().unwrap()).unwrap()
}

pub fn costs_and_sessions(rows: &[BreakdownRow]) -> Vec<(Group, Cost, u64)> {
    rows.iter()
        .map(|row| (row.group.clone(), row.usage.cost, row.sessions))
        .collect()
}
