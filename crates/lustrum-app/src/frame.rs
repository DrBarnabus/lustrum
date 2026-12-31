//! What surrounds every page: the title bar, the navigation, and the keys that work everywhere.

#[cfg(test)]
mod tests;
mod way;

use gpui_kit::{
    AnyView, App, AppContext, Context, DispatchPhase, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, NavigationDirection, ParentElement, Render, Role, ScrollHandle,
    StatefulInteractiveElement, Styled, Subscription, TestSupportExt, WeakFocusHandle, Window, canvas, div, px,
};
use lustrum_model::SessionKey;

use crate::{
    data::Data,
    filter_bar::FilterBar,
    go_to::{Chosen, GoTo, Target},
    navigation::{
        FocusFilter, GoBack, GoToAnything, GoToPage, KEY_CONTEXT, Navigation, Page, StepBack, StepForward,
        ToolsOpening, Way,
    },
    pages::{EfficiencyPage, LivePage, OverviewPage, SessionPage, SessionsPage, ToolsPage},
    status_item::StatusItem,
    timeline::{Timeline, with_keys_of},
    ui::{
        self, ActiveColours, Button, Icon, NavigationItem, NavigationList, TextStyles, TitleBar, size, with_scroll_keys,
    },
};

pub struct Frame {
    data: Data,
    overview: Scrolled,
    live: Scrolled,
    sessions: AnyView,
    tools: Scrolled,
    tools_page: Entity<ToolsPage>,
    efficiency: Scrolled,
    pub(crate) session: Option<Entity<SessionPage>>,
    status: Entity<StatusItem>,
    filter_bar: Entity<FilterBar>,
    go_to: Option<GoingTo>,
    /// Has the focus while nothing in the page does, so that the keys keep working.
    page_focus: FocusHandle,
    navigation_focus: FocusHandle,
    _subscriptions: [Subscription; 5],
}

/// A page that `Page Up` and `Page Down` scroll from everywhere in the window.
struct Scrolled {
    view: AnyView,
    scroll: ScrollHandle,
}

impl Scrolled {
    fn new<V: Render>(data: &Data, cx: &mut App, page: impl FnOnce(Data, ScrollHandle, &mut Context<V>) -> V) -> Self {
        let scroll = ScrollHandle::new();
        let view = cx.new(|cx| page(data.clone(), scroll.clone(), cx)).into();
        Self { view, scroll }
    }
}

struct GoingTo {
    view: Entity<GoTo>,
    came_from: Option<WeakFocusHandle>,
    _subscription: Subscription,
}

