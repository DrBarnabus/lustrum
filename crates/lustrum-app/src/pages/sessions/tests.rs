use std::time::Duration;

use gpui_kit::{
    Bounds, Modifiers, MouseButton, Pixels, Role, ScrollDelta, TestAppContext, point, px, size,
    test::{TestQueryExt, TestWindowExt},
};
use lustrum_model::{
    Cost, DateRange, Direction, FilterOptions, Hour, Period, Project, SessionColumn, SessionKey, SessionPage,
    SessionRow, SessionsRequest, ThreadId, Tokens, Usage, Weekday,
};
use lustrum_protocol::{Answer, Request, RequestError};

use crate::{
    data::{
        Chosen, Dates, Slice,
        stand_in::{NOON, SetClock, as_of},
    },
    navigation::{Page, SessionsOrder, Way},
    test_app::{App, TestWindow},
    timeline::made_up::{session as session_detail, thread},
    ui::ActiveColours,
};

/// A session by its number, which says where it stands in the list at first.
fn session(number: usize) -> SessionRow {
    SessionRow {
        session: SessionKey {
            agent_type: "claude-code".to_owned(),
            id: number.to_string(),
        },
        title: Some(format!("Session {number}")),
        project: Some(Project {
            root_path: "/home/sam/pears".to_owned(),
            host: None,
            display_name: "pears".to_owned(),
        }),
        started_at: Some(1_798_300_000_000),
        branches: vec!["main".to_owned()],
        active_ms: 90_000,
        usage: Usage {
            cost: Cost {
                nanodollars: Some(1_500_000_000),
                unpriced_tokens: 0,
            },
            tokens: Tokens {
                input: 100,
                output: 200,
                thinking: None,
                cache_read: 900,
                cache_write_5m: 0,
                cache_write_1h: 0,
            },
        },
        tool_calls: 4,
        failed_tool_calls: 1,
        subagents: 0,
    }
}

fn page_of(numbers: &[usize], request: &SessionsRequest) -> SessionPage {
    SessionPage {
        period: Some(Period {
            first: "2026-11-30".parse().unwrap(),
            last: "2026-12-29".parse().unwrap(),
        }),
        total: numbers.len() as u64,
        totals: None,
        rows: numbers
            .iter()
            .skip(request.offset as usize)
            .take(request.limit as usize)
            .map(|&number| session(number))
            .collect(),
    }
}

/// Answers the newest question for sessions with a part of these, and says what it was.
#[track_caller]
fn serve_at(app: &mut App, numbers: &[usize], changed_at: i64) -> SessionsRequest {
    let mut newest = None;
    while !app.service.is_asked_nothing() {
        let asked = app.service.next();
        if let Request::Sessions(request) = &asked.request {
            newest = Some((request.clone(), asked));
        }
    }
    let (request, asked) = newest.expect("sessions were asked for");
    let answer = Answer::Sessions(page_of(numbers, &request));
    asked.answer(answer, as_of(changed_at));
    app.draw();
    app.draw();
    request
}

#[track_caller]
fn serve(app: &mut App, total: usize) -> SessionsRequest {
    serve_at(app, &(0..total).collect::<Vec<_>>(), 1)
}

async fn open(total: usize, cx: &mut TestAppContext) -> App {
    let mut app = App::open(cx).await;
    app.press_with_main_modifier("3");
    serve(&mut app, total);
    app
}

fn titles_in_view(app: &mut App) -> Vec<String> {
    let names = app.names_of(Role::Row, |row| {
        row.label()
            .is_some_and(|name| name != "Loading" && name != "Column heads")
    });
    names
        .iter()
        .filter_map(|name| name.split_once('.'))
        .map(|(title, _)| title.to_owned())
        .collect()
}

fn top_of(app: &mut App, title: &str) -> Pixels {
    let name = app
        .names_of(Role::Row, |row| {
            row.label().is_some_and(|name| name.starts_with(&format!("{title}.")))
        })
        .remove(0);
    app.cx.update(|window, _| window.find_by_label(&name).bounds().top())
}

