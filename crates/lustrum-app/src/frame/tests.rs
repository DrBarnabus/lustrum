mod steps;

use std::{cell::RefCell, rc::Rc, time::Duration};

use gpui_kit::{
    Role, TestAppContext, WindowVisibility,
    component::{ActiveTheme, Theme, ThemeMode},
};
use lustrum_model::{Direction, SessionKey};

use super::*;
use crate::{
    data::stand_in::StandIn,
    navigation::{ToolColumn, ToolsOpening},
    test_app::{App, TestWindow, a_session},
    ui::{ActiveColours, Button, Column, Link, LinkList, Roving, Row, Table, Tone},
};

fn shown_session(app: &App) -> Option<Entity<SessionPage>> {
    app.frame.read_with(&app.cx, |frame, _| frame.session.clone())
}

/// Opens a session in the way that every page has to.
struct PageWithSession {
    navigation: Entity<Navigation>,
    open: FocusHandle,
}

impl Render for PageWithSession {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let navigation = self.navigation.clone();
        Button::new("open", "Open a session", move |_, _, cx| {
            navigation.update(cx, |navigation, cx| navigation.open_session(a_session(), cx));
        })
        .track_focus(&self.open)
    }
}

/// Opens a session from a row and from a link, whose focus the page keeps.
struct ListsWithSession {
    navigation: Entity<Navigation>,
    scroll: ScrollHandle,
    row_stops: Entity<Roving>,
    link_stops: Entity<Roving>,
}

impl ListsWithSession {
    fn new(navigation: Entity<Navigation>, cx: &mut Context<Self>) -> Self {
        Self {
            navigation,
            scroll: ScrollHandle::new(),
            row_stops: cx.new(|_| Roving::default()),
            link_stops: cx.new(|_| Roving::default()),
        }
    }
}

impl Render for ListsWithSession {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let open = || {
            let navigation = self.navigation.clone();
            move |cx: &mut gpui_kit::App| {
                navigation.update(cx, |navigation, cx| navigation.open_session(a_session(), cx))
            }
        };
        let rows = ["First row", "Second row"].map(|name| {
            let open = open();
            Row::new(name, [(name, Tone::Plain)]).on_click(move |_, _, cx| open(cx))
        });
        let links = ["First link", "Second link"].map(|name| {
            let open = open();
            Link::new(name, name, "Detail", "Hover", move |_, _, cx| open(cx))
        });
        let table = Table::new("rows", "Rows", [Column::text("Name")], &self.scroll);
        let list = LinkList::new("links", "Links", links, &self.scroll);
        div()
            .child(table.rows(rows).stops(&self.row_stops))
            .child(list.stops(&self.link_stops))
    }
}

#[gpui_kit::test]
async fn a_click_in_the_navigation_opens_a_page(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    assert_eq!(app.shown_page(), "Overview");
    assert_eq!(app.current_in_navigation(), ["Overview"]);

    app.click("Sessions");
    assert_eq!(app.shown_page(), "Sessions");
    assert_eq!(app.current_in_navigation(), ["Sessions"]);
}

#[gpui_kit::test]
async fn each_page_has_a_shortcut_that_works_from_anywhere(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    for (key, page) in [
        ("3", "Sessions"),
        ("4", "Tools"),
        ("5", "Efficiency"),
        ("1", "Overview"),
        ("2", "Live"),
        ("3", "Sessions"),
    ] {
        app.press_with_main_modifier(key);
        assert_eq!(app.shown_page(), page);
    }

    app.press("tab");
    app.press_with_main_modifier("1");
    assert_eq!(app.shown_page(), "Overview");

    app.open_session();
    app.press_with_main_modifier("3");
    assert_eq!(app.shown_page(), "Sessions");
}

