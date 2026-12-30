mod trends;

use std::{rc::Rc, time::Duration};

use gpui_kit::{
    Bounds, Context, InputEvent, IntoElement, ParentElement, Pixels, Point, Render, Role, ScrollDelta, ScrollEvent,
    ScrollHandle, Styled, TestAppContext, Window, div, point, px, size,
    test::{ElementSnapshot, TestEventExt, TestQueryExt},
};
use jiff::civil::date;
use lustrum_model::{
    Efficiency, Evidence, Finding, Involved, NamedSession, NamedSubagent, Period, Remaining, Rule, SessionDetail,
    SessionKey, ThreadId, Timestamp,
};
use lustrum_protocol::{Answer, Request, RequestError};

use super::{
    EDGE, list,
    rules::{self, Totals, name},
    size,
};
use crate::{
    data::{
        Chosen, Dates,
        stand_in::{SetClock, as_of, healthy},
    },
    navigation::Page,
    test_app::{App, a_session},
    timeline::{Selection, made_up::afternoon_page},
    ui::{ActiveColours, GAP_BEFORE_NUMBER},
};

#[path = "../../../examples/made_up_service/efficiency.rs"]
mod made_up;

const DOLLAR: u64 = 1_000_000_000;
/// 2026-12-22, 14:00 UTC.
const AFTERNOON: Timestamp = 1_797_948_000_000;

async fn open_with(efficiency: Efficiency, cx: &mut TestAppContext) -> App {
    let mut app = App::open(cx).await;
    app.navigation().update(&mut app.cx, |navigation, cx| {
        navigation.open_page(Page::Efficiency, cx);
    });
    app.cx.run_until_parked();
    serve(&mut app, efficiency, 0);
    app
}

#[track_caller]
fn serve(app: &mut App, efficiency: Efficiency, changed_at: i64) {
    let asked = app.service.next();
    assert!(matches!(asked.request, Request::Efficiency(_)), "{:?}", asked.request);
    asked.answer(Answer::Efficiency(efficiency), as_of(changed_at));
    draw(app);
}

/// The data changes, so the page asks again and gets this.
#[track_caller]
fn renew(app: &mut App, efficiency: Efficiency, changed_at: i64) {
    app.service.tell(as_of(changed_at));
    app.cx.run_until_parked();
    serve(app, efficiency, changed_at);
}

fn draw(app: &mut App) {
    app.draw();
    app.draw();
}

fn resize(app: &mut App, width: f32, height: f32) {
    app.cx.simulate_resize(size(px(width), px(height)));
    draw(app);
}

fn find(app: &mut App, start: &str) -> Option<ElementSnapshot> {
    app.cx.update(|window, _| {
        window
            .elements()
            .into_iter()
            .find(|element| element.label().is_some_and(|label| label.starts_with(start)))
    })
}

#[track_caller]
fn element(app: &mut App, start: &str) -> ElementSnapshot {
    find(app, start).unwrap_or_else(|| panic!("nothing is called {start}"))
}

#[track_caller]
fn bounds(app: &mut App, start: &str) -> Bounds<Pixels> {
    element(app, start).bounds()
}

#[track_caller]
fn click(app: &mut App, start: &str) {
    let name = element(app, start).label().unwrap().to_owned();
    app.click(&name);
    draw(app);
}

fn focused(app: &mut App) -> String {
    app.focused().unwrap_or_default()
}

#[track_caller]
fn tab_to(app: &mut App, start: &str) {
    let name = element(app, start).label().unwrap().to_owned();
    app.tab_to(&name);
    draw(app);
}

/// With `Tab` to the list and from there with the arrows.
#[track_caller]
fn reach(app: &mut App, start: &str) {
    for _ in 0..20 {
        let name = focused(app);
        let path = app.focused_path(&name);
        if path.is_some_and(|path| path.contains("findings")) {
            break;
        }
        app.press("tab");
    }
    app.press("home");
    for _ in 0..100 {
        if focused(app).starts_with(start) {
            return draw(app);
        }
        app.press("down");
    }
    panic!("the arrows don't reach {start}");
}

fn press(app: &mut App, key: &str) {
    app.press(key);
    draw(app);
}

fn point_at(app: &mut App, at: Point<Pixels>) {
    app.cx.update(|window, cx| window.pointer_move(at, None, cx));
    draw(app);
}

