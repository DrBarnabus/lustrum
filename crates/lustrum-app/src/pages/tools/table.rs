//! What the tables of tools and of their descriptors have in common, and the order of the tools.

use std::cmp::Ordering;

use gpui_kit::{Pixels, px};
use lustrum_format::{duration, exact_count, percentage, size};
use lustrum_model::{DescriptorOrder, Direction, ToolRow, ToolTime, ToolTotals};

use crate::{
    navigation::ToolColumn,
    tool_rows,
    ui::{Column, OrderWords, Row, Tone},
};

pub const COLUMNS: [ToolColumn; 7] = [
    ToolColumn::Name,
    ToolColumn::Calls,
    ToolColumn::FailureRate,
    ToolColumn::P50,
    ToolColumn::P95,
    ToolColumn::TotalTime,
    ToolColumn::ResultSize,
];

/// All that the service can sort the descriptors by.
pub const ORDERS_OF_DESCRIPTORS: [(DescriptorOrder, ToolColumn); 5] = [
    (DescriptorOrder::Calls, ToolColumn::Calls),
    (DescriptorOrder::FailureRate, ToolColumn::FailureRate),
    (DescriptorOrder::P50, ToolColumn::P50),
    (DescriptorOrder::P95, ToolColumn::P95),
    (DescriptorOrder::TotalTime, ToolColumn::TotalTime),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Order {
    pub by: ToolColumn,
    pub direction: Direction,
}

impl Order {
    pub const MOST_CALLS_FIRST: Self = Self {
        by: ToolColumn::Calls,
        direction: Direction::Descending,
    };

    /// After a click on the head of a column.
    pub fn after_click(self, column: ToolColumn) -> Self {
        let direction = match (self.by == column, self.direction) {
            (true, Direction::Descending) => Direction::Ascending,
            (true, Direction::Ascending) => Direction::Descending,
            (false, _) if column == ToolColumn::Name => Direction::Ascending,
            (false, _) => Direction::Descending,
        };
        Self { by: column, direction }
    }

    /// Rows without a value are last in both directions, and equal ones stay as they were.
    pub fn sort(self, rows: &mut [&ToolRow]) {
        let directed = |order: Ordering| match self.direction {
            Direction::Ascending => order,
            Direction::Descending => order.reverse(),
        };
        if self.by == ToolColumn::Name {
            rows.sort_by_cached_key(|row| {
                let (name, server) = tool_rows::name(&row.tool);
                (name.to_lowercase(), server)
            });
            if self.direction == Direction::Descending {
                rows.reverse();
            }
            return;
        }
        rows.sort_by(|one, other| {
            let [one, other] = [one, other].map(|row| amount(self.by, &row.totals));
            match (one, other) {
                (Some(one), Some(other)) => directed(one.total_cmp(&other)),
                (one, other) => one.is_none().cmp(&other.is_none()),
            }
        });
    }
}

fn amount(column: ToolColumn, totals: &ToolTotals) -> Option<f64> {
    let time = |of: fn(ToolTime) -> u64| totals.time.map(|time| of(time) as f64);
    match column {
        ToolColumn::Name => None,
        ToolColumn::Calls => Some(totals.calls as f64),
        ToolColumn::FailureRate => totals.failure_rate(),
        ToolColumn::P50 => time(|time| time.p50_ms),
        ToolColumn::P95 => time(|time| time.p95_ms),
        ToolColumn::TotalTime => time(|time| time.total_ms),
        ToolColumn::ResultSize => totals.results.map(|results| results.total_bytes as f64),
    }
}

fn number(head: &'static str, width: Pixels, spoken: &'static str, hover: &'static str) -> Column {
    Column::number(head, width).spoken(spoken).hover_text(hover)
}

pub fn column(column: ToolColumn) -> Column {
    match column {
        ToolColumn::Name => Column::text("Tool"),
        ToolColumn::Calls => Column::number("Calls", px(62.)),
        ToolColumn::FailureRate => number(
            "Failed",
            px(55.),
            "Failure rate",
            "The share of those that ran and finished",
        ),
        ToolColumn::P50 => number(
            "p50*",
            px(62.),
            "p50",
            "Half of the calls took at most this long. It can include waiting",
        )
        .order_words(OrderWords::Durations),
        ToolColumn::P95 => number(
            "p95*",
            px(62.),
            "p95",
            "95% of the calls took at most this long. It can include waiting",
        )
        .order_words(OrderWords::Durations),
        ToolColumn::TotalTime => number(
            "Total time*",
            px(84.),
            "Total time",
            "All calls added up. It can include waiting",
        )
        .order_words(OrderWords::Durations),
        ToolColumn::ResultSize => Column::number("Results", px(64.)),
    }
}

/// A failure rate isn't red, because nearly every tool has some.
pub fn cell(column: ToolColumn, totals: &ToolTotals) -> (String, Tone) {
    let time = |of: fn(ToolTime) -> u64| match totals.time {
        Some(time) => (duration(of(time)), Tone::Plain),
        None => ("-".to_owned(), Tone::Quiet),
    };
    match column {
        ToolColumn::Name => (String::new(), Tone::Plain),
        ToolColumn::Calls => (exact_count(totals.calls), Tone::Plain),
        ToolColumn::FailureRate => {
            let tone = if totals.failed > 0 { Tone::Plain } else { Tone::Quiet };
            (percentage(totals.failure_rate()), tone)
        }
        ToolColumn::P50 => time(|time| time.p50_ms),
        ToolColumn::P95 => time(|time| time.p95_ms),
        ToolColumn::TotalTime => time(|time| time.total_ms),
        ToolColumn::ResultSize => {
            let results = totals.results.map(|results| size(results.total_bytes));
            (results.unwrap_or_else(|| "-".to_owned()), Tone::Quiet)
        }
    }
}

pub fn row(row: &ToolRow) -> Row {
    let (name, server) = tool_rows::name(&row.tool);
    let numbers = COLUMNS.iter().skip(1).map(|column| cell(*column, &row.totals));
    let cells = [(name, Tone::Plain)].into_iter().chain(numbers);
    Row::new(tool_rows::id(&row.tool.name), cells)
        .beside_name(server)
        .details(tool_rows::details_of_tool(row))
}

/// The places of the rows to show while not all are wanted: the first ones, and the chosen one. One more would take as
/// much room as the row that leads to it.
pub fn first_rows(total: usize, first: usize, chosen: Option<usize>) -> Vec<usize> {
    if total <= first + 1 {
        return (0..total).collect();
    }
    let chosen = chosen.filter(|chosen| *chosen >= first);
    (0..first).chain(chosen).collect()
}

#[cfg(test)]
mod tests {
    use lustrum_model::{ResultSizes, Tool, ToolKind};

    use super::*;

    fn tool(name: &str, finished: u64, failed: u64, milliseconds: Option<u64>) -> ToolRow {
        ToolRow {
            tool: Tool {
                name: name.to_owned(),
                kind: ToolKind::Other,
                mcp_server: name
                    .strip_prefix("mcp__")
                    .and_then(|name| name.split_once("__"))
                    .map(|(server, _)| server.to_owned()),
            },
            totals: ToolTotals {
                calls: finished + 1,
                succeeded: finished - failed,
                failed,
                denied: 1,
                time: milliseconds.map(|time| ToolTime {
                    total_ms: time * finished,
                    p50_ms: time,
                    p95_ms: time * 2,
                    exactly_timed_calls: 0,
                    exact_p50_ms: None,
                    exact_p95_ms: None,
                }),
                results: milliseconds.map(|time| ResultSizes {
                    total_bytes: 5_000 - time,
                    largest_bytes: 10,
                }),
            },
        }
    }

    fn sorted(by: ToolColumn, direction: Direction) -> Vec<String> {
        let rows = [
            tool("Bash", 40, 2, Some(900)),
            tool("mcp__orchard__Pick", 20, 4, Some(30)),
            tool("Edit", 10, 0, Some(500)),
            tool("mcp__cellar__pick", 5, 1, Some(30)),
            tool("Denied", 0, 0, None),
        ];
        let mut rows: Vec<_> = rows.iter().collect();
        Order { by, direction }.sort(&mut rows);
        rows.iter().map(|row| row.tool.name.clone()).collect()
    }

    #[test]
    fn tools_without_a_value_are_last_in_both_directions_and_equal_ones_stay() {
        let [orchard, cellar] = ["mcp__orchard__Pick", "mcp__cellar__pick"];
        let by_p50 = (
            ["Bash", "Edit", orchard, cellar, "Denied"],
            [orchard, cellar, "Edit", "Bash", "Denied"],
        );
        for (by, (descending, ascending)) in [
            (
                ToolColumn::FailureRate,
                (
                    [orchard, cellar, "Bash", "Edit", "Denied"],
                    ["Edit", "Bash", orchard, cellar, "Denied"],
                ),
            ),
            (ToolColumn::P50, by_p50),
            (ToolColumn::P95, by_p50),
            (
                ToolColumn::TotalTime,
                (
                    ["Bash", "Edit", orchard, cellar, "Denied"],
                    [cellar, orchard, "Edit", "Bash", "Denied"],
                ),
            ),
            (
                ToolColumn::ResultSize,
                (
                    [orchard, cellar, "Edit", "Bash", "Denied"],
                    ["Bash", "Edit", orchard, cellar, "Denied"],
                ),
            ),
        ] {
            assert_eq!(sorted(by, Direction::Descending), descending, "{by:?}");
            assert_eq!(sorted(by, Direction::Ascending), ascending, "{by:?}");
        }
        assert_eq!(sorted(ToolColumn::Calls, Direction::Ascending)[0], "Denied");
    }

    #[test]
    fn tools_are_sorted_by_the_name_that_is_shown() {
        let names = ["Bash", "Denied", "Edit", "mcp__cellar__pick", "mcp__orchard__Pick"];
        assert_eq!(sorted(ToolColumn::Name, Direction::Ascending), names);
        let mut reversed = names;
        reversed.reverse();
        assert_eq!(sorted(ToolColumn::Name, Direction::Descending), reversed);
    }

    #[test]
    fn a_first_click_shows_what_matters_most_and_a_second_turns_it_round() {
        let order = Order::MOST_CALLS_FIRST;
        assert_eq!(order.after_click(ToolColumn::Calls).direction, Direction::Ascending);
        let by_rate = order.after_click(ToolColumn::FailureRate);
        assert_eq!(by_rate.direction, Direction::Descending);
        let by_name = by_rate.after_click(ToolColumn::Name);
        assert_eq!(by_name.direction, Direction::Ascending);
        assert_eq!(by_name.after_click(ToolColumn::Name).direction, Direction::Descending);
    }

    #[test]
    fn the_chosen_row_is_among_the_first_ones() {
        assert_eq!(first_rows(4, 3, None), [0, 1, 2, 3]);
        assert_eq!(first_rows(5, 3, None), [0, 1, 2]);
        assert_eq!(first_rows(5, 3, Some(1)), [0, 1, 2]);
        assert_eq!(first_rows(5, 3, Some(4)), [0, 1, 2, 4]);
        assert_eq!(first_rows(0, 3, None), [0; 0]);
    }

    #[test]
    fn a_tool_that_never_ran_has_no_numbers_but_its_calls() {
        let denied = tool("Denied", 0, 0, None);
        let cells = COLUMNS.map(|column| cell(column, &denied.totals).0);
        assert_eq!(cells[1..], ["1", "-", "-", "-", "-", "-"]);
    }

    #[test]
    fn a_failure_rate_is_quiet_only_if_no_call_failed() {
        let failed = tool("Bash", 40, 2, Some(900));
        assert_eq!(
            cell(ToolColumn::FailureRate, &failed.totals),
            ("5.0%".to_owned(), Tone::Plain)
        );
        let never_failed = tool("Edit", 10, 0, Some(500));
        assert_eq!(
            cell(ToolColumn::FailureRate, &never_failed.totals),
            ("0.0%".to_owned(), Tone::Quiet)
        );
    }
}
