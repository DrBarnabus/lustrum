mod json;

use clap::{Args, ValueEnum, builder::NonEmptyStringValueParser};
use jiff::tz::TimeZone;
use lustrum_format::counted;
use lustrum_model::{
    CallList, DateRange, DescriptorChoice, DescriptorOrder, Dimension, Filter, Report, ReportRequest, ToolDetail,
    ToolKind, ToolRequest,
};
use lustrum_protocol::{Client, ClientError, Fresh};

use crate::{
    dates::{self, LONG_TIME, SHORT_TIME},
    failure::Failure,
    filters::{FilterArguments, WiderPeriod},
    finding,
    format::{self, MAY_INCLUDE_WAITING},
    output::{self, Block, Column, Format, List, More, Table, Tone},
    selection::{self, Selection},
    tool_calls::{ToolTotals, size, time},
};
use json::{Descriptor, DescriptorRow, ListedCall, Tool};

const NOT_KNOWN: &str = "(not known)";

#[derive(Debug, Args)]
pub struct ToolArguments {
    /// The tool's name, as `lustrum report --by tool` prints it.
    #[arg(value_name = "NAME", value_parser = NonEmptyStringValueParser::new())]
    name: String,
    /// Only calls with this descriptor, such as a command or a file. An empty one means the commands of a shell that
    /// aren't known, and for any other tool the calls that have none.
    #[arg(long, value_name = "DESCRIPTOR")]
    descriptor: Option<String>,
    /// Which calls to list.
    #[arg(long, value_enum, default_value_t = Calls::Slowest)]
    calls: Calls,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Calls {
    Slowest,
    /// The latest first, as are the denied ones.
    Failed,
    Denied,
    /// Those with the largest results.
    Largest,
}

impl Calls {
    fn list(self) -> CallList {
        match self {
            Self::Slowest => CallList::Slowest,
            Self::Failed => CallList::Failed,
            Self::Denied => CallList::Denied,
            Self::Largest => CallList::LargestResults,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Slowest => "slowest",
            Self::Failed => "failed",
            Self::Denied => "denied",
            Self::Largest => "largest",
        }
    }
}

/// What is known of a tool by its name.
#[derive(Debug, PartialEq, Eq)]
struct Found {
    tool: Option<lustrum_model::Tool>,
    /// If there is none, one that is spelled the same but for its case.
    other_case: Option<String>,
}

impl Found {
    fn among(mut tools: Vec<lustrum_model::Tool>, name: &str) -> Self {
        let place = tools.iter().position(|tool| tool.name == name);
        let tool = place.map(|place| tools.swap_remove(place));
        let other_case = if tool.is_none() {
            let lower = name.to_lowercase();
            let mut names = tools.into_iter().map(|tool| tool.name);
            names.find(|other| other.to_lowercase() == lower)
        } else {
            None
        };
        Self { tool, other_case }
    }
}

struct Answer {
    found: Found,
    descriptor: DescriptorChoice,
    detail: Fresh<ToolDetail>,
}

pub fn run(arguments: ToolArguments, filters: &FilterArguments, format: Format, limit: u32) -> Result<(), Failure> {
    let mut answered = filters.ask(dates::local_zone(), |client, filter| ask(client, &filter, &arguments))?;
    let configured = answered.configured();
    let conditions = filters.describe(&answered.chosen);
    let Answer {
        found,
        descriptor,
        detail: Fresh { freshness, value },
    } = answered.answer;
    let selection = Selection::new(answered.chosen, value.period, freshness.is_importing);
    let tool = Tool::new(
        arguments.name,
        found,
        &descriptor,
        arguments.calls,
        value,
        selection,
        limit as usize,
    );
    filters.check_sources(configured, tool.totals.calls == 0)?;
    if format == Format::Json {
        output::json("tool", &tool)
    } else {
        let zone = &dates::local_zone().zone;
        output::print(
            &blocks(&tool, arguments.calls, conditions, filters.wider_period(), zone),
            format,
        )
    }
}

fn ask(client: &Client, filter: &Filter, arguments: &ToolArguments) -> Result<Answer, ClientError> {
    let name = &arguments.name;
    let mut found = Found::among(tools(client, filter.clone())?, name);
    if found.tool.is_none() {
        let everything = Filter::new(filter.time_zone.clone(), DateRange::default());
        found = Found::among(tools(client, everything)?, name);
    }
    let is_shell = found.tool.as_ref().is_some_and(|tool| tool.kind == ToolKind::Shell);
    let descriptor = chosen_descriptor(name, is_shell, arguments.descriptor.as_deref());
    let request = ToolRequest {
        filter: filter.clone(),
        name: name.clone(),
        descriptor: descriptor.clone(),
        descriptors_by: DescriptorOrder::TotalTime,
        calls: arguments.calls.list(),
    };
    Ok(Answer {
        found,
        descriptor,
        detail: client.tool(request, None)?.wait()?,
    })
}

fn tools(client: &Client, filter: Filter) -> Result<Vec<lustrum_model::Tool>, ClientError> {
    let by = Dimension::Tool;
    match client.report(ReportRequest { filter, by }, None)?.wait()?.value {
        Report::Tools(report) => Ok(report.rows.into_iter().map(|row| row.tool).collect()),
        Report::Usage(_) => Err(ClientError::InvalidAnswer),
    }
}

fn chosen_descriptor(tool: &str, is_shell: bool, descriptor: Option<&str>) -> DescriptorChoice {
    match descriptor {
        None => DescriptorChoice::Any,
        // A shell command whose program isn't certain has the name of the shell.
        Some("") if is_shell => DescriptorChoice::Only(tool.to_owned()),
        Some("") => DescriptorChoice::Without,
        Some(descriptor) => DescriptorChoice::Only(descriptor.to_owned()),
    }
}

fn blocks(
    tool: &Tool,
    listed: Calls,
    conditions: Option<String>,
    wider_period: Option<WiderPeriod>,
    zone: &TimeZone,
) -> Vec<Block> {
    let plain = |line: String| Block::Line(Tone::Plain, line);
    let mut blocks = tool.selection.header("", conditions.as_deref());
    let subject = match &tool.only {
        None => tool.name.clone(),
        Some(Descriptor {
            descriptor: Some(descriptor),
            ..
        }) => format!("{} `{descriptor}`", tool.name),
        Some(Descriptor {
            is_descriptor_known: false,
            ..
        }) => format!("{} {NOT_KNOWN}", tool.name),
        Some(_) => format!("{} without a descriptor", tool.name),
    };
    if tool.totals.calls == 0 {
        blocks.push(if tool.kind.is_some() {
            let is_filtered = conditions.is_some() || tool.only.is_some();
            selection::nothing_matched(&format!("calls of {subject}"), is_filtered, wider_period)
        } else {
            let hint = tool.other_case.as_ref().map_or_else(
                || "`lustrum report --by tool --since all` lists those that are.".to_owned(),
                |other| format!("{other} is, which is spelled the same but for its case."),
            );
            plain(format!("nothing matched: no tool named {} is known. {hint}", tool.name))
        });
        return blocks;
    }
    blocks.extend(total_lines(&subject, &tool.totals).into_iter().map(plain));

    let mut is_marked = tool.totals.may_include_waiting;
    if tool.has_descriptors && tool.only.is_none() {
        blocks.push(descriptor_table(tool));
        is_marked |= tool.descriptors.items.iter().any(|row| row.totals.may_include_waiting);
    }
    blocks.extend(call_block(tool, listed, zone));
    if is_marked {
        blocks.push(plain(MAY_INCLUDE_WAITING.to_owned()));
    }
    blocks
}

fn total_lines(subject: &str, totals: &ToolTotals) -> Vec<String> {
    let mut outcomes = vec![format!("{} failed", format::exact_count(totals.failed))];
    for (count, outcome) in [(totals.denied, "denied"), (totals.unfinished, "unfinished")] {
        if count > 0 {
            outcomes.push(format!("{} {outcome}", format::exact_count(count)));
        }
    }
    let last = outcomes.pop().unwrap_or_default();
    let outcomes = if outcomes.is_empty() {
        last
    } else {
        format!("{} and {last}", outcomes.join(", "))
    };
    let mut lines = vec![format!(
        "{subject}: {}, of which {outcomes}",
        counted(totals.calls, "call")
    )];
    let Some(exactly_timed) = totals.exactly_timed_calls else {
        lines.push("no call ran and finished".to_owned());
        return lines;
    };
    let exact = if !totals.may_include_waiting {
        "all exactly timed".to_owned()
    } else if exactly_timed == 0 {
        "none exactly timed".to_owned()
    } else {
        format!(
            "of {} p50 {}, p95 {}",
            counted(exactly_timed, "exactly timed call"),
            time(totals.exact_p50_ms, false),
            time(totals.exact_p95_ms, false)
        )
    };
    let of_all = |milliseconds| time(milliseconds, totals.may_include_waiting);
    lines.push(format!(
        "time {}, p50 {}, p95 {}; {exact}",
        of_all(totals.total_ms),
        of_all(totals.p50_ms),
        of_all(totals.p95_ms)
    ));
    if totals.result_bytes.is_some() {
        lines.push(format!(
            "results {}, largest {}",
            size(totals.result_bytes),
            size(totals.largest_result_bytes)
        ));
    }
    lines
}

fn descriptor_name(descriptor: Option<&String>, is_known: bool) -> String {
    let none = if is_known { "-" } else { NOT_KNOWN };
    descriptor.map_or(none, |descriptor| descriptor).to_owned()
}

fn descriptor_table(tool: &Tool) -> Block {
    let mut columns = ["calls", "failed", "failure rate", "p50", "p95", "time"]
        .map(Column::number)
        .to_vec();
    columns.push(Column::text("descriptor"));
    let row_of = |DescriptorRow { descriptor, totals }: &DescriptorRow| {
        let time = |milliseconds| time(milliseconds, totals.may_include_waiting);
        [
            format::exact_count(totals.calls),
            format::exact_count(totals.failed),
            format::percentage(totals.failure_rate),
            time(totals.p50_ms),
            time(totals.p95_ms),
            time(totals.total_ms),
            descriptor_name(descriptor.descriptor.as_ref(), descriptor.is_descriptor_known),
        ]
        .map(|cell| (Tone::Plain, cell))
        .to_vec()
    };
    table("by descriptor".to_owned(), columns, &tool.descriptors, row_of)
}

/// `None` if there are no such calls and that has been said.
fn call_block(tool: &Tool, listed: Calls, zone: &TimeZone) -> Option<Block> {
    let list = &tool.calls;
    if list.total == 0 {
        let none = match listed {
            Calls::Slowest => return None,
            Calls::Failed => "no failed calls",
            Calls::Denied => "no denied calls",
            Calls::Largest => "no result whose size is known",
        };
        return Some(Block::Line(Tone::Plain, none.to_owned()));
    }
    let title = match listed {
        Calls::Slowest => format!("slowest, of {}", counted(list.total, "call")),
        Calls::Failed => format!("latest, of {}", counted(list.total, "failed call")),
        Calls::Denied => format!("latest, of {}", counted(list.total, "denied call")),
        Calls::Largest => format!("largest results, of {}", counted(list.total, "call")),
    };
    let mut columns = match listed {
        Calls::Slowest | Calls::Failed => vec![Column::number("time")],
        Calls::Largest => vec![Column::number("size")],
        Calls::Denied => Vec::new(),
    };
    columns.extend(["session", "thread", "at"].map(Column::text));
    if tool.has_descriptors {
        columns.push(Column::text("descriptor"));
    }
    let pattern = if tool.selection.is_within_a_year() {
        SHORT_TIME
    } else {
        LONG_TIME
    };
    let row_of = |ListedCall { session, call }: &ListedCall| {
        let mut cells = match listed {
            Calls::Slowest | Calls::Failed => vec![time(call.elapsed_ms, call.may_include_waiting)],
            Calls::Largest => vec![size(call.result_bytes)],
            Calls::Denied => Vec::new(),
        };
        cells.extend([
            session.id.clone(),
            finding::thread_name(call.subagent.as_ref()),
            dates::local(Some(call.started), zone, pattern),
        ]);
        if tool.has_descriptors {
            cells.push(descriptor_name(call.descriptor.as_ref(), call.is_descriptor_known));
        }
        cells.into_iter().map(|cell| (Tone::Plain, cell)).collect()
    };
    Some(table(title, columns, list, row_of))
}

fn table<T>(title: String, columns: Vec<Column>, list: &List<T>, row_of: impl Fn(&T) -> Vec<(Tone, String)>) -> Block {
    Block::Table(Table {
        title,
        columns,
        rows: list.items.iter().map(row_of).collect(),
        omitted: list.omitted(),
        more: More::of_service_list(list.total, list.is_cut_by_limit),
    })
}

#[cfg(test)]
mod tests {
    use lustrum_model::{FirstOf, Outcome, Period, SessionKey, ThreadId, ToolSeries, ToolTime, ToolTotals as Totals};

