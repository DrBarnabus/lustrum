use gpui_kit::{Quad, test::TestWindowExt};
use lustrum_model::{
    Compactions, Direction, EfficiencyBucket, Report, SessionColumn, SessionCompaction, Tokens, Tool, ToolKind,
    ToolReport, ToolRow, ToolTotals,
};

use super::*;
use crate::data::SharedFilter;

const HIT_RATE: &str = "Cache hit rate per ";
const COMPACTIONS: &str = "Compactions, by context size, ";
const FAILURE_RATE: &str = "Tool calls that failed per ";
const DAY: Timestamp = 86_400_000;
/// 2026-12-29.
const TODAY: Timestamp = 1_798_502_400_000;

/// The number of days ago, tokens from the cache and all tokens, and failed and all calls.
type Day = (i64, [u64; 2], [u64; 2]);

/// Nothing happened on the other days of the 30.
fn of_days(days: &[Day]) -> Efficiency {
    let bucket = |ago: i64| {
        let found = days.iter().find(|(day, ..)| *day == ago);
        let ([cached, tokens], [failed, calls]) = found.map_or_else(Default::default, |day| (day.1, day.2));
        EfficiencyBucket {
            starts_at: TODAY - ago * DAY,
            tokens: Tokens {
                cache_read: cached,
                input: tokens - cached,
                output: 77,
                ..Tokens::default()
            },
            succeeded_tool_calls: calls - failed,
            failed_tool_calls: failed,
        }
    };
    Efficiency {
        buckets: (0..30).rev().map(bucket).collect(),
        ..made_up::without_findings()
    }
}

/// The highest failure rate and the lowest cache hit rate are on 20 December.
fn two_days() -> Efficiency {
    of_days(&[(9, [80, 100], [3, 10]), (2, [2_900, 2_900], [0, 90])])
}

fn compaction(number: u64, tokens_before: Option<u64>) -> SessionCompaction {
    SessionCompaction {
        session: session_of(number),
        thread: ThreadId::Main,
        id: format!("compaction-{number}"),
        occurred_at: AFTERNOON + number as Timestamp * 1_000,
        triggered_by: None,
        tokens_before,
        tokens_after: None,
    }
}

fn with_compactions(all: impl IntoIterator<Item = SessionCompaction>) -> Efficiency {
    Efficiency {
        compactions: made_up::compactions(all.into_iter().collect()),
        ..two_days()
    }
}

/// Gives the chart the focus by keyboard, on the mark that it begins with.
#[track_caller]
fn focus(app: &mut App, chart: &str) {
    for _ in 0..30 {
        if element(app, chart).focused() == Some(true) {
            return;
        }
        app.press("tab");
    }
    panic!("the keyboard doesn't reach {chart}");
}

fn filter_dates(app: &App) -> Dates {
    app.data
        .filter
        .read_with(&app.cx, |filter: &SharedFilter, _| filter.chosen().dates)
}

fn on(day: i8) -> Dates {
    let day = date(2026, 12, day);
    Dates::Between { first: day, last: day }
}

#[gpui_kit::test]
async fn each_trend_has_the_value_of_the_whole_period(cx: &mut TestAppContext) {
    let mut app = open_with(two_days(), cx).await;
    for name in [
        // 2,980 of 3,000, and not the mean of the two days.
        "Cache hit rate: 99.3%, lowest on 20 Dec. From the cache: 2,980 of 3,000 context tokens",
        "Compactions, by context size: 0",
        "Tool calls that failed: 3.0%, 3 of 100. Failed: 3 of 100 finished calls. In the chart: Highest on 20 Dec",
        HIT_RATE,
        COMPACTIONS,
        FAILURE_RATE,
    ] {
        element(&mut app, name);
    }
    let words = bounds(&mut app, "Cache hit rate: ").center();
    let details = app.hover(words);
    let from_cache = ["From the cache", "2,980 of 3,000 context tokens"];
    assert!(details.windows(2).any(|pair| pair == from_cache), "{details:?}");
}

#[gpui_kit::test]
async fn without_any_value_a_trend_says_what_is_missing(cx: &mut TestAppContext) {
    let nothing = Efficiency {
        compactions: made_up::compactions(vec![compaction(1, None)]),
        ..of_days(&[])
    };
    let mut app = open_with(nothing, cx).await;
    for whole in [
        "Cache hit rate: -, No context tokens",
        "Compactions, by context size: 1",
        "Tool calls that failed: -, No finished calls",
    ] {
        assert_eq!(element(&mut app, whole).label(), Some(whole));
    }
    element(&mut app, "1 without a known size has no dot");
}

