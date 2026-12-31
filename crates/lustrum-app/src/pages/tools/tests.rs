use std::time::Duration;

use gpui_kit::{
    Bounds, InputEvent, Pixels, Role, ScrollDelta, ScrollEvent, TestAppContext, point, px,
    test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt},
};
use jiff::{ToSpan, tz::TimeZone};
use lustrum_model::{
    BucketSize, CallList, DateRange, DescriptorChoice, DescriptorOrder, DescriptorRow, Dimension, Direction, FirstOf,
    ListedCall, NamedSession, NamedSubagent, Outcome, Period, Report, ReportRequest, ResultSizes, SessionKey, ThreadId,
    Timestamp, Tool, ToolBucket, ToolDetail, ToolKind, ToolReport, ToolRequest, ToolRow, ToolSeries, ToolTime,
    ToolTotals,
};
use lustrum_protocol::{Answer, Request, RequestError};

use super::WIDTH_OF_TABLE;
use crate::{
    data::{Dates, Slice, stand_in::as_of},
    navigation::{Page, ToolColumn, ToolsOpening, Way},
    test_app::App,
    timeline::{Selection, made_up},
    ui::{
        ActiveColours, GAP_BEFORE_NUMBER,
        size::{self, TABLE_ROW_HEIGHT},
    },
};

const LONG_NAME: &str = "mcp__plugin_playwright_playwright__browser_network_requests";

fn totals(succeeded: u64, failed: u64, denied: u64, exactly_timed_calls: u64, p50_ms: u64) -> ToolTotals {
    let finished = succeeded + failed;
    let exact = (exactly_timed_calls > 0).then_some(p50_ms / 2);
    ToolTotals {
        calls: finished + denied,
        succeeded,
        failed,
        denied,
        time: (finished > 0).then_some(ToolTime {
            total_ms: p50_ms * finished,
            p50_ms,
            p95_ms: p50_ms * 3,
            exactly_timed_calls,
            exact_p50_ms: exact,
            exact_p95_ms: exact,
        }),
        results: (finished > 0).then_some(ResultSizes {
            total_bytes: 1000 * finished,
            largest_bytes: 9000,
        }),
    }
}

fn row(name: &str, kind: ToolKind, totals: ToolTotals) -> ToolRow {
    let server = name.strip_prefix("mcp__").and_then(|name| name.split_once("__"));
    ToolRow {
        tool: Tool {
            name: name.to_owned(),
            kind,
            mcp_server: server.map(|(server, _)| server.to_owned()),
        },
        totals,
    }
}

fn tool_called(name: &str) -> Tool {
    let made = Made::default().tools.into_iter().map(|row| row.tool);
    let mut made = made.filter(|tool| tool.name == name);
    made.next()
        .unwrap_or_else(|| row(name, ToolKind::Other, ToolTotals::ZERO).tool)
}

/// What the service knows of. The most called tool is first, as it answers.
#[derive(Clone)]
struct Made {
    tools: Vec<ToolRow>,
    /// Of the shell, which nothing else has.
    commands: Vec<(Option<String>, ToolTotals)>,
    commands_in_all: Option<u64>,
    /// How many there are of each list before those that it always has.
    new_calls: u64,
    results_without_size: u64,
}

impl Default for Made {
    fn default() -> Self {
        let command = |name: &str, totals| (Some(name.to_owned()), totals);
        Self {
            tools: vec![
                row("Bash", ToolKind::Shell, totals(150, 40, 10, 30, 2000)),
                row("Read", ToolKind::FileRead, totals(50, 0, 0, 0, 30)),
                row(LONG_NAME, ToolKind::Mcp, totals(4, 1, 0, 5, 900)),
                row("Glob", ToolKind::Search, totals(0, 0, 2, 0, 0)),
            ],
            commands: vec![
                command("cargo test", totals(90, 38, 0, 20, 9000)),
                command("Bash", totals(40, 2, 0, 10, 700)),
                command("git push", totals(0, 0, 10, 0, 0)),
                (None, totals(20, 0, 0, 0, 50)),
            ],
            commands_in_all: None,
            new_calls: 0,
            results_without_size: 2,
        }
    }
}

impl Made {
    fn without(mut self, tool: &str) -> Self {
        self.tools.retain(|row| row.tool.name != tool);
        self
    }

    fn and_others(mut self, count: u64) -> Self {
        let others = (0..count).map(|number| row(&format!("Tool {number}"), ToolKind::Other, totals(1, 0, 0, 0, 10)));
        self.tools.extend(others);
        self
    }

    fn with_commands(count: u64) -> Self {
        let command = |number: u64| (Some(format!("command {number}")), totals(200 - number, 0, 0, 0, 1000));
        Self {
            commands: (0..count.min(100)).map(command).collect(),
            commands_in_all: Some(count),
            ..Self::default()
        }
    }

    fn report(&self) -> ToolReport {
        ToolReport {
            period: Some(a_month()),
            total: ToolTotals::ZERO,
            rows: self.tools.clone(),
        }
    }

    fn detail(&self, request: &ToolRequest) -> ToolDetail {
        let whole = self.tools.iter().find(|row| row.tool.name == request.name);
        let commands: Vec<_> = match whole {
            Some(row) if row.tool.kind == ToolKind::Shell => self.commands.clone(),
            Some(row) => vec![(None, row.totals)],
            None => Vec::new(),
        };
        let chosen = |descriptor: Option<&str>| {
            let found = commands.iter().find(|(name, _)| name.as_deref() == descriptor);
            found.map(|(_, totals)| *totals)
        };
        let totals = match &request.descriptor {
            DescriptorChoice::Any => whole.map(|row| row.totals),
            DescriptorChoice::Without => chosen(None),
            DescriptorChoice::Only(descriptor) => chosen(Some(descriptor)),
        };
        let totals = totals.unwrap_or(ToolTotals::ZERO);
        let dates = request.filter.dates;
        let (first, last) = dates.first.zip(dates.last).unwrap_or((a_month().first, a_month().last));
        let days: Vec<_> = first.series(1.day()).take_while(|day| *day <= last).collect();
        let zone = TimeZone::get(&request.filter.time_zone).unwrap();
        let on_the_last_day = |place| {
            if place + 1 == days.len() {
                totals
            } else {
                ToolTotals::ZERO
            }
        };
        let buckets = days.iter().enumerate().map(|(place, day)| ToolBucket {
            starts_at: zone.to_timestamp(day.at(0, 0, 0, 0)).unwrap().as_millisecond(),
            totals: on_the_last_day(place),
        });
        let mut calls = calls(request, &totals, self.results_without_size);
        if let Some(first) = calls.first.first().cloned() {
            let new = (1..=self.new_calls).rev().map(|number| ListedCall {
                id: format!("new-{number}"),
                started_at: first.started_at - number as i64 * 60_000,
                ..first.clone()
            });
            calls.first.splice(0..0, new);
            calls.first.truncate(100);
            calls.total += self.new_calls;
        }
        let descriptors = commands.iter().map(|(descriptor, totals)| DescriptorRow {
            descriptor: descriptor.clone(),
            totals: *totals,
        });
        let mut descriptors = FirstOf::new(descriptors.collect::<Vec<_>>().into_iter());
        if let Some(total) = self.commands_in_all.filter(|_| descriptors.total > 1) {
            descriptors.total = total;
        }
        ToolDetail {
            period: Some(Period { first, last }),
            totals,
            over_time: ToolSeries {
                bucket_size: BucketSize::Day,
                buckets: buckets.collect(),
            },
            descriptors,
            sessions: sessions(&calls.first),
            calls,
        }
    }
}

fn a_month() -> Period {
    Period {
        first: "2026-11-30".parse().unwrap(),
        last: "2026-12-29".parse().unwrap(),
    }
}

/// 22 December 2026, 14:00 in London.
const START: Timestamp = made_up::AFTERNOON;

/// Every third is of a subagent, every fourth had no exact start, and every fifth that needn't have failed did.
fn calls(request: &ToolRequest, totals: &ToolTotals, results_without_size: u64) -> FirstOf<ListedCall> {
    let finished = totals.succeeded + totals.failed;
    let total = match request.calls {
        CallList::Slowest => finished,
        CallList::Failed => totals.failed,
        CallList::Denied => totals.denied,
        CallList::LargestResults => finished.saturating_sub(results_without_size),
    };
    let call = |place: u64| {
        let outcome = match request.calls {
            CallList::Failed => Outcome::Failed,
            CallList::Denied => Outcome::Denied,
            _ if totals.failed > 0 && place % 5 == 4 => Outcome::Failed,
            _ => Outcome::Succeeded,
        };
        ListedCall {
            session: session(place % 2),
            thread: if place % 3 == 2 {
                ThreadId::Subagent("one".to_owned())
            } else {
                ThreadId::Main
            },
            id: format!("call-{place}"),
            descriptor: match &request.descriptor {
                DescriptorChoice::Only(descriptor) => Some(descriptor.clone()),
                DescriptorChoice::Any if request.name == "Bash" => {
                    Some(if place == 1 { "Bash" } else { "cargo test" }.to_owned())
                }
                DescriptorChoice::Any | DescriptorChoice::Without => None,
            },
            started_at: START + place as i64 * 60_000,
            outcome,
            elapsed_ms: outcome.has_run().then_some(300_000 - place * 1000),
            has_exact_start: place % 4 != 3,
            result_bytes: outcome.has_run().then_some(90_000 - place * 100),
        }
    };
    let listed: Vec<_> = (0..total.min(100)).map(call).collect();
    FirstOf { total, first: listed }
}

fn session(number: u64) -> SessionKey {
    SessionKey {
        agent_type: "claude-code".to_owned(),
        id: format!("session-{number}"),
    }
}