fn scroll_down(app: &mut App, by: f32) {
    app.cx.update(|window, cx| {
        window.scroll("session-body", ScrollDelta::Pixels(point(px(0.), px(-by))), cx);
    });
    app.draw();
    app.draw();
}

fn count_line(app: &mut App) -> Vec<String> {
    app.names_of(Role::Heading, |_| true)
}

#[gpui_kit::test]
async fn no_session_says_why_and_offers_a_way_out(cx: &mut TestAppContext) {
    let mut app = open(0, cx).await;

    assert!(app.names_of(Role::Status, |_| true)[0].starts_with("No session in these dates."));
    app.click("Show all time");

    let asked = serve(&mut app, 0);
    assert_eq!(
        asked.filter.dates,
        DateRange {
            first: None,
            last: Some("2026-12-29".parse().unwrap())
        }
    );
    assert!(app.names_of(Role::Status, |_| true)[0].starts_with("No session has been recorded."));
}

#[gpui_kit::test]
async fn a_day_without_sessions_offers_the_last_30_days(cx: &mut TestAppContext) {
    let mut app = open(3, cx).await;
    app.data.filter.clone().update(&mut app.cx, |filter, cx| {
        let day = "2026-12-25".parse().unwrap();
        filter.change(|chosen| chosen.dates = Dates::Between { first: day, last: day }, cx)
    });
    app.draw();
    serve(&mut app, 0);
    assert!(!app.has_button("Show all time"));

    app.click("Show the last 30 days");

    let asked = serve(&mut app, 3);
    assert_eq!(asked.filter.dates.first, Some("2026-11-30".parse().unwrap()));
    assert_eq!(count_line(&mut app), ["3 sessions"]);
}

#[gpui_kit::test]
async fn a_filter_that_leaves_nothing_can_be_cleared(cx: &mut TestAppContext) {
    let mut app = open(3, cx).await;
    app.data.filter.clone().update(&mut app.cx, |filter, cx| {
        filter.change(|chosen| chosen.sources = vec!["pi".to_owned()], cx)
    });
    app.draw();
    serve(&mut app, 0);

    app.click("Clear filters");

    assert!(serve(&mut app, 3).filter.sources.is_empty());
    assert_eq!(count_line(&mut app), ["3 sessions"]);
}

#[gpui_kit::test]
async fn an_hour_without_a_message_says_that_work_alone_is_not_listed(cx: &mut TestAppContext) {
    let mut app = open(3, cx).await;
    let mut said_with = |hours: Vec<Hour>| {
        app.data.filter.clone().update(&mut app.cx, |filter, cx| {
            let change = |chosen: &mut Chosen| {
                chosen.weekdays = vec![Weekday::Tuesday];
                chosen.hours = hours;
            };
            filter.change(change, cx)
        });
        app.draw();
        serve(&mut app, 0);
        app.names_of(Role::Status, |_| true).remove(0)
    };
    let unlisted = " A session that only went on working then, for example on a long command, isn't listed.";

    let said = said_with(vec![15.try_into().unwrap()]);
    assert!(said.starts_with("No session passes the filters."), "{said}");
    assert!(said.ends_with(unlisted), "{said}");
    let said = said_with(Vec::new());
    assert!(!said.contains(unlisted), "{said}");
}

#[gpui_kit::test]
async fn one_session_and_twenty_thousand_are_counted(cx: &mut TestAppContext) {
    let mut app = open(1, cx).await;
    assert_eq!(count_line(&mut app), ["1 session"]);

    app.service.tell(as_of(2));
    app.draw();
    serve_at(&mut app, &(0..20_000).collect::<Vec<_>>(), 2);

    assert_eq!(count_line(&mut app), ["20,000 sessions"]);
    assert!(titles_in_view(&mut app).len() < 60, "only the rows in view are drawn");
}

#[gpui_kit::test]
async fn a_row_says_everything_about_its_session(cx: &mut TestAppContext) {
    let mut app = open(1, cx).await;

    let rows = app.names_of(Role::Row, |row| row.label() != Some("Column heads"));

    assert_eq!(
        rows,
        [
            "Session 0. Project: pears. Branches: main. Started: 26 Dec, 15:46. Active time: 1m 30s. Cost: $1.50. \
          Tokens: 1.2K. Cache hit rate: 90.0%. Tool calls: 4. Failed tool calls: 1. Subagents: 0"
        ]
    );
}

