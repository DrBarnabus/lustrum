mod json;

use std::collections::HashSet;

use clap::ValueEnum;
use jiff::tz::TimeZone;
use lustrum_format::{branch_name, counted};
use lustrum_model::{Dimension, Direction, ReportRequest, SessionColumn, SessionsRequest};
use lustrum_protocol::ClientError;

use crate::{
    dates::{self, LONG_TIME},
    failure::Failure,
    filters::{FilterArguments, WiderPeriod},
    format::{self, MAY_INCLUDE_WAITING},
    output::{self, Block, Column, Format, List, More, Table, Tone},
    project::Project as ShownProject,
    selection,
    session::shortened,
    spent::{Spent, unpriced_warning},
    tool_calls::{ToolTotals, size, time},
};
use json::{Group, Numbers, Report, Usage};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum By {
    Day,
    Project,
    Branch,
    Model,
    Tool,
    Skill,
    Subagent,
    Session,
}

impl By {
    /// `None` for sessions, which the service lists in another way.
    fn dimension(self) -> Option<Dimension> {
        Some(match self {
            Self::Day => Dimension::Day,
            Self::Project => Dimension::Project,
            Self::Branch => Dimension::Branch,
            Self::Model => Dimension::Model,
            Self::Tool => Dimension::Tool,
            Self::Skill => Dimension::Skill,
            Self::Subagent => Dimension::Subagent,
            Self::Session => return None,
        })
    }

    /// As it is written on the command line.
    fn name(self) -> String {
        let value = self.to_possible_value();
        value.map_or_else(String::new, |value| value.get_name().to_owned())
    }
}

pub fn run(by: By, filters: &FilterArguments, format: Format, limit: u32) -> Result<(), Failure> {
    let Some(dimension) = by.dimension() else {
        return by_session(filters, format, limit);
    };
    let mut answered = filters.ask(dates::local_zone(), |client, filter| {
        let request = ReportRequest { filter, by: dimension };
        client.report(request, None)?.wait()
    })?;
    let configured = answered.configured();
    let conditions = filters.describe(&answered.chosen);
    let report = Report::new(
        by.name(),
        answered.answer.value,
        answered.chosen,
        answered.answer.freshness.is_importing,
        limit as usize,
        format == Format::Json,
    );
    filters.check_sources(configured, report.is_empty())?;
    print(&report, conditions, filters, format)
}

fn by_session(filters: &FilterArguments, format: Format, limit: u32) -> Result<(), Failure> {
    let mut answered = filters.ask(dates::local_zone(), |client, filter| {
        let request = SessionsRequest {
            filter,
            sort_by: SessionColumn::Cost,
            direction: Direction::Descending,
            offset: 0,
            limit,
            with_totals: true,
        };
        let page = client.sessions(request, None)?.wait()?;
        let totals = page.value.totals.ok_or(ClientError::InvalidAnswer)?;
        Ok((page, totals))
    })?;
    let configured = answered.configured();
    let conditions = filters.describe(&answered.chosen);
    let (page, totals) = answered.answer;
    let report = Report::of_sessions(
        By::Session.name(),
        totals,
        page.value,
        answered.chosen,
        page.freshness.is_importing,
    );
    filters.check_sources(configured, report.is_empty())?;
    print(&report, conditions, filters, format)
}

fn print(
    report: &Report,
    conditions: Option<String>,
    filters: &FilterArguments,
    format: Format,
) -> Result<(), Failure> {
    if format == Format::Json {
        output::json("report", report)
    } else {
        let zone = &dates::local_zone().zone;
        output::print(&blocks(report, conditions, filters.wider_period(), zone), format)
    }
}