fn sessions(calls: &[ListedCall]) -> Vec<NamedSession> {
    let named = [0, 1].map(|number| NamedSession {
        session: session(number),
        title: (number == 0).then(|| "Prune the pear trees".to_owned()),
        project: None,
        subagents: vec![NamedSubagent {
            id: "one".to_owned(),
            subagent_type: Some("Explore".to_owned()),
        }],
    });
    let is_listed = |named: &NamedSession| calls.iter().any(|call| call.session == named.session);
    named.into_iter().filter(is_listed).collect()
}

/// Answers all that is asked of tools, also what is only asked because of an answer. Says what was asked of one tool.
fn serve_at(app: &mut App, made: &Made, changed_at: i64) -> Vec<ToolRequest> {
    let mut asked_of_one = Vec::new();
    loop {
        let wanted = |request: &Request| {
            matches!(
                request,
                Request::Tool(_)
                    | Request::Report(ReportRequest {
                        by: Dimension::Tool,
                        ..
                    })
            )
        };
        let asked = app.service.take(wanted);
        if asked.is_empty() {
            return asked_of_one;
        }
        for asked in asked {
            let answer = match &asked.request {
                Request::Tool(request) => {
                    asked_of_one.push(request.clone());
                    Answer::Tool(Box::new(made.detail(request)))
                }
                _ => Answer::Report(Report::Tools(made.report())),
            };
            asked.answer(answer, as_of(changed_at));
        }
        app.draw();
    }
}

fn serve(app: &mut App, made: &Made) -> Vec<ToolRequest> {
    serve_at(app, made, 0)
}

/// After news, and the longest rest that the last answer can lead to.
fn renew(app: &mut App, made: &Made, changed_at: i64) {
    app.service.tell(as_of(changed_at));
    app.pass(Duration::from_secs(11));
    serve_at(app, made, changed_at);
}

async fn open(made: &Made, cx: &mut TestAppContext) -> App {
    let mut app = App::open(cx).await;
    resize(&mut app, 1360.);
    let navigation = app.navigation();
    navigation.update(&mut app.cx, |navigation, cx| navigation.open_page(Page::Tools, cx));
    app.draw();
    serve(&mut app, made);
    app
}

fn resize(app: &mut App, width: f32) {
    app.cx.simulate_resize(gpui_kit::size(px(width), px(960.)));
    app.draw();
    app.draw();
}

fn open_with(app: &mut App, opening: ToolsOpening) {
    let navigation = app.navigation();
    navigation.update(&mut app.cx, |navigation, cx| navigation.open_tools(opening, cx));
    app.draw();
}

fn find(app: &mut App, start: &str) -> Option<ElementSnapshot> {
    app.cx.update(|window, _| {
        let elements = window.elements();
        let is_wanted = |element: &&ElementSnapshot| element.label().is_some_and(|name| name.starts_with(start));
        elements.iter().find(is_wanted).cloned()
    })
}

#[track_caller]
fn click(app: &mut App, start: &str) {
    let element = find(app, start).unwrap_or_else(|| panic!("nothing is called {start}"));
    let centre = element.bounds().center();
    app.cx.update(|window, cx| window.drag(centre, centre, cx));
    app.draw();
}

fn headings(app: &mut App) -> Vec<String> {
    app.names_of(Role::Heading, |_| true)
}

/// The names of the rows of a table, without their numbers.
fn rows_of(app: &mut App, table: &str) -> Vec<String> {
    let path = format!("\"{table}\"");
    let names = app.names_of(Role::Row, |row| format!("{:?}", row.path()).contains(&path));
    let first = |name: String| name.split(". ").next().unwrap_or_default().to_owned();
    names.into_iter().filter(|name| !name.is_empty()).map(first).collect()
}

fn selected(app: &mut App) -> Vec<String> {
    let rows = app.names_of(Role::Row, |row| row.selected() == Some(true));
    let first = |name: String| name.split(". ").next().unwrap_or_default().to_owned();
    rows.into_iter().map(first).collect()
}

fn choose_dates(app: &mut App, dates: Dates) {
    app.data.filter.clone().update(&mut app.cx, |filter, cx| {
        filter.change(|chosen| chosen.dates = dates, cx)
    });
    app.draw();
}

/// The part of the window below the top bar.
fn is_in_view(app: &mut App, start: &str) -> bool {
    let bounds = top_and_bottom(app, start);
    bounds.0 >= px(77.) && bounds.1 <= px(960.)
}

#[track_caller]
fn top_and_bottom(app: &mut App, start: &str) -> (Pixels, Pixels) {
    let element = find(app, start).unwrap_or_else(|| panic!("nothing is called {start}"));
    (element.bounds().top(), element.bounds().bottom())
}

/// Over the heading of the page, where the pointer is on no row.
fn scroll(app: &mut App, pane: &'static str, down: f32) {
    let at = app.cx.update(|window, _| {
        let elements = window.elements();
        let is_wanted = |element: &&ElementSnapshot| format!("{:?}", element.path()).contains(&format!("\"{pane}\""));
        let left = elements.iter().find(is_wanted).map(|element| element.bounds().left());
        point(left.unwrap_or_default() - px(2.), px(500.))
    });
    app.cx.update(|window, cx| {
        window.pointer_move(at, None, cx);
        let event = ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.), px(-down))),
            ..ScrollEvent::default()
        };
        window.dispatch_event(event.to_platform_input(), cx);
    });
    app.draw();
    app.draw();
}

fn answer_session(app: &mut App) {
    let is_session = |request: &Request| matches!(request, Request::Session(_));
    let asked = app.service.take(is_session).remove(0);
    asked.answer(Answer::Session(Box::new(made_up::afternoon_page())), as_of(0));
    app.draw();
    app.draw();
}

fn is_report(request: &Request) -> bool {
    matches!(request, Request::Report(_))
}

fn status(app: &mut App) -> Vec<String> {
    app.names_of(Role::Status, |_| true)
}

#[gpui_kit::test]
async fn at_first_the_most_called_tool_is_chosen(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    resize(&mut app, 1360.);
    let navigation = app.navigation();
    navigation.update(&mut app.cx, |navigation, cx| navigation.open_page(Page::Tools, cx));
    app.draw();
    let asked = serve(&mut app, &Made::default());

    assert_eq!(asked.len(), 1);
    assert_eq!(
        (asked[0].name.as_str(), &asked[0].descriptor),
        ("Bash", &DescriptorChoice::Any)
    );
    assert_eq!(selected(&mut app), ["Bash"]);
    assert_eq!(headings(&mut app), ["Bash", "Per day", "Calls"]);
    assert!(find(&mut app, "200 calls, 40 failed, 10 denied").is_some());
    assert!(find(&mut app, "Of 30 calls that were timed exactly: p50 1.00s, p95 1.00s").is_some());
    let bash = find(&mut app, "Bash. Calls").unwrap().label().unwrap().to_owned();
    assert_eq!(
        bash,
        "Bash. Calls: 200. Failure rate: 21.1%. p50: 2.00s. p95: 6.00s. Total time: 6m 20s. Results: 190 KB"
    );
}

#[gpui_kit::test]
async fn the_failures_of_a_day_lead_to_the_top_of_the_table_whatever_it_showed_before(cx: &mut TestAppContext) {
    let made = Made::default().and_others(60);
    let mut app = open(&made, cx).await;

    for (page, day) in [(Page::Overview, "2026-12-22"), (Page::Tools, "2026-12-23")] {
        click(&mut app, "Read. ");
        serve(&mut app, &made);
        for _ in 0..2 {
            if find(&mut app, "Failure rate, sorted, lowest first").is_none() {
                click(&mut app, "Failure rate");
            }
        }
        app.cx.update(|window, cx| {
            window.scroll("by-tool", ScrollDelta::Pixels(point(px(0.), px(-400.))), cx);
        });
        app.draw();
        assert!(find(&mut app, "Failure rate, sorted").unwrap().bounds().top() < px(0.));

        let navigation = app.navigation();
        navigation.update(&mut app.cx, |navigation, cx| navigation.open_page(page, cx));
        app.draw();
        let day = day.parse().unwrap();
        choose_dates(&mut app, Dates::Between { first: day, last: day });
        open_with(
            &mut app,
            ToolsOpening::SortedBy {
                column: ToolColumn::FailureRate,
                direction: Direction::Descending,
            },
        );
        let asked = serve(&mut app, &made);

        assert_eq!(app.shown_page(), "Tools");
        let last = asked.last().expect("the tool on top is asked for");
        let the_day = DateRange {
            first: Some(day),
            last: Some(day),
        };
        assert_eq!((last.name.as_str(), last.filter.dates), ("Bash", the_day));
        let head = find(&mut app, "Failure rate, sorted, highest first").unwrap().bounds();
        assert!(head.top() > px(78.), "{head:?} from {page:?}");
        let rows = rows_of(&mut app, "by-tool");
        assert_eq!(
            rows[..2],
            ["Bash", "browser_network_requests, plugin_playwright_playwright"]
        );
        assert_eq!(rows.last().map(String::as_str), Some("Glob"), "it has no rate");
        assert_eq!(selected(&mut app), ["Bash"]);
        assert_eq!(headings(&mut app)[0], "Bash");
        assert!(app.focused().unwrap().starts_with("Bash. "), "{:?}", app.focused());
    }
}

#[gpui_kit::test]
async fn the_chosen_tool_stays_when_another_is_called_more(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    click(&mut app, "Read. ");
    assert_eq!(serve(&mut app, &Made::default())[0].name, "Read");

    let mut made = Made::default();
    made.tools[1].totals = totals(5000, 0, 0, 0, 30);
    made.tools.swap(0, 1);
    renew(&mut app, &made, 1);

    assert_eq!(rows_of(&mut app, "by-tool")[0], "Read");
    assert_eq!(selected(&mut app), ["Read"]);
    assert_eq!(headings(&mut app)[0], "Read");
    assert!(find(&mut app, "5,000 calls").is_some());
}

