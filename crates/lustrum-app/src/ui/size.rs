//! Sizes that more than one place has to agree on.

use gpui_kit::{Pixels, px};

/// The filter bar, or whatever takes its place.
pub const TOP_BAR_HEIGHT: Pixels = px(44.);
pub const NAVIGATION_WIDTH: Pixels = px(168.);
pub const PAGE_PADDING: Pixels = px(24.);
#[expect(dead_code)]
pub const COLUMN_GAP: Pixels = px(36.);
#[expect(dead_code)]
pub const TABLE_HEAD_HEIGHT: Pixels = px(24.);
#[expect(dead_code)]
pub const TABLE_ROW_HEIGHT: Pixels = px(25.);
#[expect(dead_code)]
pub const SESSION_ROW_HEIGHT: Pixels = px(33.);
pub const CONTROL_HEIGHT: Pixels = px(28.);
pub const CONTROL_RADIUS: Pixels = px(6.);
pub const FOCUS_RING_WIDTH: Pixels = px(2.);
/// Between a control and the ring around it.
pub const FOCUS_RING_GAP: Pixels = px(2.);