#[gpui_kit::test]
async fn a_session_leads_back_to_the_page_that_it_was_opened_from(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    for (key, page) in [("1", "Overview"), ("2", "Live"), ("3", "Sessions"), ("5", "Efficiency")] {
        app.press_with_main_modifier(key);
        app.open_session();
        assert_eq!(app.shown_page(), "Session");
        assert_eq!(app.current_in_navigation(), [page]);

        app.click_on("back");
        assert_eq!(app.shown_page(), page);

        app.open_session();
        app.press("escape");
        assert_eq!(app.shown_page(), page);
    }
}

#[gpui_kit::test]
async fn escape_does_nothing_on_a_page(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.press("shift-tab");
    app.press("shift-tab");
    app.press("escape");
    assert_eq!(app.shown_page(), "Overview");
    assert_eq!(app.focused().as_deref(), Some("Overview"));
}

#[gpui_kit::test]
async fn the_focus_returns_to_what_opened_the_session(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let navigation = app.navigation();
    app.show_as_overview(|cx| PageWithSession {
        navigation,
        open: cx.focus_handle(),
    });
    app.tab_to("Open a session");

    app.press("enter");
    assert_eq!(app.focused().as_deref(), Some("Session"));
    app.press("escape");
    assert_eq!(app.focused().as_deref(), Some("Open a session"));
}

#[gpui_kit::test]
async fn another_page_than_the_one_before_the_session_gets_the_focus_itself(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.tab_to("Go to anything");
    app.open_session();
    app.press_with_main_modifier("3");
    assert_eq!(app.shown_page(), "Sessions");
    assert_eq!(app.focused().as_deref(), Some("Sessions"));
}

#[gpui_kit::test]
async fn the_focus_returns_to_the_row_or_link_that_opened_the_session(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let navigation = app.navigation();
    app.show_as_overview(|cx| ListsWithSession::new(navigation, cx));
    for (first, second) in [
        ("First row", "Second row"),
        ("First link. Detail. Hover", "Second link. Detail. Hover"),
    ] {
        for (way_out, focused) in [
            ("escape", second),
            ("key of the page", second),
            // The item that was clicked keeps it.
            ("navigation", "Overview"),
        ] {
            app.tab_to(first);
            app.press("down");
            app.press("enter");
            assert_eq!(app.focused().as_deref(), Some("Session"));
            match way_out {
                "escape" => app.press("escape"),
                "navigation" => app.click("Overview"),
                _ => app.press_with_main_modifier("1"),
            }
            assert_eq!(app.focused().as_deref(), Some(focused), "{way_out}");
            assert_eq!(app.shown_page(), "Overview");
            if focused == second {
                app.press("up");
            }
        }
    }
}

#[gpui_kit::test]
async fn a_session_keeps_its_page_until_another_is_opened(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_session();
    let page = shown_session(&app);
    app.press("tab");
    assert_eq!(app.focused().as_deref(), Some("Back to Overview"));

    app.open_session();
    assert_eq!(shown_session(&app), page);
    assert_eq!(app.focused().as_deref(), Some("Back to Overview"));

    let another = SessionKey {
        id: "another-session".to_owned(),
        ..a_session()
    };
    app.navigation().update(&mut app.cx, |navigation, cx| {
        navigation.open_session(another, cx);
    });
    app.draw();
    assert_ne!(shown_session(&app), page);
    assert_eq!(app.focused().as_deref(), Some("Session"));
}

#[gpui_kit::test]
async fn a_focus_that_nothing_shows_goes_to_the_page(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let not_drawn = app.cx.update(|_, cx| cx.focus_handle());
    app.cx.update(|window, cx| not_drawn.focus(window, cx));
    app.draw();
    assert_eq!(app.focused().as_deref(), Some("Overview"));

    app.press_with_main_modifier("3");
    assert_eq!(app.shown_page(), "Sessions");
}

#[gpui_kit::test]
async fn the_keys_work_after_the_focused_control_is_gone(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_session();
    app.press("tab");
    assert_eq!(app.focused().as_deref(), Some("Back to Overview"));

    app.press("enter");
    assert_eq!(app.shown_page(), "Overview");
    app.press_with_main_modifier("3");
    assert_eq!(app.shown_page(), "Sessions");
}

