//! What pages are built from. They use GPUI Kit's components only through this module, so that each can be replaced here
//! without touching a page.

mod button;
mod colours;
mod focus_ring;
mod hover_text;
mod icon;
mod logo;
mod navigation_list;
pub mod size;
mod text;
mod theme;
mod title_bar;
mod top_bar;
#[cfg(windows)]
mod window_buttons;

pub use button::Button;
pub use colours::ActiveColours;
pub use focus_ring::{FocusRingInside, focus_ring_around};
pub use hover_text::HoverText;
pub use icon::Icon;
pub use navigation_list::{NavigationItem, NavigationList};
pub use text::TextStyles;
pub use theme::{follow_system, init};
pub use title_bar::TitleBar;
pub use top_bar::top_bar;