/// Scrolls down with the pointer over the rules or the head of the list, where it is on no finding.
fn scroll_down(app: &mut App, by: f32) {
    let at = point(px(180.), px(90.));
    app.cx.update(|window, cx| {
        window.pointer_move(at, None, cx);
        let event = ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.), px(-by))),
            ..ScrollEvent::default()
        };
        window.dispatch_event(event.to_platform_input(), cx);
    });
    draw(app);
}

fn failures(number: u64) -> Finding {
    let evidence = Evidence::RepeatedFailure {
        tool: "Fetch".to_owned(),
        descriptor: Some(format!("address {number}")),
        failures: number,
    };
    let at = AFTERNOON + number as Timestamp * 60_000;
    made_up::finding(
        session_of(number),
        Some(ThreadId::Main),
        evidence,
        [at, at + 60_000],
        None,
    )
}

fn session_of(number: u64) -> SessionKey {
    SessionKey {
        id: format!("session-{number}"),
        ..a_session()
    }
}

fn low_cache_hit(session: &str, messages: u64, avoidable: Option<u64>) -> Finding {
    let session = SessionKey {
        id: session.to_owned(),
        ..a_session()
    };
    let evidence = Evidence::LowCacheHit {
        messages,
        cache_read_tokens: 10_000,
        uncached_tokens: 190_000,
        after_5m_lifetime: 0,
        after_1h_lifetime: 0,
    };
    let times = [AFTERNOON, AFTERNOON + 60_000];
    made_up::finding(session, Some(ThreadId::Main), evidence, times, avoidable)
}

fn of(findings: impl IntoIterator<Item = Finding>) -> Efficiency {
    made_up::of(findings.into_iter().collect(), Vec::new(), Vec::new())
}

/// The more failures, the higher in the list.
fn row(number: u64) -> String {
    format!("Fetch of address {number} failed ")
}

#[gpui_kit::test]
async fn each_rule_has_its_totals_and_all_findings_are_listed_first(cx: &mut TestAppContext) {
    let mut app = open_with(made_up::efficiency(&afternoon_page()), cx).await;

    let rows = app.names_of(Role::Row, |row| row.label().is_some_and(|name| !name.is_empty()));
    let starts = [
        "All. Count: 184. Sessions: 8. Avoidable: at most $289.56 *. 3 without a price",
        "Low cache hit rate. Count: 172. Sessions: 8. Avoidable: at most $289.56 *. 3 without a price. Messages with",
        "Slow calls. Count: 5. Sessions: 5. A tool call ran",
        "Very large results. Count: 2.",
        "Failures in a row. Count: 3.",
        "Several compactions. Count: 2.",
        "Repeated reads. Count: 0. Sessions: 0.",
    ];
    assert_eq!(rows.len(), starts.len(), "{rows:#?}");
    for (row, start) in rows.iter().zip(starts) {
        assert!(row.starts_with(start), "{row}");
    }
    for name in [
        "* 3 without a price. Each finding is shown whole, with what is outside these dates or this filter.",
        "The highest avoidable cost first, then the most calls or messages",
        "184 findings",
        "The first 100 of 184. Narrow the dates or the filter for the rest.",
        "Low cache hit rate in 12 messages, 11 of them over 5 minutes after the one before. Rebuild the search index in \
         the background. general-purpose, 29 Dec, 11:02 to 15:15. at most $21.84. Messages with a large context",
    ] {
        element(&mut app, name);
    }
    assert_eq!(element(&mut app, "All. ").selected(), Some(true));
}

#[test]
fn a_cost_claims_no_more_than_is_known() {
    let said = |efficiency: &Efficiency, rule| Totals::of(efficiency, rule).cost.short();
    let low = Some(Rule::LowCacheHit);

    let some = of([
        low_cache_hit("a", 2, Some(DOLLAR)),
        low_cache_hit("b", 1, None),
        failures(3),
    ]);
    assert_eq!([said(&some, None), said(&some, low)], ["at most $1.00 *"; 2]);
    assert_eq!(said(&some, Some(Rule::RepeatedFailure)), "");
    assert_eq!(
        Totals::of(&some, low).cost.exactly().as_deref(),
        Some("At most $1.00, 1 without a price")
    );
    assert_eq!(Totals::of(&some, Some(Rule::RepeatedFailure)).cost.exactly(), None);

    let unknown = of([low_cache_hit("a", 2, None), failures(3)]);
    assert_eq!([said(&unknown, None), said(&unknown, low)], ["No price"; 2]);
    assert_eq!(
        Totals::of(&unknown, low).cost.exactly().as_deref(),
        Some("1 without a price")
    );

    let free = of([low_cache_hit("a", 2, Some(0)), low_cache_hit("b", 2, None)]);
    assert_eq!(said(&free, low), "at most $0.00 *");

    let none = of([failures(3)]);
    assert_eq!([said(&none, None), said(&none, low)], [""; 2]);
}

