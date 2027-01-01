use std::time::Duration;

use gpui_kit::{
    Role, TestAppContext, px, size,
    test::{TestQueryExt, TestWindowExt},
};
use lustrum_model::{
    FilterOptions, Group, Hour, LiveSessionUpdate, LiveUpdate, Project, ProjectKey, Remaining, Report, ReportRequest,
    ThreadKind, Totals, UsageReport, UsageRow, Weekday, WorktreeOption,
};
use lustrum_protocol::{Answer, Request, RequestError};

use super::*;
use crate::{
    data::{
        Chosen, Surroundings,
        stand_in::{SetClock, StandIn, as_of, healthy, in_folder},
    },
    running::testing::session,
    test_app::{App, TestWindow},
};

fn project(root: &str, name: &str) -> Project {
    Project {
        root_path: root.to_owned(),
        host: None,
        display_name: name.to_owned(),
    }
}

fn key(root: &str) -> Option<ProjectKey> {
    Some(ProjectKey {
        root_path: root.to_owned(),
        host: None,
    })
}

fn some_projects() -> Vec<Project> {
    vec![
        project("/work/tidewater", "tidewater"),
        project("/work/lantern-api", "lantern-api"),
        project("/work/old/lantern-api", "lantern-api"),
    ]
}

fn options(branches: Vec<String>) -> FilterOptions {
    FilterOptions {
        models: vec!["claude-haiku-5-5".to_owned(), "claude-opus-5-6".to_owned()],
        branches,
        worktrees: vec![WorktreeOption {
            path: "/work/tidewater/trees/import".to_owned(),
            host: None,
        }],
    }
}