#[gpui_kit::test]
async fn the_arrow_stays_at_the_order_of_the_rows_that_are_shown(cx: &mut TestAppContext) {
    let mut app = open(3, cx).await;
    let sorted = |app: &mut App| {
        app.names_of(Role::ColumnHeader, |head| {
            head.label().is_some_and(|name| name.contains("sorted"))
        })
    };
    assert_eq!(sorted(&mut app), ["Cost, sorted, highest first"]);

    app.click("Title");

    assert_eq!(sorted(&mut app), ["Cost, sorted, highest first"]);
    let asked = serve(&mut app, 3);
    assert_eq!(
        (asked.sort_by, asked.direction),
        (SessionColumn::Title, Direction::Ascending)
    );
    assert_eq!(sorted(&mut app), ["Title, sorted, A to Z"]);

    app.click("Title, sorted, A to Z");

    assert_eq!(serve(&mut app, 3).direction, Direction::Descending);
    for (head, heard) in [
        ("Started", "Started, sorted, latest first"),
        ("Active time", "Active time, sorted, longest first"),
    ] {
        app.click(head);
        serve(&mut app, 3);
        assert_eq!(sorted(&mut app), [heard]);
    }
}

#[gpui_kit::test]
async fn the_rows_in_the_middle_and_at_the_end_arrive_where_they_belong(cx: &mut TestAppContext) {
    let mut app = open(20_000, cx).await;

    scroll_down(&mut app, 33. * 10_000.);
    assert!(titles_in_view(&mut app).is_empty());
    assert!(!app.names_of(Role::Row, |row| row.label() == Some("Loading")).is_empty());
    let asked = serve(&mut app, 20_000);
    assert!((9_800..10_000).contains(&asked.offset), "{}", asked.offset);
    assert_eq!(titles_in_view(&mut app)[0], "Session 10000");

    app.tab_to("20,000 sessions");
    app.press("end");
    serve(&mut app, 20_000);

    assert_eq!(titles_in_view(&mut app).last().unwrap(), "Session 19999");
}

#[gpui_kit::test]
async fn dragging_the_scrollbar_to_the_middle_brings_the_rows_there(cx: &mut TestAppContext) {
    let mut app = open(20_000, cx).await;

    app.cx.update(|window, cx| {
        let body = window.find("session-body").bounds();
        let thumb = point(body.right() - px(6.), body.top() + px(8.));
        window.drag(thumb, point(thumb.x, body.center().y), cx);
    });
    app.draw();
    app.draw();
    let asked = serve(&mut app, 20_000);

    assert!((8_000..12_000).contains(&asked.offset), "{}", asked.offset);
    assert!(!titles_in_view(&mut app).is_empty());
}

#[gpui_kit::test]
async fn a_scroll_past_the_end_brings_the_last_rows(cx: &mut TestAppContext) {
    let mut app = open(20_000, cx).await;

    scroll_down(&mut app, 1e7);
    serve(&mut app, 20_000);

    assert_eq!(titles_in_view(&mut app).last().unwrap(), "Session 19999");
}

#[gpui_kit::test]
async fn a_steady_scroll_asks_for_rows_before_it_needs_them(cx: &mut TestAppContext) {
    let mut app = open(1_000, cx).await;

    for _ in 0..8 {
        scroll_down(&mut app, 33. * 20.);
        if !app.service.is_asked_nothing() {
            serve(&mut app, 1_000);
        }
        assert!(app.names_of(Role::Row, |row| row.label() == Some("Loading")).is_empty());
    }
}

#[gpui_kit::test]
async fn a_new_filter_begins_at_the_top_once_its_rows_are_there(cx: &mut TestAppContext) {
    let mut app = open(1_000, cx).await;
    scroll_down(&mut app, 33. * 500.);
    serve(&mut app, 1_000);

    app.data.filter.clone().update(&mut app.cx, |filter, cx| {
        filter.change(|chosen| chosen.dates = Dates::AllTime, cx)
    });
    app.draw();
    assert_eq!(titles_in_view(&mut app)[0], "Session 500");

    let asked = serve(&mut app, 900);

    assert_eq!(asked.offset, 0);
    assert_eq!(titles_in_view(&mut app)[0], "Session 0");
}

