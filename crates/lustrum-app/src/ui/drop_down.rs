use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    AnyElement, App, Bounds, BoxShadow, ElementId, FocusHandle, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, Pixels, RenderOnce, Styled, Window, actions, anchored, deferred, div, point, prelude::FluentBuilder,
    px, rgba,
};

use super::{ActiveColours, TextStyles};

actions!(lustrum, [CloseDropDown, LeaveDropDown, LeaveDropDownBackwards]);

const KEY_CONTEXT: &str = "DropDown";

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", CloseDropDown, Some(KEY_CONTEXT)),
        KeyBinding::new("tab", LeaveDropDown, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", LeaveDropDownBackwards, Some(KEY_CONTEXT)),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dismissal {
    Escape,
    ClickOutside,
}

type OnDismiss = Rc<dyn Fn(Dismissal, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct DropDown {
    id: ElementId,
    trigger: AnyElement,
    content: Option<(FocusHandle, Pixels, AnyElement)>,
    on_dismiss: OnDismiss,
    is_control_going: bool,
}

impl DropDown {
    pub fn new(
        id: impl Into<ElementId>,
        trigger: impl IntoElement,
        on_dismiss: impl Fn(Dismissal, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            trigger: trigger.into_any_element(),
            content: None,
            on_dismiss: Rc::new(on_dismiss),
            is_control_going: false,
        }
    }

    /// For a control that is only there while its content is shown.
    pub fn control_goes_with_it(mut self) -> Self {
        self.is_control_going = true;
        self
    }

    /// Shows the content. `scope` contains whatever of it can have the focus.
    pub fn open(mut self, scope: &FocusHandle, width: Pixels, content: impl IntoElement) -> Self {
        self.content = Some((scope.clone(), width, content.into_any_element()));
        self
    }
}

impl RenderOnce for DropDown {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let trigger_bounds = window.use_keyed_state(self.id.clone(), cx, |_, _| Rc::new(Cell::new(Bounds::default())));
        let trigger_bounds = trigger_bounds.read(cx).clone();
        let going = self.is_control_going.then(|| {
            let own = window.use_keyed_state((self.id.clone(), "control"), cx, |_, cx| cx.focus_handle());
            own.read(cx).clone()
        });
        let on_dismiss = self.on_dismiss;
        let scope = self.content.as_ref().map(|(scope, ..)| scope.clone());
        let on_dismiss_by_key = on_dismiss.clone();
        let content = self.content.map(|(scope, width, content)| {
            let trigger_bounds = trigger_bounds.clone();
            let surface = floating(cx)
                .id((self.id.clone(), "content"))
                .track_focus(&scope)
                .on_mouse_down_out(move |event, window, cx| {
                    // The control closes it by itself.
                    if !trigger_bounds.get().contains(&event.position) {
                        on_dismiss(Dismissal::ClickOutside, window, cx);
                    }
                })
                .w(width)
                .p(px(5.))
                .mt(px(6.))
                .child(content);
            let floating = deferred(anchored().snap_to_window_with_margin(px(8.)).child(surface)).with_priority(1);
            // An anchored element starts where its parent does, which without this would be on the control.
            div().child(floating)
        });
        div()
            .flex()
            .flex_col()
            .items_start()
            .min_w_0()
            .on_children_prepainted(move |children, _, _| {
                if let Some(bounds) = children.first() {
                    trigger_bounds.set(*bounds);
                }
            })
            .when_some(going.as_ref(), |drop_down, going| drop_down.track_focus(going))
            // On the control as well, which can have the focus while the menu is open.
            .when_some(scope, |drop_down, scope| {
                let (on_escape, on_tab, on_back) =
                    (on_dismiss_by_key.clone(), on_dismiss_by_key.clone(), on_dismiss_by_key);
                let scope_of_back = scope.clone();
                let going_back = going.clone();
                drop_down
                    .key_context(KEY_CONTEXT)
                    .on_action(move |_: &CloseDropDown, window, cx| on_escape(Dismissal::Escape, window, cx))
                    .on_action(move |_: &LeaveDropDown, window, cx| {
                        on_tab(Dismissal::Escape, window, cx);
                        move_out_of(&[Some(&scope), going.as_ref()], Window::focus_next, window, cx);
                    })
                    .on_action(move |_: &LeaveDropDownBackwards, window, cx| {
                        on_back(Dismissal::Escape, window, cx);
                        move_out_of(
                            &[Some(&scope_of_back), going_back.as_ref()],
                            Window::focus_prev,
                            window,
                            cx,
                        );
                    })
            })
            .child(self.trigger)
            .when_some(content, |drop_down, content| drop_down.child(content))
    }
}

/// Moves on from the control. What has just been closed is still in the frame that the keyboard finds its way in.
fn move_out_of(closed: &[Option<&FocusHandle>], step: fn(&mut Window, &mut App), window: &mut Window, cx: &mut App) {
    step(window, cx);
    for _ in 0..1000 {
        let mut closed = closed.iter().flatten();
        if !closed.any(|scope| scope.contains_focused(window, cx)) {
            return;
        }
        step(window, cx);
    }
}

/// Of whatever lies over a page.
pub(super) fn shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: rgba(0x16181d29).into(),
        offset: point(px(0.), px(6.)),
        blur_radius: px(20.),
        spread_radius: px(0.),
        inset: false,
    }]
}

pub fn floating(cx: &App) -> gpui_kit::Div {
    let colours = cx.colours();
    div()
        .occlude()
        .bg(colours.pop_up)
        .border_1()
        .border_color(colours.hairline)
        .rounded(px(8.))
        .shadow(shadow())
        .text_color(colours.text)
        .body()
}
