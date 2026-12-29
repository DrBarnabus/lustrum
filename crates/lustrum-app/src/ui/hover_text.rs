use gpui_kit::{Action, SharedString, StatefulInteractiveElement, Styled, component::tooltip::Tooltip, px};

use super::TextStyles;

pub trait HoverText: StatefulInteractiveElement + Sized {
    fn hover_text(self, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        self.tooltip(move |window, cx| styled(&text).build(window, cx))
    }

    /// Also shows the shortcut of an action, which is shown nowhere else.
    fn hover_text_with_shortcut(self, text: impl Into<SharedString>, action: Box<dyn Action>) -> Self {
        let text = text.into();
        self.tooltip(move |window, cx| styled(&text).action(&*action, None).build(window, cx))
    }
}

impl<E: StatefulInteractiveElement> HoverText for E {}

fn styled(text: &SharedString) -> Tooltip {
    Tooltip::new(text.clone()).label().px(px(10.)).py(px(6.))
}
