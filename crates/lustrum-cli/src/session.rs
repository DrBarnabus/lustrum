mod json;

use std::borrow::Cow;

use jiff::tz::TimeZone;
use lustrum_model::SessionRequest;

use crate::{
    agents, connection,
    dates::{self, LONG_TIME, SHORT_TIME},
    failure::Failure,
    finding,
    format::{self, MAY_INCLUDE_WAITING},
    output::{self, Block, Column, Format, More, Table, Tone},
    project::Project,
    spent,
};
use json::{Call, Session, Thread};

pub const EMPTY_ID: &str = "the session ID is empty";
/// A longer title is cut in text output.
const LONGEST_TITLE: usize = 100;

pub fn run(id: Option<String>, format: Format, limit: u32) -> Result<(), Failure> {
    let (request, is_current) = match id {
        // A shell without the variable expands it to this, which must not stand for another session.
        Some(id) if id.is_empty() => return Err(no_session(EMPTY_ID, "session")),
        Some(id) => (request(id, None), false),
        None => {
            let current = agents::current_session().ok_or_else(|| {
                no_session(
                    "no session ID was given, and this doesn't run in a session that says its own",
                    "session",
                )
            })?;
            (request(current.id, Some(current.agent_type.to_owned())), true)
        }
    };
    let answer = connection::ask(|client| client.session(request.clone(), None)?.wait()).map_err(|failure| {
        if is_current {
            failure.with_next_step_if_unknown_session(
                "That is the session that this runs in. Its folder may not be a source, which `lustrum status` shows, or \
                 its first message may not be written yet.",
            )
        } else {
            failure
        }
    })?;
    if let Some(warning) = unsynced_warning(answer.value.is_synced) {
        output::warn(warning);
    }
    let session = Session::new(answer.value, answer.freshness.is_importing, limit as usize);
    if format == Format::Json {
        output::json("session", &session)
    } else {
        output::print(&blocks(&session, dates::local_zone()), format)
    }
}

pub fn unsynced_warning(is_synced: Option<bool>) -> Option<&'static str> {
    (is_synced == Some(false))
        .then_some("the latest calls may be missing, because the session couldn't be read again in time")
}

pub fn request(id: String, agent_type: Option<String>) -> SessionRequest {
    SessionRequest {
        id,
        agent_type,
        sync: true,
    }
}

/// `command` is what the ID follows on the command line.
pub fn no_session(message: &str, command: &str) -> Failure {
    let variables: Vec<_> = agents::session_variables().collect();
    let wsl: Vec<_> = variables
        .iter()
        .map(|variable| format!("`lustrum.exe {command} \"${variable}\"`"))
        .collect();
    Failure::invalid(
        message,
        format!(
            "Give one: `lustrum {command} ID`. Inside WSL, {} isn't handed to lustrum.exe, so run {}.",
            variables.join(" or "),
            wsl.join(" or ")
        ),
    )
}

fn title_line(title: Option<&str>) -> String {
    let Some(title) = title else {
        return "title: (none)".to_owned();
    };
    format!("title: {}", shortened(title))
}

/// A title as far as a line has room for it.
pub fn shortened(title: &str) -> Cow<'_, str> {
    match title.char_indices().nth(LONGEST_TITLE) {
        Some((end, _)) => format!("{}...", &title[..end]).into(),
        None => title.into(),
    }
}

