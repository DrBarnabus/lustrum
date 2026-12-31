//! The made-up sessions of the list. There are fifteen.

use std::cmp::Ordering;

use jiff::{Timestamp, civil::DateTime, tz::TimeZone};
use lustrum_model::{
    Cost, Direction, Period, Project, SessionColumn, SessionKey, SessionPage, SessionRow, SessionsRequest, Tokens,
    Usage,
};

/// Title, project, branches, day of December 2026, time, seconds at work, cents, thousands of tokens, permille of cache
/// hits, calls, failures and subagents.
type Made = (
    &'static str,
    &'static str,
    &'static str,
    i8,
    (i8, i8),
    u64,
    u64,
    u64,
    u64,
    u64,
    u64,
    u64,
);

#[rustfmt::skip]
const SESSIONS: [Made; 15] = [
    ("Move the tide tables to the new importer", "tidewater", "feat/tide-importer", 22, (14, 2), 3085, 1072, 28_700, 964, 395, 9, 5),
    ("Split the pairing service from the gateway", "lantern-api", "refactor/pairing-service, main", 8, (13, 21), 3480, 742, 13_900, 961, 118, 7, 3),
    ("Find why the nightly import doubles rows", "tidewater", "fix/double-rows", 15, (14, 6), 3006, 618, 11_200, 958, 94, 11, 2),
    ("Add paging to the readings endpoint", "lantern-api", "feat/readings-paging", 1, (13, 48), 3222, 583, 10_700, 969, 102, 3, 1),
    ("Rebuild the search index in the background", "harbour-docs", "feat/background-index", 22, (13, 37), 2874, 527, 9_500, 952, 81, 5, 2),
    ("Draw the harbour map from vector tiles", "tidewater", "feat/vector-tiles", 29, (14, 11), 2745, 496, 8_900, 964, 77, 2, 1),
    ("Replace the date parser", "tidewater", "chore/date-parser", 8, (14, 3), 2511, 431, 7_700, 955, 69, 6, 0),
    ("Retry failed webhooks with a delay", "lantern-api", "feat/webhook-retry", 15, (13, 55), 2358, 388, 7_100, 960, 64, 4, 1),
    ("Check every link in the handbook", "harbour-docs", "main", 1, (14, 20), 1944, 342, 6_400, 947, 58, 1, 4),
    ("Speed up the station query", "tidewater", "perf/station-query", 29, (13, 30), 1806, 297, 5_400, 959, 43, 2, 0),
    ("Write the release notes for 2.4", "harbour-docs", "docs/2.4-notes", 15, (14, 31), 1407, 214, 3_900, 941, 31, 0, 0),
    ("Tidy up the token refresh", "lantern-api", "fix/token-refresh", 22, (14, 25), 1236, 186, 3_400, 953, 28, 1, 0),
    ("", "tidewater", "main", 8, (14, 44), 522, 71, 1_200, 918, 12, 0, 0),
    ("Rename the config keys", "lantern-api", "chore/config-keys", 29, (14, 52), 378, 54, 980, 926, 9, 0, 0),
    ("Explain the lock file conflict", "harbour-docs", "", 1, (14, 9), 216, 29, 510, 884, 4, 0, 0),
];

pub fn page(request: &SessionsRequest, count: usize, is_wide: bool) -> SessionPage {
    let mut made: Vec<_> = SESSIONS
        .iter()
        .enumerate()
        .map(|(number, made)| row(number, made))
        .map(|row| if is_wide { widened(row) } else { row })
        .collect();
    made.sort_by(|one, other| {
        let order = compare(request.sort_by, one, other);
        let order = match request.direction {
            Direction::Ascending => order,
            Direction::Descending => order.reverse(),
        };
        // As the service does, whatever the direction.
        let is_unknown = |row: &SessionRow| match request.sort_by {
            SessionColumn::Title => row.title.is_none(),
            SessionColumn::Branches => row.branches.is_empty(),
            _ => false,
        };
        is_unknown(one).cmp(&is_unknown(other)).then(order)
    });
    // With more sessions than were made up, each stands for a run of them, so that the order holds throughout.
    let rows = (request.offset as usize..count)
        .take(request.limit as usize)
        .filter_map(|place| {
            let mut row = made.get(place * made.len() / count)?.clone();
            row.session.id = format!("made-up-{place}");
            Some(row)
        })
        .collect();
    let day = |day| jiff::civil::date(2026, 12, day);
    SessionPage {
        period: Some(Period {
            first: day(1),
            last: day(29),
        }),
        total: count as u64,
        totals: None,
        rows,
    }
}

