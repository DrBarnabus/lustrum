//! Lustrum's desktop app.

pub mod charts;
pub mod data;
pub mod data_colours;
#[cfg(target_os = "linux")]
mod display_server;
mod filter_bar;
mod findings;
pub mod frame;
mod go_to;
pub mod log;
#[cfg(target_os = "macos")]
mod menu;
pub mod navigation;
mod pages;
mod panel_view;
mod problem_report;
mod replace;
mod running;
#[cfg(windows)]
pub mod shortcut;
mod status_item;
#[cfg(test)]
mod test_app;
pub mod timeline;
mod tool_rows;
mod ui;
pub mod window;
mod wording;

use std::{error::Error, future, process, time::Instant};

use gpui_kit::{App, QuitMode, assets::Assets};
use lustrum_terminal::ParentTerminal;

use data::{Data, EarlyConnection, Surroundings};

/// Shows the window until it is closed. The terminal is released once there is something to see in it, because whatever
/// ends the terminal would also end the app.
pub fn run(started_at: Instant, terminal: ParentTerminal) {
    let surroundings = Surroundings::own();
    let early = EarlyConnection::begin(&surroundings.connector);
    let state_folder = surroundings.state_folder.clone();
    let read_place = move || window::Reading::begin(state_folder);
    // GPUI relies on being the only thread there while it starts.
    #[cfg(not(target_os = "linux"))]
    let place = read_place();
    let begin = log::quoting_panics_until_called(move |cx: &mut App| {
        #[cfg(target_os = "linux")]
        if let Err(error) = display_server::check(cx) {
            fail(&error);
        }
        #[cfg(target_os = "linux")]
        let place = read_place();
        let data = Data::with_early_connection(surroundings, early, cx);
        init(cx);
        let on_first_frame = move || {
            let elapsed_ms = started_at.elapsed().as_secs_f64() * 1000.0;
            tracing::info!(elapsed_ms, "first frame presented");
            terminal.release();
        };
        let opening = window::open_where_left(place, data, on_first_frame, cx);
        cx.spawn(async move |_| {
            if let Err(error) = opening.await {
                fail(&error);
            }
        })
        .detach();
        cx.on_app_quit(|_| {
            log::open();
            future::ready(())
        })
        .detach();
        cx.background_executor().spawn(async { log::open() }).detach();
    });
    gpui_kit::application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(begin);
}

/// Everything that has to be there before a window is opened.
pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
    ui::init(cx);
    navigation::bind_keys(cx);
    ui::bind_keys(cx);
    go_to::bind_keys(cx);
    timeline::bind_keys(cx);
    charts::bind_keys(cx);
    ui::bind_scroll_keys(navigation::KEY_CONTEXT, cx);
    #[cfg(target_os = "macos")]
    menu::set(cx);
}

fn fail(error: &dyn Error) -> ! {
    tracing::error!("{error}");
    log::open();
    process::exit(1);
}
