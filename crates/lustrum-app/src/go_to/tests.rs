use std::time::Duration;

use gpui_kit::{
    InputEvent, Modifiers, MouseButton, MouseDownEvent, Role, TestAppContext, point, px, size,
    test::{ElementSnapshot, TestQueryExt, TestWindowExt},
};
use lustrum_model::{FirstOf, FoundSession, LiveSession, LiveSessionUpdate, LiveUpdate, Project, SessionKey};
use lustrum_protocol::{Answer, Request, RequestError};

use crate::{
    data::{
        Dates,
        stand_in::{Asked, as_of},
    },
    navigation::GoToAnything,
    test_app::App,
};

fn found(id: &str, title: &str) -> FoundSession {
    FoundSession {
        session: SessionKey {
            agent_type: "claude-code".to_owned(),
            id: id.to_owned(),
        },
        title: Some(title.to_owned()),
        project: None,
        started_at: None,
        ended_at: Some(1_798_000_000_000),
    }
}

fn tidewater() -> Project {
    Project {
        root_path: "/work/tidewater".to_owned(),
        host: None,
        display_name: "tidewater".to_owned(),
    }
}

impl App {
    fn open_go_to(&mut self) {
        self.press_with_main_modifier("k");
        let mut asked = std::mem::take(&mut self.for_names);
        asked.extend(self.service.take(|request| *request == Request::Projects));
        for asked in asked {
            if asked.request == Request::Projects {
                asked.answer(Answer::Projects(vec![tidewater()]), as_of(0));
            }
        }
        self.draw();
    }

    fn search(&mut self) -> (String, Asked) {
        let mut asked = self.service.take(|request| matches!(request, Request::FindSessions(_)));
        let asked = asked.pop().expect("sessions were asked for");
        let Request::FindSessions(request) = &asked.request else {
            unreachable!();
        };
        (request.text.clone(), asked)
    }

    fn type_into_go_to(&mut self, text: &str) {
        self.cx.simulate_input(text);
        self.draw();
    }

    fn found_rows(&mut self) -> Vec<String> {
        self.names_of(Role::ListBoxOption, |_| true)
    }

    fn is_go_to_open(&mut self) -> bool {
        !self.names_of(Role::Dialog, |_| true).is_empty()
    }
}

fn answer(asked: Asked, sessions: Vec<FoundSession>) {
    asked.answer(Answer::FoundSessions(sessions), as_of(0));
}

#[gpui_kit::test]
async fn an_empty_text_shows_the_pages_and_the_latest_sessions(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_go_to();

    let (text, asked) = app.search();
    assert_eq!(text, "");
    answer(asked, vec![found("one", "Preview the tide chart")]);
    app.draw();

    assert_eq!(
        app.found_rows(),
        [
            "Overview",
            "Live",
            "Sessions",
            "Tools",
            "Efficiency",
            "Preview the tide chart, 23 Dec"
        ]
    );
}

#[gpui_kit::test]
async fn every_key_asks_again_and_an_older_answer_never_takes_the_place_of_a_newer_one(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_go_to();
    let (_, first) = app.search();

    app.type_into_go_to("t");
    let (text, older) = app.search();
    assert_eq!(text, "t");
    app.type_into_go_to("i");
    let (text, newer) = app.search();
    assert_eq!(text, "ti");
    assert!(!older.is_awaited() && !first.is_awaited());

    answer(newer, vec![found("new", "The tide tables")]);
    answer(older, vec![found("old", "Something with a t")]);
    app.draw();

    assert_eq!(app.found_rows(), ["tidewater", "The tide tables, 23 Dec"]);
}

#[gpui_kit::test]
async fn what_an_older_answer_no_longer_matches_is_left_out(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_go_to();
    let (_, asked) = app.search();
    answer(asked, vec![found("one", "The tide tables"), found("two", "Dead links")]);
    app.draw();

    app.type_into_go_to("tide");

    assert_eq!(app.found_rows(), ["tidewater", "The tide tables, 23 Dec"]);
}

#[gpui_kit::test]
async fn a_project_sets_the_filter_to_it(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.data.filter.update(&mut app.cx, |filter, cx| {
        filter.change(|chosen| chosen.dates = Dates::AllTime, cx);
    });
    app.press_with_main_modifier("3");
    app.open_go_to();

    app.type_into_go_to("tide");
    app.press("enter");

    assert!(!app.is_go_to_open());
    assert_eq!(app.shown_page(), "Sessions");
    let chosen = app.data.filter.read_with(&app.cx, |filter, _| filter.chosen().clone());
    assert_eq!(chosen.projects.len(), 1);
    assert_eq!(chosen.dates, Dates::AllTime);
    assert!(app.has_button("Project: tidewater, 1 chosen"));
}