#[gpui_kit::test]
async fn new_sessions_at_the_top_leave_what_is_being_read_where_it_is(cx: &mut TestAppContext) {
    let mut app = open(1_000, cx).await;
    scroll_down(&mut app, 33. * 60. + 10.);
    app.tab_to("1,000 sessions");
    app.press("down");
    let top = top_of(&mut app, "Session 65");

    app.service.tell(as_of(2));
    app.draw();
    let newer: Vec<_> = (5_000..5_003).chain(0..1_000).collect();
    serve_at(&mut app, &newer, 2);

    assert_eq!(top_of(&mut app, "Session 65"), top);
    assert_eq!(app.focused().as_deref(), Some("1,003 sessions"));
    let selected = app.names_of(Role::Row, |row| row.selected() == Some(true));
    assert!(selected[0].starts_with("Session 62."), "{selected:?}");
    assert_eq!(count_line(&mut app), ["1,003 sessions"]);
}

#[gpui_kit::test]
async fn at_the_very_top_new_sessions_come_into_view(cx: &mut TestAppContext) {
    let mut app = open(10, cx).await;

    app.service.tell(as_of(2));
    app.draw();
    let newer: Vec<_> = (100..101).chain(0..10).collect();
    serve_at(&mut app, &newer, 2);

    assert_eq!(titles_in_view(&mut app)[0], "Session 100");
}

#[gpui_kit::test]
async fn coming_back_finds_the_list_as_it_was_left(cx: &mut TestAppContext) {
    let mut app = open(1_000, cx).await;
    scroll_down(&mut app, 33. * 40.);
    app.tab_to("1,000 sessions");
    app.press("down");
    app.press("down");
    let top = top_of(&mut app, "Session 45");

    app.press("enter");
    assert_eq!(app.shown_page(), "Session");
    let opened = app
        .navigation()
        .read_with(&app.cx, |navigation, _| navigation.session().cloned());
    assert_eq!(opened.unwrap().id, "42");
    let detail = session_detail(vec![thread(ThreadId::Main)]);
    let answer = Answer::Session(Box::new(detail));
    app.service.next().answer(answer, as_of(1));
    app.draw();
    app.press("escape");

    assert_eq!(top_of(&mut app, "Session 45"), top);
    assert_eq!(app.focused().as_deref(), Some("1,000 sessions"));
    let selected = app.names_of(Role::Row, |row| row.selected() == Some(true));
    assert!(selected[0].starts_with("Session 42."), "{selected:?}");
}

#[gpui_kit::test]
async fn a_click_opens_a_session(cx: &mut TestAppContext) {
    let mut app = open(3, cx).await;
    let row = app
        .names_of(Role::Row, |row| {
            row.label().is_some_and(|name| name.starts_with("Session 1."))
        })
        .remove(0);

    app.click(&row);

    assert_eq!(app.shown_page(), "Session");
}

#[gpui_kit::test]
async fn rows_that_cannot_be_had_leave_placeholders_and_say_why(cx: &mut TestAppContext) {
    let mut app = open(1_000, cx).await;
    scroll_down(&mut app, 33. * 500.);

    app.service.next().refuse(RequestError::AnswerTooLarge);
    app.draw();

    assert!(app.has_button("Try again"));
    assert!(!app.names_of(Role::Row, |row| row.label() == Some("Loading")).is_empty());
    app.click("Try again");
    serve(&mut app, 1_000);
    assert!(!app.has_button("Try again"));
    assert_eq!(titles_in_view(&mut app)[0], "Session 500");
}

