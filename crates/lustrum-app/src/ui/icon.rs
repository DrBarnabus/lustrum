use gpui_kit::{IntoElement, Pixels, Styled, component, px};

/// The app's own icons, in the colour of the text around them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Attention,
    Back,
    Calendar,
    Check,
    ChevronDown,
    Expanded,
    Failed,
    Folder,
    Forward,
    Import,
    Less,
    Minus,
    More,
    Overview,
    OverviewStrong,
    Plus,
    Remove,
    Search,
    Sessions,
    SessionsStrong,
    Unreachable,
}

impl Icon {
    pub fn with_size(self, size: Pixels) -> component::Icon {
        component::Icon::empty().data(self.drawing()).size(size)
    }

    fn drawing(self) -> &'static [u8] {
        match self {
            Self::Attention => include_bytes!("../../icons/attention.svg"),
            Self::Back => include_bytes!("../../icons/back.svg"),
            Self::Calendar => include_bytes!("../../icons/calendar.svg"),
            Self::Check => include_bytes!("../../icons/check.svg"),
            Self::ChevronDown => include_bytes!("../../icons/chevron-down.svg"),
            Self::Expanded => include_bytes!("../../icons/expanded.svg"),
            Self::Failed => include_bytes!("../../icons/failed.svg"),
            Self::Folder => include_bytes!("../../icons/folder.svg"),
            Self::Forward => include_bytes!("../../icons/forward.svg"),
            Self::Import => include_bytes!("../../icons/import.svg"),
            Self::Less => include_bytes!("../../icons/less.svg"),
            Self::Minus => include_bytes!("../../icons/minus.svg"),
            Self::More => include_bytes!("../../icons/more.svg"),
            Self::Overview => include_bytes!("../../icons/overview.svg"),
            Self::OverviewStrong => include_bytes!("../../icons/overview-strong.svg"),
            Self::Plus => include_bytes!("../../icons/plus.svg"),
            Self::Remove => include_bytes!("../../icons/remove.svg"),
            Self::Search => include_bytes!("../../icons/search.svg"),
            Self::Sessions => include_bytes!("../../icons/sessions.svg"),
            Self::SessionsStrong => include_bytes!("../../icons/sessions-strong.svg"),
            Self::Unreachable => include_bytes!("../../icons/unreachable.svg"),
        }
    }
}

impl IntoElement for Icon {
    type Element = <component::Icon as IntoElement>::Element;

    fn into_element(self) -> Self::Element {
        self.with_size(px(16.)).into_element()
    }
}