#[gpui_kit::test]
async fn a_day_of_the_cache_hit_rate_leads_to_its_sessions(cx: &mut TestAppContext) {
    let mut app = open_with(two_days(), cx).await;
    focus(&mut app, HIT_RATE);
    for _ in 0..9 {
        app.press("left");
    }
    press(&mut app, "enter");

    assert_eq!(app.shown_page(), "Sessions");
    assert_eq!(filter_dates(&app), on(20));
    let asked = app.service.take(|request| matches!(request, Request::Sessions(_)));
    let [Request::Sessions(request)] = &asked.iter().map(|asked| &asked.request).collect::<Vec<_>>()[..] else {
        panic!("the page asks once, for the day and the order together");
    };
    assert_eq!(
        (request.sort_by, request.direction),
        (SessionColumn::CacheHitRate, Direction::Ascending)
    );
    assert_eq!(request.filter.dates.first, Some(date(2026, 12, 20)));
}

fn tool_row(name: &str, succeeded: u64, failed: u64) -> ToolRow {
    ToolRow {
        tool: Tool {
            name: name.to_owned(),
            kind: ToolKind::Other,
            mcp_server: None,
        },
        totals: ToolTotals {
            calls: succeeded + failed,
            succeeded,
            failed,
            ..ToolTotals::ZERO
        },
    }
}

#[gpui_kit::test]
async fn a_day_of_failures_leads_to_the_tool_that_failed_most_on_it(cx: &mut TestAppContext) {
    let mut app = open_with(two_days(), cx).await;
    // A tool that is chosen already is none of the day's.
    let earlier = ToolReport {
        period: None,
        total: ToolTotals::ZERO,
        rows: vec![tool_row("Fetch", 60, 1)],
    };
    app.press_with_main_modifier("4");
    let asked = app
        .service
        .take(|request| matches!(request, Request::Report(_)))
        .remove(0);
    asked.answer(Answer::Report(Report::Tools(earlier)), as_of(0));
    draw(&mut app);
    app.service.take(|request| matches!(request, Request::Tool(_)));
    app.press_with_main_modifier("5");
    draw(&mut app);

    // The room of the bars begins after 40 px of labels.
    let chart = bounds(&mut app, FAILURE_RATE);
    let left = chart.left() + px(40.);
    let at = |ago: f32| point(left + (chart.right() - left) * ((29.5 - ago) / 30.), chart.center().y);
    app.cx.update(|window, cx| window.drag(at(5.), at(5.), cx));
    draw(&mut app);
    assert_eq!(app.shown_page(), "Efficiency", "nothing ran on that day");

    app.cx.update(|window, cx| window.drag(at(9.), at(9.), cx));
    draw(&mut app);
    assert_eq!(app.shown_page(), "Tools");
    assert_eq!(filter_dates(&app), on(20));
    let report = ToolReport {
        period: Some(Period {
            first: date(2026, 12, 20),
            last: date(2026, 12, 20),
        }),
        total: ToolTotals::ZERO,
        rows: vec![tool_row("Fetch", 6, 1), tool_row("Notify", 1, 2)],
    };
    assert!(
        app.service
            .take(|request| matches!(request, Request::Tool(_)))
            .is_empty()
    );
    let mut asked = app.service.take(|request| matches!(request, Request::Report(_)));
    assert_eq!(asked.len(), 1);
    let Request::Report(request) = &asked[0].request else {
        unreachable!()
    };
    assert_eq!(request.filter.dates.first, Some(date(2026, 12, 20)));
    asked.remove(0).answer(Answer::Report(Report::Tools(report)), as_of(0));
    draw(&mut app);

    let asked = app.service.take(|request| matches!(request, Request::Tool(_)));
    let names = asked.iter().map(|asked| match &asked.request {
        Request::Tool(request) => request.name.as_str(),
        other => panic!("{other:?}"),
    });
    assert_eq!(names.collect::<Vec<_>>(), ["Notify"]);
    assert_eq!(element(&mut app, "Notify. ").selected(), Some(true));
    assert!(focused(&mut app).starts_with("Notify. "));
}

