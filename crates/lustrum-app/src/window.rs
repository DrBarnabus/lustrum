#[cfg(test)]
mod tests;

use std::{env, error::Error, iter, path::Path};

use gpui_kit::{
    AnyWindowHandle, App, AppContext, Entity, Task, TitlebarOptions, Window, WindowBounds, WindowDecorations,
    WindowOptions, component::TitleBar, px, size,
};

use crate::{data::Data, frame::Frame, log::without_user_folder};

/// Linux finds the launcher entry of the window by it: `io.github.drbarnabus.lustrum.desktop`.
const APP_ID: &str = "io.github.drbarnabus.lustrum";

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

pub fn options(cx: &App) -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Lustrum".into()),
            ..TitleBar::title_bar_options()
        }),
        window_bounds: Some(WindowBounds::centered(None, size(px(1360.), px(960.)), cx)),
        window_min_size: Some(size(px(900.), px(520.))),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(APP_ID.to_owned()),
        ..TitleBar::window_options()
    }
}

pub fn open(
    options: WindowOptions,
    data: Data,
    on_first_frame: impl FnOnce() + 'static,
    cx: &mut App,
) -> Task<Result<(AnyWindowHandle, Entity<Frame>), OpenError>> {
    let opening = gpui_kit::open_window(options, cx, |window, cx| {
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
