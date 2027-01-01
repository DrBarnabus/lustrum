use std::{path::Path, time::Duration};

use gpui_kit::{
    Modifiers, MouseButton, NavigationDirection, Pixels, Point, Role, TestAppContext, point, px,
    test::{TestQueryExt, TestWindowExt},
};
use lustrum_model::{Project, ProjectKey, SessionKey};
use lustrum_protocol::{Answer, Request};

use super::{ListsWithSession, shown_session};
use crate::{
    data::{
        Chosen, Data, Dates, Slice, Surroundings,
        stand_in::{StandIn, as_of, in_folder},
    },
    navigation::{MOST_STEPS, Page, Way},
    test_app::{App, TestWindow, a_session},
    timeline::made_up::afternoon_page,
};

const IS_MACOS: bool = cfg!(target_os = "macos");
const BACK: &str = if IS_MACOS { "cmd-[" } else { "alt-left" };
const FORWARD: &str = if IS_MACOS { "cmd-]" } else { "alt-right" };
type Act = fn(&mut App);

const OVERVIEW: &str = "Back to Overview, last 30 days";

impl App {
    /// The names of Back and Forward, which are longer if they lead somewhere.
    fn ways(&mut self) -> [String; 2] {
        self.cx.update(|window, _| {
            ["step-back", "step-forward"].map(|id| window.find(id).label().unwrap_or_default().to_owned())
        })
    }

    fn press_side_button(&mut self, way: Way, at: Point<Pixels>) {
        let button = MouseButton::Navigate(match way {
            Way::Back => NavigationDirection::Back,
            Way::Forward => NavigationDirection::Forward,
        });
        self.cx.simulate_mouse_move(at, None, Modifiers::default());
        self.cx.simulate_mouse_down(at, button, Modifiers::default());
        self.cx.simulate_mouse_up(at, button, Modifiers::default());
        self.draw();
    }

    fn choose(&mut self, change: impl FnOnce(&mut Chosen)) {
        let filter = self.data.filter.clone();
        filter.update(&mut self.cx, |filter, cx| filter.change(change, cx));
        self.draw();
    }

    fn present_filter(&self) -> Chosen {
        self.data
            .filter
            .read_with(&self.cx, |filter, _| filter.chosen().clone())
    }

    fn narrow_to(&mut self, project: &str) {
        let slice = Slice {
            projects: vec![Some(key(project))],
            ..Slice::default()
        };
        self.navigation()
            .update(&mut self.cx, |navigation, cx| navigation.narrow(&slice, cx));
        self.draw();
    }

    fn count_steps(&self, way: Way) -> usize {
        self.navigation()
            .read_with(&self.cx, |navigation, _| navigation.count_steps(way))
    }
}

fn key(project: &str) -> ProjectKey {
    ProjectKey {
        root_path: format!("/work/{project}"),
        host: None,
    }
}

fn another_session() -> SessionKey {
    SessionKey {
        id: "another-session".to_owned(),
        ..a_session()
    }
}

#[gpui_kit::test]
async fn keys_buttons_and_side_buttons_all_go_back_and_forward(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.press_with_main_modifier("3");
    app.press_with_main_modifier("5");

    type Go = fn(&mut App, Way);
    let by_key: Go = |app, way| {
        app.press(match way {
            Way::Back => BACK,
            Way::Forward => FORWARD,
        });
    };
    let by_button: Go = |app, way| {
        app.click_on(match way {
            Way::Back => "step-back",
            Way::Forward => "step-forward",
        });
    };
    let by_side_button: Go = |app, way| app.press_side_button(way, point(px(600.), px(400.)));
    for go in [by_key, by_button, by_side_button] {
        for (way, page) in [
            (Way::Back, "Sessions"),
            (Way::Back, "Overview"),
            (Way::Back, "Overview"),
            (Way::Forward, "Sessions"),
            (Way::Forward, "Efficiency"),
            (Way::Forward, "Efficiency"),
        ] {
            go(&mut app, way);
            assert_eq!(app.shown_page(), page, "{way:?}");
            assert_eq!(app.focused().as_deref(), Some(page), "{way:?}");
        }
    }
}

