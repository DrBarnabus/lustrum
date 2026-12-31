use std::time::Duration;

use gpui_kit::{
    Background, Bounds, Pixels, Point, Role, TestAppContext, point, px, size,
    test::{ElementSnapshot, TestQueryExt, TestWindowExt},
};
use jiff::{ToSpan, civil::date, tz::TimeZone};
use lustrum_model::{
    ActivityHeatmap, BreakdownRow, BucketSize, ConcurrentSessions, Cost, CostBucket, CostSeries, CostStack, DateRange,
    Direction, Filter, Group, Overview, OverviewRequest, Period, PreviousPeriod, Project, ProjectKey, Remaining,
    SessionColumn, SessionKey, SessionPage, SessionPeak, SessionRow, StackBy, ThreadKind, Tokens, Totals, Usage,
    Weekday,
};
use lustrum_protocol::{Answer, Request, RequestError};

use crate::{
    data::{
        Chosen, Dates,
        stand_in::{Asked, SetClock, as_of, healthy},
    },
    test_app::App,
    ui::ActiveColours,
};

const DOLLAR: u64 = 1_000_000_000;

/// Dollars of each, from the highest to the lowest.
#[derive(Clone)]
struct Made {
    projects: Vec<(&'static str, u64)>,
    models: Vec<(&'static str, u64)>,
}

impl Default for Made {
    fn default() -> Self {
        Self {
            projects: vec![("tidewater", 60), ("lantern-api", 40)],
            models: vec![("opus", 70), ("haiku", 30)],
        }
    }
}

fn usage(dollars: u64) -> Usage {
    Usage {
        cost: Cost {
            nanodollars: Some(dollars * DOLLAR),
            unpriced_tokens: 0,
        },
        tokens: Tokens {
            input: dollars * 100,
            cache_read: dollars * 900,
            ..Tokens::default()
        },
    }
}

fn key(name: &str) -> ProjectKey {
    ProjectKey {
        root_path: format!("/home/sam/{name}"),
        host: None,
    }
}

fn project(name: &str) -> Project {
    Project {
        root_path: key(name).root_path,
        host: None,
        display_name: name.to_owned(),
    }
}

fn model(name: &str) -> Group {
    Group::Model(Some(name.to_owned()))
}

fn row(group: Group, dollars: u64) -> BreakdownRow {
    BreakdownRow {
        group,
        usage: usage(dollars),
        sessions: dollars,
    }
}

impl Made {
    /// Everything was spent on the last day, and all work was on Tuesdays from 14:00.
    fn answer(&self, request: &OverviewRequest) -> Overview {
        let zone = TimeZone::get(&request.filter.time_zone).unwrap();
        let last = request.filter.dates.last.unwrap();
        let first = request.filter.dates.first.unwrap_or(last);
        let days: Vec<_> = first.series(1.day()).take_while(|day| *day <= last).collect();
        let starts = days
            .iter()
            .map(|day| zone.to_timestamp(day.at(0, 0, 0, 0)).unwrap().as_millisecond());
        let starts: Vec<_> = starts.collect();
        let on_last_day = |dollars: u64| {
            let mut costs = vec![Cost::ZERO; days.len()];
            *costs.last_mut().unwrap() = usage(dollars).cost;
            costs
        };
        let total = self.models.iter().map(|(_, dollars)| dollars).sum();
        let by_model: Vec<_> = self
            .models
            .iter()
            .map(|(name, dollars)| row(model(name), *dollars))
            .collect();
        let by_project: Vec<_> = self
            .projects
            .iter()
            .map(|(name, dollars)| row(Group::Project(Some(project(name))), *dollars))
            .collect();
        let stacked = match request.stack_by {
            StackBy::Model => &by_model,
            StackBy::Project => &by_project,
        };
        let stacks = stacked.iter().map(|row| CostStack {
            group: row.group.clone(),
            costs: on_last_day(row.usage.cost.nanodollars.unwrap() / DOLLAR),
        });
        let stacks = stacks.collect();
        let by_project = if let [only] = request.filter.projects.as_slice() {
            let only = only.as_ref().unwrap().root_path.rsplit('/').next().unwrap();
            let branch = |name: Option<&str>, dollars| {
                let branch = Group::Branch {
                    project: Some(project(only)),
                    branch: name.map(str::to_owned),
                };
                row(branch, dollars)
            };
            vec![branch(Some("main"), 50), branch(None, 10)]
        } else {
            by_project
        };
        let mut activity = ActivityHeatmap::default();
        activity.active_ms[1][14] = 3_600_000;
        let totals = Totals {
            usage: usage(total),
            sessions: 12,
            active_ms: 3_600_000,
        };
        Overview {
            period: Some(Period { first, last }),
            totals,
            previous: Some(PreviousPeriod {
                period: Period {
                    first: date(2026, 10, 31),
                    last: date(2026, 11, 29),
                },
                stops_at: None,
                totals: Totals {
                    usage: usage(80),
                    ..totals
                },
            }),
            cost_over_time: CostSeries {
                bucket_size: BucketSize::Day,
                buckets: starts
                    .iter()
                    .zip(on_last_day(total))
                    .map(|(starts_at, cost)| CostBucket {
                        starts_at: *starts_at,
                        cost,
                    })
                    .collect(),
                stacks,
            },
            by_project,
            by_model,
            by_subagent: vec![row(Group::MainThread, 90), row(Group::SubagentType(None), 10)],
            activity,
            concurrent_sessions: ConcurrentSessions {
                bucket_size: BucketSize::Day,
                peaks: starts
                    .iter()
                    .map(|starts_at| SessionPeak {
                        starts_at: *starts_at,
                        sessions: 3,
                    })
                    .collect(),
            },
        }
    }
}

fn request_of(asked: &Asked) -> OverviewRequest {
    match &asked.request {
        Request::Overview(request) => request.clone(),
        other => panic!("{other:?} isn't for an overview"),
    }
}

#[track_caller]
fn serve_as_of(app: &mut App, made: &Made, changed_at: i64) -> OverviewRequest {
    let asked = app.service.next_overview();
    let request = request_of(&asked);
    asked.answer(Answer::Overview(Box::new(made.answer(&request))), as_of(changed_at));
    app.draw();
    app.draw();
    request
}

#[track_caller]
fn serve(app: &mut App, made: &Made) -> OverviewRequest {
    serve_as_of(app, made, 0)
}

async fn open_with(made: &Made, cx: &mut TestAppContext) -> App {
    let mut app = App::open(cx).await;
    serve(&mut app, made);
    app
}

async fn open(cx: &mut TestAppContext) -> App {
    open_with(&Made::default(), cx).await
}

/// The data changes, so the page asks again and gets this.
fn renew(app: &mut App, made: &Made, changed_at: i64) {
    app.service.tell(as_of(changed_at));
    app.cx.run_until_parked();
    serve_as_of(app, made, changed_at);
}

/// The only name that begins like this.
#[track_caller]
fn name_like(app: &mut App, role: Role, start: &str) -> String {
    let mut names = app.names_of(role, |element| {
        element.label().is_some_and(|name| name.starts_with(start))
    });
    assert_eq!(names.len(), 1, "{start}: {names:?}");
    names.remove(0)
}

fn has_name_like(app: &mut App, role: Role, start: &str) -> bool {
    let names = app.names_of(role, |element| {
        element.label().is_some_and(|name| name.starts_with(start))
    });
    !names.is_empty()
}

fn click_row(app: &mut App, start: &str) {
    let name = name_like(app, Role::Row, start);
    app.click(&name);
}

/// The switch above the chart of cost, whose buttons are named like columns of the tables below.
fn stack_by(app: &mut App, name: &str) {
    app.cx.update(|window, cx| {
        let centre = window.within("stack-by").find_by_label(name).bounds().center();
        window.drag(centre, centre, cx);
    });
    app.draw();
}

fn chosen(app: &App) -> Chosen {
    app.data.filter.read_with(&app.cx, |filter, _| filter.chosen().clone())
}

fn change(app: &mut App, change: impl FnOnce(&mut Chosen)) {
    app.data
        .filter
        .update(&mut app.cx, |filter, cx| filter.change(change, cx));
    app.draw();
}

fn on(day: jiff::civil::Date) -> Dates {
    Dates::Between { first: day, last: day }
}

/// At a share of the width of a chart, and this far below its top.
fn click_chart(app: &mut App, chart: &'static str, share: f32, below: f32) {
    let at = place_in(app, chart, share, below);
    app.cx.update(|window, cx| window.drag(at, at, cx));
    app.draw();
}

fn place_in(app: &mut App, chart: &'static str, share: f32, below: f32) -> Point<Pixels> {
    let bounds = app.cx.update(|window, _| window.find(chart).bounds());
    bounds.origin + point(bounds.size.width * share, px(below))
}

fn resize(app: &mut App, width: f32, height: f32) {
    app.cx.simulate_resize(size(px(width), px(height)));
    app.draw();
    app.draw();
}

fn element(app: &mut App, name: &str) -> ElementSnapshot {
    app.cx.update(|window, _| window.find_by_label(name).clone())
}

fn order_of(app: &mut App) -> (SessionColumn, Direction, Filter) {
    let Request::Sessions(request) = app.service.next().request else {
        panic!("no sessions were asked for");
    };
    (request.sort_by, request.direction, request.filter)
}

const TUESDAY: jiff::civil::Date = date(2026, 12, 29);

#[gpui_kit::test]
async fn the_page_has_every_number_chart_and_table(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;

    let numbers = app.names_of(Role::Button, |button| {
        button.label().is_some_and(|name| name.contains("Compared with"))
    });
    assert_eq!(
        numbers,
        [
            "Cost, API-equivalent US dollars: $100.00. 25.0% more than the 30 days before, $80.00. Compared with 31 Oct \
             to 29 Nov 2026",
            "Tokens: 100K. Exactly 100,000 tokens. 25.0% more than the 30 days before, from 80K. Compared with 31 Oct to \
             29 Nov 2026",
            "Active time: 1h 0m. Exactly 1h 0m 0.000s. No change from the 30 days before, from 1h 0m. Compared with 31 \
             Oct to 29 Nov 2026",
            "Sessions: 12. No change from the 30 days before, from 12. Compared with 31 Oct to 29 Nov 2026",
            "Cache hit rate: 90.0%. Exactly 90,000 of 100,000 input tokens. No change from the 30 days before, from \
             90.0%. Compared with 31 Oct to 29 Nov 2026",
        ]
    );
    assert_eq!(
        app.names_of(Role::Table, |_| true),
        ["By project", "By model", "By subagent type"]
    );
    let columns = app.names_of(Role::ColumnHeader, |_| true);
    for first in ["Project", "Model", "Subagent type"] {
        assert!(columns.iter().any(|column| column == first), "{first} in {columns:?}");
    }
    assert_eq!(
        app.names_of(Role::Heading, |_| true),
        [
            "Cost per day",
            "Active time by weekday and hour",
            "Most sessions at once, per day"
        ]
    );
    assert_eq!(
        name_like(app, Role::Row, "tidewater"),
        "tidewater. Cost: $60.00. Tokens: 60K. Share of the cost: 60.0%. Sessions: 60"
    );
    assert_eq!(
        name_like(app, Role::Row, "Type not known"),
        "Type not known. Cost: $10.00. Tokens: 10K. Share of the cost: 10.0%. Sessions: 10"
    );
}

#[gpui_kit::test]
async fn a_headline_number_leads_to_the_sessions_that_explain_it(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    let filter = chosen(app);
    let highest = Direction::Descending;
    for (number, order) in [
        ("Cost, API", (SessionColumn::Cost, highest)),
        ("Tokens: ", (SessionColumn::Tokens, highest)),
        ("Active time: ", (SessionColumn::ActiveMs, highest)),
        ("Sessions: ", (SessionColumn::StartedAt, highest)),
        ("Cache hit rate: ", (SessionColumn::CacheHitRate, Direction::Ascending)),
    ] {
        let name = name_like(app, Role::Button, number);
        app.click(&name);
        assert_eq!(app.shown_page(), "Sessions", "{number}");
        let (by, direction, _) = order_of(app);
        assert_eq!((by, direction), order, "{number}");
        assert_eq!(chosen(app), filter);
        app.press_with_main_modifier("1");
    }
}

#[gpui_kit::test]
async fn the_arrows_move_between_the_headline_numbers_and_enter_follows_one(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    app.press("tab");
    while !app.focused().is_some_and(|name| name.starts_with("Cost, API")) {
        app.press("tab");
    }
    for (key, name) in [
        ("right", "Tokens"),
        ("end", "Cache hit rate"),
        ("left", "Sessions"),
        ("home", "Cost"),
    ] {
        app.press(key);
        assert!(app.focused().unwrap().starts_with(name), "{key}");
        assert!(app.shows_focus());
    }
    app.press("tab");
    assert_eq!(app.focused().as_deref(), Some("Model"));
    app.press("shift-tab");
    app.press("enter");
    assert_eq!(app.shown_page(), "Sessions");
}

#[gpui_kit::test]
async fn a_part_of_a_chart_leads_to_its_sessions(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    // The last of 30 bars, whose lower part is the most expensive model.
    click_chart(app, "cost-over-time", 0.985, 170.);
    assert_eq!(app.shown_page(), "Sessions");
    let opus_on_tuesday = Chosen {
        dates: on(TUESDAY),
        models: vec![Some("opus".to_owned())],
        ..Chosen::default()
    };
    assert_eq!(chosen(app), opus_on_tuesday);

    change(app, |chosen| *chosen = Chosen::default());
    app.press_with_main_modifier("1");
    let tuesdays_at_14 = Chosen {
        weekdays: vec![Weekday::Tuesday],
        hours: vec![14.try_into().unwrap()],
        ..Chosen::default()
    };
    let cell = place_in(app, "activity-by-hour", 0., 27.);
    let width = app
        .cx
        .update(|window, _| window.find("activity-by-hour").bounds().size.width);
    let cell = cell + point(px(36.) + (width - px(36.)) * (14.4 / 24.), px(0.));
    app.cx.update(|window, cx| window.drag(cell, cell, cx));
    app.draw();
    assert_eq!((app.shown_page().as_str(), chosen(app)), ("Sessions", tuesdays_at_14));

    change(app, |chosen| *chosen = Chosen::default());
    app.press_with_main_modifier("1");
    click_chart(app, "sessions-at-once", 0.985, 100.);
    let tuesday = Chosen {
        dates: on(TUESDAY),
        ..Chosen::default()
    };
    assert_eq!((app.shown_page().as_str(), chosen(app)), ("Sessions", tuesday));
}

#[gpui_kit::test]
async fn an_entry_of_the_legend_leads_to_all_of_its_sessions(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    app.click("haiku, $30.00");
    let of_haiku = Chosen {
        models: vec![Some("haiku".to_owned())],
        ..Chosen::default()
    };
    assert_eq!((app.shown_page().as_str(), chosen(app)), ("Sessions", of_haiku));
    assert!(!app.service.is_asked_for_overview(), "nobody sees the page any more");
}

#[gpui_kit::test]
async fn the_focus_comes_back_from_a_session_found_through_a_chart(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    app.cx.update(|window, _| window.activate_window());
    app.draw();
    tab_to(app, "opus, ");
    app.press("right");
    assert_eq!(app.focused().as_deref(), Some("haiku, $30.00"));
    app.press("enter");
    assert_eq!(app.shown_page(), "Sessions");

    let asked = app.service.next();
    let page = SessionPage {
        period: None,
        total: 1,
        totals: None,
        rows: vec![SessionRow {
            session: SessionKey {
                agent_type: "claude-code".to_owned(),
                id: "42".to_owned(),
            },
            title: Some("Count the boats".to_owned()),
            project: Some(project("tidewater")),
            started_at: None,
            branches: Vec::new(),
            active_ms: 90_000,
            usage: usage(30),
            tool_calls: 0,
            failed_tool_calls: 0,
            subagents: 0,
        }],
    };
    asked.answer(Answer::Sessions(page), as_of(0));
    app.draw();
    tab_to(app, "1 session");
    app.press("enter");
    assert_eq!(app.shown_page(), "Session");
    app.press("escape");
    assert_eq!(app.shown_page(), "Sessions");
    assert_eq!(app.focused().as_deref(), Some("1 session"));

    app.press_with_main_modifier("1");
    serve(app, &Made::default());
    assert_eq!(app.shown_page(), "Overview");
    assert_eq!(app.focused().as_deref(), Some("Overview"));
    tab_to(app, "Cost, API");
}

/// A stop of the Tab key by the start of its name.
#[track_caller]
fn tab_to(app: &mut App, start: &str) {
    let mut reached = Vec::new();
    for _ in 0..20 {
        app.press("tab");
        let focused = app.focused().unwrap_or_default();
        if focused.starts_with(start) {
            return;
        }
        reached.push(focused);
    }
    panic!("the Tab key only reaches {reached:?}, not {start}");
}

#[gpui_kit::test]
async fn a_row_adds_its_filter_on_the_same_page(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    let mut expected = Chosen::default();

    click_row(app, "haiku");
    expected.models = vec![Some("haiku".to_owned())];
    assert_eq!(chosen(app), expected);
    serve(app, &Made::default());

    click_row(app, "Main thread");
    expected.threads = vec![ThreadKind::MainThread];
    assert_eq!(chosen(app), expected);
    serve(app, &Made::default());

    click_row(app, "tidewater");
    expected.projects = vec![Some(key("tidewater"))];
    assert_eq!(chosen(app), expected);
    let request = serve(app, &Made::default());
    assert_eq!(request.filter.projects, [Some(key("tidewater"))]);

    click_row(app, "Branch not known");
    expected.branches = vec![None];
    assert_eq!((app.shown_page().as_str(), chosen(app)), ("Overview", expected));
}

#[gpui_kit::test]
async fn one_project_has_its_branches_until_it_is_let_go_of(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    click_row(app, "tidewater");
    assert!(has_name_like(app, Role::Row, "lantern-api"), "the old numbers stay");
    serve(app, &Made::default());
    assert_eq!(app.names_of(Role::Table, |_| true)[0], "By branch");
    assert!(has_name_like(app, Role::Row, "main. "));
    stack_by(app, "Project");
    let request = serve(app, &Made::default());
    assert_eq!(request.stack_by, StackBy::Project);
    let main = name_like(app, Role::Row, "main. ");
    let bounds = element(app, &main).bounds();
    let colours = colours_in(app, bounds);
    let (slate, data) = app.cx.update(|_, cx| (cx.colours().slate, cx.colours().data));
    assert!(colours.contains(&slate.into()), "its bar is there");
    assert!(!data.iter().any(|colour| colours.contains(&(*colour).into())));

    change(app, |chosen| chosen.projects.clear());
    serve(app, &Made::default());
    assert_eq!(app.names_of(Role::Table, |_| true)[0], "By project");
    assert!(has_name_like(app, Role::Row, "lantern-api"));
}

#[gpui_kit::test]
async fn a_branch_of_an_old_answer_brings_its_project_back(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    click_row(app, "tidewater");
    serve(app, &Made::default());
    change(app, |chosen| chosen.projects.clear());

    click_row(app, "main. ");
    let main_of_tidewater = Chosen {
        projects: vec![Some(key("tidewater"))],
        branches: vec![Some("main".to_owned())],
        ..Chosen::default()
    };
    assert_eq!(chosen(app), main_of_tidewater);
}

#[gpui_kit::test]
async fn up_to_eight_rows_are_shown_in_full_and_otherwise_seven_and_the_rest(cx: &mut TestAppContext) {
    const NAMES: [&str; 9] = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];
    let of = |count: usize| Made {
        projects: NAMES.into_iter().take(count).zip((10..20).rev()).collect(),
        ..Made::default()
    };
    let app = &mut open_with(&of(8), cx).await;
    assert!(has_name_like(app, Role::Row, "h. ") && !has_name_like(app, Role::Row, "1 more"));

    renew(app, &of(9), 1);
    assert!(has_name_like(app, Role::Row, "g. ") && !has_name_like(app, Role::Row, "h. "));
    assert_eq!(
        name_like(app, Role::Row, "2 more projects"),
        "2 more projects. Cost: $23.00. Tokens: 23K. Share of the cost: 23.0%"
    );
    click_row(app, "2 more projects");
    assert_eq!(chosen(app).projects, [Some(key("h")), Some(key("i"))]);
}

#[gpui_kit::test]
async fn only_a_row_with_a_colour_of_its_own_and_the_rest_have_a_square(cx: &mut TestAppContext) {
    let app = &mut open_with(&nine_projects(), cx).await;
    let has_square = |app: &mut App, start: &str| {
        let row = name_like(app, Role::Row, start);
        let mut bounds = element(app, &row).bounds();
        bounds.size.width = px(20.);
        let colours = colours_in(app, bounds);
        app.cx.update(|_, cx| {
            let of_squares = cx.colours().data.into_iter().chain([cx.colours().others]);
            of_squares.into_iter().any(|colour| colours.contains(&colour.into()))
        })
    };
    stack_by(app, "Project");
    serve(app, &nine_projects());
    assert!(has_square(app, "a. ") && has_square(app, "g. ") && has_square(app, "2 more projects"));

    let mut eight = nine_projects();
    eight.projects.pop();
    renew(app, &eight, 1);
    assert!(has_square(app, "g. ") && !has_square(app, "h. "));
}

#[gpui_kit::test]
async fn a_newer_filter_takes_the_place_of_the_question_under_way(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    let first_model = app.cx.update(|_, cx| cx.colours().data[0]);
    change(app, |chosen| chosen.dates = Dates::LastDays(7));
    let overtaken = app.service.next_overview();
    change(app, |chosen| chosen.dates = Dates::LastDays(90));
    assert!(!overtaken.is_awaited());

    assert!(app.paints(first_model), "nothing is dimmed at first");
    app.pass(Duration::from_millis(200));
    assert!(!app.paints(first_model));
    assert!(has_name_like(app, Role::Row, "tidewater"));

    let more = Made {
        models: vec![("opus", 700), ("haiku", 300)],
        ..Made::default()
    };
    let request = serve(app, &more);
    assert_eq!(request.filter.dates.first, Some(date(2026, 10, 1)));
    assert!(app.paints(first_model));
    assert!(has_name_like(
        app,
        Role::Button,
        "Cost, API-equivalent US dollars: $1,000.00"
    ));
}

#[gpui_kit::test]
async fn a_click_on_an_old_chart_keeps_what_was_chosen_since(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    change(app, |chosen| chosen.projects = vec![Some(key("lantern-api"))]);
    app.click("haiku, $30.00");
    let both = Chosen {
        projects: vec![Some(key("lantern-api"))],
        models: vec![Some("haiku".to_owned())],
        ..Chosen::default()
    };
    assert_eq!((app.shown_page().as_str(), chosen(app)), ("Sessions", both));
}

#[gpui_kit::test]
async fn a_click_that_would_leave_nothing_stays_on_the_page(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    change(app, |chosen| chosen.models = vec![Some("opus".to_owned())]);
    let before = chosen(app);
    app.click("haiku, $30.00");
    assert_eq!((app.shown_page().as_str(), chosen(app)), ("Overview", before));
}

/// Of everything that begins within the bounds.
fn colours_in(app: &mut App, bounds: Bounds<Pixels>) -> Vec<Background> {
    app.cx.update(|window, _| {
        let scale = window.scale_factor();
        let quads = window.painted_quads().into_iter().filter(|quad| {
            let corner = point(px(quad.bounds.origin.x.0 / scale), px(quad.bounds.origin.y.0 / scale));
            bounds.contains(&corner)
        });
        quads.map(|quad| quad.background).collect()
    })
}

/// The colour of the square beside an entry of the legend, by its place among those of data.
fn colour_of(app: &mut App, entry: &str) -> Option<usize> {
    let button = name_like(app, Role::Button, &format!("{entry}, "));
    let bounds = element(app, &button).bounds();
    let colours = colours_in(app, bounds);
    let data = app.cx.update(|_, cx| cx.colours().data);
    data.iter().position(|colour| colours.contains(&(*colour).into()))
}

#[gpui_kit::test]
async fn whoever_has_a_colour_keeps_it_until_something_else_is_chosen(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    let of = |app: &mut App| ["opus", "haiku"].map(|model| colour_of(app, model));
    assert_eq!(of(app), [Some(0), Some(1)]);

    let turned = Made {
        models: vec![("haiku", 90), ("opus", 10)],
        ..Made::default()
    };
    renew(app, &turned, 1);
    assert_eq!(of(app), [Some(0), Some(1)]);

    stack_by(app, "Project");
    serve(app, &turned);
    stack_by(app, "Model");
    serve(app, &turned);
    assert_eq!(of(app), [Some(0), Some(1)]);

    change(app, |chosen| chosen.dates = Dates::LastDays(7));
    assert_eq!(of(app), [Some(0), Some(1)], "the old chart keeps its colours");
    serve(app, &turned);
    assert_eq!(of(app), [Some(1), Some(0)]);
}

#[gpui_kit::test]
async fn midnight_changes_the_dates_but_no_colour(cx: &mut TestAppContext) {
    let clock = SetClock::at("2026-12-29T23:59:30+00:00[Europe/London]");
    let app = &mut App::open_at(&clock, cx).await;
    serve(app, &Made::default());
    clock.set("2026-12-30T00:00:00+00:00[Europe/London]");
    app.pass(Duration::from_secs(60));

    let turned = Made {
        models: vec![("haiku", 90), ("opus", 10)],
        ..Made::default()
    };
    let request = serve(app, &turned);
    assert_eq!(request.filter.dates.last, Some(date(2026, 12, 30)));
    assert_eq!((colour_of(app, "opus"), colour_of(app, "haiku")), (Some(0), Some(1)));
}

#[gpui_kit::test]
async fn new_numbers_leave_the_focus_where_it_is(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    let focused = |app: &mut App| app.focused().unwrap().split(['.', ':']).next().unwrap().to_owned();
    while !app.focused().is_some_and(|name| name.starts_with("tidewater")) {
        app.press("tab");
    }
    app.press("down");
    assert_eq!(focused(app), "lantern-api");

    let turned = Made {
        projects: vec![("orrery", 70), ("lantern-api", 20), ("tidewater", 10)],
        ..Made::default()
    };
    renew(app, &turned, 1);
    assert_eq!(focused(app), "lantern-api");

    let gone = Made {
        projects: vec![("orrery", 70), ("tidewater", 30)],
        ..Made::default()
    };
    renew(app, &gone, 2);
    assert_eq!(focused(app), "tidewater");
    assert!(app.shows_focus());
}

#[gpui_kit::test]
async fn tab_leads_through_the_page_from_top_to_bottom(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    while !app.focused().is_some_and(|name| name.starts_with("Cost, API")) {
        app.press("tab");
    }
    let mut stops = Vec::new();
    for _ in 0..9 {
        stops.push(app.focused().unwrap().split(['.', ':', ',']).next().unwrap().to_owned());
        app.press("tab");
    }
    assert_eq!(
        stops,
        [
            "Cost",
            "Model",
            "opus",
            "Cost per day",
            "tidewater",
            "opus",
            "Main thread",
            "Active time by weekday and hour",
            "Most sessions at once",
        ]
    );
}

#[gpui_kit::test]
async fn an_older_value_stays_with_the_trouble_above_it(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    app.service.tell(as_of(1));
    app.cx.run_until_parked();
    app.service.next_overview().refuse(RequestError::AnswerTooLarge);
    app.draw();
    assert!(app.has_button("Try again") && has_name_like(app, Role::Row, "tidewater"));

    app.click("Try again");
    serve_as_of(app, &Made::default(), 1);
    assert!(!app.has_button("Try again"));
}

/// An answer in which nothing was used.
#[track_caller]
fn serve_nothing(app: &mut App) {
    let asked = app.service.next_overview();
    let DateRange { first, last } = request_of(&asked).filter.dates;
    let nothing = Overview {
        period: first.zip(last).map(|(first, last)| Period { first, last }),
        ..crate::charts::testing::overview()
    };
    asked.answer(Answer::Overview(Box::new(nothing)), as_of(0));
    app.draw();
}

fn names_of_projects(app: &mut App, names: &[&str]) {
    for asked in std::mem::take(&mut app.for_names) {
        if asked.request == Request::Projects {
            let projects = names.iter().map(|name| project(name)).collect();
            asked.answer(Answer::Projects(projects), as_of(0));
        }
    }
    app.draw();
}

#[gpui_kit::test]
async fn an_empty_day_leads_back_to_the_last_30_days(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    change(app, |chosen| chosen.dates = on(date(2026, 12, 25)));
    serve_nothing(app);
    let said = app.names_of(Role::Status, |_| true);
    assert_eq!(
        said,
        ["No session in these dates. No session sent a message on 25 Dec 2026."]
    );
    assert_eq!(app.names_of(Role::Table, |_| true), Vec::<String>::new());

    change(app, |chosen| chosen.hours = vec![15.try_into().unwrap()]);
    serve_nothing(app);
    let said = app.names_of(Role::Status, |_| true).remove(0);
    assert!(said.starts_with("No session passes the filters."), "{said}");
    assert!(!said.contains("working"), "without active time, nobody was: {said}");
    change(app, |chosen| chosen.hours.clear());
    serve_nothing(app);

    app.click("Show the last 30 days");
    assert_eq!(chosen(app), Chosen::default());
    serve(app, &Made::default());
    assert_eq!(app.names_of(Role::Table, |_| true).len(), 3);
}

#[gpui_kit::test]
async fn while_an_import_is_under_way_the_numbers_are_there_and_said_to_be_incomplete(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    let mut status = healthy();
    for source in &mut status.sources {
        source.up_to_date_since = None;
        source.remaining = Some(Remaining {
            files: 2656,
            bytes: 412_000_000,
        });
    }
    app.service.set_status(status);
    app.draw();
    let summary = app
        .cx
        .update(|window, _| window.find("filter-summary").label().unwrap().to_owned());
    assert!(summary.contains("these numbers aren’t complete"), "{summary}");
    assert!(has_name_like(app, Role::Row, "tidewater"));

    change(app, |chosen| chosen.dates = on(TUESDAY));
    let asked = app.service.next_overview();
    asked.answer(Answer::Overview(Box::new(crate::charts::testing::overview())), as_of(0));
    app.draw();
    let said = app.names_of(Role::Status, |_| true);
    assert!(
        said.iter().any(|words| words.starts_with("Nothing has arrived yet")),
        "{said:?}"
    );
}

#[gpui_kit::test]
async fn whatever_is_clicked_is_a_condition_in_the_filter_bar(cx: &mut TestAppContext) {
    let made = nine_projects();
    let app = &mut open_with(&made, cx).await;
    names_of_projects(app, &["h", "i"]);

    click_row(app, "2 more projects");
    serve(app, &made);
    assert!(app.has_button("Project: h and 1 more, 2 chosen"));
    app.click("Clear all");
    let request = serve(app, &made);
    assert_eq!(request.filter.projects, []);
    assert!(has_name_like(app, Role::Row, "2 more projects"));

    click_row(app, "Main thread");
    serve(app, &made);
    assert!(app.has_button("Subagent type: Main thread, 1 chosen"));
    app.click("Remove the subagent type filter");
    serve(app, &made);

    click_chart(app, "cost-over-time", 0.985, 170.);
    assert_eq!(app.shown_page(), "Sessions");
    assert!(app.has_button("Dates: 29 Dec 2026"));
    assert!(app.has_button("Model: opus, 1 chosen"));
    app.click("Clear all");
    app.press_with_main_modifier("1");
    let request = serve(app, &made);
    assert_eq!(
        (request.filter.models, request.filter.dates.first),
        (Vec::new(), Some(TUESDAY))
    );
    assert!(has_name_like(app, Role::Row, "2 more projects"));
}

fn nine_projects() -> Made {
    let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];
    Made {
        projects: names.into_iter().zip((10..20).rev()).collect(),
        ..Made::default()
    }
}