#[gpui_kit::test]
async fn a_finding_without_a_price_says_so(cx: &mut TestAppContext) {
    let mut app = open_with(of([low_cache_hit("a", 1, None)]), cx).await;
    element(
        &mut app,
        "Low cache hit rate in 1 message. Untitled session. Main thread, 22 Dec, 14:00 to 14:01. No price. ",
    );
    element(&mut app, "1 finding");
    element(&mut app, "Each finding is shown whole");
}

#[gpui_kit::test]
async fn a_rule_is_chosen_by_mouse_and_by_keyboard_without_another_question(cx: &mut TestAppContext) {
    let mut app = open_with(made_up::efficiency(&afternoon_page()), cx).await;

    click(&mut app, "Failures in a row. ");
    assert_eq!(element(&mut app, "Failures in a row. ").selected(), Some(true));
    assert_eq!(element(&mut app, "All. ").selected(), None);
    element(&mut app, "3 findings");
    element(&mut app, "The most failures first");
    element(
        &mut app,
        "cargo test failed 5 times in a row. Find why the nightly import doubles rows. Main thread, 15 Dec, 14:20 to \
         14:41. Calls of one tool",
    );
    assert!(find(&mut app, "Low cache hit rate in").is_none());
    assert!(find(&mut app, "The first ").is_none());

    press(&mut app, "down");
    press(&mut app, "enter");
    element(
        &mut app,
        "4 compactions, 1 in subagents. Rebuild the search index in the background. 23 Dec, 11:00 to 15:38. The \
         largest context before one was 304K. ",
    );
    press(&mut app, "home");
    press(&mut app, "enter");
    element(&mut app, "184 findings");
    assert!(app.service.is_asked_nothing());
}

#[gpui_kit::test]
async fn the_chosen_rule_stays_when_it_has_no_findings_any_more(cx: &mut TestAppContext) {
    let mut app = open_with(of([failures(3), low_cache_hit("a", 1, Some(DOLLAR))]), cx).await;
    click(&mut app, "Failures in a row. ");

    renew(&mut app, of([low_cache_hit("a", 1, Some(DOLLAR))]), 1);
    assert_eq!(element(&mut app, "Failures in a row. Count: 0").selected(), Some(true));
    element(&mut app, "No such findings in these 30 days. The other rules have 1.");

    renew(&mut app, of([failures(3)]), 2);
    element(&mut app, &row(3));
}

/// [`afternoon_page`] with a finding of every rule, each with the place among what it involves that it leads to.
fn afternoon_with_every_rule() -> (SessionDetail, Vec<(Finding, usize)>) {
    let mut session = afternoon_page();
    let found = |session: &SessionDetail, thread: usize, calls: &[usize], evidence| {
        let thread = &session.threads[thread];
        let involved = calls.iter().map(|&at| Involved {
            thread: thread.thread.clone(),
            id: thread.tool_calls[at].id.clone(),
            occurred_at: thread.tool_calls[at].started_at,
        });
        let involved: Vec<_> = involved.collect();
        Finding {
            session: session.summary.session.clone(),
            thread: Some(thread.thread.clone()),
            evidence,
            first_at: involved[0].occurred_at,
            last_at: involved[involved.len() - 1].occurred_at,
            involved,
            avoidable_nanodollars: None,
        }
    };
    let reads = |session: &SessionDetail, thread: usize| -> Vec<usize> {
        let calls = session.threads[thread].tool_calls.iter().enumerate();
        calls
            .filter(|(_, call)| call.tool == "Read")
            .map(|(at, _)| at)
            .collect()
    };

    let of_subagent = reads(&session, 1);
    for (at, bytes) in [(of_subagent[0], 120_000), (of_subagent[1], 674_000)] {
        session.threads[1].tool_calls[at].result_bytes = Some(bytes);
    }
    let large = Evidence::OversizedResult {
        tool: "Read".to_owned(),
        results: 2,
        largest_bytes: 674_000,
        total_bytes: 794_000,
    };
    let large = found(&session, 1, &of_subagent[..2], large);
    let of_main = reads(&session, 0);
    let repeated = Evidence::RepeatedRead {
        path: "/home/dev/tidewater/tides.csv".to_owned(),
        reads: 4,
        result_bytes: 18_000,
    };
    let repeated = found(&session, 0, &of_main[..4], repeated);

    let findings = session.findings.first.iter().cloned().map(|finding| (finding, 0));
    // The one about large results is about the largest.
    let findings = findings.chain([(large, 1), (repeated, 0)]).collect();
    (session, findings)
}

