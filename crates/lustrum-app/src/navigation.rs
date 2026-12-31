use gpui_kit::{Action, App, Context, Entity, EventEmitter, KeyBinding, SharedString, actions};
use lustrum_model::{Direction, Finding, SessionColumn, SessionKey, Tool};

use crate::{
    data::{Chosen, SharedFilter, Slice},
    timeline::Selection,
    ui::Icon,
};

actions!(lustrum, [GoBack, GoToAnything, FocusFilter]);

#[derive(Debug, Clone, PartialEq, Eq, Action)]
#[action(namespace = lustrum, no_json)]
pub struct GoToPage(pub Page);

/// `Cmd` on macOS, `Ctrl` everywhere else.
macro_rules! main_modifier {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $key)
        } else {
            concat!("ctrl-", $key)
        }
    };
}
pub(crate) use main_modifier;

/// Of the whole frame, so that whatever is open inside it is closed by a key before that key does anything else.
pub(crate) const KEY_CONTEXT: &str = "Frame";

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(main_modifier!("1"), GoToPage(Page::Overview), None),
        KeyBinding::new(main_modifier!("2"), GoToPage(Page::Live), None),
        KeyBinding::new(main_modifier!("3"), GoToPage(Page::Sessions), None),
        KeyBinding::new(main_modifier!("4"), GoToPage(Page::Tools), None),
        KeyBinding::new(main_modifier!("5"), GoToPage(Page::Efficiency), None),
        KeyBinding::new(main_modifier!("k"), GoToAnything, None),
        KeyBinding::new(main_modifier!("f"), FocusFilter, None),
        KeyBinding::new("escape", GoBack, Some(KEY_CONTEXT)),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Overview,
    Live,
    Sessions,
    Tools,
    Efficiency,
}

impl Page {
    pub const ALL: [Self; 5] = [
        Self::Overview,
        Self::Live,
        Self::Sessions,
        Self::Tools,
        Self::Efficiency,
    ];

    pub fn name(self) -> SharedString {
        match self {
            Self::Overview => "Overview".into(),
            Self::Live => "Live".into(),
            Self::Sessions => "Sessions".into(),
            Self::Tools => "Tools".into(),
            Self::Efficiency => "Efficiency".into(),
        }
    }

    /// Its lines are thicker for the current page.
    pub(crate) fn icon(self, is_current: bool) -> Icon {
        match (self, is_current) {
            (Self::Overview, false) => Icon::Overview,
            (Self::Overview, true) => Icon::OverviewStrong,
            (Self::Live, false) => Icon::Live,
            (Self::Live, true) => Icon::LiveStrong,
            (Self::Sessions, false) => Icon::Sessions,
            (Self::Sessions, true) => Icon::SessionsStrong,
            (Self::Tools, false) => Icon::Tools,
            (Self::Tools, true) => Icon::ToolsStrong,
            (Self::Efficiency, false) => Icon::Efficiency,
            (Self::Efficiency, true) => Icon::EfficiencyStrong,
        }
    }
}

/// What the window shows: a page, or a session that was opened from it.
pub struct Navigation {
    filter: Entity<SharedFilter>,
    page: Page,
    session: Option<SessionKey>,
    /// Until the page of the session takes it.
    opening: Option<Opening>,
    /// Until the frame takes it. Whether the page was opened with something else than it showed before.
    begins_anew: bool,
}

/// What a session begins with when it is opened from somewhere that is about a part of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opening {
    /// A thread, or something in one.
    At(Selection),
    /// Leads to the same as a click on it in the session.
    Finding(Finding),
}

/// The list of sessions was opened in this order, whichever it had before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionsOrdered {
    pub by: SessionColumn,
    pub direction: Direction,
}

impl EventEmitter<SessionsOrdered> for Navigation {}

