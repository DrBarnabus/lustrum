use gpui_kit::App;

#[derive(Debug, thiserror::Error)]
#[error(
    "there is no display server to show the window on, because neither WAYLAND_DISPLAY nor DISPLAY is set. Start Lustrum \
     from a graphical session."
)]
pub struct NoDisplayServer;

/// Without one, GPUI would open a window that nobody can see, and wait.
pub fn check(cx: &App) -> Result<(), NoDisplayServer> {
    cx.graphical_environment().map(|_| ()).ok_or(NoDisplayServer)
}