/// How far the foot of the last part is below what can be seen of the page above the running sessions.
fn hidden_below(app: &mut App) -> Pixels {
    app.cx
        .update(|window, _| window.find("Activity").bounds().bottom() - window.find("running").bounds().top())
}

#[track_caller]
fn assert_cannot_scroll(app: &mut App) {
    let top = |app: &mut App| element(app, "Headline numbers").bounds().top();
    let before = top(app);
    app.press("pagedown");
    app.draw();
    assert_eq!(top(app), before);
    assert!(hidden_below(app) <= px(0.));
}

#[gpui_kit::test]
async fn the_page_fits_a_new_window_without_scrolling_and_scrolls_in_a_low_one(cx: &mut TestAppContext) {
    let app = &mut open_with(&nine_projects(), cx).await;
    for scale in [1., 1.5, 2.] {
        app.cx.simulate_scale_factor_change(scale);
        resize(app, 1360., 960.);
        assert_cannot_scroll(app);
    }

    resize(app, 900., 520.);
    assert!(hidden_below(app) > px(0.));
    let top = element(app, "Headline numbers").bounds().top();
    app.press("pagedown");
    app.draw();
    assert!(element(app, "Headline numbers").bounds().top() < top);
    for _ in 0..5 {
        app.press("pagedown");
    }
    app.draw();
    assert!(hidden_below(app) <= px(0.));
}