#[gpui_kit::test]
async fn a_finding_of_each_rule_opens_its_place_in_the_session(cx: &mut TestAppContext) {
    let (session, of_each_rule) = afternoon_with_every_rule();
    let mut rules: Vec<_> = of_each_rule
        .iter()
        .map(|(finding, _)| finding.evidence.rule())
        .collect();
    rules.sort_unstable();
    assert_eq!(rules, Rule::ALL);

    let findings = of_each_rule.iter().map(|(finding, _)| finding.clone());
    let findings = findings.chain((5..60).map(failures));
    let tools = session.tools.iter().map(|row| row.tool.clone()).collect();
    let mut app = open_with(made_up::of(findings.collect(), tools, Vec::new()), cx).await;
    // So that the rules stay in view.
    resize(&mut app, 1360., 3_200.);
    for (finding, leads_to) in &of_each_rule {
        let rule = finding.evidence.rule();
        click(&mut app, &format!("{}. Count", name(Some(rule))));
        let zone = jiff::tz::TimeZone::UTC;
        let title = crate::findings::words(finding, &session, &zone).title;
        let listed = element(&mut app, &title).label().unwrap().to_owned();
        reach(&mut app, &listed);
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
        assert_eq!(selection, Some(Selection::involved(rule, &finding.involved[*leads_to])));

        press(&mut app, "escape");
        press(&mut app, "escape");
        assert_eq!(app.shown_page(), "Efficiency");
        assert_eq!(focused(&mut app), listed);
    }
}

#[gpui_kit::test]
async fn the_way_back_leads_to_the_same_finding_although_others_have_come(cx: &mut TestAppContext) {
    let mut app = open_with(of((3..80).map(failures)), cx).await;
    resize(&mut app, 900., 520.);
    tab_to(&mut app, &row(79));
    for _ in 0..30 {
        app.press("down");
    }
    draw(&mut app);
    let before = bounds(&mut app, &row(49));

    press(&mut app, "enter");
    assert_eq!(app.shown_page(), "Session");
    app.service.tell(as_of(1));
    press(&mut app, "escape");
    assert!(focused(&mut app).starts_with(&row(49)));
    assert_eq!(bounds(&mut app, &row(49)), before);

    let _session = app.service.take(|request| matches!(request, Request::Session(_)));
    serve(&mut app, of((3..85).map(failures)), 1);
    assert!(focused(&mut app).starts_with(&row(49)));
    assert_eq!(bounds(&mut app, &row(49)), before);
}

#[gpui_kit::test]
async fn an_update_moves_nothing_that_has_been_scrolled_to(cx: &mut TestAppContext) {
    let is_at = |app: &mut App, number, top: Pixels| (bounds(app, &row(number)).top() - top).abs() < px(0.01);
    let mut changed_at = 0;
    let mut app = open_with(of((10..80).map(failures)), cx).await;
    for (scale, width) in [(1.25, 900.), (1.25, 1360.), (1.5, 900.), (1.5, 1360.), (2., 900.)] {
        app.cx.simulate_scale_factor_change(scale);
        resize(&mut app, width, 520.);
        scroll_down(&mut app, 1_403.);
        let seen = bounds(&mut app, "Efficiency").top() + size::TOP_BAR_HEIGHT;
        let read = (10..80)
            .rev()
            .find(|number| bounds(&mut app, &row(*number)).top() >= seen)
            .unwrap();
        let before = bounds(&mut app, &row(read)).top();
        let last = bounds(&mut app, &row(read - 4)).top();

        // Seven above, one of which had been there, and one gone.
        let changed = (10..87).filter(|number| *number != 79).map(failures);
        changed_at += 1;
        renew(&mut app, of(changed), changed_at);
        assert!(is_at(&mut app, read, before), "{scale} {width}");
        assert!(is_at(&mut app, read - 4, last), "{scale} {width}");

        changed_at += 1;
        renew(&mut app, of((10..80).map(failures)), changed_at);
        assert!(is_at(&mut app, read, before), "{scale} {width}");
        scroll_down(&mut app, -10_000.);
    }
}

