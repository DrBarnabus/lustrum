mod json;

use std::collections::HashSet;

use clap::ValueEnum;
use jiff::Timestamp;
use lustrum_model::{Dimension, Project, ReportRequest};

use crate::{
    connection, dates,
    failure::Failure,
    filters::FilterArguments,
    format,
    output::{self, Block, Column, Format, List, Table, Tone},
};
use json::{Group, Numbers, Report, ToolTotals, Usage};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum By {
    Day,
    Project,
    Branch,
    Model,
    Tool,
    Skill,
    Subagent,
}

impl By {
    fn dimension(self) -> Dimension {
        match self {
            Self::Day => Dimension::Day,
            Self::Project => Dimension::Project,
            Self::Branch => Dimension::Branch,
            Self::Model => Dimension::Model,
            Self::Tool => Dimension::Tool,
            Self::Skill => Dimension::Skill,
            Self::Subagent => Dimension::Subagent,
        }
    }

    /// As it is written on the command line.
    fn name(self) -> String {
        let value = self.to_possible_value();
        value.map_or_else(String::new, |value| value.get_name().to_owned())
    }
}

pub fn run(by: By, filters: &FilterArguments, format: Format, limit: u32) -> Result<(), Failure> {
    let zone = dates::local_zone();
    let now = Timestamp::now();
    let (chosen, report, configured) = connection::ask(|client| {
        let projects: Vec<Project> = if filters.needs_projects() {
            client.projects(None)?.wait()?.value
        } else {
            Vec::new()
        };
        let chosen = match filters.choose(&projects, zone, now) {
            Ok(chosen) => chosen,
            Err(failure) => return Ok(Err(failure)),
        };
        let request = ReportRequest {
            filter: chosen.filter.clone(),
            by: by.dimension(),
        };
        let report = client.report(request, None)?.wait()?;
        let configured: Option<Vec<String>> = if filters.needs_sources() {
            let status = client.status()?.wait()?.value;
            Some(status.sources.into_iter().map(|source| source.name).collect())
        } else {
            None
        };
        Ok(Ok((chosen, report, configured)))
    })??;
    let conditions = filters.describe(&chosen);
    for note in &chosen.notes {
        output::warn(note);
    }
    let report = Report::new(
        by.name(),
        report.value,
        chosen,
        report.freshness.is_importing,
        limit as usize,
    );
    if let Some(configured) = configured {
        let unknown = filters.unknown_sources(&configured);
        if !unknown.is_empty() {
            if report.is_empty() {
                return Err(nothing_from(&unknown, &configured, filters.is_limited()));
            }
            output::warn(&format!(
                "no source named {} is configured, so only what was collected under that name before counts",
                unknown.join(" or ")
            ));
        }
    }
    if format == Format::Json {
        output::json("report", &report)
    } else {
        output::print(&blocks(&report, conditions), format)
    }
}

fn nothing_from(unknown: &[String], configured: &[String], is_limited: bool) -> Failure {
    let (in_this_period, try_all) = if is_limited {
        (" in this period", "Try --since all, without --until. ")
    } else {
        ("", "")
    };
    let sources = if configured.is_empty() {
        "No source is configured.".to_owned()
    } else {
        format!("The sources are: {}", configured.join(", "))
    };
    Failure::not_found(
        format!(
            "no source named {} is configured, and nothing that matches was collected from it{in_this_period}",
            unknown.join(" or ")
        ),
        format!("{try_all}{sources}"),
    )
}

fn blocks(report: &Report, conditions: Option<String>) -> Vec<Block> {
    let period = report.period.as_ref().map_or_else(
        || "nothing recorded yet".to_owned(),
        |period| format!("{} to {}", period.first, period.last),
    );
    let cost = match report.numbers {
        Numbers::Usage { .. } => ", API-equivalent cost",
        Numbers::Tools { .. } => "",
    };
    let mut blocks = vec![Block::Line(
        Tone::Heading,
        format!("{period} ({}){cost}", report.time_zone),
    )];
    if let Some(conditions) = &conditions {
        blocks.push(Block::Line(Tone::Plain, format!("only: {conditions}")));
    }
    if report.is_importing {
        blocks.push(Block::Line(
            Tone::Warning,
            "an import is under way, so numbers can be too low".to_owned(),
        ));
    }
    if report.is_empty() {
        let what = match report.numbers {
            Numbers::Usage { .. } => "usage",
            Numbers::Tools { .. } => "tool calls",
        };
        let hint = if conditions.is_some() {
            "Check the values, or try --since all."
        } else {
            "Try --since all, or see `lustrum status`."
        };
        blocks.push(Block::Line(Tone::Plain, format!("nothing matched: no {what}. {hint}")));
        return blocks;
    }
    match &report.numbers {
        Numbers::Usage {
            totals,
            rows,
            omitted_unpriced_tokens,
            ..
        } => {
            usage_blocks(&report.by, &report.shared_names, totals, rows, &mut blocks);
            if totals.unpriced_tokens > 0 {
                blocks.push(unpriced_warning(totals.unpriced_tokens, *omitted_unpriced_tokens));
            }
        }
        Numbers::Tools { totals, rows } => tool_blocks(totals, rows, &mut blocks),
    }
    blocks
}

