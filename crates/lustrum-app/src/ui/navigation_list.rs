use gpui_kit::{
    Action, App, Axis, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window,
    base::{Tab, Tabs},
    div,
    prelude::FluentBuilder,
    px,
};

use super::{ActiveColours, FocusRingInside, HoverText, Icon, TextStyles, size};

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The pages of the app. It is one stop of the Tab key, and the arrow keys move within it.
#[derive(IntoElement)]
pub struct NavigationList {
    name: SharedString,
    items: Vec<NavigationItem>,
}

pub struct NavigationItem {
    pub id: ElementId,
    pub label: SharedString,
    pub icon: Icon,
    pub is_current: bool,
    /// Shown on hover, with the shortcut of the action.
    pub hover_text: SharedString,
    pub action: Box<dyn Action>,
    pub on_click: OnClick,
}

impl NavigationList {
    pub fn new(name: impl Into<SharedString>, items: impl IntoIterator<Item = NavigationItem>) -> Self {
        Self {
            name: name.into(),
            items: items.into_iter().collect(),
        }
    }
}

impl RenderOnce for NavigationList {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let count = self.items.len();
        let items = self.items.into_iter().zip(1..);
        Tabs::new("navigation-list")
            .aria_label(self.name)
            .axis(Axis::Vertical)
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(items.map(|(item, position)| item.into_tab(cx).set_position(position, count)))
    }
}

impl NavigationItem {
    fn into_tab(self, cx: &App) -> Tab {
        let colours = cx.colours();
        let icon = self.icon.with_size(px(16.));
        let icon = if self.is_current {
            icon.text_color(colours.accent)
        } else {
            icon
        };
        Tab::new(self.id)
            .accessibility_label(self.label.clone())
            .selected(self.is_current)
            .on_click(self.on_click)
            .justify_start()
            .gap(px(8.))
            .h(px(32.))
            .px(px(8.) - size::FOCUS_RING_WIDTH)
            .rounded(size::CONTROL_RADIUS)
            .body()
            .focus_ring_inside(cx)
            .map(|tab| {
                if self.is_current {
                    tab.bg(colours.accent_tint).strong()
                } else {
                    tab.hover(|style| style.bg(colours.hover))
                }
            })
            .hover_text_with_shortcut(self.hover_text, self.action)
            .child(icon)
            .child(div().flex_1().min_w_0().truncate().child(self.label))
    }
}