fn branches(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

impl App {
    fn give_names(&mut self, projects: &[Project], options: &FilterOptions) {
        let mut asked = std::mem::take(&mut self.for_names);
        asked.extend(
            self.service
                .take(|request| matches!(request, Request::Projects | Request::FilterOptions)),
        );
        for asked in asked {
            let answer = match asked.request {
                Request::Projects => Answer::Projects(projects.to_vec()),
                _ => Answer::FilterOptions(options.clone()),
            };
            asked.answer(answer, as_of(0));
        }
        self.draw();
    }

    fn with_names(&mut self) {
        self.give_names(&some_projects(), &options(branches(&["main", "tides"])));
    }

    fn chosen(&self) -> Chosen {
        self.data
            .filter
            .read_with(&self.cx, |filter, _| filter.chosen().clone())
    }

    fn change(&mut self, change: impl FnOnce(&mut Chosen)) {
        self.data.filter.update(&mut self.cx, |filter, cx| {
            assert!(filter.change(change, cx));
        });
        self.draw();
    }

    fn type_text(&mut self, text: &str) {
        self.cx.simulate_input(text);
        self.draw();
    }

    fn rows(&mut self) -> Vec<(String, bool)> {
        self.cx.update(|window, _| {
            window
                .find_all_by_role(Role::CheckBox)
                .iter()
                .map(|row| (row.label().unwrap_or_default().to_owned(), row.checked() == Some(true)))
                .collect()
        })
    }

    fn row_names(&mut self) -> Vec<String> {
        self.rows().into_iter().map(|(name, _)| name).collect()
    }

    fn cursor_row(&mut self) -> Option<String> {
        self.cx.update(|window, _| {
            let roles = [Role::CheckBox, Role::MenuItem, Role::MenuItemRadio];
            let rows = roles.into_iter().flat_map(|role| window.find_all_by_role(role));
            rows.into_iter()
                .find(|row| row.selected() == Some(true))
                .and_then(|row| row.label().map(str::to_owned))
        })
    }

    fn menu_name(&mut self) -> Option<String> {
        let mut names = self.names_of(Role::ListBox, |_| true);
        names.extend(self.names_of(Role::Menu, |_| true));
        names.pop()
    }

    fn summary(&mut self) -> String {
        let mut said = self.names_of(Role::Label, |_| true);
        said.extend(self.names_of(Role::Status, |_| true));
        said.join(" | ")
    }

    fn open_menu_of(&mut self, condition: &str) {
        self.tab_to("Add filter");
        self.press("enter");
        while self.cursor_row().as_deref() != Some(condition) {
            self.press("down");
        }
        self.press("enter");
    }
}

#[gpui_kit::test]
async fn every_condition_has_a_chip_that_the_keyboard_removes(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let mut projects = some_projects();
    projects[0] = project("/work/checkouts/tw", "tidewater");
    app.give_names(&projects, &options(branches(&["main", "tides"])));
    app.change(|chosen| {
        chosen.projects = vec![key("/work/checkouts/tw"), key("/work/lantern-api"), None];
        chosen.models = vec![None];
        chosen.branches = vec![Some("main".to_owned())];
        chosen.worktrees = vec![Some("/work/tidewater/trees/import".to_owned())];
        chosen.sources = vec!["wsl".to_owned()];
        chosen.weekdays = vec![Weekday::Tuesday];
        chosen.hours = vec![Hour::try_from(14).unwrap(), Hour::try_from(9).unwrap()];
        chosen.threads = vec![ThreadKind::SubagentType(None), ThreadKind::MainThread];
    });
    let chips = [
        ("Project: tidewater and 2 more, 3 chosen", "Remove the project filter"),
        ("Model: Model not known, 1 chosen", "Remove the model filter"),
        ("Branch: main, 1 chosen", "Remove the branch filter"),
        ("Worktree: import, 1 chosen", "Remove the worktree filter"),
        ("Source: wsl, 1 chosen", "Remove the source filter"),
        ("Weekday: Tuesday, 1 chosen", "Remove the weekday filter"),
        ("Hour: 09:00 to 10:00 and 1 more, 2 chosen", "Remove the hour filter"),
        (
            "Subagent type: Type not known and 1 more, 2 chosen",
            "Remove the subagent type filter",
        ),
    ];
    for (chip, _) in chips {
        assert!(app.has_button(chip), "{chip}");
    }

    for (place, (chip, remove)) in chips.into_iter().enumerate() {
        app.tab_to(remove);
        app.press("enter");

        assert!(!app.has_button(chip), "{chip} stays");
        let next = chips.get(place + 1).map_or("Add filter", |(chip, _)| chip);
        assert_eq!(app.focused().as_deref(), Some(next));
    }
    assert_eq!(app.chosen(), Chosen::default());
}

#[gpui_kit::test]
async fn a_condition_is_added_and_changed_by_keyboard_and_is_there_after_a_restart(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    cx.update(crate::init);
    let data_of = |service: &StandIn| Surroundings {
        state_folder: in_folder(folder.path().to_owned()),
        ..service.surroundings()
    };
    let mut app = App::open_with_surroundings(StandIn::default(), data_of, cx).await;
    app.with_names();

    app.open_menu_of("Project");
    app.with_names();
    assert_eq!(app.menu_name().as_deref(), Some("Project, 0 chosen"));
    assert_eq!(app.focused().as_deref(), Some("Find a project"));
    app.press("enter");
    app.press("down");
    app.press("down");
    app.press("enter");

    assert_eq!(
        app.chosen().projects,
        [key("/work/lantern-api"), key("/work/tidewater")]
    );
    assert_eq!(app.menu_name().as_deref(), Some("Project, 2 chosen"));
    app.press("escape");
    let chip = "Project: lantern-api and 1 more, 2 chosen";
    assert_eq!(app.focused().as_deref(), Some(chip));
    assert_eq!(app.shown_page(), "Overview");

    app.data
        .filter
        .read_with(&app.cx, |filter, cx| filter.finish_writing(cx))
        .await;
    let mut again = App::open_with_surroundings(StandIn::default(), data_of, cx).await;
    again.with_names();
    assert!(again.has_button(chip));
}

#[gpui_kit::test]
async fn what_only_a_click_sets_can_be_unticked_in_the_menu_of_its_chip(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.change(|chosen| chosen.weekdays = vec![Weekday::Monday, Weekday::Friday]);

    app.tab_to("Weekday: Monday and 1 more, 2 chosen");
    app.press("enter");
    assert_eq!(app.rows(), [("Monday".to_owned(), true), ("Friday".to_owned(), true)]);
    app.press("enter");

    assert_eq!(app.chosen().weekdays, [Weekday::Friday]);
    assert_eq!(app.rows(), [("Monday".to_owned(), false), ("Friday".to_owned(), true)]);
}

#[gpui_kit::test]
async fn a_menu_left_without_a_choice_leaves_no_chip(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.with_names();

    app.open_menu_of("Model");
    assert!(app.has_button("Model: choose, 0 chosen"));
    app.press("escape");

    assert!(!app.has_button("Model: choose, 0 chosen"));
    assert_eq!(app.focused().as_deref(), Some("Add filter"));
    assert_eq!(app.menu_name(), None);
}

#[gpui_kit::test]
async fn escape_closes_a_menu_first_and_only_then_goes_back(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.press_with_main_modifier("f");
    assert_eq!(app.focused().as_deref(), Some("Dates: Last 30 days"));
    assert!(app.shows_focus());

    app.press("enter");
    assert_eq!(app.cursor_row().as_deref(), Some("Last 30 days"));
    app.press("escape");
    assert_eq!(app.menu_name(), None);
    assert_eq!(app.focused().as_deref(), Some("Dates: Last 30 days"));

    app.press("enter");
    app.press("end");
    app.press("enter");
    assert_eq!(app.names_of(Role::Grid, |_| true).len(), 1);
    app.tab_to("The month before");
    app.press("enter");
    let month = app.names_of(Role::Grid, |_| true);
    assert!(month[0].starts_with("November 2026."), "{month:?}");
    app.press("escape");
    assert!(app.names_of(Role::Grid, |_| true).is_empty());
    assert_eq!(app.focused().as_deref(), Some("Dates: Last 30 days"));
}

#[gpui_kit::test]
async fn a_click_elsewhere_closes_a_menu_and_one_on_its_button_does_too(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;

    app.click("Dates: Last 30 days");
    app.click("Dates: Last 30 days");
    assert_eq!(app.menu_name(), None);

    app.click("Dates: Last 30 days");
    app.click("30 Nov to 29 Dec 2026");
    assert_eq!(app.menu_name(), None);
}

#[gpui_kit::test]
async fn a_range_of_dates_is_picked_by_keyboard(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.press_with_main_modifier("f");
    app.press("enter");
    app.press("down");
    app.press("enter");
    assert_eq!(app.chosen().dates, Dates::LastDays(90));
    assert_eq!(app.focused().as_deref(), Some("Dates: Last 90 days"));

    app.press("enter");
    app.press("end");
    app.press("enter");
    // Days that are yet to come can't be picked.
    app.press("right");
    app.press("down");
    app.press("up");
    app.press("enter");
    app.press("left");
    app.press("enter");
    app.press("right");
    app.press("enter");

    let dates = Dates::Between {
        first: "2026-12-21".parse().unwrap(),
        last: "2026-12-22".parse().unwrap(),
    };
    assert_eq!(app.chosen().dates, dates);
    assert_eq!(app.focused().as_deref(), Some("Dates: 21 Dec to 22 Dec 2026"));
    assert_eq!(app.summary(), "");
}

#[gpui_kit::test]
async fn one_day_and_a_range_over_a_year_and_a_change_of_the_clocks_can_be_picked(cx: &mut TestAppContext) {
    let clock = SetClock::at("2027-04-01T12:00:00+01:00[Europe/London]");
    cx.update(crate::init);
    let surroundings = |service: &StandIn| Surroundings {
        clock: clock.clock(),
        ..service.surroundings()
    };
    let mut app = App::open_with_surroundings(StandIn::default(), surroundings, cx).await;
    let pick_dates = |app: &mut App| {
        app.press_with_main_modifier("f");
        app.press("enter");
        app.press("end");
        app.press("enter");
    };

    pick_dates(&mut app);
    for key in [
        "shift-pageup",
        "pagedown",
        "pagedown",
        "pagedown",
        "pagedown",
        "pagedown",
        "pagedown",
        "pagedown",
    ] {
        app.press(key);
    }
    for key in ["pagedown", "pagedown"] {
        app.press(key);
    }
    app.press("enter");
    app.press("pagedown");
    app.press("pagedown");
    app.press("pagedown");
    app.press("enter");
    assert!(app.has_button("Dates: 1 Jan to 1 Apr 2027"));

    pick_dates(&mut app);
    app.press("pageup");
    app.press("enter");
    app.press("enter");
    assert!(app.has_button("Dates: 1 Mar 2027"));

    pick_dates(&mut app);
    app.press("pageup");
    app.press("pageup");
    app.press("pageup");
    app.press("enter");
    app.press("pagedown");
    app.press("enter");
    assert!(app.has_button("Dates: 1 Dec 2026 to 1 Jan 2027"));
    let dates = app
        .data
        .filter
        .read_with(&app.cx, |filter, _| filter.filter().unwrap().dates);
    assert_eq!(dates.first, Some("2026-12-01".parse().unwrap()));
}

#[gpui_kit::test]
async fn the_last_30_days_move_with_today(cx: &mut TestAppContext) {
    let clock = SetClock::at("2026-12-31T23:59:30+00:00[Europe/London]");
    cx.update(crate::init);
    let surroundings = |service: &StandIn| Surroundings {
        clock: clock.clock(),
        ..service.surroundings()
    };
    let mut app = App::open_with_surroundings(StandIn::default(), surroundings, cx).await;
    assert_eq!(app.summary(), "2 Dec to 31 Dec 2026");

    clock.set("2027-01-01T00:00:00+00:00[Europe/London]");
    app.pass(Duration::from_mins(1));

    assert_eq!(app.summary(), "3 Dec 2026 to 1 Jan 2027");
}

#[gpui_kit::test]
async fn names_that_arrive_late_or_never_are_said_to_be_missing(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;

    app.open_menu_of("Project");
    assert!(app.summary().contains("Loading"), "{}", app.summary());
    app.press("escape");

    for asked in std::mem::take(&mut app.for_names) {
        asked.refuse(RequestError::AnswerTooLarge);
    }
    app.draw();
    app.open_menu_of("Project");
    for asked in app.service.take(|_| true) {
        asked.refuse(RequestError::AnswerTooLarge);
    }
    app.draw();
    assert!(!app.summary().contains("Loading"), "{}", app.summary());

    app.press("escape");
    app.open_menu_of("Project");
    app.with_names();
    assert_eq!(app.row_names().len(), 3);
}

#[gpui_kit::test]
async fn names_from_before_stay_while_newer_ones_are_asked_for_when_a_menu_opens(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.with_names();
    app.change(|chosen| chosen.dates = Dates::LastDays(7));
    assert!(
        app.service
            .take(|request| matches!(request, Request::FilterOptions))
            .is_empty()
    );

    app.open_menu_of("Model");

    assert_eq!(app.row_names(), ["claude-haiku-5-5", "claude-opus-5-6"]);
    assert_eq!(
        app.service
            .take(|request| matches!(request, Request::FilterOptions))
            .len(),
        1
    );
}

fn spent_on(project: &str, branch: &str, nanodollars: u64) -> UsageRow {
    let mut totals = Totals::ZERO;
    totals.usage.cost.nanodollars = Some(nanodollars);
    UsageRow {
        group: Group::Branch {
            project: Some(self::project(project, project)),
            branch: Some(branch.to_owned()),
        },
        totals,
    }
}

#[gpui_kit::test]
async fn ticked_branches_come_first_then_the_dearest_of_the_chosen_projects(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let names = branches(&["cheap", "dear", "main", "never", "ticked"]);
    app.give_names(&some_projects(), &options(names));
    app.change(|chosen| {
        chosen.projects = vec![key("/work/tidewater")];
        chosen.branches = vec![Some("ticked".to_owned())];
    });

    app.tab_to("Branch: ticked, 1 chosen");
    app.press("enter");
    let asked = app.service.take(|request| matches!(request, Request::Report(_)));
    let [report] = <[_; 1]>::try_from(asked).ok().expect("one report");
    let Request::Report(ReportRequest { filter, .. }) = &report.request else {
        unreachable!();
    };
    assert!(filter.branches.is_empty() && filter.projects == [key("/work/tidewater")]);
    let rows = vec![
        spent_on("a", "dear", 5),
        spent_on("a", "main", 3),
        spent_on("a", "cheap", 4),
        spent_on("b", "main", 3),
    ];
    let answer = UsageReport {
        period: None,
        total: Totals::ZERO,
        rows,
    };
    report.answer(Answer::Report(Report::Usage(answer)), as_of(0));
    app.draw();

    assert_eq!(app.row_names(), ["ticked", "main", "dear", "cheap", "never"]);

    // Ticking moves no row.
    app.press("down");
    app.press("down");
    app.press("enter");
    assert_eq!(app.row_names(), ["ticked", "main", "dear", "cheap", "never"]);
    assert_eq!(app.menu_name().as_deref(), Some("Branch, 2 chosen"));
}

#[gpui_kit::test]
async fn thousands_of_branches_are_searched_and_only_what_can_be_seen_is_drawn(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let names = (0..6285).map(|number| format!("feature/{number:04}")).collect();
    app.give_names(&some_projects(), &options(names));
    app.open_menu_of("Branch");

    assert!(app.rows().len() < 20, "{}", app.rows().len());
    app.press("up");
    assert_eq!(app.cursor_row().as_deref(), Some("feature/6284"));

    app.type_text("/0042");
    assert_eq!(app.row_names(), ["feature/0042"]);
    app.press("enter");
    assert_eq!(app.chosen().branches, [Some("feature/0042".to_owned())]);
}

#[gpui_kit::test]
async fn two_projects_of_one_name_are_told_apart(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.with_names();
    app.open_menu_of("Project");

    assert_eq!(
        app.row_names(),
        [
            "lantern-api, /work/lantern-api",
            "lantern-api, /work/old/lantern-api",
            "tidewater"
        ]
    );
}

#[gpui_kit::test]
async fn sources_are_only_offered_when_there_are_several(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let mut app = App::open_with(service.clone(), cx).await;
    let offered = |app: &mut App| {
        app.tab_to("Add filter");
        app.press("enter");
        let rows = app.names_of(Role::MenuItem, |_| true);
        app.press("escape");
        rows
    };
    assert_eq!(offered(&mut app), ["Project", "Model", "Branch", "Worktree"]);

    let mut status = healthy();
    let mut second = status.sources[0].clone();
    second.name = "wsl".to_owned();
    status.sources.push(second);
    service.set_status(status);
    app.draw();

    assert_eq!(offered(&mut app).last().map(String::as_str), Some("Source"));
}

#[gpui_kit::test]
async fn an_import_is_told_where_the_dates_are(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let mut status = healthy();
    for source in &mut status.sources {
        source.up_to_date_since = None;
        source.remaining = Some(Remaining {
            files: 2656,
            bytes: 412_000_000,
        });
    }
    service.set_status(status);

    let mut app = App::open_with(service, cx).await;

    let words = "Importing. 2,656 files (412 MB) to go, so these numbers aren’t complete.";
    assert!(app.summary().contains(words), "{}", app.summary());
}

#[gpui_kit::test]
async fn in_the_narrowest_window_long_names_and_many_chips_leave_everything_in_reach(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let long = "long-name-".repeat(20);
    app.give_names(&[project("/work/long", &long)], &options(vec![long.clone()]));
    app.cx.simulate_resize(size(px(900.), px(520.)));
    app.change(|chosen| {
        chosen.projects = vec![key("/work/long")];
        chosen.models = vec![Some(long.clone())];
        chosen.branches = vec![Some(long.clone())];
        chosen.worktrees = vec![Some(format!("/work/{long}"))];
        chosen.sources = vec![long.clone()];
        chosen.weekdays = vec![Weekday::Monday];
        chosen.hours = vec![Hour::try_from(9).unwrap()];
        chosen.threads = vec![ThreadKind::MainThread];
    });

    let outside = app.cx.update(|window, _| {
        let width = window.viewport_size().width;
        let mut controls = window.find_all_by_role(Role::Button);
        controls.extend(window.find_all_by_role(Role::Label));
        let is_outside = |control: &&gpui_kit::base::test_support::ElementSnapshot| {
            let bounds = control.bounds();
            bounds.left() < px(0.) || bounds.right() > width
        };
        controls
            .iter()
            .filter(is_outside)
            .map(|control| control.label().map(str::to_owned))
            .collect::<Vec<_>>()
    });

    assert_eq!(outside, [] as [Option<String>; 0]);
    assert!(app.has_button("Add filter"));
}
#[gpui_kit::test]
async fn every_control_of_a_menu_closes_it_on_a_second_click(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.with_names();
    app.change(|chosen| chosen.models = vec![Some("claude-opus-5-6".to_owned())]);
    for control in ["add-filter", "open"] {
        app.cx.update(|window, cx| window.click(control, cx));
        app.draw();
        assert!(app.menu_name().is_some(), "{control}");
        app.cx.update(|window, cx| window.click(control, cx));
        app.draw();
        assert_eq!(app.menu_name(), None, "{control}");
    }
}

#[gpui_kit::test]
async fn a_menu_closes_when_the_focus_goes_elsewhere_but_not_with_the_window(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.click("Dates: Last 30 days");

    app.cx.deactivate_window();
    app.draw();
    assert!(app.menu_name().is_some());

    app.cx.update(|window, _| window.activate_window());
    app.draw();
    app.press_with_main_modifier("3");
    assert_eq!(app.menu_name(), None);
}

#[gpui_kit::test]
async fn tab_leaves_a_menu_from_its_control(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.with_names();
    app.change(|chosen| {
        chosen.models = vec![Some("claude-opus-5-6".to_owned())];
        chosen.weekdays = vec![Weekday::Monday];
    });
    let chip = "Model: claude-opus-5-6, 1 chosen";
    for (key, expected) in [
        ("tab", "Remove the model filter"),
        ("shift-tab", "Dates: Last 30 days, 30 Nov to 29 Dec 2026"),
    ] {
        app.tab_to(chip);
        app.press("enter");
        app.press(key);
        assert_eq!(app.menu_name(), None, "{key}");
        assert_eq!(app.focused().as_deref(), Some(expected), "{key}");
    }
}

#[gpui_kit::test]
async fn tab_stays_in_the_calendar(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.press_with_main_modifier("f");
    app.press("enter");
    app.press("end");
    app.press("enter");
    let days = app.focused();
    for key in ["tab", "shift-tab"] {
        let mut seen = Vec::new();
        for _ in 0..3 {
            app.press(key);
            assert_eq!(app.names_of(Role::Grid, |_| true).len(), 1, "{key}");
            seen.push(app.focused());
        }
        assert!(seen.contains(&days), "{key}: {seen:?}");
        assert!(seen.contains(&Some("The month before".to_owned())), "{key}: {seen:?}");
    }
}

fn many_branches() -> Vec<String> {
    (0..500).map(|number| format!("b{number:04}")).collect()
}

impl App {
    fn answer_the_report(&mut self, branches: &[String]) {
        let report = self.service.take(|request| matches!(request, Request::Report(_))).pop();
        let rows = branches
            .iter()
            .zip(1..)
            .map(|(branch, cost)| spent_on("a", branch, cost));
        report.expect("a report was asked for").answer(
            Answer::Report(Report::Usage(UsageReport {
                period: None,
                total: Totals::ZERO,
                rows: rows.collect(),
            })),
            as_of(0),
        );
        self.draw();
    }
}

#[gpui_kit::test]
async fn the_order_by_cost_never_moves_rows_that_someone_is_among(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.give_names(&some_projects(), &options(many_branches()));
    app.open_menu_of("Branch");
    app.press("down");

    app.answer_the_report(&many_branches());

    assert_eq!(app.cursor_row().as_deref(), Some("b0001"));
    assert_eq!(app.row_names().first().map(String::as_str), Some("b0000"));
}

#[gpui_kit::test]
async fn the_dearest_order_comes_at_once_and_is_only_asked_for_again_after_a_change(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.give_names(&some_projects(), &options(many_branches()));
    app.open_menu_of("Branch");
    app.answer_the_report(&many_branches());
    assert_eq!(app.row_names().first().map(String::as_str), Some("b0499"));
    app.press("escape");

    app.open_menu_of("Branch");
    assert_eq!(app.row_names().first().map(String::as_str), Some("b0499"));
    let asked = app.service.take(|request| matches!(request, Request::Report(_)));
    assert!(asked.is_empty());
    app.press("escape");

    app.change(|chosen| chosen.dates = Dates::LastDays(7));
    app.open_menu_of("Branch");
    app.answer_the_report(&many_branches());
}

#[gpui_kit::test]
async fn a_menu_says_why_names_are_missing_below_those_that_are_ticked(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.change(|chosen| chosen.models = vec![Some("gone-model".to_owned())]);
    app.tab_to("Model: gone-model, 1 chosen");
    app.press("enter");

    assert_eq!(app.row_names(), ["gone-model"]);
    assert!(app.summary().contains("Loading"), "{}", app.summary());
}

#[gpui_kit::test]
async fn a_screen_reader_hears_the_row_under_the_cursor(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.with_names();
    app.cx.simulate_accessibility_activation();
    app.open_menu_of("Model");
    assert!(app.is_read_out("claude-haiku-5-5, not ticked, 1 of 2"));

    app.press("down");
    app.press("enter");
    assert!(app.is_read_out("claude-opus-5-6, ticked, 2 of 2"));

    app.type_text("haiku");
    assert!(app.is_read_out("claude-haiku-5-5, not ticked, 1 of 1"));
}

#[gpui_kit::test]
async fn rows_that_add_or_lead_on_are_not_rows_to_choose_between(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.click("Dates: Last 30 days");
    assert_eq!(app.names_of(Role::MenuItem, |_| true), ["Choose dates"]);
    assert_eq!(app.names_of(Role::MenuItemRadio, |_| true).len(), 5);
}

#[gpui_kit::test]
async fn only_a_name_that_is_cut_short_is_shown_whole_on_hover(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let long = "long-name-".repeat(20);
    app.give_names(&[], &options(vec!["main".to_owned(), long.clone()]));
    app.open_menu_of("Branch");

    for (branch, shown) in [("main", Vec::new()), (long.as_str(), vec![long.clone()])] {
        let id = Value::Branch(Some(branch.to_owned())).id();
        app.cx.update(|window, cx| window.hover(SharedString::from(id), cx));
        app.pass(Duration::from_secs(1));
        assert_eq!(app.names_of(Role::Tooltip, |_| true), shown, "{branch}");
    }
}

#[gpui_kit::test]
async fn the_last_of_thousands_of_rows_is_whole_at_a_scale_that_rounds(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.cx.simulate_scale_factor_change(1.25);
    let names: Vec<String> = (0..6000).map(|number| format!("feature/{number:04}")).collect();
    app.give_names(&some_projects(), &options(names));
    app.open_menu_of("Branch");
    for key in ["down", "pagedown", "up", "up"] {
        app.press(key);
        app.draw();
        let (row, list) = app.cx.update(|window, _| {
            let rows = window.find_all_by_role(Role::CheckBox);
            let row = rows
                .iter()
                .find(|row| row.selected() == Some(true))
                .expect("a row under the cursor");
            (row.bounds(), window.find("pick-list").bounds())
        });
        assert!(
            row.bottom() <= list.bottom() + px(0.5) && row.top() >= list.top(),
            "{key}: {row:?} in {list:?}"
        );
    }
}

#[gpui_kit::test]
async fn a_short_list_is_as_tall_as_its_rows_at_a_scale_that_rounds(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.cx.simulate_scale_factor_change(1.75);
    app.with_names();
    app.open_menu_of("Model");
    app.press("down");
    app.draw();

    let (rows, list) = app.cx.update(|window, _| {
        let rows = window.find_all_by_role(Role::CheckBox);
        let bottoms: Vec<_> = rows.iter().map(|row| row.bounds().bottom()).collect();
        (bottoms, window.find("pick-list").bounds())
    });
    assert!(
        rows.iter().all(|bottom| *bottom <= list.bottom() + px(0.5)),
        "{rows:?} in {list:?}"
    );
}

#[gpui_kit::test]
async fn the_order_by_cost_comes_although_data_has_arrived_meanwhile(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.give_names(&some_projects(), &options(many_branches()));
    app.open_menu_of("Branch");

    app.service.tell(as_of(1));
    app.draw();
    app.answer_the_report(&many_branches());

    assert_eq!(app.row_names().first().map(String::as_str), Some("b0499"));
}

#[gpui_kit::test]
async fn shift_tab_leaves_a_menu_that_nothing_was_chosen_in_for_the_chip_before(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.with_names();
    app.change(|chosen| chosen.projects = vec![key("/work/tidewater")]);
    app.open_menu_of("Branch");

    app.press("shift-tab");

    assert_eq!(app.focused().as_deref(), Some("Remove the project filter"));
}

#[gpui_kit::test]
async fn the_way_out_says_what_holds_and_drops_it(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let data = app.data.clone();
    app.show_as_overview(move |cx| {
        cx.observe(&data.filter, |_, _, cx| cx.notify()).detach();
        WayOut(data)
    });
    app.change(|chosen| {
        chosen.dates = Dates::Between {
            first: "2026-12-25".parse().unwrap(),
            last: "2026-12-25".parse().unwrap(),
        };
    });
    assert!(
        app.summary()
            .contains("No session in these dates. No session sent a message on 25 Dec 2026."),
        "{}",
        app.summary()
    );
    assert!(!app.has_button("Clear filters"));

    app.change(|chosen| chosen.models = vec![None]);
    let said = app.summary();
    assert!(
        said.contains("No session passes the filters. 25 Dec 2026. Model: Model not known."),
        "{said}"
    );

    assert!(!app.has_button("Show all time"));
    app.click("Show the last 30 days");
    assert_eq!(app.chosen().dates, Dates::default());
    assert!(!app.has_button("Show the last 30 days"));
    app.click("Show all time");
    assert_eq!(app.chosen().dates, Dates::AllTime);
    app.click("Clear filters");
    assert!(app.chosen().models.is_empty());
    assert!(!app.has_button("Show all time") && !app.has_button("Show the last 30 days"));
}

struct WayOut(Data);

impl Render for WayOut {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.0.filter.read(cx).filter().cloned();
        let way_out = filter.map(|filter| nothing_passes(&self.0, &filter, Lacking::Sessions, true, cx));
        div().children(way_out)
    }
}

