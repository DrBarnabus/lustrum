//! What pages are built from. They use GPUI Kit's components only through this module, so that each can be replaced here
//! without touching a page.

mod button;
mod colours;
pub mod drawing;
mod focus_ring;
pub mod hover;
mod hover_text;
mod icon;
mod link_list;
mod logo;
mod message;
mod navigation_list;
mod pop_up;
mod roving;
mod scroll_area;
mod scroll_into_view;
mod scroll_on_focus;
pub mod size;
mod switch;
mod table;
mod text;
mod theme;
mod title_bar;
mod top_bar;
mod virtual_rows;
#[cfg(windows)]
mod window_buttons;

pub use button::Button;
pub use colours::{ActiveColours, Colours};
#[cfg(test)]
pub use colours::{DARK, LIGHT};
pub use focus_ring::{FocusRingInside, focus_ring_around};
pub use hover_text::{HoverText, hover_details};
pub use icon::Icon;
pub use link_list::{Link, LinkList};
pub use message::Message;
pub use navigation_list::{NavigationItem, NavigationList};
pub use pop_up::PopUp;
#[cfg_attr(not(test), expect(unused_imports))]
pub use scroll_area::scroll_area;
pub use scroll_into_view::ScrollIntoView;
pub use scroll_on_focus::scroll_on_focus;
pub use switch::Switch;
#[cfg(test)]
pub use table::GAP_BEFORE_NUMBER;
pub use table::{Column, Row, Table, Tone};
pub use text::TextStyles;
pub use theme::{follow_system, init};
pub use title_bar::TitleBar;
pub use top_bar::top_bar;
pub use virtual_rows::{RowScroll, virtual_rows};
