mod follower;
mod memory;
mod place;
#[cfg(windows)]
mod placement;
mod reading;
#[cfg(test)]
mod tests;

use std::{env, error::Error, iter, path::Path};

use gpui_kit::{
    AnyWindowHandle, App, AppContext, Entity, Task, TitlebarOptions, Window, WindowDecorations, WindowOptions,
    component::TitleBar,
};

use crate::{
    data::{Data, KeptFile},
    frame::Frame,
    log::without_user_folder,
};
use follower::Follower;
use place::{LEAST_SIZE, Opening, Screens};
pub use reading::Reading;

/// Linux finds the launcher entry of the window by it: `io.github.drbarnabus.lustrum.desktop`.
const APP_ID: &str = "io.github.drbarnabus.lustrum";

const PLACE_FILE: KeptFile = KeptFile {
    name: "app-window.json",
    version: 1,
    what: "the place of the window",
};

#[derive(Debug, thiserror::Error)]
#[error("could not open the window: {0}")]
pub struct OpenError(String);

impl OpenError {
    /// It is logged at the usual level, so it doesn't name the folder of the user.
    fn new(error: &(dyn Error + 'static), user_folder: Option<&Path>) -> Self {
        let causes = iter::successors(Some(error), |&error| error.source());
        let reason = causes.map(ToString::to_string).collect::<Vec<_>>().join(": ");
        Self(without_user_folder(&reason, user_folder))
    }
}

/// Those of the first start.
pub fn options(cx: &App) -> WindowOptions {
    options_for(&Screens::of(cx).opening(None), cx)
}

#[cfg_attr(
    not(windows),
    expect(unused_variables, reason = "only Windows needs the main screen")
)]
fn options_for(opening: &Opening, cx: &App) -> WindowOptions {
    #[cfg(windows)]
    let bounds = placement::bounds_for_gpui(opening, cx);
    #[cfg(not(windows))]
    let bounds = opening.bounds;
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Lustrum".into()),
            ..TitleBar::title_bar_options()
        }),
        window_bounds: Some(bounds),
        display_id: opening.screen,
        window_min_size: Some(LEAST_SIZE),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(APP_ID.to_owned()),
        ..TitleBar::window_options()
    }
}

pub type Opened = Task<Result<(AnyWindowHandle, Entity<Frame>), OpenError>>;

/// Where and how the last one was left, and keeps that of this one.
pub fn open_where_left(reading: Reading, data: Data, on_first_frame: impl FnOnce() + 'static, cx: &mut App) -> Opened {
    let (keeper, left) = reading.finish();
    let opening = Screens::of(cx).opening(left.as_ref());
    let options = options_for(&opening, cx);
    let begin = move |window: &mut Window, cx: &mut App| {
        #[cfg(windows)]
        if let Some(handle) = placement::Handle::of(window) {
            cx.spawn(async move |_| handle.put(&opening)).detach();
        }
        Follower::follow(left, keeper, window, cx);
    };
    open_and(begin, options, data, on_first_frame, cx)
}

pub fn open(options: WindowOptions, data: Data, on_first_frame: impl FnOnce() + 'static, cx: &mut App) -> Opened {
    open_and(|_, _| {}, options, data, on_first_frame, cx)
}

fn open_and(
    begin: impl FnOnce(&mut Window, &mut App) + 'static,
    options: WindowOptions,
    data: Data,
    on_first_frame: impl FnOnce() + 'static,
    cx: &mut App,
) -> Opened {
    let opening = gpui_kit::open_window(options, cx, |window, cx| {
        begin(window, cx);
        after_first_frame(window, on_first_frame);
        cx.new(|cx| Frame::new(data, window, cx))
    });
    cx.spawn(async move |_| {
        opening.await.map_err(|error| {
            let error: Box<dyn Error + Send + Sync> = error.into();
            OpenError::new(&*error, env::home_dir().as_deref())
        })
    })
}

fn after_first_frame(window: &Window, callback: impl FnOnce() + 'static) {
    // GPUI calls this just before it presents the frame. The task has to wait for the main thread,
    // which the present holds until it returns.
    window.on_next_frame(|_, cx| cx.spawn(async move |_| callback()).detach());
}