#[gpui_kit::test]
async fn the_side_buttons_work_wherever_the_pointer_is(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    for id in ["step-back", "go-to-anything", "title-bar", "status", "dates"] {
        app.press_with_main_modifier("3");
        let at = app.cx.update(|window, _| window.find(id).bounds().center());
        app.press_side_button(Way::Back, at);
        assert_eq!(app.shown_page(), "Overview", "over {id}");
        assert_eq!(app.focused().as_deref(), Some("Overview"), "over {id}");
    }
}

#[gpui_kit::test]
async fn whatever_is_open_closes_with_a_step(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let count = |app: &mut App| app.cx.update(|window, _| window.elements().len());
    let go: [Act; 2] = [
        |app| app.press(BACK),
        |app| app.press_side_button(Way::Back, point(px(640.), px(300.))),
    ];
    let open: [(&str, Act); 3] = [
        ("the dates", |app| app.click_on("dates")),
        ("the search", |app| app.press_with_main_modifier("k")),
        ("the status", |app| app.click("Status: Up to date")),
    ];
    let of_overview = count(&mut app);
    for go in go {
        for (name, open) in open {
            app.press_with_main_modifier("3");
            let of_sessions = count(&mut app);
            open(&mut app);
            assert!(count(&mut app) > of_sessions, "{name}");

            go(&mut app);

            assert_eq!(app.shown_page(), "Overview", "{name}");
            assert_eq!(count(&mut app), of_overview, "{name} is still open");
            assert_eq!(app.focused().as_deref(), Some("Overview"), "{name}");
        }
    }
}

#[gpui_kit::test]
async fn a_button_that_leads_nowhere_is_off_and_never_has_the_focus(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    assert_eq!(app.ways(), ["Back", "Forward"]);
    let mut reached = Vec::new();
    for _ in 0..40 {
        app.press("tab");
        reached.extend(app.focused());
    }
    assert!(reached.contains(&"Go to anything".to_owned()));
    assert!(
        !reached.iter().any(|name| ["Back", "Forward"].contains(&name.as_str())),
        "{reached:?}"
    );
    for id in ["step-back", "step-forward"] {
        app.click_on(id);
        assert_eq!(app.shown_page(), "Overview");
    }
    // The window that tests have panics if it is moved.
    app.cx.update(|window, cx| {
        let from = window.find("step-back").bounds().center();
        window.drag(from, point(from.x + px(300.), from.y), cx);
    });

    app.press_with_main_modifier("3");
    assert_eq!(app.ways(), [OVERVIEW, "Forward"]);
    app.tab_to(OVERVIEW);
    app.press("enter");
    assert_eq!(app.shown_page(), "Overview");
    assert_eq!(app.ways(), ["Back", "Forward to Sessions, last 30 days"]);
    assert_eq!(app.focused().as_deref(), Some("Overview"), "the button is off by now");
}

#[gpui_kit::test]
async fn the_buttons_say_where_they_lead(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    for asked in std::mem::take(&mut app.for_names) {
        if asked.request == Request::Projects {
            let tidewater = Project {
                root_path: key("tidewater").root_path,
                host: None,
                display_name: "Tide\nwater".to_owned(),
            };
            asked.answer(Answer::Projects(vec![tidewater]), as_of(0));
        }
    }
    app.draw();

    app.narrow_to("tidewater");
    assert_eq!(app.ways()[0], OVERVIEW);
    app.press_with_main_modifier("3");
    assert_eq!(app.ways()[0], "Back to Overview, last 30 days, Tide water");

    let day = "2026-12-03".parse().unwrap();
    app.choose(|chosen| {
        chosen.dates = Dates::Between { first: day, last: day };
        chosen.projects.push(Some(key("orchard")));
    });
    app.press_with_main_modifier("4");
    assert_eq!(app.ways()[0], "Back to Sessions, 3 Dec 2026, Tide water and 1 more");

    app.choose(|chosen| {
        *chosen = Chosen {
            dates: Dates::AllTime,
            ..Chosen::default()
        }
    });
    app.press_with_main_modifier("5");
    assert_eq!(app.ways()[0], "Back to Tools, all time");

    app.press_with_main_modifier("2");
    app.press_with_main_modifier("1");
    assert_eq!(app.ways()[0], "Back to Live", "what runs now has no dates");
}

