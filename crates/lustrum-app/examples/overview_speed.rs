//! Measures the Overview with made-up numbers and nine running sessions, in a window that never shows. It takes about half
//! a minute.
//!
//! ```sh
//! cargo run --release -p lustrum-app --example overview_speed
//! ```
//!
//! A frame is everything the UI thread does for it. The made-up service answers at once, so how long a query takes isn't
//! in any number.

mod made_up_charts;
#[expect(dead_code, reason = "shared with the pictures, which use all of it")]
mod made_up_service;

use std::{
    fmt::Display,
    process,
    sync::Arc,
    time::{Duration, Instant},
};

use futures_lite::future::yield_now;
use gpui_kit::{
    AnyWindowHandle, App, AsyncApp, InputEvent, MouseMoveEvent, Role, Window, WindowOptions,
    assets::Assets,
    point, px, size,
    test::{TestQueryExt, TestWindowExt},
};
use lustrum_app::{
    data::{Data, Surroundings},
    init, window,
};
use lustrum_model::ProjectKey;

const FRAMES: usize = 600;
const ANSWERS: usize = 200;
const SECONDS: usize = 15;
const FRAME_AT_60: Duration = Duration::from_micros(16_667);
const LONGEST_WAIT: Duration = Duration::from_secs(5);
const CHARTS: [&str; 3] = ["cost-over-time", "activity-by-hour", "sessions-at-once"];

fn main() {
    gpui_kit::application().with_assets(Assets).run(|cx| {
        init(cx);
        let options = WindowOptions {
            show: false,
            focus: false,
            ..window::options(cx)
        };
        let data = Data::new(surroundings(), cx);
        let opening = window::open(options, data.clone(), || {}, cx);
        cx.spawn(async move |cx| {
            let (window, _) = match opening.await {
                Ok(opened) => opened,
                Err(error) => fail(&error),
            };
            data.shown.update(cx, |shown, cx| shown.set_window_visible(true, cx));
            // A window that never shows has no size until it is given one, and the system confirms it later.
            update(window, cx, |window, _| window.resize(size(px(1360.), px(960.))));
            pause(Duration::from_millis(500), cx).await;
            measure(window, &data, cx).await;
            process::exit(0);
        })
        .detach();
    });
}

/// Those of the made-up service, whose clock stands still, with one that goes on from there.
fn surroundings() -> Surroundings {
    let surroundings = made_up_service::surroundings(&["nine".to_owned()], None);
    let start = (surroundings.instant)();
    let started_at = Instant::now();
    Surroundings {
        instant: Arc::new(move || start.checked_add(started_at.elapsed()).unwrap_or(start)),
        ..surroundings
    }
}

fn fail(error: &dyn Display) -> ! {
    eprintln!("could not measure: {error}");
    process::exit(1);
}

fn update<T>(window: AnyWindowHandle, cx: &mut AsyncApp, update: impl FnOnce(&mut Window, &mut App) -> T) -> T {
    match window.update(cx, |_, window, cx| update(window, cx)) {
        Ok(value) => value,
        Err(error) => fail(&error),
    }
}

async fn pause(time: Duration, cx: &mut AsyncApp) {
    cx.background_executor().timer(time).await;
}

/// Draws only what has changed.
fn draw(window: &mut Window, cx: &mut App) -> Duration {
    let started_at = Instant::now();
    window.draw(cx).clear(cx);
    started_at.elapsed()
}

fn point_at(chart: &'static str, share: f32, window: &mut Window, cx: &mut App) {
    let bounds = window.find(chart).bounds();
    let event = MouseMoveEvent {
        position: bounds.origin + point(bounds.size.width * share, bounds.size.height * 0.6),
        ..MouseMoveEvent::default()
    };
    window.dispatch_event(event.to_platform_input(), cx);
}

fn has_table(name: &str, window: &mut Window) -> bool {
    let tables = window.find_all_by_role(Role::Table);
    tables.iter().any(|table| table.label() == Some(name))
}

async fn measure(window: AnyWindowHandle, data: &Data, cx: &mut AsyncApp) {
    update(window, cx, |window, cx| {
        draw(window, cx);
        println!("drawn at a scale of {}", window.scale_factor());
        if !has_table("By project", window) {
            fail(&"the page has no numbers");
        }
    });

    let mut whole = Vec::new();
    for _ in 0..FRAMES {
        whole.push(update(window, cx, |window, cx| {
            window.refresh();
            draw(window, cx)
        }));
    }
    print("the whole page", whole);

    for chart in CHARTS {
        let mut frames = Vec::new();
        for frame in 0..FRAMES {
            let share = 0.05 + 0.9 * (frame % 97) as f32 / 97.;
            frames.push(update(window, cx, |window, cx| {
                let started_at = Instant::now();
                point_at(chart, share, window, cx);
                draw(window, cx);
                started_at.elapsed()
            }));
        }
        print(&format!("pointing at {chart}"), frames);
    }

    answers(window, data, cx).await;
    ticks(window, cx).await;
}

/// Goes back and forth between all projects and one, which has its branches.
async fn answers(window: AnyWindowHandle, data: &Data, cx: &mut AsyncApp) {
    let project = ProjectKey {
        root_path: r"C:\work\tidewater".to_owned(),
        host: None,
    };
    let (mut frames, mut all) = (Vec::new(), Vec::new());
    for change in 0..ANSWERS {
        let (projects, table) = if change % 2 == 0 {
            (vec![Some(project.clone())], "By branch")
        } else {
            (Vec::new(), "By project")
        };
        let started_at = Instant::now();
        data.filter
            .update(cx, |filter, cx| filter.change(|chosen| chosen.projects = projects, cx));
        let frame = loop {
            let (frame, is_there) = update(window, cx, |window, cx| (draw(window, cx), has_table(table, window)));
            if is_there {
                break frame;
            }
            if started_at.elapsed() > LONGEST_WAIT {
                fail(&"no answer came");
            }
            yield_now().await;
        };
        all.push(started_at.elapsed());
        frames.push(frame);
        pause(Duration::from_millis(5), cx).await;
    }
    print("the frame with a new answer", frames);
    print("from a filter to its page", all);
}

async fn ticks(window: AnyWindowHandle, cx: &mut AsyncApp) {
    update(window, cx, |window, cx| {
        let button = window.within("running").find_by_label("Show all").bounds().center();
        window.drag(button, button, cx);
        draw(window, cx);
        draw(window, cx);
        if !has_table("All running sessions", window) {
            fail(&"the list didn't open");
        }
    });
    let mut frames = Vec::new();
    for _ in 0..SECONDS {
        pause(Duration::from_secs(1), cx).await;
        frames.push(update(window, cx, draw));
    }
    print("a second later, with the list", frames);
}

fn print(name: &str, mut frames: Vec<Duration>) {
    frames.sort_unstable();
    let (Some(median), Some(slow), Some(slowest)) = (
        frames.get(frames.len() / 2),
        frames.get(frames.len() * 99 / 100),
        frames.last(),
    ) else {
        return;
    };
    let share = slowest.as_secs_f64() / FRAME_AT_60.as_secs_f64() * 100.;
    let ms = |time: &Duration| time.as_secs_f64() * 1000.;
    println!(
        "{name:<34} {:.2} ms, 99th percentile {:.2} ms, slowest {:.2} ms ({share:.0}% of a frame at 60 a second)",
        ms(median),
        ms(slow),
        ms(slowest)
    );
}