#[gpui_kit::test]
async fn a_row_that_is_still_to_come_has_its_bars_where_its_words_and_numbers_will_be(cx: &mut TestAppContext) {
    let mut app = open(1_000, cx).await;
    scroll_down(&mut app, 33. * 500.);
    app.cx.update(|window, cx| {
        let row = window.find_all_by_role(Role::Row);
        let row = row.iter().find(|row| row.label() == Some("Loading")).unwrap().bounds();
        let scale = window.scale_factor();
        let bars: Vec<Bounds<f32>> = window
            .painted_quads()
            .iter()
            .filter(|quad| quad.background == cx.colours().track.into())
            .map(|quad| quad.bounds.map(|side| side.0 / scale))
            .filter(|bar| bar.center().y > f32::from(row.top()) && bar.center().y < f32::from(row.bottom()))
            .collect();
        let head = |name: &str| {
            let heads = window.find_all_by_role(Role::ColumnHeader);
            let head = heads
                .iter()
                .find(|head| head.label().is_some_and(|label| label.starts_with(name)));
            head.unwrap().bounds()
        };
        let starts_at = |x: Pixels| bars.iter().any(|bar| (bar.left() - f32::from(x)).abs() < 1.);
        let ends_at = |x: Pixels| bars.iter().any(|bar| (bar.right() - f32::from(x)).abs() < 1.);
        assert!(starts_at(head("Project").left()), "{bars:?}");
        assert!(ends_at(head("Cost").right()), "{bars:?}");
    });
}

#[gpui_kit::test]
async fn the_heads_and_the_rows_are_each_one_stop_of_the_tab_key(cx: &mut TestAppContext) {
    let mut app = open(100, cx).await;

    app.tab_to("Column heads");
    app.press("right");
    app.press("enter");
    assert_eq!(serve(&mut app, 100).sort_by, SessionColumn::Tokens);

    app.press("tab");
    assert_eq!(app.focused().as_deref(), Some("100 sessions"));
    app.press("pagedown");
    app.press("pagedown");
    app.press("pageup");
    app.press("enter");

    let opened = app
        .navigation()
        .read_with(&app.cx, |navigation, _| navigation.session().cloned());
    let number: usize = opened.unwrap().id.parse().unwrap();
    assert!((10..40).contains(&number), "{number}");
}

fn selected(app: &mut App) -> Vec<String> {
    let rows = app.names_of(Role::Row, |row| row.selected() == Some(true));
    rows.iter()
        .filter_map(|name| name.split_once('.'))
        .map(|(title, _)| title.to_owned())
        .collect()
}

fn opened(app: &mut App) -> Option<String> {
    let session = app
        .navigation()
        .read_with(&app.cx, |navigation, _| navigation.session().cloned());
    session.map(|session| session.id)
}

#[track_caller]
fn update(app: &mut App, numbers: &[usize], changed_at: i64) {
    app.service.tell(as_of(changed_at));
    app.draw();
    serve_at(app, numbers, changed_at);
}

fn is_in_view(app: &mut App, title: &str) -> bool {
    let body = app.cx.update(|window, _| window.find("session-body").bounds());
    let top = top_of(app, title);
    top >= body.top() - px(0.5) && top + px(33.) <= body.bottom() + px(0.5)
}

#[gpui_kit::test]
async fn rows_that_the_screen_makes_lower_or_higher_are_still_found(cx: &mut TestAppContext) {
    for scale in [1.25, 1.5] {
        let mut app = open(20_000, cx).await;
        app.cx.simulate_scale_factor_change(scale);
        app.draw();
        let height = top_of(&mut app, "Session 1") - top_of(&mut app, "Session 0");
        assert_ne!(height, px(33.), "{scale}");

        scroll_down(&mut app, f32::from(height) * 15_000.);
        serve(&mut app, 20_000);
        assert_eq!(titles_in_view(&mut app)[0], "Session 15000", "{scale}");

        app.tab_to("20,000 sessions");
        for _ in 0..30 {
            app.press("down");
        }
        while !app.service.is_asked_nothing() {
            serve(&mut app, 20_000);
        }
        for _ in 0..10 {
            app.press("up");
        }
        assert_eq!(selected(&mut app), ["Session 15020"], "{scale}");
        assert!(is_in_view(&mut app, "Session 15020"), "{scale}");

        app.press("end");
        serve(&mut app, 20_000);
        assert!(is_in_view(&mut app, "Session 19999"), "{scale}");
        app.press("home");
        serve(&mut app, 20_000);
        assert!(is_in_view(&mut app, "Session 0"), "{scale}");
    }
}