#[gpui_kit::test]
async fn what_the_pointer_or_the_focus_is_on_stays_where_it_is(cx: &mut TestAppContext) {
    let mut app = open_with(of((10..80).map(failures)), cx).await;
    resize(&mut app, 1360., 520.);
    let under = bounds(&mut app, &row(77));
    point_at(&mut app, under.center());
    renew(&mut app, of((10..82).map(failures)), 1);
    assert_eq!(bounds(&mut app, &row(77)), under, "under the pointer");

    point_at(&mut app, point(px(180.), px(90.)));
    reach(&mut app, &row(79));
    let focused_row = bounds(&mut app, &row(79));
    renew(&mut app, of((10..90).map(failures)), 2);
    assert_eq!(bounds(&mut app, &row(79)), focused_row, "with the focus");
    assert!(focused(&mut app).starts_with(&row(79)));
}

#[gpui_kit::test]
async fn a_focused_finding_out_of_sight_stays_there(cx: &mut TestAppContext) {
    let mut app = open_with(of((10..80).map(failures)), cx).await;
    resize(&mut app, 1360., 520.);
    reach(&mut app, &row(79));
    press(&mut app, "pagedown");
    press(&mut app, "pagedown");
    let read = bounds(&mut app, &row(60));
    renew(&mut app, of((10..82).map(failures)), 1);
    assert_eq!(bounds(&mut app, &row(60)), read);
    assert!(focused(&mut app).starts_with(&row(79)));
}

#[gpui_kit::test]
async fn a_click_during_an_update_opens_what_was_pressed(cx: &mut TestAppContext) {
    let mut app = open_with(of((10..80).map(failures)), cx).await;
    let pressed = bounds(&mut app, &row(77)).center();
    app.cx.update(|window, cx| {
        window.pointer_move(pressed, None, cx);
        window.pointer_down(pressed, gpui_kit::MouseButton::Left, cx);
    });
    renew(&mut app, of((10..82).filter(|number| *number != 78).map(failures)), 1);
    app.cx
        .update(|window, cx| window.pointer_up(pressed, gpui_kit::MouseButton::Left, cx));
    draw(&mut app);
    assert_eq!(app.shown_page(), "Session");
    let opened = app
        .navigation()
        .read_with(&app.cx, |navigation, _| navigation.session().cloned());
    assert_eq!(opened, Some(session_of(77)));
}

/// Scrolls the first of 70 failures up to this height, and returns where it is then.
#[track_caller]
fn scroll_first_to(app: &mut App, top: f32) -> Bounds<Pixels> {
    let by = f32::from(bounds(app, &row(79)).top()) - top;
    assert!(by > 0., "it is {by} px below");
    scroll_down(app, by);
    let first = bounds(app, &row(79));
    assert!((first.top() - px(top)).abs() < px(1.), "{first:?}");
    first
}

#[gpui_kit::test]
async fn an_update_moves_nothing_once_the_start_of_the_list_has_been_scrolled_to(cx: &mut TestAppContext) {
    let mut app = open_with(of((10..80).map(failures)), cx).await;
    for (changed_at, width) in [(1, 900.), (3, 1360.)] {
        resize(&mut app, width, 700.);
        let first = scroll_first_to(&mut app, 100.);
        renew(&mut app, of((10..82).map(failures)), changed_at);
        assert_eq!(bounds(&mut app, &row(79)), first, "{width}");

        scroll_down(&mut app, -10_000.);
        renew(&mut app, of((10..80).map(failures)), changed_at + 1);
    }
}

#[gpui_kit::test]
async fn new_findings_come_into_view_while_the_list_is_only_beginning_to(cx: &mut TestAppContext) {
    let mut app = open_with(of((10..80).map(failures)), cx).await;
    resize(&mut app, 900., 520.);
    let first = scroll_first_to(&mut app, 322.);
    renew(&mut app, of((10..82).map(failures)), 1);
    assert_eq!(bounds(&mut app, &row(81)), first);
}

#[gpui_kit::test]
async fn new_findings_come_into_view_while_nobody_has_scrolled(cx: &mut TestAppContext) {
    let mut app = open_with(of((10..80).map(failures)), cx).await;
    point_at(&mut app, point(px(180.), px(90.)));
    let first = bounds(&mut app, &row(79));
    renew(&mut app, of((10..81).map(failures)), 1);
    assert_eq!(bounds(&mut app, &row(80)), first);
}

