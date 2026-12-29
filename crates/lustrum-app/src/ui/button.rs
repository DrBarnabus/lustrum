use gpui_kit::{
    Action, App, ClickEvent, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, base, prelude::FluentBuilder, px, transparent_black,
};

use super::{ActiveColours, HoverText, Icon, TextStyles, focus_ring_around, size};

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    name: Option<SharedString>,
    icon: Option<Icon>,
    shortcut_of: Option<Box<dyn Action>>,
    is_quiet: bool,
    focus: Option<FocusHandle>,
    on_click: OnClick,
}

impl Button {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            name: None,
            icon: None,
            shortcut_of: None,
            is_quiet: false,
            focus: None,
            on_click: Box::new(on_click),
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Without a border.
    pub fn quiet(mut self) -> Self {
        self.is_quiet = true;
        self
    }

    /// What the button does, if its label alone doesn't say so. It is shown on hover and read out.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Shows the shortcut of this action on hover.
    pub fn shortcut_of(mut self, action: impl Action) -> Self {
        self.shortcut_of = Some(Box::new(action));
        self
    }

    /// Lets the focus come back to the button after a time in which it isn't drawn. Its own handle only lasts for as
    /// long as it is.
    #[cfg_attr(not(test), expect(dead_code))]
    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colours = cx.colours();
        let focus = self.focus.unwrap_or_else(|| {
            let own = window.use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle());
            own.read(cx).clone()
        });
        let name = self.name.clone().unwrap_or_else(|| self.label.clone());
        let border = if self.is_quiet {
            transparent_black()
        } else {
            colours.hairline
        };
        let on_click = self.on_click;
        base::Button::new(self.id)
            .track_focus(&focus)
            .accessibility_label(name.clone())
            .on_click(move |click, window, cx| on_click(click, window, cx))
            .relative()
            .flex_none()
            .gap(px(6.))
            .h(size::CONTROL_HEIGHT)
            .px(if self.is_quiet { px(7.) } else { px(9.) })
            .body()
            .whitespace_nowrap()
            .bg(colours.page)
            .border_1()
            .border_color(border)
            .rounded(size::CONTROL_RADIUS)
            .hover(|style| style.bg(colours.hover))
            .active(|style| style.bg(colours.track))
            .when_some(self.icon, |button, icon| {
                button.child(icon.with_size(px(14.)).text_color(colours.quiet_text))
            })
            .child(self.label)
            .children(focus_ring_around(&focus, window, cx))
            .map(|button| match (self.shortcut_of, self.name) {
                (Some(action), _) => button.hover_text_with_shortcut(name, action),
                (None, Some(name)) => button.hover_text(name),
                (None, None) => button,
            })
    }
}