fn blocks(
    report: &Report,
    conditions: Option<String>,
    wider_period: Option<WiderPeriod>,
    zone: &TimeZone,
) -> Vec<Block> {
    let (cost, what) = match report.numbers {
        Numbers::Usage { .. } | Numbers::Sessions { .. } => (", API-equivalent cost", "usage"),
        Numbers::Tools { .. } => ("", "tool calls"),
    };
    let mut blocks = report.selection.header(cost, conditions.as_deref());
    if report.is_empty() {
        blocks.push(selection::nothing_matched(what, conditions.is_some(), wider_period));
        return blocks;
    }
    match &report.numbers {
        Numbers::Usage { totals, rows, .. } => {
            usage_blocks(&report.by, &report.shared_names, totals, rows, &mut blocks);
        }
        Numbers::Sessions { totals, rows, .. } => session_blocks(totals, rows, zone, &mut blocks),
        Numbers::Tools { totals, rows } => tool_blocks(totals, rows, &mut blocks),
    }
    if let Numbers::Usage {
        totals,
        omitted_unpriced_tokens,
        ..
    }
    | Numbers::Sessions {
        totals,
        omitted_unpriced_tokens,
        ..
    } = &report.numbers
        && totals.spent.unpriced_tokens > 0
    {
        blocks.push(unpriced_warning(totals.spent.unpriced_tokens, *omitted_unpriced_tokens));
    }
    if report.days_left_out > 0 {
        let days = counted(report.days_left_out, "day");
        blocks.push(Block::Line(Tone::Plain, format!("{days} without usage left out")));
    }
    blocks
}

fn usage_blocks(
    by: &str,
    shared_names: &HashSet<String>,
    totals: &Usage,
    rows: &List<json::UsageRow>,
    blocks: &mut Vec<Block>,
) {
    let has_unpriced = totals.spent.unpriced_tokens > 0;
    let names = group_columns(by);
    let mut columns: Vec<_> = names.iter().map(|name| Column::text(name)).collect();
    columns.extend(
        [
            "cost",
            "input",
            "output",
            "cache read",
            "write 5m",
            "write 1h",
            "hit rate",
        ]
        .map(Column::number),
    );
    if has_unpriced {
        columns.push(Column::number("unpriced"));
    }
    columns.extend(["sessions", "active"].map(Column::number));

    let numbers = |totals: &Usage| {
        let mut cells = vec![
            totals
                .spent
                .cost_nanodollars
                .map_or_else(|| "-".to_owned(), format::money),
            format::count(totals.spent.input_tokens),
            format::count(totals.spent.output_tokens),
            format::count(totals.spent.cache_read_tokens),
            format::count(totals.spent.cache_write_5m_tokens),
            format::count(totals.spent.cache_write_1h_tokens),
            format::percentage(totals.spent.cache_hit_rate),
        ];
        if has_unpriced {
            cells.push(format::count(totals.spent.unpriced_tokens));
        }
        cells.push(format::exact_count(totals.sessions));
        cells.push(format::duration(totals.active_ms));
        cells
    };
    let row_of = |tone, names: Vec<String>, totals: &Usage| {
        let cells = names.into_iter().chain(numbers(totals));
        cells.map(|cell| (tone, cell)).collect::<Vec<_>>()
    };
    let mut table: Vec<_> = rows
        .items
        .iter()
        .map(|row| row_of(Tone::Plain, group_names(&row.group, shared_names), &row.totals))
        .collect();
    let mut total = vec![String::new(); names.len()];
    if let Some(first) = total.first_mut() {
        "total".clone_into(first);
    }
    table.push(row_of(Tone::Heading, total, totals));
    blocks.push(Block::Table(Table {
        title: format!("by {by}"),
        columns,
        rows: table,
        omitted: 0,
        more: More::ByLimit,
    }));

    let omitted = rows.omitted();
    if omitted > 0 {
        let what = match (by, omitted) {
            ("day", 1) => "earlier day",
            ("day", _) => "earlier days",
            (_, 1) => "more row",
            _ => "more rows",
        };
        blocks.push(Block::Line(
            Tone::Plain,
            format!("({omitted} {what}, counted in the total; --limit shows more)"),
        ));
    }
    let shown = || rows.items.iter().map(|row| &row.totals);
    if shown().map(|row| row.sessions).sum::<u64>() > totals.sessions
        || shown().map(|row| row.active_ms).sum::<u64>() > totals.active_ms
    {
        blocks.push(Block::Line(
            Tone::Plain,
            "a session and its time can count in several rows, so these can add up to more than the total".to_owned(),
        ));
    }
}

