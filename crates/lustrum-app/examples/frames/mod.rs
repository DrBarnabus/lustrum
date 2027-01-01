//! Frames of a window that never shows, and how long they take, as a table in Markdown.
#![allow(dead_code, reason = "each of the examples uses only some of it")]

use std::{
    env,
    fmt::Display,
    iter, process,
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyWindowHandle, App, AsyncApp, InputEvent, MouseMoveEvent, Pixels, Point, Window, WindowOptions, assets::Assets,
    px, size,
};
use lustrum_app::{
    data::{Data, Surroundings},
    init,
    navigation::Page,
    window,
};

pub const RUNS: usize = 9;
pub const FRAMES: usize = 120;
const FRAME_AT_60: Duration = Duration::from_micros(16_667);
/// More than this can be seen as a stutter.
const TOO_LONG: Duration = Duration::from_millis(33);

/// With `--trial`, everything is measured only briefly, to see whether it works.
pub fn is_trial() -> bool {
    env::args().any(|argument| argument == "--trial")
}

/// How many frames to draw in place of so many.
pub fn count(frames: usize) -> usize {
    if is_trial() { frames / 20 } else { frames }
}

pub fn fail(error: &dyn Display) -> ! {
    eprintln!("could not measure: {error}");
    process::exit(1);
}

pub fn or_fail<T>(result: Result<T, impl Display>) -> T {
    result.unwrap_or_else(|error| fail(&error))
}

pub fn measure_app(
    surroundings: Surroundings,
    page: Page,
    measure: impl AsyncFnOnce(AnyWindowHandle, Data, &mut AsyncApp) + 'static,
) {
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        init(cx);
        let data = Data::new(surroundings, cx);
        let opening = window::open(hidden(window::options(cx)), data.clone(), || {}, cx);
        cx.spawn(async move |cx| {
            let (window, _) = or_fail(opening.await);
            data.shown.update(cx, |shown, cx| shown.set_window_visible(true, cx));
            data.navigation
                .update(cx, |navigation, cx| navigation.open_page(page, cx));
            resize(window, 1360., 960., cx).await;
            measure(window, data, cx).await;
            process::exit(0);
        })
        .detach();
    });
}

pub fn hidden(options: WindowOptions) -> WindowOptions {
    WindowOptions {
        show: false,
        focus: false,
        ..options
    }
}

/// A window that never shows has no size until it is given one, and the system confirms it later.
pub async fn resize(window: AnyWindowHandle, width: f32, height: f32, cx: &mut AsyncApp) {
    update(window, cx, |window, _| window.resize(size(px(width), px(height))));
    pause(Duration::from_millis(500), cx).await;
}

pub fn update<T>(window: AnyWindowHandle, cx: &mut AsyncApp, update: impl FnOnce(&mut Window, &mut App) -> T) -> T {
    or_fail(window.update(cx, |_, window, cx| update(window, cx)))
}

pub async fn pause(time: Duration, cx: &mut AsyncApp) {
    cx.background_executor().timer(time).await;
}

pub fn point_at(position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let event = MouseMoveEvent {
        position,
        ..MouseMoveEvent::default()
    };
    window.dispatch_event(event.to_platform_input(), cx);
}

/// Draws only what has changed.
pub fn draw(window: &mut Window, cx: &mut App) -> Duration {
    let started_at = Instant::now();
    window.draw(cx).clear(cx);
    started_at.elapsed()
}

pub fn measure_whole_page(window: AnyWindowHandle, frames: usize, cx: &mut AsyncApp) {
    let frames = (0..count(frames)).map(|_| {
        update(window, cx, |window, cx| {
            window.refresh();
            draw(window, cx)
        })
    });
    print("the whole page", frames.collect());
}

pub fn print_head(window: &Window) {
    println!(
        "Times in ms, for the app's own work on the UI thread, in a hidden window at a scale of {}. The graphics card's \
         work is in none of them. Made-up answers come at once, so no real service is either.\n",
        window.scale_factor()
    );
    println!("| | Frames | Median | 99th percentile | Longest | Within 16.7 ms | Over 33 ms |");
    println!("|---|---|---|---|---|---|---|");
}

pub fn print(name: &str, mut frames: Vec<Duration>) {
    frames.sort_unstable();
    let count = frames.len();
    let (Some(median), Some(slow), Some(longest)) =
        (frames.get(count / 2), frames.get(count * 99 / 100), frames.last())
    else {
        return;
    };
    let within = frames.partition_point(|time| *time <= FRAME_AT_60);
    let too_long = count - frames.partition_point(|time| *time <= TOO_LONG);
    let share = within as f64 / count as f64 * 100.;
    let [median, slow, longest] = [median, slow, longest].map(|time| time.as_secs_f64() * 1000.);
    println!("| {name} | {count} | {median:.2} | {slow:.2} | {longest:.2} | {share:.1}% | {too_long} |");
}

/// Of the best run, because whatever else runs on the machine only makes them worse.
pub fn print_best(name: &str, window: &mut Window, cx: &mut App, change: impl Fn(usize, &mut Window, &mut App)) {
    let runs = (0..RUNS).filter_map(|_| {
        let frames = (0..FRAMES).map(|frame| {
            let started_at = Instant::now();
            change(frame, window, cx);
            window.refresh();
            draw(window, cx);
            started_at.elapsed()
        });
        let mut frames: Vec<_> = frames.collect();
        frames.sort_unstable();
        Some((*frames.get(FRAMES / 2)?, *frames.last()?))
    });
    let (median, slowest) = runs.min().unwrap_or_default();
    let share = slowest.as_secs_f64() / FRAME_AT_60.as_secs_f64() * 100.;
    println!(
        "  {name:<32} {}, slowest {} ({share:.0}% of a frame at 60 a second)",
        shown(median),
        shown(slowest)
    );
}

pub fn best_of(runs: usize, measure: impl FnMut() -> Duration) -> Duration {
    iter::repeat_with(measure).take(runs).min().unwrap_or_default()
}

pub fn shown(duration: Duration) -> String {
    format!("{:.2} ms", duration.as_secs_f64() * 1000.)
}
