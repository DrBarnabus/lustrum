use gpui_kit::{App, Context, Entity, Subscription};

use crate::navigation::{Navigation, Page};

/// Where something is shown, which decides whether it asks for anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Page(Page),
    /// The page of a session, whichever it is.
    Session,
    /// Beside every page.
    Everywhere,
}

pub struct Shown {
    navigation: Entity<Navigation>,
    is_window_visible: bool,
    _navigation: Subscription,
}

impl Shown {
    pub(super) fn new(navigation: Entity<Navigation>, cx: &mut Context<Self>) -> Self {
        Self {
            _navigation: cx.observe(&navigation, |_, _, cx| cx.notify()),
            navigation,
            is_window_visible: true,
        }
    }

    /// A minimised window can't be seen, nor one on another virtual desktop. macOS also says so of one that is fully
    /// covered. Wayland only says any of it if its compositor does, and X11 only if the window manager unmaps the window.
    pub fn set_window_visible(&mut self, is_visible: bool, cx: &mut Context<Self>) {
        if self.is_window_visible != is_visible {
            self.is_window_visible = is_visible;
            cx.notify();
        }
    }

    pub fn is_window_visible(&self) -> bool {
        self.is_window_visible
    }

    pub fn shows(&self, place: Place, cx: &App) -> bool {
        let navigation = self.navigation.read(cx);
        self.is_window_visible
            && match place {
                Place::Page(page) => navigation.session().is_none() && navigation.page() == page,
                Place::Session => navigation.session().is_some(),
                Place::Everywhere => true,
            }
    }
}