fn session_blocks(totals: &Usage, rows: &List<json::SessionRow>, zone: &TimeZone, blocks: &mut Vec<Block>) {
    let has_unpriced = totals.spent.unpriced_tokens > 0;
    let mut columns = ["session", "started"].map(Column::text).to_vec();
    columns.extend(["cost", "tokens", "hit rate"].map(Column::number));
    if has_unpriced {
        columns.push(Column::number("unpriced"));
    }
    columns.extend(["subagents", "active"].map(Column::number));
    columns.extend(["project", "title"].map(Column::text));

    let row_of = |tone, [id, started]: [String; 2], spent: &Spent, [subagents, active, project, title]: [String; 4]| {
        let mut cells = vec![
            id,
            started,
            spent.cost_nanodollars.map_or_else(|| "-".to_owned(), format::money),
            format::count(spent.total_tokens),
            format::percentage(spent.cache_hit_rate),
        ];
        if has_unpriced {
            cells.push(format::count(spent.unpriced_tokens));
        }
        cells.extend([subagents, active, project, title]);
        cells.into_iter().map(|cell| (tone, cell)).collect::<Vec<_>>()
    };
    let none = || "(none)".to_owned();
    let mut table: Vec<_> = rows
        .items
        .iter()
        .map(|row| {
            let started = dates::local(row.started, zone, LONG_TIME);
            let last = [
                format::exact_count(row.subagents),
                format::duration(row.active_ms),
                row.project.as_ref().map_or_else(none, ShownProject::label),
                row.title
                    .as_deref()
                    .map_or_else(none, |title| shortened(title).into_owned()),
            ];
            row_of(Tone::Plain, [row.session.id.clone(), started], &row.spent, last)
        })
        .collect();
    let last = [
        String::new(),
        format::duration(totals.active_ms),
        String::new(),
        String::new(),
    ];
    table.push(row_of(
        Tone::Heading,
        ["total".to_owned(), String::new()],
        &totals.spent,
        last,
    ));
    blocks.push(Block::Table(Table {
        title: "by session".to_owned(),
        columns,
        rows: table,
        omitted: 0,
        more: More::ByLimit,
    }));
    let omitted = rows.omitted();
    if omitted > 0 {
        let sessions = if omitted == 1 { "session" } else { "sessions" };
        let omitted = format::exact_count(omitted);
        blocks.push(Block::Line(
            Tone::Plain,
            format!("({omitted} more {sessions}, counted in the total; --limit shows more)"),
        ));
    }
    let active_ms = rows.items.iter().map(|row| row.active_ms).sum::<u64>();
    let note = if active_ms > totals.active_ms {
        "sessions can be active at the same time, so their time can add up to more than the total"
    } else if rows.is_complete && active_ms < totals.active_ms {
        "the total also has the time of a session that was at work without a message in this selection, such as one from \
         before"
    } else {
        return;
    };
    blocks.push(Block::Line(Tone::Plain, note.to_owned()));
}

fn group_columns(by: &str) -> &'static [&'static str] {
    match by {
        "day" => &["day"],
        "project" => &["project"],
        "branch" => &["project", "branch"],
        "model" => &["model"],
        "skill" => &["skill"],
        _ => &["thread"],
    }
}

fn group_names(group: &Group, shared_names: &HashSet<String>) -> Vec<String> {
    let none = || "(none)".to_owned();
    let project_name = |project: &Option<ShownProject>| {
        let Some(project) = project else {
            return none();
        };
        if shared_names.contains(&project.name) {
            let host = project.host.as_ref().map(|host| format!(" on {host}"));
            format!("{} ({}{})", project.name, project.path, host.unwrap_or_default())
        } else {
            project.label()
        }
    };
    match group {
        Group::Day { day } => vec![day.clone()],
        Group::Project { project } => vec![project_name(project)],
        Group::Branch { project, branch } => {
            let branch = branch.as_deref().map(|branch| branch_name(branch).to_owned());
            vec![project_name(project), branch.unwrap_or_else(none)]
        }
        Group::Model { model } => vec![model.clone().unwrap_or_else(|| "(unknown)".to_owned())],
        Group::Skill { skill } => vec![skill.clone().unwrap_or_else(none)],
        Group::Subagent { subagent: None } => vec!["main thread".to_owned()],
        Group::Subagent {
            subagent: Some(subagent),
        } => {
            let kind = subagent.kind.as_deref().unwrap_or("of unknown type");
            vec![format!("subagent {kind}")]
        }
    }
}