#[gpui_kit::test]
async fn a_session_is_named_by_its_title_on_one_line(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_session();
    app.press_with_main_modifier("3");
    assert_eq!(app.ways()[0], "Back to a session", "its title hasn't arrived");

    app.press(BACK);
    let mut session = afternoon_page();
    session.summary.title = Some("Prune the\npear trees".to_owned());
    for asked in app.service.take(|request| matches!(request, Request::Session(_))) {
        asked.answer(Answer::Session(Box::new(session.clone())), as_of(0));
    }
    app.draw();
    app.press(BACK);

    assert_eq!(app.shown_page(), "Overview");
    assert_eq!(app.ways(), ["Back", "Forward to Prune the pear trees"]);

    app.press(FORWARD);
    app.navigation().update(&mut app.cx, |navigation, cx| {
        navigation.open_session(another_session(), cx);
    });
    app.draw();
    assert_eq!(app.ways()[0], "Back to Prune the pear trees");
    app.press_with_main_modifier("3");
    assert_eq!(app.ways()[0], "Back to a session", "not by the title of the one before");
}

#[gpui_kit::test]
async fn the_hover_text_says_where_a_button_leads(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.press_with_main_modifier("3");
    app.cx.update(|window, cx| window.hover("step-back", cx));
    app.pass(Duration::from_secs(1));
    assert_eq!(app.names_of(Role::Tooltip, |_| true), [OVERVIEW]);
}

#[gpui_kit::test]
async fn only_what_changes_the_view_adds_a_step(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.press_with_main_modifier("1");
    app.click_on("Overview");
    assert_eq!(app.count_steps(Way::Back), 0);

    app.narrow_to("tidewater");
    app.narrow_to("tidewater");
    assert_eq!(app.count_steps(Way::Back), 1);

    app.open_session();
    app.open_session();
    assert_eq!(app.count_steps(Way::Back), 2);

    app.click_on("Overview");
    assert_eq!(app.count_steps(Way::Back), 3, "from the session to its page");
}

#[gpui_kit::test]
async fn a_filter_that_is_chosen_changes_the_step_that_it_is_chosen_on(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.press_with_main_modifier("3");
    app.choose(|chosen| chosen.dates = Dates::LastDays(7));
    assert_eq!(app.ways(), [OVERVIEW, "Forward"]);

    app.press(BACK);
    assert_eq!(app.present_filter().dates, Dates::LastDays(30));
    app.choose(|chosen| chosen.dates = Dates::AllTime);
    assert_eq!(app.ways()[1], "Forward to Sessions, last 7 days");

    app.press(FORWARD);
    assert_eq!(app.present_filter().dates, Dates::LastDays(7));
    app.press(BACK);
    assert_eq!(app.present_filter().dates, Dates::AllTime);
}

#[gpui_kit::test]
async fn a_new_step_drops_those_ahead(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    for key in ["3", "4"] {
        app.press_with_main_modifier(key);
    }
    app.press(BACK);
    app.press(BACK);
    app.press_with_main_modifier("5");

    assert_eq!(app.ways(), [OVERVIEW, "Forward"]);
}

