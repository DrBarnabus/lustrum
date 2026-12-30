//! A view for each page. They stay for as long as the window does, except that every session gets a new one.
//!
//! Whatever opens a session needs a focus handle that its page owns, as in
//! [`Button::track_focus`](crate::ui::Button::track_focus) and [`Table::stops`](crate::ui::Table::stops). The focus
//! can't return from the session to any other, because the page isn't drawn in the meantime.

mod efficiency;
mod live;
mod overview;
mod session;
mod sessions;
mod tools;

pub use efficiency::EfficiencyPage;
pub use live::LivePage;
pub use overview::OverviewPage;
pub(crate) use overview::bind_keys;
pub use session::SessionPage;
pub use sessions::SessionsPage;
pub use tools::ToolsPage;