#[gpui_kit::test]
async fn tab_goes_from_the_page_through_everything_and_round_again(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_session();
    for name in [
        "Back to Overview",
        "Back to Overview, last 30 days",
        "Go to anything",
        "Overview",
        "Status: Up to date",
        "Back to Overview",
    ] {
        app.press("tab");
        assert_eq!(app.focused().as_deref(), Some(name));
    }
    app.press("shift-tab");
    assert_eq!(app.focused().as_deref(), Some("Status: Up to date"));
}

#[gpui_kit::test]
async fn the_arrows_move_in_the_navigation_and_enter_opens(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.press("shift-tab");
    app.press("shift-tab");
    app.press("down");
    assert_eq!(app.shown_page(), "Overview");
    app.press("enter");
    assert_eq!(app.shown_page(), "Live");
    assert_eq!(app.focused().as_deref(), Some("Live"));
}

#[gpui_kit::test]
async fn only_the_keyboard_shows_where_the_focus_is(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    assert!(!app.shows_focus());
    app.press("tab");
    assert!(app.shows_focus());
    app.click("Sessions");
    assert!(!app.shows_focus());

    app.open_session();
    app.press("tab");
    assert_eq!(app.focused().as_deref(), Some("Back to Sessions"));
    assert!(app.shows_focus());
}

#[gpui_kit::test]
async fn every_control_has_a_name(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_session();
    assert_eq!(
        app.names_of(Role::Tab, |_| true),
        ["Overview", "Live", "Sessions", "Tools", "Efficiency"]
    );
    let buttons = app.names_of(Role::Button, |_| true);
    assert!(buttons.contains(&"Back to Overview".to_owned()));
    assert!(buttons.iter().all(|name| !name.is_empty()), "{buttons:?}");
}

/// The system is light in tests.
#[gpui_kit::test]
async fn the_window_opens_in_the_theme_of_the_system(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
    });
    let app = App::open_after_init(StandIn::default(), cx).await;
    assert!(!app.cx.read(|cx| cx.theme().is_dark()));
}

#[gpui_kit::test]
async fn light_and_dark_each_have_their_own_colours(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let mut frames = Vec::new();
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        app.cx.update(|_, cx| Theme::change(mode, None, cx));
        app.draw();
        let colours = app.cx.update(|_, cx| cx.colours());
        assert!(app.paints(colours.frame));
        assert!(app.paints(colours.page));
        assert!(app.paints(colours.accent_tint));
        frames.push(colours.frame);
    }
    assert_ne!(frames[0], frames[1]);
}

#[gpui_kit::test]
async fn a_minimised_window_rests_until_it_is_shown_again(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let is_seen = |app: &App| app.data.shown.read_with(&app.cx, |shown, _| shown.is_window_visible());
    assert!(is_seen(&app));

    app.cx.simulate_visibility_change(WindowVisibility::Hidden);
    assert!(!is_seen(&app));
    app.service.go_away();
    app.service.come_back();
    app.pass(Duration::from_mins(1));
    assert_eq!(app.service.attempts(), 1);

    app.cx.simulate_visibility_change(WindowVisibility::Visible);
    app.draw();
    assert!(is_seen(&app));
    assert_eq!(app.service.attempts(), 2);
}

#[gpui_kit::test]
async fn the_page_of_tools_hears_what_it_is_opened_with(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_session();
    let navigation = app.navigation();
    let heard = Rc::new(RefCell::new(Vec::new()));
    let hearing = heard.clone();
    let _subscription = app.cx.update(|_, cx| {
        cx.subscribe(&navigation, move |_, opening: &ToolsOpening, _| {
            hearing.borrow_mut().push(opening.clone());
        })
    });
    let opening = ToolsOpening::SortedBy {
        column: ToolColumn::FailureRate,
        direction: Direction::Descending,
    };

    navigation.update(&mut app.cx, |navigation, cx| navigation.open_tools(opening.clone(), cx));
    app.draw();

    assert_eq!(*heard.borrow(), [opening]);
    assert_eq!(app.shown_page(), "Tools");
}
