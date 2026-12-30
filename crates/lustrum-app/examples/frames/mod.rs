//! Frames of a window that never shows, and how long they take, as a table in Markdown.

use std::{
    env,
    fmt::Display,
    process,
    time::{Duration, Instant},
};

use gpui_kit::{AnyWindowHandle, App, AsyncApp, Window};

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

pub fn update<T>(window: AnyWindowHandle, cx: &mut AsyncApp, update: impl FnOnce(&mut Window, &mut App) -> T) -> T {
    match window.update(cx, |_, window, cx| update(window, cx)) {
        Ok(value) => value,
        Err(error) => fail(&error),
    }
}

pub async fn pause(time: Duration, cx: &mut AsyncApp) {
    cx.background_executor().timer(time).await;
}

/// Draws only what has changed.
pub fn draw(window: &mut Window, cx: &mut App) -> Duration {
    let started_at = Instant::now();
    window.draw(cx).clear(cx);
    started_at.elapsed()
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
