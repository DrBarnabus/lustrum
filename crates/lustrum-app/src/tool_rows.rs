//! What a table of tools says of each.

use gpui_kit::{SharedString, px};
use lustrum_format::{duration, exact_count, exact_duration, exact_size, one_line, size};
use lustrum_model::{Tool, ToolRow, ToolTime};

use crate::ui::{Column, Row, Tone};

const MAY_INCLUDE_WAITING: &str = "May include waiting for permission or for earlier calls";

pub fn columns() -> [Column; 7] {
    [
        Column::text("Tool"),
        Column::number("Calls", px(53.)),
        Column::number("Failed", px(54.)),
        Column::number("p50", px(58.)),
        Column::number("p95", px(58.)),
        Column::number("Total time", px(77.)),
        Column::number("Results", px(62.)),
    ]
}

pub fn row(row: &ToolRow) -> Row {
    let totals = row.totals;
    let failed = if totals.failed > 0 { Tone::Failed } else { Tone::Quiet };
    let time = |of: fn(ToolTime) -> u64| totals.time.map_or_else(|| "-".to_owned(), |time| duration(of(time)));
    let is_waiting_counted = totals
        .time
        .is_some_and(|time| time.exactly_timed_calls < totals.succeeded + totals.failed);
    let mark = if is_waiting_counted { "*" } else { "" };
    let results = totals.results.map(|results| results.total_bytes);
    let cells = [
        (name(&row.tool), Tone::Plain),
        (exact_count(totals.calls), Tone::Plain),
        (exact_count(totals.failed), failed),
        (format!("{}{mark}", time(|time| time.p50_ms)), Tone::Plain),
        (format!("{}{mark}", time(|time| time.p95_ms)), Tone::Plain),
        (format!("{}{mark}", time(|time| time.total_ms)), Tone::Plain),
        (results.map_or_else(|| "-".to_owned(), size), Tone::Plain),
    ];
    let mut details = vec![
        ("Calls", exact_count(totals.calls)),
        ("Failed", exact_count(totals.failed)),
    ];
    if totals.denied > 0 {
        details.push(("Denied", exact_count(totals.denied)));
    }
    match totals.time {
        Some(time) => details.extend([
            ("p50", exact_duration(time.p50_ms)),
            ("p95", exact_duration(time.p95_ms)),
            ("Total time", exact_duration(time.total_ms)),
        ]),
        None => details.push(("Time", "No call ran and finished".to_owned())),
    }
    if let Some(bytes) = results {
        details.push(("Results", exact_size(bytes)));
    }
    if row.tool.mcp_server.is_some() {
        details.push(("Full name", one_line(&row.tool.name).into_owned()));
    }
    if is_waiting_counted {
        details.push(("*", MAY_INCLUDE_WAITING.to_owned()));
    }
    let mut element = Row::new(SharedString::from(format!("tool {}", row.tool.name)), cells).details(details);
    if totals.denied > 0 {
        element = element.spoken(format!("Denied: {}", exact_count(totals.denied)));
    }
    if is_waiting_counted {
        element = element.spoken(format!("* {MAY_INCLUDE_WAITING}"));
    }
    element
}

/// The tool before its server, because names are cut at their end.
fn name(tool: &Tool) -> String {
    let server = tool.mcp_server.as_deref();
    let within = server.and_then(|server| {
        let name = tool.name.strip_prefix("mcp__")?.strip_prefix(server)?;
        Some(format!("{} · {server}", name.strip_prefix("__")?))
    });
    one_line(&within.unwrap_or_else(|| tool.name.clone())).into_owned()
}
