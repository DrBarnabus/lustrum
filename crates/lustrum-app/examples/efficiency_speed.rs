//! Measures the Efficiency page with as many compactions as an answer lists, in a window that never shows, and prints a
//! table in Markdown. It takes about 15 seconds.
//!
//! ```sh
//! cargo run --release -p lustrum-app --example efficiency_speed
//! ```
//!
//! A frame is everything the UI thread does for it. In each, the pointer is on another dot, whose text is open.

mod frames;
mod made_up;
mod made_up_charts;
#[expect(dead_code, reason = "shared with the pictures, which use all of it")]
mod made_up_service;

use std::{
    process,
    time::{Duration, Instant},
};

use frames::{count, draw, fail, is_trial, pause, print, print_head, update};
use gpui_kit::{
    AnyWindowHandle, App, AsyncApp, InputEvent, MouseMoveEvent, Pixels, Point, Window, WindowOptions, assets::Assets,
    px, size, test::TestWindowExt,
};
use lustrum_app::{data::Data, init, navigation::Page, window};

const FRAMES: usize = 600;
/// The smallest is 8 points wide.
const LEAST_DOT: Pixels = px(7.);
/// Longer than the pointer has to rest before a text opens.
const UNTIL_THE_TEXT: Duration = Duration::from_millis(500);

fn main() {
    gpui_kit::application().with_assets(Assets).run(|cx| {
        init(cx);
        let options = WindowOptions {
            show: false,
            focus: false,
            ..window::options(cx)
        };
        let arguments = ["many-compactions".to_owned()];
        let surroundings = made_up_service::surroundings(&arguments, Some(made_up::afternoon_page()));
        let data = Data::new(surroundings, cx);
        let opening = window::open(options, data.clone(), || {}, cx);
        cx.spawn(async move |cx| {
            let (window, _) = match opening.await {
                Ok(opened) => opened,
                Err(error) => fail(&error),
            };
            data.shown.update(cx, |shown, cx| shown.set_window_visible(true, cx));
            data.navigation
                .update(cx, |navigation, cx| navigation.open_page(Page::Efficiency, cx));
            // A window that never shows has no size until it is given one, and the system confirms it later.
            update(window, cx, |window, _| window.resize(size(px(1360.), px(960.))));
            if !is_trial() {
                eprintln!("This takes about 15 s");
            }
            pause(Duration::from_millis(500), cx).await;
            measure(window, cx).await;
            process::exit(0);
        })
        .detach();
    });
}

/// The middle of each dot, in the order of time.
fn dots(window: &Window) -> Vec<Point<Pixels>> {
    let chart = window.find("compactions-over-time").bounds();
    let scale = window.scale_factor();
    let quads = window.painted_quads().into_iter().filter_map(|quad| {
        let bounds = quad.bounds.map(|length| px(length.as_f32() / scale));
        let is_round = quad.corner_radii.top_left.as_f32() * 2. > quad.bounds.size.width.as_f32() - 0.1;
        let is_dot =
            is_round && LEAST_DOT <= bounds.size.width && (bounds.size.width - bounds.size.height).abs() < px(0.1);
        (is_dot && chart.contains(&bounds.center())).then(|| bounds.center())
    });
    let mut dots: Vec<_> = quads.collect();
    dots.dedup();
    dots
}

fn point_at(position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let event = MouseMoveEvent {
        position,
        ..MouseMoveEvent::default()
    };
    window.dispatch_event(event.to_platform_input(), cx);
}

/// Whether anything has to be drawn again.
fn is_outdated(cx: &mut AsyncApp) -> bool {
    let state = cx.update(|cx| cx.debug_state());
    let is_outdated = state.pointer("/windows/0/frame/dirty");
    let Some(is_outdated) = is_outdated.and_then(|state| state.as_bool()) else {
        fail(&"nobody knows whether the window has to be drawn again");
    };
    is_outdated
}

async fn measure(window: AnyWindowHandle, cx: &mut AsyncApp) {
    let (dots, quads) = update(window, cx, |window, cx| {
        draw(window, cx);
        draw(window, cx);
        if window.try_find("compactions-over-time").is_none() {
            fail(&"the page has no compactions");
        }
        println!("Efficiency with {} dots for compactions.\n", dots(window).len());
        print_head(window);
        (dots(window), window.painted_quads().len())
    });

    let mut whole = Vec::new();
    for _ in 0..count(FRAMES) {
        whole.push(update(window, cx, |window, cx| {
            window.refresh();
            draw(window, cx)
        }));
    }
    print("the whole page", whole);

    let Some(first) = dots.last() else {
        fail(&"the chart has no dots");
    };
    update(window, cx, |window, cx| {
        point_at(*first, window, cx);
        draw(window, cx);
    });
    pause(UNTIL_THE_TEXT, cx).await;
    let (mut frames, mut changes, mut texts) = (Vec::new(), 0, 0);
    for dot in dots.iter().take(count(FRAMES)) {
        let pointing = update(window, cx, |window, cx| {
            let started_at = Instant::now();
            point_at(*dot, window, cx);
            started_at.elapsed()
        });
        changes += usize::from(is_outdated(cx));
        frames.push(update(window, cx, |window, cx| {
            let drawing = draw(window, cx);
            texts += usize::from(window.painted_quads().len() > quads);
            pointing + drawing
        }));
    }
    let all = frames.len();
    print("pointing at another dot in each frame", frames);
    println!("\nThe dot changed in {changes} of {all} frames, and its text was open in {texts}.");
    if changes < all || texts < all {
        fail(&"not every frame had another dot and its text");
    }
}