#[gpui_kit::test]
async fn a_click_across_an_update_never_opens_another_session(cx: &mut TestAppContext) {
    for (scrolled_to, pressed) in [(0., "Session 5"), (33. * 100., "Session 105")] {
        let mut app = open(1_000, cx).await;
        scroll_down(&mut app, scrolled_to);
        while !app.service.is_asked_nothing() {
            serve(&mut app, 1_000);
        }
        let at = point(px(400.), top_of(&mut app, pressed) + px(16.));
        app.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());

        let newer: Vec<_> = (5_000..5_001).chain(0..1_000).collect();
        update(&mut app, &newer, 2);
        app.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        app.draw();

        // At the top the rows move down under the pointer, and further down they stay under it.
        let number = pressed.trim_start_matches("Session ");
        let expected = (scrolled_to > 0.).then(|| number.to_owned());
        assert_eq!(opened(&mut app), expected, "{pressed}");
    }
}

#[gpui_kit::test]
async fn the_mark_of_selection_stays_with_its_session(cx: &mut TestAppContext) {
    let mut app = open(1_000, cx).await;
    app.tab_to("1,000 sessions");
    for _ in 0..5 {
        app.press("down");
    }
    assert_eq!(selected(&mut app), ["Session 5"]);

    let climbed: Vec<_> = [5].into_iter().chain(0..5).chain(6..1_000).collect();
    update(&mut app, &climbed, 2);
    assert_eq!(selected(&mut app), ["Session 5"]);

    let gone: Vec<_> = (0..5).chain(6..1_000).collect();
    update(&mut app, &gone, 3);
    assert!(selected(&mut app).is_empty());
    app.press("enter");
    assert_eq!(opened(&mut app).as_deref(), Some("0"));
}

#[gpui_kit::test]
async fn enter_opens_the_selected_session_while_its_row_is_still_to_come(cx: &mut TestAppContext) {
    let mut app = open(20_000, cx).await;
    app.tab_to("20,000 sessions");
    app.press("down");
    app.press("down");

    scroll_down(&mut app, 33. * 10_000.);
    app.press("enter");

    assert_eq!(opened(&mut app).as_deref(), Some("2"));
}

#[gpui_kit::test]
async fn with_a_selection_new_sessions_leave_the_top_where_it_is(cx: &mut TestAppContext) {
    let mut app = open(100, cx).await;
    app.tab_to("100 sessions");
    app.press("down");
    let top = top_of(&mut app, "Session 1");

    let newer: Vec<_> = (500..501).chain(0..100).collect();
    update(&mut app, &newer, 2);

    assert_eq!(top_of(&mut app, "Session 1"), top);
}

#[gpui_kit::test]
async fn a_scroll_that_runs_ahead_of_the_answers_still_gets_them(cx: &mut TestAppContext) {
    let mut app = open(20_000, cx).await;

    let mut answers = 0;
    for step in 1..=30 {
        scroll_down(&mut app, 33. * 45.);
        // An answer takes as long as three steps.
        if step % 3 == 0 && !app.service.is_asked_nothing() {
            serve(&mut app, 20_000);
            answers += 1;
            assert!(!titles_in_view(&mut app).is_empty(), "step {step}");
        }
    }
    assert!(answers >= 5, "{answers}");
}

#[gpui_kit::test]
async fn an_empty_list_is_explained_by_the_filter_that_it_was_asked_with(cx: &mut TestAppContext) {
    let mut app = open(0, cx).await;

    app.data.filter.clone().update(&mut app.cx, |filter, cx| {
        filter.change(|chosen| chosen.sources = vec!["pi".to_owned()], cx)
    });
    app.draw();

    assert!(app.names_of(Role::Status, |_| true)[0].starts_with("No session in these dates."));
    serve(&mut app, 0);
    assert!(app.names_of(Role::Status, |_| true)[0].starts_with("No session passes the filters."));
}