#[gpui_kit::test]
async fn of_more_than_a_hundred_steps_the_oldest_go(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.navigation().update(&mut app.cx, |navigation, cx| {
        for page in [Page::Sessions, Page::Tools].into_iter().cycle().take(120) {
            navigation.open_page(page, cx);
        }
    });
    app.draw();

    assert_eq!(MOST_STEPS, 100);
    assert_eq!(app.count_steps(Way::Back), 99, "the present one counts too");
    for _ in 0..99 {
        app.press(BACK);
    }
    assert_eq!((app.ways()[0].as_str(), app.count_steps(Way::Forward)), ("Back", 99));
    assert_eq!(app.shown_page(), "Sessions", "the first Overview is gone");
}

#[gpui_kit::test]
async fn escape_goes_a_step_back_if_that_is_the_page_of_the_session(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.press_with_main_modifier("3");
    app.open_session();
    app.press("escape");
    assert_eq!(app.shown_page(), "Sessions");
    assert_eq!(app.ways(), [OVERVIEW, "Forward to a session"]);

    app.press(FORWARD);
    app.navigation().update(&mut app.cx, |navigation, cx| {
        navigation.open_session(another_session(), cx);
    });
    app.draw();
    app.press("escape");
    assert_eq!(app.shown_page(), "Sessions", "not the session before");
    assert_eq!(app.ways(), ["Back to a session", "Forward"]);

    app.press(BACK);
    app.press(BACK);
    let session = shown_session(&app).expect("a session is shown");
    let session = session.read_with(&app.cx, |page, _| page.session().clone());
    assert_eq!(session, a_session());
}

#[gpui_kit::test]
async fn the_focus_finds_its_row_again_after_several_steps(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let navigation = app.navigation();
    app.show_as_overview(|cx| ListsWithSession::new(navigation, cx));
    app.tab_to("First row");
    app.press("down");
    app.press("enter");
    app.press_with_main_modifier("4");

    for (key, focused) in [
        (BACK, "Session"),
        (BACK, "Second row"),
        (FORWARD, "Session"),
        ("escape", "Second row"),
    ] {
        app.press(key);
        assert_eq!(app.focused().as_deref(), Some(focused));
    }
}

async fn open_in(folder: &Path, cx: &mut TestAppContext) -> App {
    let surroundings = |service: &StandIn| Surroundings {
        state_folder: in_folder(folder.to_owned()),
        ..service.surroundings()
    };
    App::open_with_surroundings(StandIn::default(), surroundings, cx).await
}

#[gpui_kit::test]
async fn a_filter_that_comes_back_is_kept_for_the_next_start(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    cx.update(crate::init);
    let mut app = open_in(folder.path(), cx).await;
    app.choose(|chosen| chosen.dates = Dates::AllTime);
    app.narrow_to("tidewater");
    app.press(BACK);
    let chosen = app.present_filter();
    assert_eq!((chosen.dates, chosen.projects.len()), (Dates::AllTime, 0));

    let next = open_in(folder.path(), cx).await;
    assert_eq!(next.present_filter(), chosen);
}

#[gpui_kit::test]
async fn a_step_from_before_the_kept_filter_was_read_leaves_it_alone(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    cx.update(crate::init);
    let mut app = open_in(folder.path(), cx).await;
    app.choose(|chosen| chosen.dates = Dates::AllTime);

    let surroundings = Surroundings {
        state_folder: in_folder(folder.path().to_owned()),
        ..StandIn::default().surroundings()
    };
    let data = cx.update(|cx| {
        let data = Data::new(surroundings, cx);
        data.navigation
            .update(cx, |navigation, cx| navigation.open_page(Page::Sessions, cx));
        data
    });
    cx.run_until_parked();
    cx.update(|cx| {
        data.navigation
            .update(cx, |navigation, cx| navigation.step(Way::Back, cx));
    });

    let dates = data.filter.read_with(cx, |filter, _| filter.chosen().dates);
    assert_eq!(dates, Dates::AllTime);
}
