use std::time::Duration;

use gpui_kit::{
    AppContext, Context, Entity, Hsla, InputEvent, Modifiers, MouseButton, Pixels, Point, Render, Role, ScrollDelta,
    ScrollEvent, TestAppContext, VisualTestContext, WindowOptions,
    test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt},
};
use lustrum_model::SessionKey;
use lustrum_protocol::Request;

use crate::{
    data::{
        Data, Surroundings,
        stand_in::{Asked, SetClock, StandIn},
    },
    frame::Frame,
    navigation::Navigation,
    ui::ActiveColours,
    window,
};

pub const MAIN_MODIFIER: &str = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };

pub trait TestWindow {
    /// How many frames are drawn after everything that is done to it.
    const FRAMES: usize = 1;

    fn window(&mut self) -> &mut VisualTestContext;

    fn draw(&mut self) {
        for _ in 0..Self::FRAMES {
            self.window().run_until_parked();
            self.window().update(|window, cx| window.render_frame(cx));
        }
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.window().update(|window, cx| window.press(key, cx));
            self.draw();
        }
    }

    fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        self.window().update(|window, cx| window.drag(from, to, cx));
        self.draw();
    }

    fn click_at(&mut self, at: Point<Pixels>) {
        self.drag(at, at);
    }

    fn button(&mut self, at: Point<Pixels>, is_down: bool) {
        self.window().update(|window, cx| {
            if is_down {
                window.pointer_down(at, MouseButton::Left, cx);
            } else {
                window.pointer_up(at, MouseButton::Left, cx);
            }
        });
        self.draw();
    }

    fn point_at(&mut self, at: Point<Pixels>) {
        self.window().update(|window, cx| window.pointer_move(at, None, cx));
        self.draw();
    }

    /// Neither moves the pointer there nor draws, because not every test wants both.
    fn turn_wheel(&mut self, modifiers: Modifiers, at: Point<Pixels>, by: Point<Pixels>) {
        self.window().update(|window, cx| {
            let event = ScrollEvent {
                position: at,
                delta: ScrollDelta::Pixels(by),
                modifiers,
                ..ScrollEvent::default()
            };
            window.dispatch_event(event.to_platform_input(), cx);
        });
    }

    fn find(&mut self, start: &str) -> Option<ElementSnapshot> {
        self.window().update(|window, _| {
            let mut elements = window.elements().into_iter();
            elements.find(|element| element.label().is_some_and(|name| name.starts_with(start)))
        })
    }

    #[track_caller]
    fn element(&mut self, start: &str) -> ElementSnapshot {
        self.find(start).unwrap_or_else(|| panic!("nothing is called {start}"))
    }

    fn shows_focus(&mut self) -> bool {
        self.window().update(|window, cx| {
            let ring = cx.colours().accent;
            window
                .painted_quads()
                .iter()
                .any(|quad| quad.border_color == ring && quad.border_widths.top.0 > 0.0)
        })
    }
}

/// The view isn't drawn yet.
pub async fn open_view<V: Render>(
    cx: &mut TestAppContext,
    view: impl FnOnce(&mut Context<V>) -> V + 'static,
) -> (Entity<V>, VisualTestContext) {
    cx.update(crate::init);
    let opening = cx.update(|cx| gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(view)));
    let (window, view) = opening.await.expect("the window opens");
    (view, VisualTestContext::from_window(window, cx))
}

/// The app in a window that nobody sees, with a stand-in for the service.
pub struct App {
    pub frame: Entity<Frame>,
    pub data: Data,
    pub service: StandIn,
    /// What the filter bar asked as the app connected. Tests of the bar answer it.
    pub for_names: Vec<Asked>,
    pub cx: VisualTestContext,
}

impl TestWindow for App {
    fn window(&mut self) -> &mut VisualTestContext {
        &mut self.cx
    }
}

impl App {
    pub async fn open(cx: &mut TestAppContext) -> Self {
        cx.update(crate::init);
        Self::open_after_init(StandIn::default(), cx).await
    }

    pub async fn open_with(service: StandIn, cx: &mut TestAppContext) -> Self {
        cx.update(crate::init);
        Self::open_after_init(service, cx).await
    }

    pub async fn open_after_init(service: StandIn, cx: &mut TestAppContext) -> Self {
        Self::open_with_surroundings(service, StandIn::surroundings, cx).await
    }

    /// After [`crate::init`].
    pub async fn open_with_surroundings(
        service: StandIn,
        surroundings: impl Fn(&StandIn) -> Surroundings,
        cx: &mut TestAppContext,
    ) -> Self {
        let surroundings = surroundings(&service);
        Self::open_in(service, surroundings, cx).await
    }

    /// With a clock that the test can move.
    pub async fn open_at(clock: &SetClock, cx: &mut TestAppContext) -> Self {
        cx.update(crate::init);
        let service = StandIn::default();
        let surroundings = Surroundings {
            clock: clock.clock(),
            instant: clock.instant(),
            ..service.surroundings()
        };
        Self::open_in(service, surroundings, cx).await
    }