#[gpui_kit::test]
async fn page_down_scrolls_the_page_from_the_navigation_too(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    resize(app, 900., 520.);
    tab_to(app, "Overview");
    let top = element(app, "Headline numbers").bounds().top();
    app.press("pagedown");
    app.draw();
    assert!(element(app, "Headline numbers").bounds().top() < top);
}

#[gpui_kit::test]
async fn a_legend_of_two_lines_takes_its_room_from_the_chart(cx: &mut TestAppContext) {
    const NAMES: [&str; 9] = [
        "observatory-control-panel",
        "observatory-weather-feed",
        "observatory-star-catalogue",
        "observatory-dome-firmware",
        "observatory-night-planner",
        "observatory-image-archive",
        "observatory-guest-booking",
        "observatory-handbook",
        "observatory-website",
    ];
    let made = Made {
        projects: NAMES.into_iter().zip((10..20).rev()).collect(),
        ..Made::default()
    };
    let app = &mut open_with(&made, cx).await;
    for (scale, width) in [(1., 1360.), (1.5, 1360.), (1., 900.)] {
        app.cx.simulate_scale_factor_change(scale);
        resize(app, width, 960.);
        let places = |app: &mut App| {
            app.cx.update(|window, _| {
                let below = window.find("Breakdowns").bounds().top();
                (window.find("cost-over-time").bounds(), below)
            })
        };
        let (chart, below) = places(app);
        assert_eq!(chart.bottom() + px(26.), below);

        stack_by(app, "Project");
        serve(app, &made);
        let (lower, still_below) = places(app);
        assert!(lower.size.height < chart.size.height, "the legend has one line");
        assert_eq!((lower.bottom(), still_below), (chart.bottom(), below));
        if width > 1000. {
            assert_cannot_scroll(app);
        }
        stack_by(app, "Model");
        serve(app, &made);
    }
}

