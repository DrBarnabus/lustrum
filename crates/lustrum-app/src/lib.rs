//! Lustrum's desktop app.

pub mod frame;
pub mod navigation;
mod pages;
mod ui;
pub mod window;

use std::{error::Error, process, time::Instant};

use gpui_kit::{App, QuitMode, assets::Assets};

/// Shows the window until it is closed.
pub fn run(started_at: Instant) {
    gpui_kit::application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            init(cx);
            let on_first_frame = move || {
                let elapsed_ms = started_at.elapsed().as_secs_f64() * 1000.0;
                tracing::info!(elapsed_ms, "first frame presented");
            };
            let opening = window::open(window::options(cx), on_first_frame, cx);
            cx.spawn(async move |_| {
                if let Err(error) = opening.await {
                    fail(&error);
                }
            })
            .detach();
        });
}

/// Everything that has to be there before a window is opened.
pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
    ui::init(cx);
    navigation::bind_keys(cx);
}

fn fail(error: &dyn Error) -> ! {
    tracing::error!(source = error.source(), "{error}");
    process::exit(1);
}