fn blocks(session: &Session, zone: &dates::LocalZone) -> Vec<Block> {
    let plain = |line: String| Block::Line(Tone::Plain, line);
    let LocalTimes { started, ended } = LocalTimes::of(session, &zone.zone);
    let project = session
        .project
        .as_ref()
        .map_or_else(|| "no known project".to_owned(), Project::label);
    let mut blocks = vec![
        Block::Line(Tone::Heading, title_line(session.title.as_deref())),
        plain(format!("session {}, {project}", session.id)),
        plain(format!("{started} to {ended} ({})", zone.name)),
    ];
    if session.is_importing {
        blocks.push(output::importing_warning());
    }
    let spent = &session.spent;
    blocks.push(plain(format!(
        "cost {}, API-equivalent",
        spent.cost_nanodollars.map_or_else(|| "-".to_owned(), format::money)
    )));
    if let Some(difference) = session.unattributed_nanodollars.filter(|difference| *difference != 0) {
        let relation = if difference > 0 { "more" } else { "less" };
        blocks.push(plain(format!(
            "the agent itself recorded {} {relation} than the calls on record add up to",
            format::money(difference.unsigned_abs())
        )));
    }
    if spent.unpriced_tokens > 0 {
        blocks.push(spent::unpriced_warning(
            spent.unpriced_tokens,
            session.omitted_unpriced_tokens,
        ));
    }
    blocks.push(plain(format!(
        "tokens: {} input, {} output, {} cache read, {} cache write 5m, {} cache write 1h, cache hit rate {}",
        format::count(spent.input_tokens),
        format::count(spent.output_tokens),
        format::count(spent.cache_read_tokens),
        format::count(spent.cache_write_5m_tokens),
        format::count(spent.cache_write_1h_tokens),
        format::percentage(spent.cache_hit_rate),
    )));
    let context = session.context_tokens.map_or_else(|| "-".to_owned(), format::count);
    blocks.push(plain(format!(
        "context size {context}, active {}, subagents {} combined",
        format::duration(session.active_ms),
        format::duration(session.combined_subagent_ms)
    )));
    let mut calls = format!(
        "tool calls: {}, of which {} failed",
        format::exact_count(session.tool_calls),
        format::exact_count(session.failed_tool_calls)
    );
    if session.denied_tool_calls > 0 {
        calls = format!("{calls} and {} denied", format::exact_count(session.denied_tool_calls));
    }
    blocks.push(plain(calls));
    call_blocks(session, &zone.zone, &mut blocks);
    if session.has_subagents {
        blocks.push(thread_table(session));
    }
    blocks.extend(session.findings.blocks(&zone.zone));
    blocks
}

struct LocalTimes {
    started: String,
    ended: String,
}

impl LocalTimes {
    fn of(session: &Session, zone: &TimeZone) -> Self {
        Self {
            started: dates::local(session.started, zone, LONG_TIME),
            ended: dates::local(session.ended, zone, LONG_TIME),
        }
    }
}

fn call_blocks(session: &Session, zone: &TimeZone, blocks: &mut Vec<Block>) {
    let lists = [
        ("slowest", "time", &session.slowest_tool_calls),
        ("largest results", "size", &session.largest_tool_calls),
    ];
    let mut is_marked = false;
    for (title, amount, calls) in lists {
        if calls.is_empty() {
            continue;
        }
        let is_time = amount == "time";
        let row_of = |call: &Call| {
            let shown = if is_time {
                let mark = if call.may_include_waiting { "*" } else { "" };
                call.elapsed_ms
                    .map_or_else(|| "-".to_owned(), |time| format!("{}{mark}", format::duration(time)))
            } else {
                call.result_bytes.map_or_else(|| "-".to_owned(), format::size)
            };
            [
                shown,
                call.tool.clone(),
                call.descriptor.clone().unwrap_or_else(|| {
                    let none = if call.is_descriptor_known { "-" } else { "(not known)" };
                    none.to_owned()
                }),
                finding::thread_name(call.subagent.as_ref()),
                dates::local(Some(call.started), zone, SHORT_TIME),
            ]
            .map(|cell| (Tone::Plain, cell))
            .to_vec()
        };
        is_marked |= is_time && calls.iter().any(|call| call.may_include_waiting);
        let mut columns = vec![Column::number(amount)];
        columns.extend(["tool", "descriptor", "thread", "at"].map(Column::text));
        blocks.push(Block::Table(Table {
            title: format!("{title}, of {} tool calls", format::exact_count(session.tool_calls)),
            columns,
            rows: calls.iter().map(row_of).collect(),
            omitted: 0,
            more: More::ByLimit,
        }));
    }
    if is_marked {
        blocks.push(Block::Line(Tone::Plain, MAY_INCLUDE_WAITING.to_owned()));
    }
}

