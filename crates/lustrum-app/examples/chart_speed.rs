//! Measures the charts of the Overview with as much as a request can return, in a window that never shows.
//!
//! ```sh
//! cargo run --release -p lustrum-app --example chart_speed
//! ```

#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "it only ever runs with the same made-up numbers"
)]

mod made_up_charts;

use std::{
    fmt::Display,
    process,
    time::{Duration, Instant},
};

use gpui_kit::{
    App, AppContext, Entity, InputEvent, MouseMoveEvent, Window, WindowOptions, assets::Assets, point, px, size,
    test::TestWindowExt,
};
use lustrum_app::init;
use lustrum_model::BucketSize;
use made_up_charts::{Answer, ChartsPage, KeptColours, many_projects};

const RUNS: usize = 9;
const FRAMES: usize = 120;
const FRAME_AT_60: Duration = Duration::from_micros(16_667);

fn main() {
    gpui_kit::application().with_assets(Assets).run(|cx| {
        init(cx);
        let options = WindowOptions {
            show: false,
            focus: false,
            ..WindowOptions::default()
        };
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
            let (window, page) = match opening.await {
                Ok(opened) => opened,
                Err(error) => fail(&error),
            };
            // A window that never shows has no size until it is given one, and the system confirms it later.
            let resized = window.update(cx, |_, window, _| window.resize(size(px(1360.), px(960.))));
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let pointed = resized.and_then(|()| {
                window.update(cx, |_, window, cx| {
                    window.render_frame(cx);
                    move_pointer(0, window, cx);
                })
            });
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let measured = pointed.and_then(|()| {
                window.update(cx, |_, window, cx| {
                    for (name, answer) in &answers {
                        measure(name, answer, &page, window, cx);
                    }
                })
            });
            if let Err(error) = measured {
                fail(&error);
            }
            process::exit(0);
        })
        .detach();
    });
}

fn fail(error: &dyn Display) -> ! {
    eprintln!("could not measure: {error}");
    process::exit(1);
}

fn measure(name: &str, answer: &Answer, page: &Entity<ChartsPage>, window: &mut Window, cx: &mut App) {
    println!("\n{name}");
    let mut colours = KeptColours::default();
    let worked_out = (0..RUNS * FRAMES).map(|_| {
        let started_at = Instant::now();
        let figures = colours.figures(answer);
        let elapsed = started_at.elapsed();
        drop(figures);
        elapsed
    });
    println!(
        "  {:<32} {}",
        "working out all three",
        shown(worked_out.min().expect("there are runs"))
    );

    page.update(cx, |page, cx| page.show(answer, cx));
    print("a frame of all three", window, cx, |_, _, _| {});
    print("a frame of moving the pointer", window, cx, move_pointer);
    print("a frame with news for all three", window, cx, |_, _, cx| {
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
    let event = MouseMoveEvent {
        position: chart.origin + point(chart.size.width * share, px(150.)),
        ..MouseMoveEvent::default()
    };
    window.dispatch_event(event.to_platform_input(), cx);
}

fn print(name: &str, window: &mut Window, cx: &mut App, change: impl Fn(usize, &mut Window, &mut App)) {
    let runs = (0..RUNS).map(|_| {
        let frames = (0..FRAMES).map(|frame| {
            let started_at = Instant::now();
            change(frame, window, cx);
            window.refresh();
            window.draw(cx).clear(cx);
            started_at.elapsed()
        });
        let mut frames: Vec<_> = frames.collect();
        frames.sort_unstable();
        (frames[FRAMES / 2], frames[FRAMES - 1])
    });
    let (median, slowest) = runs.min().expect("there is at least one run");
    let share = slowest.as_secs_f64() / FRAME_AT_60.as_secs_f64() * 100.0;
    println!(
        "  {name:<32} {}, slowest {} ({share:.0}% of a frame at 60 a second)",
        shown(median),
        shown(slowest)
    );
}

fn shown(duration: Duration) -> String {
    format!("{:.2} ms", duration.as_secs_f64() * 1000.0)
}