/// What the page of tools was opened with, whatever it showed before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolsOpening {
    Tool(Tool),
    Descriptor {
        tool: Tool,
        /// `None` for the calls without one.
        descriptor: Option<String>,
    },
    /// With the first tool in this order.
    SortedBy {
        column: ToolColumn,
        direction: Direction,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolColumn {
    Name,
    Calls,
    FailureRate,
    P50,
    P95,
    TotalTime,
    ResultSize,
}

impl EventEmitter<ToolsOpening> for Navigation {}

impl Navigation {
    pub fn new(filter: Entity<SharedFilter>) -> Self {
        Self {
            filter,
            page: Page::Overview,
            session: None,
            opening: None,
            begins_anew: false,
        }
    }

    /// The page shown, or the one that the way back from a session leads to.
    pub fn page(&self) -> Page {
        self.page
    }

    pub fn session(&self) -> Option<&SessionKey> {
        self.session.as_ref()
    }

    pub fn open_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        self.session = None;
        self.opening = None;
        self.begins_anew = false;
        cx.notify();
    }

    pub fn open_sessions_by(&mut self, by: SessionColumn, direction: Direction, cx: &mut Context<Self>) {
        cx.emit(SessionsOrdered { by, direction });
        self.open_page(Page::Sessions, cx);
        self.begins_anew = true;
    }

    /// The sessions in a slice, in an order if one is given. Does nothing if nothing would be left.
    pub fn open_sessions_of(&mut self, slice: &Slice, order: Option<SessionsOrdered>, cx: &mut Context<Self>) {
        let Some(narrowed) = self.narrowed(slice, cx) else {
            return;
        };
        match order {
            Some(SessionsOrdered { by, direction }) => self.open_sessions_by(by, direction, cx),
            None => self.open_page(Page::Sessions, cx),
        }
        self.choose(narrowed, cx);
    }

    /// The tools in a slice. Does nothing if nothing would be left.
    pub fn open_tools_of(&mut self, slice: &Slice, opening: ToolsOpening, cx: &mut Context<Self>) {
        if let Some(narrowed) = self.narrowed(slice, cx) {
            self.open_tools(opening, cx);
            self.choose(narrowed, cx);
        }
    }

    fn narrowed(&self, slice: &Slice, cx: &App) -> Option<Chosen> {
        self.filter.read(cx).narrowed(slice)
    }

    /// Comes after an order that is chosen with it. A page would ask for the new filter in the old order otherwise.
    fn choose(&self, narrowed: Chosen, cx: &mut Context<Self>) {
        self.filter
            .update(cx, |filter, cx| filter.change(|chosen| *chosen = narrowed, cx));
    }

    /// The same page with only what is in the slice. Does nothing if nothing would be left.
    pub fn narrow(&mut self, slice: &Slice, cx: &mut Context<Self>) {
        if let Some(narrowed) = self.narrowed(slice, cx) {
            self.choose(narrowed, cx);
        }
    }

    pub fn open_session(&mut self, session: SessionKey, cx: &mut Context<Self>) {
        self.session = Some(session);
        self.opening = None;
        cx.notify();
    }

    /// Shows a part of the session as if it had been chosen there. The session can also be open already.
    pub fn open_session_at(&mut self, session: SessionKey, opening: Opening, cx: &mut Context<Self>) {
        self.open_session(session, cx);
        self.opening = Some(opening);
    }

    pub(crate) fn take_opening(&mut self) -> Option<Opening> {
        self.opening.take()
    }

    pub(crate) fn take_begins_anew(&mut self) -> bool {
        std::mem::take(&mut self.begins_anew)
    }

    pub fn open_tools(&mut self, opening: ToolsOpening, cx: &mut Context<Self>) {
        cx.emit(opening);
        self.open_page(Page::Tools, cx);
        self.begins_anew = true;
    }

    /// From a session to the page that it was opened from.
    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        self.opening = None;
        if self.session.take().is_some() {
            cx.notify();
        }
    }
}
