use gpui_kit::{IntoElement, Pixels, Styled, component, px};

/// The app's own icons, in the colour of the text around them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Attention,
    Back,
    Background,
    Busy,
    Calendar,
    Check,
    ChevronDown,
    Down,
    Efficiency,
    EfficiencyStrong,
    Expanded,
    Failed,
    Folder,
    Forward,
    Idle,
    Import,
    Less,
    Live,
    LiveStrong,
    Minus,
    More,
    NotKnown,
    Overview,
    OverviewStrong,
    Plus,
    Remove,
    Search,
    Sessions,
    SessionsStrong,
    StepBack,
    StepForward,
    Tools,
    ToolsStrong,
    Unreachable,
    Update,
    Waiting,
}

impl Icon {
    pub fn with_size(self, size: Pixels) -> component::Icon {
        component::Icon::empty().data(self.drawing()).size(size)
    }

    fn drawing(self) -> &'static [u8] {
        match self {
            Self::Attention => include_bytes!("../../icons/attention.svg"),
            Self::Back => include_bytes!("../../icons/back.svg"),
            Self::Background => include_bytes!("../../icons/background.svg"),
            Self::Busy => include_bytes!("../../icons/busy.svg"),
            Self::Calendar => include_bytes!("../../icons/calendar.svg"),
            Self::Check => include_bytes!("../../icons/check.svg"),
            Self::ChevronDown => include_bytes!("../../icons/chevron-down.svg"),
            Self::Down => include_bytes!("../../icons/down.svg"),
            Self::Efficiency => include_bytes!("../../icons/efficiency.svg"),
            Self::EfficiencyStrong => include_bytes!("../../icons/efficiency-strong.svg"),
            Self::Expanded => include_bytes!("../../icons/expanded.svg"),
            Self::Failed => include_bytes!("../../icons/failed.svg"),
            Self::Folder => include_bytes!("../../icons/folder.svg"),
            Self::Forward => include_bytes!("../../icons/forward.svg"),
            Self::Idle => include_bytes!("../../icons/idle.svg"),
            Self::Import => include_bytes!("../../icons/import.svg"),
            Self::Less => include_bytes!("../../icons/less.svg"),
            Self::Live => include_bytes!("../../icons/live.svg"),
            Self::LiveStrong => include_bytes!("../../icons/live-strong.svg"),
            Self::Minus => include_bytes!("../../icons/minus.svg"),
            Self::More => include_bytes!("../../icons/more.svg"),
            Self::NotKnown => include_bytes!("../../icons/not-known.svg"),
            Self::Overview => include_bytes!("../../icons/overview.svg"),
            Self::OverviewStrong => include_bytes!("../../icons/overview-strong.svg"),
            Self::Plus => include_bytes!("../../icons/plus.svg"),
            Self::Remove => include_bytes!("../../icons/remove.svg"),
            Self::Search => include_bytes!("../../icons/search.svg"),
            Self::Sessions => include_bytes!("../../icons/sessions.svg"),
            Self::SessionsStrong => include_bytes!("../../icons/sessions-strong.svg"),
            Self::StepBack => include_bytes!("../../icons/step-back.svg"),
            Self::StepForward => include_bytes!("../../icons/step-forward.svg"),
            Self::Tools => include_bytes!("../../icons/tools.svg"),
            Self::ToolsStrong => include_bytes!("../../icons/tools-strong.svg"),
            Self::Unreachable => include_bytes!("../../icons/unreachable.svg"),
            Self::Update => include_bytes!("../../icons/update.svg"),
            Self::Waiting => include_bytes!("../../icons/waiting.svg"),
        }
    }
}

impl IntoElement for Icon {
    type Element = <component::Icon as IntoElement>::Element;

    fn into_element(self) -> Self::Element {
        self.with_size(px(16.)).into_element()
    }
}
