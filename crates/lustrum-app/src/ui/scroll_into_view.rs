use gpui_kit::base::A11yDisabledExt;

pub trait ScrollIntoView: A11yDisabledExt {
    /// Scrolls the element into view when Tab leads to it. It has to come last.
    fn scroll_into_view(self) -> Self::Output {
        // GPUI Kit does that for what this returns, and for nothing else that could be used here.
        self.a11y_disabled(false)
    }
}

impl<E: A11yDisabledExt> ScrollIntoView for E {}
