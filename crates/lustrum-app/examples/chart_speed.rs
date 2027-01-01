//! Measures the charts of the Overview with as much as a request can return, in a window that never shows.
//!
//! ```sh
//! cargo run --release -p lustrum-app --example chart_speed
//! ```

#![allow(clippy::indexing_slicing, reason = "it only ever runs with the same made-up numbers")]

mod frames;
mod made_up_charts;

use std::{
    process,
    time::{Duration, Instant},
};

use frames::{FRAMES, RUNS, best_of, fail, hidden, or_fail, pause, point_at, print_best, resize, shown, update};
use gpui_kit::{App, AppContext, Entity, Window, WindowOptions, assets::Assets, point, px, test::TestWindowExt};
use lustrum_app::init;
use lustrum_model::BucketSize;
use made_up_charts::{Answer, ChartsPage, KeptColours, many_projects};

fn main() {
    gpui_kit::application().with_assets(Assets).run(|cx| {
        init(cx);
        let options = hidden(WindowOptions::default());
        let answers = [
            ("90 days of 40 projects", many_projects(40, 90, BucketSize::Day)),
            (
                "a year of 40 projects, by the week",
                many_projects(40, 365, BucketSize::Week),
            ),
            (
                "5 years of 40 projects, by the month",
                many_projects(40, 1826, BucketSize::Month),
            ),
        ];
        let first = answers[0].1.clone();
        let opening = gpui_kit::open_window(options, cx, move |_, cx| cx.new(|cx| ChartsPage::new(&first, cx)));
        cx.spawn(async move |cx| {
            let (window, page) = or_fail(opening.await);
            resize(window, 1360., 960., cx).await;
            update(window, cx, |window, cx| {
                window.render_frame(cx);
                move_pointer(0, window, cx);
            });
            pause(Duration::from_millis(500), cx).await;
            update(window, cx, |window, cx| {
                for (name, answer) in &answers {
                    measure(name, answer, &page, window, cx);
                }
            });
            process::exit(0);
        })
        .detach();
    });
}

fn measure(name: &str, answer: &Answer, page: &Entity<ChartsPage>, window: &mut Window, cx: &mut App) {
    println!("\n{name}");
    let mut colours = KeptColours::default();
    let worked_out = best_of(RUNS * FRAMES, || {
        let started_at = Instant::now();
        let figures = colours.figures(answer);
        let elapsed = started_at.elapsed();
        drop(figures);
        elapsed
    });
    println!("  {:<32} {}", "working out all three", shown(worked_out));

    page.update(cx, |page, cx| page.show(answer, cx));
    print_best("a frame of all three", window, cx, |_, _, _| {});
    print_best("a frame of moving the pointer", window, cx, move_pointer);
    print_best("a frame with news for all three", window, cx, |_, _, cx| {
        page.update(cx, |page, cx| page.show(answer, cx));
    });
    let quads = window.painted_quads().len();
    if quads < 200 {
        fail(&"nothing was drawn");
    }
    println!(
        "  {:<32} {quads} quads, at a scale of {}",
        "drawn",
        window.scale_factor()
    );
}

fn move_pointer(frame: usize, window: &mut Window, cx: &mut App) {
    let chart = window.find("cost-over-time").bounds();
    let share = 0.05 + 0.9 * frame as f32 / FRAMES as f32;
    point_at(chart.origin + point(chart.size.width * share, px(150.)), window, cx);
}