fn unpriced_warning(tokens: u64, omitted: u64) -> Block {
    let mut warning = format!(
        "{} tokens have no known price and aren't in any cost",
        format::count(tokens)
    );
    if omitted > 0 {
        warning = format!(
            "{warning}, {} of them in rows that aren't shown",
            format::count(omitted)
        );
    }
    warning.push_str(". `lustrum prices list` shows the prices");
    Block::Line(Tone::Warning, warning)
}

fn usage_blocks(
    by: &str,
    shared_names: &HashSet<String>,
    totals: &Usage,
    rows: &List<json::UsageRow>,
    blocks: &mut Vec<Block>,
) {
    let has_unpriced = totals.unpriced_tokens > 0;
    let names = group_columns(by);
    let mut columns: Vec<_> = names.iter().map(|name| Column::text(name)).collect();
    columns.extend(["cost", "input", "output", "cache read", "cache write", "hit rate"].map(Column::number));
    if has_unpriced {
        columns.push(Column::number("unpriced"));
    }
    columns.extend(["sessions", "active"].map(Column::number));

    let numbers = |totals: &Usage| {
        let mut cells = vec![
            totals.cost_nanodollars.map_or_else(|| "-".to_owned(), format::money),
            format::count(totals.input_tokens),
            format::count(totals.output_tokens),
            format::count(totals.cache_read_tokens),
            format::count(totals.cache_write_5m_tokens + totals.cache_write_1h_tokens),
            format::percentage(totals.cache_hit_rate),
        ];
        if has_unpriced {
            cells.push(format::count(totals.unpriced_tokens));
        }
        cells.push(format::count(totals.sessions));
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
        limit_shows_more: false,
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
    let project_name = |project: &Option<json::Project>| {
        let Some(project) = project else {
            return none();
        };
        match &project.host {
            host if shared_names.contains(&project.name) => {
                let host = host.as_ref().map(|host| format!(" on {host}"));
                format!("{} ({}{})", project.name, project.path, host.unwrap_or_default())
            }
            Some(host) => format!("{} on {host}", project.name),
            None => project.name.clone(),
        }
    };
    match group {
        Group::Day { day } => vec![day.clone()],
        Group::Project { project } => vec![project_name(project)],
        Group::Branch { project, branch } => vec![project_name(project), branch.clone().unwrap_or_else(none)],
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
    columns.extend(["p50", "p95", "time", "results", "largest"].map(Column::number));
    let row_of = |tone, name: &str, totals: &ToolTotals| {
        let mark = if totals.may_include_waiting { "*" } else { "" };
        let time =
            |time: Option<u64>| time.map_or_else(|| "-".to_owned(), |time| format!("{}{mark}", format::duration(time)));
        let size = |bytes: Option<u64>| bytes.map_or_else(|| "-".to_owned(), format::size);
        let mut cells = vec![
            name.to_owned(),
            format::count(totals.calls),
            format::count(totals.failed),
            format::percentage(totals.failure_rate),
            format::count(totals.denied),
        ];
        if has_unfinished {
            cells.push(format::count(totals.unfinished));
        }
        cells.extend([
            time(totals.p50_ms),
            time(totals.p95_ms),
            time(totals.total_ms),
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
        limit_shows_more: false,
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
        blocks.push(Block::Line(
            Tone::Plain,
            "* may include waiting for permission or for earlier calls".to_owned(),
        ));
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::{DateRange, Filter, ToolReport, ToolTotals, Totals, UsageReport};

    use super::*;
    use crate::filters::Chosen;

    fn importing(by: By, numbers: lustrum_model::Report) -> Report {
        let chosen = Chosen {
            filter: Filter::new("UTC", DateRange::default()),
            projects: Vec::new(),
            worktrees: Vec::new(),
            notes: Vec::new(),
        };
        Report::new(by.name(), numbers, chosen, true, 10)
    }

    fn lines(report: &Report) -> Vec<String> {
        let blocks = blocks(report, None).into_iter();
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
            let blocks = blocks(&importing(By::Tool, tools), None);
            let table = blocks.into_iter().find_map(|block| match block {
                Block::Table(table) => Some(table),
                Block::Line(..) => None,
            });
            let table = table.unwrap();
            let cells = table.rows.into_iter().next().unwrap();
            let cells: Vec<_> = cells.into_iter().map(|(_, cell)| cell).collect();
            (format!("{:?}", table.columns).contains("unfinished"), cells)
        };
        let finished = ToolTotals {
            calls: 3,
            succeeded: 2,
            failed: 1,
            ..ToolTotals::ZERO
        };
        let cells = |unfinished: &[&str]| {
            let cells = ["total", "3", "1", "33.3%", "0"].iter();
            let cells = cells.chain(unfinished).chain(&["-"; 5]);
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
                ["total", "3", "1", "100.0%", "0", "2", "-", "-", "-", "-", "-"]
                    .map(str::to_owned)
                    .to_vec()
            )
        );
    }
}