#[gpui_kit::test]
async fn a_new_day_leaves_the_list_where_it_is(cx: &mut TestAppContext) {
    let clock = SetClock::at(NOON);
    let mut app = App::open_at(&clock, cx).await;
    app.press_with_main_modifier("3");
    serve(&mut app, 1_000);
    scroll_down(&mut app, 33. * 500.);
    serve(&mut app, 1_000);

    clock.set("2026-12-30T00:00:30+00:00[Europe/London]");
    app.pass(Duration::from_mins(2));
    let asked = serve(&mut app, 1_000);

    assert_eq!(asked.filter.dates.last, Some("2026-12-30".parse().unwrap()));
    assert_eq!(titles_in_view(&mut app)[0], "Session 500");
}

#[gpui_kit::test]
async fn the_columns_end_within_the_page_however_wide_it_is(cx: &mut TestAppContext) {
    let mut app = open(3, cx).await;
    for width in [900., 1360., 2560.] {
        app.cx.simulate_resize(size(px(width), px(700.)));
        app.draw();
        let (page, last) = app.cx.update(|window, _| {
            let heads = window.find_all_by_role(Role::ColumnHeader);
            let last = heads.iter().map(|head| head.bounds().right()).fold(px(0.), Pixels::max);
            (window.find("page").bounds().right(), last)
        });
        assert!(last <= page && page - last < px(20.), "{width}: {last:?} of {page:?}");
    }
}

#[gpui_kit::test]
async fn rows_that_are_on_screen_stay_when_a_scroll_turns_back(cx: &mut TestAppContext) {
    for from in [0, 1_000] {
        for by_keys in [true, false] {
            for is_downwards in [true, false] {
                if from == 0 && !is_downwards {
                    continue;
                }
                let mut app = open(2_000, cx).await;
                if from > 0 {
                    scroll_down(&mut app, 33. * from as f32);
                    serve(&mut app, 2_000);
                }
                let first = titles_in_view(&mut app)[0].clone();
                let (there, back, rows) = match is_downwards {
                    true => ("pagedown", "pageup", 120.),
                    false => ("pageup", "pagedown", -120.),
                };

                if by_keys {
                    app.tab_to("2,000 sessions");
                    for _ in 0..7 {
                        app.press(there);
                    }
                    for _ in 0..7 {
                        app.press(back);
                    }
                } else {
                    scroll_down(&mut app, 33. * rows);
                    scroll_down(&mut app, -33. * rows);
                }
                // Whatever is still to be answered, the old question included.
                serve(&mut app, 2_000);

                let case = format!("from {from}, keys {by_keys}, downwards {is_downwards}");
                assert!(
                    app.names_of(Role::Row, |row| row.label() == Some("Loading")).is_empty(),
                    "{case}"
                );
                if !by_keys {
                    assert_eq!(titles_in_view(&mut app)[0], first, "{case}");
                }
            }
        }
    }
}

/// Chooses the first model in the menus of the filter bar.
fn add_model(app: &mut App) {
    app.tab_to("Add filter");
    // The models come second among the kinds of condition.
    for key in ["enter", "down", "enter", "enter"] {
        app.press(key);
    }
}

#[gpui_kit::test]
async fn the_list_follows_the_filter_bar_and_begins_at_the_top(cx: &mut TestAppContext) {
    let mut app = open(1_000, cx).await;
    for asked in std::mem::take(&mut app.for_names) {
        if asked.request == Request::FilterOptions {
            let options = FilterOptions {
                models: vec!["claude-opus-5-6".to_owned()],
                branches: Vec::new(),
                worktrees: Vec::new(),
            };
            asked.answer(Answer::FilterOptions(options), as_of(1));
        }
    }
    app.draw();
    let follows = |app: &mut App| {
        let asked = serve(app, 1_000);
        assert_eq!(asked.offset, 0);
        assert_eq!(titles_in_view(app)[0], "Session 0");
        scroll_down(app, 33. * 500.);
        serve(app, 1_000);
        asked.filter.models
    };
    let chosen = [Some("claude-opus-5-6".to_owned())];
    scroll_down(&mut app, 33. * 500.);
    serve(&mut app, 1_000);

    add_model(&mut app);
    assert_eq!(follows(&mut app), chosen);

    app.press("escape");
    app.click("Remove the model filter");
    assert!(follows(&mut app).is_empty());

    add_model(&mut app);
    assert_eq!(follows(&mut app), chosen);
    app.press("escape");
    app.click("Clear all");
    assert!(follows(&mut app).is_empty());
}

