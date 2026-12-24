mod ui;
mod window;

use std::{error::Error, process, time::Instant};

use gpui_kit::QuitMode;

fn main() {
    let started_at = Instant::now();
    tracing_subscriber::fmt().with_writer(std::io::stderr).init();

    gpui_kit::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            gpui_kit::init(cx);
            let on_first_frame = move || {
                let elapsed_ms = started_at.elapsed().as_secs_f64() * 1000.0;
                tracing::info!(elapsed_ms, "first frame presented");
            };
            let opening = window::open(on_first_frame, cx);
            cx.spawn(async move |_| {
                if let Err(error) = opening.await {
                    tracing::error!(source = error.source(), "{error}");
                    process::exit(1);
                }
            })
            .detach();
        });
}