fn thread_table(session: &Session) -> Block {
    let has_unpriced = session.spent.unpriced_tokens > 0;
    let mut columns = vec![Column::text("thread"), Column::text("model")];
    columns.extend(["cost", "tokens"].map(Column::number));
    if has_unpriced {
        columns.push(Column::number("unpriced"));
    }
    columns.push(Column::number("active"));
    let row_of = |thread: &Thread| {
        let spent = &thread.spent;
        let mut cells = vec![
            finding::thread_name(thread.subagent.as_ref()),
            thread.model.clone().unwrap_or_else(|| "(unknown)".to_owned()),
            spent.cost_nanodollars.map_or_else(|| "-".to_owned(), format::money),
            format::count(spent.total_tokens),
        ];
        if has_unpriced {
            cells.push(format::count(spent.unpriced_tokens));
        }
        cells.push(format::duration(thread.active_ms));
        cells.into_iter().map(|cell| (Tone::Plain, cell)).collect()
    };
    Block::Table(Table {
        title: "by subagent".to_owned(),
        columns,
        rows: session.threads.items.iter().map(row_of).collect(),
        omitted: session.threads.omitted(),
        more: More::ByLimit,
    })
}

#[cfg(test)]
mod tests {
    use lustrum_model::{
        Cost, FirstOf, Outcome, SessionDetail, SessionKey, SessionRow, ThreadDetail, ThreadId, Tokens, Tool,
        ToolCallDetail, ToolKind, ToolRow, ToolTotals, Usage,
    };

    use super::*;

    fn call(id: &str, tool: &str, seconds: Option<i64>, outcome: Option<Outcome>) -> ToolCallDetail {
        ToolCallDetail {
            id: id.to_owned(),
            tool: tool.to_owned(),
            descriptor: None,
            started_at: 0,
            has_exact_start: true,
            ended_at: seconds.map(|seconds| seconds * 1000),
            outcome,
            input_bytes: None,
            result_bytes: None,
        }
    }

    fn tool(name: &str, kind: ToolKind) -> ToolRow {
        ToolRow {
            tool: Tool {
                name: name.to_owned(),
                kind,
                mcp_server: None,
            },
            totals: ToolTotals::ZERO,
        }
    }

    fn thread(thread: ThreadId, cost: Option<u64>, tool_calls: Vec<ToolCallDetail>) -> ThreadDetail {
        let usage = Usage {
            cost: Cost {
                nanodollars: cost,
                unpriced_tokens: 0,
            },
            tokens: Tokens::default(),
        };
        ThreadDetail {
            thread,
            subagent_type: None,
            model: None,
            effort: None,
            depth: None,
            parent: None,
            spawning_tool_call: None,
            started_at: None,
            ended_at: None,
            active_ms: 0,
            worked: Vec::new(),
            usage,
            usage_with_subagents: usage,
            context_tokens: None,
            turns: Vec::new(),
            tool_calls,
            unlisted_tool_calls: 0,
            compactions: Vec::new(),
            context_over_time: Vec::new(),
        }
    }

    fn detail(threads: Vec<ThreadDetail>) -> SessionDetail {
        SessionDetail {
            summary: SessionRow {
                session: SessionKey {
                    agent_type: "made-up".to_owned(),
                    id: "session".to_owned(),
                },
                title: None,
                project: None,
                started_at: None,
                branches: Vec::new(),
                active_ms: 0,
                usage: Usage::ZERO,
                tool_calls: 30,
                failed_tool_calls: 0,
                subagents: 0,
            },
            is_synced: Some(true),
            ended_at: None,
            client_version: None,
            transcript: None,
            context_tokens: None,
            combined_subagent_ms: 0,
            unattributed_nanodollars: None,
            tools: vec![
                tool("Ask", ToolKind::Question),
                tool("Agent", ToolKind::Subagent),
                tool("Bash", ToolKind::Shell),
            ],
            threads,
            findings: FirstOf {
                total: 0,
                first: Vec::new(),
            },
        }
    }

    fn shown(detail: SessionDetail) -> impl Iterator<Item = Block> {
        let zone = dates::LocalZone {
            zone: TimeZone::UTC,
            name: "UTC".to_owned(),
        };
        blocks(&Session::new(detail, false, 10), &zone).into_iter()
    }