#[gpui_kit::test]
async fn a_session_opens_with_the_way_back(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.press_with_main_modifier("f");
    app.open_go_to();
    let (_, asked) = app.search();
    answer(asked, vec![found("one", "Preview the tide chart")]);
    app.draw();

    app.press("up");
    app.press("enter");

    assert!(!app.is_go_to_open());
    assert_eq!(app.shown_page(), "Session");
    app.press("escape");
    assert_eq!(app.shown_page(), "Overview");
}

#[gpui_kit::test]
async fn escape_or_the_key_again_closes_it_and_the_focus_returns(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.press_with_main_modifier("f");

    for close in ["escape", "k"] {
        app.open_go_to();
        assert!(app.is_go_to_open());
        app.press("tab");
        app.type_into_go_to("ov");
        assert_eq!(app.found_rows(), ["Overview"], "the focus has left the field");
        if close == "k" {
            app.press_with_main_modifier(close);
        } else {
            app.press(close);
        }
        assert!(!app.is_go_to_open());
        assert_eq!(app.focused().as_deref(), Some("Dates: Last 30 days"));
        assert_eq!(app.shown_page(), "Overview");
    }
}

#[gpui_kit::test]
async fn a_page_is_gone_to_by_its_name(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_go_to();

    app.type_into_go_to("sess");
    app.press("enter");

    assert_eq!(app.shown_page(), "Sessions");
}

#[gpui_kit::test]
async fn a_session_that_runs_says_so(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let running = found("one", "Preview the tide chart");
    let summary = LiveSession {
        session: running.session.clone(),
        sources: Vec::new(),
        state: None,
        title: None,
        project: None,
        started_at: None,
        model: None,
        cost: None,
        context_tokens: None,
        active_subagents: 0,
        at_work: FirstOf::default(),
    };
    app.service.tell_live(&LiveUpdate {
        sessions: vec![LiveSessionUpdate {
            summary,
            events: Vec::new(),
            replaces_events: true,
        }],
        ended: Vec::new(),
    });
    app.open_go_to();

    let (_, asked) = app.search();
    answer(asked, vec![running]);
    app.draw();

    assert_eq!(
        app.found_rows().last().map(String::as_str),
        Some("Preview the tide chart, 23 Dec, running")
    );
}

#[gpui_kit::test]
async fn a_search_that_fails_says_why(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_go_to();
    let (_, asked) = app.search();
    answer(asked, vec![found("one", "Overhaul")]);
    app.draw();

    for text in ["over", "zz"] {
        app.press_with_main_modifier("a");
        app.type_into_go_to(text);
        let (_, asked) = app.search();
        asked.refuse(RequestError::AnswerTooLarge);
        app.draw();
        let said = app.names_of(Role::Status, |_| true);
        assert!(
            said.iter()
                .any(|words| !words.starts_with("Status") && !words.contains("Searching")),
            "{text}: {said:?}"
        );
        assert!(!said.iter().any(|words| words == "Searching"), "{text}: {said:?}");
    }
}

#[gpui_kit::test]
async fn enter_waits_a_moment_when_another_row_takes_the_place_of_the_cursor(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_go_to();
    let (_, asked) = app.search();
    answer(asked, Vec::new());
    app.draw();
    app.type_into_go_to("har");
    let (_, asked) = app.search();
    answer(asked, vec![found("old", "harbour")]);
    app.draw();
    app.press("backspace");
    let (_, asked) = app.search();
    answer(asked, vec![found("new", "hat")]);
    app.draw();

    app.press("enter");
    assert!(app.is_go_to_open());
    app.pass(Duration::from_millis(300));
    app.press("enter");
    assert!(!app.is_go_to_open());
}

#[gpui_kit::test]
async fn the_cursor_stays_in_sight_below_headings_in_a_low_window(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.cx.simulate_resize(size(px(900.), px(520.)));
    app.draw();
    app.open_go_to();
    let (_, asked) = app.search();
    answer(
        asked,
        (0..8).map(|n| found(&n.to_string(), &format!("session {n}"))).collect(),
    );
    app.draw();

    for key in std::iter::repeat_n("down", 10).chain(["up"; 10]) {
        app.press(key);
        app.draw();
        let (row, list) = app.cx.update(|window, _| {
            let rows = window.find_all_by_role(Role::ListBoxOption);
            let row = rows
                .iter()
                .find(|row| row.selected() == Some(true))
                .expect("a row under the cursor");
            (row.clone(), window.find("go-to-panel").bounds())
        });
        assert!(row.visible(), "{row:?}");
        assert!(row.bounds().bottom() <= list.bottom(), "{row:?} in {list:?}");
    }
}

