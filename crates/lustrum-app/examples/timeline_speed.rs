//! Measures the timeline with the largest session that a request can return, in a window that never shows.
//!
//! ```sh
//! cargo run --release -p lustrum-app --example timeline_speed
//! ```
//!
//! Each number is the best of several runs, because whatever else runs on the machine only makes them worse. A frame
//! is everything the UI thread does for it. A picture is also copied back, which a shown window doesn't need.

mod frames;
mod made_up;

use std::{
    process,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use frames::{FRAMES, RUNS, best_of, draw, fail, hidden, or_fail, point_at, print_best, resize, shown, update};
use gpui_kit::{
    App, AppContext, Entity, InputEvent, Modifiers, Pixels, Point, ScrollDelta, ScrollEvent, Window, WindowOptions,
    assets::Assets,
    point, px,
    test::{TestQueryExt, TestWindowExt},
};
use jiff::tz::TimeZone;
use lustrum_app::{
    init,
    timeline::{ModelColours, Timeline},
};
use lustrum_model::SessionDetail;

fn main() {
    gpui_kit::application().with_assets(Assets).run(|cx| {
        init(cx);
        let options = hidden(WindowOptions::default());
        let session = Arc::new(made_up::largest());
        let calls: usize = session.threads.iter().map(|thread| thread.tool_calls.len()).sum();
        println!("{calls} calls in {} threads\n", session.threads.len());
        let layout = best_of(RUNS, || {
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
            let (window, timeline) = or_fail(opening.await);
            resize(window, 1144., 862., cx).await;
            update(window, cx, |window, cx| measure(&timeline, &session, window, cx));
            process::exit(0);
        })
        .detach();
    });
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
    print_best("a frame of the whole session", window, cx, |_, _, _| {});
    print_best("a frame of zooming", window, cx, |frame, window, cx| {
        let direction = if frame < FRAMES / 2 { 1. } else { -1. };
        zoom(px(30. * direction), window, cx);
    });
    zoom(px(400.), window, cx);
    print_best("a frame of panning, zoomed in", window, cx, |frame, window, cx| {
        let direction = if frame < FRAMES / 2 { -1. } else { 1. };
        scroll(point(px(25. * direction), px(0.)), Modifiers::default(), window, cx);
    });
    zoom(whole, window, cx);
    print_best("a frame of moving the pointer", window, cx, |frame, window, cx| {
        let lanes = window.find("timeline-lanes").bounds();
        let share = 0.2 + 0.79 * frame as f32 / FRAMES as f32;
        point_at(lanes.origin + point(lanes.size.width * share, px(30.)), window, cx);
    });
    print_best("a frame with news of the session", window, cx, |_, _, cx| {
        let now = session.ended_at;
        timeline.update(cx, |timeline, cx| timeline.set_session(session.clone(), now, cx));
    });
    window.render_frame(cx);
    let quads = window.painted_quads().len();
    if quads == 0 {
        fail(&"nothing was drawn");
    }
    println!("  {:<32} {quads} quads", "drawn for the whole session");
    let picture = best_of(RUNS, || {
        let started_at = Instant::now();
        window.refresh();
        draw(window, cx);
        match window.render_to_image() {
            Ok(_) => started_at.elapsed(),
            Err(_) => Duration::MAX,
        }
    });
    println!("  {:<32} {}", "a picture", shown(picture));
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