#[gpui_kit::test]
async fn when_the_focused_finding_goes_its_neighbour_gets_the_focus(cx: &mut TestAppContext) {
    let mut app = open_with(of((3..10).map(failures)), cx).await;
    click(&mut app, "Failures in a row. ");
    tab_to(&mut app, &row(9));
    press(&mut app, "down");
    press(&mut app, "down");
    assert!(focused(&mut app).starts_with(&row(7)));

    let without = |gone: u64| (3..14).filter(move |number| *number != gone).map(failures);
    renew(&mut app, of(without(7)), 1);
    assert!(focused(&mut app).starts_with(&row(6)), "{}", focused(&mut app));

    renew(&mut app, of([low_cache_hit("a", 1, None)]), 2);
    assert_eq!(focused(&mut app), "Findings: Failures in a row");
}

#[gpui_kit::test]
async fn another_filter_begins_at_the_top(cx: &mut TestAppContext) {
    let mut app = open_with(of((3..80).map(failures)), cx).await;
    resize(&mut app, 900., 520.);
    let top = bounds(&mut app, "All. ").top();
    scroll_down(&mut app, 900.);
    assert!(bounds(&mut app, "All. ").top() < top);

    let change = |chosen: &mut Chosen| chosen.dates = Dates::LastDays(7);
    app.data
        .filter
        .update(&mut app.cx, |filter, cx| filter.change(change, cx));
    app.cx.run_until_parked();
    serve(&mut app, of((3..70).map(failures)), 0);
    assert_eq!(bounds(&mut app, "All. ").top(), top);
}

#[gpui_kit::test]
async fn nothing_inefficient_is_said_in_words(cx: &mut TestAppContext) {
    let mut app = open_with(made_up::without_findings(), cx).await;
    element(
        &mut app,
        "No findings in these 30 days. Six fixed rules found nothing inefficient.",
    );
    element(&mut app, "All. Count: 0. Sessions: 0");
    assert!(find(&mut app, "Each finding is shown whole").is_none());

    let mut status = healthy();
    for source in &mut status.sources {
        source.up_to_date_since = None;
        source.remaining = Some(Remaining { files: 3, bytes: 30 });
    }
    app.service.set_status(status);
    draw(&mut app);
    element(&mut app, "No findings so far. Your history is still being imported.");
}

#[test]
fn the_days_without_findings_are_those_that_were_asked_for() {
    let none = made_up::without_findings();
    let title = |first, last| {
        let dates = lustrum_model::DateRange { first, last };
        let asked = lustrum_model::Filter::new("UTC", dates);
        list::none_words(&none, None, &asked, false).0
    };
    let day = |day| Some(date(2026, 12, day));
    assert_eq!(title(day(1), day(29)), "No findings in these 29 days");
    assert_eq!(title(day(29), day(29)), "No findings on 29 Dec 2026");
    assert_eq!(title(None, day(29)), "No findings");
}

#[gpui_kit::test]
async fn a_filter_that_lets_nothing_through_offers_a_way_out(cx: &mut TestAppContext) {
    let mut app = open_with(made_up::nothing(), cx).await;
    element(&mut app, "No session in these dates. ");
    assert!(app.has_button("Show all time"));
    assert!(find(&mut app, "All. ").is_none());

    let nothing_yet = Efficiency {
        period: None::<Period>,
        ..made_up::nothing()
    };
    renew(&mut app, nothing_yet, 1);
    element(&mut app, "No session has been recorded. ");
}

#[gpui_kit::test]
async fn a_failure_is_said_beside_what_is_known(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.navigation().update(&mut app.cx, |navigation, cx| {
        navigation.open_page(Page::Efficiency, cx);
    });
    app.cx.run_until_parked();
    app.service.next().refuse(RequestError::AnswerTooLarge);
    draw(&mut app);
    assert!(app.has_button("Try again"));
    assert!(find(&mut app, "All. ").is_none());

    app.click("Try again");
    app.cx.run_until_parked();
    serve(&mut app, of([failures(3)]), 0);
    assert!(!app.has_button("Try again"));

    app.service.tell(as_of(1));
    app.cx.run_until_parked();
    app.service.next().refuse(RequestError::AnswerTooLarge);
    draw(&mut app);
    assert!(app.has_button("Try again"));
    element(&mut app, &row(3));
}

#[gpui_kit::test]
async fn an_answer_to_older_dates_keeps_its_words_until_the_new_one_comes(cx: &mut TestAppContext) {
    let mut app = open_with(made_up::without_findings(), cx).await;
    let change = |chosen: &mut Chosen| chosen.dates = Dates::LastDays(7);
    app.data
        .filter
        .update(&mut app.cx, |filter, cx| filter.change(change, cx));
    app.pass(Duration::from_secs(1));
    element(&mut app, "No findings in these 30 days");
    serve(&mut app, made_up::without_findings(), 0);
    element(&mut app, "No findings in these 7 days");
}

