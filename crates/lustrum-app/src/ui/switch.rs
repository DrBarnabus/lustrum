use std::rc::Rc;

use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window,
    base::{Toggle, ToggleGroup},
    prelude::FluentBuilder,
    px,
};

use super::{ActiveColours, FocusRingInside, TextStyles, size};

type OnChange<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

/// Chooses one of a few values that are all shown. It is one stop of the Tab key, and the arrow keys move within it.
#[derive(IntoElement)]
pub struct Switch<T: Copy + PartialEq + 'static> {
    id: ElementId,
    name: SharedString,
    chosen: T,
    choices: Vec<(T, SharedString)>,
    on_change: OnChange<T>,
}

impl<T: Copy + PartialEq + 'static> Switch<T> {
    pub fn new(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        chosen: T,
        choices: impl IntoIterator<Item = (T, &'static str)>,
        on_change: impl Fn(T, &mut Window, &mut App) + 'static,
    ) -> Self {
        let choices = choices.into_iter().map(|(value, label)| (value, label.into()));
        Self {
            id: id.into(),
            name: name.into(),
            chosen,
            choices: choices.collect(),
            on_change: Rc::new(on_change),
        }
    }
}

impl<T: Copy + PartialEq + 'static> RenderOnce for Switch<T> {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colours = cx.colours();
        let choices = self.choices.into_iter().map(|(value, label)| {
            let is_chosen = value == self.chosen;
            let on_change = self.on_change.clone();
            Toggle::new(label.clone())
                .accessibility_label(label.clone())
                .pressed(is_chosen)
                .on_change(move |_, _, window, cx| {
                    if !is_chosen {
                        on_change(value, window, cx);
                    }
                })
                .h(px(22.))
                .px(px(10.) - size::FOCUS_RING_WIDTH)
                .rounded(px(4.))
                .label()
                .whitespace_nowrap()
                .focus_ring_inside(cx)
                .map(|toggle| {
                    if is_chosen {
                        toggle.bg(colours.switch_active).text_color(colours.text)
                    } else {
                        toggle
                            .text_color(colours.quiet_text)
                            .hover(|style| style.text_color(colours.text))
                    }
                })
                .child(label)
        });
        ToggleGroup::new(self.id)
            .aria_label(self.name)
            .flex()
            .flex_none()
            .gap(px(2.))
            .p(px(2.))
            .rounded(size::CONTROL_RADIUS)
            .bg(colours.track)
            .children(choices)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{
        AppContext, Context, Render, TestAppContext, VisualTestContext, WindowOptions,
        test::{TestQueryExt, TestWindowExt},
    };

    use super::*;

    struct Chooser {
        chosen: u8,
        changes: usize,
    }

    impl Render for Chooser {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let chooser = cx.entity();
            let choices = [(1, "One"), (2, "Two")];
            Switch::new("switch", "Number", self.chosen, choices, move |chosen, _, cx| {
                chooser.update(cx, |chooser, cx| {
                    chooser.chosen = chosen;
                    chooser.changes += 1;
                    cx.notify();
                });
            })
        }
    }

    #[gpui_kit::test]
    async fn a_click_or_the_keyboard_chooses_and_what_is_chosen_stays(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| Chooser { chosen: 1, changes: 0 })
            })
        });
        let (window, chooser) = opening.await.expect("the window opens");
        let mut cx = VisualTestContext::from_window(window, cx);
        let click = |name: &str, cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.render_frame(cx);
                let centre = window.find_by_label(name).bounds().center();
                window.drag(centre, centre, cx);
            });
        };
        let state = |cx: &VisualTestContext| chooser.read_with(cx, |chooser, _| (chooser.chosen, chooser.changes));

        click("Two", &mut cx);
        assert_eq!(state(&cx), (2, 1));
        click("Two", &mut cx);
        assert_eq!(state(&cx), (2, 1));

        for key in ["left", "enter"] {
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.press(key, cx);
            });
        }
        assert_eq!(state(&cx), (1, 2));
    }
}
