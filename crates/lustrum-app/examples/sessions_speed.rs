//! Measures scrolling through 20,000 made-up sessions, in a window that never shows.
//!
//! ```sh
//! cargo run --release -p lustrum-app --example sessions_speed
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
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyWindowHandle, App, AsyncApp, InputEvent, ScrollDelta, ScrollEvent, Window, WindowOptions,
    assets::Assets,
    point, px, size,
    test::{TestQueryExt, TestWindowExt},
};
use lustrum_app::{data::Data, init, navigation::Page, window};

const FRAMES: usize = 600;
const FRAME_AT_60: Duration = Duration::from_micros(16_667);
/// Long enough for an answer to be taken in between two frames.
const PAUSE: Duration = Duration::from_millis(2);

fn main() {
    gpui_kit::application().with_assets(Assets).run(|cx| {
        init(cx);
        let options = WindowOptions {
            show: false,
            focus: false,
            ..window::options(cx)
        };
        let data = Data::new(made_up_service::surroundings(&["many".to_owned()], None), cx);
        let opening = window::open(options, data.clone(), || {}, cx);
        cx.spawn(async move |cx| {
            let (window, _) = match opening.await {
                Ok(opened) => opened,
                Err(error) => fail(&error),
            };
            data.shown.update(cx, |shown, cx| shown.set_window_visible(true, cx));
            data.navigation
                .update(cx, |navigation, cx| navigation.open_page(Page::Sessions, cx));
            // A window that never shows has no size until it is given one, and the system confirms it later.
            update(window, cx, |window, _| window.resize(size(px(1360.), px(960.))));
            pause(Duration::from_millis(500), cx).await;
            measure(window, cx).await;
            process::exit(0);
        })
        .detach();
    });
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

fn draw(window: &mut Window, cx: &mut App) {
    window.refresh();
    window.draw(cx).clear(cx);
}

fn scroll(by: f32, window: &mut Window, cx: &mut App) {
    let position = window.find("session-body").bounds().center();
    let event = ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-by))),
        ..ScrollEvent::default()
    };
    window.dispatch_event(event.to_platform_input(), cx);
}

fn rows_waited_for(window: &mut Window) -> usize {
    let rows = window.find_all_by_role(gpui_kit::Role::Row);
    rows.iter().filter(|row| row.label() == Some("Loading")).count()
}

async fn measure(window: AnyWindowHandle, cx: &mut AsyncApp) {
    update(window, cx, |window, cx| {
        draw(window, cx);
        println!("drawn at a scale of {}", window.scale_factor());
    });
    for (name, by) in [("scrolling 3 rows a frame", 99.), ("scrolling 30 rows a frame", 990.)] {
        let mut frames = Vec::new();
        let mut waiting = 0;
        for _ in 0..FRAMES {
            let (frame, rows) = update(window, cx, |window, cx| {
                let started_at = Instant::now();
                scroll(by, window, cx);
                draw(window, cx);
                (started_at.elapsed(), rows_waited_for(window))
            });
            frames.push(frame);
            waiting += usize::from(rows > 0);
            pause(PAUSE, cx).await;
        }
        print(name, frames);
        println!("  {:<32} {waiting} of {FRAMES}", "frames with rows yet to come");
    }
    let mut placeholders = Vec::new();
    let mut arrivals = Vec::new();
    let mut unchanged = Vec::new();
    for jump in 0..FRAMES / 4 {
        let by = if jump % 2 == 0 { -200_000. } else { 150_000. };
        placeholders.push(update(window, cx, |window, cx| {
            let started_at = Instant::now();
            scroll(by, window, cx);
            draw(window, cx);
            started_at.elapsed()
        }));
        pause(PAUSE * 5, cx).await;
        let (frame, rows) = update(window, cx, |window, cx| {
            let started_at = Instant::now();
            draw(window, cx);
            (started_at.elapsed(), rows_waited_for(window))
        });
        if rows > 0 {
            fail(&"the rows didn't arrive");
        }
        arrivals.push(frame);
        pause(PAUSE * 5, cx).await;
        unchanged.push(update(window, cx, |window, cx| {
            let started_at = Instant::now();
            draw(window, cx);
            started_at.elapsed()
        }));
    }
    print("a jump, before its rows", placeholders);
    print("the frame with the new rows", arrivals);
    print("the same frame once more", unchanged);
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