#[gpui_kit::test]
async fn a_day_of_an_older_answer_never_widens_the_filter(cx: &mut TestAppContext) {
    let mut app = open_with(two_days(), cx).await;
    let change = |chosen: &mut Chosen| chosen.dates = Dates::LastDays(7);
    app.data
        .filter
        .update(&mut app.cx, |filter, cx| filter.change(change, cx));
    draw(&mut app);

    focus(&mut app, HIT_RATE);
    for _ in 0..9 {
        app.press("left");
    }
    press(&mut app, "enter");
    assert_eq!(app.shown_page(), "Efficiency");
    assert_eq!(filter_dates(&app), Dates::LastDays(7));

    for _ in 0..7 {
        app.press("right");
    }
    press(&mut app, "enter");
    assert_eq!(app.shown_page(), "Sessions");
    assert_eq!(filter_dates(&app), on(27));
}

#[gpui_kit::test]
async fn a_compaction_opens_in_its_session_and_leads_back(cx: &mut TestAppContext) {
    let session = afternoon_page();
    let mut app = open_with(made_up::efficiency(&session), cx).await;
    let of_session: Vec<_> = session.threads[0].compactions.iter().collect();
    let title = "Move the tide tables to the new importer, Main thread";
    focus(&mut app, COMPACTIONS);
    let mut opened = Vec::new();
    for _ in 0..30 {
        let is_of_session = find(&mut app, "22 Dec, 14:").is_some_and(|dot| dot.label().unwrap().contains(title));
        if is_of_session {
            press(&mut app, "enter");
            assert_eq!(app.shown_page(), "Session");
            let mut asked = app.service.take(|request| matches!(request, Request::Session(_)));
            asked
                .remove(0)
                .answer(Answer::Session(Box::new(session.clone())), as_of(0));
            draw(&mut app);
            let shown = app.frame.read_with(&app.cx, |frame, _| frame.session.clone()).unwrap();
            let selection = shown.read_with(&app.cx, |page, cx| {
                page.timeline()
                    .and_then(|timeline| timeline.read(cx).selection().cloned())
            });
            match selection {
                Some(Selection::Compaction { id, .. }) => opened.push(id),
                other => panic!("{other:?}"),
            }
            press(&mut app, "escape");
            press(&mut app, "escape");
            assert_eq!(app.shown_page(), "Efficiency");
            assert_eq!(element(&mut app, COMPACTIONS).focused(), Some(true));
        }
        press(&mut app, "left");
    }
    let expected: Vec<_> = of_session
        .iter()
        .rev()
        .map(|compaction| compaction.id.clone())
        .collect();
    assert_eq!(opened, expected);
}

#[gpui_kit::test]
async fn a_compaction_of_a_subagent_names_the_type_of_that_one(cx: &mut TestAppContext) {
    let subagent = |id: &str, subagent_type: &str| NamedSubagent {
        id: id.to_owned(),
        subagent_type: Some(subagent_type.to_owned()),
    };
    let of_subagent = SessionCompaction {
        thread: ThreadId::Subagent("pear".to_owned()),
        ..compaction(1, Some(150_000))
    };
    let efficiency = Efficiency {
        sessions: vec![NamedSession {
            session: session_of(1),
            title: Some("Tides".to_owned()),
            project: None,
            subagents: vec![subagent("fig", "Explore"), subagent("pear", "code-reviewer")],
        }],
        ..with_compactions([of_subagent])
    };
    let mut app = open_with(efficiency, cx).await;
    focus(&mut app, COMPACTIONS);
    let dot = element(&mut app, "22 Dec, 14:00");
    assert!(
        dot.label().unwrap().ends_with(", Tides, code-reviewer"),
        "{:?}",
        dot.label()
    );
}

#[gpui_kit::test]
async fn dots_are_explained_if_there_are_any_and_there_is_room(cx: &mut TestAppContext) {
    let mut app = open_with(two_days(), cx).await;
    let is_explained = |app: &mut App, width| {
        resize(app, width, 700.);
        // No compaction is of a subagent, so only the explanation has a ring.
        app.cx.update(|window, cx| {
            let is_ring = |quad: &Quad| quad.border_color == cx.colours().slate && quad.border_widths.top.0 > 0.;
            window.painted_quads().iter().any(is_ring)
        })
    };
    assert!(!is_explained(&mut app, 1360.));
    renew(&mut app, with_compactions([compaction(1, Some(150_000))]), 1);
    assert!(is_explained(&mut app, 1360.));
    assert!(!is_explained(&mut app, 900.));
}