#[gpui_kit::test]
async fn clear_all_takes_the_place_of_the_range_and_leaves_the_dates(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.change(|chosen| chosen.dates = Dates::LastDays(7));
    assert!(!app.has_button("Clear all"));
    let range = app.summary();
    app.change(|chosen| {
        chosen.weekdays = vec![Weekday::Tuesday];
        chosen.sources = vec!["wsl".to_owned()];
    });
    assert!(!app.summary().contains(&range));

    app.click("Clear all");

    let chosen = app.chosen();
    assert_eq!(chosen.dates, Dates::LastDays(7));
    assert!(chosen.weekdays.is_empty() && chosen.sources.is_empty());
    assert!(!app.has_button("Clear all"));
    assert!(app.summary().contains(&range));
    assert_eq!(app.focused().as_deref(), Some("Add filter"));
}

#[gpui_kit::test]
async fn a_detached_checkout_is_named_so(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.give_names(&some_projects(), &options(branches(&["HEAD", "main"])));
    app.open_menu_of("Branch");
    assert_eq!(app.row_names(), ["detached", "main"]);

    app.press("enter");

    assert_eq!(app.chosen().branches, [Some("HEAD".to_owned())]);
    assert!(app.has_button("Branch: detached, 1 chosen"));
}

#[gpui_kit::test]
async fn a_name_is_put_on_one_line(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.give_names(&some_projects(), &options(branches(&["one\ntwo\u{202e}"])));
    app.open_menu_of("Branch");
    assert_eq!(app.row_names(), ["one two"]);

    app.press("enter");

    assert!(app.has_button("Branch: one two, 1 chosen"));
}

