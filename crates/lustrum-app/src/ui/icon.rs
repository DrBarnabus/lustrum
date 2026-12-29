use gpui_kit::{IntoElement, Pixels, Styled, component, px};

/// The app's own icons, in the colour of the text around them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Back,
    Overview,
    OverviewStrong,
    Sessions,
    SessionsStrong,
}

impl Icon {
    pub fn with_size(self, size: Pixels) -> component::Icon {
        component::Icon::empty().data(self.drawing()).size(size)
    }

    fn drawing(self) -> &'static [u8] {
        match self {
            Self::Back => include_bytes!("../../icons/back.svg"),
            Self::Overview => include_bytes!("../../icons/overview.svg"),
            Self::OverviewStrong => include_bytes!("../../icons/overview-strong.svg"),
            Self::Sessions => include_bytes!("../../icons/sessions.svg"),
            Self::SessionsStrong => include_bytes!("../../icons/sessions-strong.svg"),
        }
    }
}

impl IntoElement for Icon {
    type Element = <component::Icon as IntoElement>::Element;

    fn into_element(self) -> Self::Element {
        self.with_size(px(16.)).into_element()
    }
}
