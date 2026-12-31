//! What pages are built from. They use GPUI Kit's components only through this module, so that each can be replaced here
//! without touching a page.

mod announcement;
mod button;
mod calendar;
mod chip;
mod colours;
mod command;
pub mod drawing;
mod drop_down;
mod focus_ring;
mod following_rows;
pub mod hover;
mod hover_text;
mod icon;
mod kept_place;
mod link_list;
mod logo;
mod message;
mod navigation_list;
mod order_words;
mod pick_list;
mod pop_up;
mod press;
mod roving;
mod said;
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
mod two_panes;
mod virtual_rows;
#[cfg(windows)]
mod window_buttons;

pub use announcement::announcement;
pub use button::Button;
pub use calendar::{Calendar, DatesPicked};
pub use chip::Chip;
pub use colours::{ActiveColours, Colours};
#[cfg(test)]
pub use colours::{DARK, LIGHT};
pub use command::command;
pub use drop_down::{Dismissal, DropDown, floating};
pub use focus_ring::{FocusRingInside, focus_ring_around, focus_ring_around_rounded};
pub use following_rows::{FollowScroll, following_rows};
/// Embeds a view that is only drawn again when it has changed. A screen reader needs it drawn every time.
pub use gpui_kit::base::cached_unless_a11y as cached;
pub use hover_text::{HoverText, hover_details};
pub use icon::Icon;
pub use kept_place::{KeptPlace, ListRows, RowBounds};
pub use link_list::{Amount, Link, LinkList};
pub use message::Message;
pub use navigation_list::{NavigationItem, NavigationList};
pub use order_words::OrderWords;
pub use pick_list::{ListItem, ListKind, PickEvent, PickList};
pub use pop_up::PopUp;
pub use press::Press;
pub use roving::Roving;
pub use said::said;
pub use scroll_area::{ScrollDown, ScrollUp, bind_scroll_keys, scroll_area, with_scroll_keys};
pub use scroll_into_view::ScrollIntoView;
pub use scroll_on_focus::{scroll_on_focus, scroll_to};
pub use switch::Switch;
#[cfg(test)]
pub use table::GAP_BEFORE_NUMBER;
pub use table::{Column, Row, Table, Tone};
pub use text::{TextStyles, width_of_body};
pub use theme::{follow_system, init};
pub use title_bar::TitleBar;
pub use top_bar::top_bar;
pub use two_panes::{Fixed, Pane, TwoPanes};
pub use virtual_rows::{RowScroll, virtual_rows};

pub fn bind_keys(cx: &mut gpui_kit::App) {
    calendar::bind_keys(cx);
    drop_down::bind_keys(cx);
    pick_list::bind_keys(cx);
}