    fn tables(detail: SessionDetail) -> Vec<Table> {
        let tables = shown(detail).filter_map(|block| match block {
            Block::Table(table) => Some(table),
            Block::Line(..) => None,
        });
        tables.collect()
    }

    fn lines(detail: SessionDetail) -> Vec<String> {
        shown(detail)
            .filter_map(|block| match block {
                Block::Line(_, line) => Some(line),
                Block::Table(_) => None,
            })
            .collect()
    }

    #[test]
    fn only_calls_that_ran_and_waited_for_nobody_are_among_the_slowest_five() {
        let ran = Some(Outcome::Succeeded);
        let mut calls = vec![
            call("question", "Ask", Some(900), ran),
            call("subagent", "Agent", Some(800), ran),
            call("denied", "Bash", Some(700), Some(Outcome::Denied)),
            call("unfinished", "Bash", None, None),
            call("failed", "Bash", Some(10), Some(Outcome::Failed)),
        ];
        for seconds in 1..=6 {
            calls.push(call(&format!("ran {seconds}"), "Bash", Some(seconds), ran));
        }

        let session = Session::new(detail(vec![thread(ThreadId::Main, None, calls)]), false, 10);

        let slowest: Vec<_> = session.slowest_tool_calls.iter().map(|call| call.id.as_str()).collect();
        assert_eq!(slowest, ["failed", "ran 6", "ran 5", "ran 4", "ran 3"]);
    }

    #[test]
    fn only_calls_that_ran_are_among_the_largest_and_those_denied_are_counted() {
        let sized = |id, outcome, bytes| ToolCallDetail {
            result_bytes: Some(bytes),
            ..call(id, "Bash", Some(1), outcome)
        };
        let calls = vec![
            sized("denied", Some(Outcome::Denied), 900),
            sized("unfinished", None, 800),
            sized("failed", Some(Outcome::Failed), 10),
            sized("succeeded", Some(Outcome::Succeeded), 20),
        ];
        let mut detail = detail(vec![thread(ThreadId::Main, None, calls)]);
        detail.tools.iter_mut().for_each(|row| row.totals.denied = 1);

        let session = Session::new(detail.clone(), false, 10);

        let largest: Vec<_> = session.largest_tool_calls.iter().map(|call| call.id.as_str()).collect();
        assert_eq!(largest, ["succeeded", "failed"]);
        assert!(lines(detail).contains(&"tool calls: 30, of which 0 failed and 3 denied".to_owned()));
    }

    #[test]
    fn a_descriptor_that_is_the_shells_name_is_told_from_none() {
        let calls = [None, Some("Bash"), Some("cargo build")]
            .into_iter()
            .enumerate()
            .map(|(index, descriptor)| ToolCallDetail {
                descriptor: descriptor.map(str::to_owned),
                ..call(&index.to_string(), "Bash", Some(1), Some(Outcome::Succeeded))
            });
        let detail = detail(vec![thread(ThreadId::Main, None, calls.collect())]);

        let table = tables(detail).into_iter().next().unwrap();
        let descriptors: Vec<_> = table
            .rows
            .iter()
            .filter_map(|row| row.get(2))
            .map(|(_, cell)| cell)
            .collect();

        assert_eq!(descriptors, ["-", "(not known)", "cargo build"]);
    }

    #[test]
    fn a_command_that_is_not_known_is_told_from_none_in_json() {
        let ran = Some(Outcome::Succeeded);
        let calls = [None, Some("Bash"), Some("cargo build")]
            .into_iter()
            .enumerate()
            .map(|(index, descriptor)| ToolCallDetail {
                descriptor: descriptor.map(str::to_owned),
                ..call(&index.to_string(), "Bash", Some(1), ran)
            });
        let session = Session::new(detail(vec![thread(ThreadId::Main, None, calls.collect())]), false, 10);

        let said: Vec<_> = session
            .slowest_tool_calls
            .iter()
            .map(|call| (call.descriptor.as_deref(), call.is_descriptor_known))
            .collect();

        assert_eq!(said, [(None, true), (None, false), (Some("cargo build"), true)]);
    }