    use super::*;
    use crate::filters::Chosen;

    fn known(name: &str, kind: ToolKind) -> lustrum_model::Tool {
        lustrum_model::Tool {
            name: name.to_owned(),
            kind,
            mcp_server: None,
        }
    }

    fn times(ran: u64, exactly_timed: u64) -> Totals {
        let exact = (exactly_timed > 0).then_some(2_000);
        Totals {
            calls: ran,
            succeeded: ran,
            time: (ran > 0).then_some(ToolTime {
                total_ms: 5_000,
                p50_ms: 1_000,
                p95_ms: 4_000,
                exactly_timed_calls: exactly_timed,
                exact_p50_ms: exact,
                exact_p95_ms: exact,
            }),
            ..Totals::ZERO
        }
    }

    fn call(descriptor: Option<&str>) -> lustrum_model::ListedCall {
        lustrum_model::ListedCall {
            session: SessionKey {
                agent_type: "made-up".to_owned(),
                id: "one".to_owned(),
            },
            thread: ThreadId::Main,
            id: "call".to_owned(),
            descriptor: descriptor.map(str::to_owned),
            started_at: 0,
            outcome: Outcome::Succeeded,
            elapsed_ms: Some(1_000),
            has_exact_start: true,
            result_bytes: None,
        }
    }