#[gpui_kit::test]
async fn another_tool_is_asked_for_without_the_table(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    let slate = app.cx.update(|_, cx| cx.colours().slate);
    assert!(app.paints(slate));
    click(&mut app, "Read. ");
    assert!(app.service.take(is_report).is_empty());
    assert_eq!(selected(&mut app), ["Read"]);
    assert_eq!(headings(&mut app)[0], "Bash", "until there is an answer");

    app.pass(Duration::from_millis(200));
    assert!(!app.paints(slate), "the chart is dimmed");
    let tint = app.cx.update(|_, cx| cx.colours().accent_tint);
    assert!(app.paints(tint), "the table isn't");
    serve(&mut app, &Made::default());
    assert_eq!(headings(&mut app)[0], "Read");
}

#[gpui_kit::test]
async fn another_tool_is_shown_from_its_top_but_a_command_where_it_was_chosen(cx: &mut TestAppContext) {
    let made = Made::default();
    let mut app = open(&made, cx).await;
    let top_of_tool = |app: &mut App| {
        app.cx
            .update(|window, _| window.find_all_by_role(Role::Heading)[0].bounds().top())
    };
    let top = top_of_tool(&mut app);
    scroll(&mut app, "calls", 100.);
    let scrolled = top_of_tool(&mut app);
    assert!(scrolled < top);

    click(&mut app, "cargo test. Calls");
    serve(&mut app, &made);
    assert_eq!(top_of_tool(&mut app), scrolled);

    click(&mut app, "Read. ");
    serve(&mut app, &made);
    assert_eq!(headings(&mut app)[0], "Read");
    assert_eq!(top_of_tool(&mut app), top);
}

#[gpui_kit::test]
async fn a_tool_that_the_filter_leaves_out_says_so_and_comes_back(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    app.data.filter.clone().update(&mut app.cx, |filter, cx| {
        filter.change(|chosen| chosen.models = vec![Some("claude-haiku-5-5".to_owned())], cx)
    });
    app.draw();
    serve(&mut app, &Made::default().without("Bash"));

    assert_eq!(headings(&mut app), ["Bash"]);
    assert!(selected(&mut app).is_empty());
    assert_eq!(rows_of(&mut app, "by-tool").len(), 3);
    assert!(
        status(&mut app)[0].starts_with("No call of Bash passes the filters. 30 Nov to 29 Dec 2026. Model: "),
        "{:?}",
        status(&mut app)
    );
    assert!(rows_of(&mut app, "calls").is_empty());

    app.click("Clear filters");
    serve(&mut app, &Made::default());
    assert_eq!(selected(&mut app), ["Bash"]);
    assert_eq!(headings(&mut app), ["Bash", "Per day", "Calls"]);
}

#[gpui_kit::test]
async fn a_tool_that_no_report_had_is_named_as_its_opening_says(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    resize(&mut app, 1360.);
    open_with(&mut app, ToolsOpening::Tool(tool_called(LONG_NAME)));
    let asked = serve(&mut app, &Made::default().without(LONG_NAME));
    assert_eq!(asked.len(), 1, "nothing else is chosen instead");
    assert_eq!(headings(&mut app), ["browser_network_requests"]);
    assert!(find(&mut app, "plugin_playwright_playwright").is_some());
    assert!(
        status(&mut app)[0]
            .starts_with("browser_network_requests wasn't called in these dates. No such call started from "),
        "{:?}",
        status(&mut app)
    );
    app.click("Show all time");
    let asked = serve(&mut app, &Made::default());
    assert_eq!(asked[0].filter.dates.first, None);
    assert_eq!(headings(&mut app)[0], "browser_network_requests");
    assert_eq!(
        selected(&mut app),
        ["browser_network_requests, plugin_playwright_playwright"]
    );
}

#[gpui_kit::test]
async fn the_table_says_what_a_tool_is_even_if_its_numbers_came_first(cx: &mut TestAppContext) {
    let made = Made::default();
    let mut app = App::open(cx).await;
    resize(&mut app, 1360.);
    let shell = tool_called("Bash");
    open_with(
        &mut app,
        ToolsOpening::Tool(Tool {
            kind: ToolKind::Other,
            ..shell
        }),
    );
    let asked = app
        .service
        .take(|request| matches!(request, Request::Tool(_)))
        .remove(0);
    let Request::Tool(request) = &asked.request else {
        unreachable!()
    };
    let detail = made.detail(request);
    asked.answer(Answer::Tool(Box::new(detail)), as_of(0));
    app.draw();
    serve(&mut app, &made);
    assert_eq!(rows_of(&mut app, "descriptors")[3], "No command recorded");
}

#[gpui_kit::test]
async fn without_any_tool_the_page_offers_other_dates(cx: &mut TestAppContext) {
    let nothing = Made {
        tools: Vec::new(),
        ..Made::default()
    };
    let mut app = open(&nothing, cx).await;
    assert_eq!(
        status(&mut app),
        ["No tool was called in these dates. No call started from 30 Nov to 29 Dec 2026."]
    );
    app.click("Show all time");
    serve(&mut app, &nothing);
    assert_eq!(
        status(&mut app),
        ["No tool was called. No tool call has been recorded."]
    );

    choose_dates(&mut app, Dates::default());
    serve(&mut app, &Made::default());
    assert_eq!(selected(&mut app), ["Bash"]);
}

#[gpui_kit::test]
async fn a_descriptor_narrows_the_trend_and_the_calls_and_the_name_leads_back(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    assert_eq!(
        rows_of(&mut app, "descriptors"),
        ["cargo test", "Command not known", "git push", "No command recorded"]
    );
    assert!(
        find(&mut app, "The first 4 of 4").is_none(),
        "none is missing from the list"
    );
    let name = |app: &mut App| app.cx.update(|window, _| window.find("tool-name").bounds().center());
    let name_of_whole = name(&mut app);
    click(&mut app, "cargo test. Calls");
    let asked = serve(&mut app, &Made::default());
    assert_eq!(name(&mut app), name_of_whole);
    assert_eq!(asked[0].descriptor, DescriptorChoice::Only("cargo test".to_owned()));
    assert_eq!(selected(&mut app), ["Bash", "cargo test"]);
    assert_eq!(headings(&mut app), ["cargo test", "Per day", "Calls"]);
    assert!(find(&mut app, "Calls of cargo test per day").is_some());
    assert_eq!(rows_of(&mut app, "descriptors").len(), 4);

    app.tab_to("All calls of Bash");
    app.press("enter");
    let asked = serve(&mut app, &Made::default());
    assert_eq!(asked[0].descriptor, DescriptorChoice::Any);
    assert_eq!(app.focused().as_deref(), Some("Bash"), "the focus stays on the name");
    assert_eq!(selected(&mut app), ["Bash"]);
}

#[gpui_kit::test]
async fn a_descriptor_stays_chosen_in_its_list_until_the_next_tool_has_an_answer(cx: &mut TestAppContext) {
    let made = Made::default();
    let mut app = open(&made, cx).await;
    click(&mut app, "cargo test. Calls");
    serve(&mut app, &made);
    let of_another_shell = ToolsOpening::Descriptor {
        tool: row("PowerShell", ToolKind::Shell, ToolTotals::ZERO).tool,
        descriptor: Some("git push".to_owned()),
    };
    open_with(&mut app, of_another_shell);
    assert_eq!(headings(&mut app)[0], "cargo test");
    assert_eq!(selected(&mut app), ["cargo test"]);
}

#[gpui_kit::test]
async fn the_colour_of_failures_is_explained_above_the_bars_that_have_any(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    let is_explained = |app: &mut App| {
        app.cx.update(|window, cx| {
            let headings = window.find_all_by_role(Role::Heading);
            let line = headings.iter().find(|heading| heading.label() == Some("Per day"));
            let line = line.unwrap().bounds();
            let (scale, colour) = (window.scale_factor(), cx.colours().failure_mark);
            window.painted_quads().iter().any(|quad| {
                let middle = px((quad.bounds.origin.y.0 + quad.bounds.size.height.0 / 2.) / scale);
                quad.background == colour.into() && middle > line.top() && middle < line.bottom()
            })
        })
    };
    assert!(is_explained(&mut app));
    click(&mut app, "Read. ");
    serve(&mut app, &Made::default());
    assert!(!is_explained(&mut app));
    click(&mut app, "Bash. ");
    serve(&mut app, &Made::default());
    click(&mut app, "p95 time");
    assert!(!is_explained(&mut app));
}

#[gpui_kit::test]
async fn escape_lets_go_of_a_descriptor_but_not_of_the_tool(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    resize(&mut app, 1360.);
    let without = ToolsOpening::Descriptor {
        tool: tool_called("Bash"),
        descriptor: None,
    };
    open_with(&mut app, without);
    let asked = serve(&mut app, &Made::default());
    assert_eq!(asked[0].descriptor, DescriptorChoice::Without);
    assert_eq!(headings(&mut app)[0], "No command recorded");
    assert!(find(&mut app, "Calls of Bash (no command recorded) per day").is_some());

    app.press("escape");
    assert_eq!(serve(&mut app, &Made::default())[0].descriptor, DescriptorChoice::Any);
    app.press("escape");
    assert!(app.service.is_asked_nothing());
    assert_eq!(
        (app.shown_page().as_str(), &*selected(&mut app)),
        ("Tools", &["Bash".to_owned()][..])
    );
}