#[gpui_kit::test]
async fn a_first_import_is_not_mistaken_for_an_empty_history(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let mut status = healthy();
    for source in &mut status.sources {
        source.up_to_date_since = None;
        source.remaining = Some(Remaining { files: 5, bytes: 5 });
    }
    service.set_status(status);
    let mut app = App::open_with(service, cx).await;
    let data = app.data.clone();
    app.show_as_overview(move |cx| {
        cx.observe(&data.filter, |_, _, cx| cx.notify()).detach();
        NothingRecorded(data)
    });
    app.change(|chosen| {
        chosen.dates = Dates::AllTime;
        chosen.models = vec![None];
    });

    let said = app.summary();

    assert!(said.contains("Nothing has arrived yet"), "{said}");
}

struct NothingRecorded(Data);

impl Render for NothingRecorded {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.0.filter.read(cx).filter().cloned();
        div().children(filter.map(|filter| nothing_passes(&self.0, &filter, Lacking::Sessions, false, cx)))
    }
}

#[gpui_kit::test]
async fn the_page_of_what_runs_now_shows_and_clears_only_what_it_uses(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.with_names();
    app.change(|chosen| {
        chosen.projects = vec![key("/work/tidewater")];
        chosen.models = vec![Some("claude-opus-5-6".to_owned())];
        chosen.dates = Dates::LastDays(7);
    });
    app.service.tell_live(&LiveUpdate {
        sessions: ["a", "b"].map(runs).to_vec(),
        ended: Vec::new(),
    });
    app.draw();
    app.navigation()
        .update(&mut app.cx, |navigation, cx| navigation.open_page(Page::Live, cx));
    app.draw();

    let of_bar = |app: &mut App| {
        let mut buttons = app.names_of(Role::Button, |button| button.path().contains(&"filter-bar".into()));
        buttons.sort_unstable();
        buttons
    };
    assert_eq!(
        of_bar(&mut app),
        [
            "Add filter",
            "Clear all",
            "Project: tidewater, 1 chosen",
            "Remove the project filter"
        ]
    );
    let summary = |app: &mut App| {
        app.cx
            .update(|window, _| window.find("filter-summary").label().unwrap().to_owned())
    };
    assert_eq!(summary(&mut app), "0 of 2 running");

    app.press_with_main_modifier("f");
    assert_eq!(app.focused().as_deref(), Some("Add filter"));
    app.press("enter");
    assert_eq!(app.names_of(Role::MenuItem, |_| true), ["Project"]);
    app.press("escape");

    app.click("Clear all");
    assert_eq!(summary(&mut app), "2 running");
    assert_eq!(app.chosen().projects, []);
    assert_eq!(app.chosen().models, [Some("claude-opus-5-6".to_owned())]);
    assert_eq!(app.chosen().dates, Dates::LastDays(7));

    app.press_with_main_modifier("1");
    assert!(app.has_button("Model: claude-opus-5-6, 1 chosen"));
}

fn runs(id: &str) -> LiveSessionUpdate {
    LiveSessionUpdate {
        summary: session(id, None, 0),
        events: Vec::new(),
        replaces_events: true,
    }
}
