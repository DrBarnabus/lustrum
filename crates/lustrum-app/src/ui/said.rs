use gpui_kit::{
    ElementId, InteractiveElement, IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled,
    TestSupportExt, div,
};

/// Text that a screen reader finds by itself.
pub fn said<T: Into<SharedString>>(text: T) -> impl IntoElement + Styled + use<T> {
    let text = text.into();
    div()
        .id(ElementId::Name(text.clone()))
        .role(Role::Label)
        .aria_label(text.clone())
        .child(text)
        .test_support()
}