    async fn open_in(service: StandIn, surroundings: Surroundings, cx: &mut TestAppContext) -> Self {
        let data = cx.update(|cx| Data::new(surroundings, cx));
        let (window, frame) = cx
            .update(|cx| window::open(window::options(cx), data.clone(), || {}, cx))
            .await
            .expect("the window opens");
        let mut app = Self {
            frame,
            data,
            service,
            for_names: Vec::new(),
            cx: VisualTestContext::from_window(window, cx),
        };
        // As the window of a person at work is, without which nothing hears that the focus has moved.
        app.cx.update(|window, _| window.activate_window());
        app.draw();
        app.for_names = app
            .service
            .take(|request| matches!(request, Request::Projects | Request::FilterOptions));
        app
    }

    /// Presses `Tab` until what has this name has the focus.
    pub fn tab_to(&mut self, name: &str) {
        for _ in 0..60 {
            if self.focused().as_deref() == Some(name) {
                return;
            }
            self.press("tab");
        }
        panic!("the keyboard doesn't reach {name}");
    }

    pub fn press_with_main_modifier(&mut self, key: &str) {
        self.press(&format!("{MAIN_MODIFIER}-{key}"));
    }

    pub fn click(&mut self, name: &str) {
        let centre = self.cx.update(|window, _| window.find_by_label(name).bounds().center());
        self.click_at(centre);
    }

    /// For what shares its name with something else.
    pub fn click_on(&mut self, id: &'static str) {
        let centre = self.cx.update(|window, _| window.find(id).bounds().center());
        self.click_at(centre);
    }

    pub fn open_session(&mut self) {
        self.navigation().update(&mut self.cx, |navigation, cx| {
            navigation.open_session(a_session(), cx);
        });
        self.draw();
    }

    pub fn navigation(&self) -> Entity<Navigation> {
        self.frame.read_with(&self.cx, |frame, _| frame.navigation().clone())
    }

    pub fn shown_page(&mut self) -> String {
        self.cx
            .update(|window, _| window.find("page").label().expect("a page has a name").to_owned())
    }

    pub fn current_in_navigation(&mut self) -> Vec<String> {
        self.names_of(Role::Tab, |item| item.selected() == Some(true))
    }

    /// The innermost, because a page counts as focused with everything in it.
    pub fn focused(&mut self) -> Option<String> {
        self.cx.update(|window, _| {
            window
                .elements()
                .into_iter()
                .filter(|element| element.focused() == Some(true))
                .max_by_key(|element| element.path().len())
                .and_then(|element| element.label().map(str::to_owned))
        })
    }

    pub fn focused_path(&mut self, name: &str) -> Option<String> {
        self.cx.update(|window, _| {
            let buttons = window.find_all_by_role(Role::Button);
            let is_focused = |button: &&ElementSnapshot| button.label() == Some(name) && button.focused() == Some(true);
            buttons
                .iter()
                .find(is_focused)
                .map(|button| format!("{:?}", button.path()))
        })
    }

    pub fn pass(&mut self, time: Duration) {
        self.cx.run_until_parked();
        self.cx.executor().advance_clock(time);
        self.draw();
    }

    /// The name of the control that says what the service does, or `None` while there is none.
    pub fn status(&mut self) -> Option<String> {
        self.draw();
        let names = self.names_of(Role::Button, |_| true);
        names.into_iter().find(|name| name.starts_with("Status: "))
    }

    /// Whether anything in what a screen reader is told of says this. Activate accessibility first.
    pub fn is_read_out(&mut self, words: &str) -> bool {
        self.draw();
        self.cx
            .update(|window, _| window.debug_a11y_tree_json())
            .is_some_and(|tree| tree.contains(words))
    }

    pub fn has_button(&mut self, name: &str) -> bool {
        self.names_of(Role::Button, |button| button.label() == Some(name)).len() == 1
    }

    pub fn show_as_overview<V: Render>(&mut self, view: impl FnOnce(&mut Context<V>) -> V) {
        self.frame.update(&mut self.cx, |frame, cx| {
            let view = cx.new(view);
            frame.show_as_overview(view.into(), cx);
        });
        self.draw();
    }

    /// The texts that are drawn anew once the pointer has rested there, which are those of the hover text if it has one.
    pub fn hover(&mut self, at: Point<Pixels>) -> Vec<String> {
        for position in [Point::default(), at] {
            self.cx.update(|window, cx| window.pointer_move(position, None, cx));
            self.pass(Duration::from_secs(1));
        }
        let texts = self.cx.update(|window, _| gpui_kit::base::test_support::texts(window));
        texts.iter().map(|text| text.text().to_owned()).collect()
    }

    pub fn names_of(&mut self, role: Role, is_wanted: impl Fn(&ElementSnapshot) -> bool) -> Vec<String> {
        self.cx.update(|window, _| {
            window
                .find_all_by_role(role)
                .iter()
                .filter(|element| is_wanted(element))
                .map(|element| element.label().unwrap_or_default().to_owned())
                .collect()
        })
    }

    pub fn paints(&mut self, colour: Hsla) -> bool {
        self.cx.update(|window, _| {
            window
                .painted_quads()
                .iter()
                .any(|quad| quad.background == colour.into())
        })
    }
}

pub fn a_session() -> SessionKey {
    SessionKey {
        agent_type: "claude-code".to_owned(),
        id: "a-session".to_owned(),
    }
}