#[gpui_kit::test]
async fn the_search_closes_the_pop_up_of_the_status(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let status = app.status().expect("a status");
    app.click(&status);
    let is_open = |app: &mut App| {
        let in_pop_up = |group: &ElementSnapshot| group.path().contains(&"pop-up-content".into());
        !app.names_of(Role::Group, in_pop_up).is_empty()
    };
    assert!(is_open(&mut app));

    app.open_go_to();

    assert!(!is_open(&mut app));
    app.press("escape");
    assert_eq!(app.focused().as_deref(), Some(status.as_str()));
}

#[gpui_kit::test]
async fn going_to_a_project_drops_what_belonged_to_the_one_before(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.data.filter.update(&mut app.cx, |filter, cx| {
        filter.change(
            |chosen| {
                chosen.branches = vec![Some("elsewhere".to_owned())];
                chosen.worktrees = vec![Some("/work/elsewhere".to_owned())];
                chosen.sources = vec!["wsl".to_owned()];
            },
            cx,
        );
    });
    app.open_go_to();
    app.type_into_go_to("tidew");
    app.press("enter");

    app.data.filter.read_with(&app.cx, |filter, _| {
        let chosen = filter.chosen();
        assert_eq!(chosen.projects.len(), 1);
        assert!(chosen.branches.is_empty() && chosen.worktrees.is_empty());
        assert_eq!(chosen.sources, ["wsl"]);
    });
}

#[gpui_kit::test]
async fn the_title_bar_opens_the_search(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.click("Go to anything");

    assert!(app.is_go_to_open());
    app.press("escape");
    assert!(!app.is_go_to_open());
    assert_eq!(app.focused().as_deref(), Some("Go to anything"));

    app.press("enter");
    assert!(app.is_go_to_open());
}

#[gpui_kit::test]
async fn the_button_says_which_keys_open_the_search(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.cx.update(|window, cx| window.hover("go-to-anything", cx));
    app.pass(Duration::from_secs(1));

    assert_eq!(app.names_of(Role::Tooltip, |_| true), ["Go to anything"]);
    let is_control_k = app.cx.update(|window, cx| {
        let binding = window.highest_precedence_binding_for_action(&GoToAnything)?;
        let [key] = binding.keystrokes() else {
            return None;
        };
        Some(key.key() == "k" && key.modifiers().secondary(cx))
    });
    assert_eq!(is_control_k, Some(true));
}

#[gpui_kit::test]
async fn a_press_on_the_button_does_not_move_or_resize_the_window(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let is_left_to_the_window = app.cx.update(|window, cx| {
        let button = window.find_by_label("Go to anything").bounds();
        let press = MouseDownEvent {
            button: MouseButton::Left,
            position: point(button.center().x, button.top()),
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(press.to_platform_input(), cx).propagate
    });
    assert!(!is_left_to_the_window);

    // The window that tests have panics if it is moved.
    app.cx.update(|window, cx| {
        let from = window.find_by_label("Go to anything").bounds().center();
        window.drag(from, point(from.x - px(300.), from.y), cx);
    });
}

#[gpui_kit::test]
async fn the_title_bar_stays_usable_while_the_search_is_open(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_go_to();

    app.cx.simulate_click(point(px(300.), px(16.)), Modifiers::default());
    app.draw();
    assert!(app.is_go_to_open());

    app.click("Go to anything");
    assert!(!app.is_go_to_open());

    app.click("Go to anything");
    assert!(app.is_go_to_open());
    app.cx.update(|window, cx| {
        let beside_the_search = point(px(40.), px(600.));
        window.drag(beside_the_search, beside_the_search, cx);
    });
    app.draw();
    assert!(!app.is_go_to_open());
}

#[gpui_kit::test]
async fn escape_closes_the_search_after_a_press_on_its_button_that_was_no_click(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_go_to();

    app.cx.update(|window, cx| {
        let button = window.find_by_label("Go to anything").bounds().center();
        window.drag(button, point(button.x, px(400.)), cx);
    });
    app.draw();
    assert!(app.is_go_to_open());
    app.press("escape");

    assert!(!app.is_go_to_open());
}

/// Only Windows has window buttons that the tests can press.
#[cfg(windows)]
#[gpui_kit::test]
async fn a_window_button_works_at_the_first_click_while_the_search_is_open(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_go_to();

    app.cx.update(|window, cx| {
        let close = window.find_by_label("Close").bounds().center();
        window.drag(close, close, cx);
    });
    app.cx.run_until_parked();

    assert!(cx.windows().is_empty());
}
