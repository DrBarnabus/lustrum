use gpui_kit::{
    Action, App, ClickEvent, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window, base, div, prelude::FluentBuilder, px,
    transparent_black,
};

use super::{ActiveColours, HoverText, Icon, TextStyles, drop_down::shadow, focus_ring_around_rounded, size};

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    widest_label: Option<SharedString>,
    name: Option<SharedString>,
    icon: Option<Icon>,
    trailing_icon: Option<Icon>,
    read_as: Option<SharedString>,
    is_expanded: Option<bool>,
    shortcut_of: Option<Box<dyn Action>>,
    shortcut_context: Option<&'static str>,
    is_quiet: bool,
    is_prominent: bool,
    is_faint: bool,
    is_floating: bool,
    is_small: bool,
    is_in_title_bar: bool,
    focus: Option<FocusHandle>,
    is_disabled: bool,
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
            widest_label: None,
            name: None,
            icon: None,
            trailing_icon: None,
            read_as: None,
            is_expanded: None,
            shortcut_of: None,
            shortcut_context: None,
            is_quiet: false,
            is_prominent: false,
            is_faint: false,
            is_floating: false,
            is_small: false,
            is_in_title_bar: false,
            focus: None,
            is_disabled: false,
            on_click: Box::new(on_click),
        }
    }

    /// Shows only an icon. The name is shown on hover and read out.
    pub fn with_icon_only(
        id: impl Into<ElementId>,
        icon: Icon,
        name: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self::new(id, SharedString::default(), on_click).icon(icon).name(name)
    }

    pub fn disabled(mut self, is_disabled: bool) -> Self {
        self.is_disabled = is_disabled;
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn trailing_icon(mut self, icon: Icon) -> Self {
        self.trailing_icon = Some(icon);
        self
    }

    pub fn read_as(mut self, name: impl Into<SharedString>) -> Self {
        self.read_as = Some(name.into());
        self
    }

    /// Is as wide as it would be with this label, so that nothing moves when the label changes to a shorter one.
    pub fn room_for(mut self, label: impl Into<SharedString>) -> Self {
        self.widest_label = Some(label.into());
        self
    }

    pub fn expanded(mut self, is_expanded: bool) -> Self {
        self.is_expanded = Some(is_expanded);
        self
    }

    pub fn prominent(mut self) -> Self {
        self.is_prominent = true;
        self
    }

    pub fn faint(mut self) -> Self {
        self.is_faint = true;
        self
    }

    /// Lies over what it belongs to.
    pub fn floating(mut self) -> Self {
        self.is_floating = true;
        self
    }

    /// For a line of labels.
    pub fn small(mut self) -> Self {
        self.is_small = true;
        self
    }

    /// Only an icon, on the frame of the window.
    pub fn in_title_bar(mut self) -> Self {
        self.is_in_title_bar = true;
        self.quiet()
    }

    /// Without a border or a fill of its own.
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
    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// Where the keys of the shortcut work, if not everywhere.
    pub fn shortcut_context(mut self, context: &'static str) -> Self {
        self.shortcut_context = Some(context);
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
        let name = self.name.clone().or_else(|| self.read_as.clone());
        let name = name.unwrap_or_else(|| self.label.clone());
        let border = if self.is_quiet {
            transparent_black()
        } else if self.is_prominent || self.is_floating {
            colours.strong_line
        } else {
            colours.hairline
        };
        let radius = if self.is_floating {
            size::CONTROL_HEIGHT / 2.
        } else {
            size::CONTROL_RADIUS
        };
        let (icon_size, icon_colour, disabled_opacity) = if self.is_in_title_bar {
            (px(16.), colours.text, 0.3)
        } else {
            (px(14.), colours.quiet_text, 0.4)
        };
        let on_click = self.on_click;
        base::Button::new(self.id)
            .disabled(self.is_disabled)
            .styles(|styles| styles.disabled(|style| style.opacity(disabled_opacity)))
            .track_focus(&focus)
            .accessibility_label(name.clone())
            .when_some(self.is_expanded, |button, is_expanded| {
                button.aria_expanded(is_expanded)
            })
            .on_click(move |click, window, cx| on_click(click, window, cx))
            .relative()
            .flex_none()
            .gap(px(6.))
            .h(size::CONTROL_HEIGHT)
            .px(match (self.label.is_empty(), self.is_quiet) {
                (true, _) => px(6.),
                (false, true) => px(7.),
                (false, false) => px(9.),
            })
            .body()
            .whitespace_nowrap()
            .when(self.is_faint, |button| button.text_color(colours.quiet_text))
            .when(self.is_small, |button| button.h(size::SMALL_CONTROL_HEIGHT).label())
            .when(!self.is_quiet, |button| button.bg(colours.page))
            .border_1()
            .border_color(border)
            .rounded(radius)
            .when(self.is_floating, |button| {
                button.bg(colours.pop_up).label().shadow(shadow())
            })
            .when(self.is_in_title_bar, |button| {
                button
                    .w(size::CONTROL_HEIGHT)
                    .h(size::TITLE_BAR_CONTROL_HEIGHT)
                    .px(px(0.))
            })
            // The usual hover can hardly be told from the frame.
            .hover(|style| {
                style.bg(if self.is_in_title_bar {
                    colours.hairline
                } else {
                    colours.hover
                })
            })
            .active(|style| style.bg(colours.track))
            .when_some(self.icon, |button, icon| {
                button.child(icon.with_size(icon_size).text_color(icon_colour))
            })
            .when(!self.label.is_empty(), |button| match self.widest_label {
                Some(widest) => button.child(
                    div().relative().child(div().invisible().child(widest)).child(
                        div()
                            .id(self.label.clone())
                            .test_support()
                            .absolute()
                            .inset_0()
                            .text_center()
                            .child(self.label),
                    ),
                ),
                None => button.child(self.label),
            })
            .when_some(self.trailing_icon, |button, icon| {
                button.child(icon.with_size(px(12.)).text_color(colours.quiet_text))
            })
            .children(focus_ring_around_rounded(&focus, radius, window, cx))
            .map(|button| match (self.shortcut_of, self.name) {
                (Some(action), _) => match self.shortcut_context {
                    Some(context) => button.hover_text_with_shortcut_within(name, action, context),
                    None => button.hover_text_with_shortcut(name, action),
                },
                (None, Some(name)) => button.hover_text(name),
                (None, None) => button,
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{
        AppContext, Context, Render, TestAppContext, VisualTestContext, WindowOptions,
        test::{TestQueryExt, TestWindowExt},
    };

    use super::*;

    #[derive(Default)]
    struct Counter {
        clicks: usize,
    }

    impl Render for Counter {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let count = || cx.listener(|counter: &mut Self, _, _, _| counter.clicks += 1);
            div()
                .flex()
                .child(Button::with_icon_only("more", Icon::Plus, "More", count()))
                .child(Button::with_icon_only("less", Icon::Minus, "Less", count()).disabled(true))
        }
    }

    #[gpui_kit::test]
    async fn an_icon_has_a_name_and_a_disabled_button_does_nothing(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let opening =
            cx.update(|cx| gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Counter::default())));
        let (window, counter) = opening.await.expect("the window opens");
        let mut cx = VisualTestContext::from_window(window, cx);
        for (name, clicks) in [("More", 1), ("Less", 1)] {
            cx.update(|window, cx| {
                window.render_frame(cx);
                let bounds = window.find_by_label(name).bounds();
                assert_eq!(bounds.size.width, size::CONTROL_HEIGHT);
                window.drag(bounds.center(), bounds.center(), cx);
            });
            assert_eq!(counter.read_with(&cx, |counter, _| counter.clicks), clicks, "{name}");
        }
    }
}
