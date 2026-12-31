mod steps;

use gpui_kit::{Action, App, Context, Entity, EventEmitter, KeyBinding, SharedString, WeakFocusHandle, actions};
use lustrum_model::{DescriptorChoice, Direction, Finding, ProjectKey, SessionColumn, SessionKey, Tool};

#[cfg(test)]
pub use steps::MOST_STEPS;
use steps::{OpenSession, Steps};
pub use steps::{Step, Way};

use crate::{
    data::{Chosen, SharedFilter, Slice},
    timeline::Selection,
    ui::Icon,
};

actions!(lustrum, [GoBack, StepBack, StepForward, GoToAnything, FocusFilter]);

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
    let [back, forward] = if cfg!(target_os = "macos") {
        ["cmd-[", "cmd-]"]
    } else {
        ["alt-left", "alt-right"]
    };
    // On macOS, a text field has these keys for itself, for lines that none of ours has.
    for context in [KEY_CONTEXT, "Frame > Input"] {
        cx.bind_keys([
            KeyBinding::new(back, StepBack, Some(context)),
            KeyBinding::new(forward, StepForward, Some(context)),
        ]);
    }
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

/// What the window shows: a page, or a session that was opened from it. Also the steps that led there, and back from
/// there.
///
/// A step can change what is shown, the filter and an order at once. The orders come first, because a page would ask for
/// the new filter in its old order otherwise.
pub struct Navigation {
    filter: Entity<SharedFilter>,
    page: Page,
    session: Option<OpenSession>,
    sessions: SessionsOrder,
    tools: ToolsView,
    steps: Steps,
    arrival: Arrival,
}

/// What the frame has yet to do after a change.
#[derive(Default)]
pub(crate) struct Arrival {
    pub opening: Option<Opening>,
    /// What gets the focus on the way back from a session.
    pub focus: Option<WeakFocusHandle>,
    /// Whether a session begins again as it was opened, even if it is open.
    pub is_step: bool,
}

/// What a session begins with when it is opened from somewhere that is about a part of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opening {
    /// A thread, or something in one.
    At(Selection),
    /// Leads to the same as a click on it in the session.
    Finding(Finding),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionsOrder {
    pub by: SessionColumn,
    pub direction: Direction,
}

impl SessionsOrder {
    pub const DEAREST_FIRST: Self = Self {
        by: SessionColumn::Cost,
        direction: Direction::Descending,
    };
}

impl EventEmitter<SessionsOrder> for Navigation {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolsView {
    pub order: ToolsOrder,
    /// `None` until the first tool in this order is known.
    pub chosen: Option<ChosenTool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolsOrder {
    pub by: ToolColumn,
    pub direction: Direction,
}

impl ToolsOrder {
    pub const MOST_CALLS_FIRST: Self = Self {
        by: ToolColumn::Calls,
        direction: Direction::Descending,
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChosenTool {
    pub tool: String,
    pub descriptor: DescriptorChoice,
}

impl EventEmitter<ToolsView> for Navigation {}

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

impl ToolsOpening {
    /// What it shows if the tools are in this order already.
    pub fn view(&self, present: ToolsOrder) -> ToolsView {
        let choice = |tool: &Tool, descriptor| {
            let tool = tool.name.clone();
            Some(ChosenTool { tool, descriptor })
        };
        let (order, chosen) = match self {
            Self::Tool(tool) => (present, choice(tool, DescriptorChoice::Any)),
            Self::Descriptor { tool, descriptor } => {
                let descriptor = descriptor.clone();
                let descriptor = descriptor.map_or(DescriptorChoice::Without, DescriptorChoice::Only);
                (present, choice(tool, descriptor))
            }
            Self::SortedBy { column, direction } => {
                let (by, direction) = (*column, *direction);
                (ToolsOrder { by, direction }, None)
            }
        };
        ToolsView { order, chosen }
    }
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
            sessions: SessionsOrder::DEAREST_FIRST,
            tools: ToolsView {
                order: ToolsOrder::MOST_CALLS_FIRST,
                chosen: None,
            },
            steps: Steps::default(),
            arrival: Arrival::default(),
        }
    }