    #[test]
    fn a_subagent_has_its_table_even_if_the_main_thread_is_not_there_or_shown() {
        let subagent = || thread(ThreadId::Subagent("a1".to_owned()), None, Vec::new());
        let has_table = |threads| tables(detail(threads)).iter().any(|table| table.title == "by subagent");

        assert!(has_table(vec![subagent()]));
        assert!(has_table(vec![thread(ThreadId::Main, None, Vec::new()), subagent()]));
        assert!(!has_table(vec![thread(ThreadId::Main, None, Vec::new())]));
    }

    #[test]
    fn a_long_title_is_cut_between_characters() {
        let long = "\u{e9}".repeat(101);

        assert_eq!(title_line(Some(&long)), format!("title: {}...", "\u{e9}".repeat(100)));
        assert_eq!(
            title_line(Some(&"a".repeat(100))),
            format!("title: {}", "a".repeat(100))
        );
        assert_eq!(title_line(None), "title: (none)");
    }

    #[test]
    fn the_main_thread_comes_first_and_then_the_most_costly() {
        let subagent = |id: &str, cost| thread(ThreadId::Subagent(id.to_owned()), cost, Vec::new());
        let threads = vec![
            thread(ThreadId::Main, Some(1), Vec::new()),
            subagent("unknown", None),
            subagent("cheap", Some(2)),
            subagent("dear", Some(3)),
        ];

        let session = Session::new(detail(threads), false, 10);

        let order: Vec<_> = session
            .threads
            .items
            .iter()
            .map(|thread| thread.subagent.as_ref().map(|subagent| subagent.id.as_str()))
            .collect();
        assert_eq!(order, [None, Some("dear"), Some("cheap"), Some("unknown")]);
    }

    #[test]
    fn what_the_agent_recorded_beyond_the_calls_is_said_only_if_it_is_known() {
        let said = |unattributed| {
            let mut detail = detail(Vec::new());
            detail.unattributed_nanodollars = unattributed;
            let lines = lines(detail).into_iter();
            lines
                .filter(|line| line.starts_with("the agent itself"))
                .collect::<Vec<_>>()
        };

        let sentence = |amount| format!("the agent itself recorded {amount} than the calls on record add up to");
        assert_eq!(said(Some(1_500_000_000)), [sentence("$1.50 more")]);
        assert_eq!(said(Some(-20_000_000)), [sentence("$0.02 less")]);
        assert!(said(Some(0)).is_empty() && said(None).is_empty());
    }

    #[test]
    fn a_session_that_could_not_be_read_again_is_warned_about() {
        assert!(unsynced_warning(Some(false)).is_some());
        assert_eq!(unsynced_warning(Some(true)), None);
        assert_eq!(unsynced_warning(None), None);
    }

    #[test]
    fn tokens_without_a_price_have_a_column_and_a_warning_only_if_there_are_any() {
        for (unpriced_tokens, are_said) in [(0, false), (300, true)] {
            let mut detail = detail(vec![thread(ThreadId::Subagent("a1".to_owned()), None, Vec::new())]);
            detail.summary.usage.cost.unpriced_tokens = unpriced_tokens;

            let is_warned_of = lines(detail.clone()).iter().any(|line| line.contains("no known price"));
            let table = tables(detail).pop().unwrap();

            assert_eq!(is_warned_of, are_said);
            assert_eq!(table.columns.contains(&Column::number("unpriced")), are_said);
            assert!(table.rows.iter().all(|row| row.len() == table.columns.len()));
        }
    }

    #[test]
    fn the_mark_of_a_time_is_explained_only_if_there_is_one() {
        for has_exact_start in [true, false] {
            let call = ToolCallDetail {
                has_exact_start,
                result_bytes: Some(10),
                ..call("one", "Bash", Some(1), Some(Outcome::Succeeded))
            };
            let detail = detail(vec![thread(ThreadId::Main, None, vec![call])]);

            let is_explained = lines(detail.clone()).iter().any(|line| line == MAY_INCLUDE_WAITING);
            let slowest = tables(detail).into_iter().next().unwrap();

            assert_eq!(is_explained, !has_exact_start);
            assert_eq!(slowest.rows[0][0].1.ends_with('*'), !has_exact_start);
        }
    }
}