#[gpui_kit::test]
async fn a_descriptor_that_the_filter_leaves_out_leaves_the_others_to_choose(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    click(&mut app, "Command not known. Calls");
    serve(&mut app, &Made::default());
    let mut made = Made::default();
    made.commands.remove(1);
    choose_dates(&mut app, Dates::LastDays(7));
    serve(&mut app, &made);

    assert_eq!(headings(&mut app), ["Command not known"]);
    let said = status(&mut app);
    assert!(
        said[0].starts_with("Bash (command not known) wasn't called in these dates. "),
        "{said:?}"
    );
    assert_eq!(
        rows_of(&mut app, "descriptors"),
        ["cargo test", "git push", "No command recorded"]
    );
    app.click("Show the last 30 days");
    serve(&mut app, &Made::default());
    assert_eq!(selected(&mut app), ["Bash", "Command not known"]);
}

#[gpui_kit::test]
async fn the_service_sorts_the_descriptors_and_the_heads_say_how(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    let heads = |app: &mut App| {
        let heads = app.names_of(Role::ColumnHeader, |head| {
            format!("{:?}", head.path()).contains("\"descriptors\"")
        });
        heads
            .into_iter()
            .filter(|head| head.contains("sorted"))
            .collect::<Vec<_>>()
    };
    assert_eq!(heads(&mut app), ["Total time, sorted, longest first"]);
    // From the switch above the trend over the trend itself.
    app.tab_to("Calls");
    app.press("tab");
    app.press("tab");
    assert_eq!(app.focused().as_deref(), Some("Calls"));
    app.press("right");
    assert_eq!(app.focused().as_deref(), Some("Failure rate"));
    app.press("enter");
    assert_eq!(
        heads(&mut app),
        ["Total time, sorted, longest first"],
        "until there is an answer"
    );
    let asked = serve(&mut app, &Made::default());
    assert_eq!(asked[0].descriptors_by, DescriptorOrder::FailureRate);
    assert_eq!(heads(&mut app), ["Failure rate, sorted, highest first"]);
    assert_eq!(app.focused().as_deref(), Some("Failure rate, sorted, highest first"));
}

#[gpui_kit::test]
async fn all_descriptors_open_in_place_and_stay_open(cx: &mut TestAppContext) {
    let mut app = open(&Made::with_commands(43), cx).await;
    let rows = rows_of(&mut app, "descriptors");
    assert_eq!((rows.len(), rows[8].as_str()), (9, "Show all 43"));

    app.tab_to("command 0. Calls: 200. Failure rate: 0.0%. p50: 1.00s. p95: 3.00s. Total time: 3m 20s");
    app.press("end");
    assert_eq!(app.focused().as_deref(), Some("Show all 43"));
    app.press("enter");
    assert_eq!(rows_of(&mut app, "descriptors").len(), 44);
    assert!(app.focused().unwrap().starts_with("command 8. "), "{:?}", app.focused());

    renew(&mut app, &Made::with_commands(44), 1);
    assert_eq!(rows_of(&mut app, "descriptors").len(), 45);
    assert!(app.focused().unwrap().starts_with("command 8. "));

    app.press("end");
    assert_eq!(app.focused().as_deref(), Some("Show fewer"));
    app.press("enter");
    assert_eq!(rows_of(&mut app, "descriptors").len(), 9);
    assert_eq!(app.focused().as_deref(), Some("Show all 44"));
    app.draw();
    assert!(is_in_view(&mut app, "Show all 44"));

    app.press("enter");
    renew(&mut app, &Made::with_commands(5), 2);
    assert_eq!(rows_of(&mut app, "descriptors").len(), 5, "there is nothing to fold");

    click(&mut app, "Read. ");
    serve(&mut app, &Made::with_commands(44));
    assert!(
        rows_of(&mut app, "descriptors").is_empty(),
        "a tool without any has no table"
    );
}

#[gpui_kit::test]
async fn a_chosen_descriptor_is_listed_wherever_it_is(cx: &mut TestAppContext) {
    let mut app = open(&Made::with_commands(43), cx).await;
    let command = |number: u32| ToolsOpening::Descriptor {
        tool: tool_called("Bash"),
        descriptor: Some(format!("command {number}")),
    };
    open_with(&mut app, command(30));
    serve(&mut app, &Made::with_commands(43));
    let rows = rows_of(&mut app, "descriptors");
    assert_eq!(rows[7..], ["command 7", "command 30", "Show all 43"]);
    assert_eq!(selected(&mut app), ["Bash", "command 30"]);
}

#[gpui_kit::test]
async fn of_more_than_a_hundred_descriptors_and_calls_the_page_says_how_many_there_are(cx: &mut TestAppContext) {
    let made = Made::with_commands(1729);
    let mut app = open(&made, cx).await;
    assert!(find(&mut app, "The first 100 of 1,729").is_none(), "only 8 are listed");
    click(&mut app, "Show the first 100 of 1,729");
    let rows = rows_of(&mut app, "descriptors");
    assert_eq!((rows.len(), rows[100].as_str()), (101, "Show fewer"));
    assert!(
        find(
            &mut app,
            "The first 100 of 1,729. Narrow the dates or the filter for the rest."
        )
        .is_some()
    );
    assert!(find(&mut app, "The first 100 of 190 calls").is_some());
    assert_eq!(rows_of(&mut app, "calls").len(), 100);
}

#[gpui_kit::test]
async fn the_lists_add_up_to_the_totals_and_say_of_each_call_only_what_is_true(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    let names = |app: &mut App| app.names_of(Role::Row, |row| format!("{:?}", row.path()).contains("\"calls\""));
    let slowest = names(&mut app);
    assert_eq!(
        slowest[0],
        "22 Dec, 14:00. Command: cargo test. Session: Prune the pear trees. Time: 5m 0s. Main thread"
    );
    assert_eq!(
        slowest[1],
        "22 Dec, 14:01. Command: Not known. Session: Untitled session. Time: 4m 59s. Main thread"
    );
    assert_eq!(
        slowest[3],
        "22 Dec, 14:03. Command: cargo test. Session: Untitled session. Time: 4m 57s*. Main thread. \
         * May include waiting for permission or for earlier calls"
    );
    assert!(slowest[4].contains("Outcome: Failed. Time: 4m 56s"), "{}", slowest[4]);
    let first = find(&mut app, &slowest[0]).unwrap().bounds().center();
    let details = app.hover(first);
    let started = ["Started", "Tue 22 Dec 2026, 14:00:00"];
    assert!(details.windows(2).any(|pair| pair == started), "{details:?}");

    for (list, asked_for, count) in [
        ("Failed", CallList::Failed, "40 calls"),
        ("Denied", CallList::Denied, "10 calls"),
        (
            "Largest results",
            CallList::LargestResults,
            "The first 100 of 188 calls",
        ),
    ] {
        let switch = app.cx.update(|window, _| {
            let choices = window.find_all_by_role(Role::Button);
            let choice = choices.iter().find(|choice| choice.label() == Some(list));
            choice.map(|choice| choice.bounds().center())
        });
        let switch = switch.expect("there is such a choice");
        app.cx.update(|window, cx| window.drag(switch, switch, cx));
        app.draw();
        assert_eq!(serve(&mut app, &Made::default())[0].calls, asked_for);
        assert!(find(&mut app, count).is_some(), "{list}");
        let is_result = asked_for == CallList::LargestResults;
        assert_eq!(find(&mut app, "The sizes of ").is_some(), is_result, "{list}");
        let first = names(&mut app).remove(0);
        match asked_for {
            CallList::Failed => assert!(first.ends_with("trees. Time: 5m 0s. Main thread"), "{first}"),
            CallList::Denied => assert!(first.ends_with("Session: Prune the pear trees. Main thread"), "{first}"),
            _ => assert!(first.contains("Result: 90 KB"), "{first}"),
        }
    }
    assert!(find(&mut app, "The sizes of 2 more results aren't known").is_some());

    click(&mut app, "Glob. ");
    serve(&mut app, &Made::default());
    assert!(find(&mut app, "No size of a result is known").is_some());
    assert!(find(&mut app, "No call ran and finished, so there are no times").is_some());
    assert!(find(&mut app, "0 calls").is_none());
}

#[gpui_kit::test]
async fn only_sizes_that_arent_known_are_said_to_be_missing(cx: &mut TestAppContext) {
    let all_known = Made {
        results_without_size: 0,
        ..Made::default()
    };
    let mut app = open(&all_known, cx).await;
    app.click("Largest results");
    let none_known = Made {
        results_without_size: 190,
        ..Made::default()
    };
    for (changed_at, made, are_all_missing) in [(1, all_known, false), (2, none_known, true)] {
        serve(&mut app, &made);
        renew(&mut app, &made, changed_at);
        assert_eq!(
            find(&mut app, "No size of a result is known").is_some(),
            are_all_missing
        );
        assert!(find(&mut app, "The size").is_none());
    }
}

#[gpui_kit::test]
async fn a_tool_without_failures_says_nothing_of_them(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    let totals = |app: &mut App| {
        app.names_of(Role::Label, |label| {
            format!("{:?}", label.path()).contains("\"totals\"")
        })
    };
    assert_eq!(totals(&mut app), ["200 calls, 40 failed, 10 denied"]);
    click(&mut app, "Read. ");
    serve(&mut app, &Made::default());
    assert_eq!(totals(&mut app), ["50 calls"]);
    let cells_of_each = |app: &mut App| {
        let cells = app.names_of(Role::Cell, |cell| format!("{:?}", cell.path()).contains("\"calls\""));
        cells.len() / rows_of(app, "calls").len()
    };
    let without_failures = cells_of_each(&mut app);
    click(&mut app, "browser_network_requests");
    serve(&mut app, &Made::default());
    assert_eq!(cells_of_each(&mut app), without_failures + 1);
}