#[gpui_kit::test]
async fn in_a_narrow_window_each_chart_of_activity_has_the_whole_width(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    for (width, is_one_row) in [(900., false), (1360., true)] {
        resize(app, width, 960.);
        let (part, activity, sessions) = app.cx.update(|window, _| {
            let [part, activity, sessions] =
                ["Activity", "activity-by-hour", "sessions-at-once"].map(|id| window.find(id).bounds());
            (part, activity, sessions)
        });
        let title = element(app, "Most sessions at once, per day").bounds();
        if is_one_row {
            assert!(activity.right() < title.left() && activity.top() == sessions.top());
        } else {
            assert!(activity.bottom() < title.top() && title.bottom() <= sessions.top());
            assert_eq!([activity.size.width, sessions.size.width], [part.size.width; 2]);
        }
    }
}

#[gpui_kit::test]
async fn no_headline_number_reaches_into_the_next(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    for width in [900., 1360., 2560.] {
        resize(app, width, 960.);
        let numbers = ["Tokens: ", "Active time: ", "Sessions: ", "Cache hit rate: "].map(|start| {
            let name = name_like(app, Role::Button, start);
            element(app, &name).bounds()
        });
        for pair in numbers.windows(2) {
            assert!(pair[0].right() < pair[1].left(), "{pair:?} at {width}");
        }
    }
}

#[gpui_kit::test]
async fn the_parts_find_room_at_every_width(cx: &mut TestAppContext) {
    let app = &mut open(cx).await;
    app.cx.simulate_scale_factor_change(1.5);
    let row_of = |app: &mut App, name: &str| element(app, name).bounds();
    for (width, has_one_row) in [(900., false), (1360., true), (2560., true)] {
        resize(app, width, 960.);
        let cost = name_like(app, Role::Button, "Cost, API");
        let tokens = name_like(app, Role::Button, "Tokens: ");
        let is_beside = row_of(app, &cost).top() == row_of(app, &tokens).top();
        assert_eq!(is_beside, has_one_row, "{width}");
        let [first, third] = ["By project", "By subagent type"].map(|table| row_of(app, table));
        assert_eq!(first.top() == third.top(), has_one_row, "{width}");
        let page = app.cx.update(|window, _| window.find("page").bounds());
        for name in ["Headline numbers", "Cost over time", "Breakdowns", "Activity"] {
            let part = row_of(app, name);
            assert!(part.right() <= page.right(), "{name} at {width}: {part:?}");
        }
    }
}