    /// Of a tool called once with each of these descriptors, of which the service has `total`.
    fn shown(tool: lustrum_model::Tool, called_with: &[Option<&str>], total: u64, limit: usize, first: &str) -> String {
        shown_with(times(total, total), tool, called_with, limit, first)
    }

    /// Those that are given are exactly timed, whatever the totals say.
    fn shown_with(
        totals: Totals,
        tool: lustrum_model::Tool,
        called_with: &[Option<&str>],
        limit: usize,
        first: &str,
    ) -> String {
        let total = totals.calls;
        let row = |descriptor: &Option<&str>| lustrum_model::DescriptorRow {
            descriptor: descriptor.map(str::to_owned),
            totals: times(1, 1),
        };
        let detail = ToolDetail {
            period: Some(Period {
                first: first.parse().unwrap(),
                last: "2026-03-05".parse().unwrap(),
            }),
            totals,
            over_time: ToolSeries {
                bucket_size: lustrum_model::BucketSize::Day,
                buckets: Vec::new(),
            },
            descriptors: FirstOf {
                total,
                first: called_with.iter().map(row).collect(),
            },
            calls: FirstOf {
                total,
                first: called_with.iter().map(|descriptor| call(*descriptor)).collect(),
            },
            sessions: Vec::new(),
        };
        let chosen = Chosen {
            filter: Filter::new("UTC", DateRange::default()),
            projects: Vec::new(),
            worktrees: Vec::new(),
            notes: Vec::new(),
        };
        let selection = Selection::new(chosen, detail.period, false);
        let name = tool.name.clone();
        let found = Found::among(vec![tool], &name);
        let calls = Calls::Slowest;
        let tool = Tool::new(name, found, &DescriptorChoice::Any, calls, detail, selection, limit);
        output::plain_text(&blocks(&tool, calls, None, None, &TimeZone::UTC))
    }