    /// The page shown, or the one that the way back from a session leads to.
    pub fn page(&self) -> Page {
        self.page
    }

    pub fn session(&self) -> Option<&SessionKey> {
        self.session.as_ref().map(|session| &session.key)
    }

    /// Where a step in this direction leads, if anywhere.
    pub fn next_step(&self, way: Way) -> Option<&Step> {
        self.steps.nearest(way)
    }

    #[cfg(test)]
    pub fn count_steps(&self, way: Way) -> usize {
        self.steps.count(way)
    }

    pub fn open_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.go(self.step_to(page, cx), cx);
    }

    pub fn open_sessions_by(&mut self, by: SessionColumn, direction: Direction, cx: &mut Context<Self>) {
        self.open_sessions(Some(SessionsOrder { by, direction }), None, cx);
    }

    /// The sessions in a slice, in an order if one is given. Does nothing if nothing would be left.
    pub fn open_sessions_of(&mut self, slice: &Slice, order: Option<SessionsOrder>, cx: &mut Context<Self>) {
        if let Some(narrowed) = self.narrowed(slice, cx) {
            self.open_sessions(order, Some(narrowed), cx);
        }
    }

    fn open_sessions(&mut self, order: Option<SessionsOrder>, narrowed: Option<Chosen>, cx: &mut Context<Self>) {
        let mut to = self.step_to(Page::Sessions, cx);
        to.sessions = order.or(to.sessions);
        to.filter = narrowed.or(to.filter);
        self.go(to, cx);
        self.arrival.focus = None;
    }

    pub fn open_tools(&mut self, opening: ToolsOpening, cx: &mut Context<Self>) {
        self.open_tools_with(opening, None, cx);
    }

    /// The tools in a slice. Does nothing if nothing would be left.
    pub fn open_tools_of(&mut self, slice: &Slice, opening: ToolsOpening, cx: &mut Context<Self>) {
        if let Some(narrowed) = self.narrowed(slice, cx) {
            self.open_tools_with(opening, Some(narrowed), cx);
        }
    }

    fn open_tools_with(&mut self, opening: ToolsOpening, narrowed: Option<Chosen>, cx: &mut Context<Self>) {
        let view = opening.view(self.tools.order);
        let mut to = self.step_to(Page::Tools, cx);
        to.tools = Some(view.clone());
        to.filter = narrowed.or(to.filter);
        self.leave_for(&to, cx);
        // The page hears of the opening in place of the view, because an opening also moves the focus.
        self.tools = view;
        cx.emit(opening);
        self.show(to, cx);
        self.arrival.focus = None;
    }

    /// The same page with only what is in the slice. Does nothing if nothing would be left.
    pub fn narrow(&mut self, slice: &Slice, cx: &mut Context<Self>) {
        if let Some(narrowed) = self.narrowed(slice, cx) {
            let filter = Some(narrowed);
            let to = Step {
                filter,
                ..self.step_to(self.page, cx)
            };
            self.go(to, cx);
        }
    }

    fn narrowed(&self, slice: &Slice, cx: &App) -> Option<Chosen> {
        self.filter.read(cx).narrowed(slice)
    }

    /// The same page with only this project, or the page that the session was opened from.
    pub fn open_project(&mut self, project: ProjectKey, cx: &mut Context<Self>) {
        let mut chosen = self.filter.read(cx).chosen().clone();
        chosen.projects = vec![Some(project)];
        // They belong to a project.
        chosen.branches.clear();
        chosen.worktrees.clear();
        let to = Step {
            filter: Some(chosen),
            ..self.step_to(self.page, cx)
        };
        self.go(to, cx);
    }

    pub fn open_session(&mut self, session: SessionKey, cx: &mut Context<Self>) {
        if self.session() != Some(&session) {
            self.open_session_with(session, None, cx);
        }
    }

