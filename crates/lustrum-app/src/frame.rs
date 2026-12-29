//! What surrounds every page: the title bar, the navigation, and the keys that work everywhere.

#[cfg(test)]
mod tests;

use std::sync::Arc;

use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render,
    Role, StatefulInteractiveElement, Styled, Subscription, TestSupportExt, WeakFocusHandle, Window, div, px,
};
use jiff::tz::TimeZone;
use lustrum_model::{SessionDetail, SessionKey, Timestamp};

use crate::{
    data::Data,
    navigation::{GoBack, GoToOverview, GoToSessions, KEY_CONTEXT, Navigation, Page},
    pages::{OverviewPage, SessionPage, SessionsPage, with_scroll_keys},
    status_item::StatusItem,
    timeline::with_keys_of,
    ui::{self, ActiveColours, NavigationItem, NavigationList, TextStyles, TitleBar, size, top_bar},
};

pub struct Frame {
    data: Data,
    overview: AnyView,
    sessions: AnyView,
    pub(crate) session: Option<Entity<SessionPage>>,
    status: Entity<StatusItem>,
    /// Has the focus while nothing in the page does, so that the keys keep working.
    page_focus: FocusHandle,
    navigation_focus: FocusHandle,
    /// What had the focus when the session was opened.
    opened_from: Option<WeakFocusHandle>,
    _subscriptions: [Subscription; 4],
}

impl Frame {
    pub(crate) fn new(data: Data, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let page_focus = cx.focus_handle();
        page_focus.focus(window, cx);
        let is_visible = window.is_visible();
        data.shown
            .update(cx, |shown, cx| shown.set_window_visible(is_visible, cx));
        let status = cx.new(|cx| StatusItem::new(data.clone(), cx));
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
            cx.on_focus_lost(window, |frame, window, cx| frame.page_focus.focus(window, cx)),
        ];
        let sessions = cx.new(|cx| SessionsPage::new(data.clone(), cx)).into();
        Self {
            data,
            overview: cx.new(|_| OverviewPage).into(),
            sessions,
            session: None,
            status,
            page_focus,
            navigation_focus: cx.focus_handle(),
            opened_from: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn navigation(&self) -> &Entity<Navigation> {
        &self.data.navigation
    }

    #[cfg(test)]
    pub(crate) fn show_as_overview(&mut self, view: AnyView, cx: &mut Context<Self>) {
        self.overview = view;
        cx.notify();
    }

    /// Gives the page of the session that is open what it shows. Does nothing if another session is open, or none.
    pub fn show_session(
        &mut self,
        detail: Arc<SessionDetail>,
        now: Option<Timestamp>,
        zone: TimeZone,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = &self.session else { return };
        if *page.read(cx).session() == detail.summary.session {
            page.update(cx, |page, cx| page.show(detail, now, zone, cx));
            cx.notify();
        }
    }

    fn follow_navigation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.data.navigation.read(cx).session().cloned();
        match session {
            Some(session) if self.shows(&session, cx) => {}
            Some(session) => {
                if self.session.is_none() {
                    self.opened_from = window.focused(cx).map(|focus| focus.downgrade());
                }
                let navigation = self.data.navigation.clone();
                self.session = Some(cx.new(|cx| SessionPage::new(session, navigation, cx)));
                self.page_focus.focus(window, cx);
            }
            None if self.session.take().is_some() => {
                let opened_from = self.opened_from.take().and_then(|focus| focus.upgrade());
                if !self.navigation_focus.contains_focused(window, cx) {
                    opened_from.as_ref().unwrap_or(&self.page_focus).focus(window, cx);
                }
            }
            None => {}
        }
        cx.notify();
    }

    fn shows(&self, session: &SessionKey, cx: &App) -> bool {
        self.session
            .as_ref()
            .is_some_and(|page| page.read(cx).session() == session)
    }

    fn open_page_by_key(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page_focus.focus(window, cx);
        self.open_page(page, cx);
    }

    fn open_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.data
            .navigation
            .update(cx, |navigation, cx| navigation.open_page(page, cx));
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
            action: page.action(),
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
            return area.aria_label(page.name()).child(top_bar(cx)).child(match page {
                Page::Overview => content.child(self.overview.clone()),
                Page::Sessions => content.child(self.sessions.clone()),
            });
        };
        let area = with_scroll_keys(session, area.aria_label("Session").child(session.clone()));
        match session.read(cx).timeline() {
            Some(timeline) => with_keys_of(timeline, area),
            None => area,
        }
    }
}

impl Render for Frame {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .key_context(KEY_CONTEXT)
            .body()
            .on_action(
                cx.listener(|frame, _: &GoToOverview, window, cx| frame.open_page_by_key(Page::Overview, window, cx)),
            )
            .on_action(
                cx.listener(|frame, _: &GoToSessions, window, cx| frame.open_page_by_key(Page::Sessions, window, cx)),
            )
            .on_action(cx.listener(|frame, _: &GoBack, _, cx| frame.data.navigation.update(cx, Navigation::go_back)))
            .child(TitleBar::new("Lustrum"))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.navigation_column(cx))
                    .child(self.page(cx)),
            )
    }
}
