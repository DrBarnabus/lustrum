//! Measures scrolling through 20,000 made-up sessions, in a window that never shows.
//!
//! ```sh
//! cargo run --release -p lustrum-app --example sessions_speed
//! ```
//!
//! A frame is everything the UI thread does for it. The made-up service answers at once, so how long a query takes isn't
//! in any number.

mod frames;
mod made_up_charts;
#[expect(dead_code, reason = "shared with the pictures, which use all of it")]
mod made_up_service;

use std::time::{Duration, Instant};

use frames::{count, draw, fail, measure_app, pause, print, print_head, update};
use gpui_kit::{
    AnyWindowHandle, App, AsyncApp, InputEvent, ScrollDelta, ScrollEvent, Window, point, px,
    test::{TestQueryExt, TestWindowExt},
};
use lustrum_app::{data::Data, navigation::Page};

const FRAMES: usize = 600;
/// Long enough for an answer to be taken in between two frames.
const PAUSE: Duration = Duration::from_millis(2);

fn main() {
    let surroundings = made_up_service::surroundings(&["many".to_owned()], None);
    measure_app(surroundings, Page::Sessions, measure);
}

fn draw_all(window: &mut Window, cx: &mut App) {
    window.refresh();
    draw(window, cx);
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

async fn measure(window: AnyWindowHandle, _: Data, cx: &mut AsyncApp) {
    update(window, cx, |window, cx| {
        draw_all(window, cx);
        print_head(window);
    });
    let mut waiting = Vec::new();
    for (name, by) in [("scrolling 3 rows a frame", 99.), ("scrolling 30 rows a frame", 990.)] {
        let mut frames = Vec::new();
        let mut with_gaps = 0;
        for _ in 0..count(FRAMES) {
            let (frame, rows) = update(window, cx, |window, cx| {
                let started_at = Instant::now();
                scroll(by, window, cx);
                draw_all(window, cx);
                (started_at.elapsed(), rows_waited_for(window))
            });
            frames.push(frame);
            with_gaps += usize::from(rows > 0);
            pause(PAUSE, cx).await;
        }
        print(name, frames);
        waiting.push(format!("{with_gaps} while {name}"));
    }
    let mut placeholders = Vec::new();
    let mut arrivals = Vec::new();
    let mut unchanged = Vec::new();
    for jump in 0..count(FRAMES) / 4 {
        let by = if jump % 2 == 0 { -200_000. } else { 150_000. };
        placeholders.push(update(window, cx, |window, cx| {
            let started_at = Instant::now();
            scroll(by, window, cx);
            draw_all(window, cx);
            started_at.elapsed()
        }));
        pause(PAUSE * 5, cx).await;
        let (frame, rows) = update(window, cx, |window, cx| {
            let started_at = Instant::now();
            draw_all(window, cx);
            (started_at.elapsed(), rows_waited_for(window))
        });
        if rows > 0 {
            fail(&"the rows didn't arrive");
        }
        arrivals.push(frame);
        pause(PAUSE * 5, cx).await;
        unchanged.push(update(window, cx, |window, cx| {
            let started_at = Instant::now();
            draw_all(window, cx);
            started_at.elapsed()
        }));
    }
    print("a jump, before its rows", placeholders);
    print("the frame with the new rows", arrivals);
    print("the same frame once more", unchanged);
    println!("\nFrames with rows yet to come: {}.", waiting.join(", "));
}
