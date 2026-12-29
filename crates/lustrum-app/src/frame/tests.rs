use gpui_kit::{
    Hsla, Role, TestAppContext, VisualTestContext,
    component::{ActiveTheme, Theme, ThemeMode},
    test::{TestQueryExt, TestWindowExt},
};
use lustrum_model::SessionKey;

use super::*;
use crate::{
    ui::{ActiveColours, Button},
    window::{open, options},
};

const MAIN_MODIFIER: &str = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };

struct App {
    frame: Entity<Frame>,
    cx: VisualTestContext,
}

impl App {
    async fn open(cx: &mut TestAppContext) -> Self {
        cx.update(crate::init);
        Self::open_after_init(cx).await
    }

    async fn open_after_init(cx: &mut TestAppContext) -> Self {
        let (window, frame) = cx
            .update(|cx| open(options(cx), || {}, cx))
            .await
            .expect("the window opens");
        let mut app = Self {
            frame,
            cx: VisualTestContext::from_window(window, cx),
        };
        app.draw();
        app
    }

    fn draw(&mut self) {
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.render_frame(cx));
    }

    fn press(&mut self, key: &str) {
        self.cx.update(|window, cx| window.press(key, cx));
        self.draw();
    }

    fn press_with_main_modifier(&mut self, key: &str) {
        self.press(&format!("{MAIN_MODIFIER}-{key}"));
    }

    fn click(&mut self, name: &str) {
        self.cx.update(|window, cx| {
            let center = window.find_by_label(name).bounds().center();
            window.drag(center, center, cx);
        });
        self.draw();
    }

    fn open_session(&mut self) {
        self.navigation().update(&mut self.cx, |navigation, cx| {
            navigation.open_session(a_session(), cx);
        });
        self.draw();
    }

    fn shown_session(&self) -> Option<Entity<SessionPage>> {
        self.frame.read_with(&self.cx, |frame, _| frame.session.clone())
    }

    fn navigation(&self) -> Entity<Navigation> {
        self.frame.read_with(&self.cx, |frame, _| frame.navigation().clone())
    }

    fn shown_page(&mut self) -> String {
        self.cx
            .update(|window, _| window.find("page").label().expect("a page has a name").to_owned())
    }

    fn current_in_navigation(&mut self) -> Vec<String> {
        self.names_of(Role::Tab, |item| item.selected() == Some(true))
    }

    /// The innermost, because a page counts as focused with everything in it.
    fn focused(&mut self) -> Option<String> {
        self.cx.update(|window, _| {
            window
                .elements()
                .into_iter()
                .filter(|element| element.focused() == Some(true))
                .max_by_key(|element| element.path().len())
                .and_then(|element| element.label().map(str::to_owned))
        })
    }

    fn names_of(&mut self, role: Role, is_wanted: impl Fn(&gpui_kit::test::ElementSnapshot) -> bool) -> Vec<String> {
        self.cx.update(|window, _| {
            window
                .find_all_by_role(role)
                .iter()
                .filter(|element| is_wanted(element))
                .map(|element| element.label().unwrap_or_default().to_owned())
                .collect()
        })
    }

    fn shows_focus(&mut self) -> bool {
        self.cx.update(|window, cx| {
            let ring = cx.colours().accent;
            window
                .painted_quads()
                .iter()
                .any(|quad| quad.border_color == ring && quad.border_widths.top.0 > 0.0)
        })
    }

    fn paints(&mut self, colour: Hsla) -> bool {
        self.cx.update(|window, _| {
            window
                .painted_quads()
                .iter()
                .any(|quad| quad.background == colour.into())
        })
    }
}

fn a_session() -> SessionKey {
    SessionKey {
        agent_type: "claude-code".to_owned(),
        id: "a-session".to_owned(),
    }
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
    for (key, page) in [("3", "Sessions"), ("1", "Overview"), ("3", "Sessions")] {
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
    for (key, page) in [("1", "Overview"), ("3", "Sessions")] {
        app.press_with_main_modifier(key);
        app.open_session();
        assert_eq!(app.shown_page(), "Session");
        assert_eq!(app.current_in_navigation(), [page]);

        app.click(&format!("Back to {page}"));
        assert_eq!(app.shown_page(), page);

        app.open_session();
        app.press("escape");
        assert_eq!(app.shown_page(), page);
    }
}

#[gpui_kit::test]
async fn escape_does_nothing_on_a_page(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.press("tab");
    app.press("escape");
    assert_eq!(app.shown_page(), "Overview");
    assert_eq!(app.focused().as_deref(), Some("Overview"));
}

#[gpui_kit::test]
async fn the_focus_returns_to_what_opened_the_session(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    let navigation = app.navigation();
    app.frame.update(&mut app.cx, |frame, cx| {
        let page = cx.new(|cx| PageWithSession {
            navigation,
            open: cx.focus_handle(),
        });
        frame.overview = page.into();
        cx.notify();
    });
    app.draw();
    app.press("tab");
    assert_eq!(app.focused().as_deref(), Some("Open a session"));

    app.press("enter");
    assert_eq!(app.focused().as_deref(), Some("Session"));
    app.press("escape");
    assert_eq!(app.focused().as_deref(), Some("Open a session"));
}

#[gpui_kit::test]
async fn a_session_keeps_its_page_until_another_is_opened(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.open_session();
    let page = app.shown_session();
    app.press("tab");
    assert_eq!(app.focused().as_deref(), Some("Back to Overview"));

    app.open_session();
    assert_eq!(app.shown_session(), page);
    assert_eq!(app.focused().as_deref(), Some("Back to Overview"));

    let another = SessionKey {
        id: "another-session".to_owned(),
        ..a_session()
    };
    app.navigation().update(&mut app.cx, |navigation, cx| {
        navigation.open_session(another, cx);
    });
    app.draw();
    assert_ne!(app.shown_session(), page);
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
    for name in ["Back to Overview", "Overview", "Back to Overview"] {
        app.press("tab");
        assert_eq!(app.focused().as_deref(), Some(name));
    }
    app.press("shift-tab");
    assert_eq!(app.focused().as_deref(), Some("Overview"));
}

#[gpui_kit::test]
async fn the_arrows_move_in_the_navigation_and_enter_opens(cx: &mut TestAppContext) {
    let mut app = App::open(cx).await;
    app.press("tab");
    app.press("down");
    assert_eq!(app.shown_page(), "Overview");
    app.press("enter");
    assert_eq!(app.shown_page(), "Sessions");
    assert_eq!(app.focused().as_deref(), Some("Sessions"));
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
    assert_eq!(app.names_of(Role::Tab, |_| true), ["Overview", "Sessions"]);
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
    let app = App::open_after_init(cx).await;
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