#[gpui_kit::test]
async fn an_update_leaves_the_focus_on_the_same_compaction(cx: &mut TestAppContext) {
    let dots = |numbers: std::ops::Range<u64>| numbers.map(|number| compaction(number, Some(100_000 + number * 1_000)));
    let mut app = open_with(with_compactions(dots(5..9)), cx).await;
    focus(&mut app, COMPACTIONS);
    press(&mut app, "left");
    let on_dot = |app: &mut App| {
        app.names_of(Role::Button, |button| {
            button
                .label()
                .is_some_and(|name| name.contains("size after it not known"))
        })
    };
    let before = on_dot(&mut app);
    assert!(before.len() == 1 && before[0].contains("107K"), "{before:?}");
    renew(&mut app, with_compactions(dots(1..20)), 1);
    assert_eq!(on_dot(&mut app), before);
    element(&mut app, "Compactions, by context size: 19, median 110K");
}

#[gpui_kit::test]
async fn compactions_without_a_dot_are_said_to_have_none(cx: &mut TestAppContext) {
    let unknown = |number: u64| (!number.is_multiple_of(400)).then_some(150_000);
    let mut app = open_with(made_up::many_compactions(&afternoon_page()), cx).await;
    element(&mut app, "Compactions, by context size: 1,234, median ");
    element(&mut app, "Latest 1,000 only, 10 without a size");

    let cases = [
        (
            with_compactions((1..=1_001).map(|number| compaction(number, Some(150_000)))),
            Some("Only the latest 1,000 have a dot"),
        ),
        (
            with_compactions((1..=900).map(|number| compaction(number, unknown(number)))),
            Some("2 without a known size have no dot"),
        ),
        (
            with_compactions((1..=1_000).map(|number| compaction(number, Some(150_000)))),
            None,
        ),
    ];
    for (changed_at, (all, note)) in (1..).zip(cases) {
        renew(&mut app, all, changed_at);
        let notes = ["Only the latest", "2 without", "Latest"];
        let said = notes.iter().find_map(|start| find(&mut app, start));
        let said = said.and_then(|said| said.label().map(str::to_owned));
        assert_eq!(said.as_deref(), note);
    }
}

#[gpui_kit::test]
async fn the_trends_keep_to_their_columns_at_every_width(cx: &mut TestAppContext) {
    let mut app = open_with(made_up::many_compactions(&afternoon_page()), cx).await;
    let names = [
        "Cache hit rate: ",
        "Compactions, by context size: ",
        "Tool calls that failed: ",
    ];
    for scale in [1.25, 1.5] {
        app.cx.simulate_scale_factor_change(scale);
        for (width, column) in [(900., 204.), (1360., 357.)] {
            resize(&mut app, width, 700.);
            let columns = names.map(|name| bounds(&mut app, name));
            for pair in columns.windows(2) {
                let gap = pair[1].left() - pair[0].right();
                assert!((gap - size::COLUMN_GAP).abs() < px(1.5), "{scale} {width}: {gap:?}");
            }
            assert!((columns[0].size.width - px(column)).abs() < px(2.), "{scale} {width}");
            let note = bounds(&mut app, "Latest 1,000 only");
            assert!(note.right() > columns[1].right(), "it may use the gap as well");
            assert!(
                note.right() <= columns[2].left(),
                "{scale} {width}: {note:?} {columns:?}"
            );
            let below = bounds(&mut app, "Findings by rule");
            assert!(note.bottom() <= below.top(), "{scale} {width}");
            assert!(note.top() >= bounds(&mut app, COMPACTIONS).bottom(), "{scale} {width}");
        }
    }
}

#[gpui_kit::test]
async fn the_trends_are_there_without_findings_and_not_without_anything(cx: &mut TestAppContext) {
    let mut app = open_with(two_days(), cx).await;
    element(&mut app, "Trends");
    element(&mut app, "No findings in these 30 days");
    let quiet = Efficiency {
        compactions: Compactions::default(),
        ..made_up::nothing()
    };
    renew(&mut app, quiet, 1);
    assert!(find(&mut app, "Trends").is_none());
}
