//! A view for each page. They stay for as long as the window does, except that every session gets a new one.
//!
//! Whatever opens a session needs a focus handle that its page owns, as in
//! [`Button::track_focus`](crate::ui::Button::track_focus). The focus can't return from the session to any other,
//! because the page isn't drawn in the meantime.

mod overview;
mod session;
mod sessions;

pub use overview::OverviewPage;
pub use session::SessionPage;
pub(crate) use session::{bind_keys, with_scroll_keys};
pub use sessions::SessionsPage;