#[gpui_kit::test]
async fn a_call_opens_its_session_and_the_way_back_leads_to_its_row(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    click(&mut app, "cargo test. Calls");
    serve(&mut app, &Made::default());
    app.cx.update(|window, cx| {
        window.scroll("descriptors", ScrollDelta::Pixels(point(px(0.), px(-300.))), cx);
    });
    app.draw();
    app.draw();
    let row = "22 Dec, 14:20. Session: Prune the pear trees. Time: 4m 40s. Explore";
    let place = find(&mut app, row).unwrap().bounds();
    assert!(place.top() > px(100.) && place.bottom() < px(960.), "{place:?}");

    let navigation = app.navigation();
    app.click(row);
    navigation.read_with(&app.cx, |navigation, _| {
        assert_eq!(navigation.session(), Some(&session(0)));
    });
    app.press("escape");

    assert_eq!(app.shown_page(), "Tools");
    assert_eq!(app.focused().as_deref(), Some(row));
    assert_eq!(find(&mut app, row).unwrap().bounds(), place);
    assert_eq!(headings(&mut app)[0], "cargo test");
}

#[gpui_kit::test]
async fn the_way_back_leaves_both_panes_where_they_were(cx: &mut TestAppContext) {
    let made = Made::default().and_others(60);
    let mut app = open(&made, cx).await;
    for width in [1360., 900.] {
        resize(&mut app, width);
        if width > 1000. {
            for pane in ["by-tool", "calls"] {
                app.cx.update(|window, cx| {
                    window.scroll(pane, ScrollDelta::Pixels(point(px(0.), px(-400.))), cx);
                });
                app.draw();
                app.draw();
            }
        }
        let call = "22 Dec, 14:06. ";
        let places = |app: &mut App| ["Read. ", call].map(|row| find(app, row).unwrap().bounds());
        let before = places(&mut app);
        assert!(
            before[0].top() < px(78.),
            "the table is scrolled at {width}: {before:?}"
        );
        assert!(
            before[1].top() > px(78.) && before[1].bottom() < px(960.),
            "{before:?} at {width}"
        );

        click(&mut app, call);
        assert!(find(&mut app, call).is_none(), "the session is open");
        app.press("escape");
        assert_eq!(places(&mut app), before, "at {width}");
        assert!(app.focused().unwrap().starts_with(call), "{:?}", app.focused());
        assert_eq!(selected(&mut app), ["Bash"]);
    }
}

#[gpui_kit::test]
async fn the_tab_key_goes_through_both_panes(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    open_with(&mut app, ToolsOpening::Tool(tool_called("Read")));
    serve(&mut app, &Made::default());
    open_with(
        &mut app,
        ToolsOpening::Descriptor {
            tool: tool_called("Bash"),
            descriptor: Some("cargo test".to_owned()),
        },
    );
    serve(&mut app, &Made::default());
    for width in [1360., 900.] {
        resize(&mut app, width);
        let bash = find(&mut app, "Bash. Calls").unwrap().label().unwrap().to_owned();
        app.tab_to(&bash);
        let mut stops = vec![bash];
        for _ in 0..7 {
            app.press("tab");
            stops.push(app.focused().unwrap_or_default());
        }
        let expected = [
            "Bash. Calls",
            "All calls of Bash",
            "Calls",
            "Calls of cargo test per day",
            "Calls",
            "cargo test. Calls",
            "Slowest",
            "22 Dec, 14:00",
        ];
        for (stop, expected) in stops.iter().zip(expected) {
            assert!(stop.starts_with(expected), "{stops:?} at {width}");
        }
        let call = app.focused().unwrap();
        let bounds = find(&mut app, &call).unwrap().bounds();
        assert!(
            bounds.top() > px(78.) && bounds.bottom() <= px(960.),
            "{bounds:?} at {width}"
        );
    }
}

#[gpui_kit::test]
async fn a_call_is_what_the_session_opens_at(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    click(&mut app, "22 Dec, 14:02. ");
    let mut detail = made_up::afternoon_page();
    detail.summary.session = session(0);
    let mut subagent = detail.threads[0].clone();
    subagent.thread = ThreadId::Subagent("one".to_owned());
    detail.threads.push(subagent);
    let is_session = |request: &Request| matches!(request, Request::Session(_));
    let asked = app.service.take(is_session).remove(0);
    asked.answer(Answer::Session(Box::new(detail)), as_of(0));
    app.draw();

    let selection = app.frame.read_with(&app.cx, |frame, cx| {
        let timeline = frame.session.as_ref()?.read(cx).timeline()?.clone();
        timeline.read(cx).selection().cloned()
    });
    let wanted = Selection::Call {
        thread: ThreadId::Subagent("one".to_owned()),
        id: "call-2".to_owned(),
        started_at: START + 120_000,
    };
    assert_eq!(selection, Some(wanted));
}

#[gpui_kit::test]
async fn a_day_of_the_trend_narrows_the_dates_and_nothing_else(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    app.click("p95 time");
    click(&mut app, "Read. ");
    serve(&mut app, &Made::default());
    let chart = find(&mut app, "p95 time of Read per day")
        .unwrap()
        .label()
        .unwrap()
        .to_owned();
    app.tab_to(&chart);
    app.press("enter");

    let day = "2026-12-29".parse().unwrap();
    let asked = serve(&mut app, &Made::default());
    let dates = DateRange {
        first: Some(day),
        last: Some(day),
    };
    assert_eq!((asked[0].name.as_str(), asked[0].filter.dates), ("Read", dates));
    assert_eq!(app.shown_page(), "Tools");
    assert_eq!(selected(&mut app), ["Read"]);

    app.press("enter");
    assert!(app.service.is_asked_nothing(), "the day is the whole filter already");
}

#[gpui_kit::test]
async fn a_tool_that_is_out_of_sight_comes_into_view_when_it_is_opened(cx: &mut TestAppContext) {
    let made = Made::default().and_others(60);
    let mut app = App::open(cx).await;
    resize(&mut app, 1360.);
    open_with(&mut app, ToolsOpening::Tool(tool_called("Tool 50")));
    serve(&mut app, &made);
    app.draw();
    let shown = find(&mut app, "Tool 50. ").unwrap().bounds();
    assert!(shown.top() > px(78.) && shown.bottom() <= px(960.), "{shown:?}");

    app.cx.update(|window, cx| {
        window.scroll("by-tool", ScrollDelta::Pixels(point(px(0.), px(5000.))), cx);
    });
    app.draw();
    renew(&mut app, &made, 1);
    let left = find(&mut app, "Tool 50. ").unwrap().bounds();
    assert!(left.top() > px(960.), "an answer doesn't scroll: {left:?}");
}

#[gpui_kit::test]
async fn in_a_narrow_window_the_first_tools_and_the_chosen_one_are_above_it(cx: &mut TestAppContext) {
    let made = Made::default().and_others(20);
    let mut app = open(&made, cx).await;
    assert_eq!(rows_of(&mut app, "by-tool").len(), 24);
    click(&mut app, "Tool 12. ");
    serve(&mut app, &made);

    resize(&mut app, 900.);
    let rows = rows_of(&mut app, "by-tool");
    assert_eq!(rows[8..], ["Tool 4", "Tool 12", "Show all 24"]);
    let table = find(&mut app, "Show all 24").unwrap().bounds();
    let heading = app.cx.update(|window, _| window.find("tool-name").bounds());
    assert!(heading.top() > table.bottom() && heading.left() < px(200.));

    click(&mut app, "Show all 24");
    let rows = rows_of(&mut app, "by-tool");
    assert_eq!((rows.len(), rows[24].as_str()), (25, "Show fewer"));
    click(&mut app, "Show fewer");
    assert_eq!(rows_of(&mut app, "by-tool")[8..], ["Tool 4", "Tool 12", "Show all 24"]);
}

#[gpui_kit::test]
async fn a_tool_in_the_table_of_a_session_opens_here(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_session();
    answer_session(&mut app);
    let read = find(&mut app, "Read. Calls").unwrap().label().unwrap().to_owned();
    app.tab_to(&read);
    app.press("enter");

    assert_eq!(app.shown_page(), "Tools");
    let asked = serve(&mut app, &Made::default());
    assert_eq!((asked.len(), asked[0].name.as_str()), (1, "Read"));
    assert_eq!(
        asked[0].filter.dates.first,
        Some(a_month().first),
        "with the filter as it is"
    );
    assert_eq!(selected(&mut app), ["Read"]);
}

#[gpui_kit::test]
async fn an_answer_that_fails_leaves_the_table_to_choose_from(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    click(&mut app, "Read. ");
    app.service.next().refuse(RequestError::AnswerTooLarge);
    app.draw();
    assert!(app.has_button("Try again"));
    assert_eq!(
        headings(&mut app)[0],
        "Bash",
        "what is shown is still that of the tool before"
    );
    click(&mut app, "Glob. ");
    serve(&mut app, &Made::default());
    assert!(!app.has_button("Try again"));
    assert_eq!(headings(&mut app)[0], "Glob");
}

#[gpui_kit::test]
async fn a_lost_service_is_said_once(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    app.service.go_away();
    app.pass(Duration::from_secs(30));
    choose_dates(&mut app, Dates::LastDays(7));
    app.pass(Duration::from_secs(30));
    assert!(
        app.has_button("Try again"),
        "{:?}",
        app.names_of(Role::Button, |_| true)
    );
}