    /// Shows a part of the session as if it had been chosen there. The session can also be open already.
    pub fn open_session_at(&mut self, session: SessionKey, opening: Opening, cx: &mut Context<Self>) {
        self.open_session_with(session, Some(opening), cx);
    }

    fn open_session_with(&mut self, key: SessionKey, opening: Option<Opening>, cx: &mut Context<Self>) {
        let before = self.session.as_ref();
        let session = OpenSession {
            opening,
            title: before
                .filter(|before| before.key == key)
                .and_then(|before| before.title.clone()),
            opened_from: before.and_then(|before| before.opened_from.clone()),
            key,
        };
        let to = Step {
            session: Some(session),
            ..self.step_to(self.page, cx)
        };
        self.go(to, cx);
    }

    /// From a session to the page that it was opened from.
    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.session.is_none() {
            return;
        }
        let before = self.steps.nearest(Way::Back);
        if before.is_some_and(|step| step.session.is_none() && step.page == self.page) {
            self.step(Way::Back, cx);
        } else {
            self.open_page(self.page, cx);
        }
    }

    pub fn step(&mut self, way: Way, cx: &mut Context<Self>) {
        let present = self.present(cx);
        if let Some(to) = self.steps.take(way, || present) {
            self.show(to, cx);
            self.arrival.is_step = true;
        }
    }

    /// The page as it would be opened now.
    fn step_to(&self, page: Page, cx: &App) -> Step {
        let filter = self.filter.read(cx);
        Step {
            page,
            session: None,
            sessions: (page == Page::Sessions).then_some(self.sessions),
            tools: (page == Page::Tools).then(|| self.tools.clone()),
            filter: filter.filter().map(|_| filter.chosen().clone()),
        }
    }

    fn present(&self, cx: &App) -> Step {
        Step {
            session: self.session.clone(),
            ..self.step_to(self.page, cx)
        }
    }

    fn go(&mut self, to: Step, cx: &mut Context<Self>) {
        self.leave_for(&to, cx);
        self.show(to, cx);
    }

    fn leave_for(&mut self, to: &Step, cx: &App) {
        let present = self.present(cx);
        if !present.shows_the_same_as(to) {
            self.steps.leave(present);
        }
    }

    fn show(&mut self, to: Step, cx: &mut Context<Self>) {
        let Step {
            page,
            session,
            sessions,
            tools,
            filter,
        } = to;
        let left = self.session.take().filter(|_| session.is_none() && page == self.page);
        self.arrival = Arrival {
            opening: session.as_ref().and_then(|session| session.opening.clone()),
            focus: left.and_then(|left| left.opened_from),
            is_step: false,
        };
        self.page = page;
        self.session = session;
        if let Some(order) = sessions.filter(|order| *order != self.sessions) {
            self.sessions = order;
            cx.emit(order);
        }
        if let Some(view) = tools.filter(|view| *view != self.tools) {
            self.tools = view.clone();
            cx.emit(view);
        }
        if let Some(filter) = filter {
            self.filter
                .update(cx, |shared, cx| shared.change(|chosen| *chosen = filter, cx));
        }
        cx.notify();
    }

    pub(crate) fn take_arrival(&mut self) -> Arrival {
        std::mem::take(&mut self.arrival)
    }

    /// Where the way back from the session leads to, unless that is known already.
    pub(crate) fn set_opened_from(&mut self, focus: Option<WeakFocusHandle>) {
        if let Some(session) = &mut self.session {
            session.opened_from = session.opened_from.take().or(focus);
        }
    }

    /// For a step that leads to the session.
    pub(crate) fn set_title(&mut self, of: &SessionKey, title: SharedString) {
        if let Some(session) = self.session.as_mut().filter(|session| session.key == *of) {
            session.title = Some(title);
        }
    }

    /// Somebody has clicked on the head of a column, which is a part of the present step.
    pub(crate) fn set_sessions_order(&mut self, order: SessionsOrder) {
        self.sessions = order;
    }

    /// What the page of tools shows by now, which is a part of the present step.
    pub(crate) fn set_tools_view(&mut self, view: ToolsView) {
        self.tools = view;
    }
}