#[gpui_kit::test]
async fn the_tab_key_leads_from_the_filter_bar_to_the_heads_and_the_rows(cx: &mut TestAppContext) {
    let mut app = open(100, cx).await;
    app.data.filter.clone().update(&mut app.cx, |filter, cx| {
        filter.change(|chosen| chosen.weekdays = vec![Weekday::Tuesday], cx)
    });
    app.draw();
    serve(&mut app, 100);

    app.tab_to("Add filter");
    app.tab_to("Column heads");
    app.press("tab");

    assert_eq!(app.focused().as_deref(), Some("100 sessions"));
}

#[gpui_kit::test]
async fn the_list_can_be_opened_in_an_order_and_keeps_it(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.navigation().update(&mut app.cx, |navigation, cx| {
        navigation.open_sessions_by(SessionColumn::CacheHitRate, Direction::Ascending, cx);
    });
    app.draw();

    assert_eq!(app.shown_page(), "Sessions");
    let order = |request: &SessionsRequest| (request.sort_by, request.direction);
    let lowest_first = (SessionColumn::CacheHitRate, Direction::Ascending);
    assert_eq!(order(&serve(&mut app, 3)), lowest_first);
    app.press_with_main_modifier("1");
    app.press_with_main_modifier("3");
    app.service.tell(as_of(2));
    app.draw();
    assert_eq!(order(&serve(&mut app, 3)), lowest_first);
}

#[gpui_kit::test]
async fn a_list_opened_in_an_order_from_a_session_doesnt_get_the_focus_back(cx: &mut TestAppContext) {
    let mut app = open(3, cx).await;
    for (is_in_an_order, focused) in [(false, "3 sessions"), (true, "Sessions")] {
        app.tab_to("Column heads");
        app.press("tab");
        app.press("down");
        app.press("enter");
        assert_eq!(app.shown_page(), "Session");
        app.navigation().update(&mut app.cx, |navigation, cx| {
            if is_in_an_order {
                navigation.open_sessions_by(SessionColumn::Cost, Direction::Ascending, cx);
            } else {
                navigation.open_page(Page::Sessions, cx);
            }
        });
        app.draw();
        assert_eq!(app.shown_page(), "Sessions");
        assert_eq!(app.focused().as_deref(), Some(focused));
    }
}

#[gpui_kit::test]
async fn a_step_brings_back_the_order_and_asks_once_for_it_and_the_filter(cx: &mut TestAppContext) {
    let mut app = open(3, cx).await;
    app.click("Cost, sorted, highest first");
    let lowest_first = serve(&mut app, 3);
    assert_eq!(lowest_first.direction, Direction::Ascending);

    let slice = Slice {
        weekdays: vec![Weekday::Tuesday],
        ..Slice::default()
    };
    app.navigation().update(&mut app.cx, |navigation, cx| {
        let order = SessionsOrder {
            by: SessionColumn::CacheHitRate,
            direction: Direction::Ascending,
        };
        navigation.open_sessions_of(&slice, Some(order), cx);
    });
    app.draw();
    let narrowed = serve(&mut app, 3);
    assert_eq!(narrowed.sort_by, SessionColumn::CacheHitRate);
    assert_eq!(narrowed.filter.weekdays, [Weekday::Tuesday]);

    for (way, expected) in [(Way::Back, lowest_first), (Way::Forward, narrowed)] {
        app.navigation()
            .update(&mut app.cx, |navigation, cx| navigation.step(way, cx));
        app.draw();
        let asked = app.service.next();
        assert_eq!(asked.request, Request::Sessions(expected.clone()));
        assert!(app.service.is_asked_nothing(), "{way:?}");
        asked.answer(Answer::Sessions(page_of(&[0, 1, 2], &expected)), as_of(1));
        app.draw();
    }
}