    #[test]
    fn a_tool_is_known_by_its_exact_name_and_otherwise_another_case_is_named() {
        let tools = || {
            ["Bash", "BASH", "mcp__Fruit__pick"]
                .map(|name| known(name, ToolKind::Other))
                .to_vec()
        };
        let found = |name| {
            let Found { tool, other_case } = Found::among(tools(), name);
            (tool.map(|tool| tool.name), other_case)
        };
        let some = |name: &str| Some(name.to_owned());

        assert_eq!(found("BASH"), (some("BASH"), None));
        assert_eq!(found("bash"), (None, some("Bash")));
        assert_eq!(found("mcp__fruit__pick"), (None, some("mcp__Fruit__pick")));
        assert_eq!(found("Bas"), (None, None));
    }

    #[test]
    fn an_empty_descriptor_means_the_calls_that_are_shown_as_not_known() {
        let only = |descriptor: &str| DescriptorChoice::Only(descriptor.to_owned());

        assert_eq!(chosen_descriptor("Bash", true, None), DescriptorChoice::Any);
        assert_eq!(chosen_descriptor("Bash", true, Some("")), only("Bash"));
        assert_eq!(chosen_descriptor("Read", false, Some("")), DescriptorChoice::Without);
        assert_eq!(chosen_descriptor("Bash", true, Some("git status")), only("git status"));
    }