impl Frame {
    pub(crate) fn new(data: Data, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let page_focus = cx.focus_handle();
        page_focus.focus(window, cx);
        let is_visible = window.is_visible();
        data.shown
            .update(cx, |shown, cx| shown.set_window_visible(is_visible, cx));
        let status = cx.new(|cx| StatusItem::new(data.clone(), cx));
        let filter_bar = cx.new(|cx| FilterBar::new(data.clone(), window, cx));
        let subscriptions = [
            ui::follow_system(window, cx),
            cx.observe_in(&data.navigation, window, |frame, _, window, cx| {
                frame.follow_navigation(window, cx)
            }),
            cx.observe_window_visibility(window, |frame, visibility, _, cx| {
                frame
                    .data
                    .shown
                    .update(cx, |shown, cx| shown.set_window_visible(visibility.is_visible(), cx));
            }),
            cx.subscribe_in(
                &data.navigation,
                window,
                |frame, _, opening: &ToolsOpening, window, cx| {
                    frame.page_focus.focus(window, cx);
                    frame
                        .tools_page
                        .update(cx, |page, cx| page.begin_with(opening, &frame.page_focus, cx));
                },
            ),
            cx.on_focus_lost(window, |frame, window, cx| frame.page_focus.focus(window, cx)),
        ];
        let scroll_of_tools = ScrollHandle::new();
        let tools_page = cx.new(|cx| ToolsPage::new(data.clone(), scroll_of_tools.clone(), cx));
        Self {
            overview: Scrolled::new(&data, cx, OverviewPage::new),
            live: Scrolled::new(&data, cx, LivePage::new),
            sessions: cx.new(|cx| SessionsPage::new(data.clone(), cx)).into(),
            tools: Scrolled {
                view: tools_page.clone().into(),
                scroll: scroll_of_tools,
            },
            tools_page,
            efficiency: Scrolled::new(&data, cx, EfficiencyPage::new),
            data,
            session: None,
            status,
            filter_bar,
            go_to: None,
            page_focus,
            navigation_focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    pub fn navigation(&self) -> &Entity<Navigation> {
        &self.data.navigation
    }

    #[cfg(test)]
    pub(crate) fn show_as_overview(&mut self, view: AnyView, cx: &mut Context<Self>) {
        self.overview.view = view;
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn scroll_overview_by(&mut self, scroll: ScrollHandle, cx: &mut Context<Self>) {
        self.overview.scroll = scroll;
        cx.notify();
    }

    fn follow_navigation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (session, arrival) = self.data.navigation.update(cx, |navigation, _| {
            (navigation.session().cloned(), navigation.take_arrival())
        });
        match session {
            Some(session) if self.shows(&session, cx) && !arrival.is_step => {}
            Some(session) => {
                if self.session.is_none() {
                    let focus = window.focused(cx).map(|focus| focus.downgrade());
                    self.data
                        .navigation
                        .update(cx, |navigation, _| navigation.set_opened_from(focus));
                }
                let data = self.data.clone();
                self.session = Some(cx.new(|cx| SessionPage::new(session, data, cx)));
                self.page_focus.focus(window, cx);
            }
            None if self.session.take().is_some() => {
                let focus = arrival.focus.and_then(|focus| focus.upgrade());
                if !self.navigation_focus.contains_focused(window, cx) {
                    focus.as_ref().unwrap_or(&self.page_focus).focus(window, cx);
                }
            }
            None => {}
        }
        if let (Some(page), Some(opening)) = (&self.session, arrival.opening) {
            page.update(cx, |page, cx| page.begin_with(opening, cx));
        }
        cx.notify();
    }

    fn shows(&self, session: &SessionKey, cx: &App) -> bool {
        self.session
            .as_ref()
            .is_some_and(|page| page.read(cx).session() == session)
    }

    fn toggle_go_to(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.go_to.is_some() {
            self.close_go_to(window, cx);
            return;
        }
        self.filter_bar
            .update(cx, |bar, cx| bar.close(ui::Dismissal::Escape, window, cx));
        self.status.update(cx, |status, cx| status.close_pop_up(window, cx));
        let came_from = window.focused(cx).map(|focus| focus.downgrade());
        let data = self.data.clone();
        let projects = self.filter_bar.read(cx).projects().clone();
        let view = cx.new(|cx| GoTo::new(data, projects, window, cx));
        let subscription = cx.subscribe_in(&view, window, |frame, _, Chosen(target), window, cx| {
            frame.close_go_to(window, cx);
            if let Some(target) = target {
                frame.go_to(target, window, cx);
            }
        });
        view.focus_handle(cx).focus(window, cx);
        self.go_to = Some(GoingTo {
            view,
            came_from,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn close_go_to(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(going_to) = self.go_to.take() else {
            return;
        };
        let came_from = going_to.came_from.and_then(|focus| focus.upgrade());
        came_from.as_ref().unwrap_or(&self.page_focus).focus(window, cx);
        cx.notify();
    }

    fn go_to(&mut self, target: &Target, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            Target::Page(page) => self.open_page_by_key(*page, window, cx),
            Target::Session(session) => {
                let session = session.clone();
                self.data
                    .navigation
                    .update(cx, |navigation, cx| navigation.open_session(session, cx));
            }
            Target::Project(project) => {
                let project = project.clone();
                self.data
                    .navigation
                    .update(cx, |navigation, cx| navigation.open_project(project, cx));
            }
        }
    }

    /// Closes the search, or else lets go of what the timeline or the page of tools has selected, or else goes back.
    ///
    /// A press on the button of the search that leads to no click leaves it open with the focus outside, and the timeline's
    /// own key for letting go doesn't reach beside the page.
    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.go_to.is_some() {
            self.close_go_to(window, cx);
            return;
        }
        let timeline = self.session.as_ref().and_then(|session| session.read(cx).timeline());
        match timeline
            .filter(|timeline| timeline.read(cx).selection().is_some())
            .cloned()
        {
            Some(timeline) => timeline.update(cx, Timeline::let_go),
            None if self.shows_tools(cx) && self.tools_page.update(cx, ToolsPage::let_go) => {}
            None => self.data.navigation.update(cx, Navigation::go_back),
        }
    }

    /// Whatever is open is closed first, so that nothing of it lies over another page.
    fn step(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) {
        if self.data.navigation.read(cx).next_step(way).is_none() {
            return;
        }
        self.go_to = None;
        self.filter_bar
            .update(cx, |bar, cx| bar.close(ui::Dismissal::ClickOutside, window, cx));
        self.status.update(cx, |status, cx| status.close_pop_up(window, cx));
        self.page_focus.focus(window, cx);
        self.data
            .navigation
            .update(cx, |navigation, cx| navigation.step(way, cx));
    }

    fn shows_tools(&self, cx: &App) -> bool {
        self.session.is_none() && self.data.navigation.read(cx).page() == Page::Tools
    }

    fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.is_none() && self.go_to.is_none() {
            self.filter_bar.update(cx, |bar, cx| bar.focus(window, cx));
        }
    }

    fn open_page_by_key(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to = None;
        self.page_focus.focus(window, cx);
        self.open_page(page, cx);
    }

    fn open_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.data
            .navigation
            .update(cx, |navigation, cx| navigation.open_page(page, cx));
    }

    fn go_to_button(&self, cx: &mut Context<Self>) -> Button {
        Button::with_icon_only(
            "go-to-anything",
            Icon::Search,
            "Go to anything",
            cx.listener(|frame, _, window, cx| frame.toggle_go_to(window, cx)),
        )
        .in_title_bar()
        .shortcut_of(GoToAnything)
    }

    fn step_button(&self, way: Way, cx: &mut Context<Self>) -> Button {
        let on_click = cx.listener(move |frame, _, window, cx| frame.step(way, window, cx));
        way::button(way, &self.data, on_click, cx)
    }

    /// Hears of the side buttons of a mouse before anything else does, wherever the pointer is.
    fn side_buttons(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let frame = cx.entity();
        let listen = move |_, (), window: &mut Window, _: &mut App| {
            window.on_mouse_event(move |press: &MouseDownEvent, phase, window, cx| {
                let MouseButton::Navigate(direction) = press.button else {
                    return;
                };
                if phase != DispatchPhase::Capture {
                    return;
                }
                cx.stop_propagation();
                let way = match direction {
                    NavigationDirection::Back => Way::Back,
                    NavigationDirection::Forward => Way::Forward,
                };
                frame.update(cx, |frame, cx| frame.step(way, window, cx));
            });
        };
        canvas(|_, _, _| (), listen).absolute().size_0()
    }

    fn navigation_column(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colours = cx.colours();
        let current = self.data.navigation.read(cx).page();
        let items = Page::ALL.map(|page| NavigationItem {
            id: page.name().into(),
            label: page.name(),
            icon: page.icon(page == current),
            is_current: page == current,
            hover_text: format!("Go to {}", page.name()).into(),
            action: Box::new(GoToPage(page)),
            on_click: Box::new(cx.listener(move |frame, _, _, cx| frame.open_page(page, cx))),
        });
        div()
            .id("navigation")
            .role(Role::Navigation)
            .track_focus(&self.navigation_focus)
            .flex()
            .flex_none()
            .flex_col()
            .w(size::NAVIGATION_WIDTH)
            .p(px(8.))
            .bg(colours.frame)
            .border_r_1()
            .border_color(colours.hairline)
            .child(NavigationList::new("Pages", items))
            .child(div().flex_1())
            .child(self.status.clone())
    }

    fn page(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let page = self.data.navigation.read(cx).page();
        let area = div()
            .id("page")
            .test_support()
            .track_focus(&self.page_focus)
            .role(Role::Main)
            .flex()
            .flex_1()
            .flex_col()
            .min_w_0();
        let Some(session) = &self.session else {
            let content = div().flex_1().min_h_0();
            let area = area.aria_label(page.name()).child(self.filter_bar.clone());
            return area.child(match page {
                Page::Overview => content.child(self.overview.view.clone()),
                Page::Live => content.child(self.live.view.clone()),
                Page::Sessions => content.child(self.sessions.clone()),
                Page::Tools => content.child(self.tools.view.clone()),
                Page::Efficiency => content.child(self.efficiency.view.clone()),
            });
        };
        let area = area.aria_label("Session").child(session.clone());
        match session.read(cx).timeline() {
            Some(timeline) => with_keys_of(timeline, area),
            None => area,
        }
    }
}

impl Render for Frame {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = div()
            .flex()
            .flex_col()
            .size_full()
            .key_context(KEY_CONTEXT)
            .body()
            .on_action(cx.listener(|frame, GoToPage(page), window, cx| frame.open_page_by_key(*page, window, cx)))
            .on_action(cx.listener(|frame, _: &GoToAnything, window, cx| frame.toggle_go_to(window, cx)))
            .on_action(cx.listener(|frame, _: &FocusFilter, window, cx| frame.focus_filter(window, cx)))
            .on_action(cx.listener(|frame, _: &GoBack, window, cx| frame.go_back(window, cx)))
            .on_action(cx.listener(|frame, _: &StepBack, window, cx| frame.step(Way::Back, window, cx)))
            .on_action(cx.listener(|frame, _: &StepForward, window, cx| frame.step(Way::Forward, window, cx)))
            // First, because what is drawn first also hears first.
            .child(Self::side_buttons(cx))
            .child(TitleBar::new("Lustrum").controls([
                self.step_button(Way::Back, cx),
                self.step_button(Way::Forward, cx),
                self.go_to_button(cx),
            ]))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    // The search covers what is below the title bar, by which the window can still be handled.
                    .relative()
                    .child(self.navigation_column(cx))
                    .child(self.page(cx))
                    .children(self.go_to.as_ref().map(|going_to| going_to.view.clone())),
            );
        // Out here, so that they also work from the navigation.
        match (&self.session, self.data.navigation.read(cx).page()) {
            (Some(session), _) => with_scroll_keys(session.read(cx).scroll(), frame),
            (None, Page::Overview) => with_scroll_keys(&self.overview.scroll, frame),
            (None, Page::Live) => with_scroll_keys(&self.live.scroll, frame),
            (None, Page::Sessions) => frame,
            (None, Page::Tools) => with_scroll_keys(&self.tools.scroll, frame),
            (None, Page::Efficiency) => with_scroll_keys(&self.efficiency.scroll, frame),
        }
    }
}