/// Of each cell with a number, and of the text in it, and whether it is in the first pane.
fn cells(app: &mut App) -> Vec<(Bounds<Pixels>, Bounds<Pixels>, bool)> {
    app.cx.update(|window, _| {
        let elements = window.elements();
        let texts = elements
            .iter()
            .filter(|element| format!("{:?}", element.path().last()).contains("\"text\""));
        let cell_of = |text: &ElementSnapshot| {
            let path = text.path();
            let cell = elements
                .iter()
                .find(|element| element.path() == &path[..path.len() - 1]);
            let is_in_first_pane = format!("{path:?}").contains("\"first-pane\"");
            cell.map(|cell| (cell.bounds(), text.bounds(), is_in_first_pane))
        };
        texts.filter_map(cell_of).collect()
    })
}

#[gpui_kit::test]
async fn numbers_never_touch_and_nothing_leaves_its_pane(cx: &mut TestAppContext) {
    let largest = ToolTotals {
        calls: 123_456,
        succeeded: 0,
        failed: 123_456,
        denied: 0,
        time: Some(ToolTime {
            total_ms: 9_999 * 3_600_000 + 59 * 60_000,
            p50_ms: 59 * 60_000 + 59_000,
            p95_ms: 99 * 3_600_000 + 59 * 60_000,
            exactly_timed_calls: 0,
            exact_p50_ms: None,
            exact_p95_ms: None,
        }),
        results: Some(ResultSizes {
            total_bytes: 999_000_000,
            largest_bytes: 999_000_000,
        }),
    };
    let mut made = Made::default();
    for row in &mut made.tools {
        row.totals = largest;
    }
    made.tools.push(row(&LONG_NAME.repeat(4), ToolKind::Mcp, largest));
    for (_, totals) in &mut made.commands {
        *totals = largest;
    }
    made.commands[0].0 = Some("a-command-that-goes-on-and-on ".repeat(9));
    let mut app = open(&made, cx).await;
    for (scale, width) in [
        (1.25, 900.),
        (1.5, 900.),
        (1.25, 1268.),
        (1.5, 1268.),
        (1.25, 1360.),
        (1.5, 1360.),
    ] {
        app.cx.simulate_scale_factor_change(scale);
        resize(&mut app, width);
        let cells = cells(&mut app);
        assert!(cells.len() > 80, "{}", cells.len());
        for (cell, text, is_in_first_pane) in cells {
            assert!(
                text.left() >= cell.left() + GAP_BEFORE_NUMBER - px(0.7),
                "{text:?} in {cell:?} at {width} and {scale}"
            );
            let edge_of_pane = if is_in_first_pane && width > 1000. {
                size::NAVIGATION_WIDTH + WIDTH_OF_TABLE
            } else {
                px(width)
            };
            let end = edge_of_pane - size::PAGE_PADDING;
            assert!(cell.right() <= end + px(0.7), "{cell:?} at {width} and {scale}");
        }
        let head = find(&mut app, "123,456 calls").unwrap().bounds();
        assert!(head.right() <= px(width - 24.) + px(0.7), "{head:?}");
    }
}

#[gpui_kit::test]
async fn a_tool_that_a_session_leads_to_has_the_focus_instead_of_the_call_before(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    for is_by_keyboard in [true, false] {
        click(&mut app, "Bash. ");
        serve(&mut app, &Made::default());
        let first = find(&mut app, "22 Dec, 14:00. ").unwrap().label().unwrap().to_owned();
        app.tab_to(&first);
        app.press("end");
        app.press("enter");
        assert_eq!(app.shown_page(), "Session");
        answer_session(&mut app);
        let read = find(&mut app, "Read. Calls").unwrap().label().unwrap().to_owned();
        if is_by_keyboard {
            app.tab_to(&read);
            app.press("enter");
        } else {
            click(&mut app, "Read. Calls");
        }
        for _ in 0..2 {
            assert_eq!(app.shown_page(), "Tools");
            assert_eq!(selected(&mut app), ["Read"]);
            assert!(app.focused().unwrap().starts_with("Read. Calls"), "{:?}", app.focused());
            serve(&mut app, &Made::default());
        }
        assert_eq!(headings(&mut app)[0], "Read");
        assert!(is_in_view(&mut app, "Read. Calls"));

        app.press("enter");
        assert_eq!(app.shown_page(), "Tools", "no session is opened");
    }
}

#[gpui_kit::test]
async fn an_opening_takes_the_focus_from_nothing_that_got_it_meanwhile(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    resize(&mut app, 1360.);
    open_with(&mut app, ToolsOpening::Tool(tool_called("Read")));
    app.press_with_main_modifier("f");
    let focused = app.focused();
    assert!(focused.is_some());
    serve(&mut app, &Made::default());
    assert_eq!(selected(&mut app), ["Read"]);
    assert_eq!(app.focused(), focused);
}

#[gpui_kit::test]
async fn the_name_above_a_command_leads_to_its_own_tool(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    click(&mut app, "cargo test. Calls");
    serve(&mut app, &Made::default());
    click(&mut app, "Read. ");
    assert_eq!(headings(&mut app)[0], "cargo test", "until there is an answer");
    click(&mut app, "All calls of Bash");
    serve(&mut app, &Made::default());
    assert_eq!(
        (headings(&mut app)[0].as_str(), selected(&mut app)),
        ("Bash", vec!["Bash".to_owned()])
    );
}

#[gpui_kit::test]
async fn the_open_table_above_a_tool_folds_when_another_is_chosen_or_opened(cx: &mut TestAppContext) {
    let made = Made::default().and_others(47);
    let mut app = open(&made, cx).await;
    resize(&mut app, 900.);
    click(&mut app, "Show all 51");
    assert!(app.focused().unwrap().starts_with("Tool 5. "), "{:?}", app.focused());
    scroll(&mut app, "by-tool", 700.);
    assert!(is_in_view(&mut app, "Tool 40. "));
    click(&mut app, "Tool 40. ");
    serve(&mut app, &made);
    app.draw();
    assert_eq!(rows_of(&mut app, "by-tool")[8..], ["Tool 4", "Tool 40", "Show all 51"]);
    assert!(is_in_view(&mut app, "Tool 40. ") && is_in_view(&mut app, "1 call"));
    assert!(app.focused().unwrap().starts_with("Tool 40. "), "{:?}", app.focused());

    click(&mut app, "Show all 51");
    open_with(&mut app, ToolsOpening::Tool(tool_called("Tool 30")));
    serve(&mut app, &made);
    app.draw();
    assert_eq!(rows_of(&mut app, "by-tool")[8..], ["Tool 4", "Tool 30", "Show all 51"]);
    assert!(is_in_view(&mut app, "Tool 30. "));
}

#[gpui_kit::test]
async fn without_a_finished_call_words_take_the_place_of_the_p95_chart(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    click(&mut app, "Glob. ");
    serve(&mut app, &Made::default());
    let below = top_and_bottom(&mut app, "Slowest");
    app.click("p95 time");
    assert!(find(&mut app, "p95 time of Glob per day").is_none());
    let words = app
        .cx
        .update(|window, _| window.find("no-times").label().map(str::to_owned));
    assert_eq!(words.as_deref(), Some("No call ran and finished"));
    assert_eq!(top_and_bottom(&mut app, "Slowest"), below);
    app.click("p95 time");
    click(&mut app, "Read. ");
    serve(&mut app, &Made::default());
    assert!(find(&mut app, "p95 time of Read per day").is_some());
}

#[gpui_kit::test]
async fn the_first_tool_in_an_order_is_chosen_once_there_is_an_answer_to_the_new_filter(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    let opening = ToolsOpening::SortedBy {
        column: ToolColumn::FailureRate,
        direction: Direction::Descending,
    };
    let mut of_the_day = Made::default();
    of_the_day.tools[1].totals = totals(1, 9, 0, 0, 30);
    let report = |made: &Made| Answer::Report(Report::Tools(made.report()));

    let day = "2026-12-22".parse().unwrap();
    choose_dates(&mut app, Dates::Between { first: day, last: day });
    open_with(&mut app, opening.clone());
    assert_eq!(selected(&mut app), ["Bash"], "the answer is to the filter before");
    app.service
        .take(is_report)
        .remove(0)
        .answer(report(&of_the_day), as_of(0));
    app.draw();
    assert_eq!(selected(&mut app), ["Read"]);
    serve(&mut app, &of_the_day);
    assert_eq!(headings(&mut app)[0], "Read");

    // The same filter once more, but the data has changed while the page was hidden.
    let navigation = app.navigation();
    navigation.update(&mut app.cx, |navigation, cx| navigation.open_page(Page::Overview, cx));
    app.draw();
    app.service.tell(as_of(1));
    app.pass(Duration::from_secs(20));
    open_with(&mut app, opening.clone());
    assert_eq!(selected(&mut app), ["Read"]);
    app.service
        .take(is_report)
        .remove(0)
        .answer(report(&Made::default()), as_of(1));
    app.draw();
    assert_eq!(selected(&mut app), ["Bash"]);
    serve_at(&mut app, &Made::default(), 1);

    // Somebody chooses another before there is an answer.
    let day = "2026-12-23".parse().unwrap();
    choose_dates(&mut app, Dates::Between { first: day, last: day });
    open_with(&mut app, opening);
    click(&mut app, "Glob. ");
    serve_at(&mut app, &of_the_day, 1);
    assert_eq!(selected(&mut app), ["Glob"]);
}

#[gpui_kit::test]
async fn a_tool_that_only_a_later_answer_has_doesnt_scroll_the_table(cx: &mut TestAppContext) {
    let made = Made::default().and_others(60);
    let mut app = open(&made.clone().without("Tool 50"), cx).await;
    open_with(&mut app, ToolsOpening::Tool(tool_called("Tool 50")));
    serve(&mut app, &made.clone().without("Tool 50"));
    let head = top_and_bottom(&mut app, "Calls, sorted");
    renew(&mut app, &made, 1);
    app.draw();
    assert_eq!(selected(&mut app), ["Tool 50"]);
    assert_eq!(top_and_bottom(&mut app, "Calls, sorted"), head);
    assert!(!app.focused().unwrap_or_default().starts_with("Tool 50"));
}