fn tool_blocks(totals: &ToolTotals, rows: &List<json::ToolRow>, blocks: &mut Vec<Block>) {
    let has_unfinished = totals.unfinished > 0;
    let mut columns = vec![Column::text("tool")];
    columns.extend(["calls", "failed", "failure rate", "denied"].map(Column::number));
    if has_unfinished {
        columns.push(Column::number("unfinished"));
    }
    columns.extend(["p50", "p95", "exact calls", "exact p50", "exact p95"].map(Column::number));
    columns.extend(["time", "results", "largest"].map(Column::number));
    let row_of = |tone, name: &str, totals: &ToolTotals| {
        let may_wait = totals.may_include_waiting;
        let mut cells = vec![
            name.to_owned(),
            format::exact_count(totals.calls),
            format::exact_count(totals.failed),
            format::percentage(totals.failure_rate),
            format::exact_count(totals.denied),
        ];
        if has_unfinished {
            cells.push(format::exact_count(totals.unfinished));
        }
        cells.extend([
            time(totals.p50_ms, may_wait),
            time(totals.p95_ms, may_wait),
            totals
                .exactly_timed_calls
                .map_or_else(|| "-".to_owned(), format::exact_count),
            time(totals.exact_p50_ms, false),
            time(totals.exact_p95_ms, false),
            time(totals.total_ms, may_wait),
            size(totals.result_bytes),
            size(totals.largest_result_bytes),
        ]);
        cells.into_iter().map(|cell| (tone, cell)).collect::<Vec<_>>()
    };
    let mut table: Vec<_> = rows
        .items
        .iter()
        .map(|row| row_of(Tone::Plain, &row.tool, &row.totals))
        .collect();
    table.push(row_of(Tone::Heading, "total", totals));
    blocks.push(Block::Table(Table {
        title: "by tool".to_owned(),
        columns,
        rows: table,
        omitted: 0,
        more: More::ByLimit,
    }));
    let omitted = rows.omitted();
    if omitted > 0 {
        let tools = if omitted == 1 { "tool" } else { "tools" };
        blocks.push(Block::Line(
            Tone::Plain,
            format!("({omitted} more {tools}, counted in the total; --limit shows more)"),
        ));
    }
    if totals.may_include_waiting {
        blocks.push(Block::Line(Tone::Plain, MAY_INCLUDE_WAITING.to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::{
        Cost, DateRange, Filter, Group, Tool, ToolKind, ToolReport, ToolRow, ToolTotals, Totals, Usage, UsageReport,
        UsageRow,
    };

    use super::*;
    use crate::filters::Chosen;

    fn chosen() -> Chosen {
        Chosen {
            filter: Filter::new("UTC", DateRange::default()),
            projects: Vec::new(),
            worktrees: Vec::new(),
            notes: Vec::new(),
        }
    }

    fn importing(by: By, numbers: lustrum_model::Report) -> Report {
        Report::new(by.name(), numbers, chosen(), true, 10, false)
    }

    fn totals(sessions: u64, active_ms: u64, unpriced_tokens: u64) -> Totals {
        let cost = Cost {
            nanodollars: Some(1),
            unpriced_tokens,
        };
        Totals {
            usage: Usage { cost, ..Usage::ZERO },
            sessions,
            active_ms,
        }
    }

    fn totals_of_day(sessions: u64) -> Totals {
        if sessions == 0 {
            Totals::ZERO
        } else {
            totals(sessions, 1000, 0)
        }
    }

    fn of_usage(by: By, groups: Vec<Group>, of_each: Totals, total: Totals, limit: usize) -> Report {
        let rows = groups.into_iter().map(|group| UsageRow { group, totals: of_each });
        let usage = lustrum_model::Report::Usage(UsageReport {
            period: None,
            total,
            rows: rows.collect(),
        });
        Report::new(by.name(), usage, chosen(), false, limit, false)
    }

    fn of_tools(tools: usize, limit: usize) -> Report {
        let calls = ToolTotals {
            calls: 1,
            succeeded: 1,
            ..ToolTotals::ZERO
        };
        let row = |number| ToolRow {
            tool: Tool {
                name: format!("tool {number}"),
                kind: ToolKind::Other,
                mcp_server: None,
            },
            totals: calls,
        };
        let tools = lustrum_model::Report::Tools(ToolReport {
            period: None,
            total: calls,
            rows: (0..tools).map(row).collect(),
        });
        Report::new(By::Tool.name(), tools, chosen(), false, limit, false)
    }

    fn table(report: &Report) -> Table {
        let table = blocks(report, None, None, &TimeZone::UTC)
            .into_iter()
            .find_map(|block| match block {
                Block::Table(table) => Some(table),
                Block::Line(..) => None,
            });
        table.unwrap()
    }

    fn lines(report: &Report) -> Vec<String> {
        let blocks = blocks(report, None, None, &TimeZone::UTC).into_iter();
        blocks
            .filter_map(|block| match block {
                Block::Line(_, line) => Some(line),
                Block::Table(_) => None,
            })
            .collect()
    }

    #[test]
    fn an_import_that_is_under_way_is_said_in_every_output() {
        let usage = lustrum_model::Report::Usage(UsageReport {
            period: None,
            total: Totals::ZERO,
            rows: Vec::new(),
        });
        let tools = lustrum_model::Report::Tools(ToolReport {
            period: None,
            total: ToolTotals::ZERO,
            rows: Vec::new(),
        });

        for report in [importing(By::Day, usage), importing(By::Tool, tools)] {
            let said = "an import is under way, so numbers can be too low";
            assert!(lines(&report).iter().any(|line| line == said), "{report:?}");
            let json = output::json_text("report", &report);
            assert!(json.contains(r#""is_importing":true"#), "{json}");
        }
    }

    #[test]
    fn unfinished_calls_have_a_column_only_if_there_are_any() {
        let row = |totals| {
            let tools = lustrum_model::Report::Tools(ToolReport {
                period: None,
                total: totals,
                rows: Vec::new(),
            });
            let table = table(&importing(By::Tool, tools));
            let cells = table.rows.into_iter().next().unwrap();
            let cells: Vec<_> = cells.into_iter().map(|(_, cell)| cell).collect();
            (table.columns.contains(&Column::number("unfinished")), cells)
        };
        let finished = ToolTotals {
            calls: 3,
            succeeded: 2,
            failed: 1,
            ..ToolTotals::ZERO
        };
        let cells = |unfinished: &[&str]| {
            let cells = ["total", "3", "1", "33.3%", "0"].iter();
            let cells = cells.chain(unfinished).chain(&["-"; 8]);
            cells.map(|&cell| cell.to_owned()).collect::<Vec<_>>()
        };

        assert_eq!(row(finished), (false, cells(&[])));
        let unfinished = ToolTotals {
            succeeded: 0,
            ..finished
        };
        assert_eq!(
            row(unfinished),
            (
                true,
                [
                    "total", "3", "1", "100.0%", "0", "2", "-", "-", "-", "-", "-", "-", "-", "-"
                ]
                .map(str::to_owned)
                .to_vec()
            )
        );
    }

    #[test]
    fn tokens_without_a_price_have_a_column_and_a_warning_only_if_there_are_any() {
        for (unpriced_tokens, are_said) in [(0, false), (300, true)] {
            let totals = totals(1, 1000, unpriced_tokens);
            let report = of_usage(By::Model, vec![Group::Model(None)], totals, totals, 10);

            let table = table(&report);

            assert_eq!(table.columns.contains(&Column::number("unpriced")), are_said);
            assert!(table.rows.iter().all(|row| row.len() == table.columns.len()));
            let is_warned_of = lines(&report).iter().any(|line| line.contains("no known price"));
            assert_eq!(is_warned_of, are_said);
        }
    }

    #[test]
    fn every_dimension_has_its_own_columns_before_the_numbers() {
        let day = "2026-03-02".parse().unwrap();
        let branch = Group::Branch {
            project: None,
            branch: None,
        };
        for (by, group, names) in [
            (By::Day, Group::Day(day), &["day"][..]),
            (By::Project, Group::Project(None), &["project"]),
            (By::Branch, branch, &["project", "branch"]),
            (By::Model, Group::Model(None), &["model"]),
            (By::Skill, Group::Skill(None), &["skill"]),
            (By::Subagent, Group::MainThread, &["thread"]),
        ] {
            let totals = totals(1, 1000, 0);

            let table = table(&of_usage(by, vec![group], totals, totals, 10));

            let expected: Vec<_> = names.iter().map(|name| Column::text(name)).collect();
            let (texts, numbers) = table.columns.split_at(names.len());
            assert_eq!(texts, expected);
            assert_eq!(numbers[0], Column::number("cost"));
            assert!(table.rows.iter().all(|row| row.len() == table.columns.len()), "{by:?}");
        }
    }

    #[test]
    fn rows_that_a_limit_leaves_out_are_counted() {
        let left_out = |report: &Report| lines(report).into_iter().find(|line| line.starts_with('('));
        let said = |what| Some(format!("({what}, counted in the total; --limit shows more)"));
        let of_groups = |by, group: &Group, limit| {
            let totals = totals(3, 3000, 0);
            of_usage(by, vec![group.clone(); 3], totals, totals, limit)
        };
        let day = Group::Day("2026-03-02".parse().unwrap());
        let model = Group::Model(None);

        for (report, expected) in [
            (of_groups(By::Day, &day, 3), None),
            (of_groups(By::Day, &day, 2), said("1 earlier day")),
            (of_groups(By::Day, &day, 1), said("2 earlier days")),
            (of_groups(By::Model, &model, 3), None),
            (of_groups(By::Model, &model, 2), said("1 more row")),
            (of_groups(By::Model, &model, 1), said("2 more rows")),
            (of_tools(3, 3), None),
            (of_tools(3, 2), said("1 more tool")),
            (of_tools(3, 1), said("2 more tools")),
        ] {
            assert_eq!(left_out(&report), expected);
        }
    }

    fn of_sessions(rows: &[Totals], title: &str, total: Totals, count: u64) -> Report {
        let row = |&Totals { usage, active_ms, .. }: &Totals| lustrum_model::SessionRow {
            session: lustrum_model::SessionKey {
                agent_type: "made-up".to_owned(),
                id: "one".to_owned(),
            },
            title: Some(title.to_owned()),
            project: None,
            started_at: None,
            branches: Vec::new(),
            active_ms,
            usage,
            tool_calls: 0,
            failed_tool_calls: 0,
            subagents: 1_200,
        };
        let page = lustrum_model::SessionPage {
            period: None,
            total: count,
            totals: Some(total),
            rows: rows.iter().map(row).collect(),
        };
        Report::of_sessions(By::Session.name(), total, page, chosen(), false)
    }

    #[test]
    fn a_session_has_its_long_title_and_what_is_not_known_of_it_in_one_row() {
        let one = totals(1, 1000, 0);
        let cells = |has_unpriced: bool| {
            let total = totals(1, 1000, if has_unpriced { 300 } else { 0 });
            let table = table(&of_sessions(&[one], &"p".repeat(101), total, 1));
            assert!(table.rows.iter().all(|row| row.len() == table.columns.len()));
            assert_eq!(table.columns.contains(&Column::number("unpriced")), has_unpriced);
            let row = table.rows.into_iter().next().unwrap();
            row.into_iter().map(|(_, cell)| cell).collect::<Vec<_>>()
        };

        let title = format!("{}...", "p".repeat(100));
        let known = ["one", "an unknown time", "<$0.01", "0", "-"];
        let last = ["1,200", "1.00s", "(none)", &title];
        assert_eq!(cells(false), [&known[..], &last].concat());
        assert_eq!(cells(true), [&known[..], &["0"], &last].concat());
    }

    #[test]
    fn sessions_that_are_left_out_or_overlap_are_said() {
        let one = totals(1, 1000, 0);
        let said = |total, count| {
            let mut lines = lines(&of_sessions(&[one, one], "pears", total, count));
            lines.split_off(1)
        };
        let left_out = |what: &str| format!("({what}, counted in the total; --limit shows more)");
        let from_before = "the total also has the time of a session that was at work without a message in this selection, \
                           such as one from before";
        let overlap = "sessions can be active at the same time, so their time can add up to more than the total";

        assert!(said(totals(2, 2000, 0), 2).is_empty());
        assert_eq!(said(totals(2, 1999, 0), 2), [overlap]);
        assert_eq!(said(totals(2, 2001, 0), 2), [from_before]);
        assert_eq!(said(totals(3, 2001, 0), 3), [left_out("1 more session")]);
        assert_eq!(said(totals(3, 2000, 0), 3), [left_out("1 more session")]);
        assert_eq!(said(totals(1_202, 2000, 0), 1_202), [left_out("1,200 more sessions")]);
    }

    #[test]
    fn days_without_usage_are_counted_in_text_and_kept_in_json() {
        let day = |number: u32, sessions| UsageRow {
            group: Group::Day(format!("2026-03-{number:02}").parse().unwrap()),
            totals: totals_of_day(sessions),
        };
        let report = |sessions: &[u64], limit, keeps_empty_days| {
            let rows = (1..).zip(sessions).map(|(number, &sessions)| day(number, sessions));
            let usage = lustrum_model::Report::Usage(UsageReport {
                period: None,
                total: totals(1, 1000, 0),
                rows: rows.collect(),
            });
            Report::new(By::Day.name(), usage, chosen(), false, limit, keeps_empty_days)
        };
        let days = |report: &Report| {
            let rows = table(report).rows.into_iter();
            rows.map(|row| row[0].1.clone()).collect::<Vec<_>>()
        };
        let last_line = |report: &Report| lines(report).pop();
        let sentence = |said: &str| Some(format!("{said} without usage left out"));

        let one = report(&[1, 0, 1], 10, false);
        assert_eq!(days(&one), ["2026-03-01", "2026-03-03", "total"]);
        assert_eq!(last_line(&one), sentence("1 day"));
        let limited = report(&[1, 1, 0, 1, 0], 2, false);
        assert_eq!(days(&limited), ["2026-03-02", "2026-03-04", "total"]);
        assert!(lines(&limited).contains(&"(1 earlier day, counted in the total; --limit shows more)".to_owned()));
        assert_eq!(last_line(&limited), sentence("2 days"));
        assert!(
            !lines(&report(&[1, 1], 10, false))
                .iter()
                .any(|line| line.contains("left out"))
        );
        assert_eq!(days(&report(&[1, 0, 1], 10, true)).len(), 4);
    }

    #[test]
    fn rows_that_add_up_to_more_than_the_total_are_explained() {
        for (total, is_said) in [
            (totals(2, 2000, 0), false),
            (totals(1, 2000, 0), true),
            (totals(2, 1000, 0), true),
        ] {
            let groups = vec![Group::Model(None), Group::Model(Some("a".to_owned()))];
            let report = of_usage(By::Model, groups, totals(1, 1000, 0), total, 10);

            let lines = lines(&report);

            assert_eq!(
                lines.iter().any(|line| line.contains("can add up to more")),
                is_said,
                "{lines:?}"
            );
        }
    }

    #[test]
    fn a_report_is_only_empty_without_tokens_sessions_and_time() {
        let mut only_tokens = Totals::ZERO;
        only_tokens.usage.tokens.input = 1;
        for (total, is_empty) in [
            (Totals::ZERO, true),
            (only_tokens, false),
            (
                Totals {
                    sessions: 1,
                    ..Totals::ZERO
                },
                false,
            ),
            (
                Totals {
                    active_ms: 1,
                    ..Totals::ZERO
                },
                false,
            ),
        ] {
            let report = of_usage(By::Day, Vec::new(), total, total, 10);
            assert_eq!(report.is_empty(), is_empty, "{total:?}");
        }
    }
}
