//! What pages are built from. They use GPUI Kit's components only through this module, so that each can be replaced here
//! without touching a page.

mod button;
mod colours;
mod focus_ring;
mod hover_text;
mod icon;
mod logo;
mod message;
mod navigation_list;
mod pop_up;
pub mod size;
mod switch;
mod text;
mod theme;
mod title_bar;
mod top_bar;
#[cfg(windows)]
mod window_buttons;

pub use button::Button;
pub use colours::{ActiveColours, Colours};
#[cfg(test)]
pub use colours::{DARK, LIGHT};
pub use focus_ring::{FocusRingInside, focus_ring_around};
pub use hover_text::{HoverText, hover_details};
pub use icon::Icon;
pub use message::Message;
pub use navigation_list::{NavigationItem, NavigationList};
pub use pop_up::PopUp;
pub use switch::Switch;
pub use text::TextStyles;
pub use theme::{follow_system, init};
pub use title_bar::TitleBar;
pub use top_bar::top_bar;
