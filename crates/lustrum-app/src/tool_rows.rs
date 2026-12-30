//! What a table of tools says of each.

use gpui_kit::{ElementId, SharedString, px};
use lustrum_format::{duration, exact_count, exact_duration, exact_size, one_line, size};
use lustrum_model::{Tool, ToolRow, ToolTime, ToolTotals};

use crate::ui::{Column, Row, Tone};

pub const MAY_INCLUDE_WAITING: &str = "May include waiting for permission or for earlier calls";

pub fn columns() -> [Column; 7] {
    [
        Column::text("Tool"),
        Column::number("Calls", px(53.)),
        Column::number("Failed", px(54.)),
        Column::number("p50", px(58.)),
        Column::number("p95", px(58.)),
        Column::number("Total time", px(80.)),
        Column::number("Results", px(62.)),
    ]
}

pub fn row(row: &ToolRow) -> Row {
    let totals = row.totals;
    let failed = if totals.failed > 0 { Tone::Failed } else { Tone::Quiet };
    let time = |of: fn(ToolTime) -> u64| totals.time.map_or_else(|| "-".to_owned(), |time| duration(of(time)));
    let is_waiting_counted = is_waiting_counted(&totals);
    let mark = if is_waiting_counted { "*" } else { "" };
    let results = totals.results.map(|results| results.total_bytes);
    let (name, server) = name(&row.tool);
    let name = match server {
        Some(server) => format!("{name} · {server}"),
        None => name,
    };
    let cells = [
        (name, Tone::Plain),
        (exact_count(totals.calls), Tone::Plain),
        (exact_count(totals.failed), failed),
        (format!("{}{mark}", time(|time| time.p50_ms)), Tone::Plain),
        (format!("{}{mark}", time(|time| time.p95_ms)), Tone::Plain),
        (format!("{}{mark}", time(|time| time.total_ms)), Tone::Plain),
        (results.map_or_else(|| "-".to_owned(), size), Tone::Plain),
    ];
    let mut element = Row::new(id(&row.tool.name), cells).details(details_of_tool(row));
    if totals.denied > 0 {
        element = element.spoken(format!("Denied: {}", exact_count(totals.denied)));
    }
    if is_waiting_counted {
        element = element.spoken(format!("* {MAY_INCLUDE_WAITING}"));
    }
    element
}

pub fn id(tool: &str) -> ElementId {
    SharedString::from(format!("tool {tool}")).into()
}

pub fn details_of_tool(row: &ToolRow) -> Vec<(&'static str, String)> {
    let full_name = row
        .tool
        .mcp_server
        .is_some()
        .then(|| one_line(&row.tool.name).into_owned());
    details(&row.totals, full_name.map(|name| ("Full name", name)))
}

/// `whole` is what the row shortens, if it does.
pub fn details(totals: &ToolTotals, whole: Option<(&'static str, String)>) -> Vec<(&'static str, String)> {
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
    if let Some(results) = totals.results {
        details.push(("Results", exact_size(results.total_bytes)));
    }
    details.extend(whole);
    if is_waiting_counted(totals) {
        details.push(("*", MAY_INCLUDE_WAITING.to_owned()));
    }
    details
}

fn is_waiting_counted(totals: &ToolTotals) -> bool {
    totals
        .time
        .is_some_and(|time| time.exactly_timed_calls < totals.succeeded + totals.failed)
}

/// As its server calls it, and the server if it has one.
pub fn name(tool: &Tool) -> (String, Option<String>) {
    let line = |text: &str| one_line(text).into_owned();
    let server = tool.mcp_server.as_deref();
    let within = server.and_then(|server| {
        let name = tool.name.strip_prefix("mcp__")?.strip_prefix(server)?;
        Some((line(name.strip_prefix("__")?), Some(line(server))))
    });
    within.unwrap_or_else(|| (line(&tool.name), None))
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Context, IntoElement, ParentElement, Render, ScrollHandle, Styled, TestAppContext, Window, div};
    use lustrum_model::ToolKind;

    use super::*;
    use crate::{
        test_app::App,
        ui::{ActiveColours, Table},
    };

    const FAILED: [u64; 3] = [0, 1, 12];

    /// Underlined, because a line has the colour of the text above it.
    struct Tools {
        scroll: ScrollHandle,
    }

    impl Render for Tools {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let rows = FAILED.map(|failed| {
                row(&ToolRow {
                    tool: Tool {
                        name: format!("Tool{failed}"),
                        kind: ToolKind::Other,
                        mcp_server: None,
                    },
                    totals: ToolTotals {
                        calls: 20,
                        succeeded: 20 - failed,
                        failed,
                        ..ToolTotals::ZERO
                    },
                })
            });
            let table = Table::new("tools", "Tools", columns(), &self.scroll)
                .without_heads()
                .rows(rows);
            div().size_full().underline().child(table)
        }
    }

    #[gpui_kit::test]
    async fn the_number_of_failed_calls_is_red_unless_there_are_none(cx: &mut TestAppContext) {
        let mut app = App::open(cx).await;
        app.show_as_overview(|_| Tools {
            scroll: ScrollHandle::new(),
        });
        let (lines, colours) = app.cx.update(|window, cx| (window.painted_underlines(), cx.colours()));
        let rows: Vec<_> = lines.chunks(columns().len()).collect();
        let of_failed: Vec<_> = rows.iter().map(|cells| cells[2].color).collect();
        assert_eq!(
            of_failed,
            [colours.quiet_text, colours.failure_text, colours.failure_text]
        );
        assert!(rows.iter().all(|cells| cells[1].color == colours.text));
    }
}