fn row(number: usize, made: &Made) -> SessionRow {
    let &(
        title,
        project,
        branches,
        day,
        (hour, minute),
        seconds,
        cents,
        thousands,
        permille,
        calls,
        failures,
        subagents,
    ) = made;
    let started: DateTime = jiff::civil::date(2026, 12, day).at(hour, minute, 0, 0);
    let started = TimeZone::UTC.to_timestamp(started).ok();
    let tokens = thousands * 1000;
    let cached = tokens * permille / 1000;
    SessionRow {
        session: SessionKey {
            agent_type: "claude-code".to_owned(),
            id: format!("made-up-{number}"),
        },
        title: (!title.is_empty()).then(|| title.to_owned()),
        project: Some(Project {
            root_path: format!("/home/you/{project}"),
            host: None,
            display_name: project.to_owned(),
        }),
        started_at: started.map(Timestamp::as_millisecond),
        branches: branches
            .split(", ")
            .filter(|branch| !branch.is_empty())
            .map(str::to_owned)
            .collect(),
        active_ms: seconds * 1000,
        usage: Usage {
            cost: Cost {
                nanodollars: Some(cents * 10_000_000),
                unpriced_tokens: 0,
            },
            tokens: Tokens {
                input: 0,
                output: 0,
                thinking: None,
                cache_read: cached,
                cache_write_5m: tokens - cached,
                cache_write_1h: 0,
            },
        },
        tool_calls: calls,
        failed_tool_calls: failures,
        subagents,
    }
}

fn compare(column: SessionColumn, one: &SessionRow, other: &SessionRow) -> Ordering {
    let project = |row: &SessionRow| row.project.as_ref().map(|project| project.display_name.clone());
    let rate = |row: &SessionRow| row.usage.tokens.cache_hit_rate().unwrap_or_default();
    match column {
        SessionColumn::Title => one.title.cmp(&other.title),
        SessionColumn::Project => project(one).cmp(&project(other)),
        SessionColumn::Branches => one.branches.cmp(&other.branches),
        SessionColumn::StartedAt => one.started_at.cmp(&other.started_at),
        SessionColumn::ActiveMs => one.active_ms.cmp(&other.active_ms),
        SessionColumn::Cost => one.usage.cost.nanodollars.cmp(&other.usage.cost.nanodollars),
        SessionColumn::Tokens => one.usage.tokens.total().cmp(&other.usage.tokens.total()),
        SessionColumn::CacheHitRate => rate(one).total_cmp(&rate(other)),
        SessionColumn::ToolCalls => one.tool_calls.cmp(&other.tool_calls),
        SessionColumn::FailedToolCalls => one.failed_tool_calls.cmp(&other.failed_tool_calls),
        SessionColumn::Subagents => one.subagents.cmp(&other.subagents),
    }
}

/// With numbers as long as they can be expected to get.
fn widened(mut row: SessionRow) -> SessionRow {
    row.active_ms = 999 * 3_600_000 + 59 * 60_000;
    row.usage.cost = Cost {
        nanodollars: Some(12_345_000_000_000),
        unpriced_tokens: 1234,
    };
    row.usage.tokens.cache_read *= 100_000;
    row.tool_calls = 12_345;
    row.failed_tool_calls = 1_234;
    row.subagents = 1_234;
    row
}
