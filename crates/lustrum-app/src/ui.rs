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
#[cfg_attr(not(test), expect(dead_code))]
mod switch;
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
#[expect(unused_imports)]
pub use hover_text::hover_details;
pub use icon::Icon;
pub use navigation_list::{NavigationItem, NavigationList};
#[expect(unused_imports)]
pub use switch::Switch;
pub use text::TextStyles;
pub use theme::{follow_system, init};
pub use title_bar::TitleBar;
pub use top_bar::top_bar;