#[gpui_kit::test]
async fn the_findings_are_beside_the_rules_or_below_them(cx: &mut TestAppContext) {
    let costly = low_cache_hit("a", 1_234, Some(12_345 * DOLLAR));
    let unknown = low_cache_hit("b", 2, None);
    let mut found = of([costly, unknown]);
    for of_rule in &mut found.by_rule {
        if of_rule.rule == Rule::LowCacheHit {
            of_rule.findings.total = 12_345;
        }
    }
    let mut app = open_with(found, cx).await;
    for scale in [1.25, 1.5] {
        app.cx.simulate_scale_factor_change(scale);
        for (width, is_beside) in [(1360., true), (900., false)] {
            resize(&mut app, width, 700.);
            let rules = bounds(&mut app, "Findings by rule");
            let findings = bounds(&mut app, "Low cache hit rate in 1,234 messages");
            assert_eq!(findings.left() > rules.right(), is_beside, "{scale} {width}");
            assert_eq!(findings.top() > rules.bottom(), !is_beside, "{scale} {width}");
            assert!(findings.right() <= px(width) - size::PAGE_PADDING + EDGE + px(1.));

            let (texts, cells) = app.cx.update(|window, _| {
                let elements = window.elements();
                let of_rows = |last: &str| -> Vec<_> {
                    let is_in_row = |element: &&ElementSnapshot| {
                        let path = format!("{:?}", element.path());
                        path.contains("\"All\"") && format!("{:?}", element.path().last()).contains(last)
                    };
                    elements.iter().filter(is_in_row).map(ElementSnapshot::bounds).collect()
                };
                (of_rows("\"text\""), of_rows("\"cell\""))
            });
            assert_eq!((texts.len(), cells.len()), (3, 4));
            assert!(
                cells[3].right() <= rules.right(),
                "{scale} {width}: {cells:?} {rules:?}"
            );
            for (text, cell) in texts.iter().zip(&cells[1..]) {
                assert!(text.left() >= cell.left() + GAP_BEFORE_NUMBER, "{text:?} {cell:?}");
            }
        }
    }
}

#[gpui_kit::test]
async fn names_are_cut_before_times_and_numbers(cx: &mut TestAppContext) {
    let subagent = ThreadId::Subagent("agent".to_owned());
    let named = |number: u64, title: &str| NamedSession {
        session: session_of(number),
        title: Some(title.to_owned()),
        project: None,
        subagents: vec![NamedSubagent {
            id: "agent".to_owned(),
            subagent_type: Some("documentation-reviewer-for-the-handbook-of-the-harbour-and-its-tides".to_owned()),
        }],
    };
    let sessions = vec![
        named(3, "Tides"),
        named(
            4,
            "Rename every configuration key of the harbour and tell everybody who reads one of them",
        ),
    ];
    let slow = |number: u64| Finding {
        thread: Some(subagent.clone()),
        last_at: AFTERNOON + 86_400_000,
        evidence: Evidence::SlowTool {
            tool: "Fetch".to_owned(),
            descriptor: None,
            calls: number,
            longest_ms: 754_000,
            total_ms: 1_508_000,
        },
        ..failures(number)
    };
    let mut app = open_with(made_up::of(vec![slow(3), slow(4)], Vec::new(), sessions), cx).await;
    let widths = [900., 1360.].map(|width| {
        resize(&mut app, width, 700.);
        ["3 calls of Fetch", "4 calls of Fetch"].map(|title| {
            let link = element(&mut app, title);
            let name = link.label().unwrap();
            assert!(
                name.contains("its-tides, 22 Dec, 14:0") && name.contains(", the longest 12"),
                "{name}"
            );
            let link = link.bounds();
            let detail = app.cx.update(|window, _| {
                let elements = window.elements().into_iter();
                let is_detail = |element: &ElementSnapshot| {
                    format!("{:?}", element.path().last()).contains("\"detail\"")
                        && link.contains(&element.bounds().center())
                };
                elements
                    .filter(is_detail)
                    .map(|element| element.bounds())
                    .collect::<Vec<_>>()
            });
            assert_eq!(detail.len(), 1);
            assert!(detail[0].right() <= link.right() - EDGE, "{width}: {detail:?} {link:?}");
            detail[0].size.width
        })
    });
    assert_eq!(widths[0], widths[1]);
}

