use std::rc::Rc;

use gpui_kit::{AnyElement, App, Entity, InteractiveElement, IntoElement, ParentElement, Styled, Window, div, px};

use crate::{
    data::{Content, Data, Panel, Question, Trouble},
    ui::{ActiveColours, Button, Icon, Message, TextStyles},
};

/// The opacity of a value of an older filter.
pub const DIMMED: f32 = 0.45;

/// Draws the value of a panel, or what is to be seen without one: nothing at first, and then why there is none and what
/// helps.
///
/// The value can be an older one, so whatever describes it comes from the question that `draw` is given with it, such as its
/// labels, its order and its offset.
pub fn panel_view<Q: Question, E: IntoElement>(
    panel: &Entity<Panel<Q>>,
    data: &Data,
    window: &mut Window,
    cx: &mut App,
    draw: impl FnOnce(&Rc<Q>, &Rc<Q::Answer>, &mut Window, &mut App) -> E,
) -> AnyElement {
    let view = match panel.read(cx).content(cx) {
        Content::Nothing { is_slow: false } => div(),
        Content::Nothing { is_slow: true } => div().child(loading(cx)),
        Content::Failed(trouble) => {
            let trouble = trouble.clone();
            div().child(message(&trouble, panel, data, cx))
        }
        Content::Value {
            question,
            value,
            is_dimmed,
            trouble,
            ..
        } => {
            let (question, value, trouble) = (question.clone(), value.clone(), trouble.cloned());
            let drawn = div().flex_1().min_h_0().child(draw(&question, &value, window, cx));
            div()
                .flex()
                .flex_col()
                .children(trouble.map(|trouble| trouble_line(&trouble, panel, cx)))
                .child(if is_dimmed { drawn.opacity(DIMMED) } else { drawn })
        }
    };
    // Several of a page can have the same buttons.
    view.id(("panel", panel.entity_id())).size_full().into_any_element()
}

pub fn loading(cx: &App) -> impl IntoElement + use<> {
    div()
        .flex()
        .size_full()
        .items_center()
        .justify_center()
        .text_color(cx.colours().quiet_text)
        .child("Loading")
}

fn message<Q: Question>(trouble: &Trouble, panel: &Entity<Panel<Q>>, data: &Data, cx: &App) -> impl IntoElement {
    let log = trouble.is_in_log.then(|| open_log_folder(data));
    Message::new(Icon::Unreachable, trouble.what.clone(), trouble.next_step.clone())
        .icon_colour(cx.colours().failure_mark)
        .child(ask_again(panel))
        .children(log)
}

/// Above an older value, which it says nothing newer can replace.
pub fn trouble_line<Q: Question>(trouble: &Trouble, panel: &Entity<Panel<Q>>, cx: &App) -> impl IntoElement + use<Q> {
    let colours = cx.colours();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .py(px(8.))
        .child(Icon::Unreachable.with_size(px(16.)).text_color(colours.failure_mark))
        .child(div().flex_none().strong().child(trouble.what.clone()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(colours.quiet_text)
                .child(trouble.next_step.clone()),
        )
        .child(ask_again(panel))
}

fn ask_again<Q: Question>(panel: &Entity<Panel<Q>>) -> Button {
    let panel = panel.clone();
    Button::new("ask-again", "Try again", move |_, _, cx| {
        panel.update(cx, Panel::ask_again)
    })
}

pub fn open_log_folder(data: &Data) -> Button {
    let data = data.clone();
    Button::new("open-log-folder", "Open the log folder", move |_, _, cx| {
        data.open_log_folder(cx);
    })
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Context, Render, Role, TestAppContext};
    use lustrum_model::Project;
    use lustrum_protocol::{Answer, RequestError};

    use super::*;
    use crate::{
        data::{
            AskProjects, Place,
            stand_in::{StandIn, as_of},
        },
        test_app::{App as TestApp, TestWindow},
    };

    struct Projects {
        panels: Vec<Entity<Panel<AskProjects>>>,
        data: Data,
    }

    impl Render for Projects {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let draw = |_: &Rc<AskProjects>, projects: &Rc<Vec<Project>>, _: &mut Window, _: &mut App| {
                Button::new("projects", format!("{} projects", projects.len()), |_, _, _| {})
            };
            let panels = self.panels.iter().map(|panel| {
                let view = panel_view(panel, &self.data, window, cx, draw);
                div().h(px(250.)).child(view)
            });
            div().size_full().children(panels.collect::<Vec<_>>())
        }
    }

    async fn open_several(
        count: usize,
        service: StandIn,
        cx: &mut TestAppContext,
    ) -> (TestApp, Vec<Entity<Panel<AskProjects>>>) {
        let mut app = TestApp::open_with(service, cx).await;
        let data = app.data.clone();
        let panels: Vec<_> = app.cx.update(|_, cx| {
            let panels = (0..count).map(|_| data.panel(Place::Everywhere, |_| AskProjects, cx));
            panels.collect()
        });
        app.show_as_overview({
            let panels = panels.clone();
            move |cx| {
                for panel in &panels {
                    cx.observe(panel, |_, _, cx| cx.notify()).detach();
                }
                Projects { panels, data }
            }
        });
        (app, panels)
    }

    async fn open(service: StandIn, cx: &mut TestAppContext) -> (TestApp, Entity<Panel<AskProjects>>) {
        let (app, mut panels) = open_several(1, service, cx).await;
        (app, panels.remove(0))
    }

    #[gpui_kit::test]
    async fn a_value_is_drawn_with_what_keeps_a_newer_one_away(cx: &mut TestAppContext) {
        let (mut app, panel) = open(StandIn::default(), cx).await;
        assert!(app.names_of(Role::Status, |_| true).is_empty());

        app.service.next().answer(Answer::Projects(Vec::new()), as_of(0));
        app.draw();
        assert!(app.has_button("0 projects") && !app.has_button("Try again"));

        panel.update(&mut app.cx, Panel::ask_again);
        app.draw();
        app.service.next().refuse(RequestError::AnswerTooLarge);
        app.draw();
        assert!(app.has_button("0 projects") && app.has_button("Try again"));

        app.click("Try again");
        app.service.next().answer(Answer::Projects(Vec::new()), as_of(0));
        app.draw();
        assert!(!app.has_button("Try again"));
    }

    #[gpui_kit::test]
    async fn without_a_value_the_failure_and_its_help_take_the_place(cx: &mut TestAppContext) {
        let service = StandIn::default();
        service.go_away();
        let (mut app, _) = open(service, cx).await;

        let messages = app.names_of(Role::Status, |_| true);

        assert!(
            messages[0].starts_with("Lustrum's service doesn't answer. "),
            "{messages:?}"
        );
        assert!(app.has_button("Try again") && app.has_button("Open the log folder"));
    }

    #[gpui_kit::test]
    async fn the_keyboard_reaches_the_buttons_of_every_failed_panel(cx: &mut TestAppContext) {
        let service = StandIn::default();
        service.go_away();
        let (mut app, _) = open_several(2, service, cx).await;

        let mut reached = Vec::new();
        for _ in 0..20 {
            app.press("tab");
            reached.extend(app.focused_path("Try again"));
        }

        reached.sort_unstable();
        reached.dedup();
        assert_eq!(reached.len(), 2, "{reached:?}");
    }
}
