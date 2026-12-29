//! What pages are built from. They use GPUI Kit's components only through this module, so that each can be replaced here
//! without touching a page.

mod colours;
pub mod size;
mod text;
mod theme;

pub use colours::{ActiveColours, Colours};
#[cfg(test)]
pub use gpui_kit::component::ActiveTheme;
pub use gpui_kit::component::chart::BarChart;
pub use text::TextStyles;
pub use theme::{follow_system, init};