    #[test]
    fn calls_without_a_descriptor_are_told_from_commands_that_are_not_known() {
        let names = |tool, called_with: &[Option<&str>]| {
            let text = shown(tool, called_with, called_with.len() as u64, 10, "2026-03-01");
            let rows = text.lines().skip_while(|line| !line.starts_with("calls\t")).skip(1);
            let rows = rows.take_while(|line| line.contains('\t'));
            rows.map(|row| row.split('\t').next_back().unwrap().to_owned())
                .collect::<Vec<_>>()
        };

        let shell = names(
            known("Bash", ToolKind::Shell),
            &[Some("Bash"), None, Some("git status")],
        );
        assert_eq!(shell, ["(not known)", "-", "git status"]);
        let read = names(known("Read", ToolKind::FileRead), &[Some("Read"), None]);
        assert_eq!(read, ["Read", "-"]);
        assert!(names(known("Grep", ToolKind::Search), &[None]).is_empty());
    }

    #[test]
    fn a_limit_does_not_hide_the_descriptors() {
        let called_with = &[None, Some("/srv/pears.rs")];

        let text = shown(known("Read", ToolKind::FileRead), called_with, 2, 1, "2026-03-01");

        assert!(
            text.contains("\ttime\tdescriptor\n1\t0\t0.0%\t1.00s\t4.00s\t5.00s\t-\n(1 more;"),
            "{text}"
        );
        assert!(text.contains("\tat\tdescriptor\n"), "{text}");
    }

    #[test]
    fn times_say_which_of_the_calls_were_exactly_timed() {
        let lines = |totals| total_lines("Bash", &ToolTotals::of(totals));

        assert_eq!(
            lines(times(3, 1)),
            [
                "Bash: 3 calls, of which 0 failed",
                "time 5.00s*, p50 1.00s*, p95 4.00s*; of 1 exactly timed call p50 2.00s, p95 2.00s"
            ]
        );
        assert_eq!(
            lines(times(3, 0))[1],
            "time 5.00s*, p50 1.00s*, p95 4.00s*; none exactly timed"
        );
        assert_eq!(
            lines(times(3, 3))[1],
            "time 5.00s, p50 1.00s, p95 4.00s; all exactly timed"
        );
        let denied = Totals {
            calls: 1,
            denied: 1,
            ..Totals::ZERO
        };
        assert_eq!(
            lines(denied),
            [
                "Bash: 1 call, of which 0 failed and 1 denied",
                "no call ran and finished"
            ]
        );
    }

    #[test]
    fn a_mark_is_explained_even_if_no_row_that_is_shown_has_one() {
        let shown = |exactly_timed| {
            let bash = known("Bash", ToolKind::Shell);
            shown_with(times(2, exactly_timed), bash, &[Some("git status")], 1, "2026-03-01")
        };

        let marked = shown(1);
        assert_eq!(marked.matches("s*").count(), 3, "{marked}");
        assert!(marked.contains(MAY_INCLUDE_WAITING), "{marked}");
        assert!(!shown(2).contains(MAY_INCLUDE_WAITING));
    }

    #[test]
    fn both_lists_say_how_much_the_service_leaves_out() {
        let left_out = |total, limit| {
            let text = shown(
                known("Bash", ToolKind::Shell),
                &[Some("git status"); FirstOf::<()>::MOST],
                total,
                limit,
                "2026-03-01",
            );
            let lines = text.lines().filter(|line| line.starts_with('('));
            lines.map(str::to_owned).collect::<Vec<_>>()
        };

        assert!(left_out(100, 100).is_empty());
        assert_eq!(left_out(100, 10), ["(90 more; --limit shows more)"; 2]);
        assert_eq!(left_out(1_210, 10), ["(1,200 more; --limit shows up to 100)"; 2]);
        assert_eq!(left_out(120, 200), ["(20 more; the service lists at most 100)"; 2]);
    }

    #[test]
    fn dates_have_their_year_if_the_period_has_several() {
        let shown = |first| shown(known("Bash", ToolKind::Shell), &[Some("git status")], 1, 10, first);

        assert!(shown("2026-01-01").contains("\tmain thread\t01-01 00:00\tgit status\n"));
        assert!(shown("2025-12-31").contains("\tmain thread\t1970-01-01 00:00\tgit status\n"));
    }
}
