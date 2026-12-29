use gpui_kit::{
    AnyWindowHandle, App, AppContext, Context, IntoElement, ParentElement, Render, Styled, Subscription, Task,
    TitlebarOptions, Window, WindowOptions, div,
};

use crate::ui::{self, BarChart};

#[derive(Debug, thiserror::Error)]
#[error("could not open the window")]
pub struct OpenError(#[source] Box<dyn std::error::Error + Send + Sync>);

const DAILY_COSTS: [(&str, f64); 7] = [
    ("Mon", 4.20),
    ("Tue", 7.85),
    ("Wed", 6.10),
    ("Thu", 11.40),
    ("Fri", 9.25),
    ("Sat", 1.75),
    ("Sun", 2.60),
];

struct CostView {
    _follows_system: Subscription,
}

impl Render for CostView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().p_6().child(
            BarChart::new(DAILY_COSTS)
                .band(|(day, _)| *day)
                .value(|(_, dollars)| *dollars)
                .value_axis(true)
                .value_tick_format(|dollars| format!("${dollars:.0}"))
                .name("Cost")
                .tooltip_value(|_, dollars| format!("${dollars:.2}").into())
                .accessibility_label("Cost per day")
                .appear(false),
        )
    }
}

pub fn open(on_first_frame: impl FnOnce() + 'static, cx: &mut App) -> Task<Result<AnyWindowHandle, OpenError>> {
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Lustrum".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let opening = gpui_kit::open_window(options, cx, |window, cx| {
        after_first_frame(window, on_first_frame);
        let follows_system = ui::follow_system(window, cx);
        cx.new(|_| CostView {
            _follows_system: follows_system,
        })
    });
    cx.spawn(async move |_| {
        let (window, _) = opening.await.map_err(|error| OpenError(error.into()))?;
        Ok(window)
    })
}

fn after_first_frame(window: &Window, callback: impl FnOnce() + 'static) {
    // GPUI calls this just before it presents the frame. The task has to wait for the main thread,
    // which the present holds until it returns.
    window.on_next_frame(|_, cx| cx.spawn(async move |_| callback()).detach());
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui_kit::{Background, TestAppContext, VisualTestContext};

    use super::*;
    use crate::ui::ActiveTheme;

    #[gpui_kit::test]
    async fn draws_a_bar_for_each_day_in_proportion_to_its_cost(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let window = cx.update(|cx| open(|| {}, cx)).await.expect("the window opens");
        let bar_fill: Background = cx.update(|cx| cx.theme().chart_2.into());
        let mut cx = VisualTestContext::from_window(window, cx);

        let mut bars: Vec<_> = cx
            .update(|window, _| window.painted_quads())
            .into_iter()
            .filter(|quad| quad.background == bar_fill)
            .map(|quad| quad.bounds)
            .collect();
        bars.sort_by(|a, b| a.origin.x.0.total_cmp(&b.origin.x.0));

        assert_eq!(bars.len(), DAILY_COSTS.len());
        assert!(bars.iter().all(|bar| bar.size.width.0 > 0.0 && bar.size.height.0 > 0.0));

        let tallest = bars.iter().map(|bar| bar.size.height.0).fold(0.0, f32::max);
        let highest_cost = DAILY_COSTS.iter().map(|(_, dollars)| *dollars).fold(0.0, f64::max);
        for (bar, (day, dollars)) in bars.iter().zip(DAILY_COSTS) {
            let expected = f64::from(tallest) * dollars / highest_cost;
            let height = f64::from(bar.size.height.0);
            assert!(
                (height - expected).abs() < 2.0,
                "{day}: bar is {height} high, expected about {expected}"
            );
        }
    }

    #[gpui_kit::test]
    async fn reports_the_first_frame_once_and_only_after_it(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let reports = Rc::new(Cell::new(0));
        let on_first_frame = {
            let reports = reports.clone();
            move || reports.set(reports.get() + 1)
        };
        let window = cx
            .update(|cx| open(on_first_frame, cx))
            .await
            .expect("the window opens");
        let mut cx = VisualTestContext::from_window(window, cx);
        assert_eq!(reports.get(), 0);

        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            assert_eq!(reports.get(), 0);
        });
        cx.run_until_parked();
        assert_eq!(reports.get(), 1);

        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        assert_eq!(reports.get(), 1);
    }
}
