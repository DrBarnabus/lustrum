use gpui_kit::{
    AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, component::ActiveTheme, div, px,
};
use lustrum_app::charts::{ActivityByHour, Chart, CostOverTime, SessionsAtOnce, cost_legend, heatmap_legend};

use super::{Answer, KeptColours};

const NAVIGATION_WIDTH: f32 = 168.;

pub struct ChartsPage {
    colours: KeptColours,
    cost: Entity<Chart<CostOverTime>>,
    activity: Entity<Chart<ActivityByHour>>,
    sessions: Entity<Chart<SessionsAtOnce>>,
}

impl ChartsPage {
    pub fn new(answer: &Answer, cx: &mut Context<Self>) -> Self {
        let mut colours = KeptColours::default();
        let (cost, activity, sessions) = colours.figures(answer);
        Self {
            colours,
            cost: cx.new(|cx| Chart::new(cost, cx)),
            activity: cx.new(|cx| Chart::new(activity, cx)),
            sessions: cx.new(|cx| Chart::new(sessions, cx)),
        }
    }

    pub fn show(&mut self, answer: &Answer, cx: &mut Context<Self>) {
        let (cost, activity, sessions) = self.colours.figures(answer);
        self.cost.update(cx, |chart, cx| chart.set_figure(cost, cx));
        self.activity.update(cx, |chart, cx| chart.set_figure(activity, cx));
        self.sessions.update(cx, |chart, cx| chart.set_figure(sessions, cx));
    }
}

impl Render for ChartsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = |title: String| div().flex_none().font_weight(FontWeight::SEMIBOLD).child(title);
        let head = |height: f32| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .min_h(px(height))
                .gap(px(12.))
        };
        let cost_title = title(self.cost.read(cx).figure().title());
        let activity_title = title(self.activity.read(cx).figure().title());
        let sessions_title = title(self.sessions.read(cx).figure().title());
        div()
            .id("page")
            .size_full()
            .overflow_y_scroll()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_size(px(13.))
            .p(px(24.))
            .pl(px(24. + NAVIGATION_WIDTH))
            .flex()
            .flex_col()
            .gap(px(28.))
            .child(
                div()
                    .flex_none()
                    .child(head(28.).child(cost_title).child(cost_legend(&self.cost)))
                    .child(self.cost.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(36.))
                    .child(
                        div()
                            .flex_basis(px(612.))
                            .flex_grow(612.)
                            .child(
                                head(26.)
                                    .child(activity_title)
                                    .child(heatmap_legend(&self.activity, cx)),
                            )
                            .child(self.activity.clone()),
                    )
                    .child(
                        div()
                            .flex_basis(px(496.))
                            .flex_grow(496.)
                            .child(head(26.).child(sessions_title))
                            .child(self.sessions.clone()),
                    ),
            )
    }
}
