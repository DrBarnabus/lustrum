//! Measures the timeline with the largest session that a request can return, in a window that never shows.
//!
//! ```sh
//! cargo run --release -p lustrum-app --example timeline_speed
//! ```
//!
//! Each number is the best of several runs, because whatever else runs on the machine only makes them worse. A frame
//! is everything the UI thread does for it. A picture is also copied back, which a shown window doesn't need.

#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "it only ever runs with the same made-up session"
)]

mod made_up;

use std::{
    fmt::Display,
    process,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{
    App, AppContext, Entity, InputEvent, Modifiers, MouseMoveEvent, Pixels, Point, ScrollDelta, ScrollEvent, Window,
    WindowOptions,
    assets::Assets,
    point, px, size,
    test::{TestQueryExt, TestWindowExt},
};
use jiff::tz::TimeZone;
use lustrum_app::{
    init,
    timeline::{ModelColours, Timeline},
};
use lustrum_model::SessionDetail;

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
        let session = Arc::new(made_up::largest());
        let calls: usize = session.threads.iter().map(|thread| thread.tool_calls.len()).sum();
        println!("{calls} calls in {} threads\n", session.threads.len());
        let layout = best_of(|| {
            let started_at = Instant::now();
            let timeline = new_timeline(&session, cx);
            let elapsed = started_at.elapsed();
            drop(timeline);
            elapsed
        });
        println!("laying out: {}", shown(layout));

        let opening = gpui_kit::open_window(options, cx, {
            let session = session.clone();
            move |_, cx| new_timeline(&session, cx)
        });
        cx.spawn(async move |cx| {
            let (window, timeline) = match opening.await {
                Ok(opened) => opened,
                Err(error) => fail(&error),
            };
            // A window that never shows has no size until it is given one, and the system confirms it later.
            let resized = window.update(cx, |_, window, _| window.resize(size(px(1144.), px(862.))));
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let measured =
                resized.and_then(|()| window.update(cx, |_, window, cx| measure(&timeline, &session, window, cx)));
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

fn new_timeline(session: &Arc<SessionDetail>, cx: &mut App) -> Entity<Timeline> {
    let model_colours: ModelColours = Rc::new(|_| Some(4));
    cx.new(|cx| Timeline::new(session.clone(), None, model_colours, TimeZone::UTC, cx))
}

fn measure(timeline: &Entity<Timeline>, session: &Arc<SessionDetail>, window: &mut Window, cx: &mut App) {
    window.render_frame(cx);
    let lanes = window.find("timeline-lanes").bounds();
    println!(
        "drawn {} wide, at a scale of {}",
        lanes.size.width,
        window.scale_factor()
    );
    measure_lanes("grouped by type, all closed", timeline, session, window, cx);

    let types = ["Explore", "code-reviewer", "general-purpose", "test-runner"];
    for subagent_type in types {
        let labels = window.elements().into_iter();
        let label = labels
            .filter_map(|element| element.label().map(str::to_owned))
            .find(|label| label.starts_with(&format!("{subagent_type}. ")));
        if let Some(label) = label {
            click(&label, window, cx);
        }
    }
    measure_lanes("grouped by type, all open", timeline, session, window, cx);

    click("One lane each", window, cx);
    measure_lanes("one lane each", timeline, session, window, cx);
}

fn click(label: &str, window: &mut Window, cx: &mut App) {
    let centre = window.find_by_label(label).bounds().center();
    window.drag(centre, centre, cx);
}

fn measure_lanes(
    name: &str,
    timeline: &Entity<Timeline>,
    session: &Arc<SessionDetail>,
    window: &mut Window,
    cx: &mut App,
) {
    println!("\n{name}");
    let whole = px(-1e6);
    zoom(whole, window, cx);
    print("a frame of the whole session", window, cx, |_, _, _| {});
    print("a frame of zooming", window, cx, |frame, window, cx| {
        let direction = if frame < FRAMES / 2 { 1. } else { -1. };
        zoom(px(30. * direction), window, cx);
    });
    zoom(px(400.), window, cx);
    print("a frame of panning, zoomed in", window, cx, |frame, window, cx| {
        let direction = if frame < FRAMES / 2 { -1. } else { 1. };
        scroll(point(px(25. * direction), px(0.)), Modifiers::default(), window, cx);
    });
    zoom(whole, window, cx);
    print("a frame of moving the pointer", window, cx, |frame, window, cx| {
        let lanes = window.find("timeline-lanes").bounds();
        let share = 0.2 + 0.79 * frame as f32 / FRAMES as f32;
        let event = MouseMoveEvent {
            position: lanes.origin + point(lanes.size.width * share, px(30.)),
            ..MouseMoveEvent::default()
        };
        window.dispatch_event(event.to_platform_input(), cx);
    });
    print("a frame with news of the session", window, cx, |_, _, cx| {
        let now = session.ended_at;
        timeline.update(cx, |timeline, cx| timeline.set_session(session.clone(), now, cx));
    });
    window.render_frame(cx);
    let quads = window.painted_quads().len();
    if quads == 0 {
        fail(&"nothing was drawn");
    }
    println!("  {:<32} {quads} quads", "drawn for the whole session");
    let picture = best_of(|| {
        let started_at = Instant::now();
        window.refresh();
        window.draw(cx).clear(cx);
        match window.render_to_image() {
            Ok(_) => started_at.elapsed(),
            Err(_) => Duration::MAX,
        }
    });
    println!("  {:<32} {}", "a picture", shown(picture));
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

fn zoom(by: Pixels, window: &mut Window, cx: &mut App) {
    let modifiers = Modifiers::secondary_key(cx);
    scroll(point(px(0.), by), modifiers, window, cx);
}

fn scroll(delta: Point<Pixels>, modifiers: Modifiers, window: &mut Window, cx: &mut App) {
    let position = window.find("timeline-lanes").bounds().center();
    let event = ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(delta),
        modifiers,
        ..ScrollEvent::default()
    };
    window.dispatch_event(event.to_platform_input(), cx);
}

fn best_of(mut measure: impl FnMut() -> Duration) -> Duration {
    let runs = (0..RUNS).map(|_| measure());
    runs.min().expect("there is at least one run")
}

fn shown(duration: Duration) -> String {
    format!("{:.2} ms", duration.as_secs_f64() * 1000.0)
}
