//! The charts of the Overview. Each says with [`Clicked`] which slice of the answer somebody wants to follow.

mod bands;
mod calendar;
mod cost;
mod details;
mod groups;
mod heatmap;
mod legend;
mod paint;
mod picture;
mod scale;
mod sessions;
mod slice;
mod stack;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
mod view;

use gpui_kit::{App, KeyBinding, actions};
use jiff::tz::TimeZone;
use lustrum_model::Filter;

pub use cost::CostOverTime;
pub use heatmap::ActivityByHour;
pub use legend::{cost_legend, heatmap_legend};
pub use sessions::SessionsAtOnce;
pub use slice::Slice;
pub use view::{Chart, Clicked};

actions!(
    charts,
    [
        MarkBefore, MarkAfter, MarkAbove, MarkBelow, FirstMark, LastMark, ClickMark
    ]
);

const CONTEXT: &str = "Chart";
const LEGEND_CONTEXT: &str = "ChartLegend";

#[derive(Debug, thiserror::Error)]
#[error("the time zone of the filter isn't known on this system")]
pub struct UnknownTimeZone(#[source] jiff::Error);

fn zone_of(filter: &Filter) -> Result<TimeZone, UnknownTimeZone> {
    TimeZone::get(&filter.time_zone).map_err(UnknownTimeZone)
}

pub(crate) fn bind_keys(cx: &mut App) {
    let context = Some(CONTEXT);
    let legend = Some(LEGEND_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("left", MarkBefore, context),
        KeyBinding::new("right", MarkAfter, context),
        KeyBinding::new("up", MarkAbove, context),
        KeyBinding::new("down", MarkBelow, context),
        KeyBinding::new("home", FirstMark, context),
        KeyBinding::new("end", LastMark, context),
        KeyBinding::new("enter", ClickMark, context),
        KeyBinding::new("space", ClickMark, context),
        KeyBinding::new("left", MarkBefore, legend),
        KeyBinding::new("right", MarkAfter, legend),
        KeyBinding::new("home", FirstMark, legend),
        KeyBinding::new("end", LastMark, legend),
    ]);
}