/// Another command at the top of its list, and as many failed calls before the others.
fn with_news(made: &Made) -> Made {
    let mut made = made.clone();
    let command = (Some("just check".to_owned()), totals(3, 0, 0, 0, 90_000));
    made.commands.insert(0, command);
    made.new_calls = 2;
    made
}

#[gpui_kit::test]
async fn what_is_read_stays_where_it_is_when_calls_and_commands_come_above_it(cx: &mut TestAppContext) {
    let made = Made::default();
    let mut app = open(&made, cx).await;
    let mut changed_at = 0;
    for (scale, width) in [(1.25, 900.), (1.5, 900.), (1.25, 1360.), (1.5, 1360.), (2., 900.)] {
        app.cx.simulate_scale_factor_change(scale);
        resize(&mut app, width);
        scroll(&mut app, "calls", if width < 1000. { 900. } else { 700. });
        let calls = ["22 Dec, 14:20. ", "22 Dec, 14:24. "];
        let before = calls.map(|call| top_and_bottom(&mut app, call));
        assert!(before[0].0 > px(78.) && before[1].1 < px(960.), "{before:?} at {width}");

        for made in [&with_news(&made), &made] {
            changed_at += 1;
            renew(&mut app, made, changed_at);
            app.draw();
            let news = ["just check. Calls", "22 Dec, 13:58. "].map(|row| find(&mut app, row).is_some());
            assert_eq!(news, [made.new_calls > 0; 2]);
            for (call, before) in calls.iter().zip(before) {
                let now = top_and_bottom(&mut app, call);
                assert!(
                    (now.0 - before.0).abs() < px(0.01),
                    "{now:?} {before:?} at {width} and {scale}"
                );
            }
        }
        scroll(&mut app, "calls", -10_000.);
    }
}

#[gpui_kit::test]
async fn new_calls_and_commands_come_into_view_while_nobody_has_scrolled(cx: &mut TestAppContext) {
    let made = Made::default();
    let mut app = open(&made, cx).await;
    let before = ["cargo test. Calls", "22 Dec, 14:00. "].map(|row| top_and_bottom(&mut app, row));
    renew(&mut app, &with_news(&made), 1);
    assert_eq!(top_and_bottom(&mut app, "just check. Calls"), before[0]);
    assert_eq!(
        top_and_bottom(&mut app, "22 Dec, 13:58. ").0,
        before[1].0 + TABLE_ROW_HEIGHT
    );
}

#[gpui_kit::test]
async fn the_call_with_the_focus_or_the_pointer_stays_where_it_is(cx: &mut TestAppContext) {
    let made = Made::default();
    let mut app = open(&made, cx).await;
    let call = find(&mut app, "22 Dec, 14:03. ").unwrap();
    let first = find(&mut app, "22 Dec, 14:00. ").unwrap();
    app.tab_to(first.label().unwrap());
    for _ in 0..3 {
        app.press("down");
    }
    renew(&mut app, &with_news(&made), 1);
    assert_eq!(find(&mut app, "22 Dec, 14:03. ").unwrap().bounds(), call.bounds());
    assert_eq!(app.focused().as_deref(), call.label());

    renew(&mut app, &made, 2);
    app.press_with_main_modifier("f");
    app.press("escape");
    let centre = call.bounds().center();
    app.cx.update(|window, cx| window.pointer_move(centre, None, cx));
    app.draw();
    let under = top_and_bottom(&mut app, "22 Dec, 14:03. ");
    assert!(under.0 < centre.y && under.1 > centre.y, "{under:?}");
    renew(&mut app, &with_news(&made), 3);
    assert_eq!(top_and_bottom(&mut app, "22 Dec, 14:03. "), under);
}

#[gpui_kit::test]
async fn new_tools_move_nothing_that_is_read_below_them(cx: &mut TestAppContext) {
    let made = Made::default().and_others(60);
    let mut more = made.clone();
    more.tools
        .insert(1, row("Write", ToolKind::Other, totals(100, 0, 0, 0, 10)));
    let mut app = open(&made, cx).await;
    scroll(&mut app, "by-tool", 500.);
    let before = top_and_bottom(&mut app, "Tool 30. ");
    renew(&mut app, &more, 1);
    assert_eq!(top_and_bottom(&mut app, "Tool 30. "), before);

    // Below each other, with fewer tools than are listed at first.
    let made = Made::default();
    let mut more = made.clone();
    more.tools.push(row("Write", ToolKind::Other, totals(1, 0, 0, 0, 10)));
    renew(&mut app, &made, 2);
    resize(&mut app, 900.);
    scroll(&mut app, "calls", 700.);
    let before = top_and_bottom(&mut app, "22 Dec, 14:20. ");
    renew(&mut app, &more, 3);
    assert_eq!(top_and_bottom(&mut app, "22 Dec, 14:20. "), before);
}

#[gpui_kit::test]
async fn calls_stay_where_they_are_when_the_list_above_them_has_to_fold(cx: &mut TestAppContext) {
    let mut app = open(&Made::with_commands(9), cx).await;
    scroll(&mut app, "calls", 700.);
    let before = top_and_bottom(&mut app, "22 Dec, 14:20. ");
    renew(&mut app, &Made::with_commands(11), 1);
    assert_eq!(rows_of(&mut app, "descriptors")[7..], ["command 7", "Show all 11"]);
    assert_eq!(top_and_bottom(&mut app, "22 Dec, 14:20. "), before);
}

fn point_at(app: &mut App, start: &str) {
    let centre = find(app, start).unwrap().bounds().center();
    app.cx.update(|window, cx| window.pointer_move(centre, None, cx));
    app.draw();
}

#[gpui_kit::test]
async fn the_call_under_the_pointer_stays_there_after_a_click_elsewhere(cx: &mut TestAppContext) {
    let made = Made::default();
    let mut app = open(&made, cx).await;
    click(&mut app, "cargo test. Calls");
    serve(&mut app, &made);
    point_at(&mut app, "22 Dec, 14:03. ");
    let before = top_and_bottom(&mut app, "22 Dec, 14:03. ");
    renew(&mut app, &with_news(&made), 1);
    assert!(find(&mut app, "just check. Calls").is_some());
    assert_eq!(top_and_bottom(&mut app, "22 Dec, 14:03. "), before);

    // The keyboard was used since, so its row is the one that is read.
    renew(&mut app, &made, 2);
    app.press("down");
    app.press("up");
    assert!(
        app.focused().unwrap().starts_with("cargo test. "),
        "{:?}",
        app.focused()
    );
    let before = top_and_bottom(&mut app, "cargo test. Calls");
    renew(&mut app, &with_news(&made), 3);
    assert_eq!(top_and_bottom(&mut app, "cargo test. Calls"), before);
}

#[gpui_kit::test]
async fn an_open_list_folds_when_one_far_down_is_chosen_from_it(cx: &mut TestAppContext) {
    let made = Made::with_commands(100);
    let mut app = open(&made, cx).await;
    for (width, chosen) in [(1360., "command 70"), (900., "command 80")] {
        resize(&mut app, width);
        click(&mut app, "Show all 100");
        let row = format!("{chosen}. Calls");
        let down = top_and_bottom(&mut app, &row).0 - px(500.);
        scroll(&mut app, "descriptors", down.as_f32());
        assert!(is_in_view(&mut app, &row));
        click(&mut app, &row);
        serve(&mut app, &made);
        app.draw();
        assert_eq!(
            rows_of(&mut app, "descriptors")[7..],
            ["command 7", chosen, "Show all 100"]
        );
        assert!(is_in_view(&mut app, &row), "{width}");
        assert!(selected(&mut app).contains(&chosen.to_owned()));
        assert!(app.focused().unwrap().starts_with(&row), "{:?}", app.focused());
        assert_eq!(headings(&mut app)[0], chosen);
    }
}

#[gpui_kit::test]
async fn what_opens_and_folds_a_list_isnt_a_row_that_is_read(cx: &mut TestAppContext) {
    let made = Made::with_commands(11);
    let mut app = open(&made, cx).await;
    let heading = top_and_bottom(&mut app, "Slowest");
    let title = |app: &mut App| app.cx.update(|window, _| window.find("tool-name").bounds());
    let top = title(&mut app);

    // The last row that is listed gives its place to the next one.
    point_at(&mut app, "command 7. Calls");
    let mut others = made.clone();
    others.commands.swap(7, 8);
    renew(&mut app, &others, 1);
    assert_eq!(rows_of(&mut app, "descriptors")[7], "command 8");
    assert_eq!((title(&mut app), top_and_bottom(&mut app, "Slowest")), (top, heading));

    click(&mut app, "Show all 11");
    app.press_with_main_modifier("f");
    app.press("escape");
    point_at(&mut app, "Show fewer");
    let mut more = others.clone();
    more.commands
        .insert(0, (Some("just check".to_owned()), totals(3, 0, 0, 0, 90_000)));
    more.commands_in_all = Some(12);
    renew(&mut app, &more, 2);
    assert_eq!(rows_of(&mut app, "descriptors").len(), 13);
    assert_eq!(title(&mut app), top);
}