#[gpui_kit::test]
async fn the_findings_keep_the_dates_of_the_question_that_they_answer(cx: &mut TestAppContext) {
    let clock = SetClock::at("2026-12-31T23:30:00+00:00[Europe/London]");
    let mut app = App::open_at(&clock, cx).await;
    app.navigation().update(&mut app.cx, |navigation, cx| {
        navigation.open_page(Page::Efficiency, cx);
    });
    app.cx.run_until_parked();
    serve(&mut app, of([failures(3), low_cache_hit("a", 1, None)]), 0);
    let before = element(&mut app, &row(3)).label().unwrap().to_owned();
    assert!(before.contains("Main thread, 22 Dec, 14:03 to 14:04"), "{before}");

    clock.set("2027-01-01T09:30:00+09:00[Asia/Tokyo]");
    app.pass(Duration::from_secs(120));
    let filter = app.data.filter.clone();
    let today = filter.read_with(&app.cx, |filter, _| filter.today());
    assert_eq!(today, Some(date(2027, 1, 1)));
    click(&mut app, "Failures in a row. ");
    assert_eq!(element(&mut app, &row(3)).label(), Some(before.as_str()));
}

#[test]
fn no_two_findings_are_taken_for_the_same() {
    let identity = crate::findings::identity;
    let mut ids: Vec<_> = made_up::efficiency(&afternoon_page())
        .by_rule
        .iter()
        .flat_map(|of_rule| of_rule.findings.first.iter().map(identity))
        .collect();
    let count = ids.len();
    ids.sort();
    ids.dedup();
    assert!(count > 100 && ids.len() == count);
}

#[test]
fn a_year_is_only_written_if_it_is_not_this_one() {
    let efficiency = of([failures(3)]);
    let detail = |today| {
        let listed = list::listed(&efficiency, None, &jiff::tz::TimeZone::UTC, Some(today));
        listed[0].detail.to_string()
    };
    assert_eq!(detail(date(2026, 12, 29)), "22 Dec, 14:03 to 14:04");
    assert_eq!(detail(date(2027, 1, 2)), "22 Dec 2026, 14:03 to 14:04");
}

#[test]
fn both_years_are_written_over_new_year() {
    let at_midnight = AFTERNOON + 9 * 86_400_000 + 10 * 3_600_000;
    let over_new_year = of([Finding {
        first_at: at_midnight - 600_000,
        last_at: at_midnight + 600_000,
        ..failures(3)
    }]);
    let listed = list::listed(&over_new_year, None, &jiff::tz::TimeZone::UTC, Some(date(2027, 1, 2)));
    assert_eq!(listed[0].detail.to_string(), "31 Dec 2026, 23:50 to 1 Jan 2027, 00:10");
}

/// Underlined, because a line has the colour of the text above it.
struct Rules {
    efficiency: Efficiency,
    scroll: ScrollHandle,
}

impl Render for Rules {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choose: rules::Choose = Rc::new(|_, _| {});
        let width = px(400.);
        let table = rules::table(&self.efficiency, None, width, &self.scroll, &choose, cx);
        div().w(width).underline().child(table)
    }
}

#[gpui_kit::test]
async fn a_rule_without_findings_is_quiet(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.show_as_overview(|_| Rules {
        efficiency: of([failures(3), low_cache_hit("a", 1, Some(DOLLAR))]),
        scroll: ScrollHandle::new(),
    });
    let (lines, colours) = app.cx.update(|window, cx| (window.painted_underlines(), cx.colours()));
    let rows: Vec<_> = lines
        .chunk_by(|one, other| one.bounds.top() == other.bounds.top())
        .map(|row| row.iter().map(|line| line.color).collect::<Vec<_>>())
        .collect();
    let (found, none) = (colours.text, colours.quiet_text);
    let expected = [found, found, none, none, found, none, none];
    assert!(rows.len() > expected.len(), "{rows:?}");
    for (row, expected) in rows[1..].iter().zip(expected) {
        assert!(
            row.len() >= 3 && row.iter().all(|colour| *colour == expected),
            "{rows:?}"
        );
    }
}

#[test]
fn every_rule_has_a_name_and_a_place() {
    let mut listed = rules::RULES.to_vec();
    listed.sort_unstable();
    let mut all = Rule::ALL.to_vec();
    all.sort_unstable();
    assert_eq!(listed, all);
}
