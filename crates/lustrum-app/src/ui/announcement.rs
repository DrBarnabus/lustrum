use gpui_kit::{ElementId, IntoElement, SharedString, Styled, component::live_region::LiveRegion};

/// Shows nothing, and has a screen reader say the text whenever it is another one. An empty one is silent.
pub fn announcement(id: impl Into<ElementId>, text: impl Into<SharedString>) -> impl IntoElement {
    LiveRegion::new(id, text).absolute().size_0().overflow_hidden()
}