#[gpui_kit::test]
async fn a_day_and_an_order_together_ask_for_no_tool_before_the_table_says_which_is_first(cx: &mut TestAppContext) {
    let mut app = open(&Made::default(), cx).await;
    let mut of_the_day = Made::default();
    of_the_day.tools[1].totals = totals(1, 9, 0, 0, 30);
    let day = "2026-12-22".parse().unwrap();
    let opening = ToolsOpening::SortedBy {
        column: ToolColumn::FailureRate,
        direction: Direction::Descending,
    };
    app.press_with_main_modifier("5");
    app.service.take(|_| true);

    let slice = Slice {
        dates: Some(Period { first: day, last: day }),
        ..Slice::default()
    };
    app.navigation().update(&mut app.cx, |navigation, cx| {
        navigation.open_tools_of(&slice, opening, cx);
    });
    app.draw();
    let asked = app.service.take(|_| true);
    assert_eq!(asked.len(), 1);
    assert!(is_report(&asked[0].request), "{:?}", asked[0].request);

    for asked in asked {
        asked.answer(Answer::Report(Report::Tools(of_the_day.report())), as_of(0));
    }
    app.draw();
    let asked = serve(&mut app, &of_the_day);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].name, "Read");
}

fn by_failure_rate() -> ToolsOpening {
    ToolsOpening::SortedBy {
        column: ToolColumn::FailureRate,
        direction: Direction::Descending,
    }
}

/// With another tool that failed most than the one that was called most.
fn with_failures_of_read() -> Made {
    let mut made = Made::default();
    made.tools[1].totals = totals(1, 9, 0, 0, 30);
    made
}

/// Leaves the page waiting for the table of a day, whose first tool is to be chosen.
async fn open_and_wait_for_the_first_tool(made: &Made, cx: &mut TestAppContext) -> App {
    let mut app = open(made, cx).await;
    let day = "2026-12-22".parse().unwrap();
    choose_dates(&mut app, Dates::Between { first: day, last: day });
    open_with(&mut app, by_failure_rate());
    app.service.take(|request| matches!(request, Request::Tool(_)));
    app
}

#[gpui_kit::test]
async fn an_order_chooses_its_first_tool_also_if_the_filter_before_comes_back(cx: &mut TestAppContext) {
    let made = with_failures_of_read();
    let mut app = open_and_wait_for_the_first_tool(&made, cx).await;
    assert_eq!(selected(&mut app), ["Bash"]);

    choose_dates(&mut app, Dates::LastDays(30));

    let asked = serve(&mut app, &made);
    assert_eq!(asked.len(), 1);
    assert_eq!(
        (asked[0].name.as_str(), asked[0].filter.dates),
        ("Read", {
            let Period { first, last } = a_month();
            DateRange {
                first: Some(first),
                last: Some(last),
            }
        })
    );
    assert_eq!(selected(&mut app), ["Read"]);
}

#[gpui_kit::test]
async fn while_the_first_tool_is_awaited_nothing_asks_for_the_one_before(cx: &mut TestAppContext) {
    let made = with_failures_of_read();
    let mut app = open_and_wait_for_the_first_tool(&made, cx).await;
    for name in ["Failed", "Failure rate"] {
        let place = if name == "Failed" { "which-calls" } else { "descriptors" };
        let at = app.cx.update(|window, _| {
            let elements = window.elements();
            let is_wanted = |element: &&ElementSnapshot| {
                element.label().is_some_and(|label| label.starts_with(name))
                    && format!("{:?}", element.path()).contains(&format!("\"{place}\""))
            };
            elements.iter().find(is_wanted).expect(name).bounds().center()
        });
        app.cx.update(|window, cx| window.drag(at, at, cx));
        app.draw();
        let asked = app.service.take(|request| matches!(request, Request::Tool(_)));
        assert!(asked.is_empty(), "{name}: {:?}", asked[0].request);
    }

    choose_dates(&mut app, Dates::LastDays(7));
    let asked = serve(&mut app, &made);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].name, "Read");
    assert_eq!(
        (asked[0].calls, asked[0].descriptors_by),
        (CallList::Failed, DescriptorOrder::FailureRate)
    );
}

#[gpui_kit::test]
async fn escape_leaves_the_first_tool_to_be_chosen_while_it_is_awaited(cx: &mut TestAppContext) {
    let made = with_failures_of_read();
    let mut app = open(&made, cx).await;
    click(&mut app, "cargo test. Calls");
    serve(&mut app, &made);
    let day = "2026-12-22".parse().unwrap();
    app.press_with_main_modifier("5");
    choose_dates(&mut app, Dates::Between { first: day, last: day });
    open_with(&mut app, by_failure_rate());

    app.press("escape");

    let asked = serve(&mut app, &made);
    assert_eq!(asked.len(), 1);
    assert_eq!(
        (asked[0].name.as_str(), &asked[0].descriptor),
        ("Read", &DescriptorChoice::Any)
    );
}

#[gpui_kit::test]
async fn a_tool_is_asked_for_that_is_opened_while_the_first_one_is_awaited(cx: &mut TestAppContext) {
    let made = with_failures_of_read();
    let mut app = open_and_wait_for_the_first_tool(&made, cx).await;

    open_with(&mut app, ToolsOpening::Tool(tool_called("Glob")));

    let asked = app.service.take(|request| matches!(request, Request::Tool(_)));
    assert_eq!(asked.len(), 1);
    assert_eq!(selected(&mut app), ["Glob"]);
}

fn step(app: &mut App, way: Way) {
    app.navigation()
        .update(&mut app.cx, |navigation, cx| navigation.step(way, cx));
    app.draw();
}

#[gpui_kit::test]
async fn a_step_brings_back_the_order_the_tool_and_the_command(cx: &mut TestAppContext) {
    let made = Made::default();
    let mut app = open(&made, cx).await;
    click(&mut app, "Failure rate");
    click(&mut app, "cargo test. Calls");
    let of_the_command = serve(&mut app, &made).remove(0);
    let day = "2026-12-22".parse().unwrap();
    let slice = Slice {
        dates: Some(Period { first: day, last: day }),
        ..Slice::default()
    };
    let opening = ToolsOpening::SortedBy {
        column: ToolColumn::P95,
        direction: Direction::Descending,
    };
    app.navigation().update(&mut app.cx, |navigation, cx| {
        navigation.open_tools_of(&slice, opening, cx);
    });
    app.draw();
    serve(&mut app, &made);
    click(&mut app, "Read. ");
    let of_the_day = serve(&mut app, &made).remove(0);
    assert_eq!(of_the_day.name, "Read");

    step(&mut app, Way::Back);
    assert_eq!(serve(&mut app, &made), [of_the_command]);
    assert_eq!(selected(&mut app), ["Bash", "cargo test"]);
    assert!(find(&mut app, "Failure rate, sorted, highest first").is_some());

    step(&mut app, Way::Forward);
    assert_eq!(serve(&mut app, &made), [of_the_day], "with what was chosen since");
    assert_eq!(selected(&mut app), ["Read"]);
    assert!(find(&mut app, "p95, sorted").is_some());
}

#[gpui_kit::test]
async fn a_step_brings_back_the_tool_that_was_chosen_before_the_order(cx: &mut TestAppContext) {
    let made = Made::default();
    let mut app = open(&made, cx).await;
    click(&mut app, "Read. ");
    click(&mut app, "Failure rate");
    serve(&mut app, &made);
    open_with(&mut app, ToolsOpening::Tool(tool_called("Glob")));
    serve(&mut app, &made);
    assert_eq!(selected(&mut app), ["Glob"]);

    step(&mut app, Way::Back);
    serve(&mut app, &made);
    assert_eq!(selected(&mut app), ["Read"]);
}

#[gpui_kit::test]
async fn a_step_that_was_left_before_its_answer_still_chooses_the_first_tool(cx: &mut TestAppContext) {
    let mut of_the_day = Made::default();
    of_the_day.tools[1].totals = totals(1, 9, 0, 0, 30);
    let mut app = open(&Made::default(), cx).await;
    let day = "2026-12-22".parse().unwrap();
    let slice = Slice {
        dates: Some(Period { first: day, last: day }),
        ..Slice::default()
    };
    let opening = ToolsOpening::SortedBy {
        column: ToolColumn::FailureRate,
        direction: Direction::Descending,
    };
    app.navigation().update(&mut app.cx, |navigation, cx| {
        navigation.open_tools_of(&slice, opening, cx);
    });
    app.draw();
    step(&mut app, Way::Back);
    serve(&mut app, &Made::default());
    assert_eq!(selected(&mut app), ["Bash"]);

    step(&mut app, Way::Forward);
    let asked = serve(&mut app, &of_the_day);
    assert_eq!(asked.len(), 1);
    assert_eq!(
        (asked[0].name.as_str(), asked[0].filter.dates.first),
        ("Read", Some(day))
    );
    assert_eq!(selected(&mut app), ["Read"]);
}

#[gpui_kit::test]
async fn going_back_before_the_answer_leaves_the_page_of_tools_able_to_ask(cx: &mut TestAppContext) {
    let made = with_failures_of_read();
    let mut app = open(&made, cx).await;
    app.press_with_main_modifier("5");
    let day = "2026-12-22".parse().unwrap();
    let slice = Slice {
        dates: Some(Period { first: day, last: day }),
        ..Slice::default()
    };
    app.navigation().update(&mut app.cx, |navigation, cx| {
        navigation.open_tools_of(&slice, by_failure_rate(), cx);
    });
    app.draw();
    step(&mut app, Way::Back);
    assert_eq!(app.shown_page(), "Efficiency");

    app.press_with_main_modifier("4");

    let asked = serve(&mut app, &made);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].name, "Read");
    assert_eq!(selected(&mut app), ["Read"]);
}

#[gpui_kit::test]
async fn a_tool_takes_no_focus_once_the_page_that_it_was_opened_on_has_been_left(cx: &mut TestAppContext) {
    let made = with_failures_of_read();
    let mut app = open_and_wait_for_the_first_tool(&made, cx).await;
    app.press_with_main_modifier("5");
    app.press_with_main_modifier("4");

    serve(&mut app, &made);

    assert_eq!(selected(&mut app), ["Read"]);
    assert_eq!(app.focused().as_deref(), Some("Tools"));
}
